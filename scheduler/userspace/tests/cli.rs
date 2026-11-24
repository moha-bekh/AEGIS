//! Integration tests of the aegis-sched binary. All unprivileged: nothing is ever loaded
//! (the kernel would refuse anyway: kernel.unprivileged_bpf_disabled=2).

use std::process::{Command, Output};

fn aegis(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_aegis-sched"))
        .args(args)
        .output()
        .expect("spawn aegis-sched")
}

fn is_root() -> bool {
    unsafe { libc::geteuid() == 0 }
}

#[test]
fn check_passes_on_this_host() {
    let o = aegis(&["check", "--json"]);
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert!(o.status.success(), "{v:#}");
    assert_eq!(v["failures"], 0);
}

#[test]
fn dry_run_is_partial_and_applies_config() {
    let o = aegis(&[
        "start",
        "--dry-run",
        "--slice-us",
        "3000",
        "--watchdog-ms",
        "2000",
        "--fifo",
    ]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    let p = &v["prepared"];
    let partial = p["switch_partial_btf"].as_u64().unwrap();
    assert_ne!(partial, 0);
    assert_eq!(
        p["ops_flags"].as_u64().unwrap() & partial,
        partial,
        "SWITCH_PARTIAL must be set"
    );
    assert_eq!(p["switch_partial_compiled"], p["switch_partial_btf"]);
    assert_eq!(p["slice_ns"], 3_000_000);
    assert_eq!(p["timeout_ms"], 2000);
    assert_eq!(p["fifo"], true);
    assert_eq!(p["ops_name"], "aegis");
    // 14 struct_ops programs since Phase 06 (ops.tick, ADR 0010 r1), plus the scx library's
    // fentry `scx_lib_init_probe` since the v7.3.5 headers (left unattached: with
    // CONFIG_PREEMPT_RCU=y, is_migration_disabled() never reads the flag it sets), plus the
    // two --futex-boost fentry programs (SERVER-02 L1; loaded and attached only with the option)
    let progs = p["programs"].as_array().unwrap();
    assert_eq!(progs.len(), 17);
    assert!(progs.iter().any(|x| x == "scx_lib_init_probe"));
    assert!(progs.iter().any(|x| x == "aegis_futex_wait"));
    assert!(String::from_utf8_lossy(&o.stderr).contains("nothing was loaded"));
}

#[test]
fn invalid_configs_are_rejected_before_anything() {
    for args in [
        &["start", "--dry-run", "--slice-us", "10"][..],
        &["start", "--dry-run", "--slice-us", "200000"],
        &["start", "--dry-run", "--duration", "0"],
        &["start", "--dry-run", "--duration", "3601"],
        &["start", "--dry-run", "--watchdog-ms", "60000"],
    ] {
        let o = aegis(args);
        assert!(!o.status.success(), "{args:?} should fail");
    }
}

#[test]
fn start_refuses_without_root() {
    if is_root() {
        return; // never load from the test suite
    }
    let o = aegis(&["start", "--duration", "1"]);
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("requires root"));
}

#[test]
fn status_works_unprivileged() {
    let dir = tempfile::tempdir().unwrap();
    let o = aegis(&[
        "status",
        "--json",
        "--run-dir",
        dir.path().to_str().unwrap(),
    ]);
    assert!(o.status.success());
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert!(v["sched_ext"]["state"].is_string());
    assert_eq!(v["census"]["violations"], 0);
    assert!(v["loader_pid"].is_null());
}

#[test]
fn stop_without_loader_fails_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let o = aegis(&["stop", "--run-dir", dir.path().to_str().unwrap()]);
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("no pid file"));
}

#[test]
fn run_enrolls_command_in_sched_ext() {
    let o = aegis(&[
        "run",
        "--",
        "sh",
        "-c",
        "awk '/^policy/{print $NF}' /proc/$$/sched",
    ]);
    assert!(o.status.success());
    assert_eq!(String::from_utf8_lossy(&o.stdout).trim(), "7");
}

/// `--switch-all` must be refused on the bare-metal development host, with or without the
/// environment opt-in (vmguard.rs), even for a dry run that loads nothing.
#[test]
fn switch_all_is_refused_on_this_host() {
    let in_vm = std::fs::read_to_string("/proc/cpuinfo")
        .unwrap_or_default()
        .lines()
        .any(|l| l.starts_with("flags") && l.split_whitespace().any(|w| w == "hypervisor"));
    if in_vm {
        return; // the VM matrix exercises the accepting path
    }
    for env in [None, Some("vm"), Some("1")] {
        let mut c = Command::new(env!("CARGO_BIN_EXE_aegis-sched"));
        c.args(["start", "--dry-run", "--switch-all"]);
        match env {
            Some(v) => c.env("AEGIS_ALLOW_SWITCH_ALL", v),
            None => c.env_remove("AEGIS_ALLOW_SWITCH_ALL"),
        };
        let o = c.output().expect("spawn aegis-sched");
        let err = String::from_utf8_lossy(&o.stderr);
        assert!(
            !o.status.success(),
            "env {env:?}: switch-all accepted: {err}"
        );
        assert!(err.contains("--switch-all refused"), "env {env:?}: {err}");
        assert!(o.stdout.is_empty(), "nothing must be prepared");
    }
}

/// ADR 0013: the default profile is P10; `--profile p04` restores the Phase 04/06 behaviour.
#[test]
fn profiles_p10_default_and_p04() {
    let cfg = |args: &[&str]| -> serde_json::Value {
        let mut a = vec!["start", "--dry-run"];
        a.extend_from_slice(args);
        let o = aegis(&a);
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
        v["config"].clone()
    };
    let d = cfg(&[]);
    assert_eq!(d["feat_slices"], false);
    assert_eq!(d["feat_fast_select"], true);
    assert_eq!(d["feat_victim_local"], true);
    assert_eq!(d["lat_timer_ns"], 250_000);
    assert_eq!(d["clamp_head_pm"], 30);
    assert_eq!(d["migration_stats"], false);
    assert_eq!(d["local_dispatch"], false);
    let local = cfg(&["--local-dispatch"]);
    assert_eq!(local["local_dispatch"], true);
    assert!(
        !aegis(&["start", "--dry-run", "--no-classify", "--local-dispatch"])
            .status
            .success()
    );
    assert!(
        !aegis(&[
            "start",
            "--dry-run",
            "--policy",
            "simple",
            "--local-dispatch"
        ])
        .status
        .success()
    );
    // Phase 12 variants: implied by p10 since ADR 0024 (with --wake-llc), off with --no-wake-llc
    assert_eq!(d["local_dispatch_batch"], true);
    assert_eq!(d["llc_batch"], true);
    assert_eq!(d["wake_llc"], true);
    let off = cfg(&["--no-wake-llc"]);
    assert_eq!(off["local_dispatch_batch"], false);
    assert_eq!(off["llc_batch"], false);
    assert_eq!(off["wake_llc"], false);
    assert_eq!(cfg(&["--no-dsqs"])["llc_batch"], false);
    let a = cfg(&["--no-wake-llc", "--local-dispatch-batch"]);
    assert_eq!(a["local_dispatch_batch"], true);
    assert_eq!(a["local_dispatch"], false);
    let b = cfg(&["--no-wake-llc", "--llc-batch"]);
    assert_eq!(b["llc_batch"], true);
    assert_eq!(b["local_dispatch_batch"], false);
    let ab = cfg(&["--llc-batch", "--local-dispatch-batch"]);
    assert_eq!(ab["llc_batch"], true);
    assert_eq!(ab["local_dispatch_batch"], true);
    for bad in [
        &["--no-classify", "--local-dispatch-batch"][..],
        &["--policy", "simple", "--local-dispatch-batch"][..],
        &["--policy", "simple", "--llc-batch"][..],
        &["--no-dsqs", "--llc-batch"][..],
    ] {
        let mut a = vec!["start", "--dry-run"];
        a.extend_from_slice(bad);
        assert!(!aegis(&a).status.success(), "{bad:?} must be refused");
    }
    let instrumented = cfg(&["--migration-stats"]);
    assert_eq!(instrumented["migration_stats"], true);
    assert!(
        !aegis(&["start", "--dry-run", "--no-classify", "--migration-stats"])
            .status
            .success()
    );
    let p = cfg(&["--profile", "p04"]);
    assert_eq!(p["feat_slices"], true);
    assert_eq!(p["feat_fast_select"], false);
    assert_eq!(p["feat_victim_local"], false);
    assert_eq!(p["lat_timer_ns"], 0);
    assert_eq!(p["clamp_head_pm"], 0);
    let o = cfg(&["--lat-timer-us", "0", "--clamp-head-pm", "0"]);
    assert_eq!(o["lat_timer_ns"], 0);
    assert_eq!(o["clamp_head_pm"], 0);
    let s = cfg(&["--policy", "simple", "--no-classify"]);
    assert_eq!(s["feat_victim_local"], false);
    assert_eq!(s["lat_timer_ns"], 0);
    assert!(
        !aegis(&["start", "--dry-run", "--profile", "p99"])
            .status
            .success()
    );
}

#[test]
fn progress_guard_is_opt_in_and_bounded() {
    let cfg = |args: &[&str]| -> serde_json::Value {
        let mut a = vec!["start", "--dry-run"];
        a.extend_from_slice(args);
        let o = aegis(&a);
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
        v["config"].clone()
    };
    let d = cfg(&[]);
    assert_eq!(d["progress_guard"], false);
    assert_eq!(d["progress_guard_window"], 5);
    let g = cfg(&["--progress-guard", "--progress-guard-window", "10"]);
    assert_eq!(g["progress_guard"], true);
    assert_eq!(g["progress_guard_window"], 10);
    for w in ["1", "61"] {
        assert!(
            !aegis(&[
                "start",
                "--dry-run",
                "--progress-guard",
                "--progress-guard-window",
                w
            ])
            .status
            .success(),
            "window {w} must be refused"
        );
    }
}
