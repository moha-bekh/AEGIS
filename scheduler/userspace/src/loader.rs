//! Open / configure / (load / attach / observe / detach) the Aegis BPF scheduler.
//!
//! `prepare()` only parses the embedded BPF object and edits it in memory: it makes no bpf()
//! syscall that loads anything, so it runs unprivileged and is what `check` and
//! `start --dry-run` exercise. `run()` is the only function that loads, and it refuses unless
//! running as root with sched_ext disabled.

use crate::bpf::*;
use crate::config::SchedConfig;
use crate::counters::{COUNTER_NAMES, Counters, Rates, invariants, sum_percpu};
use crate::scx_enums::{SCX_ENUMS, SCX_ENUMS_USED, apply_scx_enums};
use crate::sysfs::{Census, ScxSysfs, census};
use crate::{btf, runfiles};
use anyhow::{Context, Result, bail, ensure};
use libbpf_rs::btf::Btf;
use libbpf_rs::skel::{OpenSkel, SkelBuilder};
use libbpf_rs::{MapCore, MapFlags, OpenObject};
use serde::Serialize;
use std::mem::MaybeUninit;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const OPS_NAME: &str = "aegis";
/// Phase 14: freeze switch of the online self-tuning (in the run directory).
pub const AUTOTUNE_FREEZE: &str = "autotune.freeze";
/// Phase 14: one JSON line per controller event (in the run directory).
pub const AUTOTUNE_LOG: &str = "autotune.jsonl";

/// What will be (or was) loaded, as checked before load.
#[derive(Debug, Clone, Serialize)]
pub struct PrepReport {
    pub ops_name: String,
    pub ops_flags: u64,
    pub switch_partial_btf: u64,
    pub switch_partial_compiled: u64,
    pub timeout_ms: u32,
    /// switch-all mode (VM only, vmguard): SWITCH_PARTIAL cleared from ops.flags
    pub switch_all: bool,
    pub slice_ns: u64,
    pub fifo: bool,
    pub scx_enums_total: usize,
    pub scx_enums_used: Vec<String>,
    /// absent from the running kernel's BTF and NOT referenced by the BPF object
    pub scx_enums_unresolved_unused: Vec<String>,
    pub nr_counters: usize,
    /// Phase 12 B: LLCs found in sysfs (one BATCH DSQ each with --llc-batch)
    pub nr_llcs: u32,
    pub programs: Vec<String>,
    pub build_kernel: String,
    pub running_kernel: String,
    pub build_btf_size: u64,
    pub running_btf_size: u64,
}

fn c_str(bytes: &[i8]) -> String {
    let b: Vec<u8> = bytes
        .iter()
        .take_while(|&&c| c != 0)
        .map(|&c| c as u8)
        .collect();
    String::from_utf8_lossy(&b).into_owned()
}

pub fn running_kernel() -> String {
    std::fs::read_to_string("/proc/sys/kernel/osrelease")
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

/// Open the embedded object and apply configuration + strict checks. No BPF is loaded.
pub fn prepare<'obj>(
    open_object: &'obj mut MaybeUninit<OpenObject>,
    cfg: &SchedConfig,
    kbtf: &Btf<'_>,
) -> Result<(OpenAegisSkel<'obj>, PrepReport)> {
    cfg.validate()?;
    if cfg.switch_all {
        // Defense in depth: refused here, before any flag is computed, so that neither
        // `start` nor `start --dry-run` can produce switch-all ops outside a VM.
        if cfg.attended_host {
            let sysrq = std::fs::read_to_string("/proc/sys/kernel/sysrq").unwrap_or_default();
            crate::vmguard::decide_attended_host(sysrq.trim())?;
        } else {
            crate::vmguard::decide(&crate::vmguard::probe(Path::new("/")))?;
        }
    }
    let mut skel = AegisSkelBuilder::default()
        .open(open_object)
        .context("opening BPF object")?;

    // Strict: the running kernel must define SCX_OPS_SWITCH_PARTIAL. No fallback value.
    let partial = btf::enum_value(kbtf, "scx_ops_flags", "SCX_OPS_SWITCH_PARTIAL")
        .context("SCX_OPS_SWITCH_PARTIAL unavailable: refusing (would mean switch-all)")?;
    ensure!(
        partial != 0,
        "SCX_OPS_SWITCH_PARTIAL resolved to 0: refusing"
    );

    let rodata = skel
        .maps
        .rodata_data
        .as_mut()
        .context("BPF object has no .rodata")?;
    ensure!(
        rodata.compiled_switch_partial == partial,
        "SCX_OPS_SWITCH_PARTIAL compiled as {:#x} but running kernel has {:#x}: rebuild on this kernel",
        rodata.compiled_switch_partial,
        partial
    );
    ensure!(
        rodata.nr_counters as usize == COUNTER_NAMES.len(),
        "BPF has {} counters, userspace knows {}",
        rodata.nr_counters,
        COUNTER_NAMES.len()
    );
    // Replacement of SCX_ENUM_INIT (which silently writes 0 on lookup failure): strict for every
    // constant the BPF object references; unused-and-missing ones are recorded and reported.
    let unresolved = std::cell::RefCell::new(Vec::new());
    apply_scx_enums(
        rodata,
        &|ty, name, used| match btf::enum_value(kbtf, ty, name) {
            Ok(v) => Ok(v),
            // SCX_ENQ_IMMED (kernel 7.2+) is only ORed in under --enq-immed (IMMED_F): when the
            // option is off, an older kernel without it loads with 0 (VM matrix: Fedora 44 6.19,
            // Gentoo 6.18, NixOS 6.12 refused to load before this).
            Err(_) if name == "SCX_ENQ_IMMED" && !cfg.enq_immed => {
                unresolved.borrow_mut().push(name.to_string());
                Ok(0)
            }
            Err(e) if used => Err(e.context(format!("{name} is used by the BPF scheduler"))),
            Err(_) => {
                unresolved.borrow_mut().push(name.to_string());
                Ok(0)
            }
        },
    )?;
    rodata.slice_ns = cfg.slice_ns;
    rodata.fifo_sched = cfg.fifo;
    ensure!(
        rodata.taskwin_rec_size as usize == std::mem::size_of::<crate::observe::TaskwinRec>(),
        "struct taskwin_rec: BPF {} bytes, Rust {} bytes",
        rodata.taskwin_rec_size,
        std::mem::size_of::<crate::observe::TaskwinRec>()
    );
    rodata.classify_enabled = cfg.classify;
    // Phase 04 (ADR 0010)
    let adaptive = cfg.policy == "adaptive";
    rodata.policy_mode = u32::from(adaptive);
    rodata.feat_preempt = cfg.feat_preempt;
    rodata.feat_dsqs = cfg.feat_dsqs;
    rodata.feat_slices = cfg.feat_slices;
    rodata.feat_smt = cfg.feat_smt;
    rodata.feat_tick_bound = cfg.feat_tick_bound;
    let topo = crate::sysfs::smt_siblings(std::path::Path::new("/sys/devices/system/cpu"));
    ensure!(
        !topo.is_empty() && topo.len() <= rodata.smt_sibling.len(),
        "CPU topology: {} CPUs (max {})",
        topo.len(),
        rodata.smt_sibling.len()
    );
    rodata.nr_cpus_rd = topo.len() as u32;
    for s in rodata.smt_sibling.iter_mut() {
        *s = -1;
    }
    for (i, sib) in topo.iter().enumerate() {
        rodata.smt_sibling[i] = *sib;
    }
    // Phase 07 (ADR 0012)
    let llc = crate::sysfs::llc_ids(std::path::Path::new("/sys/devices/system/cpu"), topo.len());
    for s in rodata.llc_id.iter_mut() {
        *s = -1;
    }
    for (i, l) in llc.iter().enumerate() {
        rodata.llc_id[i] = *l;
    }
    // Phase 12 B: dense LLC index per CPU from shared_cpu_list (unknown LLC -> index 0).
    let groups =
        crate::sysfs::llc_groups(std::path::Path::new("/sys/devices/system/cpu"), topo.len());
    let (idx, nr_llcs) = crate::sysfs::dense_llc_index(&groups);
    // Phase 31: without per-LLC BATCH queues, following the waker piles wakees onto its CPU
    // (hackbench 22.9 -> 42 s); with them it keeps conversations inside one CCX.
    ensure!(
        !cfg.wake_llc || cfg.llc_batch,
        "--wake-llc requires --llc-batch"
    );
    // ADR 0024: the profile's LLC bundle is dropped, not fatal, past AEGIS_MAX_LLCS
    let llc_drop = cfg.llc_auto && nr_llcs > crate::sysfs::AEGIS_MAX_LLCS;
    if llc_drop {
        eprintln!(
            "aegis-sched: {nr_llcs} LLCs (max {}): --llc-batch and --wake-llc off",
            crate::sysfs::AEGIS_MAX_LLCS
        );
    }
    let llc_batch = cfg.llc_batch && !llc_drop;
    ensure!(
        !(llc_batch || cfg.llc_lat) || nr_llcs <= crate::sysfs::AEGIS_MAX_LLCS,
        "--llc-batch: {nr_llcs} LLCs (max {})",
        crate::sysfs::AEGIS_MAX_LLCS
    );
    for (i, x) in idx.iter().enumerate() {
        rodata.llc_idx[i] = *x;
    }
    rodata.nr_llcs = nr_llcs as u32;
    let rodata_nr_llcs = rodata.nr_llcs;
    rodata.llc_batch = llc_batch;
    rodata.llc_lat = cfg.llc_lat;
    rodata.feat_cg_weight = cfg.cgroup_weight;
    rodata.feat_exact_nice = cfg.exact_nice;
    rodata.feat_cg_share = cfg.cgroup_share;
    rodata.feat_cg_hier = cfg.cgroup_hier;
    rodata.feat_cg_max = cfg.cgroup_max;
    rodata.feat_groups = cfg.groups;
    rodata.local_dispatch_batch = cfg.local_dispatch_batch;
    rodata.feat_fast_select = cfg.feat_fast_select;
    rodata.feat_victim_local = cfg.feat_victim_local;
    rodata.migration_stats = cfg.migration_stats;
    rodata.local_dispatch = cfg.local_dispatch;
    rodata.feat_wake_group = cfg.wake_group;
    rodata.feat_sibling_guard = cfg.sibling_guard;
    rodata.feat_tick_local = cfg.tick_local;
    rodata.feat_local_timer = cfg.local_timer;
    rodata.feat_sync_guard = cfg.sync_guard;
    rodata.feat_victim_drain = cfg.victim_drain;
    rodata.feat_sync_strip = cfg.sync_strip;
    rodata.feat_sync_learn = cfg.sync_learn;
    rodata.sync_learn_ns = cfg.sync_learn_ns;
    rodata.feat_las = cfg.las;
    rodata.las_w = cfg.las_w;
    rodata.las_cap_ns = cfg.las_cap_ns;
    rodata.las_pm_ns = cfg.las_pm_ns;
    rodata.las_head = cfg.las_head;
    rodata.feat_codel = cfg.codel;
    rodata.codel_target_ns = cfg.codel_target_ns;
    rodata.codel_interval_ns = cfg.codel_interval_ns;
    rodata.codel_ecpu_pm = cfg.codel_ecpu_pm;
    rodata.lat_cpu_pm = cfg.lat_cpu_pm;
    rodata.lat_gate_pm = cfg.lat_gate_pm;
    rodata.feat_kthread_boost = cfg.kthread_boost;
    rodata.feat_fair_keep = cfg.fair_keep;
    rodata.feat_enq_immed = cfg.enq_immed;
    rodata.feat_self_boost = cfg.self_boost;
    rodata.tw_export_classes = cfg.export_classes;
    rodata.cpuperf_mode = match cfg.cpuperf.as_str() {
        "util" => 1,
        "class" => 2,
        _ => 0,
    };
    if rodata.cpuperf_mode != 0 {
        let gov =
            std::fs::read_to_string("/sys/devices/system/cpu/cpufreq/policy0/scaling_governor")
                .unwrap_or_default();
        if gov.trim() != "schedutil" {
            eprintln!(
                "aegis: warning: --cpuperf {} has no effect with governor '{}' (needs schedutil)",
                cfg.cpuperf,
                gov.trim()
            );
        }
    }
    rodata.feat_wake_llc = cfg.wake_llc && !llc_drop;
    rodata.wake_llc_mode = cfg.wake_llc_mode;
    rodata.feat_vclock_queued = cfg.vclock_queued;
    rodata.loader_tgid = std::process::id();
    rodata.feat_vclock_fresh = cfg.vclock_fresh;
    rodata.feat_prev_idle = cfg.prev_idle;
    rodata.feat_roles = cfg.roles.is_some()
        || cfg.gpu_fg
        || cfg.gpu_fg_gfx
        || cfg.gpu_fg_compute
        || (cfg.auto_bg && !cfg.auto_bg_shadow);
    // Phase 17: pack set
    {
        let llc =
            crate::sysfs::llc_ids(std::path::Path::new("/sys/devices/system/cpu"), topo.len());
        let order = crate::sysfs::pack_order(&topo, &llc);
        let pack = effective_pack(cfg.pack, cfg.pack_auto, order.len());
        ensure!(
            pack as usize <= order.len(),
            "--pack {} > {} CPUs",
            pack,
            order.len()
        );
        for s in rodata.pack_order.iter_mut() {
            *s = -1;
        }
        for (i, c) in order.iter().enumerate() {
            rodata.pack_order[i] = *c;
            if i < pack as usize {
                rodata.pack_member[*c as usize] = 1;
            }
        }
        rodata.pack_nr = pack;
        rodata.pack_skip_sync = cfg.pack_skip_sync;
        rodata.feat_sync_affine = cfg.sync_affine;
        rodata.feat_victim_lat_yield = cfg.victim_lat_yield;
        rodata.feat_victim_any = cfg.victim_any;
        rodata.feat_churn_ext = cfg.churn_ext_share;
        rodata.feat_preempt_unknown = cfg.preempt_unknown;
        rodata.feat_preempt_mixed = cfg.preempt_mixed;
        rodata.preempt_mixed_pm = cfg.preempt_mixed_pm;
        rodata.unknown_batch_ns = cfg.unknown_batch_ns;
        rodata.unk_churn_pm = cfg.unknown_churn_pm;
        rodata.feat_victim_not_waker = cfg.victim_not_waker;
        rodata.feat_cp_shadow = cfg.cp_shadow;
        rodata.feat_cp_loan = cfg.cp_loan;
        rodata.feat_futex_boost = cfg.futex_boost;
        rodata.fx_mode = cfg.futex_boost_mode;
        rodata.feat_batch_lag = cfg.batch_lag_us != 0;
        rodata.batch_lag_mode = cfg.batch_lag_mode;
        rodata.batch_lag_ns = u64::from(cfg.batch_lag_us.max(1)) * 1000;
        rodata.feat_sync_local = cfg.sync_local;
        rodata.sync_local_burst = cfg.sync_local_burst;
        rodata.feat_cache_spread = cfg.cache_spread;
        rodata.cache_heavy_rate = cfg.cache_heavy_rate;
        rodata.cache_spread_threads = cfg.cache_spread_threads;
        rodata.cs_queue = cfg.cache_queue;
        rodata.partial_mode = !cfg.switch_all;
        rodata.fast_dispatch = cfg.fast_dispatch;
        rodata.cache_move_gap_ns = cfg.cache_move_gap_ns;
        // ADR 0029: an eighth of the CPUs (3 of 24: E2 gain kept, R9 neutral; 6 cost R9 1.3%)
        rodata.sync_affine_busy = if cfg.sync_affine_busy != 0 {
            cfg.sync_affine_busy
        } else {
            (order.len() as u32 / 8).max(1)
        };
    }
    rodata.steal_cold_ns = cfg.steal_cold_ns;
    rodata.feat_qos = cfg.qos;
    // Phase 26: granted CPUs = one thread per core first (prefcore order if CPPC ranks exist,
    // else pack order), so a grant of k spreads over k distinct cores.
    if cfg.realloc > 0 {
        let root = std::path::Path::new("/sys/devices/system/cpu");
        let mut order = crate::sysfs::prefcore_order(root, &topo);
        if order.is_empty() {
            let llc = crate::sysfs::llc_ids(root, topo.len());
            order = crate::sysfs::pack_order(&topo, &llc);
        }
        let mut seen = vec![false; topo.len()];
        let mut ranked: Vec<i32> = Vec::new();
        for &c in &order {
            let s = topo[c as usize];
            let core = if s >= 0 { c.min(s) } else { c } as usize;
            if !seen[core] {
                seen[core] = true;
                ranked.push(c);
            }
        }
        ensure!(
            cfg.realloc as usize <= ranked.len(),
            "--realloc {} > {} cores",
            cfg.realloc,
            ranked.len()
        );
        for s in rodata.realloc_rank.iter_mut() {
            *s = -1;
        }
        for (i, c) in ranked.iter().enumerate() {
            rodata.realloc_rank[*c as usize] = i as i32;
        }
        rodata.realloc_max = cfg.realloc;
        rodata.realloc_slice_ns = cfg.realloc_slice_ns;
    }
    // Phase 25: preferred cores (CPPC ranking)
    if cfg.prefcore > 0 {
        let order =
            crate::sysfs::prefcore_order(std::path::Path::new("/sys/devices/system/cpu"), &topo);
        ensure!(
            !order.is_empty(),
            "--prefcore: no CPPC ranking (acpi_cppc/highest_perf)"
        );
        ensure!(
            cfg.prefcore as usize <= order.len(),
            "--prefcore {} > {} CPUs",
            cfg.prefcore,
            order.len()
        );
        for s in rodata.prefcore_order.iter_mut() {
            *s = -1;
        }
        for (i, c) in order.iter().take(cfg.prefcore as usize).enumerate() {
            rodata.prefcore_order[i] = *c;
            rodata.prefcore_member[*c as usize] = 1;
        }
        rodata.prefcore_nr = cfg.prefcore;
    }
    rodata.victim_order = match cfg.victim_order.as_str() {
        "here" => 1,
        "locality" => 2,
        _ => 0,
    };
    rodata.tw_window_ns = cfg.window_ms * 1_000_000;
    // Phase 14: AEGIS_CNT_AT_* signals only when the controller runs (off: code removed by the
    // verifier, hot path unchanged).
    rodata.autotune_signals = cfg.autotune != "off";
    rodata.at_slow_ns = cfg.autotune_slow_us * 1000;
    rodata.tw_no_export = cfg.trace.is_none();
    let compiled = rodata.compiled_switch_partial;
    write_tunables(
        skel.maps
            .data_data
            .as_mut()
            .context("BPF object has no .data")?,
        &cfg.tunables,
    );

    // ops.flags: SWITCH_PARTIAL as valued by the running kernel; plus ENQ_LAST only for the
    // adaptive SMT placement, where every ENQ_LAST insert is followed by an explicit kick
    // (ADR 0010 D; the Phase 01 ENQ_LAST without kick stranded tasks, ADR 0007).
    let enq_last = if cfg.policy == "adaptive" && cfg.feat_smt {
        btf::enum_value(kbtf, "scx_ops_flags", "SCX_OPS_ENQ_LAST")
            .context("SCX_OPS_ENQ_LAST unavailable")?
    } else {
        0
    };
    // switch-all (VM only): the SWITCH_PARTIAL bit is cleared, nothing else changes.
    let mode_bit = if cfg.switch_all { 0 } else { partial };
    // Phase 28 (--queued-wakeup): let the kernel use the ttwu wakelist (remote activation by
    // IPI on the target CPU, as EEVDF does) instead of activating the wakee from the waker's
    // CPU. ops.enqueue() then runs on the wakee's CPU, sometimes without ops.select_cpu().
    // Kernels before 6.13 lack the flag (VM matrix: NixOS 6.12): queued wakeups are only an
    // optimisation (implied by p10), so run without them there instead of refusing to load.
    let queued = if cfg.queued_wakeup {
        match btf::enum_value(kbtf, "scx_ops_flags", "SCX_OPS_ALLOW_QUEUED_WAKEUP") {
            Ok(v) => v,
            Err(e) => {
                eprintln!(
                    "aegis-sched: warning: --queued-wakeup unavailable on this kernel ({e:#}); continuing without it"
                );
                0
            }
        }
    } else {
        0
    };
    let expected_flags = mode_bit | enq_last | queued;
    skel.struct_ops.aegis_ops_mut().flags = expected_flags;
    let ops = skel.struct_ops.aegis_ops_mut();
    ensure!(
        ops.flags == expected_flags,
        "ops.flags {:#x} != expected {:#x} from running kernel BTF",
        ops.flags,
        expected_flags
    );
    if cfg.switch_all {
        ensure!(
            ops.flags & partial == 0,
            "switch-all requested but ops.flags has SWITCH_PARTIAL"
        );
    } else {
        ensure!(ops.flags & partial != 0, "ops.flags lacks SWITCH_PARTIAL");
    }
    ops.timeout_ms = cfg.watchdog_ms;
    let name = c_str(&ops.name);
    ensure!(name == OPS_NAME, "unexpected ops name {name:?}");
    let report = PrepReport {
        ops_name: name,
        ops_flags: ops.flags,
        switch_partial_btf: partial,
        switch_partial_compiled: compiled,
        timeout_ms: ops.timeout_ms,
        switch_all: cfg.switch_all,
        slice_ns: cfg.slice_ns,
        fifo: cfg.fifo,
        scx_enums_total: SCX_ENUMS.len(),
        scx_enums_used: SCX_ENUMS_USED.iter().map(|s| s.to_string()).collect(),
        scx_enums_unresolved_unused: unresolved.into_inner(),
        nr_counters: COUNTER_NAMES.len(),
        nr_llcs: rodata_nr_llcs,
        programs: skel
            .open_object()
            .progs()
            .map(|p| p.name().to_string_lossy().into_owned())
            .collect(),
        build_kernel: env!("AEGIS_BUILD_KERNEL").to_string(),
        running_kernel: running_kernel(),
        build_btf_size: env!("AEGIS_BUILD_BTF_SIZE").parse().unwrap_or(0),
        running_btf_size: std::fs::metadata("/sys/kernel/btf/vmlinux")
            .map(|m| m.len())
            .unwrap_or(0),
    };
    // SERVER-02 L1 (--futex-boost): the fentry programs are loaded only with the option.
    skel.progs.aegis_futex_wait.set_autoload(cfg.futex_boost);
    skel.progs.aegis_futex_wake.set_autoload(cfg.futex_boost);
    Ok((skel, report))
}

/// Phase 11 (ADR 0014): copy validated tunables into the BPF `.data` struct `tun`. Before load
/// this sets the initial values; after load the section is mmapped, so the same write changes
/// what the running programs read.
fn write_tunables(data: &mut crate::bpf::types::data, t: &crate::config::Tunables) {
    data.tun.lat_timer_ns = t.lat_timer_ns;
    data.tun.slice_lat_ns = t.slice_lat_ns;
    data.tun.slice_batch_ns = t.slice_batch_ns;
    data.tun.clamp_head_pm = t.clamp_head_pm;
    data.tun.lat_burst = t.lat_burst;
}

fn read_tunables(data: &crate::bpf::types::data) -> crate::config::Tunables {
    crate::config::Tunables {
        lat_timer_ns: data.tun.lat_timer_ns,
        slice_lat_ns: data.tun.slice_lat_ns,
        slice_batch_ns: data.tun.slice_batch_ns,
        clamp_head_pm: data.tun.clamp_head_pm,
        lat_burst: data.tun.lat_burst,
    }
}

/// Final outcome of a run (also written to the stats file).
#[derive(Debug, Clone, Serialize)]
pub struct ExitInfo {
    pub kind: i32,
    /// scx_exit_kind enumerator name, decoded from the running kernel BTF
    pub kind_name: Option<String>,
    pub exit_code: i64,
    pub reason: String,
    pub msg: String,
}

#[derive(Debug, Serialize)]
struct StatsFile<'a> {
    scheduler: &'static str,
    pid: u32,
    running: bool,
    started_unix: u64,
    elapsed_s: f64,
    config: &'a SchedConfig,
    tasks_on_ext: i64,
    totals: std::collections::BTreeMap<String, u64>,
    last_interval: Option<&'a Rates>,
    census: &'a Census,
    /// /sys/kernel/sched_ext/root/events (kernel-side diagnostics, e.g. SCX_EV_ENQ_SKIP_EXITING)
    kernel_events: &'a [(String, u64)],
    invariants: Option<&'a [crate::counters::Invariant]>,
    exit: Option<&'a ExitInfo>,
    /// Phase 11: tunables currently in the BPF `.data` section, and runtime tune history.
    tunables_applied: Option<crate::config::Tunables>,
    tunables_changes: u32,
    tunables_error: Option<&'a str>,
    /// Phase 14: online self-tuning state (absent with --autotune off).
    autotune: Option<crate::autotune::Status>,
    /// Phase 18: why the loader stopped (absent while running).
    stop_reason: Option<&'a str>,
    /// Phase 18: progress guard state (absent without --progress-guard).
    progress_guard: Option<crate::progress::Status>,
    /// Phase 18: cost of the stats loop itself (counters, census of /proc, stats file).
    loop_timing: &'a LoopTiming,
    /// Phase 16: threads with a role, per role name, and map updates so far (absent without --roles).
    roles: Option<RoleStats>,
    /// EXP-01: automatic massive-background label (absent without --auto-bg).
    auto_bg: Option<crate::autobg::Status>,
    /// Phase 20b: automatic restarts after a kernel-requested unload (CPU hotplug).
    restarts: &'a crate::restart::Status,
    /// SERVER-01: per-cgroup rows (absent without --groups).
    groups: Option<crate::groups::Status>,
}

#[derive(Debug, Clone, Serialize)]
struct RoleStats {
    threads: std::collections::BTreeMap<&'static str, u64>,
    changes: u64,
}

fn role_stats(cur: &std::collections::HashMap<u32, crate::roles::Role>, changes: u64) -> RoleStats {
    let mut threads = std::collections::BTreeMap::new();
    for r in cur.values() {
        *threads.entry(r.name()).or_insert(0) += 1;
    }
    RoleStats { threads, changes }
}

/// Phase 18: wall time of each stats-loop step, last and maximum (ms).
#[derive(Debug, Clone, Default, Serialize)]
struct LoopTiming {
    intervals: u64,
    last_census_ms: f64,
    max_census_ms: f64,
    last_loop_ms: f64,
    max_loop_ms: f64,
    /// largest gap between two stats intervals beyond the configured interval (ms): a late
    /// loader means late detection (guard, partial-mode violations) and late stats
    max_late_ms: f64,
}

/// SERVER-01: the group rows, when --groups is on (a read error only drops this section).
fn read_groups(
    skel: &AegisSkel<'_>,
    cfg: &SchedConfig,
    paths: &mut crate::groups::Paths,
) -> Option<crate::groups::Status> {
    if !cfg.groups {
        return None;
    }
    match crate::groups::read(&skel.maps.grp_stats, &skel.maps.grp_edges, paths) {
        Ok(s) => Some(s),
        Err(e) => {
            eprintln!("aegis: --groups: {e:#}");
            None
        }
    }
}

fn read_counters(skel: &AegisSkel<'_>) -> Result<Counters> {
    let mut c = Counters::zero();
    for (i, slot) in c.values.iter_mut().enumerate() {
        let key = (i as u32).to_ne_bytes();
        if let Some(v) = skel.maps.counters.lookup_percpu(&key, MapFlags::ANY)? {
            *slot = sum_percpu(&v);
        }
    }
    Ok(c)
}

fn read_exit(skel: &AegisSkel<'_>, kbtf: &Btf<'_>) -> Option<ExitInfo> {
    let d = skel.maps.data_data.as_ref()?;
    // The kernel/BPF side writes this concurrently; read it volatile.
    let uei = unsafe { std::ptr::read_volatile(&d.uei) };
    (uei.kind != 0).then(|| ExitInfo {
        kind: uei.kind,
        kind_name: btf::enum_name(kbtf, "scx_exit_kind", uei.kind as u64),
        exit_code: uei.exit_code,
        reason: c_str(&uei.reason),
        msg: c_str(&uei.msg),
    })
}

/// Phase 03 trace output (with --trace): one file for the whole loader session, restarts
/// included.
struct TraceOut {
    writer: std::rc::Rc<std::cell::RefCell<std::io::BufWriter<std::fs::File>>>,
    records: std::rc::Rc<std::cell::Cell<u64>>,
    /// events, emitted, lost (taskwin.h tw_counter order), summed over instances
    tw: [u64; 3],
}

/// Phase 20b: loader state that survives an automatic restart (one per `aegis-sched start`).
struct Session {
    /// first attach of the session: `elapsed_s`, the duration limit and event times use it
    t0: Option<Instant>,
    started_unix: u64,
    /// final counters of the instances already unloaded (stats totals are cumulative)
    carried: Counters,
    restarts: crate::restart::Status,
    limiter: crate::restart::Limiter,
    ecodes: crate::restart::Ecodes,
    /// tunables applied by the previous instance (a manual tune or autotune survives a restart)
    applied: Option<crate::config::Tunables>,
    tune_mtime: Option<SystemTime>,
    tune_changes: u32,
    tune_error: Option<String>,
    at: Option<crate::autotune::Controller>,
    role_rules: Option<Vec<crate::roles::Rule>>,
    role_scanner: crate::roles::Scanner,
    auto_bg: Option<crate::autobg::AutoBg>,
    role_changes: u64,
    timing: LoopTiming,
    last_rates: Option<Rates>,
    trace: Option<TraceOut>,
}

impl Session {
    fn totals(&self, cur: &Counters) -> Counters {
        Counters {
            values: self
                .carried
                .values
                .iter()
                .zip(cur.values.iter())
                .map(|(a, b)| a.wrapping_add(*b))
                .collect(),
        }
    }
}

/// How one loaded instance ended.
enum End {
    /// final: the loader exits
    Stop,
    /// unloaded by the kernel with SCX_ECODE_ACT_RESTART, within --restart-max: load again
    /// (carries when the unload was detected: the downtime runs from there)
    Restart(Instant),
    /// the post-attach check failed with a restartable exit (a hotplug during the load)
    AttachRaced,
}

/// Phase 39: one PERF_COUNT_HW_CACHE_MISSES counter per CPU (L2 misses on AMD Zen), stored in
/// the `cs_pmu` perf event array. A CPU without a counter (no PMU, as in many VMs) yields no
/// samples there and its tasks are never heavy; with none at all the option is inert (warning).
fn open_cache_pmu<M: MapCore>(map: &M) -> Result<Vec<std::os::fd::OwnedFd>> {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    #[repr(C)]
    #[derive(Default)]
    struct PerfAttr {
        type_: u32,
        size: u32,
        config: u64,
        sample_period: u64,
        sample_type: u64,
        read_format: u64,
        flags: u64,
        wakeup_events: u32,
        bp_type: u32,
        config1: u64,
    }
    const PERF_TYPE_HARDWARE: u32 = 0;
    const PERF_COUNT_HW_CACHE_MISSES: u64 = 3;
    const PERF_FLAG_FD_CLOEXEC: libc::c_ulong = 8;
    let ncpu = (unsafe { libc::sysconf(libc::_SC_NPROCESSORS_CONF) }.max(1) as usize).min(256); // AEGIS_MAX_CPUS (intf.h)
    let mut fds = Vec::new();
    let mut failed = 0;
    for cpu in 0..ncpu {
        let attr = PerfAttr {
            type_: PERF_TYPE_HARDWARE,
            size: std::mem::size_of::<PerfAttr>() as u32,
            config: PERF_COUNT_HW_CACHE_MISSES,
            ..Default::default()
        };
        // SAFETY: attr is a valid perf_event_attr (PERF_ATTR_SIZE_VER0 layout, 64 bytes).
        let fd = unsafe {
            libc::syscall(
                libc::SYS_perf_event_open,
                &attr as *const PerfAttr,
                -1 as libc::pid_t,
                cpu as libc::c_int,
                -1 as libc::c_int,
                PERF_FLAG_FD_CLOEXEC,
            )
        };
        if fd < 0 {
            failed += 1;
            continue;
        }
        // SAFETY: fd was just returned by perf_event_open and is owned by nobody else.
        let owned = unsafe { OwnedFd::from_raw_fd(fd as i32) };
        map.update(
            &(cpu as u32).to_ne_bytes(),
            &(owned.as_raw_fd() as u32).to_ne_bytes(),
            MapFlags::ANY,
        )
        .with_context(|| format!("cs_pmu update for CPU {cpu}"))?;
        fds.push(owned);
    }
    if fds.is_empty() {
        eprintln!(
            "aegis: warning: --cache-spread: no cache-misses PMU counter ({}), option inert",
            std::io::Error::last_os_error()
        );
    } else if failed > 0 {
        eprintln!("aegis: warning: --cache-spread: no PMU counter on {failed} CPU(s)");
    }
    Ok(fds)
}

/// Load, attach, observe until duration / signal / kernel ejection, detach. Requires root.
/// Phase 20b: an unload requested by the kernel with SCX_ECODE_ACT_RESTART (CPU hotplug) loads
/// the scheduler again with the same configuration (restart.rs), unless --no-restart.
/// ADR 0025: the pack size in effect. An explicit --pack wins; under p10 without --pack, a
/// quarter of the CPUs on machines with at least 8 (6 on the 24-thread 3900X), else off.
pub fn effective_pack(explicit: u32, auto: bool, nr_cpus: usize) -> u32 {
    if auto && explicit == 0 && nr_cpus >= 8 {
        (nr_cpus / 4) as u32
    } else {
        explicit
    }
}

pub fn run(cfg: &SchedConfig, run_dir: &Path, verbose: bool) -> Result<()> {
    ensure!(
        unsafe { libc::geteuid() } == 0,
        "loading a sched_ext scheduler requires root"
    );
    let sysfs = ScxSysfs::default();
    ensure!(sysfs.available(), "kernel has no /sys/kernel/sched_ext");
    let st = sysfs.state();
    ensure!(
        st == "disabled",
        "sched_ext state is {st:?} (another scheduler active?): refusing"
    );

    let cmdline = std::fs::read_to_string("/proc/cmdline").unwrap_or_default();
    ensure!(
        !crate::sysfs::cmdline_has_isolcpus(&cmdline),
        "isolcpus= on the kernel command line: sched_ext refuses to enable"
    );
    // libbpf messages (incl. the BPF verifier log on load failure) go to stderr, prefixed.
    libbpf_rs::set_print(Some((
        if verbose {
            libbpf_rs::PrintLevel::Debug
        } else {
            libbpf_rs::PrintLevel::Info
        },
        |lvl, msg| eprint!("libbpf[{lvl:?}]: {msg}"),
    )));

    let kbtf = btf::vmlinux()?;
    let shutdown = Arc::new(AtomicBool::new(false));
    {
        let s = shutdown.clone();
        ctrlc::set_handler(move || s.store(true, Ordering::SeqCst)).context("signal handler")?;
    }
    let _pid = runfiles::PidFile::create(run_dir)?;

    // Exit code constants as valued by the running kernel (strict: a kernel without
    // SCX_ECODE_ACT_RESTART gets act_restart = 0, i.e. no automatic restart).
    let ecode = |name: &str| btf::enum_value(&kbtf, "scx_exit_code", name).unwrap_or(0);
    let ecodes = crate::restart::Ecodes {
        act_restart: ecode("SCX_ECODE_ACT_RESTART"),
        rsn_hotplug: ecode("SCX_ECODE_RSN_HOTPLUG"),
        rsn_cgroup_offline: ecode("SCX_ECODE_RSN_CGROUP_OFFLINE"),
    };
    if cfg.restart && ecodes.act_restart == 0 {
        eprintln!("aegis: warning: SCX_ECODE_ACT_RESTART not in kernel BTF: no automatic restart");
    }
    let mut sess = Session {
        t0: None,
        started_unix: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs(),
        carried: Counters::zero(),
        restarts: crate::restart::Status::new(cfg.restart, cfg.restart_max),
        limiter: crate::restart::Limiter::new(cfg.restart_max, crate::restart::WINDOW),
        ecodes,
        applied: None,
        tune_mtime: None,
        tune_changes: 0,
        tune_error: None,
        at: None,
        // Phase 16: role rules (read once; a bad file refuses the start)
        role_rules: {
            let mut text = match cfg.roles.as_ref() {
                Some(f) => std::fs::read_to_string(f)
                    .with_context(|| format!("--roles {}", f.display()))?,
                None => String::new(),
            };
            if cfg.gpu_fg {
                text.push('\n');
                text.push_str(crate::roles::GPU_FG_RULES);
            }
            if cfg.gpu_fg_gfx {
                text.push('\n');
                text.push_str(crate::roles::GPU_GFX_RULES);
            }
            if cfg.gpu_fg_compute {
                text.push('\n');
                text.push_str(crate::roles::GPU_CMP_RULES);
            }
            (cfg.roles.is_some() || cfg.gpu_fg || cfg.gpu_fg_gfx || cfg.gpu_fg_compute)
                .then(|| crate::roles::parse_rules(&text))
                .transpose()?
        },
        role_scanner: crate::roles::Scanner::new(10),
        auto_bg: cfg.auto_bg.then(|| {
            crate::autobg::AutoBg::new(
                crate::autobg::Params {
                    min_tasks: cfg.auto_bg_min_tasks.max(2),
                    min_cpus: cfg.auto_bg_min_cpus,
                    max_slice_us: cfg.auto_bg_max_slice_us,
                    hold: 3,
                },
                cfg.auto_bg_shadow,
            )
        }),
        role_changes: 0,
        timing: LoopTiming::default(),
        last_rates: None,
        trace: None,
    };
    // Phase 11: runtime tunables (tunables.json written by `aegis-sched tune`); a stale file
    // from an earlier run must not apply. Not removed on a restart (same session).
    let _ = std::fs::remove_file(run_dir.join("tunables.json"));
    let _ = std::fs::remove_file(run_dir.join("roles.json"));

    let mut detected: Option<Instant> = None; // unload detection of the pending restart
    let mut attempts: u32 = 0;
    let result = loop {
        attempts += 1;
        match run_instance(
            cfg, run_dir, verbose, &kbtf, &sysfs, &shutdown, &mut sess, detected, attempts,
        ) {
            Ok(End::Stop) => break Ok(()),
            Ok(End::Restart(t)) => {
                detected = Some(t);
                attempts = 0;
                eprintln!(
                    "aegis: restart {} (max {}/min): reloading with the same configuration",
                    sess.restarts.count, cfg.restart_max
                );
            }
            Ok(End::AttachRaced) => {
                // a hotplug between open and attach (check_hotplug_seq): retry, bounded
                if attempts >= 20 || shutdown.load(Ordering::SeqCst) {
                    break Err(anyhow::anyhow!(
                        "attach raced with CPU hotplug {attempts} times: giving up"
                    ));
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(e) => break Err(e),
        }
    };
    if let Some(t) = sess.trace.take() {
        use std::io::Write;
        let mut w = t.writer.borrow_mut();
        writeln!(
            w,
            "{}",
            serde_json::json!({"type": "end", "records": t.records.get(),
                "lost": t.tw[2], "restarts": sess.restarts.count,
                "counters": {"events": t.tw[0], "emitted": t.tw[1], "lost": t.tw[2]}})
        )?;
        w.flush()?;
        if t.tw[2] > 0 {
            eprintln!(
                "aegis: WARNING: {} trace records lost (ring buffer full)",
                t.tw[2]
            );
        }
        eprintln!(
            "aegis: trace: {} records written to {}",
            t.records.get(),
            cfg.trace.as_ref().unwrap().display()
        );
    }
    if sess.restarts.count > 0 || sess.restarts.refused > 0 {
        eprintln!(
            "aegis: restarts: {} (refused {}), downtime total {:.0} ms, max {:.0} ms",
            sess.restarts.count,
            sess.restarts.refused,
            sess.restarts.total_downtime_ms,
            sess.restarts.max_downtime_ms
        );
    }
    result
}

/// One load / attach / observe / detach cycle. `detected`: when the previous instance's
/// restartable unload was noticed (None on the first load).
#[allow(clippy::too_many_arguments)]
fn run_instance(
    cfg: &SchedConfig,
    run_dir: &Path,
    verbose: bool,
    kbtf: &Btf<'_>,
    sysfs: &ScxSysfs,
    shutdown: &Arc<AtomicBool>,
    sess: &mut Session,
    detected: Option<Instant>,
    attempt: u32,
) -> Result<End> {
    if detected.is_some() {
        ensure!(
            sysfs.wait_state("disabled", Duration::from_secs(5)),
            "sched_ext state {:?} before the restart (expected disabled)",
            sysfs.state()
        );
    }
    let mut open_object = MaybeUninit::uninit();
    let mut grp_paths = crate::groups::Paths::new(Path::new("/sys/fs/cgroup"));
    let (mut open_skel, report) = prepare(&mut open_object, cfg, kbtf)?;
    // Phase 20b: a hotplug between this point and the attach makes the kernel refuse the
    // scheduler with ACT_RESTART (check_hotplug_seq, ext.c), instead of running it with the
    // topology read above.
    if let Some(seq) = std::fs::read_to_string("/sys/kernel/sched_ext/hotplug_seq")
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
    {
        open_skel.struct_ops.aegis_ops_mut().hotplug_seq = seq;
    }
    if sess.t0.is_none() {
        eprintln!(
            "aegis: prepared {}",
            serde_json::to_string(&report).unwrap_or_default()
        );
        if report.build_kernel != report.running_kernel {
            eprintln!(
                "warning: built on {} but running {}",
                report.build_kernel, report.running_kernel
            );
        }
    }

    // ---- load (BPF verifier runs here) and attach (scheduler becomes active)
    let mut skel = open_skel
        .load()
        .context("loading BPF scheduler: the BPF verifier log (if any) is printed above as libbpf[...] lines")?;
    // Phase 39: per-CPU PMU counters read by --cache-spread; the fds stay open for the run.
    let _cs_pmu = if cfg.cache_spread {
        open_cache_pmu(&skel.maps.cs_pmu)?
    } else {
        Vec::new()
    };
    if let Some(t) = sess.applied {
        // restart: keep what a manual tune or the autotune controller applied
        write_tunables(skel.maps.data_data.as_mut().context("no .data")?, &t);
    }
    // Phase 32: pin before attaching, so consumers see the map from the first class change; the
    // guard removes the pin on every return path of this instance.
    let _class_pin = if cfg.export_classes {
        Some(crate::classexport::Pin::create(
            &mut skel.maps.aegis_classes,
        )?)
    } else {
        None
    };
    let link = skel
        .maps
        .aegis_ops
        .attach_struct_ops()
        .context("attaching struct_ops")?;
    let _fx_links = if cfg.futex_boost {
        vec![
            skel.progs
                .aegis_futex_wait
                .attach()
                .context("attaching fentry/futex_wait (--futex-boost)")?,
            skel.progs
                .aegis_futex_wake
                .attach()
                .context("attaching fentry/futex_wake (--futex-boost)")?,
        ]
    } else {
        Vec::new()
    };
    let it0 = Instant::now();

    // ---- post-attach verification: abort immediately if the mode is not the requested one
    // (partial unless --switch-all passed the VM guard in prepare()).
    let snap = sysfs.snapshot();
    if snap.switch_all != Some(cfg.switch_all)
        || snap.ops.as_deref() != Some(OPS_NAME)
        || snap.state != "enabled"
    {
        drop(link);
        let exit = read_exit(&skel, kbtf);
        if let Some(e) = exit.as_ref()
            && cfg.restart
            && sess
                .ecodes
                .should_restart(e.kind_name.as_deref(), e.exit_code)
        {
            eprintln!(
                "aegis: attach attempt {attempt} refused by the kernel ({}): retrying",
                e.msg
            );
            sysfs.wait_state("disabled", Duration::from_secs(5));
            return Ok(End::AttachRaced);
        }
        bail!("post-attach check failed (detached): {snap:?}; exit info: {exit:?}");
    }
    let first = sess.t0.is_none();
    let t0 = *sess.t0.get_or_insert(it0);
    if let Some(d) = detected {
        sess.restarts.enabled_after(d.elapsed(), attempt);
        eprintln!(
            "aegis: re-enabled after {:.0} ms ({attempt} attempt(s))",
            d.elapsed().as_secs_f64() * 1e3
        );
    } else {
        eprintln!(
            "aegis: enabled ({}, slice={}us, {}, watchdog={}ms, max {}s){}",
            if cfg.switch_all {
                "SWITCH-ALL mode (VM)"
            } else {
                "partial mode"
            },
            cfg.slice_ns / 1000,
            if cfg.fifo { "fifo" } else { "vtime" },
            cfg.watchdog_ms,
            cfg.duration.as_secs(),
            if cfg.switch_all {
                ""
            } else {
                " — enroll tasks with `aegis-sched run -- CMD`"
            }
        );
    }

    // Phase 03: classifier decision trace (ring buffer -> JSONL), only with --trace.
    if first && let Some(path) = &cfg.trace {
        use std::io::Write;
        let f =
            std::fs::File::create(path).with_context(|| format!("creating {}", path.display()))?;
        let w = std::rc::Rc::new(std::cell::RefCell::new(std::io::BufWriter::new(f)));
        writeln!(
            w.borrow_mut(),
            "{}",
            serde_json::json!({"schema": "aegis.taskwin/v2", "type": "header",
                "source": "aegis callbacks", "window_ns": cfg.window_ms * 1_000_000,
                "hist": {"unit": "us", "buckets": crate::observe::NR_BUCKETS,
                         "bucket_rule": "0: <1us; i>=1: [2^(i-1), 2^i) us; 23: >= 2^22 us"},
                "mode": "sched_ext tasks", "kernel": running_kernel(),
                "scheduler": "sched_ext:aegis", "slice_ns": cfg.slice_ns})
        )?;
        sess.trace = Some(TraceOut {
            writer: w,
            records: std::rc::Rc::new(std::cell::Cell::new(0)),
            tw: [0; 3],
        });
    }
    let trace_rb = match &sess.trace {
        Some(t) => {
            use std::io::Write;
            let w = t.writer.clone();
            let n = t.records.clone();
            let mut b = libbpf_rs::RingBufferBuilder::new();
            b.add(&skel.maps.tw_ringbuf, move |data: &[u8]| {
                if let Some(r) = crate::observe::TaskwinRec::parse(data) {
                    let _ = writeln!(w.borrow_mut(), "{}", r.json());
                    n.set(n.get() + 1);
                }
                0
            })?;
            Some(b.build()?)
        }
        None => None,
    };

    let mut prev = read_counters(&skel)?;
    let tune_path = run_dir.join("tunables.json");
    let mut role_cur: std::collections::HashMap<u32, crate::roles::Role> = Default::default();
    let mut applied = read_tunables(skel.maps.data_data.as_ref().context("no .data")?);
    sess.applied = Some(applied);
    // Phase 14: online self-tuning controller (same loop, same counter deltas).
    let freeze_path = run_dir.join(AUTOTUNE_FREEZE);
    let at_log_path = run_dir.join(AUTOTUNE_LOG);
    let nr_cpus_online = std::thread::available_parallelism()
        .map(|n| n.get() as u64)
        .unwrap_or(1);
    if first {
        sess.at = match crate::autotune::Policy::parse(&cfg.autotune)? {
            crate::autotune::Policy::Off => None,
            p => {
                if freeze_path.exists() {
                    // a stale switch from an earlier run must not silently disable this one
                    let _ = std::fs::remove_file(&freeze_path);
                    eprintln!("aegis: autotune: removed a stale {AUTOTUNE_FREEZE}");
                }
                let params = crate::autotune::Params::new(
                    p,
                    cfg.autotune_window,
                    cfg.autotune_seed,
                    cfg.autotune_slow_us,
                    cfg.feat_slices,
                );
                let mut f = std::fs::File::create(&at_log_path)
                    .with_context(|| format!("creating {}", at_log_path.display()))?;
                use std::io::Write;
                writeln!(
                    f,
                    "{}",
                    serde_json::json!({"schema": "aegis.autotune/v1", "type": "header",
                        "params": params, "start": applied, "nr_cpus": nr_cpus_online,
                        "knobs": crate::autotune::KNOBS.iter()
                            .map(|k| serde_json::json!({"name": k.name, "grid": k.grid}))
                            .collect::<Vec<_>>(),
                        "arms": crate::autotune::bandit_arms(&applied)})
                )?;
                eprintln!(
                    "aegis: autotune {} (window {} x {} ms, slow > {} us), log {}",
                    cfg.autotune,
                    cfg.autotune_window,
                    cfg.interval.as_millis(),
                    cfg.autotune_slow_us,
                    at_log_path.display()
                );
                Some(crate::autotune::Controller::new(params, applied))
            }
        };
    }
    let at_log = |ev: &crate::autotune::Event, t: f64, sig: Option<&crate::autotune::Signals>| {
        let line = serde_json::json!({"type": "event", "t_s": t,
            "unix": SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0),
            "event": ev, "signals": sig});
        println!(
            "aegis: autotune {} {}: {}",
            ev.kind, ev.reason, line["event"]["new"]
        );
        if let Ok(mut f) = std::fs::OpenOptions::new().append(true).open(&at_log_path) {
            use std::io::Write;
            let _ = writeln!(f, "{line}");
        }
    };
    let mut last_tick = Instant::now();
    // Phase 18: progress guard (pure detection in progress.rs), fresh for each instance.
    let mut guard = cfg.progress_guard.then(|| {
        crate::progress::Guard::new(crate::progress::Params::new(cfg.progress_guard_window))
    });
    let mut guard_trip: Option<crate::progress::Trip> = None;
    /// Phase 41: full /proc census every N stats intervals (30 s by default).
    const CENSUS_EVERY: u64 = 30;
    let mut stop_reason;
    let mut last_cen = crate::sysfs::Census::default();
    loop {
        if shutdown.load(Ordering::SeqCst) {
            stop_reason = "signal";
            break;
        }
        if t0.elapsed() >= cfg.duration {
            stop_reason = "duration elapsed";
            break;
        }
        if read_exit(&skel, kbtf).is_some() || sysfs.state() != "enabled" {
            stop_reason = "ejected by kernel";
            break;
        }
        if last_tick.elapsed() >= cfg.interval {
            let loop_t0 = Instant::now();
            let late_ms = (last_tick.elapsed().as_secs_f64() - cfg.interval.as_secs_f64()) * 1e3;
            sess.timing.max_late_ms = sess.timing.max_late_ms.max(late_ms);
            if let Ok(m) = std::fs::metadata(&tune_path).and_then(|m| m.modified())
                && sess.tune_mtime != Some(m)
            {
                {
                    sess.tune_mtime = Some(m);
                    let parsed = std::fs::read_to_string(&tune_path)
                        .map_err(anyhow::Error::from)
                        .and_then(|t| Ok(serde_json::from_str::<crate::config::Tunables>(&t)?))
                        .and_then(|t| {
                            t.validate()?;
                            if cfg.policy != "adaptive" && t.lat_timer_ns != 0 {
                                anyhow::bail!("lat_timer needs the adaptive policy");
                            }
                            Ok(t)
                        });
                    match parsed {
                        Ok(t) => {
                            let d = skel.maps.data_data.as_mut().context("no .data")?;
                            write_tunables(d, &t);
                            applied = read_tunables(d);
                            sess.tune_changes += 1;
                            sess.tune_error = None;
                            eprintln!("aegis: tunables applied {}", serde_json::to_string(&t)?);
                            // Phase 14: a manual tune wins over the controller and freezes it.
                            if let Some(c) = sess.at.as_mut() {
                                let ev = c.adopt(applied);
                                at_log(&ev, t0.elapsed().as_secs_f64(), None);
                                let _ = std::fs::write(
                                    &freeze_path,
                                    b"frozen by a manual tune (tunables.json)\n",
                                );
                            }
                        }
                        Err(e) => {
                            eprintln!("aegis: tunables.json refused: {e:#}");
                            sess.tune_error = Some(format!("{e:#}"));
                        }
                    }
                }
            }
            if sess.role_rules.is_some() || sess.auto_bg.is_some() {
                let mut cur = match sess.role_rules.as_ref() {
                    Some(rules) => sess.role_scanner.scan(Path::new("/proc"), rules),
                    None => Default::default(),
                };
                if let Some(ab) = sess.auto_bg.as_mut() {
                    // In switch-all the loader itself is a SCHED_EXT task: under a chatty pool
                    // its /proc scan (a multi-ms burst, cpu_bound class) was starved up to
                    // 870 ms and the label came ~4 s late. Its own threads take the fg role
                    // (latency class); explicit --roles rules still win.
                    if !ab.shadow
                        && let Ok(rd) = std::fs::read_dir("/proc/self/task")
                    {
                        for t in rd.flatten() {
                            if let Some(tid) = t.file_name().to_str().and_then(|s| s.parse().ok()) {
                                cur.entry(tid).or_insert(crate::roles::Role::Fg);
                            }
                        }
                    }
                    let iv = last_tick.elapsed().as_secs_f64();
                    let tids = ab.scan(Path::new("/proc"), iv);
                    if !ab.shadow {
                        for t in tids {
                            cur.entry(t).or_insert(crate::roles::Role::Bg);
                        }
                    }
                }
                let (up, del) = crate::roles::diff(&role_cur, &cur);
                if !up.is_empty() || !del.is_empty() {
                    for (tid, r) in &up {
                        skel.maps.role_map.update(
                            &tid.to_ne_bytes(),
                            &(*r as u32).to_ne_bytes(),
                            MapFlags::ANY,
                        )?;
                    }
                    for tid in &del {
                        let _ = skel.maps.role_map.delete(&tid.to_ne_bytes());
                    }
                    let d = skel.maps.data_data.as_mut().context("no .data")?;
                    d.role_gen = d.role_gen.wrapping_add(1).max(1);
                    sess.role_changes += (up.len() + del.len()) as u64;
                    role_cur = cur;
                    // DECK-01: which threads hold a role (the class export shows the
                    // classifier's verdict, before roles apply), for unprivileged checks.
                    let mut by: std::collections::BTreeMap<&str, Vec<u32>> = Default::default();
                    for (t, r) in &role_cur {
                        by.entry(r.name()).or_default().push(*t);
                    }
                    by.values_mut().for_each(|v| v.sort_unstable());
                    let tmp = run_dir.join("roles.json.tmp");
                    if std::fs::write(&tmp, serde_json::to_vec(&by)?).is_ok() {
                        let _ = std::fs::rename(&tmp, run_dir.join("roles.json"));
                    }
                }
            }
            let now = read_counters(&skel)?;
            let delta = now.delta(&prev);
            let interval_s = last_tick.elapsed().as_secs_f64();
            let rates = Rates::from_delta(&delta, interval_s);
            if let Some(c) = sess.at.as_mut() {
                let sig = crate::autotune::Signals::from_delta(&delta, interval_s, nr_cpus_online);
                let evs = c.step(&sig, freeze_path.exists());
                for ev in &evs {
                    at_log(ev, t0.elapsed().as_secs_f64(), Some(&sig));
                }
                let want = c.current();
                if want != applied {
                    // defence in depth: the same validation as a manual tune
                    match want.validate().and_then(|_| {
                        ensure!(
                            cfg.policy == "adaptive",
                            "autotune needs the adaptive policy"
                        );
                        Ok(())
                    }) {
                        Ok(()) => {
                            let d = skel.maps.data_data.as_mut().context("no .data")?;
                            write_tunables(d, &want);
                            applied = read_tunables(d);
                        }
                        Err(e) => {
                            eprintln!("aegis: autotune proposal refused: {e:#}");
                            sess.tune_error = Some(format!("autotune: {e:#}"));
                        }
                    }
                }
            }
            sess.applied = Some(applied);
            println!(
                "[{:>6.1}s] {}",
                t0.elapsed().as_secs_f64(),
                rates.line(now.tasks_on_ext())
            );
            if let Some(g) = guard.as_mut() {
                let s = crate::progress::Sample {
                    interval_s,
                    nr_cpus: nr_cpus_online,
                    stop_preempted: delta.get("stop_preempted"),
                    stop_blocked: delta.get("stop_blocked"),
                    run_ns: delta.get("run_ns"),
                    enqueue: delta.get("enqueue"),
                };
                if let Some(t) = g.step(&s, t0.elapsed().as_secs_f64()) {
                    eprintln!("aegis: progress guard tripped: {}: detaching", t.reason);
                    guard_trip = Some(t);
                }
            }
            // Phase 41: the partial-mode check runs in BPF (ops.enable(), counter
            // policy_violation); the full /proc census (21 ms per pass on a desktop) only every
            // CENSUS_EVERY intervals, or at once when the BPF counter moves.
            let bpf_violations = if cfg.switch_all {
                0
            } else {
                now.get("policy_violation")
            };
            let census_due =
                sess.timing.intervals.is_multiple_of(CENSUS_EVERY) || bpf_violations != 0;
            let census_t0 = Instant::now();
            let mut cen = if census_due {
                census(Path::new("/proc"))
            } else {
                last_cen.clone()
            };
            // In switch-all mode every fair thread is on sched_ext by design: "violations"
            // (non-SCHED_EXT threads on sched_ext) only mean something in partial mode.
            if census_due && !cfg.switch_all && cen.violations != 0 {
                // /proc/<pid>/sched is read without locks: a task changing policy can be seen
                // half-updated. Confirm once before acting (fail-safe either way).
                std::thread::sleep(Duration::from_millis(200));
                cen = census(Path::new("/proc"));
            }
            if census_due {
                sess.timing.last_census_ms = census_t0.elapsed().as_secs_f64() * 1e3;
                sess.timing.max_census_ms =
                    sess.timing.max_census_ms.max(sess.timing.last_census_ms);
            }
            if !cfg.switch_all && (cen.violations != 0 || bpf_violations != 0) {
                eprintln!(
                    "aegis: {} non-SCHED_EXT thread(s) on sched_ext ({} seen by ops.enable()): detaching",
                    cen.violations, bpf_violations
                );
                stop_reason = "partial-mode violation";
                break;
            }
            runfiles::write_stats(
                run_dir,
                &StatsFile {
                    scheduler: OPS_NAME,
                    pid: std::process::id(),
                    running: true,
                    started_unix: sess.started_unix,
                    elapsed_s: t0.elapsed().as_secs_f64(),
                    config: cfg,
                    tasks_on_ext: now.tasks_on_ext(),
                    totals: sess.totals(&now).to_map(),
                    last_interval: Some(&rates),
                    census: &cen,
                    kernel_events: &sysfs.snapshot().events,
                    invariants: None,
                    exit: None,
                    tunables_applied: Some(applied),
                    tunables_changes: sess.tune_changes,
                    tunables_error: sess.tune_error.as_deref(),
                    autotune: sess.at.as_ref().map(|c| c.status()),
                    stop_reason: None,
                    progress_guard: guard.as_ref().map(|g| g.status()),
                    loop_timing: &sess.timing,
                    roles: sess
                        .role_rules
                        .as_ref()
                        .map(|_| role_stats(&role_cur, sess.role_changes)),
                    auto_bg: sess.auto_bg.as_ref().map(|a| a.status.clone()),
                    restarts: &sess.restarts,
                    groups: read_groups(&skel, cfg, &mut grp_paths),
                },
            )?;
            last_cen = cen;
            if cfg.export_classes
                && let Err(e) = crate::classexport::dump(&skel.maps.aegis_classes, run_dir)
            {
                eprintln!("aegis: classes.json: {e:#}");
            }
            sess.timing.intervals += 1;
            sess.timing.last_loop_ms = loop_t0.elapsed().as_secs_f64() * 1e3;
            sess.timing.max_loop_ms = sess.timing.max_loop_ms.max(sess.timing.last_loop_ms);
            if guard_trip.is_some() {
                sess.last_rates = Some(rates);
                stop_reason = "progress guard";
                break;
            }
            if verbose {
                eprintln!("          census: {last_cen:?}");
            }
            prev = now;
            sess.last_rates = Some(rates);
            last_tick = Instant::now();
        }
        if let Some(rb) = &trace_rb {
            rb.consume()?;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let detect = Instant::now();

    // ---- detach: dropping the link unregisters the ops (synchronous: bpf_scx_unreg waits for
    // the disable work) and the kernel moves every task back to fair. Kernel events live under
    // /sys/kernel/sched_ext/root and vanish with the scheduler: capture them first.
    let events = sysfs.snapshot().events;
    drop(link);
    let disabled = sysfs.wait_state("disabled", Duration::from_secs(5));
    // Programs/maps are still loaded (skel alive): final counters include unload callbacks.
    let final_counters = read_counters(&skel)?;
    // Phase 07: cost per callback (non-zero only with kernel.bpf_stats_enabled=1)
    {
        use libbpf_rs::skel::Skel;
        let ps = crate::observe::progs_stats(skel.object());
        let _ = std::fs::write(
            run_dir.join("prog_stats.json"),
            serde_json::to_string_pretty(&ps).unwrap_or_default(),
        );
    }
    if let Some(rb) = trace_rb {
        // exit_task records of the detach are in the ring buffer now
        rb.consume()?;
        drop(rb);
        if let Some(t) = sess.trace.as_mut() {
            for (i, v) in t.tw.iter_mut().enumerate() {
                let key = (i as u32).to_ne_bytes();
                if let Some(pc) = skel.maps.tw_counters.lookup_percpu(&key, MapFlags::ANY)? {
                    *v += pc
                        .iter()
                        .map(|b| u64::from_ne_bytes(b[..8].try_into().unwrap()))
                        .sum::<u64>();
                }
            }
        }
    }
    let exit = read_exit(&skel, kbtf);
    let cen = census(Path::new("/proc"));
    let elapsed = t0.elapsed().as_secs_f64();
    let instance_s = it0.elapsed().as_secs_f64();
    // Phase 18: a CPU can go offline during the run (hotplug ejects the scheduler): bound the
    // capacity with the larger of the start and end online counts. Invariants are checked on
    // this instance's counters (its own lifetime), the totals are cumulative.
    let nr_cpus = std::thread::available_parallelism()
        .map(|n| n.get() as u64)
        .unwrap_or(1)
        .max(nr_cpus_online);
    let inv = invariants(&final_counters, nr_cpus, instance_s);

    // Phase 20b: restart decision.
    let mut end = End::Stop;
    if stop_reason == "ejected by kernel"
        && let Some(e) = exit.as_ref()
        && sess
            .ecodes
            .should_restart(e.kind_name.as_deref(), e.exit_code)
    {
        if !cfg.restart {
            stop_reason = "ejected by kernel (restart requested, --no-restart)";
        } else if shutdown.load(Ordering::SeqCst) {
            stop_reason = "signal";
        } else if t0.elapsed() + Duration::from_secs(1) >= cfg.duration {
            stop_reason = "duration elapsed";
        } else if !sess.limiter.allow(detect) {
            sess.restarts.refused += 1;
            stop_reason = "restart limit reached (--restart-max)";
            eprintln!(
                "aegis: more than {} restarts in 60 s: not restarting",
                cfg.restart_max
            );
        } else {
            sess.restarts.count += 1;
            sess.restarts.events.push(crate::restart::Event {
                n: sess.restarts.count,
                t_s: detect.duration_since(t0).as_secs_f64(),
                exit_kind: e.kind_name.clone(),
                exit_code: format!("{:#x}", e.exit_code),
                reason: sess.ecodes.reason(e.exit_code),
                msg: e.msg.clone(),
                instance_s,
                downtime_ms: None,
                attempts: 0,
                invariant_failures: inv
                    .iter()
                    .filter(|i| !i.holds && i.exact)
                    .map(|i| format!("{}: {}", i.name, i.detail))
                    .collect(),
            });
            end = End::Restart(detect);
        }
    }
    let restarting = matches!(end, End::Restart(_));
    let totals = sess.totals(&final_counters);
    runfiles::write_stats(
        run_dir,
        &StatsFile {
            scheduler: OPS_NAME,
            pid: std::process::id(),
            running: restarting,
            started_unix: sess.started_unix,
            elapsed_s: elapsed,
            config: cfg,
            tasks_on_ext: final_counters.tasks_on_ext(),
            totals: totals.to_map(),
            last_interval: sess.last_rates.as_ref(),
            census: &cen,
            kernel_events: &events,
            invariants: Some(&inv),
            exit: exit.as_ref(),
            tunables_applied: Some(applied),
            tunables_changes: sess.tune_changes,
            tunables_error: sess.tune_error.as_deref(),
            autotune: sess.at.as_ref().map(|c| c.status()),
            stop_reason: (!restarting).then_some(stop_reason),
            progress_guard: guard.as_ref().map(|g| g.status()),
            loop_timing: &sess.timing,
            roles: sess
                .role_rules
                .as_ref()
                .map(|_| role_stats(&role_cur, sess.role_changes)),
            auto_bg: sess.auto_bg.as_ref().map(|a| a.status.clone()),
            restarts: &sess.restarts,
            groups: read_groups(&skel, cfg, &mut grp_paths),
        },
    )?;
    sess.carried = totals.clone();
    if let Some(e) = &exit {
        eprintln!(
            "aegis: exit kind={} ({}) code={:#x} reason={:?} msg={:?}",
            e.kind,
            e.kind_name.as_deref().unwrap_or("?"),
            e.exit_code,
            e.reason,
            e.msg
        );
    }
    if restarting {
        eprintln!(
            "aegis: unloaded by the kernel after {instance_s:.1}s (total {elapsed:.1}s); sched_ext state={}",
            sysfs.state()
        );
        for i in inv.iter().filter(|i| !i.holds && i.exact) {
            eprintln!("aegis: invariant FAIL {:<26} {}", i.name, i.detail);
        }
    } else {
        eprintln!(
            "aegis: stopped ({stop_reason}) after {elapsed:.1}s; sched_ext state={}",
            sysfs.state()
        );
        eprintln!("aegis: totals {:?}", totals.to_map());
        let nz: Vec<_> = events.iter().filter(|(_, v)| *v != 0).collect();
        eprintln!("aegis: kernel events (non-zero) {nz:?}");
        for i in &inv {
            let tag = match (i.holds, i.exact) {
                (true, _) => "ok  ",
                (false, true) => "FAIL",
                (false, false) => "WARN",
            };
            eprintln!("aegis: invariant {tag} {:<26} {}", i.name, i.detail);
        }
    }
    ensure!(
        disabled,
        "sched_ext did not return to disabled within 5s: run scripts/recover.sh --apply"
    );
    // Let the skeleton drop (unloads programs/maps) before returning.
    drop(skel);
    if let Some(t) = guard_trip {
        // detached cleanly, but the run failed: make it visible to scripts (exit status 1)
        bail!("progress guard tripped at {:.1}s: {}", t.t_s, t.reason);
    }
    Ok(end)
}

#[cfg(test)]
mod pack_tests {
    use super::effective_pack;

    #[test]
    fn auto_pack_is_a_quarter_of_the_cpus_on_big_machines() {
        assert_eq!(effective_pack(0, true, 24), 6);
        assert_eq!(effective_pack(0, true, 8), 2);
        assert_eq!(effective_pack(0, true, 4), 0);
        assert_eq!(effective_pack(12, true, 24), 12);
        assert_eq!(effective_pack(0, false, 24), 0);
    }
}
