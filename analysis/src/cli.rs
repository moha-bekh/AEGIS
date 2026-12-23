//! Command-line front end: argument parsing, human tables on stdout, `--json OUT`.

use crate::changepoints::{SERIES, changepoints};
use crate::crosscheck::{self, crosscheck};
use crate::input::{Procstat, Synth, Taskwin, group_by_task};
use crate::separation::separation;
use crate::tasks::{Label, TaskSig, WINDOW_METRICS, signatures, synth_labels};
use crate::util::{Table, fmt_opt};
use serde::Serialize;
use serde_json::{Value, json};

mod classify_cmd;
mod learn_cmd;
mod predict_cmd;
use classify_cmd::{cmd_classify_eval, cmd_classify_replay};
use predict_cmd::cmd_predict_eval;

pub const USAGE: &str = "\
usage: aegis-analyze <COMMAND> [options]
commands:
  signatures   --taskwin F.jsonl [--synth F.json ...] [--labeled-only]
               per-task aggregate of all windows (cpu share, bursts, wake latency, ...)
  separation   --taskwin F.jsonl [--synth F.json ...] [--min-window D] [--min-n N]
               per metric and pair of labeled kinds: do the distributions separate?
  crosscheck   --taskwin F.jsonl --procstat F.jsonl [--tolerance 0.05]
               [--min-ns N] [--min-count N] [--max-edge 0.2]
               BPF counters vs procfs (schedstat/status) per tid
  changepoints --taskwin F.jsonl --synth MIXED.json [--lambda-scale X] [--min-window D]
               Page-Hinkley on per-window series of mixed threads vs true phase changes
  classify-replay --taskwin F.jsonl [--taskwin F2 ...] [--param NAME=V ...] [--windows]
               replay the ADR 0009 classifier on taskwin/v2 windows; with default
               parameters, check bit-exact equivalence with the BPF decision trace
  classify-eval --taskwin F.jsonl ... --synth F.json ... [--param NAME=V ...] [--replay]
               [--cpu-comm NAME ...]
               classifier decisions vs synth ground truth: confusion, precision/recall,
               warm-up, transition rate, reaction delay and oscillations on mixed;
               BPF classes by default, replayed ones with --param or --replay;
               --cpu-comm NAME: also evaluate threads named NAME (not in a synth
               file, e.g. stress-ng-cpu hogs) as cpu_bound (variant comm:NAME)
  predict-eval --taskwin F.jsonl ... [--synth F.json ...] [--series TID]
               burst predictor scores (ADR 0011, taskwin/v2 `pred` objects): per task,
               per workload and overall, scored bursts, MAE (ns, % of mean burst) and
               MAPE of ewma250 / ewma500 / last value, best predictor; --series TID:
               per-window alpha-500 prediction vs observed mean burst of one thread;
               files without `pred` objects are reported as 'no predictor data'
  learn        --taskwin F.jsonl ... | --taskwin-list LIST  [see `learn --help`]
               Phase 15: learned LAT/non-LAT integer tree vs classifier r3 (labels from
               the next window, leave-one-workload-out), C/Rust codegen, bit-exact checks
  --param names: window_ns alpha k min_obs io_d.blk io_d.dfrac cpu.cpu cpu.lburst
               int.lburst int.wake slp.blk slp.wake stay_cpu.cpu stay_cpu.lburst
               stay_int.lburst stay_int.wake stay_slp.d_blk stay_slp.d_dfrac
               stay_slp.blk stay_slp.wake (ADR 0009 r1 defaults; lburst in lg units)
common:
  --json OUT   also write machine-readable results to OUT
Durations: ns/us/ms/s suffix (bare number = ns).
Warnings (missing header, lost records, malformed lines) go to stderr and into the JSON.
Exit: 0 ok, 1 input error, 2 usage error, 3 equivalence check failed.";

#[derive(Debug, Default)]
struct Args {
    taskwin: Vec<String>,
    params: Vec<String>,
    cpu_comm: Vec<String>,
    windows: bool,
    replay: bool,
    synth: Vec<String>,
    procstat: Option<String>,
    json: Option<String>,
    labeled_only: bool,
    min_window_ns: Option<u64>,
    min_n: usize,
    tolerance: f64,
    min_ns: f64,
    min_count: f64,
    max_edge: f64,
    lambda_scale: f64,
    series: Option<i64>,
}

pub fn parse_duration_ns(s: &str) -> Result<u64, String> {
    let s = s.trim();
    let (num, mult) = if let Some(n) = s.strip_suffix("ns") {
        (n, 1.0)
    } else if let Some(n) = s.strip_suffix("us") {
        (n, 1e3)
    } else if let Some(n) = s.strip_suffix("ms") {
        (n, 1e6)
    } else if let Some(n) = s.strip_suffix('s') {
        (n, 1e9)
    } else {
        (s, 1.0)
    };
    let v: f64 = num.parse().map_err(|_| format!("bad duration {s:?}"))?;
    if !v.is_finite() || v < 0.0 {
        return Err(format!("bad duration {s:?}"));
    }
    Ok((v * mult).round() as u64)
}

fn parse_args(rest: &[String]) -> Result<Args, String> {
    let mut a = Args {
        min_n: 5,
        tolerance: crosscheck::Options::default().tolerance,
        min_ns: crosscheck::Options::default().min_ns,
        min_count: crosscheck::Options::default().min_count,
        max_edge: crosscheck::Options::default().max_edge,
        lambda_scale: 1.0,
        ..Default::default()
    };
    let mut it = rest.iter();
    while let Some(flag) = it.next() {
        match flag.as_str() {
            "--labeled-only" => {
                a.labeled_only = true;
                continue;
            }
            "--windows" => {
                a.windows = true;
                continue;
            }
            "--replay" => {
                a.replay = true;
                continue;
            }
            _ => {}
        }
        let val = it.next().ok_or_else(|| format!("{flag} needs a value"))?;
        let num = |v: &str| -> Result<f64, String> {
            v.parse::<f64>()
                .ok()
                .filter(|x| x.is_finite() && *x >= 0.0)
                .ok_or_else(|| format!("bad value for {flag}: {v}"))
        };
        match flag.as_str() {
            "--taskwin" => a.taskwin.push(val.clone()),
            "--param" => a.params.push(val.clone()),
            "--cpu-comm" => a.cpu_comm.push(val.clone()),
            "--synth" => a.synth.push(val.clone()),
            "--procstat" => a.procstat = Some(val.clone()),
            "--json" => a.json = Some(val.clone()),
            "--min-window" => a.min_window_ns = Some(parse_duration_ns(val)?),
            "--min-n" => {
                a.min_n = val
                    .parse()
                    .ok()
                    .filter(|n| *n >= 2)
                    .ok_or("--min-n must be an integer >= 2")?
            }
            "--series" => {
                a.series = Some(
                    val.parse()
                        .ok()
                        .filter(|t: &i64| *t > 0)
                        .ok_or("--series takes a thread id (integer > 0)")?,
                )
            }
            "--tolerance" => a.tolerance = num(val)?,
            "--min-ns" => a.min_ns = num(val)?,
            "--min-count" => a.min_count = num(val)?,
            "--max-edge" => a.max_edge = num(val)?,
            "--lambda-scale" => {
                a.lambda_scale = num(val)?;
                if a.lambda_scale == 0.0 {
                    return Err("--lambda-scale must be > 0".into());
                }
            }
            _ => return Err(format!("unknown option {flag}")),
        }
    }
    Ok(a)
}

/// Entry point; returns the process exit code.
pub fn run(args: &[String]) -> i32 {
    let Some(cmd) = args.first() else {
        eprintln!("{USAGE}");
        return 2;
    };
    if cmd == "-h" || cmd == "--help" {
        println!("{USAGE}");
        return 0;
    }
    if cmd == "learn" {
        return match learn_cmd::cmd_learn(&args[1..]) {
            Ok(()) => 0,
            Err(CmdError::Usage(e)) if e == "help" => {
                println!("{}", learn_cmd::LEARN_USAGE);
                0
            }
            Err(CmdError::Usage(e)) => {
                eprintln!("aegis-analyze: {e}\n{}", learn_cmd::LEARN_USAGE);
                2
            }
            Err(CmdError::Input(e)) => {
                eprintln!("aegis-analyze: {e}");
                1
            }
            Err(CmdError::Check(e)) => {
                eprintln!("aegis-analyze: {e}");
                3
            }
        };
    }
    let a = match parse_args(&args[1..]) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("aegis-analyze: {e}\n{USAGE}");
            return 2;
        }
    };
    let res = match cmd.as_str() {
        "signatures" => cmd_signatures(&a),
        "separation" => cmd_separation(&a),
        "crosscheck" => cmd_crosscheck(&a),
        "changepoints" => cmd_changepoints(&a),
        "classify-replay" => cmd_classify_replay(&a),
        "classify-eval" => cmd_classify_eval(&a),
        "predict-eval" => cmd_predict_eval(&a),
        _ => {
            eprintln!("aegis-analyze: unknown command {cmd}\n{USAGE}");
            return 2;
        }
    };
    match res {
        Ok(()) => 0,
        Err(CmdError::Usage(e)) => {
            eprintln!("aegis-analyze: {e}\n{USAGE}");
            2
        }
        Err(CmdError::Input(e)) => {
            eprintln!("aegis-analyze: {e}");
            1
        }
        Err(CmdError::Check(e)) => {
            eprintln!("aegis-analyze: {e}");
            3
        }
    }
}

enum CmdError {
    Usage(String),
    Input(String),
    /// A check failed (classify-replay equivalence): exit code 3.
    Check(String),
}

impl From<String> for CmdError {
    fn from(e: String) -> Self {
        CmdError::Input(e)
    }
}

struct Loaded {
    tw: Taskwin,
    synths: Vec<Synth>,
    warnings: Vec<String>,
}

fn load(a: &Args, need_synth: bool) -> Result<Loaded, CmdError> {
    let path = match a.taskwin.as_slice() {
        [] => return Err(CmdError::Usage("--taskwin is required".into())),
        [p] => p.as_str(),
        _ => {
            return Err(CmdError::Usage(
                "this command takes exactly one --taskwin".into(),
            ));
        }
    };
    if need_synth && a.synth.len() != 1 {
        return Err(CmdError::Usage(
            "exactly one --synth MIXED.json is required".into(),
        ));
    }
    let tw = Taskwin::load(path)?;
    let mut warnings = tw.warnings.clone();
    let mut synths = Vec::new();
    for p in &a.synth {
        let (s, w) = Synth::load(p)?;
        warnings.extend(w);
        synths.push(s);
    }
    for w in &warnings {
        eprintln!("aegis-analyze: warning: {w}");
    }
    if tw.lost() > 0 {
        // Also on stdout: a table without this line must not be mistaken for complete data.
        println!(
            "!!! WARNING: {} taskwin record(s) LOST: totals below are underestimates",
            tw.lost()
        );
    }
    if tw.windows.is_empty() {
        eprintln!("aegis-analyze: warning: {path}: no window records");
    }
    Ok(Loaded {
        tw,
        synths,
        warnings,
    })
}

fn envelope(cmd: &str, a: &Args, l: Option<&Loaded>, warnings: &[String], result: Value) -> Value {
    json!({
        "tool": "aegis-analyze",
        "version": env!("CARGO_PKG_VERSION"),
        "command": cmd,
        "inputs": {
            "taskwin": match a.taskwin.as_slice() {
                [] => Value::Null,
                [p] => json!(p),
                many => json!(many),
            },
            "synth": a.synth,
            "procstat": a.procstat,
        },
        "taskwin_header": l.and_then(|l| l.tw.header.clone()),
        "taskwin_end": l.and_then(|l| l.tw.end.clone()),
        "lost": l.map_or(0, |l| l.tw.lost()),
        "warnings": warnings,
        "result": result,
    })
}

fn write_json(a: &Args, v: &Value) -> Result<(), CmdError> {
    if let Some(p) = &a.json {
        let s = serde_json::to_string_pretty(v).map_err(|e| e.to_string())?;
        std::fs::write(p, s + "\n").map_err(|e| format!("cannot write {p}: {e}"))?;
    }
    Ok(())
}

fn to_value<T: Serialize>(t: &T) -> Value {
    serde_json::to_value(t).unwrap_or(Value::Null)
}

fn label_str(l: &Option<Label>) -> String {
    match l {
        Some(l) if l.role == "worker" => l.kind.clone(),
        Some(l) => format!("{}/{}", l.kind, l.role),
        None => "-".into(),
    }
}

// ---------------------------------------------------------------------------
// signatures
// ---------------------------------------------------------------------------

fn cmd_signatures(a: &Args) -> Result<(), CmdError> {
    let l = load(a, false)?;
    let mut sigs = signatures(&l.tw.windows, &l.synths);
    if a.labeled_only {
        sigs.retain(|s| s.label.is_some());
    }
    sigs.sort_by(|x, y| {
        (
            x.label.is_none(),
            x.label.as_ref().map(|l| l.kind.clone()),
            x.pid,
        )
            .cmp(&(
                y.label.is_none(),
                y.label.as_ref().map(|l| l.kind.clone()),
                y.pid,
            ))
    });
    print!("{}", signatures_table(&sigs));
    let mut warnings = l.warnings.clone();
    for s in &sigs {
        if s.overlapping_windows > 0 {
            let w = format!(
                "task pid={} start={} has {} overlapping window(s)",
                s.pid, s.start_time_ns, s.overlapping_windows
            );
            eprintln!("aegis-analyze: warning: {w}");
            warnings.push(w);
        }
        if s.windows == 0 {
            let w = format!(
                "synth thread tid={} ({}) has no taskwin window",
                s.pid,
                label_str(&s.label)
            );
            eprintln!("aegis-analyze: warning: {w}");
            warnings.push(w);
        }
    }
    let v = envelope(
        "signatures",
        a,
        Some(&l),
        &warnings,
        json!({ "tasks": to_value(&sigs) }),
    );
    write_json(a, &v)
}

pub fn signatures_table(sigs: &[TaskSig]) -> String {
    let mut t = Table::new(&[
        "task", "label", "win", "cpu%", "bursts", "b.mean", "b.p50", "b.p90", "b.p99", "wl.p50",
        "wl.p99", "rq%", "rq.p99", "blk%", "S:D", "wk/s", "vol/s", "invol/s", "mig/s",
    ])
    .left_align(&[0, 1]);
    for s in sigs {
        let pct = |v: Option<f64>| fmt_opt(v.map(|x| 100.0 * x), 1);
        let sd = match (s.s_share_of_blocked, s.d_share_of_blocked) {
            (Some(x), Some(y)) => format!("{:.0}:{:.0}", 100.0 * x, 100.0 * y),
            _ => "-".into(),
        };
        let name = if s.comm.is_empty() {
            format!("tid {}", s.pid)
        } else {
            format!("{} ({})", s.comm, s.pid)
        };
        t.row(vec![
            name,
            label_str(&s.label),
            s.windows.to_string(),
            pct(s.cpu_share),
            s.bursts_n.to_string(),
            fmt_opt(s.burst_mean_us, 1),
            fmt_opt(s.burst_p50_us, 1),
            fmt_opt(s.burst_p90_us, 1),
            fmt_opt(s.burst_p99_us, 1),
            fmt_opt(s.wake_lat_p50_us, 1),
            fmt_opt(s.wake_lat_p99_us, 1),
            pct(s.rq_wait_share),
            fmt_opt(s.rq_wait_p99_us, 1),
            pct(s.blocked_share),
            sd,
            fmt_opt(s.wakeups_per_s, 1),
            fmt_opt(s.vol_per_s, 1),
            fmt_opt(s.invol_per_s, 1),
            fmt_opt(s.migrations_per_s, 1),
        ]);
    }
    format!(
        "{}units: b.* = CPU burst (us, p50/p90/p99 estimated from log2 histograms), \
         wl = wakeup latency (us), rq.p99 = runnable wait (us), blk% = blocked S+D / observed \
         time, S:D = sleep split (%), rates per second of observed window time\n",
        t.render()
    )
}

// ---------------------------------------------------------------------------
// separation
// ---------------------------------------------------------------------------

fn cmd_separation(a: &Args) -> Result<(), CmdError> {
    let l = load(a, false)?;
    let labels = synth_labels(&l.synths);
    let groups = group_by_task(&l.tw.windows);
    let mut tasks = Vec::new();
    for (id, wins) in &groups {
        let comm = wins
            .iter()
            .rev()
            .find(|w| !w.comm.is_empty())
            .map_or("", |w| w.comm.as_str());
        let label = labels
            .get(&(id.tgid, id.pid))
            .or_else(|| labels.get(&(0, id.pid)))
            .cloned()
            .or_else(|| crate::tasks::label_from_comm(comm));
        if let Some(label) = label {
            tasks.push((label, wins.clone()));
        }
    }
    let default_min =
        l.tw.header
            .as_ref()
            .map(|h| h.window_ns / 2)
            .filter(|w| *w > 0)
            .unwrap_or(50_000_000);
    let min_window = a.min_window_ns.unwrap_or(default_min);
    let sep = separation(&tasks, min_window, a.min_n);

    println!(
        "labeled tasks: {}  kinds: {}  min window: {:.1} ms  min n: {}  short windows excluded: {}",
        tasks.len(),
        sep.kinds.len(),
        min_window as f64 / 1e6,
        sep.min_n,
        sep.windows_excluded_short
    );
    println!("\nPer-kind distributions of per-window values: p10 / p50 / p90  [n windows]");
    let mut head = vec!["metric"];
    let kinds: Vec<&String> = sep.kinds.keys().collect();
    head.extend(kinds.iter().map(|k| k.as_str()));
    let mut t = Table::new(&head);
    for (m, _) in WINDOW_METRICS {
        let mut row = vec![m.to_string()];
        for k in &kinds {
            let d = &sep.kinds[*k][m];
            row.push(if d.n == 0 {
                "-".into()
            } else {
                format!(
                    "{} / {} / {} [{}]",
                    fmt_g(d.p10),
                    fmt_g(d.p50),
                    fmt_g(d.p90),
                    d.n
                )
            });
        }
        t.row(row);
    }
    print!("{}", t.render());

    println!(
        "\nSeparation matrix (SEP = [p10,p90] ranges disjoint, ovl = overlap, xR = ratio of medians)"
    );
    let mut head = vec!["metric"];
    let pair_names: Vec<String> = sep
        .pairs
        .iter()
        .map(|p| format!("{}|{}", p.a, p.b))
        .collect();
    head.extend(pair_names.iter().map(String::as_str));
    let mut t = Table::new(&head);
    for (i, (m, _)) in WINDOW_METRICS.iter().enumerate() {
        let mut row = vec![m.to_string()];
        row.extend(sep.pairs.iter().map(|p| p.metrics[i].cell()));
        t.row(row);
    }
    print!("{}", t.render());
    println!("\nVerdicts:");
    for p in &sep.pairs {
        println!("  {:>11} vs {:<11} {}", p.a, p.b, p.verdict);
    }
    if sep.kinds.contains_key("mixed") {
        println!(
            "  note: 'mixed' alternates cpu-burn/interactive phases; its pooled windows are \
             bimodal and are expected to overlap both."
        );
    }
    let v = envelope(
        "separation",
        a,
        Some(&l),
        &l.warnings,
        json!({
            "method": "per-window values pooled per kind; separated iff [p10,p90] disjoint; ratio = larger/smaller median",
            "metric_definitions": WINDOW_METRICS.iter().map(|(m, d)| json!({"metric": m, "definition": d})).collect::<Vec<_>>(),
            "separation": to_value(&sep),
        }),
    );
    write_json(a, &v)
}

/// Short general-purpose number formatting for mixed-scale tables.
fn fmt_g(v: Option<f64>) -> String {
    match v {
        None => "-".into(),
        Some(0.0) => "0".into(),
        Some(x) if x.abs() >= 1000.0 => format!("{x:.0}"),
        Some(x) if x.abs() >= 10.0 => format!("{x:.1}"),
        Some(x) if x.abs() >= 0.01 => format!("{x:.3}"),
        Some(x) => format!("{x:.1e}"),
    }
}

// ---------------------------------------------------------------------------
// crosscheck
// ---------------------------------------------------------------------------

fn cmd_crosscheck(a: &Args) -> Result<(), CmdError> {
    let pp = a
        .procstat
        .as_deref()
        .ok_or_else(|| CmdError::Usage("--procstat is required".into()))?;
    let l = load(a, false)?;
    let ps = Procstat::load(pp)?;
    for w in &ps.warnings {
        eprintln!("aegis-analyze: warning: {w}");
    }
    let mut warnings = l.warnings.clone();
    warnings.extend(ps.warnings.iter().cloned());
    let opt = crosscheck::Options {
        tolerance: a.tolerance,
        min_ns: a.min_ns,
        min_count: a.min_count,
        max_edge: a.max_edge,
    };
    let cc = crosscheck(&l.tw, &ps, opt);
    println!(
        "procstat: pid {} interval {} samples {}  tolerance {:.1}%  floors: {:.0} ns, {:.0} events  max edge {:.0}%",
        ps.pid.map_or("?".into(), |p| p.to_string()),
        ps.interval_ns
            .map_or("?".into(), |i| format!("{:.1} ms", i as f64 / 1e6)),
        ps.samples.len(),
        100.0 * cc.tolerance,
        cc.min_ns,
        cc.min_count,
        100.0 * cc.max_edge
    );
    let mut t = Table::new(&[
        "tid", "comm", "metric", "bpf", "procfs", "rel.err%", "edge%", "status",
    ])
    .left_align(&[1, 2, 7]);
    for tc in &cc.tids {
        if tc.metrics.is_empty() {
            t.row(vec![
                tc.tid.to_string(),
                tc.comm.clone(),
                "-".into(),
                "-".into(),
                "-".into(),
                "-".into(),
                "-".into(),
                tc.note.clone().unwrap_or_default(),
            ]);
            continue;
        }
        for m in &tc.metrics {
            t.row(vec![
                tc.tid.to_string(),
                tc.comm.clone(),
                m.bpf_field.to_string(),
                format!("{:.0}", m.bpf),
                format!("{:.0}", m.procfs),
                fmt_opt(m.rel_err.map(|e| 100.0 * e), 2),
                fmt_opt(m.edge_fraction.map(|e| 100.0 * e), 1),
                m.status.to_string(),
            ]);
        }
        if let Some(n) = &tc.note {
            println!("note tid {}: {n}", tc.tid);
        }
    }
    print!("{}", t.render());
    println!(
        "compared: {}  flagged (> {:.1}%): {}  (edge% = share of the BPF value pro-rated from \
         partially covered windows; 'small' and 'edge' rows are not judged)",
        cc.compared,
        100.0 * cc.tolerance,
        cc.flagged
    );
    let v = envelope(
        "crosscheck",
        a,
        Some(&l),
        &warnings,
        json!({
            "procstat_pid": ps.pid,
            "procstat_interval_ns": ps.interval_ns,
            "procstat_samples": ps.samples.len(),
            "procstat_end_reason": ps.end_reason,
            "crosscheck": to_value(&cc),
        }),
    );
    write_json(a, &v)
}

// ---------------------------------------------------------------------------
// changepoints
// ---------------------------------------------------------------------------

fn cmd_changepoints(a: &Args) -> Result<(), CmdError> {
    let l = load(a, true)?;
    let synth = &l.synths[0];
    let mut warnings = l.warnings.clone();
    if synth.kind != "mixed" {
        let w = format!(
            "synth kind is {:?}, not \"mixed\": no phase changes expected",
            synth.kind
        );
        eprintln!("aegis-analyze: warning: {w}");
        warnings.push(w);
    }
    let min_window = a.min_window_ns.unwrap_or(10_000_000);
    let res = changepoints(&l.tw.windows, synth, a.lambda_scale, min_window);
    println!(
        "Page-Hinkley (two-sided), lambda scale {}, windows shorter than {:.1} ms skipped",
        a.lambda_scale,
        min_window as f64 / 1e6
    );
    for d in &SERIES {
        println!(
            "  {:<20} delta={} lambda={}  ({})",
            d.name,
            d.delta,
            d.lambda * a.lambda_scale,
            d.definition
        );
    }
    let mut t = Table::new(&[
        "tid",
        "series",
        "win",
        "true",
        "hit",
        "missed",
        "FP",
        "delay.mean",
        "delay.max",
    ])
    .left_align(&[1]);
    for r in &res {
        if let Some(n) = &r.note {
            println!("note tid {}: {n}", r.tid);
        }
        for s in &r.series {
            t.row(vec![
                r.tid.to_string(),
                s.series.to_string(),
                r.windows.to_string(),
                r.true_changes.to_string(),
                (r.true_changes - s.missed).to_string(),
                s.missed.to_string(),
                s.false_positives.to_string(),
                fmt_opt(s.mean_delay_ms, 1),
                fmt_opt(s.max_delay_ms, 1),
            ]);
        }
    }
    print!("{}", t.render());
    println!("delays in ms from the thread's real phase change to the end of the alarming window");
    for r in &res {
        for s in &r.series {
            let det: Vec<String> = s
                .detections
                .iter()
                .map(|d| {
                    let rel = (d.t_ns as f64 - synth.start_ns as f64) / 1e6;
                    format!(
                        "{rel:.0}ms{}{}",
                        match d.direction {
                            crate::changepoints::Direction::Increase => "+",
                            crate::changepoints::Direction::Decrease => "-",
                        },
                        if d.matched_change.is_none() {
                            "(FP)"
                        } else {
                            ""
                        }
                    )
                })
                .collect();
            println!(
                "  tid {} {:<20} alarms (ms after start): {}",
                r.tid,
                s.series,
                if det.is_empty() {
                    "none".into()
                } else {
                    det.join(" ")
                }
            );
        }
    }
    let v = envelope(
        "changepoints",
        a,
        Some(&l),
        &warnings,
        json!({
            "detector": "page-hinkley two-sided, reset on alarm",
            "lambda_scale": a.lambda_scale,
            "min_window_ns": min_window,
            "synth_start_ns": synth.start_ns,
            "series_definitions": SERIES.iter().map(|d| json!({"series": d.name, "definition": d.definition, "delta": d.delta, "lambda": d.lambda * a.lambda_scale})).collect::<Vec<_>>(),
            "threads": to_value(&res),
        }),
    );
    write_json(a, &v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations() {
        assert_eq!(parse_duration_ns("50ms").unwrap(), 50_000_000);
        assert_eq!(parse_duration_ns("1.5s").unwrap(), 1_500_000_000);
        assert_eq!(parse_duration_ns("10us").unwrap(), 10_000);
        assert_eq!(parse_duration_ns("7").unwrap(), 7);
        assert!(parse_duration_ns("x").is_err());
        assert!(parse_duration_ns("-1ms").is_err());
    }

    #[test]
    fn args_rejected() {
        let v = |s: &str| s.split_whitespace().map(String::from).collect::<Vec<_>>();
        assert!(parse_args(&v("--bogus 1")).is_err());
        assert!(parse_args(&v("--taskwin")).is_err());
        assert!(parse_args(&v("--min-n 1")).is_err());
        assert!(parse_args(&v("--lambda-scale 0")).is_err());
        assert!(parse_args(&v("--tolerance -1")).is_err());
        let a = parse_args(&v("--taskwin a --synth b --synth c --labeled-only")).unwrap();
        assert_eq!(a.synth.len(), 2);
        assert!(a.labeled_only);
    }
}
