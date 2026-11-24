//! End-to-end tests of every subcommand on generated and hand-written fixtures.
//!
//! The fixtures under `tests/fixtures/` are produced by `tests/common` (deterministic).
//! `fixtures_match_generator` fails if they drift; regenerate with
//! `AEGIS_REGEN_FIXTURES=1 cargo test -p aegis-analyze --test cli fixtures_match_generator`.

mod common;

use serde_json::Value;
use std::path::PathBuf;
use std::process::Command;

fn fixture(name: &str) -> String {
    let p: PathBuf = [env!("CARGO_MANIFEST_DIR"), "tests", "fixtures", name]
        .iter()
        .collect();
    p.to_string_lossy().into_owned()
}

fn tmp(name: &str) -> String {
    let dir = std::env::temp_dir().join(format!("aegis-analyze-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(name).to_string_lossy().into_owned()
}

struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

fn run(args: &[&str]) -> Run {
    let o = Command::new(env!("CARGO_BIN_EXE_aegis-analyze"))
        .args(args)
        .output()
        .expect("spawn aegis-analyze");
    Run {
        code: o.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
    }
}

fn run_json(args: &[&str], out: &str) -> (Run, Value) {
    let json = tmp(out);
    let mut a: Vec<&str> = args.to_vec();
    a.extend(["--json", &json]);
    let r = run(&a);
    assert_eq!(r.code, 0, "stdout:\n{}\nstderr:\n{}", r.stdout, r.stderr);
    let v: Value = serde_json::from_str(&std::fs::read_to_string(&json).unwrap()).unwrap();
    (r, v)
}

#[test]
fn fixtures_match_generator() {
    let f = common::generate();
    let files = [
        ("taskwin.jsonl", &f.taskwin),
        ("procstat.jsonl", &f.procstat),
        ("synth-mixed.json", &f.synth_mixed),
    ];
    let regen = std::env::var("AEGIS_REGEN_FIXTURES").is_ok_and(|v| v == "1");
    for (name, content) in files {
        let path = fixture(name);
        if regen {
            std::fs::write(&path, content).unwrap();
        }
        let on_disk = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("{path}: {e} (regenerate with AEGIS_REGEN_FIXTURES=1)"));
        assert!(
            on_disk == *content,
            "{name} differs from generator output (AEGIS_REGEN_FIXTURES=1)"
        );
    }
}

fn task(v: &Value, pid: i64) -> &Value {
    v["result"]["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["pid"] == pid)
        .unwrap_or_else(|| panic!("no task {pid}"))
}

fn f(v: &Value) -> f64 {
    v.as_f64().unwrap_or_else(|| panic!("not a number: {v}"))
}

#[test]
fn signatures_on_generated_fixture() {
    let (r, v) = run_json(
        &[
            "signatures",
            "--taskwin",
            &fixture("taskwin.jsonl"),
            "--synth",
            &fixture("synth-mixed.json"),
        ],
        "sig.json",
    );
    println!("{}", r.stdout);
    assert!(r.stderr.is_empty(), "unexpected warnings: {}", r.stderr);
    assert_eq!(v["lost"], 0);
    assert_eq!(v["taskwin_header"]["window_ns"], 100_000_000);

    // cpu-burn: share ~0.98, no burst until exit, preemptions ~10/s.
    let c = task(&v, 4101);
    assert_eq!(c["label"]["kind"], "cpu-burn");
    assert_eq!(c["label"]["source"], "comm");
    assert!(f(&c["cpu_share"]) > 0.9, "{c}");
    assert!((5.0..15.0).contains(&f(&c["invol_per_s"])), "{c}");
    // Only the 30 us setup burst before the start barrier: the observer emits the exit
    // window while the task is still on CPU, so the 3 s CPU-bound burst is never recorded.
    assert_eq!(c["bursts_n"], 1);
    assert!(f(&c["burst_max_us"]) < 100.0);
    assert!(f(&c["burst_p99_us"]) <= f(&c["burst_max_us"]));
    // mixed: the ~1 s burst of the first cpu phase is recorded at its first block.
    let mx = task(&v, 4601);
    assert!(f(&mx["burst_max_us"]) > 900_000.0, "{mx}");

    // interactive: low share, ~1 voluntary switch per wakeup, ~120 wakeups/s.
    let i = task(&v, 4201);
    assert_eq!(i["label"]["kind"], "interactive");
    assert!(f(&i["cpu_share"]) < 0.1, "{i}");
    let wk = f(&i["wakeups_per_s"]);
    assert!((90.0..160.0).contains(&wk), "{wk}");
    assert!((f(&i["vol_per_s"]) - wk).abs() / wk < 0.05);
    let p50 = f(&i["burst_p50_us"]);
    assert!((50.0..=512.0).contains(&p50), "{p50}");
    assert!(f(&i["wake_lat_p50_us"]) < 64.0);
    assert_eq!(f(&i["s_share_of_blocked"]), 1.0);

    // sleepy: blocked most of the time, few wakeups, wake latency 80..500 us.
    let s = task(&v, 4301);
    assert!(f(&s["blocked_share"]) > 0.9, "{s}");
    assert!(f(&s["wakeups_per_s"]) < 15.0);
    assert!((64.0..=512.0).contains(&f(&s["wake_lat_p50_us"])));

    // io-pipe feeder is labeled with its role.
    assert_eq!(task(&v, 4403)["label"]["role"], "feeder");

    // pingpong: > 100k wakeups/s, sub-us wake latency, ping/pong roles.
    let p = task(&v, 4501);
    assert_eq!(p["label"]["role"], "ping");
    assert_eq!(task(&v, 4502)["label"]["role"], "pong");
    assert!(f(&p["wakeups_per_s"]) > 100_000.0);
    assert!(f(&p["wake_lat_p99_us"]) < 1.0);

    // mixed thread 0: first window named after the parent; label from synth tid.
    let m = task(&v, 4601);
    assert_eq!(m["label"]["kind"], "mixed");
    assert_eq!(m["label"]["source"], "synth");
    assert_eq!(m["comm"], "synth-mix-0");
    assert_eq!(m["comms"][0], "synth-load");

    // main threads stay unlabeled
    assert!(task(&v, 4100)["label"].is_null());
    assert!(r.stdout.contains("synth-int-0 (4201)"));
}

#[test]
fn histogram_quantile_is_within_the_true_bucket() {
    // Recompute the interactive thread's exact bursts from the simulator and compare
    // with the histogram estimate of the analysis.
    let base = common::T0 - 50 * common::MS;
    let slices = common::sim_interactive(4201, base);
    let mut bursts = Vec::new();
    let mut acc = 0;
    for s in &slices {
        acc += s.t_out - s.t_in;
        if s.out == common::Out::Block {
            bursts.push(acc as f64 / 1000.0);
            acc = 0;
        }
    }
    let (_, v) = run_json(
        &["signatures", "--taskwin", &fixture("taskwin.jsonl")],
        "sig2.json",
    );
    let t = task(&v, 4201);
    assert_eq!(f(&t["bursts_n"]) as usize, bursts.len());
    for (q, key) in [
        (0.5, "burst_p50_us"),
        (0.9, "burst_p90_us"),
        (0.99, "burst_p99_us"),
    ] {
        let exact = aegis_analyze::util::percentile(&bursts, q).unwrap();
        let est = f(&t[key]);
        // Same log2 bucket => within a factor 2; uniform-in-bucket assumption is good
        // for uniform burst lengths, so the actual error is much smaller.
        let rel = (est - exact).abs() / exact;
        println!("{key}: exact {exact:.1} us, estimated {est:.1} us, rel err {rel:.3}");
        assert!(rel < 0.25, "{key}: exact {exact} est {est}");
    }
}

#[test]
fn separation_on_generated_fixture() {
    let (r, v) = run_json(
        &[
            "separation",
            "--taskwin",
            &fixture("taskwin.jsonl"),
            "--synth",
            &fixture("synth-mixed.json"),
        ],
        "sep.json",
    );
    println!("{}", r.stdout);
    let pairs = v["result"]["separation"]["pairs"].as_array().unwrap();
    let pair = |a: &str, b: &str| {
        pairs
            .iter()
            .find(|p| p["a"] == a && p["b"] == b)
            .unwrap_or_else(|| panic!("no pair {a}|{b}"))
    };
    let sep_on = |p: &Value| -> Vec<String> {
        p["separated_on"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_str().unwrap().to_string())
            .collect()
    };
    assert!(sep_on(pair("cpu-burn", "interactive")).contains(&"cpu_share".into()));
    assert!(sep_on(pair("cpu-burn", "sleepy")).contains(&"blocked_share".into()));
    for other in ["cpu-burn", "interactive", "io-pipe", "mixed"] {
        let p = if other < "pingpong" {
            pair(other, "pingpong")
        } else {
            pair("pingpong", other)
        };
        assert!(sep_on(p).contains(&"wakeups_per_s".into()), "{other}");
    }
    assert!(sep_on(pair("interactive", "sleepy")).contains(&"wake_lat_mean_us".into()));
    // feeder windows are excluded: io-pipe has only the 2 workers
    let io = &v["result"]["separation"]["kinds"]["io-pipe"]["cpu_share"];
    assert_eq!(io["tasks"], 2);
    assert!(r.stdout.contains("Verdicts:"));
    assert!(r.stdout.contains("SEP x"));
}

#[test]
fn crosscheck_on_generated_fixture_flags_injected_error() {
    let (r, v) = run_json(
        &[
            "crosscheck",
            "--taskwin",
            &fixture("taskwin.jsonl"),
            "--procstat",
            &fixture("procstat.jsonl"),
        ],
        "cc.json",
    );
    println!("{}", r.stdout);
    let tids = v["result"]["crosscheck"]["tids"].as_array().unwrap();
    let m = |tid: i64, field: &str| -> Value {
        tids.iter().find(|t| t["tid"] == tid).unwrap()["metrics"]
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["bpf_field"] == field)
            .unwrap()
            .clone()
    };
    let inflated = common::generate().inflated_tid;
    let rq = m(inflated, "rq_wait_ns");
    assert_eq!(rq["status"], "FLAG");
    // procfs value inflated by 25 % -> bpf/procfs - 1 ~ -20 %
    assert!((f(&rq["rel_err"]) + 0.2).abs() < 0.03, "{rq}");
    // Untouched thread: everything within 5 % (window pro-rating only).
    for field in ["cpu_ns", "rq_wait_ns", "preempt_vol", "switch_in"] {
        let x = m(4201, field);
        assert_eq!(x["status"], "ok", "{field}: {x}");
    }
    // Main thread: one ~3 s window whose CPU time precedes the first sample; uniform
    // pro-rating cannot place it, so it is reported but not judged.
    assert_eq!(m(4200, "cpu_ns")["status"], "edge");
    assert_eq!(m(4200, "preempt_vol")["status"], "small");
    assert!(f(&v["result"]["crosscheck"]["flagged"]) >= 1.0);
    // Tighter tolerance via CLI is honored.
    let r2 = run(&[
        "crosscheck",
        "--taskwin",
        &fixture("taskwin.jsonl"),
        "--procstat",
        &fixture("procstat.jsonl"),
        "--tolerance",
        "0.30",
    ]);
    assert_eq!(r2.code, 0);
    assert!(r2.stdout.contains("tolerance 30.0%"));
    assert!(!r2.stdout.contains("FLAG"), "{}", r2.stdout);
}

#[test]
fn changepoints_on_generated_fixture() {
    let (r, v) = run_json(
        &[
            "changepoints",
            "--taskwin",
            &fixture("taskwin.jsonl"),
            "--synth",
            &fixture("synth-mixed.json"),
        ],
        "cp.json",
    );
    println!("{}", r.stdout);
    let threads = v["result"]["threads"].as_array().unwrap();
    assert_eq!(threads.len(), 2);
    for t in threads {
        assert_eq!(t["true_changes"], 2);
        let series = |name: &str| {
            t["series"]
                .as_array()
                .unwrap()
                .iter()
                .find(|s| s["series"] == name)
                .unwrap()
                .clone()
        };
        // Smooth series: both changes found, no false alarm, within ~2 windows.
        for name in ["busy_share", "log_burst_us", "log1p_wakeups_per_s"] {
            let s = series(name);
            assert_eq!(s["missed"], 0, "{s}");
            assert_eq!(s["false_positives"], 0, "{s}");
            assert!(f(&s["max_delay_ms"]) < 300.0, "{s}");
        }
        // Raw per-window cpu share also finds both changes, but slices charged whole at
        // switch-out make it jump (0 .. 2.5) in CPU phases: false alarms are expected
        // and reported, not hidden.
        assert_eq!(series("cpu_share")["missed"], 0);
    }
}

#[test]
fn edge_fixture_warns_loudly_but_works() {
    let (r, v) = run_json(
        &[
            "signatures",
            "--taskwin",
            &fixture("taskwin-edge.jsonl"),
            "--synth",
            &fixture("synth-mixed.json"),
        ],
        "edge.json",
    );
    println!("{}\n{}", r.stdout, r.stderr);
    assert!(r.stdout.contains("!!! WARNING: 2 taskwin record(s) LOST"));
    assert!(r.stderr.contains("LOST 2"));
    assert!(r.stderr.contains("no header"));
    assert!(r.stderr.contains("malformed"));
    assert!(r.stderr.contains("unknown \"type\""));
    assert!(
        r.stderr
            .contains("end line says 4 records, 3 window lines parsed")
    );
    assert_eq!(v["lost"], 2);
    assert!(v["taskwin_header"].is_null());
    let dd = task(&v, 7001);
    assert_eq!(f(&dd["d_share_of_blocked"]), 0.75);
    assert_eq!(dd["exit_seen"], true);
    assert_eq!(dd["bursts_n"], 11);
    // zero-duration window with no histograms: no rates, no panic
    let z = task(&v, 7002);
    assert_eq!(z["windows"], 1);
    assert!(z["cpu_share"].is_null());
    // synth threads never observed are listed with zero windows
    let m = task(&v, 4601);
    assert_eq!(m["windows"], 0);
    assert!(r.stderr.contains("has no taskwin window"));
    // the other subcommands survive it too
    for cmd in [
        vec!["separation", "--taskwin", &fixture("taskwin-edge.jsonl")],
        vec![
            "changepoints",
            "--taskwin",
            &fixture("taskwin-edge.jsonl"),
            "--synth",
            &fixture("synth-mixed.json"),
        ],
        vec![
            "crosscheck",
            "--taskwin",
            &fixture("taskwin-edge.jsonl"),
            "--procstat",
            &fixture("procstat.jsonl"),
        ],
    ] {
        let r = run(&cmd.iter().map(|s| s.as_ref()).collect::<Vec<&str>>());
        assert_eq!(r.code, 0, "{cmd:?}: {}", r.stderr);
    }
}

#[test]
fn usage_and_input_errors() {
    assert_eq!(run(&[]).code, 2);
    assert_eq!(run(&["frobnicate"]).code, 2);
    assert_eq!(run(&["signatures"]).code, 2);
    assert_eq!(run(&["signatures", "--taskwin"]).code, 2);
    assert_eq!(run(&["changepoints", "--taskwin", "x"]).code, 2);
    assert_eq!(run(&["crosscheck", "--taskwin", "x"]).code, 2);
    assert_eq!(
        run(&["signatures", "--taskwin", "/nonexistent/x.jsonl"]).code,
        1
    );
    let h = run(&["--help"]);
    assert_eq!(h.code, 0);
    assert!(h.stdout.contains("changepoints"));
}

// ---------------------------------------------------------------------------
// classify-replay / classify-eval on hand-made taskwin/v2 windows
// ---------------------------------------------------------------------------

/// One CPU-bound thread (tid 10 of process 9), four 100 ms windows fully on CPU, no
/// closed burst (x_burst from open_burst_ns). Expected decision trace computed by hand
/// from ADR 0009 (identical in r1 and r2: no runnable wait):
/// lg(100000)=16525, lg(200000)=17525, lg(300000)=18144, lg(400000)=18525; alpha = 400;
/// e_lburst 16525 -> 16925 -> 17412 -> 17857; unknown until obs = 3 W, then cpu_bound
/// (CPU), then STAY with confidence 250.
fn v2_fixture(last_e_lburst: u64) -> String {
    let ms = 1_000_000u64;
    let rows = [
        (1, "unknown", "CPU", 0, 0, 16525u64),
        (2, "unknown", "CPU", 0, 0, 16925),
        (3, "cpu_bound", "CPU", 0, 1, 17412),
        (4, "cpu_bound", "STAY", 250, 1, last_e_lburst),
    ];
    let mut s = String::from(
        "{\"type\":\"header\",\"schema\":\"aegis.taskwin/v2\",\"window_ns\":100000000}\n",
    );
    for (i, class, rule, conf, chg, elb) in rows {
        let start = 1_000 * ms + (i - 1) * 100 * ms;
        s.push_str(&format!(
            "{{\"type\":\"win\",\"reason\":\"window\",\"pid\":10,\"tgid\":9,\"start_time_ns\":5,\
             \"comm\":\"synth-cpu-0\",\"win_start_ns\":{start},\"win_end_ns\":{},\
             \"cpu_ns\":{},\"wakeups\":0,\"blocked_s_ns\":0,\"blocked_d_ns\":0,\
             \"bursts\":{{\"n\":0,\"sum_ns\":0,\"max_ns\":0,\"hist\":[]}},\
             \"class\":\"{class}\",\"rule\":\"{rule}\",\"confidence\":{conf},\
             \"class_changes\":{chg},\"pending\":0,\"e_cpu\":1000,\"e_wake\":0,\
             \"e_lburst\":{elb},\"e_blk\":0,\"e_dfrac\":0,\"obs_ns\":{},\"open_burst_ns\":{}}}\n",
            start + 100 * ms,
            100 * ms,
            i * 100 * ms,
            i * 100 * ms
        ));
    }
    s.push_str("{\"type\":\"end\",\"records\":4,\"lost\":0}\n");
    s
}

#[test]
fn classify_replay_hand_made_v2_windows() {
    let ok = tmp("v2-ok.jsonl");
    std::fs::write(&ok, v2_fixture(17857)).unwrap();
    for rev in ["rev=1", "rev=2"] {
        let (r, v) = run_json(
            &[
                "classify-replay",
                "--taskwin",
                &ok,
                "--param",
                rev,
                "--windows",
            ],
            &format!("replay-{rev}.json"),
        );
        assert!(
            r.stdout.contains("EQUIVALENCE OK: 4 windows"),
            "{}",
            r.stdout
        );
        assert_eq!(v["result"]["mismatches"], 0);
        let w = &v["result"]["files"][0]["replay"]["windows"][3]["replay"];
        assert_eq!(w["class"], "cpu_bound");
        assert_eq!(w["rule"], "STAY");
        assert_eq!(w["e_lburst"], 17857);
    }
    // one field off by one: detected, exit 3, field named
    let bad = tmp("v2-bad.jsonl");
    std::fs::write(&bad, v2_fixture(17858)).unwrap();
    let r = run(&["classify-replay", "--taskwin", &bad]);
    assert_eq!(r.code, 3, "{}", r.stdout);
    assert!(r.stdout.contains("MISMATCH pid 10"), "{}", r.stdout);
    assert!(r.stdout.contains("[\"e_lburst\"]"), "{}", r.stdout);
    // overridden parameters: not checked, exit 0
    let r = run(&["classify-replay", "--taskwin", &bad, "--param", "alpha=300"]);
    assert_eq!(r.code, 0);
    assert!(r.stdout.contains("NOT CHECKED"), "{}", r.stdout);
    assert!(r.stdout.contains("alpha=300"), "{}", r.stdout);
    assert_eq!(
        run(&["classify-replay", "--taskwin", &ok, "--param", "nope=1"]).code,
        2
    );
}

#[test]
fn classify_eval_hand_made_v2_windows() {
    let tw = tmp("v2-eval.jsonl");
    std::fs::write(&tw, v2_fixture(17857)).unwrap();
    let synth = tmp("v2-eval-synth.json");
    std::fs::write(
        &synth,
        "{\"schema\":\"aegis.synth/v1\",\"kind\":\"cpu-burn\",\"label\":\"cpu-burn\",\"pid\":9,\
         \"start_ns\":1000000000,\"end_ns\":1400000000,\
         \"threads\":[{\"index\":0,\"role\":\"worker\",\"tid\":10}]}\n",
    )
    .unwrap();
    for extra in [&[][..], &["--replay"][..], &["--param", "k=1"][..]] {
        let mut args = vec!["classify-eval", "--taskwin", &tw, "--synth", &synth];
        args.extend_from_slice(extra);
        let (r, v) = run_json(&args, "eval.json");
        let res = &v["result"];
        assert_eq!(res["scores"]["windows"], 4, "{}", r.stdout);
        assert_eq!(res["scores"]["unknown_windows"], 2);
        assert_eq!(res["scores"]["accuracy"], 1.0);
        assert_eq!(res["confusion"]["windows"][2][2], 2);
        assert_eq!(res["steady"]["changes"], 0);
        assert!(r.stdout.contains("SUMMARY acc=100.0%"), "{}", r.stdout);
    }
    assert_eq!(run(&["classify-eval", "--taskwin", &tw]).code, 2);
}

// ---------------------------------------------------------------------------
// predict-eval (hand-written taskwin/v2 fixture with `pred` objects, ADR 0011)
// ---------------------------------------------------------------------------

fn close(v: &Value, x: f64) -> bool {
    (f(v) - x).abs() < 1e-6
}

fn wl<'a>(v: &'a Value, name: &str) -> &'a Value {
    v["result"]["workloads"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["workload"] == name)
        .unwrap_or_else(|| panic!("no workload {name}"))
}

fn ptask(v: &Value, pid: i64) -> &Value {
    v["result"]["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["pid"] == pid)
        .unwrap_or_else(|| panic!("no task {pid}"))
}

#[test]
fn predict_eval_on_pred_fixture() {
    let (r, v) = run_json(
        &[
            "predict-eval",
            "--taskwin",
            &fixture("taskwin-pred.jsonl"),
            "--synth",
            &fixture("synth-mixed.json"),
            "--series",
            "4601",
        ],
        "pred.json",
    );
    println!("{}", r.stdout);
    assert!(r.stderr.is_empty(), "unexpected warnings: {}", r.stderr);
    assert!(r.stdout.contains("no class-mean baseline"), "{}", r.stdout);

    // mixed = tids 4601 + 4602: n 15, sum 2.1 ms, abs [390, 320, 310] us, ape [2400, 2200, 2350].
    let m = &wl(&v, "mixed")["summary"];
    assert_eq!(wl(&v, "mixed")["tasks"], 2);
    assert_eq!(m["status"], "ok");
    assert_eq!(m["n"], 15);
    assert!(close(&m["mean_burst_ns"], 140_000.0));
    let p = m["predictors"].as_array().unwrap();
    assert!(close(&p[0]["mae_ns"], 26_000.0));
    assert!(close(&p[2]["mae_ns"], 310_000.0 / 15.0));
    assert!(close(&p[1]["mae_pct_of_mean"], 100.0 * 320.0 / 2100.0));
    assert!(close(&p[0]["mape_pct"], 16.0));
    assert!(close(&p[2]["mape_pct"], 2350.0 / 150.0));
    // MAE and MAPE disagree on this workload: both are reported.
    assert_eq!(m["best_mae"], "last");
    assert_eq!(m["best_mape"], "ewma500");

    let t1 = &ptask(&v, 4601)["summary"];
    assert_eq!(t1["n"], 10);
    assert_eq!(t1["best_mae"], "last");
    assert_eq!(ptask(&v, 4601)["workload"], "mixed");
    assert_eq!(ptask(&v, 4602)["summary"]["best_mape"], "ewma250");
    // Old-style window (no pred object) and a pred object with zero scored bursts.
    assert_eq!(ptask(&v, 9001)["summary"]["status"], "no_predictor_data");
    assert_eq!(ptask(&v, 9002)["summary"]["status"], "no_scored_bursts");
    assert_eq!(ptask(&v, 9001)["workload"], "other");
    assert_eq!(wl(&v, "other")["summary"]["status"], "no_scored_bursts");
    assert_eq!(v["result"]["overall"]["summary"]["n"], 15);
    assert_eq!(v["result"]["files"][0]["status"], "ok");

    // Series of tid 4601: the prediction at the start of window 2 is window 1's end value.
    let pts = v["result"]["series"]["points"].as_array().unwrap();
    assert_eq!(pts.len(), 2);
    assert_eq!(pts[0]["phase"], "cpu-burn");
    assert!(pts[0]["pred_before_ns"].is_null());
    assert_eq!(pts[1]["pred_before_ns"], 100_000);
    assert_eq!(pts[1]["pred_after_ns"], 190_000);
    assert!(close(&pts[1]["observed_mean_ns"], 200_000.0));
    assert_eq!(pts[1]["phase"], "cpu-burn>interactive");
    assert!(r.stdout.contains("cpu-burn>interactive"), "{}", r.stdout);
}

#[test]
fn predict_eval_old_file_reports_no_predictor_data() {
    let (r, v) = run_json(
        &["predict-eval", "--taskwin", &fixture("taskwin.jsonl")],
        "pred-old.json",
    );
    assert!(r.stdout.contains("no predictor data"), "{}", r.stdout);
    assert!(r.stderr.contains("no predictor data"), "{}", r.stderr);
    assert_eq!(v["result"]["files"][0]["status"], "no_predictor_data");
    assert_eq!(
        v["result"]["overall"]["summary"]["status"],
        "no_predictor_data"
    );
    assert!(v["result"]["overall"]["summary"]["best_mae"].is_null());
}

#[test]
fn predict_eval_usage_errors() {
    assert_eq!(run(&["predict-eval"]).code, 2);
    let r = run(&[
        "predict-eval",
        "--taskwin",
        &fixture("taskwin-pred.jsonl"),
        "--series",
        "abc",
    ]);
    assert_eq!(r.code, 2, "{}", r.stderr);
    let r = run(&[
        "predict-eval",
        "--taskwin",
        &fixture("taskwin-pred.jsonl"),
        "--series",
        "12345",
    ]);
    assert_eq!(r.code, 0);
    assert!(r.stderr.contains("no window for this tid"), "{}", r.stderr);
}
