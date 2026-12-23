//! Scheduler configuration and its validation (pure, unit-tested).

use crate::counters::{SLICE_MAX_NS, SLICE_MIN_NS};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// In partial mode a SCHED_EXT task starved by fair tasks is rescued by the deferred ext_server
/// only at its zero-laxity point (~950 ms into a 1 s period, kernel/sched/deadline.c:1849), and
/// the watchdog counts that wait too (ext.c:3626): keep a comfortable margin above 1 s.
pub const WATCHDOG_MIN_MS: u32 = 2_000;
/// Kernel cap: SCX_WATCHDOG_MAX_TIMEOUT = 30 * HZ (kernel/sched/ext/types.h:20).
pub const WATCHDOG_MAX_MS: u32 = 30_000;
/// Phase 01 safety: the scheduler always has a bounded lifetime.
pub const DURATION_MAX: Duration = Duration::from_secs(3600);

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct SchedConfig {
    pub slice_ns: u64,
    pub fifo: bool,
    pub watchdog_ms: u32,
    #[serde(with = "secs")]
    pub duration: Duration,
    #[serde(with = "secs")]
    pub interval: Duration,
    /// Phase 03: per-task behaviour windows + classifier in the callbacks (ADR 0009).
    pub classify: bool,
    /// Classifier window length (ms).
    pub window_ms: u64,
    /// Write the classifier decision trace (aegis.taskwin/v2 JSONL) to this file.
    pub trace: Option<std::path::PathBuf>,
    /// Phase 04 (ADR 0010): "adaptive" (default) or "simple" (Phase 01 policy).
    pub policy: String,
    /// Adaptive mechanisms, each can be disabled for ablation.
    pub feat_preempt: bool,
    pub feat_dsqs: bool,
    pub feat_slices: bool,
    pub feat_smt: bool,
    /// E: bound the LAT wait to one tick (ADR 0010 r1).
    pub feat_tick_bound: bool,
    /// Phase 07 (ADR 0012): victim search order: "prev" (P04), "here", "locality".
    pub victim_order: String,
    /// Phase 07: skip the idle-CPU search in select_cpu when no CPU is idle.
    pub feat_fast_select: bool,
    /// P08: a preempted cpu_bound victim is re-queued on its own CPU's local DSQ.
    pub feat_victim_local: bool,
    /// Phase 11 (ADR 0014): values the BPF side reads from `.data`; set at start and
    /// rewritable while running (`aegis-sched tune`). Flattened in the JSON config.
    #[serde(flatten)]
    pub tunables: Tunables,
    /// Optional diagnostics: attribute observed migrations to placement paths.
    pub migration_stats: bool,
    /// Prefer shared-DSQ tasks that last ran on the dispatching CPU.
    pub local_dispatch: bool,
    /// Phase 13: wake-graph groups; no wakeup preemption inside the wakee's group.
    pub wake_group: bool,
    /// DECK-01: a wakeup never preempts a thread of its own process.
    pub sibling_guard: bool,
    /// Phase 13b: the tick bound (E) also ends a non-latency slice when the local DSQ waits.
    pub tick_local: bool,
    /// Phase 13c: the LAT timer also kicks CPUs whose local DSQ waits behind a cpu_bound task.
    pub local_timer: bool,
    /// Phase 13e: honor the sync wake hint only when the waker is a latency-class task.
    pub sync_guard: bool,
    /// Phase 18: the preempted victim stays local only when the shared DSQs are empty.
    pub victim_drain: bool,
    /// Phase 20: ignore SCX_WAKE_SYNC on every wakeup (scx_flash rule), for comparison.
    pub sync_strip: bool,
    /// Phase 21: learned sync hint (per-waker EWMA), and its block window in ns.
    pub sync_learn: bool,
    pub sync_learn_ns: u64,
    /// Phase 22: least-attained-service order in LAT (weight, cap in ns).
    pub las: bool,
    pub las_w: u64,
    pub las_cap_ns: u64,
    pub las_pm_ns: u64,
    pub las_head: bool,
    /// Phase 23: CoDel on LAT sojourn (target, interval in ns; CPU share threshold in permille).
    pub codel: bool,
    pub codel_target_ns: u64,
    pub codel_interval_ns: u64,
    pub codel_ecpu_pm: u32,
    /// FAIR-B: latency-class tasks above this CPU share (permille of their time) queue as MIXED (0 = off).
    pub lat_cpu_pm: u32,
    pub lat_gate_pm: u32,
    /// Phase 20: waking per-CPU kernel threads preempt their CPU (switch-all only matters).
    pub kthread_boost: bool,
    /// Phase 20b: an expired CPU-bound prev keeps the CPU when it is behind the queue head.
    pub fair_keep: bool,
    /// Phase 30: SCX_ENQ_IMMED hand-back of tasks stuck behind a higher class.
    pub enq_immed: bool,
    pub self_boost: bool,
    /// Phase 32: pinned class map + classes.json.
    pub export_classes: bool,
    /// Phase 32 E3: off | util | class.
    pub cpuperf: String,
    pub wake_llc: bool,
    pub vclock_queued: bool,
    /// the LLC bundle comes from the profile, not explicit flags: dropped (with a warning)
    /// on machines with more LLCs than the BPF side supports instead of failing to load
    pub llc_auto: bool,
    pub wake_llc_mode: u32,
    /// Phase 30: vtime_now advances on fresh runs only.
    pub vclock_fresh: bool,
    /// Phase 13f: a wakeup takes its idle prev_cpu before searching for a fully idle core.
    pub prev_idle: bool,
    /// Phase 16: role rules file (roles.rs); None = roles off.
    pub roles: Option<std::path::PathBuf>,
    /// INF-03: append roles::GPU_FG_RULES (GPU device holders -> fg).
    pub gpu_fg: bool,
    /// DECK-01: append roles::GPU_GFX_RULES (GPU device holders that map a graphics API -> fg).
    pub gpu_fg_gfx: bool,
    /// INF-04: append roles::GPU_CMP_RULES (GPU device holders that map a compute runtime -> fg).
    pub gpu_fg_compute: bool,
    /// INF-03: unknown-class CPU-heavy tasks to BATCH (ns; 0 = off).
    pub unknown_batch_ns: u64,
    /// FAIR-E: unknown_batch_ns applies only while unknown tasks use > this permille (0 = always).
    pub unknown_churn_pm: u32,
    /// EXP-01: automatic massive-background label (published unless shadow).
    pub auto_bg: bool,
    pub auto_bg_shadow: bool,
    pub auto_bg_min_tasks: u32,
    pub auto_bg_min_cpus: f64,
    pub auto_bg_max_slice_us: f64,
    /// Phase 17: pack wakeups on the first N CPUs (LLC by LLC) while fewer than N are busy; 0 = off.
    pub pack: u32,
    /// ADR 0025: --pack not given under p10: the loader uses a quarter of the CPUs (>= 8 CPUs).
    pub pack_auto: bool,
    /// Phase 32: sync wakeups are not packed.
    pub pack_skip_sync: bool,
    /// Phase 33: sync wakeups follow the waker's LLC.
    pub sync_affine: bool,
    /// Phase 42: busy-CPU threshold for --sync-affine, 0 = a quarter of the CPUs.
    pub sync_affine_busy: u32,
    /// Phase 36: a preempted victim yields to a waiting LAT task.
    pub victim_lat_yield: bool,
    /// Phase 37: a LAT wakeup without a cpu_bound victim preempts a mixed CPU.
    pub victim_any: bool,
    /// KYBER-01: FAIR-E share over the scheduler's own run time, not the machine's capacity.
    pub churn_ext_share: bool,
    /// Phase 37b: UNKNOWN-class wakeups may preempt.
    pub preempt_unknown: bool,
    /// GAMING-02: light MIXED wakeups may preempt a cpu_bound task.
    pub preempt_mixed: bool,
    /// GAMING-02: CPU share bound (permille) for preempt_mixed.
    pub preempt_mixed_pm: u32,
    /// GAMING-03: the waker's CPU is not a victim for its own non-sync wakeups.
    pub victim_not_waker: bool,
    /// SERVER-04: critical-path prediction counters only (shadow mode).
    pub cp_shadow: bool,
    /// SERVER-02 L1: a blocking latency task's CPU runs its recent waker if that waits in BATCH.
    pub cp_loan: bool,
    /// SERVER-02 L1: a waiter on a contended glibc mutex boosts the holder (futex_wait fentry).
    pub futex_boost: bool,
    /// --futex-boost actions: 1 pull a queued holder, 2 kick a local-DSQ holder's CPU, 4 head requeue, 8 holder not a victim.
    pub futex_boost_mode: u32,
    /// GAMING-03: lagging cpu_bound wakeups may preempt (0 = off), in µs.
    pub batch_lag_us: u32,
    /// GAMING-04: --batch-lag-preempt sides (1 wakeup, 2 tick, 4 fan-out tasks only, 8 same-LLC victim).
    pub batch_lag_mode: u32,
    /// Phase 38: saturated sync wakeups go to the waker's local DSQ.
    pub sync_local: bool,
    /// Phase 38: starvation bound of --sync-local.
    pub sync_local_burst: u32,
    /// Phase 39: spread L3-heavy tasks of different processes over the LLCs.
    pub cache_spread: bool,
    /// Phase 39: L2 misses per us of CPU time above which a task is L3-heavy.
    pub cache_heavy_rate: u32,
    /// Phase 39: also spread threads of the same process.
    pub cache_spread_threads: bool,
    /// Phase 39: minimum time between two spread moves of one task (ns).
    pub cache_move_gap_ns: u64,
    /// Phase 40: saturated, queue heavy tasks on the BATCH DSQ of a less loaded LLC.
    pub cache_queue: bool,
    /// Phase 41: dispatch() returns at once when nothing is queued in a shared DSQ.
    pub fast_dispatch: bool,
    /// Phase 25: number of preferred (CPPC best-ranked) CPUs for latency wakeups, 0 = off.
    pub prefcore: u32,
    /// Phase 24: --llc-batch steals skip tasks that ran less than this ago (ns), 0 = off.
    pub steal_cold_ns: u64,
    /// Phase 26: max fast-turnover CPUs granted to latency work (0 = off) and their batch slice.
    pub realloc: u32,
    pub realloc_slice_ns: u64,
    /// Phase 27: roles drive placement (needs --roles; bg -> --pack set, fg -> --prefcore).
    pub qos: bool,
    /// Phase 12 A: the same bounded locality preference, applied to BATCH only.
    pub local_dispatch_batch: bool,
    /// Phase 12 B: one BATCH DSQ per LLC, bounded work stealing across LLCs.
    pub llc_batch: bool,
    /// Phase 28: one LAT DSQ per LLC.
    pub llc_lat: bool,
    /// Phase 28: honour cgroup cpu.weight.
    pub cgroup_weight: bool,
    /// FAIR-G: vtime charged with the fair class's nice weight, not sched_ext's rounded one.
    pub exact_nice: bool,
    /// SERVER-05: group charge beyond its entitled CPUs only.
    pub cgroup_share: bool,
    /// FAIR-D: cgroup weights over the whole hierarchy (implies cgroup_weight; excludes cgroup_share).
    pub cgroup_hier: bool,
    /// Phase 28: SCX_OPS_ALLOW_QUEUED_WAKEUP.
    pub queued_wakeup: bool,
    /// Phase 28: honour cgroup cpu.max.
    pub cgroup_max: bool,
    /// SERVER-01: per-cgroup observation rows (observation only).
    pub groups: bool,
    /// VM matrix only: clear SCX_OPS_SWITCH_PARTIAL (every fair task goes to sched_ext).
    /// Refused outside a VM by `vmguard` (checked in `loader::prepare`). Default false.
    pub switch_all: bool,
    /// Phase 20: allow switch-all on bare metal while an operator is at the keyboard
    /// (vmguard::decide_attended_host: needs kernel.sysrq to enable SysRq-S). Default false.
    pub attended_host: bool,
    /// Phase 14: online self-tuning policy (autotune::POLICIES), "off" by default.
    pub autotune: String,
    /// Phase 14: stats intervals per evaluation window [2, 60].
    pub autotune_window: u32,
    /// Phase 14: seed of the bandit PRNG (runs are reproducible for identical signals).
    pub autotune_seed: u64,
    /// Phase 14: a LAT wakeup waiting longer than this (us) counts as slow [50, 20000].
    pub autotune_slow_us: u64,
    /// Phase 18: user-space progress guard (progress.rs): detach on a livelock signature.
    pub progress_guard: bool,
    /// Phase 18: consecutive suspicious stats intervals before the guard trips.
    pub progress_guard_window: u32,
    /// Phase 20b: reload with the same configuration when the kernel unloads the scheduler
    /// with SCX_ECODE_ACT_RESTART in the exit code (CPU hotplug). Default true (--no-restart).
    pub restart: bool,
    /// Phase 20b: at most this many restarts in any 60 s window [1, 1000].
    pub restart_max: u32,
}

/// Phase 11 (ADR 0014): runtime tunables, mirrored by `struct aegis_tunables` (intf.h).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Tunables {
    /// LAT wait bound by a BPF timer (ns), 0 = off (docs/lat-timer.md).
    pub lat_timer_ns: u64,
    /// Class slice for latency classes (ns, mechanism C).
    pub slice_lat_ns: u64,
    /// Class slice for cpu_bound (ns, mechanism C).
    pub slice_batch_ns: u64,
    /// Light sleepers (classifier e_cpu <= N permille) join the head of the queue, 0 = off.
    pub clamp_head_pm: u32,
    /// LAT picks in a row before a waiting BATCH task is served (anti-starvation).
    pub lat_burst: u32,
}

impl Default for Tunables {
    fn default() -> Self {
        Self {
            lat_timer_ns: 0,
            slice_lat_ns: 3_000_000,
            slice_batch_ns: 20_000_000,
            clamp_head_pm: 0,
            lat_burst: 4,
        }
    }
}

impl Tunables {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.lat_timer_ns == 0 || (50_000..=20_000_000).contains(&self.lat_timer_ns),
            "lat_timer must be 0 (off) or in [50, 20000] us"
        );
        for (n, v) in [
            ("slice_lat", self.slice_lat_ns),
            ("slice_batch", self.slice_batch_ns),
        ] {
            ensure!(
                (SLICE_MIN_NS..=SLICE_MAX_NS).contains(&v),
                "{n} {} us out of range [{}, {}] us",
                v / 1000,
                SLICE_MIN_NS / 1000,
                SLICE_MAX_NS / 1000
            );
        }
        ensure!(
            self.clamp_head_pm <= 200,
            "clamp_head_pm must be <= 200 permille"
        );
        ensure!(
            (1..=64).contains(&self.lat_burst),
            "lat_burst must be in [1, 64]"
        );
        Ok(())
    }
}

mod secs {
    pub fn serialize<S: serde::Serializer>(
        d: &std::time::Duration,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        s.serialize_f64(d.as_secs_f64())
    }
}

impl Default for SchedConfig {
    fn default() -> Self {
        Self {
            slice_ns: crate::counters::SLICE_DFL_NS,
            fifo: false,
            watchdog_ms: 5_000,
            duration: Duration::from_secs(30),
            interval: Duration::from_secs(1),
            classify: true,
            window_ms: 100,
            trace: None,
            policy: "adaptive".into(),
            feat_preempt: true,
            feat_dsqs: true,
            feat_slices: true,
            feat_smt: true,
            feat_tick_bound: true,
            victim_order: "prev".into(),
            feat_fast_select: false,
            feat_victim_local: false,
            tunables: Tunables::default(),
            migration_stats: false,
            local_dispatch: false,
            wake_group: false,
            sibling_guard: false,
            tick_local: false,
            local_timer: false,
            sync_guard: false,
            victim_drain: false,
            sync_strip: false,
            sync_learn: false,
            sync_learn_ns: 50_000,
            las: false,
            las_w: 4,
            las_cap_ns: 2_000_000,
            las_pm_ns: 0,
            las_head: false,
            codel: false,
            codel_target_ns: 1_000_000,
            codel_interval_ns: 100_000_000,
            codel_ecpu_pm: 50,
            lat_cpu_pm: 0,
            lat_gate_pm: 0,
            kthread_boost: false,
            fair_keep: false,
            enq_immed: false,
            self_boost: false,
            export_classes: false,
            cpuperf: "off".to_string(),
            wake_llc: false,
            vclock_queued: false,
            llc_auto: false,
            wake_llc_mode: 1,
            vclock_fresh: false,
            prev_idle: false,
            roles: None,
            gpu_fg: false,
            gpu_fg_gfx: false,
            gpu_fg_compute: false,
            unknown_batch_ns: 0,
            unknown_churn_pm: 0,
            auto_bg: false,
            auto_bg_shadow: false,
            auto_bg_min_tasks: 32,
            auto_bg_min_cpus: 4.0,
            auto_bg_max_slice_us: 500.0,
            pack: 0,
            pack_auto: false,
            pack_skip_sync: false,
            sync_affine: false,
            sync_affine_busy: 0,
            victim_lat_yield: false,
            victim_any: false,
            churn_ext_share: false,
            preempt_unknown: false,
            preempt_mixed: false,
            preempt_mixed_pm: 500,
            victim_not_waker: false,
            cp_shadow: false,
            cp_loan: false,
            futex_boost: false,
            futex_boost_mode: 13,
            batch_lag_us: 0,
            batch_lag_mode: 37,
            sync_local: false,
            sync_local_burst: 4,
            cache_spread: false,
            cache_heavy_rate: 20,
            cache_spread_threads: false,
            cache_move_gap_ns: 100_000_000,
            cache_queue: false,
            fast_dispatch: true,
            prefcore: 0,
            steal_cold_ns: 0,
            realloc: 0,
            realloc_slice_ns: 1_000_000,
            qos: false,
            local_dispatch_batch: false,
            llc_batch: false,
            llc_lat: false,
            cgroup_weight: false,
            exact_nice: false,
            cgroup_share: false,
            cgroup_hier: false,
            queued_wakeup: false,
            cgroup_max: false,
            groups: false,
            switch_all: false,
            attended_host: false,
            autotune: "off".into(),
            autotune_window: 4,
            autotune_seed: 1,
            autotune_slow_us: 500,
            progress_guard: false,
            progress_guard_window: 5,
            restart: true,
            restart_max: 10,
        }
    }
}

impl SchedConfig {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            !self.local_dispatch || (self.classify && self.policy == "adaptive"),
            "--local-dispatch requires adaptive policy and classification"
        );
        ensure!(
            !self.wake_group || (self.classify && self.policy == "adaptive"),
            "--wake-group requires adaptive policy and classification"
        );
        ensure!(
            !self.sibling_guard || (self.classify && self.policy == "adaptive"),
            "--sibling-guard requires adaptive policy and classification"
        );
        ensure!(
            !self.local_dispatch_batch || (self.classify && self.policy == "adaptive"),
            "--local-dispatch-batch requires adaptive policy and classification"
        );
        ensure!(
            !self.llc_batch || (self.policy == "adaptive" && self.feat_dsqs),
            "--llc-batch requires the adaptive policy with LAT/BATCH DSQs"
        );
        ensure!(
            !self.llc_lat || (self.policy == "adaptive" && self.feat_dsqs && !self.las),
            "--llc-lat requires the adaptive policy with LAT/BATCH DSQs, without --las"
        );
        ensure!(
            !self.cgroup_max || (self.policy == "adaptive" && self.feat_smt),
            "--cgroup-max requires the adaptive policy with SMT placement (SCX_OPS_ENQ_LAST: an \
             over-quota task must reach enqueue() instead of getting the kernel's default slice)"
        );
        ensure!(
            !self.groups || self.classify,
            "--groups uses the classifier's timestamps: not with --no-classify"
        );
        ensure!(
            !self.local_timer || (self.policy == "adaptive" && self.tunables.lat_timer_ns != 0),
            "--local-timer needs the adaptive policy and a non-zero --lat-timer-us"
        );
        ensure!(
            !self.migration_stats || self.classify,
            "--migration-stats requires classification"
        );
        ensure!(
            (SLICE_MIN_NS..=SLICE_MAX_NS).contains(&self.slice_ns),
            "slice {} us out of range [{}, {}] us",
            self.slice_ns / 1000,
            SLICE_MIN_NS / 1000,
            SLICE_MAX_NS / 1000
        );
        ensure!(
            (WATCHDOG_MIN_MS..=WATCHDOG_MAX_MS).contains(&self.watchdog_ms),
            "watchdog {} ms out of range [{WATCHDOG_MIN_MS}, {WATCHDOG_MAX_MS}] ms",
            self.watchdog_ms
        );
        ensure!(
            !self.duration.is_zero() && self.duration <= DURATION_MAX,
            "duration must be in (0, {}] s: the scheduler always stops by itself",
            DURATION_MAX.as_secs()
        );
        ensure!(
            self.interval >= Duration::from_millis(100) && self.interval <= self.duration,
            "interval must be in [100 ms, duration]"
        );
        ensure!(
            (10..=10_000).contains(&self.window_ms),
            "--window-ms must be in [10, 10000]"
        );
        ensure!(
            self.classify || self.trace.is_none(),
            "--trace needs the classifier (drop --no-classify)"
        );
        ensure!(
            self.policy == "adaptive" || self.policy == "simple",
            "--policy must be adaptive or simple"
        );
        ensure!(
            ["prev", "here", "locality"].contains(&self.victim_order.as_str()),
            "--victim-order must be prev, here or locality"
        );
        self.tunables.validate()?;
        crate::autotune::Policy::parse(&self.autotune)?;
        ensure!(
            self.autotune == "off" || (self.policy == "adaptive" && self.classify),
            "--autotune requires the adaptive policy (with classification)"
        );
        ensure!(
            (2..=60).contains(&self.autotune_window),
            "--autotune-window must be in [2, 60] intervals"
        );
        ensure!(
            (50..=20_000).contains(&self.autotune_slow_us),
            "--autotune-slow-us must be in [50, 20000]"
        );
        ensure!(
            (crate::progress::WINDOW_MIN..=crate::progress::WINDOW_MAX)
                .contains(&self.progress_guard_window),
            "--progress-guard-window must be in [{}, {}] intervals",
            crate::progress::WINDOW_MIN,
            crate::progress::WINDOW_MAX
        );
        ensure!(
            (1..=1000).contains(&self.restart_max),
            "--restart-max must be in [1, 1000] restarts per minute"
        );
        ensure!(
            self.tunables.lat_timer_ns == 0 || self.policy == "adaptive",
            "--lat-timer-us only applies to the adaptive policy"
        );
        ensure!(
            !self.feat_victim_local || self.policy == "adaptive",
            "--victim-local only applies to the adaptive policy"
        );
        ensure!(
            self.policy == "simple" || self.classify,
            "the adaptive policy needs the classifier (use --policy simple with --no-classify)"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_valid() {
        SchedConfig::default().validate().unwrap();
    }

    #[test]
    fn tunables_bounds() {
        let t = Tunables::default();
        t.validate().unwrap();
        for bad in [
            Tunables {
                lat_timer_ns: 10_000,
                ..t
            },
            Tunables {
                slice_lat_ns: 1,
                ..t
            },
            Tunables {
                slice_batch_ns: 200_000_000,
                ..t
            },
            Tunables {
                clamp_head_pm: 201,
                ..t
            },
            Tunables { lat_burst: 0, ..t },
            Tunables { lat_burst: 65, ..t },
        ] {
            assert!(bad.validate().is_err(), "{bad:?} should be rejected");
        }
        let j: Tunables = serde_json::from_str(&serde_json::to_string(&t).unwrap()).unwrap();
        assert_eq!(j, t);
        assert!(serde_json::from_str::<Tunables>("{\"bogus\":1}").is_err());
    }

    #[test]
    fn autotune_validation() {
        let ok = SchedConfig::default();
        assert_eq!(ok.autotune, "off");
        for p in crate::autotune::POLICIES {
            SchedConfig {
                autotune: p.into(),
                ..ok.clone()
            }
            .validate()
            .unwrap();
        }
        for bad in [
            SchedConfig {
                autotune: "random".into(),
                ..ok.clone()
            },
            SchedConfig {
                autotune: "hill".into(),
                policy: "simple".into(),
                ..ok.clone()
            },
            SchedConfig {
                autotune: "hill".into(),
                autotune_window: 1,
                ..ok.clone()
            },
            SchedConfig {
                autotune: "hill".into(),
                autotune_window: 61,
                ..ok.clone()
            },
            SchedConfig {
                autotune_slow_us: 49,
                ..ok.clone()
            },
        ] {
            assert!(bad.validate().is_err(), "{bad:?} should be rejected");
        }
    }

    #[test]
    fn default_is_partial() {
        assert!(!SchedConfig::default().switch_all);
    }

    #[test]
    fn rejects_out_of_range() {
        let ok = SchedConfig::default();
        let bad = [
            SchedConfig {
                slice_ns: SLICE_MIN_NS - 1,
                ..ok.clone()
            },
            SchedConfig {
                slice_ns: SLICE_MAX_NS + 1,
                ..ok.clone()
            },
            SchedConfig {
                watchdog_ms: 1_999,
                ..ok.clone()
            },
            SchedConfig {
                watchdog_ms: 30_001,
                ..ok.clone()
            },
            SchedConfig {
                duration: Duration::ZERO,
                ..ok.clone()
            },
            SchedConfig {
                duration: DURATION_MAX + Duration::from_secs(1),
                ..ok.clone()
            },
            SchedConfig {
                interval: Duration::from_millis(50),
                ..ok.clone()
            },
            SchedConfig {
                interval: Duration::from_secs(31),
                ..ok.clone()
            },
            SchedConfig {
                tunables: Tunables {
                    lat_timer_ns: 49_000,
                    ..Tunables::default()
                },
                ..ok.clone()
            },
            SchedConfig {
                tunables: Tunables {
                    lat_timer_ns: 20_000_001,
                    ..Tunables::default()
                },
                ..ok.clone()
            },
            SchedConfig {
                tunables: Tunables {
                    lat_timer_ns: 250_000,
                    ..Tunables::default()
                },
                policy: "simple".into(),
                ..ok.clone()
            },
        ];
        for c in bad {
            assert!(c.validate().is_err(), "{c:?} should be rejected");
        }
    }

    #[test]
    fn accepts_bounds() {
        let ok = SchedConfig::default();
        for t in [50_000, 250_000, 20_000_000] {
            SchedConfig {
                tunables: Tunables {
                    lat_timer_ns: t,
                    ..Tunables::default()
                },
                ..ok.clone()
            }
            .validate()
            .unwrap();
        }
        SchedConfig {
            slice_ns: SLICE_MIN_NS,
            ..ok.clone()
        }
        .validate()
        .unwrap();
        SchedConfig {
            slice_ns: SLICE_MAX_NS,
            watchdog_ms: WATCHDOG_MAX_MS,
            ..ok
        }
        .validate()
        .unwrap();
    }
}
