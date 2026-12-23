//! aegis-sched — CLI for the Aegis Phase 01 sched_ext scheduler.
//!
//!   check              unprivileged readiness checks (no BPF loaded)
//!   start [--dry-run]  load + attach the scheduler in partial mode for a bounded duration
//!   stop               SIGINT the running loader (graceful detach)
//!   status [--json]    sched_ext sysfs state, per-thread census, live counters
//!   run -- CMD...      run CMD with policy SCHED_EXT (unprivileged)
//!   eevdf-tune         TUNE-01: the classifier drives stock EEVDF (sched_setattr), no sched_ext
//!   observe            Phase 02 tp_btf observer: per-task windows as aegis.taskwin/v1 JSONL (root)

#[allow(
    clippy::all,
    clippy::pedantic,
    non_camel_case_types,
    non_snake_case,
    non_upper_case_globals,
    dead_code,
    unused
)]
mod bpf {
    include!(concat!(env!("OUT_DIR"), "/aegis.skel.rs"));
}
#[allow(
    clippy::all,
    clippy::pedantic,
    non_camel_case_types,
    non_snake_case,
    non_upper_case_globals,
    dead_code,
    unused
)]
mod bpf_observe {
    include!(concat!(env!("OUT_DIR"), "/observe.skel.rs"));
}
mod autobg;
mod autotune;
mod btf;
mod classexport;
mod config;
mod counters;
mod groups;
mod loader;
mod observe;
mod progress;
mod restart;
mod roles;
mod runfiles;
mod tune;
#[allow(non_snake_case)]
mod scx_enums {
    include!(concat!(env!("OUT_DIR"), "/scx_enums.rs"));
}
mod sysfs;
mod vmguard;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Parser)]
#[command(
    name = "aegis-sched",
    version,
    about = "Aegis sched_ext scheduler (partial mode; switch-all only inside a VM)"
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
#[allow(clippy::large_enum_variant)] // parsed once at startup
enum Cmd {
    /// Unprivileged readiness checks; opens and configures the BPF object without loading it.
    Check {
        #[arg(long)]
        json: bool,
    },
    /// Load and attach the scheduler (root). Always partial mode, always bounded in time.
    Start {
        /// Time slice granted to each task, in microseconds [50, 100000]. Default 10000 under
        /// --profile p10 (ADR 0037), 20000 otherwise.
        #[arg(long)]
        slice_us: Option<u64>,
        /// FIFO order in the shared DSQ instead of weighted vtime.
        #[arg(long)]
        fifo: bool,
        /// Stop automatically after this many seconds [1, 3600].
        #[arg(long, default_value_t = 30)]
        duration: u64,
        /// sched_ext watchdog: eject if a runnable task waits longer than this (ms) [1000, 30000].
        #[arg(long, default_value_t = 5_000)]
        watchdog_ms: u32,
        /// Counter print/stats-file interval in milliseconds.
        #[arg(long, default_value_t = 1_000)]
        interval_ms: u64,
        #[arg(long, default_value = runfiles::DEFAULT_RUN_DIR)]
        run_dir: PathBuf,
        /// Validate and print what would be loaded, without loading anything.
        #[arg(long)]
        dry_run: bool,
        #[arg(short, long)]
        verbose: bool,
        /// Phase 03: disable per-task windows + classifier in the callbacks (Phase 01 behaviour).
        #[arg(long)]
        no_classify: bool,
        /// Classifier window length in milliseconds [10, 10000].
        #[arg(long, default_value_t = 100)]
        window_ms: u64,
        /// Write the classifier decision trace (aegis.taskwin/v2 JSONL) to FILE.
        #[arg(long)]
        trace: Option<PathBuf>,
        /// Phase 04 policy: adaptive (ADR 0010, default) or simple (Phase 01).
        #[arg(long, default_value = "adaptive")]
        policy: String,
        /// Adaptive-policy defaults (ADR 0013): p10 (default: no class slices, fast select,
        /// victim local, LAT timer 250 us, light sleepers to the head at 30 permille) or p04
        /// (Phase 04/06 behaviour). Other flags apply on top; ignored with --policy simple.
        #[arg(long, default_value = "p10")]
        profile: String,
        /// Ablation: disable wakeup preemption of cpu_bound tasks.
        #[arg(long)]
        no_preempt: bool,
        /// Ablation: single DSQ instead of LAT/BATCH.
        #[arg(long)]
        no_dsqs: bool,
        /// Ablation: same slice for every class.
        #[arg(long)]
        no_class_slices: bool,
        /// Ablation: no idle kicks / SMT-aware placement.
        #[arg(long)]
        no_smt: bool,
        /// Ablation: do not bound the LAT wait to one tick.
        #[arg(long)]
        no_tick_bound: bool,
        /// Phase 07: preemption victim search order: prev (default), here, locality.
        #[arg(long, default_value = "prev")]
        victim_order: String,
        /// Phase 07: skip the idle-CPU search when no CPU is idle (ADR 0012).
        #[arg(long)]
        fast_select: bool,
        /// P08: re-queue a preempted cpu_bound victim on its own CPU (cache warmth).
        #[arg(long)]
        victim_local: bool,
        /// Opt-in: bound the LAT wait with a BPF timer of this period (µs, 0 = off, [50, 20000]),
        /// independent of CONFIG_HZ (the tick bound waits up to one tick).
        #[arg(long)]
        lat_timer_us: Option<u64>,
        /// Phase 09: light sleepers (cpu share <= N permille, 0 = off) join the head of the queue.
        #[arg(long)]
        clamp_head_pm: Option<u32>,
        /// Phase 11 tunable: LAT picks in a row before a waiting BATCH task is served [1, 64].
        #[arg(long, default_value_t = 4)]
        lat_burst: u32,
        /// Phase 11 tunable: class slice of latency classes (µs, mechanism C).
        #[arg(long, default_value_t = 3_000)]
        slice_lat_us: u64,
        /// Phase 11 tunable: class slice of cpu_bound tasks (µs, mechanism C).
        #[arg(long, default_value_t = 20_000)]
        slice_batch_us: u64,
        /// Count migrations by the last scheduler placement path (diagnostic overhead).
        #[arg(long)]
        migration_stats: bool,
        /// Prefer tasks last run on the dispatching CPU, with bounded fallback.
        #[arg(long)]
        local_dispatch: bool,
        /// Phase 13: wake-graph groups; no wakeup preemption inside the wakee's group.
        #[arg(long)]
        wake_group: bool,
        /// DECK-01: a wakeup never preempts a thread of its own process (a game's cpu_bound render
        /// thread feeding its workers). See docs/steam-deck.md.
        #[arg(long)]
        sibling_guard: bool,
        /// Phase 13b: tick bound also ends a non-latency slice when the local DSQ has waiters.
        #[arg(long)]
        tick_local: bool,
        /// Phase 13c: the LAT timer also kicks CPUs whose local DSQ waits behind a cpu_bound task.
        #[arg(long)]
        local_timer: bool,
        /// Phase 13e: honor the sync wake hint (wakee placed on the waker's CPU) only when the
        /// waker is a latency-class task; otherwise look for a really idle CPU. Implied by
        /// --profile p10 (ADR 0015).
        #[arg(long)]
        sync_guard: bool,
        /// Phase 18: with --victim-local, send the preempted task to the shared DSQs when this
        /// CPU has not called dispatch() for 100 ms and a shared DSQ it serves is not empty
        /// (fixes the all-CPUs-preempted watchdog stall). Implied by --profile p10 (ADR 0016).
        #[arg(long)]
        victim_drain: bool,
        /// Phase 20: ignore the sync wake hint on every wakeup (scx_flash's rule), instead of
        /// keeping it for latency-class wakers (--sync-guard). For A/B comparison.
        #[arg(long)]
        sync_strip: bool,
        /// Phase 20: a waking kernel thread bound to one CPU preempts that CPU (matters in
        /// switch-all mode, where kernel threads run on sched_ext). Implied by --profile p10
        /// (ADR 0017).
        #[arg(long)]
        kthread_boost: bool,
        /// Disable the --kthread-boost implied by --profile p10.
        #[arg(long)]
        no_kthread_boost: bool,
        /// Phase 21: honour a sync wakeup hint only from wakers that, by a per-waker EWMA,
        /// usually block within --sync-learn-us of their sync wakeups.
        /// Implied by --profile p10 (ADR 0019).
        #[arg(long)]
        sync_learn: bool,
        /// Phase 21: block window of --sync-learn, in µs.
        #[arg(long, default_value_t = 50)]
        sync_learn_us: u64,
        /// Phase 22: order the LAT queue by least attained service: key = enqueue time +
        /// --las-w x (CPU time received since the last wakeup, capped at --las-cap-us).
        #[arg(long)]
        las: bool,
        #[arg(long, default_value_t = 4)]
        las_w: u64,
        #[arg(long, default_value_t = 2000)]
        las_cap_us: u64,
        /// Phase 22 v2: add (CPU share in permille) x N ns to the LAS key; 0 = off.
        #[arg(long, default_value_t = 0)]
        las_pm_ns: u64,
        /// Phase 22 v3: with --las, light tasks (CPU share <= --clamp-head-pm) go to the head.
        #[arg(long)]
        las_head: bool,
        /// Phase 23: CoDel on the LAT queue: when the minimum wait of latency-class tasks over
        /// --codel-interval-ms exceeds --codel-target-us, tasks using more than
        /// --codel-ecpu-pm permille of their time on CPU are queued as batch.
        #[arg(long)]
        codel: bool,
        #[arg(long, default_value_t = 1000)]
        codel_target_us: u64,
        #[arg(long, default_value_t = 100)]
        codel_interval_ms: u64,
        #[arg(long, default_value_t = 50)]
        codel_ecpu_pm: u32,
        /// FAIR-B: a latency-class task whose CPU share of its own time exceeds this many
        /// permille loses the latency class for that enqueue (no LAT queue, no wakeup
        /// preemption); 0 = off [0, 1000]. Default 800 under --profile p10 (ADR 0036), with
        /// --lat-cap-gate-pm. See docs/fair/FAIR-02-latcap.md.
        #[arg(long)]
        lat_cpu_cap: Option<u32>,
        /// FAIR-F: apply --lat-cpu-cap only while latency-class tasks above the cap use more than
        /// this many permille of the machine for two 500 ms windows in a row; 0 = always
        /// [0, 1000]. Default 250 under --profile p10 (ADR 0036). See docs/fair/FAIR-06-latgate.md.
        #[arg(long)]
        lat_cap_gate_pm: Option<u32>,
        /// Phase 20b: when a CPU-bound task's slice expires, keep it on the CPU if its vtime is
        /// not after the head of the queue it competes in (honours nice between two tasks).
        /// Implied by --profile p10 (ADR 0018).
        #[arg(long)]
        fair_keep: bool,
        /// Phase 30: SCX_ENQ_IMMED on local-DSQ inserts; a task preempted by a higher class
        /// (RT) or unable to run at once is handed back to the shared DSQs (replaces the
        /// deprecated ops.cpu_release).
        #[arg(long)]
        enq_immed: bool,
        /// Phase 30: the loader's own threads go to the head of their CPU's local DSQ (but
        /// without preempting), so its /proc scan is not starved in switch-all mode.
        #[arg(long)]
        self_boost: bool,
        /// Phase 32: publish each task's class (classifier, ADR 0009) in a pinned BPF hash map
        /// /sys/fs/bpf/aegis/classes (key: tid) and, every stats interval, in
        /// /run/aegis-sched/classes.json (per task and per cgroup), for other policies (cgroups,
        /// qdisc) to consume. Updated only on class changes and task exit.
        #[arg(long)]
        export_classes: bool,
        /// Phase 32 E3: frequency target for schedutil (scx_bpf_cpuperf_set): off (never set;
        /// under schedutil our tasks then count as zero utilisation), util (EWMA busy time +25 %),
        /// class (util, and the maximum while a latency-class task runs). Only acts with the
        /// schedutil governor (amd-pstate passive/guided here).
        #[arg(long, default_value = "off", value_parser = ["off", "util", "class"])]
        cpuperf: String,
        /// Phase 31: with no idle CPU (needs --fast-select, in p10), a wakeup from another LLC
        /// goes to the waker's CPU instead of prev_cpu (wake-affine across CCXs). Requires --llc-batch.
        /// Implied by --profile p10 with --llc-batch and --local-dispatch-batch (ADR 0024).
        #[arg(long)]
        wake_llc: bool,
        /// Phase 31: --wake-llc conditions, bit 0 = sync wakeups only, bit 1 = the waker's LLC
        /// BATCH queue is not longer than prev_cpu's, bit 2 = not for latency-class wakees, bit 3 =
        /// cpu_bound wakees only (SERVER-03). Default 1: sync only (socket and pipe wakeups;
        /// a thread pool woken by futex stays put, R7 encoder).
        /// Default: 1, or 9 with --server.
        #[arg(long)]
        wake_llc_mode: Option<u32>,
        /// SERVER-06: server profile on top of --profile: the mechanisms that won in
        /// SERVER-03..05 (so far --wake-llc-mode 9: saturated cross-LLC sync wakeups pulled to
        /// the waker only for cpu_bound wakees). Not the default: worse on a game under load.
        #[arg(long)]
        server: bool,
        /// Phase 30: the global vtime clock advances only on fresh runs, not on resumes after a
        /// preemption (honours nice with many unpinned low-priority tasks, C1d).
        /// Implied by --profile p10 (ADR 0023).
        #[arg(long)]
        vclock_fresh: bool,
        /// Disable the --vclock-fresh fix implied by --profile p10.
        #[arg(long)]
        no_vclock_fresh: bool,
        /// Phase 31: with --vclock-fresh, a run that started from a direct local insert (idle
        /// CPU, per-CPU kthread) does not advance the global vtime clock either.
        #[arg(long)]
        vclock_queued: bool,
        /// Disable the CCX-local wakeup bundle implied by --profile p10 (--llc-batch,
        /// --local-dispatch-batch, --wake-llc; ADR 0024). Explicit flags still apply.
        #[arg(long)]
        no_wake_llc: bool,
        /// Phase 13f: a wakeup takes its idle prev_cpu before the default idle-core search.
        /// Implied by --profile p10 (ADR 0016).
        #[arg(long)]
        prev_idle: bool,
        /// Turns the default --prev-idle off (ablation).
        #[arg(long)]
        no_prev_idle: bool,
        /// Phase 16: role rules file (audio/render/fg -> latency class, bg -> cpu_bound);
        /// rescanned every statistics interval. See docs/phase-16.md.
        #[arg(long)]
        roles: Option<std::path::PathBuf>,
        /// INF-03: processes holding a GPU / accelerator device open (/dev/nvidia*,
        /// /dev/dri/renderD*, /dev/kfd, /dev/accel/*) take the fg role (latency class); rules
        /// appended after any --roles file. See docs/inference/inf-03.md.
        #[arg(long)]
        gpu_fg: bool,
        /// DECK-01: like --gpu-fg, but only for processes that also map a graphics API library
        /// (Vulkan, GLX, EGL, OpenGL): games and desktop renderers, not headless GPU compute.
        #[arg(long)]
        gpu_fg_gfx: bool,
        /// INF-04: like --gpu-fg, but only for processes that also map a GPU compute runtime
        /// (CUDA, HIP, OpenCL, Level Zero): inference engines, llama.cpp with partial offload;
        /// not a process that merely holds the device open. See docs/inference/inf-04-llamaoff.md.
        #[arg(long)]
        gpu_fg_compute: bool,
        /// INF-03: an unknown-class task (first 3 classifier windows) whose current burst (CPU
        /// time since it last blocked) reaches this many microseconds queues in BATCH instead of
        /// LAT (0 = off) [0, 100000].
        #[arg(long, default_value_t = 0)]
        unknown_batch_us: u64,
        /// FAIR-E: apply --unknown-batch-us (5000 if unset) only while unknown-class tasks use
        /// more than this many permille of the machine for two 500 ms windows in a row (a stream
        /// of new CPU-heavy tasks). 0 = off. Default under --profile p10: 40 with
        /// --churn-ext-share (ADR 0038), 150 without it (ADR 0035); else 0.
        /// See docs/fair/FAIR-05-churn.md.
        #[arg(long)]
        unknown_churn_pm: Option<u32>,
        /// EXP-01 (ADR 0021): label "massive background work" automatically (comm groups of at
        /// least --auto-bg-min-tasks threads using at least --auto-bg-min-cpus CPUs) as bg.
        /// Implied by --profile p10 (ADR 0022).
        #[arg(long)]
        auto_bg: bool,
        /// Disable the --auto-bg label implied by --profile p10.
        #[arg(long)]
        no_auto_bg: bool,
        /// EXP-01: compute the --auto-bg label and report it in stats.json, never publish it.
        #[arg(long)]
        auto_bg_shadow: bool,
        /// EXP-01: minimum live threads sharing one comm.
        #[arg(long, default_value_t = 32)]
        auto_bg_min_tasks: u32,
        /// EXP-01: minimum CPUs used by the group over a statistics interval.
        #[arg(long, default_value_t = 4.0)]
        auto_bg_min_cpus: f64,
        /// EXP-01: maximum mean CPU burst per timeslice of the group (µs): only chatty pools
        /// (hackbench-like), never compute farms such as an encoder's worker threads.
        #[arg(long, default_value_t = 500.0)]
        auto_bg_max_slice_us: f64,
        /// Phase 17: while fewer than N CPUs are busy, wakeups fill the first N CPUs (whole
        /// cores, LLC by LLC) so the other LLCs can stay idle; 0 = off. Unset with --profile p10:
        /// a quarter of the CPUs on machines with at least 8 (ADR 0025, Phase 32: low-load
        /// energy), else off.
        #[arg(long)]
        pack: Option<u32>,
        /// Phase 32: do not pack sync wakeups (request/response chains such as R9 keep the
        /// default placement; the pack set still takes the other low-load wakeups). Implied by
        /// --profile p10 when --pack is not given (ADR 0025 addendum).
        #[arg(long)]
        pack_skip_sync: bool,
        /// Phase 33: a sync wakeup from one of our tasks targets the waker's LLC (prev_cpu if
        /// idle there, else an idle CPU of that LLC), like EEVDF's wake_affine.
        /// On by default in the p10 profile since ADR 0029.
        #[arg(long)]
        sync_affine: bool,
        /// ADR 0029: turns the default --sync-affine off.
        #[arg(long)]
        no_sync_affine: bool,
        /// Phase 42: --sync-affine applies while fewer than this many CPUs are busy
        /// (0 = an eighth of the CPUs, at least 1).
        #[arg(long, default_value_t = 0)]
        sync_affine_busy: u32,
        /// Phase 36: a preempted victim is not kept on its CPU while a latency task waits in
        /// the shared LAT DSQ (else the waiting task needs the LAT timer).
        #[arg(long)]
        victim_lat_yield: bool,
        /// Phase 37: a latency wakeup that finds no cpu_bound victim preempts a CPU running a
        /// mixed task (O(1)-style: the lowest-priority running task), with refusal counters.
        #[arg(long)]
        victim_any: bool,
        /// KYBER-01: the FAIR-E churn gate (--unknown-churn-pm) compares unknown-class run
        /// time with the run time of all tasks this scheduler ran, not with the whole machine
        /// (a build confined to part of the CPUs stayed under the gate), with a 2 s hysteresis.
        /// Implied by --profile p10 (ADR 0038).
        #[arg(long)]
        churn_ext_share: bool,
        /// Disable --churn-ext-share (ADR 0038 default): the gate share is taken over the whole
        /// machine again, and --unknown-churn-pm defaults to 150 (ADR 0035).
        #[arg(long)]
        no_churn_ext_share: bool,
        /// Phase 37b: wakeups of not-yet-classified tasks (first ~300 ms) may preempt a
        /// cpu_bound task like latency-class ones (else they wait for the LAT timer).
        /// Implied by --profile p10 (ADR 0026).
        #[arg(long)]
        preempt_unknown: bool,
        /// Disable the --preempt-unknown implied by --profile p10.
        #[arg(long)]
        no_preempt_unknown: bool,
        /// GAMING-02: wakeups of MIXED tasks whose CPU share is at most --preempt-mixed-pm
        /// permille may preempt a cpu_bound task (a game's main thread under load).
        /// On by default in the p10 profile since ADR 0030.
        #[arg(long)]
        preempt_mixed: bool,
        /// ADR 0030: turns the default --preempt-mixed off.
        #[arg(long)]
        no_preempt_mixed: bool,
        /// GAMING-02: CPU share bound for --preempt-mixed, permille [1, 1000].
        #[arg(long, default_value_t = 500)]
        preempt_mixed_pm: u32,
        /// GAMING-03: a latency wakeup issued by the task running on this CPU does not preempt
        /// that task unless the wakeup is synchronous (fan-out from a CPU-bound thread).
        #[arg(long)]
        victim_not_waker: bool,
        /// SERVER-04: critical-path shadow mode; counts "task A blocks on its usual waker B"
        /// predictions, their precision and B's run-queue wait; changes no decision.
        #[arg(long)]
        cp_shadow: bool,
        /// SERVER-02 L1: lock-holder inversion. When a latency-class task blocks, a recent waker
        /// of it that waits in a BATCH queue runs next on that CPU (1 ms slice). See
        /// docs/server-02.md.
        #[arg(long)]
        cp_loan: bool,
        /// SERVER-02 L1: lock-holder inversion from the lock state. A task about to wait on a
        /// contended glibc pthread mutex names its holder (pthread_mutex_t.__owner, read by an
        /// fentry program on futex_wait); a holder of the same process waiting in a run queue
        /// is pulled to a CPU, and re-queued at the BATCH head while it holds the lock.
        /// Rust std mutexes have no owner and are not covered. See docs/server-02.md.
        #[arg(long)]
        futex_boost: bool,
        /// --futex-boost actions (bits): 1 pull a holder waiting in a shared queue, 2 preempt the
        /// CPU whose local queue holds it, 4 re-queue a preempted holder at the BATCH head, 8 a
        /// running holder with waiters is not chosen as a preemption victim.
        /// 0 = observe only (counters). Default 13: bit 2 cost L1 SLO 26 -> 5% (docs/server-02.md).
        #[arg(long, default_value_t = 13)]
        futex_boost_mode: u32,
        /// GAMING-03: a waking cpu_bound task whose vtime lags a running cpu_bound task by at
        /// least --batch-lag-us preempts it (EEVDF-like).
        /// Default under the p10 profile with --batch-lag-mode 37 (ADR 0032).
        #[arg(long)]
        batch_lag_preempt: bool,
        /// Disable --batch-lag-preempt (ADR 0032 default).
        #[arg(long)]
        no_batch_lag_preempt: bool,
        /// GAMING-03: lag threshold for --batch-lag-preempt, µs [100, 20000].
        #[arg(long, default_value_t = 2000)]
        batch_lag_us: u32,
        /// GAMING-04: --batch-lag-preempt sides, bits: 1 = wakeup, 2 = tick, 4 = only for
        /// fan-out tasks (woke >= 8 threads of their own process recently), 8 = wakeup-side
        /// victim on prev_cpu's LLC only, 16 = wakeup side only when the wakee is not behind the
        /// head of its BATCH queue, 32 = the victim returns to the vtime order (not victim-local).
        /// Default 37 = wakeup side, fan-out tasks only, victim back to the vtime order (ADR 0032).
        #[arg(long, default_value_t = 37)]
        batch_lag_mode: u32,
        /// Phase 38: with no idle CPU, a sync wakeup from a waker that learned to block right
        /// after goes to the waker's local DSQ (EEVDF wake_affine-like, ping-pong locality).
        #[arg(long)]
        sync_local: bool,
        /// Phase 38: local sync inserts in a row on one CPU while shared DSQs wait [1, 64]
        #[arg(long, default_value_t = 4)]
        sync_local_burst: u32,
        /// Phase 39: L3-heavy tasks (per-CPU PMU cache-misses per us of CPU time) of different
        /// processes are spread over the LLCs when an idle CPU allows it.
        #[arg(long)]
        cache_spread: bool,
        /// Phase 39: L2 misses per us of CPU time above which a task is heavy [1, 1000]
        #[arg(long, default_value_t = 20)]
        cache_heavy_rate: u32,
        /// Phase 39: --cache-spread also separates threads of one process.
        #[arg(long)]
        cache_spread_threads: bool,
        /// Phase 39: minimum time between two moves of one task (ms) [1, 10000]
        #[arg(long, default_value_t = 100)]
        cache_move_gap_ms: u64,
        /// Phase 40 (experimental, mixed results): with --cache-spread, queue a heavy task on the
        /// BATCH DSQ of a less loaded LLC when no idle CPU can be claimed.
        #[arg(long)]
        cache_queue: bool,
        /// Phase 41: disable the dispatch() fast exit when every shared DSQ is empty.
        #[arg(long)]
        no_fast_dispatch: bool,
        /// Phase 25: latency-class wakeups prefer an idle CPU among the N best-ranked by CPPC
        /// highest_perf (amd-pstate preferred cores); 0 = off.
        #[arg(long, default_value_t = 0)]
        prefcore: u32,
        /// Phase 24: with --llc-batch, a steal from another LLC skips tasks that ran less than
        /// N µs ago (cache-hot) among the first 8; 0 = off.
        #[arg(long, default_value_t = 0)]
        steal_cold_us: u64,
        /// Phase 26: grant up to N fast-turnover cores (batch slice --realloc-slice-us) to
        /// latency work while the LAT queue has a standing wait (--codel-* signal); 0 = off.
        #[arg(long, default_value_t = 0)]
        realloc: u32,
        #[arg(long, default_value_t = 1000)]
        realloc_slice_us: u64,
        /// Phase 27: with --roles, bg tasks are placed in the --pack set at any load and
        /// audio/render/fg tasks on the --prefcore CPUs.
        #[arg(long)]
        qos: bool,
        /// Phase 12 A: --local-dispatch restricted to BATCH (LAT stays strictly ordered).
        #[arg(long)]
        local_dispatch_batch: bool,
        /// Phase 12 B: one BATCH DSQ per LLC with bounded work stealing across LLCs.
        #[arg(long)]
        llc_batch: bool,
        /// Phase 28: one LAT DSQ per LLC (own LLC first, then the oldest other LAT head).
        #[arg(long)]
        llc_lat: bool,
        /// Phase 28: honour cgroup cpu.weight (leaf group weight shared by its runnable tasks).
        #[arg(long)]
        cgroup_weight: bool,
        /// FAIR-G: charge vtime with the fair class's nice weight instead of sched_ext's weight,
        /// rounded to 1..10000 (nice 19: 1% instead of 1.46%). Implied by --profile p10
        /// (ADR 0036). See docs/fair/FAIR-06-latgate.md.
        #[arg(long)]
        exact_nice: bool,
        /// Disable the --exact-nice implied by --profile p10.
        #[arg(long)]
        no_exact_nice: bool,
        /// SERVER-05: --cgroup-weight over the whole machine: a group is charged for its runnable
        /// tasks only beyond its entitled CPUs (nr_cpus x weight / active weights). Implies
        /// --cgroup-weight.
        #[arg(long)]
        cgroup_share: bool,
        /// FAIR-D: --cgroup-weight over the whole cgroup tree: a group's share is the product of
        /// its weight over its active siblings' at every level (scx_flatcg-like flattening).
        /// Implies --cgroup-weight; not with --cgroup-share. See docs/fair/FAIR-04-hier.md.
        #[arg(long, conflicts_with = "cgroup_share")]
        cgroup_hier: bool,
        /// Phase 28: SCX_OPS_ALLOW_QUEUED_WAKEUP (wakee activated on its own CPU by IPI).
        /// Implied by --profile p10 (ADR 0020).
        #[arg(long)]
        queued_wakeup: bool,
        /// Phase 28: honour cgroup cpu.max (group quota per period, tick granularity).
        #[arg(long)]
        cgroup_max: bool,
        /// SERVER-01: per-cgroup observation (CPU time, run-queue wait, wakeups, waker -> wakee
        /// group edges) exported in stats.json `groups`. Observation only: changes no decision.
        #[arg(long)]
        groups: bool,
        /// VM matrix only: switch-all mode (every fair task scheduled by Aegis). Refused unless
        /// AEGIS_ALLOW_SWITCH_ALL=vm and the machine is a VM (see vmguard.rs). Never on the host.
        #[arg(long)]
        switch_all: bool,
        /// Phase 20: with --switch-all, allow bare metal because an operator is at the
        /// keyboard. Refused unless kernel.sysrq enables SysRq-S (value 1 or bit 0x100), so
        /// Alt+SysRq+S can always hand every task back to the fair class.
        #[arg(long, requires = "switch_all")]
        attended_host: bool,
        /// Phase 14: online self-tuning of the runtime tunables from live counters: off
        /// (default), observe (score only), hill, bandit, ctx (bandit per workload signature).
        /// Adaptive policy only. Freeze with `aegis-sched tune --freeze`.
        #[arg(long, default_value = "off")]
        autotune: String,
        /// Phase 14: stats intervals per evaluation window [2, 60].
        #[arg(long, default_value_t = 4)]
        autotune_window: u32,
        /// Phase 14: seed of the bandit's PRNG.
        #[arg(long, default_value_t = 1)]
        autotune_seed: u64,
        /// Phase 14: LAT wakeup wait counted as slow by the objective (µs) [50, 20000].
        #[arg(long, default_value_t = 500)]
        autotune_slow_us: u64,
        /// Phase 18: detach when the counters show a livelock (tasks preempted while runnable
        /// at a high rate with almost no CPU time per run, no blocking) that the sched_ext
        /// watchdog does not see (docs/phase-18.md). Off by default.
        #[arg(long)]
        progress_guard: bool,
        /// Phase 18: consecutive suspicious stats intervals before the guard trips [2, 60].
        #[arg(long, default_value_t = 5)]
        progress_guard_window: u32,
        /// Phase 20b: do not reload the scheduler when the kernel unloads it with the
        /// SCX_ECODE_ACT_RESTART action (CPU hotplug); by default the loader reloads it with
        /// the same configuration (bounded by --restart-max).
        #[arg(long)]
        no_restart: bool,
        /// Phase 20b: at most N automatic restarts in any 60 s window [1, 1000]; beyond, the
        /// loader stops and the system stays on the fair class.
        #[arg(long, default_value_t = 10)]
        restart_max: u32,
    },
    /// Phase 11 (ADR 0014): change tunables of the running scheduler. Writes
    /// <run-dir>/tunables.json (atomically); the loader validates and applies it within one
    /// stats interval and records the applied values in stats.json. Unset options keep the
    /// value currently applied.
    Tune {
        #[arg(long, default_value = runfiles::DEFAULT_RUN_DIR)]
        run_dir: PathBuf,
        #[arg(long)]
        lat_timer_us: Option<u64>,
        #[arg(long)]
        clamp_head_pm: Option<u32>,
        #[arg(long)]
        lat_burst: Option<u32>,
        #[arg(long)]
        slice_lat_us: Option<u64>,
        #[arg(long)]
        slice_batch_us: Option<u64>,
        /// Phase 14: freeze the online self-tuning (<run-dir>/autotune.freeze): the loader
        /// reverts an in-flight trial to the last accepted tunables and stops changing them.
        #[arg(long, conflicts_with = "unfreeze")]
        freeze: bool,
        /// Phase 14: resume the online self-tuning.
        #[arg(long)]
        unfreeze: bool,
    },
    /// Ask the running loader to detach (SIGINT) and wait for sched_ext to be disabled.
    Stop {
        #[arg(long, default_value = runfiles::DEFAULT_RUN_DIR)]
        run_dir: PathBuf,
    },
    /// Show sched_ext state, per-thread census and live counters.
    Status {
        #[arg(long, default_value = runfiles::DEFAULT_RUN_DIR)]
        run_dir: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// TUNE-01 (root): Aegis's classifier drives the stock fair class (EEVDF) through
    /// sched_setattr: interactive tasks get a short slice request, cpu_bound ones SCHED_BATCH.
    /// No sched_ext scheduler is loaded; every changed task is restored on exit.
    EevdfTune {
        /// Classifier window in milliseconds [1, 60000].
        #[arg(long, default_value_t = 100)]
        window_ms: u64,
        /// Stop after this many seconds [1, 86400] (or when CMD exits).
        #[arg(long, default_value_t = 3600)]
        duration: u64,
        /// Process to tune (repeatable), with its threads and children.
        #[arg(long = "pid")]
        pids: Vec<i32>,
        /// Tune every user task of the system.
        #[arg(long)]
        all: bool,
        /// Windows with the same class before acting [1, 20].
        #[arg(long, default_value_t = 2)]
        stable: u32,
        /// Slice requested for interactive tasks (sched_runtime), microseconds [100, 100000].
        #[arg(long, default_value_t = 500)]
        lat_slice_us: u64,
        /// Leave cpu_bound tasks unchanged (default: SCHED_BATCH).
        #[arg(long)]
        no_batch: bool,
        /// Classify and log, change nothing.
        #[arg(long)]
        dry_run: bool,
        /// JSONL log of every change.
        #[arg(long)]
        log: Option<PathBuf>,
        /// Stop and restore when this file appears (campaign scripts, no signal needed).
        #[arg(long)]
        stop_file: Option<PathBuf>,
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        cmd: Vec<String>,
    },
    /// Phase 02 observer (root): per-task behaviour windows from scheduler tracepoints, under
    /// any scheduler. Watches --pid processes, or launches CMD (as the sudo user) and watches it
    /// and its children. Writes aegis.taskwin/v1 JSONL.
    Observe {
        /// Window length in milliseconds [1, 60000].
        #[arg(long, default_value_t = 100)]
        window_ms: u64,
        /// Stop after this many seconds [1, 3600] (or when CMD exits).
        #[arg(long, default_value_t = 60)]
        duration: u64,
        /// Process to watch (repeatable); its threads and forked children are tracked.
        #[arg(long = "pid")]
        pids: Vec<i32>,
        /// Track every task in the system (costly; for short diagnostics).
        #[arg(long)]
        all: bool,
        /// Output file (default stdout).
        #[arg(long, short)]
        output: Option<PathBuf>,
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        cmd: Vec<String>,
    },
    /// Run a command with scheduling policy SCHED_EXT (inherited by its children).
    Run {
        #[arg(required = true, trailing_var_arg = true, allow_hyphen_values = true)]
        cmd: Vec<String>,
    },
}

fn main() {
    if let Err(e) = real_main() {
        eprintln!("aegis-sched: error: {e:#}");
        std::process::exit(1);
    }
}

fn real_main() -> Result<()> {
    match Cli::parse().cmd {
        Cmd::Check { json } => check(json),
        Cmd::Start {
            slice_us,
            fifo,
            duration,
            watchdog_ms,
            interval_ms,
            run_dir,
            dry_run,
            verbose,
            no_classify,
            window_ms,
            trace,
            policy,
            profile,
            no_preempt,
            no_dsqs,
            no_class_slices,
            no_smt,
            no_tick_bound,
            victim_order,
            fast_select,
            victim_local,
            lat_timer_us,
            clamp_head_pm,
            lat_burst,
            slice_lat_us,
            slice_batch_us,
            migration_stats,
            local_dispatch,
            wake_group,
            sibling_guard,
            tick_local,
            local_timer,
            sync_guard,
            victim_drain,
            sync_strip,
            kthread_boost,
            no_kthread_boost,
            sync_learn,
            sync_learn_us,
            las,
            las_w,
            las_cap_us,
            las_pm_ns,
            las_head,
            codel,
            codel_target_us,
            codel_interval_ms,
            codel_ecpu_pm,
            lat_cpu_cap,
            lat_cap_gate_pm,
            fair_keep,
            enq_immed,
            self_boost,
            export_classes,
            cpuperf,
            wake_llc,
            wake_llc_mode,
            server,
            vclock_fresh,
            no_vclock_fresh,
            no_wake_llc,
            vclock_queued,
            prev_idle,
            no_prev_idle,
            roles,
            gpu_fg,
            gpu_fg_gfx,
            gpu_fg_compute,
            unknown_batch_us,
            unknown_churn_pm,
            auto_bg,
            no_auto_bg,
            auto_bg_shadow,
            auto_bg_min_tasks,
            auto_bg_min_cpus,
            auto_bg_max_slice_us,
            pack,
            pack_skip_sync,
            sync_affine,
            no_sync_affine,
            sync_affine_busy,
            victim_lat_yield,
            victim_any,
            churn_ext_share,
            no_churn_ext_share,
            preempt_unknown,
            no_preempt_unknown,
            preempt_mixed,
            no_preempt_mixed,
            preempt_mixed_pm,
            victim_not_waker,
            cp_shadow,
            cp_loan,
            futex_boost,
            futex_boost_mode,
            batch_lag_preempt,
            no_batch_lag_preempt,
            batch_lag_us,
            batch_lag_mode,
            sync_local,
            sync_local_burst,
            cache_spread,
            cache_heavy_rate,
            cache_spread_threads,
            cache_move_gap_ms,
            cache_queue,
            no_fast_dispatch,
            prefcore,
            steal_cold_us,
            realloc,
            realloc_slice_us,
            qos,
            local_dispatch_batch,
            llc_batch,
            llc_lat,
            cgroup_weight,
            exact_nice,
            no_exact_nice,
            cgroup_share,
            cgroup_hier,
            queued_wakeup,
            cgroup_max,
            groups,
            switch_all,
            attended_host,
            autotune,
            autotune_window,
            autotune_seed,
            autotune_slow_us,
            progress_guard,
            progress_guard_window,
            no_restart,
            restart_max,
        } => {
            anyhow::ensure!(
                profile == "p10" || profile == "p04",
                "--profile must be p10 or p04"
            );
            let p10 = profile == "p10" && policy == "adaptive";
            // ADR 0024: CCX-local wakeup bundle, only where it can load (classifier, DSQs)
            let wl_auto = p10 && !no_wake_llc && !no_classify && !no_dsqs;
            // ADR 0038: the churn gate's share is taken over the scheduler's own run time
            let churn_ext_eff = (churn_ext_share || p10) && !no_churn_ext_share;
            // ADR 0035: FAIR-E churn gate on by default; 0 turns it off. ADR 0038: 40 permille
            // of the run time when the share is over the scheduler's own run time, else 150 of
            // the machine.
            let unknown_churn_pm_eff = unknown_churn_pm
                .unwrap_or(match (p10 && !no_classify, churn_ext_eff) {
                    (true, true) => 40,
                    (true, false) => 150,
                    _ => 0,
                })
                .min(1000);
            // ADR 0037: 10 ms slice under p10 (game slow turns under load 58 -> 7, no regression elsewhere)
            let slice_us_eff = slice_us.unwrap_or(if p10 { 10_000 } else { 20_000 });
            let cfg = config::SchedConfig {
                slice_ns: slice_us_eff.saturating_mul(1000),
                fifo,
                watchdog_ms,
                duration: Duration::from_secs(duration),
                interval: Duration::from_millis(interval_ms),
                classify: !no_classify,
                window_ms,
                trace,
                policy,
                feat_preempt: !no_preempt,
                feat_dsqs: !no_dsqs,
                feat_slices: !(no_class_slices || p10),
                feat_smt: !no_smt,
                feat_tick_bound: !no_tick_bound,
                victim_order,
                feat_fast_select: fast_select || p10,
                feat_victim_local: victim_local || p10,
                tunables: config::Tunables {
                    lat_timer_ns: lat_timer_us
                        .unwrap_or(if p10 { 250 } else { 0 })
                        .saturating_mul(1000),
                    slice_lat_ns: slice_lat_us.saturating_mul(1000),
                    slice_batch_ns: slice_batch_us.saturating_mul(1000),
                    clamp_head_pm: clamp_head_pm.unwrap_or(if p10 { 30 } else { 0 }),
                    lat_burst,
                },
                migration_stats,
                local_dispatch,
                wake_group,
                sibling_guard,
                tick_local,
                local_timer,
                sync_guard: sync_guard || p10,
                victim_drain: victim_drain || p10,
                sync_strip,
                sync_learn: sync_learn || p10,
                sync_learn_ns: sync_learn_us * 1000,
                las,
                las_w,
                las_cap_ns: las_cap_us * 1000,
                las_pm_ns,
                las_head,
                codel,
                codel_target_ns: codel_target_us * 1000,
                codel_interval_ns: codel_interval_ms * 1_000_000,
                codel_ecpu_pm,
                // ADR 0036: --lat-cpu-cap 800 gated at 250 permille by default
                lat_cpu_pm: lat_cpu_cap
                    .unwrap_or(if p10 && !no_classify { 800 } else { 0 })
                    .min(1000),
                lat_gate_pm: lat_cap_gate_pm
                    .unwrap_or(if p10 { 250 } else { 0 })
                    .min(1000),
                kthread_boost: (kthread_boost || p10) && !no_kthread_boost,
                fair_keep: fair_keep || p10,
                enq_immed,
                self_boost,
                export_classes,
                cpuperf,
                wake_llc: wake_llc || wl_auto,
                llc_auto: wl_auto && !llc_batch && !wake_llc,
                wake_llc_mode: wake_llc_mode.unwrap_or(if server { 9 } else { 1 }) & 0xf,
                vclock_queued,
                vclock_fresh: (vclock_fresh || p10) && !no_vclock_fresh,
                prev_idle: (prev_idle || p10) && !no_prev_idle,
                roles,
                gpu_fg,
                gpu_fg_gfx,
                gpu_fg_compute,
                unknown_batch_ns: if unknown_churn_pm_eff > 0 && unknown_batch_us == 0 {
                    5_000_000
                } else {
                    unknown_batch_us.min(100_000) * 1000
                },
                unknown_churn_pm: unknown_churn_pm_eff,
                auto_bg: (auto_bg || auto_bg_shadow || p10) && !no_auto_bg,
                auto_bg_shadow,
                auto_bg_min_tasks,
                auto_bg_min_cpus,
                auto_bg_max_slice_us,
                pack: pack.unwrap_or(0),
                // ADR 0025 addendum: the automatic pack set never takes sync wakeups (R9 chain)
                pack_skip_sync: pack_skip_sync || (pack.is_none() && p10),
                // ADR 0029: sync wakeups stay in the waker's LLC at low load (E2 energy)
                sync_affine: (sync_affine || p10) && !no_sync_affine,
                sync_affine_busy,
                victim_lat_yield,
                victim_any,
                churn_ext_share: churn_ext_eff,
                preempt_unknown: (preempt_unknown || p10) && !no_preempt_unknown,
                // ADR 0030: light MIXED wakeups may preempt cpu_bound tasks (game main thread)
                preempt_mixed: (preempt_mixed || p10) && !no_preempt_mixed,
                preempt_mixed_pm: preempt_mixed_pm.clamp(1, 1000),
                victim_not_waker,
                cp_shadow,
                cp_loan,
                futex_boost,
                futex_boost_mode: futex_boost_mode & 15,
                // ADR 0032: lag preemption for fan-out tasks (game main thread)
                batch_lag_us: if (batch_lag_preempt || p10) && !no_batch_lag_preempt {
                    batch_lag_us.clamp(100, 20_000)
                } else {
                    0
                },
                batch_lag_mode: batch_lag_mode & 0x3f,
                sync_local,
                sync_local_burst: sync_local_burst.clamp(1, 64),
                cache_spread,
                cache_heavy_rate: cache_heavy_rate.clamp(1, 1000),
                cache_spread_threads,
                cache_move_gap_ns: cache_move_gap_ms.clamp(1, 10_000) * 1_000_000,
                cache_queue,
                fast_dispatch: !no_fast_dispatch,
                pack_auto: pack.is_none() && p10,
                prefcore,
                steal_cold_ns: steal_cold_us * 1000,
                realloc,
                realloc_slice_ns: realloc_slice_us * 1000,
                qos,
                local_dispatch_batch: local_dispatch_batch || wl_auto,
                llc_batch: llc_batch || wl_auto,
                llc_lat,
                cgroup_weight: cgroup_weight || cgroup_share || cgroup_hier,
                exact_nice: (exact_nice || p10) && !no_exact_nice,
                cgroup_share,
                cgroup_hier,
                queued_wakeup: queued_wakeup || p10,
                cgroup_max,
                groups,
                switch_all,
                attended_host,
                autotune,
                autotune_window,
                autotune_seed,
                autotune_slow_us,
                progress_guard,
                progress_guard_window,
                restart: !no_restart,
                restart_max,
            };
            cfg.validate()?;
            if dry_run {
                let kbtf = btf::vmlinux()?;
                let mut obj = std::mem::MaybeUninit::uninit();
                let (_skel, report) = loader::prepare(&mut obj, &cfg, &kbtf)?;
                println!(
                    "{}",
                    serde_json::to_string_pretty(
                        &serde_json::json!({"dry_run": true, "config": cfg, "prepared": report})
                    )?
                );
                eprintln!(
                    "dry-run: BPF object validated and configured in memory; nothing was loaded"
                );
                Ok(())
            } else {
                loader::run(&cfg, &run_dir, verbose)
            }
        }
        Cmd::Tune {
            run_dir,
            lat_timer_us,
            clamp_head_pm,
            lat_burst,
            slice_lat_us,
            slice_batch_us,
            freeze,
            unfreeze,
        } => {
            let knobs = lat_timer_us.is_some()
                || clamp_head_pm.is_some()
                || lat_burst.is_some()
                || slice_lat_us.is_some()
                || slice_batch_us.is_some();
            if freeze || unfreeze {
                freeze_switch(&run_dir, freeze)?;
                if !knobs {
                    return Ok(());
                }
            }
            tune(
                &run_dir,
                lat_timer_us,
                clamp_head_pm,
                lat_burst,
                slice_lat_us,
                slice_batch_us,
            )
        }
        Cmd::Stop { run_dir } => stop(&run_dir),
        Cmd::Status { run_dir, json } => status(&run_dir, json),
        Cmd::Run { cmd } => run_ext(&cmd),
        Cmd::EevdfTune {
            window_ms,
            duration,
            pids,
            all,
            stable,
            lat_slice_us,
            no_batch,
            dry_run,
            log,
            stop_file,
            cmd,
        } => tune::run(&tune::TuneConfig {
            window: Duration::from_millis(window_ms),
            duration: Duration::from_secs(duration),
            pids,
            all,
            stable,
            lat_slice: Duration::from_micros(lat_slice_us),
            batch: !no_batch,
            dry_run,
            log,
            stop_file,
            cmd,
        }),
        Cmd::Observe {
            window_ms,
            duration,
            pids,
            all,
            output,
            cmd,
        } => observe::run(&observe::ObserveConfig {
            window: Duration::from_millis(window_ms),
            duration: Duration::from_secs(duration),
            pids,
            all,
            output,
            cmd,
        }),
    }
}

#[derive(serde::Serialize)]
struct CheckItem {
    status: &'static str,
    id: &'static str,
    detail: String,
}

fn check(json: bool) -> Result<()> {
    let mut items = Vec::new();
    let mut add = |status, id, detail: String| items.push(CheckItem { status, id, detail });
    let sysfs = sysfs::ScxSysfs::default();
    if sysfs.available() {
        add(
            "PASS",
            "sched_ext.sysfs",
            format!("state={}", sysfs.state()),
        );
    } else {
        add(
            "FAIL",
            "sched_ext.sysfs",
            "/sys/kernel/sched_ext missing".into(),
        );
    }
    let running = loader::running_kernel();
    let build = env!("AEGIS_BUILD_KERNEL");
    add(
        if running == build { "PASS" } else { "WARN" },
        "kernel.match",
        format!("built on {build}, running {running}"),
    );
    match btf::vmlinux() {
        Err(e) => add("FAIL", "btf.vmlinux", format!("{e:#}")),
        Ok(kbtf) => {
            match btf::enum_value(&kbtf, "scx_ops_flags", "SCX_OPS_SWITCH_PARTIAL") {
                Ok(v) if v != 0 => add(
                    "PASS",
                    "btf.switch_partial",
                    format!("SCX_OPS_SWITCH_PARTIAL={v:#x}"),
                ),
                Ok(_) => add("FAIL", "btf.switch_partial", "value is 0".into()),
                Err(e) => add("FAIL", "btf.switch_partial", format!("{e:#} (no fallback)")),
            }
            let missing: Vec<_> = scx_enums::SCX_ENUMS
                .iter()
                .filter(|(t, n)| btf::enum_value(&kbtf, t, n).is_err())
                .map(|(_, n)| *n)
                .collect();
            let (used_missing, unused_missing): (Vec<&str>, Vec<&str>) = missing
                .iter()
                .partition(|n| scx_enums::SCX_ENUMS_USED.contains(*n));
            if used_missing.is_empty() {
                add(
                    "PASS",
                    "btf.scx_enums_used",
                    format!("{:?} resolved (strict)", scx_enums::SCX_ENUMS_USED),
                );
            } else {
                add(
                    "FAIL",
                    "btf.scx_enums_used",
                    format!("used by BPF but missing: {used_missing:?}"),
                );
            }
            if !unused_missing.is_empty() {
                add(
                    "WARN",
                    "btf.scx_enums_unused",
                    format!(
                        "absent from kernel BTF, not used by our BPF (set to 0): {unused_missing:?}"
                    ),
                );
            }
            let mut obj = std::mem::MaybeUninit::uninit();
            match loader::prepare(&mut obj, &config::SchedConfig::default(), &kbtf) {
                Ok((_s, r)) => add(
                    "PASS",
                    "bpf.prepare",
                    format!(
                        "ops={} flags={:#x} timeout={}ms {} programs (not loaded)",
                        r.ops_name,
                        r.ops_flags,
                        r.timeout_ms,
                        r.programs.len()
                    ),
                ),
                Err(e) => add("FAIL", "bpf.prepare", format!("{e:#}")),
            }
        }
    }
    let cmdline = std::fs::read_to_string("/proc/cmdline").unwrap_or_default();
    add(
        if sysfs::cmdline_has_isolcpus(&cmdline) {
            "FAIL"
        } else {
            "PASS"
        },
        "kernel.no_isolcpus",
        "sched_ext refuses to enable with isolcpus= (ext.c:8014)".into(),
    );
    let cen = sysfs::census(Path::new("/proc"));
    add(
        if cen.violations == 0 { "PASS" } else { "FAIL" },
        "census.partial",
        format!("{cen:?}"),
    );
    let root = unsafe { libc::geteuid() } == 0;
    add(
        "INFO",
        "privileges",
        if root {
            "root: start possible".into()
        } else {
            "not root: start needs sudo (Gate A approval required)".into()
        },
    );

    let fails = items.iter().filter(|i| i.status == "FAIL").count();
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({"failures": fails, "checks": items}))?
        );
    } else {
        for i in &items {
            println!("{:<4}  {:<20} {}", i.status, i.id, i.detail);
        }
    }
    if fails > 0 {
        bail!("{fails} check(s) failed");
    }
    Ok(())
}

/// Phase 11: start from the tunables currently applied (stats.json), override what was given,
/// validate, write tunables.json atomically. The loader re-validates before applying.
fn tune(
    run_dir: &Path,
    lat_timer_us: Option<u64>,
    clamp_head_pm: Option<u32>,
    lat_burst: Option<u32>,
    slice_lat_us: Option<u64>,
    slice_batch_us: Option<u64>,
) -> Result<()> {
    let pid = runfiles::read_pid(run_dir).with_context(|| {
        format!(
            "no pid file in {}: is aegis-sched running?",
            run_dir.display()
        )
    })?;
    if !runfiles::process_is_loader(pid) {
        bail!("pid {pid} is not an aegis-sched process (stale pid file?)");
    }
    let stats: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(run_dir.join("stats.json")).context("read stats.json")?,
    )?;
    let cur = stats
        .get("tunables_applied")
        .filter(|v| !v.is_null())
        .or_else(|| stats.get("config"))
        .context("stats.json has no tunables")?;
    let mut t: config::Tunables = serde_json::from_value(serde_json::json!({
        "lat_timer_ns": cur["lat_timer_ns"], "slice_lat_ns": cur["slice_lat_ns"],
        "slice_batch_ns": cur["slice_batch_ns"], "clamp_head_pm": cur["clamp_head_pm"],
        "lat_burst": cur["lat_burst"]}))
    .context("current tunables unreadable")?;
    if let Some(v) = lat_timer_us {
        t.lat_timer_ns = v.saturating_mul(1000);
    }
    if let Some(v) = clamp_head_pm {
        t.clamp_head_pm = v;
    }
    if let Some(v) = lat_burst {
        t.lat_burst = v;
    }
    if let Some(v) = slice_lat_us {
        t.slice_lat_ns = v.saturating_mul(1000);
    }
    if let Some(v) = slice_batch_us {
        t.slice_batch_ns = v.saturating_mul(1000);
    }
    t.validate()?;
    let tmp = run_dir.join("tunables.json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(&t)?)?;
    std::fs::rename(&tmp, run_dir.join("tunables.json"))?;
    println!("{}", serde_json::to_string(&t)?);
    eprintln!("tune: written; applied by the loader within one stats interval (see stats.json)");
    Ok(())
}

/// Phase 14: the freeze switch is a file in the run directory, checked by the loader each interval.
fn freeze_switch(run_dir: &Path, freeze: bool) -> Result<()> {
    let p = run_dir.join(loader::AUTOTUNE_FREEZE);
    if freeze {
        std::fs::write(&p, b"frozen by aegis-sched tune --freeze\n")
            .with_context(|| format!("writing {}", p.display()))?;
        eprintln!(
            "tune: autotune frozen ({}); applied within one stats interval",
            p.display()
        );
    } else {
        match std::fs::remove_file(&p) {
            Ok(()) => eprintln!("tune: autotune unfrozen"),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                eprintln!("tune: autotune was not frozen")
            }
            Err(e) => return Err(e).with_context(|| format!("removing {}", p.display())),
        }
    }
    Ok(())
}

fn stop(run_dir: &Path) -> Result<()> {
    let pid = runfiles::read_pid(run_dir)
        .with_context(|| format!("no pid file in {}", run_dir.display()))?;
    if !runfiles::process_is_loader(pid) {
        bail!("pid {pid} is not an aegis-sched process (stale pid file?)");
    }
    if unsafe { libc::kill(pid, libc::SIGINT) } != 0 {
        bail!("kill({pid}, SIGINT): {}", std::io::Error::last_os_error());
    }
    let sysfs = sysfs::ScxSysfs::default();
    let deadline = std::time::Instant::now() + Duration::from_secs(7);
    while std::time::Instant::now() < deadline {
        if !runfiles::process_is_loader(pid) && sysfs.state() == "disabled" {
            println!("stopped: sched_ext disabled");
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    bail!("loader {pid} did not stop within 7s: run scripts/recover.sh --apply")
}

fn status(run_dir: &Path, json: bool) -> Result<()> {
    let snap = sysfs::ScxSysfs::default().snapshot();
    let cen = sysfs::census(Path::new("/proc"));
    let stats = runfiles::read_stats(run_dir);
    let pid = runfiles::read_pid(run_dir).filter(|p| runfiles::process_is_loader(*p));
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(
                &serde_json::json!({"sched_ext": snap, "census": cen, "loader_pid": pid, "stats": stats})
            )?
        );
        return Ok(());
    }
    println!(
        "sched_ext   : state={} ops={} switch_all={:?} enable_seq={:?}",
        snap.state,
        snap.ops.as_deref().unwrap_or("-"),
        snap.switch_all,
        snap.enable_seq
    );
    println!(
        "threads     : {} total, {} SCHED_EXT, {} on sched_ext, {} violations",
        cen.threads, cen.sched_ext_policy, cen.on_ext, cen.violations
    );
    println!(
        "loader      : {}",
        pid.map_or("not running".into(), |p| format!("pid {p}"))
    );
    if !snap.events.is_empty() {
        let nz: Vec<_> = snap.events.iter().filter(|(_, v)| *v != 0).collect();
        println!("kernel events (non-zero): {nz:?}");
    }
    if let Some(s) = stats {
        let stale = s["running"] == true && pid.is_none();
        println!(
            "last stats  : running={}{} elapsed={}s tasks_on_ext={}",
            s["running"],
            if stale {
                " (STALE: loader gone, e.g. killed — not live data)"
            } else {
                ""
            },
            s["elapsed_s"],
            s["tasks_on_ext"]
        );
        if let Some(r) = s.get("last_interval").filter(|r| !r.is_null()) {
            println!("last rates  : {r}");
        }
        if let Some(t) = s["totals"].as_object() {
            for (k, v) in t {
                println!("  {k:<20} {v}");
            }
        }
    }
    Ok(())
}

fn run_ext(cmd: &[String]) -> Result<()> {
    let param = libc::sched_param { sched_priority: 0 };
    // SAFETY: valid param pointer; pid 0 = calling thread. Switching between non-RT policies
    // (SCHED_OTHER -> SCHED_EXT) needs no privilege.
    if unsafe { libc::sched_setscheduler(0, sysfs::SCHED_EXT_POLICY, &param) } != 0 {
        bail!(
            "sched_setscheduler(SCHED_EXT): {}",
            std::io::Error::last_os_error()
        );
    }
    let err = std::process::Command::new(&cmd[0]).args(&cmd[1..]).exec();
    bail!("exec {}: {err}", cmd[0])
}
