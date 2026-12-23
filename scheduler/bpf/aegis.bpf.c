/* SPDX-License-Identifier: GPL-2.0-only */
/*
 * Aegis Phase 01 — minimal instrumented sched_ext scheduler.
 *
 * Derived from Linux v7.2.11 tools/sched_ext/scx_simple.bpf.c (kept next to this file as
 * scx_simple.bpf.c.upstream for diffing). Changes vs upstream:
 *   - SCX_OPS_SWITCH_PARTIAL is mandatory: only tasks whose policy is SCHED_EXT are
 *     scheduled here; everything else stays in the fair class.
 *   - configurable time slice (slice_ns, set by the loader before load), enforced also when a
 *     task is alone: ops.dispatch() re-grants it to @prev (otherwise the kernel refills its
 *     fixed 20 ms slice_dfl, kernel/sched/ext/ext.c:3378-3382 and 7054). SCX_OPS_ENQ_LAST is
 *     not used by the simple policy (ADR 0007); the adaptive policy sets it for SMT placement
 *     and always follows an ENQ_LAST insert with an explicit kick (ADR 0010 D);
 *   - exact per-run accounting (per-CPU record of the slice at running()), which also fixes
 *     scx_simple's double charge when a task is preempted by a higher class with slice left;
 *   - per-CPU event counters for every callback (see intf.h), updated atomically;
 *   - lifecycle callbacks implemented only to count, so their order can be observed.
 *
 * Policy (unchanged from scx_simple): one shared DSQ, global weighted vtime (or FIFO).
 * On wakeup, if an idle CPU is found, the task goes straight to that CPU's local DSQ.
 */
#include <scx/common.bpf.h>
#include "intf.h"
#include "taskwin.bpf.h"	/* Phase 03: per-task behaviour + classifier (ADR 0008/0009) */

char _license[] SEC("license") = "GPL";

/* ---- configuration (rodata: written by the loader before load, then frozen) ---- */
const volatile u64 slice_ns = AEGIS_SLICE_DFL_NS;	/* overwritten by the loader */
const volatile bool fifo_sched;
/* Exposed so userspace can check the compile-time value against the running kernel BTF. */
const volatile u64 compiled_switch_partial = SCX_OPS_SWITCH_PARTIAL;
const volatile u32 nr_counters = AEGIS_NR_COUNTERS;
/* Phase 03: feed taskwin/classifier from the callbacks (off: Phase 01 behaviour, for A/B cost). */
const volatile bool classify_enabled = true;
const volatile bool migration_stats;	/* optional per-path migration attribution */
const volatile bool local_dispatch;	/* bounded preference for the previous CPU */
const volatile bool feat_wake_group;	/* Phase 13: wake-graph groups (docs/phase-13.md) */
/*
 * DECK-01 (docs/steam-deck.md): a wakeup never preempts a thread of its own process. A game's
 * render thread runs flat out (cpu_bound) and feeds workers of the same process; when they wake
 * they preempted it, and the frame pipeline's bottleneck lost a quarter of its CPU time.
 */
const volatile bool feat_sibling_guard;
const volatile bool feat_prev_idle;	/* Phase 13f: an idle prev_cpu wins over a fully idle core */
/* Phase 17 (--pack N): at low load, wakeups fill the first N CPUs of pack_order (whole cores,
 * LLC by LLC) so that the other CCXs stay idle; 0 = off. Set by the loader. */
const volatile u32 pack_nr;
/* Phase 32: --pack-skip-sync, sync wakeups (request/response chains) are not packed */
const volatile bool pack_skip_sync;
/*
 * Phase 33 (--sync-affine): a sync wakeup from one of our tasks targets the waker's LLC, like
 * EEVDF's wake_affine + select_idle_sibling: prev_cpu if idle and in the waker's LLC, else an
 * idle CPU of that LLC (idle core first). Without it, an idle prev_cpu wins even on another CCX.
 */
const volatile bool feat_sync_affine;
/* Phase 36: a preempted victim does not stay local while a LAT task waits in the shared LAT DSQ */
const volatile bool feat_victim_lat_yield;
/*
 * Phase 37 (--victim-any, after the O(1) model of Phase 35): a LAT wakeup that finds no
 * cpu_bound victim preempts a CPU running a mixed task, and tallies why each CPU was refused.
 */
const volatile bool feat_victim_any;
/*
 * Phase 37b (--preempt-unknown): a task observed for less than 3 windows is UNKNOWN; it already
 * goes to the LAT DSQ but could not preempt, so its wakeups waited for the 250 us LAT timer
 * (the first ~300 ms of every task: 3 % of a 10 s run, the ~266 us interactive p99 floor).
 */
const volatile bool feat_preempt_unknown;
/*
 * GAMING-02 (--preempt-mixed): a waking MIXED task whose CPU share (classifier e_cpu) is at most
 * preempt_mixed_pm permille may preempt a cpu_bound task like a latency-class one. A game's main
 * thread (2 ms of logic per 6.9 ms frame, then blocked on its job system) is MIXED and otherwise
 * waits in BATCH behind CPU hogs at every wakeup (GAMING-01, G6: 53 FPS vs 117 under EEVDF).
 * The share bound keeps what the preempting tasks can take from cpu_bound tasks bounded.
 */
const volatile bool feat_preempt_mixed;
const volatile u32 preempt_mixed_pm = 500;
/*
 * INF-03 (--unknown-batch-us): a task still in the unknown class (its first 3 classifier
 * windows) queues in LAT, ahead of all BATCH work. A compiler's short-lived jobs spend a large
 * share of their life there, so beside make -j48 a cpu_bound inference engine waits behind them
 * (docs/inference/inf-03.md). With this set, an unknown task whose current burst (CPU time since
 * it last blocked) is at least this long queues in BATCH as mixed: a compiler job runs in one
 * burst, a server worker or a render thread blocks between requests or frames and keeps LAT
 * (the first version, CPU time in the window, cost a starting API tenant p99 x3.5 in Q10). 0 = off.
 */
const volatile u64 unknown_batch_ns;
/*
 * FAIR-E (--unknown-churn-pm, FAIR-05): the --unknown-batch-us rule only while unknown-class tasks
 * use more than unk_churn_pm permille of the machine for two UNK_WIN_NS windows in a row
 * (a stream of new CPU-heavy tasks: FAIR-01 F7, make -j). A starting server (one window) or
 * hackbench (29 permille) stays below; the rule's measured costs (Q10, Q4) came from those.
 * Run time of unknown tasks is summed per CPU at ops.stopping (a global atomic there cost the
 * Q4 hackbench probe p99 x10 with the rule never on); the stopping() that rolls the window sums
 * the per-CPU totals (monotonic, never reset).
 */
const volatile u32 unk_churn_pm;
/*
 * KYBER-01 (--churn-ext-share): the FAIR-E share is taken over the run time of all tasks this
 * scheduler ran in the window instead of the whole machine's capacity. A kernel build confined
 * to 16 of 24 CPUs (cpuset, container, shared host) kept the unknown share near 140 permille,
 * under the 150 gate, so its short-lived jobs kept LAT and a video encoder waited behind them
 * (Kyber K4: p99 202 ms vs 123 under EEVDF).
 */
const volatile bool feat_churn_ext;
struct unk_acc {
	u64 unk;	/* run time of unknown-class tasks (FAIR-E) */
	u64 lat;	/* run time of latency-class tasks above --lat-cpu-cap (FAIR-F) */
	u64 ext;	/* KYBER-01: run time of every task (denominator with --churn-ext-share) */
};
#define UNK_WIN_NS	(500ULL * 1000 * 1000)
struct {
	__uint(type, BPF_MAP_TYPE_PERCPU_ARRAY);
	__uint(max_entries, 1);
	__type(key, u32);
	__type(value, struct unk_acc);
} unk_pcpu SEC(".maps");
u64 unk_last_total;
u64 unk_last_ext;
u32 unk_cool_streak;
#define UNK_COOL_WINS	4	/* --churn-ext-share: 2 s under the gate before the rule turns off */
u64 unk_win_start;
u32 unk_hot_streak;
bool unk_hot;
/*
 * GAMING-03 (--victim-not-waker): a latency wakeup issued by the task running on this CPU (task
 * context, not an interrupt) does not take that task as its victim unless the wakeup is
 * synchronous (the waker is about to block). A CPU-bound thread fanning work out to a pool
 * (0 A.D.'s main thread waking 23 pathfinder workers each turn) was otherwise preempted by its
 * first wakee and woke the next one only after it: the fan-out ran serially (213k involuntary
 * switches in 40 s under 48 hogs; replay +30% against EEVDF).
 */
const volatile bool feat_victim_not_waker;
/*
 * SERVER-04 (--cp-shadow, docs/server-04.md): critical-path scheduling in shadow mode. When a
 * task blocks, its usual waker (top of the --wake-group waker table, >= 2 recent wakeups) is
 * predicted to be what it waits for, if that waker is not blocked itself (H-B1 "mode16+r",
 * 95% precision offline). Counted: precision (the next wakeup comes from it), whether the
 * holder was running or waiting in a run queue, and the holder's wait from the block to its
 * next switch-in: the most a priority loan to the holder could remove. Decides nothing.
 */
const volatile bool feat_cp_shadow;
/*
 * SERVER-02 L1 (--cp-loan, docs/server-02.md): lock-holder inversion. A nice-19 background
 * thread of the latency process holds a mutex the latency path needs. When it loses the CPU
 * inside the critical section (a hog at its slice expiry, or a latency wakeup's preemption
 * followed by a drain because the victim is behind the head), its nice-19 vtime sends it behind
 * every hog: ~20 ms (bpftrace on L1: off-CPU > 5 ms 147 times in 12 s, 40 of them for a hog).
 * A task that woke a latency-class task of its own process within cp_loan_win_ns (an unlock with
 * waiters is a futex wake; a plain CPU hog never wakes anyone) re-enters BATCH, when it was preempted or its
 * slice expired, at the head of the queue with a cp_loan_slice_ns slice: it waits for the next
 * free CPU instead of a full round of hog slices; at most once per cp_loan_kick_ns it also
 * preempts a cpu_bound task to run at once (bound: +cp_loan_slice_ns per cp_loan_kick_ns).
 * Its other enqueues (wakeups) are unchanged.
 * Rejected first (no effect or worse): moving it at the dispatch() after a latency task's block
 * (that dispatch() rarely comes: 165k armed, 1.7k moved); one 1 ms extension at expiry; a BPF
 * timer moving it to its CPU with a preemption (L1 SLO 25% -> 3%).
 */
const volatile bool feat_cp_loan;
const volatile u64 cp_loan_slice_ns = 1000000;
const volatile u64 cp_loan_win_ns = 1000000000;
const volatile u64 cp_loan_kick_ns = 20000000;
/*
 * SERVER-02 L1 (--futex-boost): lock-holder inversion with the lock state itself (the waker proxy
 * of --cp-loan cannot tell a busy holder from a hog, ADR 0034). An fentry program on futex_wait()
 * sees a non-cpu_bound task about to block on a contended glibc mutex (val 2 = "locked, waiters";
 * lll_lock_wait) and reads the holder's tid from pthread_mutex_t.__owner (user memory, lock word
 * + 8, x86-64 glibc). A holder of the same process on sched_ext is boosted until its futex_wake()
 * (the unlock that hands the lock over), at most fx_win_ns:
 * - if it waits in a user DSQ when the waiter sleeps (preempted inside its critical section), a
 *   cpu_bound CPU is claimed and kicked, and its dispatch() pulls the holder first;
 * - if it is preempted or its slice expires while boosted, it re-enters BATCH at the head with
 *   a cp_loan_slice_ns slice and may preempt a cpu_bound task (the --cp-loan rule, same bounds).
 * Programs other than Rust's std mutex (no owner field) and any futex user whose word + 8 is not a
 * tid of the same process are ignored: the tid must name a live thread of the waiter's process.
 */
const volatile bool feat_futex_boost;
const volatile u64 fx_win_ns = 5000000;
/*
 * --futex-boost-mode: 1 pull a queued holder, 2 kick a local-DSQ holder's CPU, 4 head requeue,
 * 8 a running holder with waiters is not a preemption victim (cpu_ctx.fx_hold, set by the
 * waiter's futex_wait, cleared by the holder's futex_wake or the next running() there).
 */
const volatile u32 fx_mode = 13;
/*
 * GAMING-03 (--batch-lag-preempt): a waking cpu_bound task whose vtime is at least batch_lag_ns
 * behind that of a running cpu_bound task preempts it (EEVDF-like: only a task that has had
 * less than its share gains; a task that never sleeps never lags). 0 A.D.'s main thread
 * blocks ~45 times a second on its pathfinder workers and otherwise waits ~12 ms in BATCH
 * behind CPU hogs after each wakeup: 26% of a CPU under 48 hogs against 52% under EEVDF.
 */
const volatile bool feat_batch_lag;
const volatile u64 batch_lag_ns = 2000000;
/*
 * GAMING-04 (--batch-lag-mode): bit 0 = wakeup side, bit 1 = tick side, bit 2 = only for a
 * fan-out task: one that recently woke >= 8 threads of its own process per wg epoch (0 A.D.'s
 * main thread and its pathfinder workers). hackbench (processes, not threads), compiler jobs
 * and CPU hogs never qualify, which is what made the ungated rule cost 20% on hackbench.
 * Bit 3 = the wakeup-side victim is on prev_cpu's LLC only (the scan otherwise starts at CPU 0).
 * Bit 4 = wakeup side only when the wakee is not behind the head of the BATCH queue it would
 * join (it would run next anyway). Bit 5 = the wakeup-side victim goes back to the vtime
 * order, not to its CPU's local DSQ (--victim-local), where it waited with a fresh slice ahead
 * of the preemptor once one of the preemptor's workers preempted it (G4, docs/gaming-03.md).
 */
const volatile u32 batch_lag_mode = 37;
/*
 * Phase 38 (--sync-local): with no idle CPU, a sync wakeup from a waker that has learned to
 * block right after (sync_learn score) goes into the waker's local DSQ, like EEVDF's
 * wake_affine + WF_SYNC. Without it the wakee sits in the shared LAT DSQ and the first CPU to
 * free up takes it: VM ping-pong migrated at almost every wakeup (-8 to -11 %, Phase 34).
 */
const volatile bool feat_sync_local;
const volatile u32 sync_local_burst = 4;	/* --sync-local-burst */
/* Phase 39 (--cache-spread): spread L3-heavy tasks of different processes over the LLCs */
const volatile bool feat_cache_spread;
const volatile u32 cache_heavy_rate = 20;	/* L2 misses per us of CPU time to become heavy */
const volatile bool cache_spread_threads;	/* also spread threads of one process */
const volatile u64 cache_move_gap_ns = 100ULL * 1000 * 1000;	/* min time between two moves */
const volatile bool fast_dispatch = true;	/* Phase 41: --no-fast-dispatch to disable */
const volatile bool partial_mode = true;	/* Phase 41: set by the loader (false in switch-all) */
const volatile bool cs_queue;	/* Phase 40 (--cache-queue): queue heavy tasks on a less loaded LLC */
/* only while fewer than this many CPUs are busy: under load it piles pairs into one LLC (R8 -20 %) */
const volatile u32 sync_affine_busy;
/*
 * Phase 32 E3 (--cpuperf): frequency target for schedutil (scx_bpf_cpuperf_set). Under
 * schedutil the kernel only sees sched_ext tasks through this target (cpufreq_schedutil.c:239,
 * scx_cpuperf_target()): without it, our tasks count as zero utilisation. 0 = off (target never
 * set), 1 = util (EWMA of the CPU's sched_ext busy time, +25 % headroom), 2 = class (util, and
 * the maximum while a latency-class task runs: finish fast, sleep fast).
 */
const volatile u32 cpuperf_mode;
#define CPUPERF_WIN_NS	(8ULL * 1000 * 1000)
const volatile s32 pack_order[AEGIS_MAX_CPUS];
const volatile u8 pack_member[AEGIS_MAX_CPUS];
/* Phase 25 (--prefcore N): CPUs by CPPC highest_perf, best first; the first N are preferred */
const volatile u32 prefcore_nr;
const volatile s32 prefcore_order[AEGIS_MAX_CPUS];
const volatile u8 prefcore_member[AEGIS_MAX_CPUS];
const volatile bool feat_victim_drain;	/* Phase 18: victim stays local only if shared DSQs are empty */
const volatile bool feat_sync_guard;	/* Phase 13e: honor SCX_WAKE_SYNC only from latency wakers */
/*
 * Phase 30 (--enq-immed): SCX_ENQ_IMMED (7.2, replaces the deprecated ops.cpu_release) on the
 * local-DSQ inserts of tasks that may run anywhere: a task that cannot run at once on that CPU,
 * or is preempted there by a higher class (RT, deadline; fair in partial mode), is handed back
 * through ops.enqueue(SCX_ENQ_REENQ) instead of waiting at the head of the local DSQ
 * (ext.c put_prev_task_scx, wakeup_preempt_scx). It then goes to the shared DSQs. Not used for
 * victim-local, kthread-boost and SMT inserts (CPU-bound by design, a hand-back would loop).
 */
const volatile bool feat_enq_immed;
/*
 * Phase 30 (--vclock-fresh): vtime_now (the clamp reference for sleepers and re-enqueued tasks)
 * only advances when a task starts a fresh run, not when a task preempted with slice left
 * resumes from the head of its local DSQ: at that point its vtime already holds the charge
 * of the interrupted part of the slice (x100 for nice 19), so the clock jumped far ahead of
 * the queue and every task re-enqueued afterwards was clamped up, losing its lag (C1d: 24 nice
 * 19 hogs got 6-7 % instead of ~1.5 %, docs/phase-30.md).
 */
const volatile bool feat_vclock_fresh;
#define IMMED_F	(feat_enq_immed ? SCX_ENQ_IMMED : 0)
const volatile bool feat_fair_keep;	/* Phase 20b: expired prev keeps the CPU if it is behind the queue head */
const volatile bool feat_kthread_boost;	/* Phase 20: waking per-CPU kthread preempts its CPU */
const volatile bool feat_self_boost;	/* Phase 30: the loader's own threads go first (switch-all) */
const volatile u32 loader_tgid;		/* Phase 30: tgid of the user-space loader */
const volatile bool feat_vclock_queued;	/* Phase 31: only DSQ-ordered runs advance vtime_now */
const volatile bool feat_wake_llc;	/* Phase 31: saturated wakeup follows the waker's LLC */
/*
 * Phase 31: bit 0 sync wakeups only, bit 1 queue-length check; SERVER-03: bit 2 not for
 * latency-class wakees (interactive, sleepy_io), bit 3 cpu_bound wakees only.
 */
const volatile u32 wake_llc_mode;
const volatile bool feat_sync_learn;	/* Phase 21: honor SCX_WAKE_SYNC from wakers that learned to block */
const volatile u64 sync_learn_ns = 50000;
const volatile bool feat_las;		/* Phase 22: LAT DSQ ordered by wait + attained service */
const volatile u64 las_w = 4;		/* key = enqueue time + las_w * min(attained, las_cap_ns) */
const volatile u64 las_cap_ns = 2000000;
const volatile bool las_head;
const volatile u64 las_pm_ns;		/* Phase 22 v2: + e_cpu (permille) x las_pm_ns: recent CPU share */
const volatile bool feat_codel;		/* Phase 23: CoDel on the LAT queue sojourn time */
const volatile u64 codel_target_ns = 1000000;
const volatile u64 codel_interval_ns = 100000000;
const volatile u32 codel_ecpu_pm = 50;	/* demote LAT tasks using more than this CPU share */
/*
 * FAIR-B (--lat-cpu-cap, docs/fair/FAIR-02-latcap.md): a latency-class task whose CPU share of
 * its own time (classifier e_cpu, permille) exceeds lat_cpu_pm queues as MIXED for this enqueue,
 * always (CoDel above only acts while LAT has a standing backlog). FAIR-01 F4: tasks running 90%
 * with frequent short sleeps classify interactive and preempt CPU hogs at every wakeup (211k
 * preemptions in 12 s): 81% of a CPU each against 18% for the hogs, fair share 50/50. 0 = off.
 */
const volatile u32 lat_cpu_pm;
/*
 * FAIR-F (--lat-cap-gate-pm, FAIR-06): apply --lat-cpu-cap only while latency-class tasks above
 * the cap (e_cpu > lat_cpu_pm) use more than lat_gate_pm permille of the machine for two
 * UNK_WIN_NS windows in a row (FAIR-05 F4c: 24 such tasks take most of the machine). A server's
 * busy API threads (V5/M1/M2: the whole API tenant is 10-19% of the machine) stay below, which
 * is where the always-on cap cost its p99.9 (15 -> 37 ms). Accounted with the FAIR-E window.
 */
const volatile u32 lat_gate_pm;
u64 lat_last_total;
u32 lat_hot_streak;
u32 lat_cool_streak;
bool lat_hot;
/*
 * Hysteresis: on after 2 hot windows, off only after LAT_COOL_WINS cool ones. Once capped, the
 * monopolising tasks get about their share, may lose the latency class or drop under the gate
 * for a window, and the cap then flapped (FAIR-05 F4c 6-39% between rounds, 8-22 of ~48 windows
 * on in a round).
 */
#define LAT_COOL_WINS	6
bool codel_on;
const volatile u64 steal_cold_ns;	/* Phase 24: 0 = off; else steal tasks idle for at least this */
/*
 * Phase 26 (--realloc N, Shenango/Caladan-like): up to N "fast-turnover" CPUs, granted one at a
 * time while the LAT queue has a standing wait (CoDel signal, --codel-* window/target) and
 * given back when the minimum wait falls below target/4. A batch task that starts on a
 * granted CPU gets realloc_slice_ns instead of its batch slice, so latency work never waits
 * long for one of them. Granted CPUs are the first realloc_grant entries of realloc_order.
 */
const volatile u32 realloc_max;
const volatile u64 realloc_slice_ns = 1000000;
const volatile s32 realloc_rank[AEGIS_MAX_CPUS];	/* position of each CPU in the order */
u32 realloc_grant;
const volatile bool feat_qos;		/* Phase 27: roles drive placement (bg: pack set, fg: preferred) */
const volatile bool feat_sync_strip;	/* Phase 20: ignore SCX_WAKE_SYNC always (scx_flash rule) */
const volatile bool feat_local_timer;	/* Phase 13c: the LAT timer also watches local DSQs */
const volatile bool feat_tick_local;	/* Phase 13b: E also covers waiters in the local DSQ */
const volatile bool local_dispatch_batch;	/* Phase 12 A: same preference, BATCH only */
const volatile bool llc_batch;		/* Phase 12 B: one BATCH DSQ per LLC + bounded stealing */
const volatile bool llc_lat;
/*
 * Phase 28 (--cgroup-weight): cpu.weight of the task's task_group (tg->scx.weight, kept by the
 * kernel whether or not ops.cgroup_* exist) divides into the vtime charge, shared by the
 * group's runnable tasks: effective weight = task weight x tg weight / 100 / nr_runnable(tg).
 * Exact for sibling groups (C3 conformance test); deeper hierarchies are flattened to the leaf.
 */
const volatile bool feat_cg_weight;
/*
 * FAIR-G (--exact-nice, FAIR-06): charge vtime with the fair class's own nice weight
 * (sched_prio_to_weight, from p->static_prio) instead of p->scx.weight. sched_ext rounds the
 * weight to the cgroup scale (1..10000, nice 0 = 100): nice 19 (15/1024 = 1.46%) becomes 1 (1%),
 * nice 18 (18/1024 = 1.76%) becomes 2 (2%). FAIR-01 F2b/F2d: nice 19 got 0.99% instead of 1.44%.
 */
const volatile bool feat_exact_nice;
/* 64 entries, indexed with "& 63": older verifiers (6.19) lose the [0, 40) bound of a checked
 * index after clang reuses the unchecked register; a mask is a bound every verifier keeps. */
static const u32 nice_w[64] = {
	88761, 71755, 56483, 46273, 36291, 29154, 23254, 18705, 14949, 11916,
	9548, 7620, 6100, 4904, 3906, 3121, 2501, 1991, 1586, 1277,
	1024, 820, 655, 526, 423, 335, 272, 215, 172, 137,
	110, 87, 70, 56, 45, 36, 29, 23, 18, 15,
	1024, 1024, 1024, 1024, 1024, 1024, 1024, 1024, 1024, 1024, 1024, 1024,
	1024, 1024, 1024, 1024, 1024, 1024, 1024, 1024, 1024, 1024, 1024, 1024,
};

static __always_inline u64 exact_nice_scale(struct task_struct *p, u64 v)
{
	s32 i = p->static_prio - 100;
	u32 w;

	if (p->policy == 5)		/* SCHED_IDLE: WEIGHT_IDLEPRIO */
		w = 3;
	else if (i >= 0 && i < 40) {
		u32 idx = (u32)i;

		/* opaque to clang, so the mask stays and the verifier sees idx < 64 */
		asm volatile("" : "+r"(idx));
		w = nice_w[idx & 63];
	}
	else
		w = 1024;
	return v * 1024 / w;
}
/*
 * Phase 28 (--cgroup-max): cpu.max (tg->scx.bw_quota_us per bw_period_us, all CPUs together).
 * CPU time is charged to the group per aligned period; once the quota is used, the group's
 * tasks are cut at the next tick and parked in THROTTLE_DSQ (keyed by the period end) until a
 * BPF timer releases them into their normal DSQ. Granularity: one tick.
 */
const volatile bool feat_cg_max;
/*
 * SERVER-01 (--groups, observation only, docs/server-roadmap.md): per cgroup v2 leaf, CPU time,
 * run-queue wait, wakeups and runs of its sched_ext tasks, plus waker -> wakee group edges.
 * Deltas accumulate in the task's tw_state and reach the group row once per run (stopping), so
 * the hot paths add one hash lookup per slice. LRU maps: a removed cgroup's row ages out
 * (cgroup ids are 64-bit kernfs ids, never reused). Needs the classifier's timestamps.
 */
const volatile bool feat_groups;
struct grp_stat {
	u64 cpu_ns;
	u64 wait_ns;
	u64 wakeups;
	u64 runs;
	u64 last_ns;
};
struct {
	__uint(type, BPF_MAP_TYPE_LRU_HASH);
	__uint(max_entries, 4096);
	__type(key, u64);
	__type(value, struct grp_stat);
} grp_stats SEC(".maps");
struct grp_edge {
	u64 from;
	u64 to;
};
struct {
	__uint(type, BPF_MAP_TYPE_LRU_HASH);
	__uint(max_entries, 4096);
	__type(key, struct grp_edge);
	__type(value, u64);
} grp_edges SEC(".maps");

static __always_inline u64 task_cgid(struct task_struct *p)
{
	return BPF_CORE_READ(p, cgroups, dfl_cgrp, kn, id);
}

/*
 * SERVER-01: account the task's CPU time since the last call, and add the pending deltas to its
 * group row (and its waker edge) every GRP_FLUSH_RUNS runs, GRP_FLUSH_CPU_NS of CPU time or
 * GRP_FLUSH_AGE_NS, or when @force (exit). Called from stopping() (run_end), from tick() for a
 * task still running (a CPU-bound task that keeps its CPU slice after slice: first H-A.1 runs
 * -0.9 to -3.5% without it) and from exit_task(). Batching keeps the hash lookups off most runs
 * (first cost run: +273 ns per wakeup with one flush per run). Bound on what a snapshot misses:
 * per task, 16 runs, 1 ms of CPU or 10 ms. Edge weights: the wakeups since the last flush,
 * attributed to the last waker's group (an approximation for tasks with several waker groups).
 */
#define GRP_FLUSH_RUNS		16
#define GRP_FLUSH_CPU_NS	(1000ULL * 1000)
#define GRP_FLUSH_AGE_NS	(10ULL * 1000 * 1000)

static __always_inline void grp_account(struct task_struct *p, struct tw_state *st, bool run_end,
					bool force, u64 now)
{
	u64 sum = p->se.sum_exec_runtime, id;
	struct grp_stat *g, z = {};

	if (sum > st->grp_sum)
		st->grp_cpu += sum - st->grp_sum;
	st->grp_sum = sum;
	if (run_end && st->grp_runs < 0xffff)
		st->grp_runs++;
	if (!force && st->grp_runs < GRP_FLUSH_RUNS && st->grp_cpu < GRP_FLUSH_CPU_NS &&
	    now - st->grp_flushed < GRP_FLUSH_AGE_NS)
		return;
	st->grp_flushed = now;
	id = task_cgid(p);
	if (!id)
		return;
	g = bpf_map_lookup_elem(&grp_stats, &id);
	if (!g) {
		bpf_map_update_elem(&grp_stats, &id, &z, BPF_NOEXIST);
		g = bpf_map_lookup_elem(&grp_stats, &id);
		if (!g)
			return;
	}
	if (st->grp_cpu)
		__sync_fetch_and_add(&g->cpu_ns, st->grp_cpu);
	if (st->grp_runs)
		__sync_fetch_and_add(&g->runs, st->grp_runs);
	if (st->grp_wait)
		__sync_fetch_and_add(&g->wait_ns, st->grp_wait);
	if (st->grp_wakes)
		__sync_fetch_and_add(&g->wakeups, st->grp_wakes);
	g->last_ns = now;
	if (st->grp_waker && st->grp_ewakes) {
		struct grp_edge e = { .from = st->grp_waker, .to = id };
		u64 *c = bpf_map_lookup_elem(&grp_edges, &e), n = st->grp_ewakes;

		if (c)
			__sync_fetch_and_add(c, n);
		else
			bpf_map_update_elem(&grp_edges, &e, &n, BPF_NOEXIST);
	}
	st->grp_cpu = 0;
	st->grp_runs = 0;
	st->grp_wait = 0;
	st->grp_wakes = 0;
	st->grp_ewakes = 0;
}

struct cg_cnt {
	s32 nr;
	u32 w;		/* --cgroup-share: cpu.weight added to cg_wsum while nr > 0; --cgroup-hier:
			 * weight added to the parent's csum while the subtree is active */
	u64 pidx;	/* period index (now / period) the budget below belongs to */
	u64 used;	/* CPU ns charged in that period */
	u64 csum;	/* --cgroup-hier: summed weight of the active children */
};
struct {
	__uint(type, BPF_MAP_TYPE_HASH);
	__uint(max_entries, 8192);
	__type(key, u64);
	__type(value, struct cg_cnt);
} cg_nr SEC(".maps");		/* Phase 28: one LAT DSQ per LLC (less DSQ lock contention) */
/*
 * Phase 14 (--autotune): extra counters for the user-space controller (AEGIS_CNT_AT_*). Off by
 * default: the verifier removes the code, the hot path is unchanged.
 */
const volatile bool autotune_signals;
const volatile u64 at_slow_ns = 500ULL * 1000;	/* LAT wakeup wait counted as "slow" above this */

/* Global vtime "clock": the vtime of the most recently started task. */
static u64 vtime_now;

/*
 * Phase 11 (ADR 0014): runtime tunables. Plain .data (not rodata): the loader sets them before
 * load from the command line and may rewrite them while the scheduler runs (tunables.json in the
 * run directory, validated and bounded in user space). Readers tolerate a torn update: each
 * field is used independently and every value is valid on its own.
 */
struct aegis_tunables tun = {
	.lat_timer_ns	= 0,
	.slice_lat_ns	= 3ULL * 1000 * 1000,
	.slice_batch_ns	= 20ULL * 1000 * 1000,
	.clamp_head_pm	= 0,
	.lat_burst	= 4,
};

UEI_DEFINE(uei);

/* Custom DSQs. IDs must not have the SCX_DSQ_FLAG_BUILTIN bit (bit 63) set. */
#define SHARED_DSQ 0	/* simple policy (Phase 01) */
#define LAT_DSQ 1	/* adaptive: latency-sensitive classes + unknown */
#define BATCH_DSQ 2	/* adaptive: cpu_bound + mixed */

struct {
	__uint(type, BPF_MAP_TYPE_PERCPU_ARRAY);
	__uint(key_size, sizeof(u32));
	__uint(value_size, sizeof(u64));
	__uint(max_entries, AEGIS_NR_COUNTERS);
} counters SEC(".maps");

/*
 * What started running on this CPU. running() and stopping() of a task always happen on the
 * same CPU with no other sched_ext task in between (both under that CPU's rq lock), so one
 * per-CPU slot is enough: no per-task storage, no allocation, no race.
 */
struct run_rec {
	s32 pid;		/* 0 = no record */
	u64 slice_at_run;	/* p->scx.slice at the last checkpoint (running or re-grant) */
	u64 sum_at_run;		/* p->se.sum_exec_runtime at the last checkpoint */
	u64 start_ns;		/* bpf_ktime_get_ns() at running() */
	u64 codel_min;		/* Phase 23: min LAT sojourn in this CPU's window (0 = empty) */
	u64 codel_win;		/* Phase 23: start of this CPU's window */
};

struct {
	__uint(type, BPF_MAP_TYPE_PERCPU_ARRAY);
	__uint(key_size, sizeof(u32));
	__uint(value_size, sizeof(struct run_rec));
	__uint(max_entries, 1);
} run_recs SEC(".maps");

/* Phase 32 E3: per-CPU busy time of sched_ext tasks over a window (--cpuperf). */
struct perf_rec {
	u64 busy_ns;		/* sched_ext run time in the current window */
	u64 win_start;		/* window start (0 = not started) */
	u64 run_start;		/* start of the current stretch (0 = nothing running) */
	u32 util;		/* EWMA of busy fraction, [0, SCX_CPUPERF_ONE] */
	u32 last;		/* last target set */
};

struct {
	__uint(type, BPF_MAP_TYPE_PERCPU_ARRAY);
	__uint(key_size, sizeof(u32));
	__uint(value_size, sizeof(struct perf_rec));
	__uint(max_entries, 1);
} perf_recs SEC(".maps");


/*
 * Atomic add: most callbacks run with the rq lock held and IRQs off, but some (init_task on
 * fork) may run preemptible with only migration disabled, so two programs could interleave
 * on the same per-CPU slot. The atomic costs a few ns and removes the doubt.
 */
static __always_inline void cnt_add(u32 idx, u64 v)
{
	u64 *p = bpf_map_lookup_elem(&counters, &idx);

	if (p)
		__sync_fetch_and_add(p, v);
}
#define cnt_inc(idx) cnt_add(idx, 1)

/* Phase 32 E3 helpers (--cpuperf), after cnt_inc */
static __always_inline void cpuperf_set(struct perf_rec *pr, u32 v)
{
	if (v > SCX_CPUPERF_ONE)
		v = SCX_CPUPERF_ONE;
	/* hysteresis: schedutil re-evaluates on every update, avoid churning the target */
	if (v != pr->last && (v > pr->last + 32 || v + 32 < pr->last || v == SCX_CPUPERF_ONE)) {
		scx_bpf_cpuperf_set(bpf_get_smp_processor_id(), v);
		pr->last = v;
		cnt_inc(AEGIS_CNT_CPUPERF_SET);
	}
}

/* Close the window if it elapsed: fold the busy fraction into the EWMA and set the target. */
static __always_inline void cpuperf_roll(struct perf_rec *pr, u64 now, bool lat_running)
{
	u64 el;

	if (!pr->win_start) {
		pr->win_start = now;
		return;
	}
	el = now - pr->win_start;
	if (el < CPUPERF_WIN_NS)
		return;
	{
		u64 raw = pr->busy_ns >= el ? SCX_CPUPERF_ONE : pr->busy_ns * SCX_CPUPERF_ONE / el;

		pr->util = (u32)((3 * (u64)pr->util + raw) / 4);
	}
	pr->busy_ns = 0;
	pr->win_start = now;
	if (cpuperf_mode == 2 && lat_running)
		cpuperf_set(pr, SCX_CPUPERF_ONE);
	else
		cpuperf_set(pr, pr->util + pr->util / 4);
}

enum migration_path {
	MIG_PATH_NONE, MIG_PATH_DIRECT, MIG_PATH_LAT, MIG_PATH_BATCH,
	MIG_PATH_PREEMPT, MIG_PATH_SMT, MIG_PATH_VICTIM,
};

/* The task's previous execution CPU is preserved by taskwin. A placement tag is
 * consumed at running(), including when no migration occurred, to avoid stale tags. */
static __always_inline void migration_mark(struct task_struct *p, u8 path)
{
	struct tw_state *st;

	if (!migration_stats)
		return;
	st = bpf_task_storage_get(&tw_store, p, 0, 0);
	if (st)
		st->placement_path = path;
}

static __always_inline void migration_count(struct task_struct *p, u32 cpu)
{
	struct tw_state *st;
	u32 idx;

	if (!migration_stats)
		return;
	st = bpf_task_storage_get(&tw_store, p, 0, 0);
	if (!st)
		return;
	if (st->last_cpu_valid && st->last_cpu != cpu) {
		switch (st->placement_path) {
		case MIG_PATH_DIRECT: idx = AEGIS_CNT_MIG_DIRECT; break;
		case MIG_PATH_LAT: idx = AEGIS_CNT_MIG_LAT; break;
		case MIG_PATH_BATCH: idx = AEGIS_CNT_MIG_BATCH; break;
		case MIG_PATH_PREEMPT: idx = AEGIS_CNT_MIG_PREEMPT; break;
		case MIG_PATH_SMT: idx = AEGIS_CNT_MIG_SMT; break;
		case MIG_PATH_VICTIM: idx = AEGIS_CNT_MIG_VICTIM; break;
		default: idx = AEGIS_CNT_MIG_OTHER; break;
		}
		cnt_inc(idx);
	}
	st->placement_path = MIG_PATH_NONE;
}

static __always_inline u64 eff_slice(void)
{
	/* Defence in depth: the loader validates too. */
	if (slice_ns < AEGIS_SLICE_MIN_NS || slice_ns > AEGIS_SLICE_MAX_NS)
		return AEGIS_SLICE_DFL_NS;
	return slice_ns;
}

/*
 * Charge the CPU time consumed since the last checkpoint of @p on this CPU.
 *
 * run_ns comes from p->se.sum_exec_runtime, which update_curr_common() (fair.c:2176 ->
 * update_se) advances by the exact elapsed CPU time before every callback we use. The slice
 * delta is NOT CPU time: update_curr_scx() clamps it at zero (ext.c:1359), and since slice
 * expiry is only noticed at a tick, each slice overruns by up to one tick that the slice never
 * shows (measured 2026-11-13: slice delta = 50% of CPU time at 1 ms slices). The slice delta is
 * kept as slice_ns to quantify that overrun. vtime is charged with the real CPU time.
 */
static __always_inline struct cg_cnt *task_cg(struct task_struct *p)
{
	struct tw_state *st = bpf_task_storage_get(&tw_store, p, 0, 0);

	if (!st || !st->cg_key)
		return NULL;
	return bpf_map_lookup_elem(&cg_nr, &st->cg_key);
}

/* quota and period of @p's group in ns; 0 = unlimited */
static __always_inline u64 cg_quota_ns(struct task_struct *p, u64 *per)
{
	u64 q = BPF_CORE_READ(p, sched_task_group, scx.bw_quota_us);
	u64 pd = BPF_CORE_READ(p, sched_task_group, scx.bw_period_us);

	if (!q || q == (u64)-1 || !pd)
		return 0;
	*per = pd * 1000;
	return q * 1000;
}

static __always_inline void cg_bw_charge(struct task_struct *p, u64 used)
{
	struct cg_cnt *c = task_cg(p);
	u64 per = 0, q, idx;

	if (!c)
		return;
	q = cg_quota_ns(p, &per);
	if (!q)
		return;
	idx = bpf_ktime_get_ns() / per;
	if (c->pidx != idx) {	/* new period (racy reset: may lose one concurrent charge) */
		/* the tick-granularity overrun of the previous period is repaid in this one */
		c->used = (c->pidx + 1 == idx && c->used > q) ? c->used - q : 0;
		c->pidx = idx;
	}
	__sync_fetch_and_add(&c->used, used);
}

/* @extra ns not charged yet; true (and the release time) if the group used its quota */
static __always_inline bool cg_bw_over(struct task_struct *p, u64 extra, u64 *release)
{
	struct cg_cnt *c = task_cg(p);
	u64 per = 0, q, idx;

	if (!c)
		return false;
	q = cg_quota_ns(p, &per);
	if (!q)
		return false;
	idx = bpf_ktime_get_ns() / per;
	if (c->pidx != idx || c->used + extra < q)
		return false;
	*release = (idx + 1) * per;
	return true;
}

/*
 * SERVER-05 (--cgroup-share): --cgroup-weight divides the group weight among its runnable tasks
 * as if the machine had one CPU, so a multi-threaded latency tenant under its share is charged
 * x nr_runnable (SERVER-03 screening: API tenant p99 +58%). With --cgroup-share the group is
 * entitled to nr_cpus x w / (sum of the weights of the groups with runnable tasks) CPUs, and
 * its tasks are charged x nr_runnable / entitled only beyond that; within it, task weight only.
 */
const volatile bool feat_cg_share;
/*
 * FAIR-D (--cgroup-hier, docs/fair/FAIR-04-hier.md): --cgroup-weight over the whole cgroup tree.
 * A group's share is the product, level by level, of its cpu.weight over the summed weights of
 * its active siblings (those with runnable sched_ext tasks in their subtree), like scx_flatcg's
 * flattening; its runnable tasks split it. cg_nr then counts runnable tasks per subtree, and
 * csum holds the active children's weight. FAIR-01 F5b (slice P {12, 36 hogs} vs slice Q {12}):
 * flat --cgroup-weight gives 64/23/64% per task instead of 50/17/100.
 */
const volatile bool feat_cg_hier;
#define CG_DEPTH 10
const volatile u32 nr_cpus_rd = 1;		/* set by the loader */
static u64 cg_wsum;

static __always_inline u64 cg_scale(struct task_struct *p, u64 d)
{
	struct tw_state *st = bpf_task_storage_get(&tw_store, p, 0, 0);
	struct cg_cnt *c;
	u64 nr = 1;
	u32 w;

	if (!st || !st->cg_key)
		return d;
	c = bpf_map_lookup_elem(&cg_nr, &st->cg_key);
	if (c && c->nr > 1)
		nr = c->nr;
	if (feat_cg_hier) {
		struct task_group *tg = (struct task_group *)st->cg_key;
		u64 f = 1ULL << 20, rn = 0;
		u32 i;

		if (!BPF_CORE_READ(tg, parent))
			return d;	/* root group: not scaled */
		for (i = 0; i < CG_DEPTH && tg; i++) {
			struct task_group *par = BPF_CORE_READ(tg, parent);
			u64 k = (u64)tg, pk = (u64)par;
			struct cg_cnt *n, *pc;

			if (!par)
				break;
			n = bpf_map_lookup_elem(&cg_nr, &k);
			pc = bpf_map_lookup_elem(&cg_nr, &pk);
			if (!n || !pc || !n->w || !pc->csum)
				break;
			/*
			 * cpu.weight may change while the group stays runnable (FAIR-01 F5a: the
			 * weight is set after hogs that never sleep have started): follow it.
			 */
			{
				u32 lw = BPF_CORE_READ(tg, scx.weight), ow = n->w;

				if (!lw)
					lw = 100;
				/* one CPU applies a given change (cmpxchg), so csum moves once */
				if (lw != ow && __sync_val_compare_and_swap(&n->w, ow, lw) == ow)
					__sync_fetch_and_add(&pc->csum, (u64)lw - ow);
			}
			rn = pc->nr > 0 ? pc->nr : 0;	/* last one: the root's runnable count */
			f = f * n->w / pc->csum;
			if (!f) {
				f = 1;
				break;
			}
			tg = par;
		}
		/*
		 * Normalised by the runnable count at the root: the charge is d x (nr / f) / N, so
		 * a machine with one active group is charged exactly d, as without the option. Only
		 * the ratios between groups matter; an absolute x N charge skewed every vtime
		 * constant (vclock, LAT credit, lag bounds). Quick screen without it: Q1 probe p50
		 * +30%, Q8 0 A.D. +46%, Q10 API p99 +138% (20261122T174055Z-quick).
		 */
		if (rn < nr)
			rn = nr;
		return d * nr * (1ULL << 20) / (f * rn);
	}
	w = BPF_CORE_READ(p, sched_task_group, scx.weight);
	if (!w)
		w = 100;
	if (feat_cg_share) {
		u64 ws = cg_wsum, ent;	/* entitled CPUs x 1024 */

		if (!ws)
			return d;
		ent = (u64)nr_cpus_rd * w * 1024 / ws;
		if (nr * 1024 <= ent || !ent)
			return d;
		return d * nr * 1024 / ent;
	}
	return d * nr * 100 / w;
}

static __always_inline u64 charge_used(struct task_struct *p, struct run_rec *r)
{
	u64 sum = p->se.sum_exec_runtime, used;

	if (!r || r->pid != p->pid || sum < r->sum_at_run) {
		cnt_inc(AEGIS_CNT_ACCT_MISMATCH);
		if (r && r->pid != p->pid)
			cnt_inc(r->pid ? AEGIS_CNT_ACCT_MIS_OTHER : AEGIS_CNT_ACCT_MIS_NONE);
		if (p->scx.weight < 100)
			cnt_inc(AEGIS_CNT_ACCT_MIS_LOWW);
		return 0;
	}
	used = sum - r->sum_at_run;
	cnt_add(AEGIS_CNT_RUN_NS, used);
	if (feat_cg_max)
		cg_bw_charge(p, used);
	/*
	 * Phase 31: a slice re-granted while the task runs (dispatch keeping prev) makes the slice
	 * larger than at run start. That used to count as a mismatch and charge nothing: the whole
	 * run was free, a large gift to a nice-19 task (each ns weighs x68) and one cause of the
	 * C1d switch-all residual. Only the slice statistic needs a monotonic slice.
	 */
	if (r->slice_at_run >= p->scx.slice)
		cnt_add(AEGIS_CNT_SLICE_NS, r->slice_at_run - p->scx.slice);
	else
		cnt_inc(AEGIS_CNT_ACCT_REGRANT);
	if (!fifo_sched) {
		u64 d = feat_exact_nice ? exact_nice_scale(p, used) :
					  scale_by_task_weight_inverse(p, used);

		if (feat_cg_weight)
			d = cg_scale(p, d);
		scx_bpf_task_set_dsq_vtime(p, p->scx.dsq_vtime + d);
	}
	r->slice_at_run = p->scx.slice;
	r->sum_at_run = sum;
	return used;
}

/* ---- Phase 04: adaptive policy (ADR 0010). policy_mode 0 = Phase 01 behaviour, untouched. ---- */
const volatile u32 policy_mode = AEGIS_POLICY_ADAPTIVE;
const volatile bool feat_preempt = true;	/* A: wakeup preemption of cpu_bound tasks */
const volatile bool feat_dsqs = true;		/* B: LAT / BATCH DSQs with anti-starvation */
const volatile bool feat_slices = true;		/* C: per-class slices */
const volatile bool feat_smt = true;		/* D: idle kicks + SMT-aware placement */
const volatile bool feat_tick_bound = true;	/* E: LAT wait bounded by one tick (ADR 0010 r1) */
const volatile bool feat_fast_select;		/* Phase 07: skip the idle search when none is idle */
const volatile bool feat_victim_local;		/* P08: preempted victim stays on its CPU (cache) */
const volatile s32 smt_sibling[AEGIS_MAX_CPUS];	/* -1: none; set by the loader */
#define LOCAL_SCAN_MAX 32
#define LOCAL_STREAK_MAX 16
#define LOCAL_WAIT_MAX_NS (250ULL * 1000 * 1000)
#define VICTIM_DRAIN_GAP_NS (100ULL * 1000 * 1000)	/* no dispatch() for this long -> drain */

struct cpu_ctx {
	u32 cls;		/* class of the task running here (TW_CLASS_UNKNOWN if none) */
	u32 reserved;		/* a wakeup already targeted this CPU for preemption */
	u32 lat_streak;		/* consecutive LAT dispatches while BATCH waited */
	u32 victim_pid;		/* feat_victim_local: task preempted here, awaiting its re-enqueue */
	u32 local_streak;	/* number of successive locality-preferred selections */
	u32 grp;		/* --wake-group: group of the task running here (0 = none) */
	u32 disp_stamp;		/* feat_victim_drain: time of the last dispatch() here (ns >> 10) */
	/*
	 * Phase 11: pad to one cache line. Each CPU writes its entry on every switch; when the
	 * entry shrank from 32 to 20 bytes (run_start removed), neighbouring CPUs shared and
	 * straddled lines and the S6 cache walk of P10 rose from ~39 to 45-72 us with identical
	 * scheduling decisions (counters unchanged). 64-byte stride: at most two CPUs per line.
	 */
	u32 sync_streak;	/* --sync-local: local sync inserts in a row while shared DSQs wait */
	u32 heavy_tgid;		/* --cache-spread: tgid of the L3-heavy task running here, 0 = none */
	u32 lag_res;		/* --batch-lag-mode bit 5: the reservation came from lag_claim() */
	u64 run_vt;		/* --batch-lag-preempt: vtime of the task running here at running() */
	u32 run_tgid;		/* --sibling-guard: process of the task running here */
	u32 fx_pull;		/* --futex-boost: mutex holder to pull at the next dispatch() here */
	u32 fx_hold;		/* --futex-boost mode 8: running mutex holder with waiters (pid), 0 = none */
	u32 pad[1];
};
_Static_assert(sizeof(struct cpu_ctx) == 64, "cpu_ctx must fill exactly one cache line");

struct {
	__uint(type, BPF_MAP_TYPE_ARRAY);
	__uint(max_entries, AEGIS_MAX_CPUS);
	__type(key, u32);
	__type(value, struct cpu_ctx);
} cpu_ctxs SEC(".maps");

static __always_inline bool adaptive(void)
{
	return policy_mode == AEGIS_POLICY_ADAPTIVE;
}

static __always_inline struct cpu_ctx *cpu_ctx_of(s32 cpu)
{
	u32 k = cpu;

	if (cpu < 0 || cpu >= AEGIS_MAX_CPUS)
		return NULL;
	return bpf_map_lookup_elem(&cpu_ctxs, &k);
}

/*
 * Phase 16 (docs/phase-16.md): roles published by user space (tid -> enum aegis_role). The
 * loader bumps role_gen after each change; a task re-reads the map only when its cached
 * generation is stale, so the steady-state cost is one compare.
 */
const volatile bool feat_roles;
u32 role_gen SEC(".data") = 0;	/* written by the loader; 0 = no roles published yet */

struct {
	__uint(type, BPF_MAP_TYPE_HASH);
	__uint(max_entries, AEGIS_ROLE_MAX_ENTRIES);
	__type(key, u32);
	__type(value, u32);
} role_map SEC(".maps");

static __always_inline u32 task_role(struct task_struct *p, struct tw_state *st)
{
	u32 gen = role_gen;

	if (!gen)
		return AEGIS_ROLE_NONE;
	if (st->role_gen != gen) {
		u32 tid = p->pid;
		u32 *r = bpf_map_lookup_elem(&role_map, &tid);

		st->role = r ? (u8)*r : AEGIS_ROLE_NONE;
		st->role_gen = gen;
		cnt_inc(AEGIS_CNT_ROLE_LOOKUP);
	}
	return st->role;
}

static __always_inline u32 task_cls(struct task_struct *p)
{
	struct tw_state *st = bpf_task_storage_get(&tw_store, p, 0, 0);

	if (!st)
		return TW_CLASS_UNKNOWN;
	if (feat_roles) {
		u32 r = task_role(p, st);

		if (r == AEGIS_ROLE_AUDIO || r == AEGIS_ROLE_RENDER || r == AEGIS_ROLE_FG)
			return TW_CLASS_INTERACTIVE;
		if (r == AEGIS_ROLE_BG)
			return TW_CLASS_CPU_BOUND;
	}
	return st->cls;
}

static __always_inline bool lat_class(u32 c)
{
	return c == TW_CLASS_INTERACTIVE || c == TW_CLASS_SLEEPY_IO;
}

static __always_inline u64 class_slice(u32 c);
static __always_inline bool fx_pull_here(s32 cpu);

/*
 * Phase 14 autotune signals (only with autotune_signals). Called from running() before
 * tw_on_switch_in() consumes t_runnable; reuses the classifier's own timestamps.
 */
static __always_inline void at_switch_in(struct task_struct *p, u32 cpu)
{
	struct tw_state *st;
	u64 w;

	if (!autotune_signals)
		return;
	st = bpf_task_storage_get(&tw_store, p, 0, 0);
	if (!st)
		return;
	if (st->last_cpu_valid && st->last_cpu != cpu)
		cnt_inc(AEGIS_CNT_AT_MIGRATE);
	if (!st->t_runnable || !st->runnable_is_wake || !lat_class(st->cls))
		return;
	w = bpf_ktime_get_ns() - st->t_runnable;
	cnt_inc(AEGIS_CNT_AT_WAKE_N);
	cnt_add(AEGIS_CNT_AT_WAKE_NS, w);
	if (w > at_slow_ns)
		cnt_inc(AEGIS_CNT_AT_WAKE_SLOW);
}

/* CPU time just charged by charge_used(), attributed to cpu_bound via this CPU's cpu_ctx. */
static __always_inline void at_charge(u64 used)
{
	struct cpu_ctx *c;

	if (!autotune_signals || !used)
		return;
	c = cpu_ctx_of(bpf_get_smp_processor_id());
	if (c && c->cls == TW_CLASS_CPU_BOUND)
		cnt_add(AEGIS_CNT_AT_RUN_BATCH_NS, used);
}

/* Slice for @p: per class (ADR 0010 C). The Phase 05 predicted slice was removed (ADR 0014). */
static __always_inline u64 task_slice(struct task_struct *p, u32 c)
{
	return class_slice(c);
}

static __always_inline u64 class_slice(u32 c)
{
	if (!adaptive() || !feat_slices)
		return eff_slice();
	if (lat_class(c))
		return tun.slice_lat_ns;
	if (c == TW_CLASS_CPU_BOUND)
		return tun.slice_batch_ns;
	return eff_slice();
}

/* Phase 07 (ADR 0012): victim search order. 0 = task CPU first (P04), 1 = waking CPU first,
 * 2 = locality: task CPU, its SMT sibling, its LLC (CCX), then any. "task CPU" is
 * scx_bpf_task_cpu(p) in ops.enqueue: the CPU select_cpu returned (prev_cpu under
 * saturation), i.e. the rq the task is enqueued on (review: not the waker's CPU). */
const volatile u32 victim_order;
const volatile s32 llc_id[AEGIS_MAX_CPUS];	/* L3 id per CPU, set by the loader */

/*
 * Phase 12 B (--llc-batch): BATCH is split into one DSQ per LLC, ids BATCH_LLC_BASE + dense
 * LLC index (llc_idx[], nr_llcs: set by the loader from llc_id; CPUs with an unknown LLC share
 * index 0). LAT stays one global DSQ. Created in ops.init only when llc_batch is set.
 */
#define BATCH_LLC_BASE 16
const volatile u32 nr_llcs = 1;
const volatile u32 llc_idx[AEGIS_MAX_CPUS];

/* Phase 31: true when both CPUs have a known, different L3 */
static __always_inline bool llc_differs(s32 a, s32 b)
{
	u32 x, y;
	s32 la, lb;

	if (a < 0 || b < 0 || a >= AEGIS_MAX_CPUS || b >= AEGIS_MAX_CPUS)
		return false;
	x = (u32)a;
	y = (u32)b;
	asm volatile("%[c] &= %[m]" : [c] "+r"(x) : [m] "i"(AEGIS_MAX_CPUS - 1));
	asm volatile("%[c] &= %[m]" : [c] "+r"(y) : [m] "i"(AEGIS_MAX_CPUS - 1));
	la = llc_id[x];
	lb = llc_id[y];
	return la >= 0 && lb >= 0 && la != lb;
}

static __always_inline u64 llc_batch_dsq(s32 cpu)
{
	u32 i = 0;

	if (cpu >= 0 && cpu < AEGIS_MAX_CPUS) {
		u32 c = (u32)cpu;

		/*
		 * Phase 24: with more code in enqueue(), clang spills cpu and reloads it after
		 * the check, losing the verifier's bound. An opaque mask (AEGIS_MAX_CPUS is a
		 * power of two) is re-applied right before the access.
		 */
		asm volatile("%[c] &= %[m]" : [c] "+r"(c) : [m] "i"(AEGIS_MAX_CPUS - 1));
		i = llc_idx[c];
	}
	if (i >= nr_llcs || i >= AEGIS_MAX_LLCS)
		i = 0;
	return BATCH_LLC_BASE + i;
}

/* BATCH DSQ that @cpu serves first */
static __always_inline u64 batch_dsq_of(s32 cpu)
{
	return llc_batch ? llc_batch_dsq(cpu) : BATCH_DSQ;
}

/*
 * Phase 28 (--llc-lat): under hackbench every CPU pulls from the single LAT DSQ and
 * ops.dispatch() costs 3.7 us per call (bpf_stats, 20261116T051847Z-phase28-cost), mostly
 * spinning on that DSQ's lock. With llc_lat, LAT is split per LLC (ids LAT_LLC_BASE + dense
 * LLC index) like BATCH with --llc-batch; a CPU serves its own LLC's LAT first, then the oldest
 * head of the other LLCs' LAT DSQs before any BATCH work, so "LAT before BATCH" still holds
 * machine-wide. Order inside LAT is per LLC only.
 */
#define LAT_LLC_BASE 64
static __always_inline u64 lat_dsq_of(s32 cpu)
{
	return llc_lat ? llc_batch_dsq(cpu) - BATCH_LLC_BASE + LAT_LLC_BASE : LAT_DSQ;
}

static __always_inline bool is_lat_dsq(u64 dsq)
{
	return dsq == LAT_DSQ || (dsq >= LAT_LLC_BASE && dsq < LAT_LLC_BASE + AEGIS_MAX_LLCS);
}

/* LAT waiters machine-wide */
static __always_inline s32 lat_queued_all(void)
{
	u32 i, n = nr_llcs < AEGIS_MAX_LLCS ? nr_llcs : AEGIS_MAX_LLCS;
	s32 t = 0, q;

	if (!llc_lat)
		return scx_bpf_dsq_nr_queued(LAT_DSQ);
	bpf_for(i, 0, n) {
		q = scx_bpf_dsq_nr_queued(LAT_LLC_BASE + i);
		if (q > 0)
			t += q;
	}
	return t;
}

/*
 * Kernels where SCX_ENQ_PREEMPT is lost when a task is inserted into a REMOTE CPU's local DSQ
 * from ops.enqueue (docs/nixos-6.12.md). The deferred insert goes through
 * move_remote_task_to_local_dsq() -> activate_task(); enqueue_task_scx() ORs
 * rq->scx.extra_enq_flags (u64) into its int parameter, dropping bit 32 (SCX_ENQ_PREEMPT): the
 * victim keeps its slice (up to 20 ms) and the woken task waits in the victim's local DSQ, where
 * the tick bound (E) cannot see it. Fixed upstream by 57ccf5ccdc56 ("sched_ext: Fix
 * enqueue_task_scx() truncation of upper enqueue flags"): v7.0, v6.19.9, v6.18.19; absent from
 * 6.12.y (checked up to 6.12.117) and 6.13-6.17. On those kernels, follow a remote preemptive
 * insert with an explicit SCX_KICK_PREEMPT. Distribution kernels carrying a backport are not
 * detected: the kick is then redundant (it may end the woken task's slice if it already runs;
 * it is re-queued in LAT, which dispatch serves first).
 */
/* LINUX_KERNEL_VERSION: libbpf __kconfig extern, declared in scx/common.bpf.h */
static __always_inline bool remote_preempt_flag_lost(void)
{
	u32 v = LINUX_KERNEL_VERSION;

	if (v >= KERNEL_VERSION(7, 0, 0) || (v >= KERNEL_VERSION(6, 19, 9)))
		return false;
	if (v >= KERNEL_VERSION(6, 19, 0))
		return true;
	return v < KERNEL_VERSION(6, 18, 19);
}

/*
 * Phase 13 (--wake-group): filtered wake-graph groups. On each wakeup from task context the
 * wakee records its waker in a 4-slot decaying table; when the waker is the wakee's top partner
 * (>= 2 recent wakeups) the two share the smaller group id (min-label propagation, both ways).
 * Measured offline (docs/phase-13.md): hackbench groups recovered exactly (4 x 40, 100 % pure),
 * stable pairs (pingpong, rpc) 98-100 %. Wakeups from interrupts (timers: the probe) are
 * ignored, otherwise a task would adopt whatever task its timer interrupted. Labels expire after
 * ~1 s without confirmation (a merge is otherwise never undone).
 * Use: no wakeup preemption of a CPU whose task is in the wakee's group (the Phase 09 storm was
 * receiver -> sender of the same hackbench group).
 */
extern const int __preempt_count __ksym __weak;
#define WG_EPOCH_SHIFT	27	/* ~134 ms */
#define WG_EXPIRE	8	/* epochs without confirmation (~1 s) */
#define WG_IRQ_MASK	(0x00f00000 | 0x000f0000 | 0x00000100)	/* NMI | HARDIRQ | serving softirq */

static __always_inline bool wg_in_irq(void)
{
	if (!bpf_ksym_exists(&__preempt_count))
		return false;	/* older layout (pcpu_hot): no filter, documented limit */
	return *(int *)bpf_this_cpu_ptr(&__preempt_count) & WG_IRQ_MASK;
}

static __always_inline u32 wg_group_of(struct tw_state *st, struct task_struct *p)
{
	return st && st->wg_group ? st->wg_group : (u32)p->pid;
}

static __always_inline void wg_on_wakeup(struct task_struct *p, u64 now)
{
	struct task_struct *w;
	struct tw_state *st, *ws;
	u32 ep, d, i, slot = 4, lo = 0, wpid, gp, gw;
	bool top = true;

	w = bpf_get_current_task_btf();
	wpid = wg_in_irq() ? 0 : w->pid;
	st = bpf_task_storage_get(&tw_store, p, 0, 0);
	if (feat_cp_shadow && st && st->cp_pred) {
		cnt_inc(st->cp_pred == wpid ? AEGIS_CNT_CP_HIT : AEGIS_CNT_CP_MISS);
		st->cp_pred = 0;
	}
	if (!wpid || wpid == (u32)p->pid)
		return;
	ws = bpf_task_storage_get(&tw_store, w, 0, 0);
	if (!st || !ws)		/* waker not on sched_ext: no storage, ignore */
		return;
	/*
	 * --cp-loan: only a waker of the same process. A wakeup delivered while a task runs can be
	 * charged to it (FAIR-01 F3: hogs beside a 1 kHz probe got 6,800 loans and lost fairness).
	 */
	if (feat_cp_loan && w->tgid == p->tgid && lat_class(task_cls(p)))
		ws->cp_wl_ns = now;
	if (!feat_wake_group && !feat_cp_shadow)
		return;		/* --cp-loan alone: the stamp only */
	ep = now >> WG_EPOCH_SHIFT;
	if (ep != st->wg_epoch) {
		d = ep - st->wg_epoch;
		if (d > 15)
			d = 15;
		for (i = 0; i < 4; i++)
			st->wg_score[i] >>= d;
		st->wg_epoch = ep;
	}
	if (st->wg_group && ep - st->wg_group_epoch > WG_EXPIRE)
		st->wg_group = 0;
	for (i = 0; i < 4; i++) {
		if (st->wg_tid[i] == wpid)
			slot = i;
		if (st->wg_score[i] < st->wg_score[lo])
			lo = i;
	}
	if (slot >= 4) {
		slot = lo;
		st->wg_tid[slot] = wpid;
		st->wg_score[slot] = 0;
	}
	st->wg_score[slot] = st->wg_score[slot] > 65535 - 256 ? 65535 : st->wg_score[slot] + 256;
	if (!feat_wake_group)
		return;		/* --cp-shadow alone: the table only */
	for (i = 0; i < 4; i++)
		if (i != slot && st->wg_score[i] > st->wg_score[slot])
			top = false;
	if (!top || st->wg_score[slot] < 512)
		return;
	gp = wg_group_of(st, p);
	gw = wg_group_of(ws, w);
	if (gw < gp) {
		st->wg_group = gw;
		cnt_inc(AEGIS_CNT_WG_ADOPT);
	} else if (gp < gw) {
		ws->wg_group = gp;	/* the waker runs try_to_wake_up with IRQs off */
		cnt_inc(AEGIS_CNT_WG_ADOPT);
	}
	st->wg_group_epoch = ep;
	ws->wg_group_epoch = ep;
}

/* --cp-shadow: @p blocks; predict its holder (usual waker) and stamp the holder if it waits. */
static __always_inline void cp_on_block(struct task_struct *p, u64 now)
{
	struct tw_state *st = bpf_task_storage_get(&tw_store, p, 0, 0), *hs;
	struct task_struct *h;
	u32 i, best = 0;

	if (!st)
		return;
	st->cp_pred = 0;
	for (i = 1; i < 4; i++)
		if (st->wg_score[i] > st->wg_score[best])
			best = i;
	if (st->wg_score[best] < 512 || !st->wg_tid[best])
		return;
	h = bpf_task_from_pid(st->wg_tid[best]);
	if (!h)
		return;
	if (h->__state != 0) {		/* TASK_RUNNING = 0: the waker sleeps too */
		cnt_inc(AEGIS_CNT_CP_HOLDER_BLOCKED);
		bpf_task_release(h);
		return;
	}
	cnt_inc(AEGIS_CNT_CP_PREDICT);
	st->cp_pred = st->wg_tid[best];
	if (h->on_cpu) {
		cnt_inc(AEGIS_CNT_CP_HOLDER_RUNNING);
	} else {
		struct scx_dispatch_q *q = h->scx.dsq;

		cnt_inc(AEGIS_CNT_CP_HOLDER_WAITING);
		if (q && (BPF_CORE_READ(q, id) & SCX_DSQ_FLAG_BUILTIN))
			cnt_inc(AEGIS_CNT_CP_HOLDER_BUILTIN);
		hs = bpf_task_storage_get(&tw_store, h, 0, 0);
		if (hs && !hs->cp_lend_ns)
			hs->cp_lend_ns = now;
	}
	bpf_task_release(h);
}

/* --cp-shadow: a holder some task blocked on starts running: record how long it waited. */
static __always_inline void cp_on_running(struct task_struct *p, u64 now)
{
	struct tw_state *st = bpf_task_storage_get(&tw_store, p, 0, 0);
	u64 d;

	if (!st || !st->cp_lend_ns)
		return;
	d = now > st->cp_lend_ns ? now - st->cp_lend_ns : 0;
	st->cp_lend_ns = 0;
	cnt_inc(AEGIS_CNT_CP_WAITED);
	cnt_add(AEGIS_CNT_CP_WAIT_NS, d);
	if (d > 50000)
		cnt_inc(AEGIS_CNT_CP_WAIT_LONG);
}

/* Group published in cpu_ctx for the task now running (0 when off or ungrouped). */
static __always_inline u32 wg_cpu_group(struct task_struct *p)
{
	struct tw_state *st;

	if (!feat_wake_group)
		return 0;
	st = bpf_task_storage_get(&tw_store, p, 0, 0);
	return st ? st->wg_group : 0;
}

/* Claim @cpu as a preemption victim for @p if it runs a cpu_bound task. */
static __always_inline bool try_claim(struct task_struct *p, s32 cpu, u32 grp)
{
	struct cpu_ctx *c = cpu_ctx_of(cpu);

	if (!c || c->cls != TW_CLASS_CPU_BOUND || !bpf_cpumask_test_cpu(cpu, p->cpus_ptr))
		return false;
	if (c->fx_hold) {
		cnt_inc(AEGIS_CNT_FX_NOPREEMPT);
		return false;
	}
	if (grp && c->grp == grp) {
		cnt_inc(AEGIS_CNT_WG_NOPREEMPT);
		return false;
	}
	if (feat_sibling_guard && c->run_tgid == (u32)p->tgid) {
		cnt_inc(AEGIS_CNT_SIB_NOPREEMPT);
		return false;
	}
	/*
	 * Claim, then re-check the class: the victim CPU may have switched to another task
	 * between our read and the claim (review finding 3). Narrows, not closes, the window;
	 * a wrong preemption costs one slice of an interactive task, never correctness.
	 */
	if (__sync_val_compare_and_swap(&c->reserved, 0, 1) != 0)
		return false;
	if (c->cls == TW_CLASS_CPU_BOUND)
		return true;
	c->reserved = 0;
	return false;
}

/* --batch-lag-mode bit 2: the waker of @p is a thread of the same process; count it. */
static __always_inline void fan_on_wakeup(struct task_struct *p, u64 now)
{
	struct task_struct *w = bpf_get_current_task_btf();
	struct tw_state *ws;
	u32 ep, d;

	if (wg_in_irq() || !w->pid || w == p || w->tgid != p->tgid)
		return;
	ws = bpf_task_storage_get(&tw_store, w, 0, 0);
	if (!ws)
		return;
	ep = now >> WG_EPOCH_SHIFT;
	d = ep - ws->fan_epoch;
	if (d) {
		ws->fan_score = d > 15 ? 0 : ws->fan_score >> d;
		ws->fan_epoch = ep;
	}
	ws->fan_score = ws->fan_score > 65535 - 256 ? 65535 : ws->fan_score + 256;
}

static __always_inline bool fan_ok(struct tw_state *st, u64 now)
{
	u32 d;

	if (!(batch_lag_mode & 4))
		return true;
	if (!st)
		return false;
	d = (u32)(now >> WG_EPOCH_SHIFT) - st->fan_epoch;
	return d <= 15 && (st->fan_score >> d) >= 2048;
}

/* --batch-lag-preempt: claim a CPU whose cpu_bound task is ahead of @vt by batch_lag_ns. */
static __always_inline bool lag_claim(struct task_struct *p, s32 cpu, u64 vt)
{
	struct cpu_ctx *c = cpu_ctx_of(cpu);

	if (!c || c->cls != TW_CLASS_CPU_BOUND || !bpf_cpumask_test_cpu(cpu, p->cpus_ptr) ||
	    !time_before(vt + batch_lag_ns, c->run_vt))
		return false;
	if (feat_sibling_guard && c->run_tgid == (u32)p->tgid) {
		cnt_inc(AEGIS_CNT_SIB_NOPREEMPT);
		return false;
	}
	if (__sync_val_compare_and_swap(&c->reserved, 0, 1) != 0)
		return false;
	if (c->cls == TW_CLASS_CPU_BOUND && time_before(vt + batch_lag_ns, c->run_vt)) {
		c->lag_res = 1;
		return true;
	}
	c->reserved = 0;
	return false;
}

/* --batch-lag-mode bit 4: @vt is not after the head of @dsq (empty queue: true). */
static __always_inline bool lag_head_ok(u64 dsq, u64 vt)
{
	struct task_struct *h;
	bool ok = true;

	if (!(batch_lag_mode & 16))
		return true;
	bpf_for_each(scx_dsq, h, dsq, 0) {
		ok = !time_before(h->scx.dsq_vtime, vt);
		break;
	}
	return ok;
}

static __always_inline s32 lag_victim(struct task_struct *p, s32 prev, u64 vt)
{
	u32 i;

	if (prev >= 0 && prev < AEGIS_MAX_CPUS && lag_claim(p, prev, vt))
		return prev;
	bpf_for(i, 0, nr_cpus_rd) {
		if (i >= AEGIS_MAX_CPUS)
			break;
		if ((batch_lag_mode & 8) && llc_differs((s32)i, prev))
			continue;	/* bit 3: stay on prev's LLC (workers, cache) */
		if ((s32)i != prev && lag_claim(p, i, vt))
			return i;
	}
	return -1;
}

/* --victim-not-waker: count a skipped waker CPU only when it was a possible victim. */
static __always_inline void note_waker_skip(s32 cpu)
{
	struct cpu_ctx *c = cpu_ctx_of(cpu);

	if (c && c->cls == TW_CLASS_CPU_BOUND)
		cnt_inc(AEGIS_CNT_VICTIM_NOT_WAKER);
}

/* Claim a CPU running a cpu_bound task (order: victim_order); -1 if none. */
static __always_inline s32 find_victim(struct task_struct *p, s32 prev)
{
	s32 here = bpf_get_smp_processor_id(), sib, want;
	u32 i, pass, grp = 0;

	if (feat_wake_group) {
		struct tw_state *st = bpf_task_storage_get(&tw_store, p, 0, 0);

		if (st && st->wg_group)
			grp = st->wg_group;
	}

	/* --victim-not-waker: the CPU whose running task issued this non-sync wakeup */
	s32 skip = -1;

	if (feat_victim_not_waker && !wg_in_irq()) {
		struct tw_state *ws = bpf_task_storage_get(&tw_store, p, 0, 0);

		if (!ws || !ws->wake_sync)
			skip = here;
	}
	if (victim_order == 1 && here != skip && try_claim(p, here, grp))
		return here;
	if (prev == skip && skip >= 0)
		note_waker_skip(skip);
	else if (try_claim(p, prev, grp))
		return prev;
	if (victim_order == 2) {
		if (prev >= 0 && prev < AEGIS_MAX_CPUS) {
			sib = smt_sibling[prev];
			if (sib >= 0 && sib != skip && try_claim(p, sib, grp))
				return sib;
		}
	}
	want = (victim_order == 2 && prev >= 0 && prev < AEGIS_MAX_CPUS) ? llc_id[prev] : -1;
	for (pass = 0; pass < 2; pass++) {
		if (pass == 0 && want < 0)
			continue;
		bpf_for(i, 0, nr_cpus_rd) {
			if (i >= AEGIS_MAX_CPUS)
				break;
			if (pass == 0 && llc_id[i] != want)
				continue;
			if ((s32)i == skip) {
				note_waker_skip(skip);
				continue;
			}
			if (try_claim(p, i, grp))
				return i;
		}
	}
	cnt_inc(AEGIS_CNT_LAT_NOVICTIM);
	if (feat_victim_any) {
		bpf_for(i, 0, nr_cpus_rd) {
			struct cpu_ctx *c;

			if (i >= AEGIS_MAX_CPUS)
				break;
			c = cpu_ctx_of(i);
			if (!c)
				continue;
			if (!bpf_cpumask_test_cpu(i, p->cpus_ptr)) {
				cnt_inc(AEGIS_CNT_NV_AFFINITY);
				continue;
			}
			if (c->reserved) {
				cnt_inc(AEGIS_CNT_NV_RESERVED);
				continue;
			}
			if (c->fx_hold) {
				cnt_inc(AEGIS_CNT_FX_NOPREEMPT);
				continue;
			}
			if (grp && c->grp == grp) {
				cnt_inc(AEGIS_CNT_NV_GROUP);
				continue;
			}
			if (feat_sibling_guard && c->run_tgid == (u32)p->tgid) {
				cnt_inc(AEGIS_CNT_SIB_NOPREEMPT);
				continue;
			}
			if (c->cls == TW_CLASS_MIXED && (s32)i != skip) {
				if (__sync_val_compare_and_swap(&c->reserved, 0, 1) != 0)
					continue;
				if (c->cls == TW_CLASS_MIXED) {
					cnt_inc(AEGIS_CNT_VICTIM_ANY);
					return i;
				}
				c->reserved = 0;
				continue;
			}
			if (c->cls == TW_CLASS_UNKNOWN)
				cnt_inc(AEGIS_CNT_NV_UNKNOWN);
			else if (c->cls == TW_CLASS_CPU_BOUND)
				cnt_inc(AEGIS_CNT_NV_RACE);
			else
				cnt_inc(AEGIS_CNT_NV_LAT);
		}
	}
	return -1;
}

/* Kick an idle CPU (fully idle core first) so it serves the shared DSQs now. */
static __always_inline void kick_idle_for(struct task_struct *p)
{
	s32 cpu = scx_bpf_pick_idle_cpu(p->cpus_ptr, SCX_PICK_IDLE_CORE);

	if (cpu < 0)
		cpu = scx_bpf_pick_idle_cpu(p->cpus_ptr, 0);
	if (cpu >= 0) {
		scx_bpf_kick_cpu(cpu, SCX_KICK_IDLE);
		cnt_inc(AEGIS_CNT_IDLE_KICK);
	}
}

/* The SMT sibling of @cpu is busy (our core is shared) */
static __always_inline bool core_shared(s32 cpu)
{
	const struct cpumask *idle;
	s32 sib;
	bool shared;

	if (cpu < 0 || cpu >= AEGIS_MAX_CPUS)
		return false;
	sib = smt_sibling[cpu];
	if (sib < 0)
		return false;
	idle = scx_bpf_get_idle_cpumask();
	shared = !bpf_cpumask_test_cpu(sib, idle);
	scx_bpf_put_idle_cpumask(idle);
	return shared;
}

/* A fully idle core exists among the CPUs @p may use (review finding 4). */
static __always_inline bool idle_core_exists(struct task_struct *p)
{
	const struct cpumask *sm = scx_bpf_get_idle_smtmask();
	bool any = bpf_cpumask_intersects(sm, p->cpus_ptr);

	scx_bpf_put_idle_cpumask(sm);
	return any;
}

/*
 * Wakeup (and fork) path. scx_bpf_select_cpu_dfl() applies the kernel's default idle-CPU
 * search. If it found an idle CPU we insert the task into that CPU's local DSQ right away:
 * ops.enqueue() will then NOT be called for this wakeup. Not called at all for tasks pinned to
 * one CPU (kernel/sched/core.c:3636) nor on exec (ext.c:3496).
 */
static __always_inline void lat_timer_arm(void);

/*
 * Phase 17: when the number of busy CPUs is below pack_nr, claim an idle CPU of the pack set
 * (prev_cpu first, for its cache; then pack_order). Above that load, the default search
 * spreads as usual.
 */
/*
 * Number of busy CPUs (not in the idle mask), read at most once per select_cpu() call: *nb < 0
 * means not read yet. Phase 42: sync_affine_pick() and pack_pick() each read the idle mask on
 * every wakeup (two kfunc pairs and a weight), 78 ns per wakeup on the rpc server path.
 */
static __always_inline u32 busy_cpus(s32 *nb)
{
	if (*nb < 0) {
		const struct cpumask *idle = scx_bpf_get_idle_cpumask();
		u32 nidle = bpf_cpumask_weight(idle);

		scx_bpf_put_idle_cpumask(idle);
		/* more idle CPUs than CPUs (hotplug race): never "low load", as before */
		*nb = nr_cpus_rd >= nidle ? nr_cpus_rd - nidle : 0x7fffffff;
	}
	return *nb;
}

static __always_inline bool pack_pick(struct task_struct *p, s32 prev_cpu, s32 *out, bool force,
				      s32 *nb)
{
	u32 i;

	if (!force && busy_cpus(nb) >= pack_nr)
		return false;
	if (prev_cpu >= 0 && prev_cpu < AEGIS_MAX_CPUS && pack_member[prev_cpu] &&
	    bpf_cpumask_test_cpu(prev_cpu, p->cpus_ptr) && scx_bpf_test_and_clear_cpu_idle(prev_cpu)) {
		*out = prev_cpu;
		cnt_inc(AEGIS_CNT_PACK);
		return true;
	}
	bpf_for(i, 0, pack_nr) {
		s32 c;

		if (i >= AEGIS_MAX_CPUS)
			break;
		c = pack_order[i];
		if (c < 0 || c >= AEGIS_MAX_CPUS)
			break;
		if (bpf_cpumask_test_cpu(c, p->cpus_ptr) && scx_bpf_test_and_clear_cpu_idle(c)) {
			*out = c;
			cnt_inc(AEGIS_CNT_PACK);
			return true;
		}
	}
	return false;
}

/*
 * Phase 39 (--cache-spread, docs/phase-39.md). The 3900X has four 16 MiB L3s. Two tasks
 * walking 12 MiB each on one L3 evict each other: 17 M loads/s each, against ~80 on two L3s
 * (pinned reproducer). EEVDF keeps such pairs on one LLC at low load, and the Aegis pack set
 * (ADR 0025) fills CCX 0 first. Per task, the loader's per-CPU PMU event (generic
 * cache-misses: L2 misses on Zen, i.e. L3 traffic) gives misses per us of CPU time; above
 * cache_heavy_rate the task is "heavy". A heavy task is moved to an idle CPU of the LLC
 * running the fewest heavy tasks of other processes (threads of one process are assumed to
 * share their data, unless cache_spread_threads), only when that strictly lowers its count.
 */
struct {
	__uint(type, BPF_MAP_TYPE_PERF_EVENT_ARRAY);
	__uint(key_size, sizeof(u32));
	__uint(value_size, sizeof(u32));
	__uint(max_entries, AEGIS_MAX_CPUS);
} cs_pmu SEC(".maps");

struct cs_state {
	u64 pmu_start;		/* counter at switch-in, 0 = no sample running */
	u64 sum_start;		/* se.sum_exec_runtime at switch-in */
	u64 moved_ns;		/* last spread move */
	u32 rate;		/* EWMA of L2 misses per us, x16 */
	u8 heavy;
	u8 nsw;			/* switch-ins, for the 1-in-8 sampling */
	u16 target;		/* CPU + 1 reserved by dispatch() for the move at enqueue, 0 = none */
};

struct {
	__uint(type, BPF_MAP_TYPE_TASK_STORAGE);
	__uint(map_flags, BPF_F_NO_PREALLOC);
	__type(key, int);
	__type(value, struct cs_state);
} cs_store SEC(".maps");

static __always_inline u64 cs_read(void)
{
	struct bpf_perf_event_value v = {};

	if (bpf_perf_event_read_value(&cs_pmu, BPF_F_CURRENT_CPU, &v, sizeof(v)))
		return 0;
	return v.counter | 1;	/* never 0: 0 means "no sample" */
}

static __always_inline bool cs_heavy(struct task_struct *p)
{
	struct cs_state *s = bpf_task_storage_get(&cs_store, p, 0, 0);

	return s && s->heavy;
}

static __always_inline u32 cs_llc(s32 cpu)
{
	u32 c = (u32)cpu, i;

	asm volatile("%[c] &= %[m]" : [c] "+r"(c) : [m] "i"(AEGIS_MAX_CPUS - 1));
	i = llc_idx[c];
	return i < AEGIS_MAX_LLCS ? i : 0;
}

/*
 * CPU for heavy @p, now running on @from (CS_RUNNING) or last on it: an idle CPU of the LLC
 * with the fewest heavy tasks of other processes, strictly fewer than @from's LLC (a whole
 * idle core first, then the lowest count). With CS_CLAIM the CPU is claimed. < 0 if none:
 * -2 no heavy task of another process in @from's LLC, -3 no better LLC with an idle CPU,
 * -4 the claim lost a race.
 * A global function: verified once, apart from its callers (nested loops inlined in
 * select_cpu exceeded the verifier's budget, -E2BIG).
 */
#define CS_RUNNING	1
#define CS_CLAIM	2

__weak s32 cs_pick_cpu(struct task_struct __arg_trusted *p, s32 from, u32 flags)
{
	u32 cnt[AEGIS_MAX_LLCS] = {};
	u32 i, l, own, n = nr_llcs < AEGIS_MAX_LLCS ? nr_llcs : AEGIS_MAX_LLCS;
	u32 has_core = 0, has_cpu = 0, best = AEGIS_MAX_LLCS, bestn, tgid = p->tgid;
	const struct cpumask *idle, *smt;
	bool core = false;
	s32 out = -1, pass;

	if (n < 2 || from < 0 || from >= AEGIS_MAX_CPUS)
		return -1;
	bpf_for(i, 0, nr_cpus_rd) {
		struct cpu_ctx *c = cpu_ctx_of(i);

		if (!c || !c->heavy_tgid || ((flags & CS_RUNNING) && (s32)i == from))
			continue;
		if (!cache_spread_threads && c->heavy_tgid == tgid)
			continue;
		cnt[cs_llc(i) & (AEGIS_MAX_LLCS - 1)]++;
	}
	own = cs_llc(from) & (AEGIS_MAX_LLCS - 1);
	bestn = cnt[own];
	if (!bestn)
		return -2;
	idle = scx_bpf_get_idle_cpumask();
	smt = scx_bpf_get_idle_smtmask();
	bpf_for(i, 0, nr_cpus_rd) {
		if (!bpf_cpumask_test_cpu(i, p->cpus_ptr))
			continue;
		l = cs_llc(i) & (AEGIS_MAX_LLCS - 1);
		if (bpf_cpumask_test_cpu(i, smt))
			has_core |= 1U << l;
		if (bpf_cpumask_test_cpu(i, idle))
			has_cpu |= 1U << l;
	}
	/* lowest count wins; on a tie, an LLC with a whole idle core */
	bpf_for(l, 0, n) {
		u32 k = cnt[l & (AEGIS_MAX_LLCS - 1)];
		bool c = has_core & (1U << l);

		if (!(has_cpu & (1U << l)) || k >= cnt[own])
			continue;	/* no idle CPU, or not strictly better than where it is */
		if (best == AEGIS_MAX_LLCS || k < bestn || (k == bestn && c && !core)) {
			best = l;
			bestn = k;
			core = c;
		}
	}
	if (best < AEGIS_MAX_LLCS) {
		bpf_for(pass, 0, 2) {
			bpf_for(i, 0, nr_cpus_rd) {
				if (cs_llc(i) != best || !bpf_cpumask_test_cpu(i, p->cpus_ptr))
					continue;
				if (!bpf_cpumask_test_cpu(i, pass ? idle : smt))
					continue;
				if ((flags & CS_CLAIM) && !scx_bpf_test_and_clear_cpu_idle(i))
					continue;
				out = i;
				break;
			}
			if (out >= 0)
				break;
		}
	}
	scx_bpf_put_idle_cpumask(smt);
	scx_bpf_put_idle_cpumask(idle);
	if (out < 0)
		return best < AEGIS_MAX_LLCS ? -4 : -3;
	return out;
}

/*
 * Phase 40 (saturated --cache-spread, docs/phase-40.md). With no idle CPU, cs_pick_cpu() has
 * nothing to claim and a heavy task goes back to its own LLC's BATCH DSQ, next to the heavy
 * task it shares the L3 with: 24 hogs + 4 walkers of 12 MiB, 46 M loads/s each against 83
 * under EEVDF, which time-slices them over all CPUs. Instead, queue it on the BATCH DSQ of the
 * LLC running the fewest heavy tasks of other processes (strictly fewer than its own): it then
 * shares CPU time with that LLC's hogs, which do not care about the L3. A per-LLC reservation
 * (cs_resv_ns, one move gap) counts a task already sent there and not yet running, so two
 * heavy tasks ending their slices together do not pick the same LLC.
 * Returns the LLC index, or < 0 (same codes as cs_pick_cpu).
 */
u64 cs_resv_ns[AEGIS_MAX_LLCS];

/*
 * Per-LLC counts in a per-CPU map, not on the stack: with a stack array the verifier tracks
 * every count as a distinct state across bpf_for iterations and gives up ("The sequence of
 * 8193 jumps is too complex", -E2BIG).
 */
struct cs_scratch {
	u32 cnt[AEGIS_MAX_LLCS];
};

struct {
	__uint(type, BPF_MAP_TYPE_PERCPU_ARRAY);
	__uint(max_entries, 1);
	__type(key, u32);
	__type(value, struct cs_scratch);
} cs_scratch_map SEC(".maps");

__weak s32 cs_pick_llc(struct task_struct __arg_trusted *p, s32 from)
{
	u32 i, l, own, zero = 0, n = nr_llcs < AEGIS_MAX_LLCS ? nr_llcs : AEGIS_MAX_LLCS;
	u32 best = AEGIS_MAX_LLCS, tgid = p->tgid;
	u64 now = bpf_ktime_get_ns();
	struct cs_scratch *sc;
	u32 *cnt;

	if (n < 2 || from < 0 || from >= AEGIS_MAX_CPUS || p->nr_cpus_allowed < nr_cpus_rd)
		return -1;
	sc = bpf_map_lookup_elem(&cs_scratch_map, &zero);
	if (!sc)
		return -1;
	cnt = sc->cnt;
	bpf_for(l, 0, AEGIS_MAX_LLCS)
		cnt[l & (AEGIS_MAX_LLCS - 1)] = 0;
	bpf_for(i, 0, nr_cpus_rd) {
		struct cpu_ctx *c = cpu_ctx_of(i);

		if (!c || !c->heavy_tgid)
			continue;
		if (!cache_spread_threads && c->heavy_tgid == tgid)
			continue;
		cnt[cs_llc(i) & (AEGIS_MAX_LLCS - 1)]++;
	}
	own = cs_llc(from) & (AEGIS_MAX_LLCS - 1);
	if (!cnt[own])
		return -2;
	bpf_for(l, 0, n) {
		u32 k = l & (AEGIS_MAX_LLCS - 1);

		if (l != own && time_before(now, cs_resv_ns[k]))
			cnt[k]++;
		if (cnt[k] < cnt[own] && (best == AEGIS_MAX_LLCS || cnt[k] < cnt[best & (AEGIS_MAX_LLCS - 1)]))
			best = l;
	}
	if (best >= AEGIS_MAX_LLCS)
		return -3;
	cs_resv_ns[best & (AEGIS_MAX_LLCS - 1)] = now + cache_move_gap_ns;
	return best;
}

static __always_inline void cs_switch_in(struct task_struct *p, struct cpu_ctx *c, bool resample)
{
	struct cs_state *s;

	if (lat_class(task_cls(p))) {	/* short bursts: not worth two PMU reads per switch */
		c->heavy_tgid = 0;
		return;
	}
	s = bpf_task_storage_get(&cs_store, p, 0, BPF_LOCAL_STORAGE_GET_F_CREATE);
	if (!s)
		return;
	c->heavy_tgid = s->heavy ? (u32)p->tgid : 0;
	/*
	 * Two PMU reads on every switch cost ~0.3-0.7 us of median wakeup latency and up to
	 * +10 % of p99 (20261118T231658Z-phase06, S3). Sample one switch-in out of 8; a task that
	 * keeps its CPU is sampled at each slice re-grant instead (cs_resample).
	 */
	if (!resample && (s->nsw++ & 7))
		return;
	s->pmu_start = cs_read();
	s->sum_start = p->se.sum_exec_runtime;
}

static __always_inline void cs_switch_out(struct task_struct *p, struct cpu_ctx *c)
{
	struct cs_state *s = bpf_task_storage_get(&cs_store, p, 0, 0);
	u64 now_cnt, ran, m, r;

	if (c)
		c->heavy_tgid = 0;
	if (!s || !s->pmu_start)
		return;
	now_cnt = cs_read();
	ran = p->se.sum_exec_runtime - s->sum_start;
	m = now_cnt - s->pmu_start;
	s->pmu_start = 0;
	if (!now_cnt || ran < 50 * 1000 || ran > 10ULL * 1000 * 1000 * 1000)
		return;
	r = m * 16000 / ran;	/* misses per us, x16 */
	if (r > 1U << 20)
		r = 1U << 20;
	s->rate = (3 * s->rate + (u32)r) / 4;
	if (!s->heavy && s->rate >= cache_heavy_rate * 16) {
		s->heavy = 1;
		cnt_inc(AEGIS_CNT_CACHE_HEAVY);
	} else if (s->heavy && s->rate < cache_heavy_rate * 8) {
		s->heavy = 0;
	}
}

/* slice re-granted without a switch (keep_prev, fair_keep): close the sample, open the next */
static __always_inline void cs_resample(struct task_struct *p, s32 cpu)
{
	struct cpu_ctx *c = cpu_ctx_of(cpu);

	if (!c)
		return;
	cs_switch_out(p, c);
	cs_switch_in(p, c, true);
}

/*
 * Phase 22: scx_bpf_dsq_insert_vtime() stores the ordering key in p->scx.dsq_vtime, which is
 * also the task's fair vtime. With --las the LAT key lives in another domain (time); keep the
 * fair vtime aside and put it back once the task is out of the DSQ (running, or re-enqueue).
 */
static __always_inline void las_restore(struct task_struct *p)
{
	struct tw_state *st;

	if (!feat_las)
		return;
	st = bpf_task_storage_get(&tw_store, p, 0, 0);
	if (st && st->las_saved) {
		p->scx.dsq_vtime = st->las_fair_vt;
		st->las_saved = 0;
	}
}

/*
 * Phase 23 (CoDel, Nichols & Jacobson 2012): what matters is not how long the LAT queue is but
 * whether it ever empties. Each CPU keeps the minimum wait (runnable -> running) of the
 * latency-class tasks it started during a window of codel_interval_ns; a minimum above
 * codel_target_ns means a standing queue. Called from running() before tw_on_switch_in()
 * consumes t_runnable. The verdict is global (last window to close wins: CPUs see the same
 * LAT queue).
 */
static __always_inline void codel_sample(struct task_struct *p, struct run_rec *r)
{
	struct tw_state *st = bpf_task_storage_get(&tw_store, p, 0, 0);
	u64 now = bpf_ktime_get_ns(), w;

	if (!st || !st->t_runnable || !lat_class(st->cls))
		return;
	w = now - st->t_runnable;
	if (!r->codel_min || w < r->codel_min)
		r->codel_min = w | 1;
	if (now - r->codel_win < codel_interval_ns)
		return;
	codel_on = r->codel_min > codel_target_ns;
	cnt_inc(codel_on ? AEGIS_CNT_CODEL_ON : AEGIS_CNT_CODEL_OFF);
	if (realloc_max) {
		u32 g = realloc_grant;

		if (codel_on && g < realloc_max) {
			realloc_grant = g + 1;
			cnt_inc(AEGIS_CNT_REALLOC_UP);
		} else if (r->codel_min < codel_target_ns / 4 && g > 0) {
			realloc_grant = g - 1;
			cnt_inc(AEGIS_CNT_REALLOC_DOWN);
		}
	}
	r->codel_min = 0;
	r->codel_win = now;
}

/* Phase 21: EWMA (1/8) of "the waker blocked within sync_learn_ns of its sync wakeup". */
static __always_inline void sync_learn_update(struct tw_state *ws, bool hit)
{
	s32 sc = ws->sync_score;

	sc += ((hit ? 1024 : 0) - sc) / 8;
	ws->sync_score = sc;
	if (ws->sync_n < 0xffff)
		ws->sync_n++;
	ws->sync_stamp = 0;
	cnt_inc(hit ? AEGIS_CNT_SYNC_HIT : AEGIS_CNT_SYNC_MISS);
}

/*
 * Phase 25: a latency-class wakeup goes to an idle preferred core (highest CPPC boost rank,
 * amd-pstate preferred cores): its idle prev_cpu if preferred, else the best-ranked preferred
 * CPU whose whole core is idle, else the best-ranked idle preferred CPU.
 */
static __always_inline bool prefcore_pick(struct task_struct *p, s32 prev_cpu, s32 *out)
{
	const struct cpumask *smt;
	s32 c, found = -1;
	u32 i;

	if (prev_cpu >= 0 && prev_cpu < AEGIS_MAX_CPUS && prefcore_member[prev_cpu] &&
	    bpf_cpumask_test_cpu(prev_cpu, p->cpus_ptr) && scx_bpf_test_and_clear_cpu_idle(prev_cpu)) {
		*out = prev_cpu;
		return true;
	}
	smt = scx_bpf_get_idle_smtmask();
	bpf_for(i, 0, prefcore_nr) {
		if (i >= AEGIS_MAX_CPUS)
			break;
		c = prefcore_order[i];
		if (c < 0 || c >= AEGIS_MAX_CPUS)
			break;
		if (bpf_cpumask_test_cpu(c, smt) && bpf_cpumask_test_cpu(c, p->cpus_ptr) &&
		    scx_bpf_test_and_clear_cpu_idle(c)) {
			found = c;
			break;
		}
	}
	scx_bpf_put_idle_cpumask(smt);
	if (found < 0) {
		bpf_for(i, 0, prefcore_nr) {
			if (i >= AEGIS_MAX_CPUS)
				break;
			c = prefcore_order[i];
			if (c < 0 || c >= AEGIS_MAX_CPUS)
				break;
			if (bpf_cpumask_test_cpu(c, p->cpus_ptr) && scx_bpf_test_and_clear_cpu_idle(c)) {
				found = c;
				break;
			}
		}
	}
	if (found < 0)
		return false;
	*out = found;
	return true;
}

/*
 * Phase 31 (--vclock-queued): a task inserted straight into a local DSQ (idle CPU, per-CPU
 * kthread, loader) skipped the vtime order; its run must not drag vtime_now forward (C1d in
 * switch-all: other tasks' direct inserts advanced the clock, nice 19 got 2.8-4.9 %).
 */
static __always_inline void vclock_mark_direct(struct task_struct *p)
{
	struct tw_state *vs;

	if (!feat_vclock_fresh || !feat_vclock_queued)
		return;
	vs = bpf_task_storage_get(&tw_store, p, 0, 0);
	if (vs)
		vs->vt_resume = 2;
}

/* Phase 33: see feat_sync_affine. True with *out set to an idle CPU we claimed. */
static __always_inline bool sync_affine_pick(struct task_struct *p, s32 prev_cpu, s32 *out,
					     s32 *nb)
{
	s32 me = bpf_get_smp_processor_id();
	struct task_struct *cur;
	bool idle = false;
	s32 c;

	/* load first: under load (the common case on a busy server) nothing else is read */
	if (me == prev_cpu || busy_cpus(nb) >= sync_affine_busy)
		return false;
	/* waker must be one of ours (not an interrupt landing on a fair task) */
	cur = bpf_get_current_task_btf();
	if (!bpf_task_storage_get(&tw_store, cur, 0, 0))
		return false;
	if (!llc_differs(me, prev_cpu)) {
		if (bpf_cpumask_test_cpu(prev_cpu, p->cpus_ptr) &&
		    scx_bpf_test_and_clear_cpu_idle(prev_cpu)) {
			*out = prev_cpu;
			return true;
		}
	}
	/* no SYNC flag: the default search must not hand back the (busy) waker CPU */
	c = scx_bpf_select_cpu_dfl(p, me, 0, &idle);
	if (!idle || llc_differs(me, c))
		return false;
	*out = c;
	return true;
}

s32 BPF_STRUCT_OPS(aegis_select_cpu, struct task_struct *p, s32 prev_cpu, u64 wake_flags)
{
	bool is_idle = false;
	const bool wake_sync = wake_flags & SCX_WAKE_SYNC;	/* before any --sync-* stripping */
	s32 cpu, nb = -1;	/* nb: busy CPUs, see busy_cpus() */

	cnt_inc(AEGIS_CNT_SELECT_CPU);
	if (feat_victim_not_waker) {
		struct tw_state *ws = bpf_task_storage_get(&tw_store, p, 0, 0);

		if (ws)
			ws->wake_sync = wake_sync;
	}
	/*
	 * Phase 07 (ADR 0012, branch 1): under saturation the default idle search scans for
	 * nothing (measured ~750 ns per call with bpf_stats). If no CPU is idle at all, keep
	 * prev_cpu; enqueue() then preempts or queues as usual.
	 */
	if (adaptive() && feat_fast_select) {
		const struct cpumask *idle = scx_bpf_get_idle_cpumask();
		u32 nidle = bpf_cpumask_weight(idle);

		scx_bpf_put_idle_cpumask(idle);
		nb = nr_cpus_rd >= nidle ? nr_cpus_rd - nidle : 0x7fffffff;
		if (!nidle) {
			/*
			 * Phase 31 (--wake-llc): prev_cpu is wherever the wakee last ran; with the
			 * whole machine busy, a waker on another LLC (CCX) then wakes it remotely
			 * (queued-wakeup IPI) and the pair keeps exchanging data across CCXs
			 * (hackbench: ~6 M call IPIs per run vs ~1 M under EEVDF, +14 % time).
			 * Like EEVDF's wake_affine, follow the waker: its CPU, when that is in
			 * another LLC and the waker is one of ours (not an interrupt over a fair task).
			 * wake_llc_mode bit 0 (default): sync wakeups only. Without it a thread pool
			 * woken by one thread (futex, not sync) piles into its CCX: R7 encoder 12.6
			 * -> 23.8 s. Bit 1, a queue-length check, halves the hackbench gain.
			 */
			if (feat_sync_local && wake_sync && (wake_flags & SCX_WAKE_TTWU)) {
				s32 me = bpf_get_smp_processor_id();
				struct task_struct *cur = bpf_get_current_task_btf();
				struct tw_state *ws = bpf_task_storage_get(&tw_store, cur, 0, 0);

				if (ws) {
					if (ws->sync_stamp)	/* woke again without blocking */
						sync_learn_update(ws, false);
					ws->sync_stamp = bpf_ktime_get_ns() | 1;
					struct cpu_ctx *mc = cpu_ctx_of(me);
					bool waiting = scx_bpf_dsq_nr_queued(lat_dsq_of(me)) ||
						       scx_bpf_dsq_nr_queued(batch_dsq_of(me));
					bool ok = mc && ws->sync_n >= 4 && ws->sync_score >= 768 &&
						  bpf_cpumask_test_cpu(me, p->cpus_ptr);

					/*
					 * The local DSQ is served before the shared ones: a pair bouncing
					 * on it would starve them (first trial: watchdog stall, 7 s). After
					 * sync_local_burst local inserts in a row while a shared DSQ waits,
					 * the next one goes through enqueue() and the shared queue order.
					 */
					if (ok && waiting && mc->sync_streak >= sync_local_burst) {
						mc->sync_streak = 0;
						ok = false;
						cnt_inc(AEGIS_CNT_SYNC_LOCAL_YIELD);
					}
					if (ok) {
						mc->sync_streak = waiting ? mc->sync_streak + 1 : 0;
						cnt_inc(AEGIS_CNT_SYNC_LOCAL);
						vclock_mark_direct(p);
						migration_mark(p, MIG_PATH_DIRECT);
						scx_bpf_dsq_insert(p, SCX_DSQ_LOCAL,
								   task_slice(p, task_cls(p)), IMMED_F);
						return me;
					}
				}
			}
			if (feat_wake_llc && (wake_flags & SCX_WAKE_TTWU) &&
			    (!(wake_llc_mode & 1) || (wake_flags & SCX_WAKE_SYNC)) &&
			    (!(wake_llc_mode & 4) || !lat_class(task_cls(p))) &&
			    (!(wake_llc_mode & 8) || task_cls(p) == TW_CLASS_CPU_BOUND)) {
				s32 me = bpf_get_smp_processor_id();
				struct task_struct *cur = bpf_get_current_task_btf();

				if (me != prev_cpu && llc_differs(me, prev_cpu) &&
				    bpf_cpumask_test_cpu(me, p->cpus_ptr) &&
				    bpf_task_storage_get(&tw_store, cur, 0, 0) &&
				    (!(wake_llc_mode & 2) ||
				     scx_bpf_dsq_nr_queued(llc_batch_dsq(me)) <=
				     scx_bpf_dsq_nr_queued(llc_batch_dsq(prev_cpu)))) {
					cnt_inc(AEGIS_CNT_WAKE_LLC);
					return me;
				}
			}
			return prev_cpu;
		}
	}
	/*
	 * Phase 13e: on a sync wakeup, scx_select_cpu_dfl() may return the waker's CPU as "idle"
	 * while the waker is still running (ext/idle.c, wake-affine: waker local DSQ empty and
	 * some CPU idle somewhere). We then insert the wakee into that local DSQ. If the waker
	 * does not block right away (a cpu_bound server answering over a socket), the wakee waits
	 * for the waker's whole slice: R8 clients waited 20.99 ms (= slice_batch + 1 tick).
	 * Keep the hint only when the waker is one of our latency-class tasks (likely to sleep).
	 */
	if ((feat_sync_guard || feat_sync_strip || feat_sync_learn) && (wake_flags & SCX_WAKE_SYNC)) {
		struct task_struct *cur = bpf_get_current_task_btf();
		bool keep = lat_class(task_cls(cur));

		/*
		 * Phase 21: learn per waker whether it blocks within sync_learn_ns of its sync
		 * wakeups (direct process switch, L4/Binder): resolved in stopping(). Until 4
		 * samples, or for a waker without state (not on sched_ext), the guard rule applies.
		 */
		if (feat_sync_learn) {
			struct tw_state *ws = bpf_task_storage_get(&tw_store, cur, 0, 0);

			if (ws) {
				if (ws->sync_stamp)	/* woke again without blocking: a miss */
					sync_learn_update(ws, false);
				ws->sync_stamp = bpf_ktime_get_ns() | 1;
				if (ws->sync_n >= 4) {
					keep = ws->sync_score >= 768;
					if (keep)
						cnt_inc(AEGIS_CNT_SYNC_HONOUR);
				}
			}
		}
		/* Phase 20: --sync-strip is scx_flash's rule (never trust the hint), for A/B */
		if (feat_sync_strip || !keep) {
			wake_flags &= ~SCX_WAKE_SYNC;
			cnt_inc(AEGIS_CNT_SYNC_GUARD);
		}
	}
	/*
	 * Phase 13f: scx_select_cpu_dfl() prefers any fully idle core (LLC, node, then anywhere)
	 * over an idle prev_cpu whose SMT sibling is busy (ext/idle.c:560-625). With half the
	 * machine idle, request/response tasks then hop cores on most wakeups (R9: 53 % of
	 * client wakeups migrated vs 12 % under EEVDF) and pay a cold cache and an idle exit.
	 * Phase 17: --pack (low load) is tried first; it also prefers prev_cpu inside the set.
	 */
	u32 role = AEGIS_ROLE_NONE;

	/*
	 * Phase 27 (QoS, Apple-style): with --roles, background work is confined (placement
	 * only, at any load) to the pack set, and audio/render/fg to the preferred cores.
	 */
	if (feat_qos) {
		struct tw_state *qs = bpf_task_storage_get(&tw_store, p, 0, 0);

		if (qs)
			role = task_role(p, qs);
	}
	if (feat_cache_spread && cs_heavy(p) && (cpu = cs_pick_cpu(p, prev_cpu, CS_CLAIM)) >= 0) {
		/* Phase 39: a heavy task waking where other processes' heavy tasks run */
		struct cs_state *ms = bpf_task_storage_get(&cs_store, p, 0, 0);

		if (ms)
			ms->moved_ns = bpf_ktime_get_ns();
		is_idle = true;
		cnt_inc(AEGIS_CNT_CACHE_SPREAD_WAKE);
	} else if (role == AEGIS_ROLE_BG && pack_nr && pack_pick(p, prev_cpu, &cpu, true, &nb)) {
		is_idle = true;
		cnt_inc(AEGIS_CNT_QOS_BG);
	} else if (role != AEGIS_ROLE_NONE && role != AEGIS_ROLE_BG && prefcore_nr &&
		   prefcore_pick(p, prev_cpu, &cpu)) {
		is_idle = true;
		cnt_inc(AEGIS_CNT_QOS_FG);
	} else if (feat_sync_affine && wake_sync && sync_affine_pick(p, prev_cpu, &cpu, &nb)) {
		is_idle = true;
		cnt_inc(AEGIS_CNT_SYNC_AFFINE);
	} else if (pack_nr && !(pack_skip_sync && wake_sync) &&
		   pack_pick(p, prev_cpu, &cpu, false, &nb)) {
		is_idle = true;
	} else if (prefcore_nr && lat_class(task_cls(p)) && prefcore_pick(p, prev_cpu, &cpu)) {
		is_idle = true;
		cnt_inc(AEGIS_CNT_PREFCORE);
	} else if (feat_prev_idle && bpf_cpumask_test_cpu(prev_cpu, p->cpus_ptr) &&
		   scx_bpf_test_and_clear_cpu_idle(prev_cpu)) {
		cpu = prev_cpu;
		is_idle = true;
		cnt_inc(AEGIS_CNT_PREV_IDLE);
	} else {
		cpu = scx_bpf_select_cpu_dfl(p, prev_cpu, wake_flags, &is_idle);
	}
	if (is_idle && feat_cg_max) {
		u64 rel;

		if (cg_bw_over(p, 0, &rel))
			is_idle = false;	/* enqueue() parks it */
	}
	if (is_idle) {
		cnt_inc(AEGIS_CNT_DIRECT_LOCAL);
		vclock_mark_direct(p);
		if (feat_local_timer)
			lat_timer_arm();
		migration_mark(p, MIG_PATH_DIRECT);
		scx_bpf_dsq_insert(p, SCX_DSQ_LOCAL, task_slice(p, task_cls(p)), IMMED_F);
	}
	return cpu;
}

static __always_inline void lat_timer_arm(void);

/*
 * Task is runnable and was not dispatched directly: shared DSQ, FIFO or ordered by vtime.
 * A sleeper may not bank more than one slice of credit, or a task that slept for minutes would
 * monopolize CPUs on wakeup.
 */
static __always_inline void enqueue_adaptive(struct task_struct *p, u64 enq_flags)
{
	u32 c;
	u64 slice, vtime, dsq;
	s32 v, cpu = scx_bpf_task_cpu(p);

	las_restore(p);
	if (feat_vclock_fresh) {
		struct tw_state *vs = bpf_task_storage_get(&tw_store, p, 0, 0);

		if (vs)
			vs->vt_resume = 0;
	}
	c = task_cls(p);
	slice = task_slice(p, c);
	vtime = p->scx.dsq_vtime;
	/* Phase 39: the move dispatch() reserved (ENQ_LAST, or a fair task came first: flags 0) */
	if (feat_cache_spread && !(enq_flags & SCX_ENQ_WAKEUP)) {
		struct cs_state *ms = bpf_task_storage_get(&cs_store, p, 0, 0);

		if (ms && ms->target) {
			s32 t = ms->target - 1;
			struct cpu_ctx *tc = cpu_ctx_of(t);

			ms->target = 0;
			if (bpf_cpumask_test_cpu(t, p->cpus_ptr) && scx_bpf_test_and_clear_cpu_idle(t)) {
				ms->moved_ns = bpf_ktime_get_ns();
				migration_mark(p, MIG_PATH_SMT);
				scx_bpf_dsq_insert(p, SCX_DSQ_LOCAL_ON | t, slice, enq_flags);
				scx_bpf_kick_cpu(t, SCX_KICK_IDLE);
				cnt_inc(AEGIS_CNT_CACHE_SPREAD_MOVE);
				return;
			}
			if (tc && tc->heavy_tgid == (u32)p->tgid)
				tc->heavy_tgid = 0;	/* drop the reservation */
			cnt_inc(AEGIS_CNT_CACHE_MISS_RACE);
		}
	}
	/*
	 * Phase 23: while the LAT queue has a standing backlog, only light tasks (CPU share up to
	 * codel_ecpu_pm) keep the latency class: the others queue in BATCH with their own slice,
	 * neither preempting nor jumping ahead of a probe-like sleeper.
	 */
	if (feat_codel && codel_on && lat_class(c)) {
		struct tw_state *cs = bpf_task_storage_get(&tw_store, p, 0, 0);

		if (cs && cs->cls_init && cs->e_cpu > codel_ecpu_pm) {
			c = TW_CLASS_MIXED;
			cnt_inc(AEGIS_CNT_CODEL_DEMOTE);
		}
	}

	if (lat_cpu_pm && lat_class(c)) {
		struct tw_state *ks = bpf_task_storage_get(&tw_store, p, 0, 0);

		/*
		 * While the gate is on, the threshold drops to 3/4 of the cap: a capped task waits
		 * more, its e_cpu falls under the cap and it regained the class (F4c 10-32%).
		 */
		bool hot = lat_gate_pm && READ_ONCE(lat_hot);
		u32 thr = hot ? lat_cpu_pm * 3 / 4 : lat_cpu_pm;

		if (ks && ks->cls_init && ks->e_cpu > thr && (!lat_gate_pm || hot)) {
			c = TW_CLASS_MIXED;
			cnt_inc(AEGIS_CNT_LAT_CAP);
		}
	}

	if (unknown_batch_ns && c == TW_CLASS_UNKNOWN) {
		struct tw_state *us = bpf_task_storage_get(&tw_store, p, 0, 0);

		if (us && us->burst_acc >= unknown_batch_ns && (!unk_churn_pm || READ_ONCE(unk_hot))) {
			c = TW_CLASS_MIXED;
			cnt_inc(AEGIS_CNT_UNKNOWN_BATCH);
		}
	}

	/*
	 * Phase 20 (switch-all): a waking kernel thread bound to one CPU (kworker, ksoftirqd,
	 * per-CPU jbd2 helpers) cannot go anywhere else; behind a cpu_bound task holding a 20 ms
	 * slice it delays whoever waits on it (SQLite commits: p50 1.1 -> 2.0 ms, R6). Insert it
	 * at the head of its CPU's local DSQ and preempt (scx_bpfland local_kthreads, without
	 * the preemption). Kernel threads only exist on sched_ext in switch-all mode.
	 */
	if (feat_kthread_boost && (enq_flags & SCX_ENQ_WAKEUP) && (p->flags & PF_KTHREAD) &&
	    p->nr_cpus_allowed == 1) {
		scx_bpf_dsq_insert(p, SCX_DSQ_LOCAL, slice, enq_flags | SCX_ENQ_PREEMPT);
		vclock_mark_direct(p);
		cnt_inc(AEGIS_CNT_KTHREAD_BOOST);
		return;
	}
	/*
	 * Phase 30 (switch-all): the loader is itself a SCHED_EXT task. Its periodic /proc scan
	 * (a few ms of CPU per second) competed with hundreds of chatty tasks and took up to 1.3 s,
	 * delaying the auto-bg label. Its threads go to the head of their CPU's local DSQ (no
	 * preemption). Opt-in: the scan drops to ~0.13 s, but the hackbench probe p99.9 rises
	 * ~30 % (a preempting variant did the same), so the slow scan is the cheaper side
	 * (docs/phase-30.md 6c). In partial mode the loader is not on sched_ext: never fires.
	 */
	if (feat_self_boost && loader_tgid && p->tgid == loader_tgid) {
		scx_bpf_dsq_insert(p, SCX_DSQ_LOCAL, slice, enq_flags | SCX_ENQ_HEAD);
		cnt_inc(AEGIS_CNT_SELF_BOOST);
		return;
	}
	if (enq_flags & SCX_ENQ_LAST) {
		/*
		 * Only when dispatch declined to re-grant the slice: our core is shared and a fully
		 * idle core exists (feat_smt). Always followed by an explicit kick (lesson R1: an
		 * ENQ_LAST insert alone leaves the task on a CPU that is going idle).
		 */
		s32 t;

		/* Phase 39: dispatch() left the slice expired to move a heavy task (cs_want_move) */
		t = feat_cache_spread && cs_heavy(p) ? cs_pick_cpu(p, cpu, CS_CLAIM) : -1;
		if (t < -1)
			cnt_inc(AEGIS_CNT_CACHE_MISS_NONE - 2 - t);	/* -2, -3, -4 */
		if (t >= 0) {
			struct cs_state *ms = bpf_task_storage_get(&cs_store, p, 0, 0);

			if (ms)
				ms->moved_ns = bpf_ktime_get_ns();
			migration_mark(p, MIG_PATH_SMT);
			scx_bpf_dsq_insert(p, SCX_DSQ_LOCAL_ON | t, slice, enq_flags);
			scx_bpf_kick_cpu(t, SCX_KICK_IDLE);
			cnt_inc(AEGIS_CNT_CACHE_SPREAD_MOVE);
			return;
		}
		t = scx_bpf_pick_idle_cpu(p->cpus_ptr, SCX_PICK_IDLE_CORE);
		if (t >= 0) {
			migration_mark(p, MIG_PATH_SMT);
			scx_bpf_dsq_insert(p, SCX_DSQ_LOCAL_ON | t, slice, enq_flags);
			scx_bpf_kick_cpu(t, SCX_KICK_IDLE);
			cnt_inc(AEGIS_CNT_SMT_MIGRATE);
		} else {
			scx_bpf_dsq_insert(p, SCX_DSQ_LOCAL, slice, enq_flags);
			scx_bpf_kick_cpu(cpu, SCX_KICK_IDLE);
			cnt_inc(AEGIS_CNT_ENQ_LAST_LOCAL);
		}
		return;
	}
	/*
	 * feat_victim_local: the cpu_bound task we just preempted (stopping() saw a reservation
	 * on this CPU) comes back here with enq_flags 0 (put_prev_task_scx -> do_enqueue_task,
	 * ext.c:3174), on its own CPU's rq. Queue it behind the waking task in this CPU's local
	 * DSQ instead of the shared BATCH DSQ, so it resumes where its cache is (EEVDF keeps a
	 * preempted task on its rq).
	 */
	if (feat_victim_local && !(enq_flags & (SCX_ENQ_WAKEUP | SCX_ENQ_REENQ))) {
		struct cpu_ctx *cc = cpu_ctx_of(bpf_get_smp_processor_id());
		bool mine = cc && cc->victim_pid == p->pid;

		if (mine)
			cc->victim_pid = 0;

		/*
		 * Phase 18 (docs/phase-18.md): a victim re-queued locally gets a fresh slice; when
		 * every CPU is preempted more often than once per slice, local DSQs never drain,
		 * dispatch() is barely called and the shared DSQs starve (watchdog stall, 6
		 * ejections in 4-vCPU VMs). With feat_victim_drain, the victim goes to the shared
		 * DSQs only when this CPU has not called dispatch() for VICTIM_DRAIN_GAP_NS and a
		 * shared DSQ it serves is not empty: that is the stall signature, and it never holds
		 * under hackbench (dispatch() every ~100 us). Earlier criteria multiplied
		 * preemptions (each drained victim is picked elsewhere and preempted again):
		 * "shared DSQ non-empty" made hackbench 10x slower (20261115T123506Z-phase09),
		 * "4 local re-queues without dispatch()" 4x (20261115T140653Z-quick, 31 M
		 * preemptions vs 0.9 M). A 10 ms gap still fired under 2N hogs (CPUs run 20 ms
		 * slices without dispatch(): probe p99 +18 %, 20261115T141428Z-quick); 100 ms is
		 * five slices and still far below the seconds a stall takes to build.
		 */
		if (mine && p->pid && bpf_get_smp_processor_id() == cpu) {
			u32 now_us = (u32)(bpf_ktime_get_ns() >> 10);
			bool keep = !feat_victim_drain ||
				    now_us - cc->disp_stamp < (u32)(VICTIM_DRAIN_GAP_NS >> 10) ||
				    (!scx_bpf_dsq_nr_queued(batch_dsq_of(cpu)) &&
				     !scx_bpf_dsq_nr_queued(lat_dsq_of(cpu)));

			/*
			 * Phase 31: the victim restarts here with a fresh slice, outside the vtime
			 * order. Only when it is within one slice of the BATCH head: otherwise a
			 * nice-19 hog preempted by a waking system task got 20 ms for free each time
			 * (C1d switch-all: nice 19 at ~3 %, 18 % without --kthread-boost; partial
			 * mode has no such preemptions and stays at ~1 %).
			 */
			if (keep) {
				struct task_struct *h;

				bpf_for_each(scx_dsq, h, batch_dsq_of(cpu), 0) {
					if (time_after(p->scx.dsq_vtime, h->scx.dsq_vtime + eff_slice()))
						keep = false;
					break;
				}
				if (!keep)
					cnt_inc(AEGIS_CNT_VICTIM_BEHIND);
			}
			/*
			 * Phase 36 (--victim-lat-yield): the local DSQ is served before the shared
			 * ones, so a victim kept here runs again before a LAT task that could not
			 * find a victim and waits in the LAT DSQ (it then needs the 250 us timer:
			 * the ~266 us interactive p99). Only the LAT DSQ counts: "any shared DSQ"
			 * made hackbench 10x slower in Phase 18.
			 */
			if (keep && feat_victim_lat_yield && scx_bpf_dsq_nr_queued(lat_dsq_of(cpu))) {
				keep = false;
				cnt_inc(AEGIS_CNT_VICTIM_LATY);
			}
			if (keep) {
				migration_mark(p, MIG_PATH_VICTIM);
				scx_bpf_dsq_insert(p, SCX_DSQ_LOCAL, slice, enq_flags);
				cnt_inc(AEGIS_CNT_VICTIM_LOCAL);
				return;
			}
			cnt_inc(AEGIS_CNT_VICTIM_DRAIN);
		}
	}
	bool mixed_ok = false;

	if (feat_preempt_mixed && c == TW_CLASS_MIXED && (enq_flags & SCX_ENQ_WAKEUP)) {
		struct tw_state *ms = bpf_task_storage_get(&tw_store, p, 0, 0);

		mixed_ok = ms && ms->cls_init && ms->e_cpu <= preempt_mixed_pm;
	}
	if (feat_preempt &&
	    (lat_class(c) || (feat_preempt_unknown && c == TW_CLASS_UNKNOWN) || mixed_ok) &&
	    (enq_flags & SCX_ENQ_WAKEUP)) {
		if (c == TW_CLASS_UNKNOWN)
			cnt_inc(AEGIS_CNT_PREEMPT_UNKNOWN);
		if (mixed_ok)
			cnt_inc(AEGIS_CNT_PREEMPT_MIXED);
		v = find_victim(p, cpu);
		if (v >= 0) {
			migration_mark(p, MIG_PATH_PREEMPT);
			scx_bpf_dsq_insert(p, SCX_DSQ_LOCAL_ON | v, slice, enq_flags | SCX_ENQ_PREEMPT | IMMED_F);
			/* the kick runs from irq_work after the deferred remote insert (ext.c) */
			if (v != cpu && remote_preempt_flag_lost())
				scx_bpf_kick_cpu(v, SCX_KICK_PREEMPT);
			cnt_inc(AEGIS_CNT_PREEMPT_WAKE);
			return;
		}
	}
	if (!feat_dsqs || lat_class(c) || c == TW_CLASS_UNKNOWN) {
		s32 home = cpu;

		if (llc_lat && !bpf_cpumask_test_cpu(cpu, p->cpus_ptr))
			home = bpf_cpumask_first(p->cpus_ptr);
		dsq = lat_dsq_of(home);
	} else if (llc_batch) {
		/*
		 * Phase 12 B: the LLC of the task's CPU (the rq it is enqueued on, normally its
		 * previous CPU). If that CPU is not in its affinity (should not happen outside races
		 * with set_cpus_allowed), use the LLC of its first allowed CPU so that CPUs able to
		 * run it serve that DSQ first.
		 */
		s32 home = cpu;

		if (!bpf_cpumask_test_cpu(cpu, p->cpus_ptr))
			home = bpf_cpumask_first(p->cpus_ptr);
		dsq = llc_batch_dsq(home);
		if (feat_cache_spread && cs_queue && cs_heavy(p)) {
			struct cs_state *qs = bpf_task_storage_get(&cs_store, p, 0, 0);
			s32 l;

			if (qs && bpf_ktime_get_ns() - qs->moved_ns >= cache_move_gap_ns &&
			    (l = cs_pick_llc(p, home)) >= 0) {
				dsq = BATCH_LLC_BASE + l;
				qs->moved_ns = bpf_ktime_get_ns();
				cnt_inc(AEGIS_CNT_CACHE_SPREAD_QUEUE);
			}
		}
	} else {
		dsq = BATCH_DSQ;
	}
	cnt_inc(is_lat_dsq(dsq) ? AEGIS_CNT_ENQ_LAT : AEGIS_CNT_ENQ_BATCH);
	/* sleep credit bounded by one default slice for every class (review finding 7) */
	bool clamped = time_before(vtime, vtime_now - eff_slice());
	if (time_before(vtime, vtime_now - eff_slice()))
		vtime = vtime_now - eff_slice();
	/*
	 * Phase 09 (hackbench + probe, measured with a DSQ walk): 90 % of probe inserts landed at
	 * the head of LAT, 9 % behind >= 400 tasks (the 15 ms tail). vtime_now is a max and jumps
	 * when a task with a large key starts; a sleeper clamped right after lands behind the whole
	 * queue. A task that slept long enough to be clamped is capped at the current head key.
	 * Unbounded, this starved hackbench tasks until the sched_ext watchdog ejected the
	 * scheduler (SCX_EXIT_ERROR_STALL, a task not run for 6.8 s): only LIGHT sleepers jump,
	 * those whose cpu share of their own time (classifier e_cpu) is <= tun.clamp_head_pm permille,
	 * so the jumping load is bounded by their own small CPU use.
	 */
	u32 chpm = tun.clamp_head_pm;
	struct tw_state *chs = chpm ? bpf_task_storage_get(&tw_store, p, 0, 0) : NULL;

	if (chs && chs->cls_init && chs->e_cpu <= chpm && clamped && !(feat_las && dsq == LAT_DSQ)) {
		struct task_struct *q;

		bpf_for_each(scx_dsq, q, dsq, 0) {
			if (time_before(q->scx.dsq_vtime, vtime))
				vtime = q->scx.dsq_vtime;
			break;
		}
	}
	/*
	 * --cp-loan: a recent waker of latency work, preempted or expired: head of BATCH, short slice.
	 * --futex-boost: same for a mutex holder some waiter of its process is blocked on.
	 */
	if ((feat_cp_loan || feat_futex_boost) && !is_lat_dsq(dsq) && !(enq_flags & SCX_ENQ_WAKEUP)) {
		struct tw_state *ks = bpf_task_storage_get(&tw_store, p, 0, 0);
		u64 kn = bpf_ktime_get_ns();
		bool fx = feat_futex_boost && (fx_mode & 4) && ks && ks->fx_boost_ns &&
			  kn - ks->fx_boost_ns < fx_win_ns;

		if (fx || (feat_cp_loan && ks && ks->cp_wl_ns && kn - ks->cp_wl_ns < cp_loan_win_ns)) {
			struct task_struct *q;

			bpf_for_each(scx_dsq, q, dsq, 0) {
				if (time_before(q->scx.dsq_vtime, vtime))
					vtime = q->scx.dsq_vtime;
				break;
			}
			slice = cp_loan_slice_ns;
			cnt_inc(fx ? AEGIS_CNT_FX_REQ : AEGIS_CNT_CP_LOAN);
			/* at most once per cp_loan_kick_ns: take a CPU from a cpu_bound task now */
			if (bpf_ktime_get_ns() - ks->cp_kick_ns >= cp_loan_kick_ns) {
				v = find_victim(p, cpu);
				if (v >= 0) {
					ks->cp_kick_ns = bpf_ktime_get_ns();
					scx_bpf_task_set_dsq_vtime(p, vtime);
					migration_mark(p, MIG_PATH_PREEMPT);
					scx_bpf_dsq_insert(p, SCX_DSQ_LOCAL_ON | v, slice,
							   enq_flags | SCX_ENQ_PREEMPT | IMMED_F);
					if (v != cpu && remote_preempt_flag_lost())
						scx_bpf_kick_cpu(v, SCX_KICK_PREEMPT);
					cnt_inc(AEGIS_CNT_CP_LOAN_KICK);
					return;
				}
			}
		}
	}
	if (local_dispatch || local_dispatch_batch) {
		struct tw_state *st = bpf_task_storage_get(&tw_store, p, 0, 0);

		if (st)
			st->queue_enter_ns = bpf_ktime_get_ns();
	}
	/*
	 * Phase 22 (--las, least attained service): LAT is served by wait time plus a penalty for
	 * the CPU time the task already received since its wakeup (bounded by las_cap_ns, so the
	 * key keeps growing with real time and nothing starves). A fresh wakeup is FIFO; a task
	 * preempted or expired mid-burst goes behind fresher ones.
	 */
	if (feat_las && dsq == LAT_DSQ) {
		struct tw_state *ls = bpf_task_storage_get(&tw_store, p, 0, 0);

		if (ls) {
			u64 att = ls->burst_acc < las_cap_ns ? ls->burst_acc : las_cap_ns;

			ls->las_fair_vt = vtime;
			ls->las_saved = 1;
			vtime = bpf_ktime_get_ns() + las_w * att;
			/*
			 * v2: attained service over the classifier window too (e_cpu, permille of
			 * the task's time spent on CPU): a light sleeper (probe) goes ahead of
			 * wakers that run most of their time (hackbench), as clamp-head did.
			 */
			if (las_pm_ns && ls->cls_init)
				vtime += ls->e_cpu * las_pm_ns;
			/*
			 * v3 (--las-head): a light task (CPU share <= clamp_head_pm) goes to the head
			 * of LAT, as clamp-head does in the vtime domain.
			 */
			if (las_head && chpm && ls->cls_init && ls->e_cpu <= chpm) {
				struct task_struct *q;

				bpf_for_each(scx_dsq, q, LAT_DSQ, 0) {
					if (time_before(q->scx.dsq_vtime, vtime))
						vtime = q->scx.dsq_vtime;
					break;
				}
			}
			cnt_inc(att ? AEGIS_CNT_LAS_AGED : AEGIS_CNT_LAS_FRESH);
		}
	}
	if (feat_batch_lag && (batch_lag_mode & 1) && c == TW_CLASS_CPU_BOUND &&
	    (enq_flags & SCX_ENQ_WAKEUP) && !is_lat_dsq(dsq) &&
	    fan_ok(bpf_task_storage_get(&tw_store, p, 0, 0), bpf_ktime_get_ns()) &&
	    lag_head_ok(dsq, vtime)) {
		v = lag_victim(p, cpu, vtime);
		if (v >= 0) {
			scx_bpf_task_set_dsq_vtime(p, vtime);
			migration_mark(p, MIG_PATH_PREEMPT);
			scx_bpf_dsq_insert(p, SCX_DSQ_LOCAL_ON | v, slice, enq_flags | SCX_ENQ_PREEMPT | IMMED_F);
			if (v != cpu && remote_preempt_flag_lost())
				scx_bpf_kick_cpu(v, SCX_KICK_PREEMPT);
			cnt_inc(AEGIS_CNT_BATCH_LAG_PREEMPT);
			return;
		}
	}
	migration_mark(p, is_lat_dsq(dsq) ? MIG_PATH_LAT : MIG_PATH_BATCH);
	scx_bpf_dsq_insert_vtime(p, dsq, slice, vtime, enq_flags);
	if (feat_enq_immed && (enq_flags & SCX_ENQ_REENQ)) {
		s32 t = scx_bpf_pick_idle_cpu(p->cpus_ptr, 0);

		cnt_inc(AEGIS_CNT_IMMED_REENQ);
		if (t >= 0) {
			scx_bpf_kick_cpu(t, SCX_KICK_IDLE);
			cnt_inc(AEGIS_CNT_IMMED_KICK);
		}
	}
	/*
	 * Phase 12 B: an idle task CPU serves its own LLC DSQ without stealing; kick it first
	 * (scx_bpf_test_and_clear_cpu_idle claims it like scx_bpf_pick_idle_cpu would).
	 */
	if (feat_smt && llc_batch && !is_lat_dsq(dsq) &&
	    bpf_cpumask_test_cpu(cpu, p->cpus_ptr) && scx_bpf_test_and_clear_cpu_idle(cpu)) {
		scx_bpf_kick_cpu(cpu, SCX_KICK_IDLE);
		cnt_inc(AEGIS_CNT_IDLE_KICK);
	} else if (feat_smt) {
		kick_idle_for(p);
	}
	if (tun.lat_timer_ns && is_lat_dsq(dsq))
		lat_timer_arm();
}

#define THROTTLE_DSQ 3
struct thr_timer_val {
	struct bpf_timer t;
};
struct {
	__uint(type, BPF_MAP_TYPE_ARRAY);
	__uint(max_entries, 1);
	__type(key, u32);
	__type(value, struct thr_timer_val);
} thr_timer SEC(".maps");
static u32 thr_armed;
#define THR_TICK_NS	(1000ULL * 1000)

static __always_inline void thr_arm(void)
{
	u32 zero = 0;
	struct thr_timer_val *v;

	if (__sync_val_compare_and_swap(&thr_armed, 0, 1) != 0)
		return;
	v = bpf_map_lookup_elem(&thr_timer, &zero);
	if (!v || bpf_timer_start(&v->t, THR_TICK_NS, 0))
		thr_armed = 0;
}

/* --cgroup-max: park @p until its group's next period; false if not over quota */
static __always_inline bool cg_throttle(struct task_struct *p, u64 enq_flags)
{
	struct tw_state *st;
	u64 rel = 0;

	if (!cg_bw_over(p, 0, &rel))
		return false;
	st = bpf_task_storage_get(&tw_store, p, 0, 0);
	if (!st)
		return false;
	st->cg_saved_vt = p->scx.dsq_vtime;
	scx_bpf_dsq_insert_vtime(p, THROTTLE_DSQ, eff_slice(), rel, enq_flags);
	cnt_inc(AEGIS_CNT_CG_THROTTLE);
	thr_arm();
	return true;
}

/* release parked tasks whose period has ended, every THR_TICK_NS while any are parked */
static int thr_timer_cb(void *map, u32 *key, struct thr_timer_val *val)
{
	struct task_struct *p;
	u64 now = bpf_ktime_get_ns();
	u32 n = 0;

	thr_armed = 0;
	bpf_for_each(scx_dsq, p, THROTTLE_DSQ, 0) {
		struct tw_state *st;
		u64 dsq;
		s32 cpu;

		if (p->scx.dsq_vtime > now || ++n > 256)
			break;
		st = bpf_task_storage_get(&tw_store, p, 0, 0);
		dsq = SHARED_DSQ;
		if (adaptive())
			dsq = lat_class(task_cls(p)) ? lat_dsq_of(scx_bpf_task_cpu(p)) :
			      batch_dsq_of(scx_bpf_task_cpu(p));
		if (st)
			scx_bpf_dsq_move_set_vtime(BPF_FOR_EACH_ITER, st->cg_saved_vt);
		if (scx_bpf_dsq_move_vtime(BPF_FOR_EACH_ITER, p, dsq, 0)) {
			cnt_inc(AEGIS_CNT_CG_RELEASE);
			cpu = scx_bpf_pick_idle_cpu(p->cpus_ptr, 0);
			if (cpu >= 0)
				scx_bpf_kick_cpu(cpu, SCX_KICK_IDLE);
		}
	}
	if (scx_bpf_dsq_nr_queued(THROTTLE_DSQ) > 0)
		thr_arm();
	return 0;
}

void BPF_STRUCT_OPS(aegis_enqueue, struct task_struct *p, u64 enq_flags)
{
	u64 slice = eff_slice();

	cnt_inc(AEGIS_CNT_ENQUEUE);
	if (feat_cg_max && cg_throttle(p, enq_flags))
		return;
	if (enq_flags & SCX_ENQ_WAKEUP)
		cnt_inc(AEGIS_CNT_ENQUEUE_WAKEUP);
	if (adaptive()) {
		enqueue_adaptive(p, enq_flags);
		return;
	}

	if (fifo_sched) {
		scx_bpf_dsq_insert(p, SHARED_DSQ, slice, enq_flags);
	} else {
		u64 vtime = p->scx.dsq_vtime;

		if (time_before(vtime, vtime_now - slice))
			vtime = vtime_now - slice;
		scx_bpf_dsq_insert_vtime(p, SHARED_DSQ, slice, vtime, enq_flags);
	}
}

/*
 * A CPU's local DSQ is empty: pull the next task (lowest vtime / oldest) from the shared DSQ.
 *
 * If nothing is queued and @prev (the sched_ext task that just used up its slice here) is
 * still runnable, give it OUR slice and let the kernel keep it on the CPU (balance verdict
 * SCX_DSP_PREV, ext.c:2985-2991; no refill since slice != 0, ext.c:3378-3382). Same idiom as
 * scx_bpfland's keep_running(). @prev is NULL unless it belongs to this scheduler (ext.c:2887).
 *
 * Phase 01 history: the first version used SCX_OPS_ENQ_LAST and re-inserted the task into
 * SCX_DSQ_LOCAL from ops.enqueue(). That happens in put_prev_task_scx() after the CPU already
 * decided to switch to the idle class (ext.c:3159-3172), and an insert into the local DSQ there
 * triggers no reschedule: the task was stranded on an idle CPU until an unrelated scheduling
 * event (measured 2026-11-13: 12 SCHED_EXT hogs on 24 CPUs got ~4% of their CPU time).
 */
/* Prefer a task that last ran here, without letting this preference indefinitely
 * bypass the ordered head. Scan at most 32 entries, fall back after 16 preferred
 * picks, and fall back if the head has waited 250 ms. Missing task storage and
 * failed moves also retain the ordinary ordered-DSQ path. This bound applies
 * whenever dispatch is called; it cannot force a busy local DSQ to drain. */
static __always_inline bool dispatch_locality(u64 dsq, s32 cpu, struct cpu_ctx *c)
{
	struct task_struct *p;
	u32 seen = 0;
	u64 now = bpf_ktime_get_ns();
	u64 head_vt = 0;

	if (!c || c->local_streak >= LOCAL_STREAK_MAX)
		goto fallback;
	bpf_for_each(scx_dsq, p, dsq, 0) {
		struct tw_state *st = bpf_task_storage_get(&tw_store, p, 0, 0);

		if (!seen && (!st || !st->queue_enter_ns ||
		    now - st->queue_enter_ns >= LOCAL_WAIT_MAX_NS))
			break;
		/* --cp-loan: a recent waker of latency work at the head is taken first */
		if (!seen && feat_cp_loan && st->cp_wl_ns && now - st->cp_wl_ns < cp_loan_win_ns)
			break;
		if (!seen && feat_futex_boost && (fx_mode & 4) && st->fx_boost_ns &&
		    now - st->fx_boost_ns < fx_win_ns)
			break;
		if (!seen)
			head_vt = p->scx.dsq_vtime;
		if (++seen > LOCAL_SCAN_MAX)
			break;
		/*
		 * Phase 31: stay within one default slice of the head's vtime. Without this bound
		 * the preference ignored weights: a nice-19 task that last ran here was picked
		 * ahead of nice-0 heads (C1d: nice 19 got 23-25 % of the CPU instead of ~1.5 %).
		 * BATCH is vtime-ordered, so the scan can stop at the first task past the bound.
		 */
		if (time_after(p->scx.dsq_vtime, head_vt + eff_slice()))
			break;
		if (!st || !st->last_cpu_valid || st->last_cpu != cpu ||
		    !bpf_cpumask_test_cpu(cpu, p->cpus_ptr))
			continue;
		if (scx_bpf_dsq_move(BPF_FOR_EACH_ITER, p, SCX_DSQ_LOCAL, 0)) {
			c->local_streak++;
			cnt_inc(AEGIS_CNT_LOCAL_PICK);
			return true;
		}
	}
fallback:
	if (scx_bpf_dsq_move_to_local(dsq, IMMED_F)) {
		if (c)
			c->local_streak = 0;
		cnt_inc(AEGIS_CNT_LOCAL_FALLBACK);
		return true;
	}
	return false;
}

static __always_inline bool dispatch_from(u64 dsq, s32 cpu, struct cpu_ctx *c)
{
	/* Phase 12 A (--local-dispatch-batch): LAT stays strictly ordered */
	if (local_dispatch || (local_dispatch_batch && !is_lat_dsq(dsq)))
		return dispatch_locality(dsq, cpu, c);
	return scx_bpf_dsq_move_to_local(dsq, IMMED_F);
}

/*
 * Phase 12 B (--llc-batch): serve the BATCH DSQ of this CPU's LLC first, with bounded stealing.
 *  1. aged steal: if another LLC's head is older than our head by more than two default slices
 *     (vtime is global: keys of all LLCs are charged and clamped against the same clock), take
 *     the oldest such head. This bounds the unfairness between LLCs: an overloaded LLC's
 *     tasks advance their vtime more slowly and get pulled once they lag by 2 slices, and a
 *     task stuck behind a CPU-hogging higher class on its LLC keeps a frozen key and is pulled
 *     too, well before the 5 s watchdog;
 *  2. otherwise our own LLC DSQ (with the locality preference of --local-dispatch[-batch]);
 *  3. own empty: the most loaded other LLC (work conservation, lavd-like), then any other.
 * Steals use scx_bpf_dsq_move_to_local(), which skips tasks that cannot run on this CPU
 * (consume_dispatch_q -> task_can_run_on_remote_rq, ext.c:2552-2595 on 7.2.11,
 * ext.c:2488-2520 on 6.12.63). Loops are bounded by nr_llcs <= AEGIS_MAX_LLCS.
 */
static __always_inline bool dispatch_batch(s32 cpu, struct cpu_ctx *c)
{
	u64 own, dsq, best = 0, own_vt = 0, best_vt = 0, gap = 2 * eff_slice();
	u32 i, n = nr_llcs;
	s32 nr, best_nr = 0;
	struct task_struct *h;
	bool own_any, aged = false;

	if (!llc_batch)
		return dispatch_from(BATCH_DSQ, cpu, c);
	if (n > AEGIS_MAX_LLCS)
		n = AEGIS_MAX_LLCS;
	own = llc_batch_dsq(cpu);
	h = __COMPAT_scx_bpf_dsq_peek(own);
	own_any = h != NULL;
	if (h)
		own_vt = h->scx.dsq_vtime;
	bpf_for(i, 0, n) {
		dsq = BATCH_LLC_BASE + i;
		if (dsq == own)
			continue;
		if (own_any) {
			h = __COMPAT_scx_bpf_dsq_peek(dsq);
			if (h && time_before(h->scx.dsq_vtime + gap, own_vt) &&
			    (!aged || time_before(h->scx.dsq_vtime, best_vt))) {
				best = dsq;
				best_vt = h->scx.dsq_vtime;
				aged = true;
			}
		} else {
			nr = scx_bpf_dsq_nr_queued(dsq);
			if (nr > best_nr) {
				best_nr = nr;
				best = dsq;
			}
		}
	}
	if (aged && scx_bpf_dsq_move_to_local(best, IMMED_F)) {
		cnt_inc(AEGIS_CNT_LLC_STEAL);
		cnt_inc(AEGIS_CNT_LLC_STEAL_AGED);
		return true;
	}
	if (own_any && dispatch_from(own, cpu, c)) {
		cnt_inc(AEGIS_CNT_LLC_OWN);
		return true;
	}
	/*
	 * Phase 24 (work stealing with a cache-hot test, FreeBSD ULE / Go): when stealing from
	 * another LLC, skip tasks that ran within steal_cold_ns (their cache lines are still in
	 * that L3) and take the first cold one among the first 8. se.exec_start is the last
	 * update_curr() of the task (update_curr_scx), so now - exec_start ~ time off CPU.
	 */
	if (best && !aged && steal_cold_ns) {
		struct task_struct *q;
		u64 now = bpf_ktime_get_ns();
		u32 k = 0;

		bpf_for_each(scx_dsq, q, best, 0) {
			if (++k > 8)
				break;
			if (!bpf_cpumask_test_cpu(cpu, q->cpus_ptr))
				continue;
			if (now - q->se.exec_start < steal_cold_ns)
				continue;
			if (scx_bpf_dsq_move(BPF_FOR_EACH_ITER, q, SCX_DSQ_LOCAL, 0)) {
				cnt_inc(AEGIS_CNT_LLC_STEAL);
				cnt_inc(AEGIS_CNT_STEAL_COLD);
				return true;
			}
		}
		cnt_inc(AEGIS_CNT_STEAL_HOT_ONLY);
	}
	if (best && !aged && scx_bpf_dsq_move_to_local(best, IMMED_F)) {
		cnt_inc(AEGIS_CNT_LLC_STEAL);
		return true;
	}
	/* the chosen DSQ may hold only tasks this CPU cannot run, or have just drained */
	bpf_for(i, 0, n) {
		dsq = BATCH_LLC_BASE + i;
		if (scx_bpf_dsq_nr_queued(dsq) > 0 && scx_bpf_dsq_move_to_local(dsq, IMMED_F)) {
			cnt_inc(dsq == own ? AEGIS_CNT_LLC_OWN : AEGIS_CNT_LLC_STEAL);
			return true;
		}
	}
	return false;
}

/* Phase 28 (--llc-lat): own LAT empty, take the oldest LAT head of another LLC */
static __always_inline bool dispatch_lat_steal(s32 cpu)
{
	u32 i, n = nr_llcs < AEGIS_MAX_LLCS ? nr_llcs : AEGIS_MAX_LLCS;
	u64 own = lat_dsq_of(cpu), dsq, best = 0, best_vt = 0;
	struct task_struct *h;

	bpf_for(i, 0, n) {
		dsq = LAT_LLC_BASE + i;
		if (dsq == own)
			continue;
		h = __COMPAT_scx_bpf_dsq_peek(dsq);
		if (h && (!best || time_before(h->scx.dsq_vtime, best_vt))) {
			best = dsq;
			best_vt = h->scx.dsq_vtime;
		}
	}
	if (best && scx_bpf_dsq_move_to_local(best, IMMED_F)) {
		cnt_inc(AEGIS_CNT_LAT_STEAL);
		return true;
	}
	/* the head may be pinned elsewhere: any LAT DSQ with a task this CPU can run */
	bpf_for(i, 0, n) {
		dsq = LAT_LLC_BASE + i;
		if (dsq != own && dsq != best && scx_bpf_dsq_nr_queued(dsq) > 0 &&
		    scx_bpf_dsq_move_to_local(dsq, IMMED_F)) {
			cnt_inc(AEGIS_CNT_LAT_STEAL);
			return true;
		}
	}
	return false;
}

/* adaptive: LAT first, BATCH after tun.lat_burst consecutive LAT picks while BATCH waits */
static __always_inline bool dispatch_adaptive(s32 cpu)
{
	struct cpu_ctx *c = cpu_ctx_of(cpu);

	if (c && c->lat_streak >= tun.lat_burst && scx_bpf_dsq_nr_queued(batch_dsq_of(cpu)) > 0 &&
	    dispatch_batch(cpu, c)) {
		c->lat_streak = 0;
		cnt_inc(AEGIS_CNT_STARVE_PICK);
		return true;
	}
	if (dispatch_from(lat_dsq_of(cpu), cpu, c) || (llc_lat && dispatch_lat_steal(cpu))) {
		if (c && scx_bpf_dsq_nr_queued(batch_dsq_of(cpu)) > 0)
			c->lat_streak++;
		else if (c)
			c->lat_streak = 0;
		return true;
	}
	if (dispatch_batch(cpu, c)) {
		if (c)
			c->lat_streak = 0;
		return true;
	}
	return false;
}

/*
 * Phase 41: tasks currently on sched_ext (ops.enable() - ops.disable()). In partial mode with
 * nothing switched to SCHED_EXT, the kernel still calls ops.dispatch() each time a CPU goes
 * idle: ~2,300 calls/s at 1.1 us each on an idle desktop (bpf_stats), for nothing to do.
 */
u64 nr_ext_tasks;

/*
 * Phase 41: true when no DSQ that dispatch() consumes holds a task. In the request/response
 * scenario (phase28-cost Q5) 99.99 % of dispatch() calls found nothing (2,479,997 misses of
 * 2,480,023 calls: every wakeup went to an idle CPU from select_cpu) and each cost 723 ns per
 * wakeup walking LAT, the four BATCH DSQs and the steal paths. THROTTLE_DSQ is drained by its
 * own timer, not here. Same race as the full path: nr_queued is read without the DSQ lock.
 */
static __always_inline bool shared_dsqs_empty(void)
{
	u32 i, n = nr_llcs < AEGIS_MAX_LLCS ? nr_llcs : AEGIS_MAX_LLCS;

	if (!adaptive())
		return !scx_bpf_dsq_nr_queued(SHARED_DSQ);
	if (scx_bpf_dsq_nr_queued(LAT_DSQ) || scx_bpf_dsq_nr_queued(BATCH_DSQ))
		return false;
	if (llc_batch || llc_lat) {
		bpf_for(i, 0, n) {
			if (llc_batch && scx_bpf_dsq_nr_queued(BATCH_LLC_BASE + i))
				return false;
			if (llc_lat && scx_bpf_dsq_nr_queued(LAT_LLC_BASE + i))
				return false;
		}
	}
	return true;
}

void BPF_STRUCT_OPS(aegis_dispatch, s32 cpu, struct task_struct *prev)
{
	if (!READ_ONCE(nr_ext_tasks))
		return;
	cnt_inc(AEGIS_CNT_DISPATCH);
	if (feat_futex_boost && fx_pull_here(cpu))
		return;
	if (feat_victim_drain) {
		struct cpu_ctx *vc = cpu_ctx_of(cpu);

		if (vc)
			vc->disp_stamp = (u32)(bpf_ktime_get_ns() >> 10);
	}
	if (fast_dispatch && !(prev && (prev->scx.flags & SCX_TASK_QUEUED)) && shared_dsqs_empty()) {
		cnt_inc(AEGIS_CNT_DISPATCH_EMPTY);
		return;
	}
	/*
	 * Phase 20b (conformance, nice): when prev's slice expires, dispatch() runs BEFORE prev is
	 * put back into its DSQ (balance_one -> ops.dispatch, then put_prev_task_scx ->
	 * do_enqueue_task). Consuming the queue head unconditionally makes two CPU-bound tasks
	 * strictly alternate whatever their weights (nice 0 vs nice 19: 50/50, 98.6/1.4 expected;
	 * 20261115T211836Z-phase20b). With feat_fair_keep, a non-latency prev whose vtime (charged
	 * up to now) is not after the head of the queue it would compete in keeps the CPU for a new
	 * slice. Latency-class work (LAT not empty) always goes first.
	 */
	u64 cg_rel;
	bool prev_over = feat_cg_max && prev && cg_bw_over(prev, 0, &cg_rel);

	if (feat_fair_keep && !fifo_sched && prev && (prev->scx.flags & SCX_TASK_QUEUED) &&
	    !prev->scx.slice && !(prev->flags & PF_EXITING) && !prev_over) {
		u64 q = adaptive() ? batch_dsq_of(cpu) : SHARED_DSQ;
		u32 zero = 0;
		struct run_rec *r = bpf_map_lookup_elem(&run_recs, &zero);
		struct task_struct *h;

		if (!adaptive() || (!lat_class(task_cls(prev)) && !scx_bpf_dsq_nr_queued(lat_dsq_of(cpu)))) {
			at_charge(charge_used(prev, r));
			h = __COMPAT_scx_bpf_dsq_peek(q);
			if (h && !time_before(h->scx.dsq_vtime, prev->scx.dsq_vtime)) {
				scx_bpf_task_set_slice(prev, task_slice(prev, task_cls(prev)));
				if (r && r->pid == prev->pid)
					r->slice_at_run = prev->scx.slice;
				if (feat_cache_spread)
					cs_resample(prev, cpu);
				cnt_inc(AEGIS_CNT_FAIR_KEEP);
				return;
			}
		}
	}
	if (adaptive() ? dispatch_adaptive(cpu) : scx_bpf_dsq_move_to_local(SHARED_DSQ, IMMED_F)) {
		cnt_inc(AEGIS_CNT_DISPATCH_HIT);
		return;
	}
	cnt_inc(AEGIS_CNT_DISPATCH_MISS);
	if (prev && (prev->scx.flags & SCX_TASK_QUEUED) && !prev_over) {
		u32 zero = 0;
		struct run_rec *r = bpf_map_lookup_elem(&run_recs, &zero);

		/*
		 * adaptive + feat_smt: leave the slice expired when our core is shared and a fully
		 * idle core exists; the kernel then calls enqueue(SCX_ENQ_LAST) (SCX_OPS_ENQ_LAST is
		 * set in this mode) and the task is moved to that core.
		 */
		/*
		 * Never for exiting or migration-disabled tasks: do_enqueue_task() bypasses
		 * ops.enqueue for them (no SCX_OPS_ENQ_EXITING / ENQ_MIGRATION_DISABLED,
		 * ext.c:~1937-1948), so our kick would never happen and the task could sit on an
		 * idle CPU (review finding 1, same class of bug as R1).
		 */
		/*
		 * Phase 39: same exit for a heavy task sharing its LLC with heavy tasks of other
		 * processes while a less loaded LLC has an idle CPU (at most once per
		 * cache_move_gap_ns, so two candidates cannot chase each other).
		 */
		if (adaptive() && feat_cache_spread)
			cs_resample(prev, cpu);
		if (adaptive() && feat_smt && feat_cache_spread && prev->nr_cpus_allowed > 1 &&
		    !(prev->flags & PF_EXITING) && !is_migration_disabled(prev)) {
			struct cs_state *ms = bpf_task_storage_get(&cs_store, prev, 0, 0);

			s32 t = -1;

			if (ms && ms->heavy && bpf_ktime_get_ns() - ms->moved_ns >= cache_move_gap_ns)
				t = cs_pick_cpu(prev, cpu, CS_RUNNING);
			if (t >= 0) {
				/*
				 * Reserve the target now: tasks of one LLC often reach their slice end
				 * on the same tick, and stopping() clears their marks before enqueue()
				 * runs, so each one would recount nothing, or pick the same empty LLC.
				 */
				struct cpu_ctx *tc = cpu_ctx_of(t);

				if (tc)
					tc->heavy_tgid = prev->tgid;
				ms->target = t + 1;
				cnt_inc(AEGIS_CNT_CACHE_SPREAD_SKIP);
				return;
			}
		}
		if (adaptive() && feat_smt && prev->nr_cpus_allowed > 1 &&
		    !(prev->flags & PF_EXITING) && !is_migration_disabled(prev) &&
		    core_shared(cpu) && idle_core_exists(prev)) {
			cnt_inc(AEGIS_CNT_SMT_SKIP_KEEP);
			return;
		}
		/*
		 * keep_prev: no running() follows (the pick returns prev, sched.h:2768), so refresh
		 * this CPU's view here (review findings 2-3): the class may have changed since the
		 * task got the CPU, and a reservation that never materialized must be released.
		 */
		if (adaptive()) {
			struct cpu_ctx *c = cpu_ctx_of(cpu);

			if (c) {
				c->cls = task_cls(prev);
				c->grp = wg_cpu_group(prev);
				c->run_tgid = (u32)prev->tgid;
				c->reserved = 0;
				c->lag_res = 0;
			}
		}
		cnt_inc(AEGIS_CNT_KEEP_PREV);
		/* Checkpoint the slice just consumed, then restart the record at the new slice. */
		at_charge(charge_used(prev, r));
		scx_bpf_task_set_slice(prev, task_slice(prev, task_cls(prev)));
		if (r && r->pid == prev->pid)
			r->slice_at_run = prev->scx.slice;
	}
}

/*
 * E (ADR 0010 r1): latency-class tasks that could not preempt (no free victim, or still
 * `unknown` during the classifier warm-up) wait in LAT until some CPU dispatches, i.e. up to a
 * full cpu_bound slice (20 ms; measured 2026-11-13: ~2% of interactive wakeups, p99 ~3-4 ms).
 * At each tick, if LAT is not empty and the current task is not latency-sensitive, end its
 * slice: task_tick_scx() then reschedules (ext.c:3704-3709) and dispatch serves LAT first.
 */
void BPF_STRUCT_OPS(aegis_tick, struct task_struct *p)
{
	if (feat_groups && classify_enabled) {
		struct tw_state *gs = bpf_task_storage_get(&tw_store, p, 0, 0);

		if (gs && gs->t_in)
			grp_account(p, gs, false, false, bpf_ktime_get_ns());
	}
	if (cpuperf_mode) {
		u32 z = 0;
		struct perf_rec *pr = bpf_map_lookup_elem(&perf_recs, &z);

		if (pr && pr->run_start) {
			u64 now = bpf_ktime_get_ns();

			/* charge the running stretch so far, then roll the window */
			pr->busy_ns += now - pr->run_start;
			pr->run_start = now;
			cpuperf_roll(pr, now, lat_class(task_cls(p)));
		}
	}
	if (feat_cg_max && p->scx.slice) {
		u32 zero = 0;
		struct run_rec *r = bpf_map_lookup_elem(&run_recs, &zero);
		u64 pend = 0, rel;

		if (r && r->pid == p->pid && p->se.sum_exec_runtime >= r->sum_at_run)
			pend = p->se.sum_exec_runtime - r->sum_at_run;
		if (cg_bw_over(p, pend, &rel)) {
			scx_bpf_task_set_slice(p, 0);
			return;
		}
	}
	/*
	 * --batch-lag-preempt, tick side: the head of this CPU's BATCH queue lags the running
	 * cpu_bound task (vtime at running()) by batch_lag_ns: end the slice. Between CPU hogs the
	 * runner came from the head, so its start vtime is not after the head's: never fires.
	 */
	if (feat_batch_lag && (batch_lag_mode & 2) && adaptive() && p->scx.slice &&
	    task_cls(p) == TW_CLASS_CPU_BOUND) {
		struct cpu_ctx *bc = cpu_ctx_of(bpf_get_smp_processor_id());
		struct task_struct *h;

		if (bc) {
			bpf_for_each(scx_dsq, h, batch_dsq_of(scx_bpf_task_cpu(p)), 0) {
				if (time_before(h->scx.dsq_vtime + batch_lag_ns, bc->run_vt) &&
				    fan_ok(bpf_task_storage_get(&tw_store, h, 0, 0),
					   bpf_ktime_get_ns())) {
					scx_bpf_task_set_slice(p, 0);
					cnt_inc(AEGIS_CNT_BATCH_LAG_TICK);
				}
				break;
			}
		}
	}
	if (!adaptive() || !feat_tick_bound || !p->scx.slice)
		return;
	/*
	 * Phase 13b (--tick-local, rpc workload): almost every wakeup is a direct idle-CPU insert
	 * (select_cpu); when a cpu_bound server starts on that CPU first, the woken client waits in
	 * the LOCAL DSQ behind a 20 ms slice, invisible to the LAT checks (p999 21 ms vs 0.27 ms
	 * under EEVDF). Also end a non-latency slice when the local DSQ has waiters.
	 */
	if (!lat_class(task_cls(p)) &&
	    (scx_bpf_dsq_nr_queued(lat_dsq_of(scx_bpf_task_cpu(p))) > 0 ||
	     (feat_tick_local && scx_bpf_dsq_nr_queued(SCX_DSQ_LOCAL) > 0))) {
		scx_bpf_task_set_slice(p, 0);
		cnt_inc(AEGIS_CNT_TICK_BOUND);
	}
}

/*
 * E' (opt-in, --lat-timer-us): the tick bound above waits up to one tick, i.e. 1 ms at HZ=1000
 * but 4 ms at HZ=250 (VM matrix: the interactive advantage vanished on a HZ=250 guest). When a
 * task is inserted into LAT without preempting, a BPF timer fires tun.lat_timer_ns later; if LAT
 * still has waiters, it kicks CPUs running a non-latency task with SCX_KICK_PREEMPT, which
 * zeroes the current task's slice and reschedules that CPU (kick_one_cpu, ext.c:8550-8565), so
 * its dispatch serves LAT first. One timer for the whole scheduler: armed at most once at a
 * time (lat_timer_armed), re-armed by the callback only while LAT keeps waiters.
 * bpf_timer callbacks run in softirq context (HRTIMER_MODE_REL_SOFT, kernel/bpf/helpers.c:1350);
 * started from enqueue (IRQs off) the start is deferred through an irq_work (helpers.c:1547).
 */
#define AEGIS_CLOCK_MONOTONIC	1

struct lat_timer_val {
	struct bpf_timer t;
};

struct {
	__uint(type, BPF_MAP_TYPE_ARRAY);
	__uint(max_entries, 1);
	__type(key, u32);
	__type(value, struct lat_timer_val);
} lat_timer SEC(".maps");

static u32 lat_timer_armed;	/* 1 while a start is pending or the timer is queued */
static u32 lat_timer_rr;	/* next CPU of the rotating victim scan */

static __always_inline void lat_timer_arm(void)
{
	u32 zero = 0;
	struct lat_timer_val *v;

	if (!tun.lat_timer_ns)		/* disabled at runtime: let LAT fall back to E */
		return;
	if (__sync_val_compare_and_swap(&lat_timer_armed, 0, 1) != 0)
		return;
	v = bpf_map_lookup_elem(&lat_timer, &zero);
	if (!v || bpf_timer_start(&v->t, tun.lat_timer_ns, 0)) {
		lat_timer_armed = 0;
		cnt_inc(AEGIS_CNT_LAT_TIMER_ERR);
		return;
	}
	cnt_inc(AEGIS_CNT_LAT_TIMER_ARM);
}

/*
 * Loop state lives in globals (lat_timer_left, lat_timer_rr): the verifier does not track
 * their values, so the bpf_for iterations converge (a precise local kick counter made every
 * iteration a distinct state: "sequence of 8193 jumps is too complex"). Only one callback
 * runs at a time (single timer, re-armed only from its own callback or after it cleared
 * lat_timer_armed), so the globals are not shared concurrently in practice; a race would only
 * change how many CPUs get kicked.
 */
static s32 lat_timer_left;	/* kicks still wanted in the current callback */

static int lat_timer_cb(void *map, u32 *key, struct lat_timer_val *val)
{
	u32 i, n = nr_cpus_rd;
	bool kicked = false;

	lat_timer_armed = 0;
	cnt_inc(AEGIS_CNT_LAT_TIMER_FIRE);
	if (n > AEGIS_MAX_CPUS)
		n = AEGIS_MAX_CPUS;
	/*
	 * Phase 13c (--local-timer, rpc): a task inserted directly into an idle CPU's local DSQ
	 * can end up behind a cpu_bound task that started there first (20 ms slice). Kick such
	 * CPUs: same bound as LAT (one timer period) instead of one tick (--tick-local).
	 */
	if (feat_local_timer) {
		bpf_for(i, 0, n) {
			struct cpu_ctx *c = cpu_ctx_of(i);

			if (!c || (c->cls != TW_CLASS_CPU_BOUND && c->cls != TW_CLASS_MIXED))
				continue;
			if (scx_bpf_dsq_nr_queued(SCX_DSQ_LOCAL_ON | i) <= 0)
				continue;
			scx_bpf_kick_cpu(i, SCX_KICK_PREEMPT);
			cnt_inc(AEGIS_CNT_LOCAL_TIMER_KICK);
			kicked = true;
		}
	}
	lat_timer_left = lat_queued_all();
	if (lat_timer_left <= 0) {	/* LAT served in time, or scheduler gone (-ENODEV) */
		if (kicked)
			lat_timer_arm();
		return 0;
	}
	/* one kick per waiter, on CPUs running a known non-latency sched_ext task */
	bpf_for(i, 0, n) {
		u32 cpu = lat_timer_rr;
		struct cpu_ctx *c;

		lat_timer_rr = cpu + 1 < n ? cpu + 1 : 0;
		c = cpu_ctx_of(cpu < n ? cpu : 0);
		if (!c || c->reserved)
			continue;
		if (c->cls != TW_CLASS_CPU_BOUND && c->cls != TW_CLASS_MIXED)
			continue;
		scx_bpf_kick_cpu(cpu < n ? cpu : 0, SCX_KICK_PREEMPT);
		cnt_inc(AEGIS_CNT_LAT_TIMER_KICK);
		kicked = true;
		if (--lat_timer_left <= 0)
			break;
	}
	/* the kicks are asynchronous: check again one period later while LAT waits */
	if (kicked)
		lat_timer_arm();
	return 0;
}

/* --cgroup-hier: one runnable task more (+1) or less (-1) in every group from @leaf to the root. */
static __always_inline void cg_hier_add(u64 leaf, s32 delta)
{
	struct task_group *tg = (struct task_group *)leaf;
	u32 i;

	for (i = 0; i < CG_DEPTH && tg; i++) {
		struct task_group *par = BPF_CORE_READ(tg, parent);
		u64 k = (u64)tg, pk = (u64)par;
		struct cg_cnt *c, *pc = NULL, z = {};
		s32 old;

		c = bpf_map_lookup_elem(&cg_nr, &k);
		if (!c && delta > 0) {
			bpf_map_update_elem(&cg_nr, &k, &z, BPF_NOEXIST);
			c = bpf_map_lookup_elem(&cg_nr, &k);
		}
		if (!c)
			break;
		old = __sync_fetch_and_add(&c->nr, delta);
		if (par) {
			pc = bpf_map_lookup_elem(&cg_nr, &pk);
			if (!pc && delta > 0) {
				bpf_map_update_elem(&cg_nr, &pk, &z, BPF_NOEXIST);
				pc = bpf_map_lookup_elem(&cg_nr, &pk);
			}
		}
		if (pc && delta > 0 && old == 0) {
			u32 w = BPF_CORE_READ(tg, scx.weight);

			c->w = w ? w : 100;
			__sync_fetch_and_add(&pc->csum, c->w);
		} else if (pc && delta < 0 && old == 1 && c->w) {
			__sync_fetch_and_sub(&pc->csum, c->w);
			c->w = 0;
		}
		tg = par;
	}
}

void BPF_STRUCT_OPS(aegis_runnable, struct task_struct *p, u64 enq_flags)
{
	cnt_inc(AEGIS_CNT_RUNNABLE);
	if (classify_enabled && (enq_flags & SCX_ENQ_WAKEUP))
		tw_on_wakeup(p, bpf_ktime_get_ns());
	if (feat_groups && classify_enabled && (enq_flags & SCX_ENQ_WAKEUP)) {
		struct tw_state *gs = bpf_task_storage_get(&tw_store, p, 0, 0);
		struct task_struct *w = bpf_get_current_task_btf();

		if (gs) {
			gs->grp_wakes++;
			/*
			 * The waker, when a task woke it: not from an interrupt (a timer firing over
			 * a hog would name the hog: first Gate A run), not idle, not the wakee.
			 */
			if (!wg_in_irq() && w->pid && w != p) {
				gs->grp_waker = task_cgid(w);
				gs->grp_ewakes++;
			}
		}
	}
	if ((feat_wake_group || feat_cp_shadow || feat_cp_loan) && (enq_flags & SCX_ENQ_WAKEUP))
		wg_on_wakeup(p, bpf_ktime_get_ns());
	if (feat_batch_lag && (batch_lag_mode & 4) && (enq_flags & SCX_ENQ_WAKEUP))
		fan_on_wakeup(p, bpf_ktime_get_ns());
	if (feat_cg_weight || feat_cg_max) {
		struct tw_state *st = bpf_task_storage_get(&tw_store, p, 0,
							   BPF_LOCAL_STORAGE_GET_F_CREATE);
		u64 key = (u64)BPF_CORE_READ(p, sched_task_group);
		struct cg_cnt *c, z = {};

		if (feat_cg_hier && st && key && !st->cg_key) {
			cg_hier_add(key, 1);
			st->cg_key = key;
		} else if (st && key && !st->cg_key) {
			c = bpf_map_lookup_elem(&cg_nr, &key);
			if (!c) {
				bpf_map_update_elem(&cg_nr, &key, &z, BPF_NOEXIST);
				c = bpf_map_lookup_elem(&cg_nr, &key);
			}
			if (c) {
				if (__sync_fetch_and_add(&c->nr, 1) == 0 && feat_cg_share) {
					u32 w = BPF_CORE_READ(p, sched_task_group, scx.weight);

					c->w = w ? w : 100;
					__sync_fetch_and_add(&cg_wsum, c->w);
				}
				st->cg_key = key;
			}
		}
	}
}

/* Task starts executing: remember its slice, advance the global vtime clock. */
void BPF_STRUCT_OPS(aegis_running, struct task_struct *p)
{
	u32 zero = 0;
	struct run_rec *r = bpf_map_lookup_elem(&run_recs, &zero);

	cnt_inc(AEGIS_CNT_RUNNING);
	las_restore(p);
	if (feat_cp_shadow)
		cp_on_running(p, bpf_ktime_get_ns());
	if ((feat_codel || realloc_max) && r)
		codel_sample(p, r);
	if (realloc_max && realloc_grant && !lat_class(task_cls(p))) {
		u32 me = bpf_get_smp_processor_id();

		if (me < AEGIS_MAX_CPUS && realloc_rank[me] >= 0 &&
		    (u32)realloc_rank[me] < realloc_grant && p->scx.slice > realloc_slice_ns) {
			scx_bpf_task_set_slice(p, realloc_slice_ns);
			cnt_inc(AEGIS_CNT_REALLOC_SHORT);
		}
	}
	if (cpuperf_mode) {
		struct perf_rec *pr = bpf_map_lookup_elem(&perf_recs, &zero);

		if (pr) {
			u64 now = bpf_ktime_get_ns();

			pr->run_start = now;
			cpuperf_roll(pr, now, false);
			if (cpuperf_mode == 2 && lat_class(task_cls(p)))
				cpuperf_set(pr, SCX_CPUPERF_ONE);
		}
	}
	if (r) {
		r->pid = p->pid;
		r->slice_at_run = p->scx.slice;
		r->sum_at_run = p->se.sum_exec_runtime;
		r->start_ns = bpf_ktime_get_ns();
	}
	if (classify_enabled) {
		migration_count(p, bpf_get_smp_processor_id());
		at_switch_in(p, bpf_get_smp_processor_id());
		if (feat_groups) {
			struct tw_state *gs = bpf_task_storage_get(&tw_store, p, 0, 0);

			/* before tw_on_switch_in() consumes t_runnable */
			if (gs && gs->t_runnable) {
				u64 now = bpf_ktime_get_ns();

				if (now > gs->t_runnable)
					gs->grp_wait += now - gs->t_runnable;
			}
			if (gs)
				gs->grp_sum = p->se.sum_exec_runtime;
		}
		tw_on_switch_in(p, bpf_ktime_get_ns(), bpf_get_smp_processor_id());
	}
	if (adaptive()) {
		struct cpu_ctx *c = cpu_ctx_of(bpf_get_smp_processor_id());

		if (c) {
			c->cls = task_cls(p);
			c->grp = wg_cpu_group(p);
			c->run_tgid = (u32)p->tgid;
			c->reserved = 0;
			c->fx_hold = 0;
			c->lag_res = 0;
			if (feat_batch_lag)
				c->run_vt = p->scx.dsq_vtime;
			c->victim_pid = 0;	/* the victim's enqueue (put_prev) came before */
			if (feat_cache_spread)
				cs_switch_in(p, c, false);
		}
	}
	if (fifo_sched)
		return;
	if (feat_vclock_fresh) {
		struct tw_state *vs = bpf_task_storage_get(&tw_store, p, 0, 0);

		if (vs && vs->vt_resume) {
			cnt_inc(vs->vt_resume == 2 ? AEGIS_CNT_VCLOCK_DIRECT : AEGIS_CNT_VCLOCK_RESUME);
			vs->vt_resume = 0;
			return;
		}
	}
	if (time_before(vtime_now, p->scx.dsq_vtime))
		vtime_now = p->scx.dsq_vtime;
}

/* Task leaves the CPU: charge the last stretch (see charge_used()) and close the record. */
/*
 * --unknown-churn-pm / --lat-cap-gate-pm: account the run of an unknown task, or of a
 * latency-class task above the cap, then roll the 500 ms window and update both gates.
 */
static __always_inline bool pm_gate(u64 pm, u32 gate, u32 *streak)
{
	if (pm > gate) {
		if (*streak < 1000)
			(*streak)++;
	} else {
		*streak = 0;
	}
	return *streak >= 2;
}

static __always_inline bool win_gate(u64 used, u64 span, u32 gate, u32 *streak)
{
	return pm_gate(used * 1000 / (span * (u64)nr_cpus_rd), gate, streak);
}

static __always_inline void unk_churn_account(struct task_struct *p, struct run_rec *r)
{
	u64 now = bpf_ktime_get_ns(), ws = READ_ONCE(unk_win_start), sum = p->se.sum_exec_runtime;
	u64 tot_unk = 0, tot_lat = 0, tot_ext = 0;
	struct unk_acc *v;
	u32 zero = 0, i;

	if (r && r->pid == p->pid && sum >= r->sum_at_run) {
		struct tw_state *st = bpf_task_storage_get(&tw_store, p, 0, 0);
		u32 c = task_cls(p);

		v = bpf_map_lookup_elem(&unk_pcpu, &zero);
		if (v && feat_churn_ext)
			v->ext += sum - r->sum_at_run;
		if (v && c == TW_CLASS_UNKNOWN)
			v->unk += sum - r->sum_at_run;
		else if (v && lat_gate_pm && lat_class(c) && st && st->cls_init &&
			 st->e_cpu > (READ_ONCE(lat_hot) ? lat_cpu_pm * 3 / 4 : lat_cpu_pm))
			v->lat += sum - r->sum_at_run;
	}
	if (now - ws < UNK_WIN_NS)
		return;
	if (__sync_val_compare_and_swap(&unk_win_start, ws, now) != ws)
		return;		/* another CPU rolled it */
	bpf_for(i, 0, nr_cpus_rd) {
		if (i >= AEGIS_MAX_CPUS)
			break;
		v = bpf_map_lookup_percpu_elem(&unk_pcpu, &zero, i);
		if (v) {
			tot_unk += v->unk;
			tot_lat += v->lat;
			tot_ext += v->ext;
		}
	}
	if (ws) {
		bool hot;

		if (unk_churn_pm && unknown_batch_ns) {
			if (feat_churn_ext) {
				u64 de = tot_ext - unk_last_ext;

				hot = pm_gate(de ? (tot_unk - unk_last_total) * 1000 / de : 0, unk_churn_pm,
					      &unk_hot_streak);
				/* hysteresis: a build's share swings around the gate between jobs */
				if (hot)
					unk_cool_streak = 0;
				else if (READ_ONCE(unk_hot) && ++unk_cool_streak < UNK_COOL_WINS)
					hot = true;
			} else {
				hot = win_gate(tot_unk - unk_last_total, now - ws, unk_churn_pm,
					       &unk_hot_streak);
			}
			WRITE_ONCE(unk_hot, hot);
			if (hot)
				cnt_inc(AEGIS_CNT_UNK_HOT_WIN);
		}
		if (lat_gate_pm) {
			hot = win_gate(tot_lat - lat_last_total, now - ws, lat_gate_pm, &lat_hot_streak);
			if (hot) {
				lat_cool_streak = 0;
				WRITE_ONCE(lat_hot, true);
			} else if (READ_ONCE(lat_hot) && ++lat_cool_streak >= LAT_COOL_WINS) {
				WRITE_ONCE(lat_hot, false);
			}
			if (READ_ONCE(lat_hot))
				cnt_inc(AEGIS_CNT_LAT_HOT_WIN);
		}
	}
	unk_last_total = tot_unk;
	unk_last_ext = tot_ext;
	lat_last_total = tot_lat;
}

void BPF_STRUCT_OPS(aegis_stopping, struct task_struct *p, bool runnable)
{
	u32 zero = 0;
	struct run_rec *r = bpf_map_lookup_elem(&run_recs, &zero);

	if ((unk_churn_pm && unknown_batch_ns) || (lat_gate_pm && lat_cpu_pm))
		unk_churn_account(p, r);

	if (runnable) {
		cnt_inc(AEGIS_CNT_STOP_PREEMPTED);
		if (p->scx.slice == 0)
			cnt_inc(AEGIS_CNT_STOP_SLICE_EXPIRED);
	} else {
		cnt_inc(AEGIS_CNT_STOP_BLOCKED);
		if (feat_cp_shadow)
			cp_on_block(p, bpf_ktime_get_ns());
	}

	at_charge(charge_used(p, r));
	if (feat_vclock_fresh) {
		struct tw_state *vs = bpf_task_storage_get(&tw_store, p, 0, 0);

		if (vs)
			vs->vt_resume = runnable && p->scx.slice;
	}
	if (feat_sync_learn) {
		struct tw_state *ws = bpf_task_storage_get(&tw_store, p, 0, 0);

		if (ws && ws->sync_stamp) {
			u64 d = bpf_ktime_get_ns() - ws->sync_stamp;

			if (!runnable)
				sync_learn_update(ws, d <= sync_learn_ns);
			else if (d > sync_learn_ns)
				sync_learn_update(ws, false);
		}
	}
	if (r && r->pid == p->pid) {
		cnt_add(AEGIS_CNT_ONCPU_NS, bpf_ktime_get_ns() - r->start_ns);
		r->pid = 0;
	}
	if (cpuperf_mode) {
		struct perf_rec *pr = bpf_map_lookup_elem(&perf_recs, &zero);

		if (pr && pr->run_start) {
			u64 now = bpf_ktime_get_ns();

			pr->busy_ns += now - pr->run_start;
			pr->run_start = 0;
			/* a latency task leaves: drop the boost back to the utilisation target */
			if (cpuperf_mode == 2 && lat_class(task_cls(p)))
				cpuperf_set(pr, pr->util + pr->util / 4);
		}
	}
	/*
	 * runnable=false: called from dequeue (sleep or property change) after update_curr_scx
	 * (ext.c:2214), with p->__state already set by the sleeping task (S or D).
	 */
	if (feat_groups && classify_enabled) {
		struct tw_state *gs = bpf_task_storage_get(&tw_store, p, 0, 0);

		/* before tw_on_switch_out() clears t_in; same CPU-time source as the classifier */
		if (gs && gs->t_in)
			grp_account(p, gs, true, false, bpf_ktime_get_ns());
	}
	if (classify_enabled)
		tw_on_switch_out(p, bpf_ktime_get_ns(), runnable,
				 runnable ? 0 : BPF_CORE_READ(p, __state));
	if (adaptive()) {
		struct cpu_ctx *c = cpu_ctx_of(bpf_get_smp_processor_id());

		if (c) {
			c->cls = TW_CLASS_UNKNOWN;	/* not a preemption target while switching */
			if (feat_cache_spread)
				cs_switch_out(p, c);
			/*
			 * A reservation is pending and our slice was zeroed: we are its victim. Not
			 * for a --batch-lag-preempt victim with mode bit 5: kept in the local DSQ with
			 * a fresh slice, it ran before the preemptor's next turn whenever a worker
			 * of the preemptor preempted it in turn (G4: 16-32 ms waits, docs/gaming-03.md).
			 */
			if (feat_victim_local && runnable && c->reserved && !p->scx.slice &&
			    !((batch_lag_mode & 32) && c->lag_res))
				c->victim_pid = p->pid;
		}
	}
}

/*
 * --futex-boost: the waiter that named a holder (aegis_futex_wait) is going to sleep. A holder
 * waiting in a user DSQ is pulled: claim a cpu_bound CPU, kick it, its dispatch() moves the holder
 * to its local DSQ. Without a victim, the pull is left to this CPU's next dispatch().
 */
static __always_inline void fx_on_sleep(struct task_struct *p)
{
	struct tw_state *st = bpf_task_storage_get(&tw_store, p, 0, 0);
	struct scx_dispatch_q *q;
	struct task_struct *o;
	struct cpu_ctx *c;
	u32 pid;
	s32 v;

	if (!st || !st->fx_owner)
		return;
	pid = st->fx_owner;
	st->fx_owner = 0;
	if (bpf_ktime_get_ns() - st->fx_set_ns > 1000000)
		return;		/* futex_wait() returned without sleeping, stale */
	o = bpf_task_from_pid(pid);
	if (!o)
		return;
	q = o->scx.dsq;
	if (o->on_cpu || !q) {
		cnt_inc(o->on_cpu ? AEGIS_CNT_FX_RUNNING : AEGIS_CNT_FX_OFF);
		bpf_task_release(o);
		return;
	}
	if (BPF_CORE_READ(q, id) & SCX_DSQ_FLAG_BUILTIN) {
		/*
		 * In a CPU's local DSQ (a preemption victim re-inserted there, or a local dispatch):
		 * it runs when that CPU's current task stops. Preempt that task now, at most once per
		 * cp_loan_kick_ns per holder.
		 */
		struct tw_state *os = bpf_task_storage_get(&tw_store, o, 0, 0);
		u64 now = bpf_ktime_get_ns();

		cnt_inc(AEGIS_CNT_FX_LOCAL);
		if ((fx_mode & 2) && os && now - os->cp_kick_ns >= cp_loan_kick_ns) {
			os->cp_kick_ns = now;
			scx_bpf_kick_cpu(scx_bpf_task_cpu(o), SCX_KICK_PREEMPT);
		}
		bpf_task_release(o);
		return;
	}
	cnt_inc(AEGIS_CNT_FX_QUEUED);
	if (!(fx_mode & 1)) {
		bpf_task_release(o);
		return;
	}
	v = find_victim(o, scx_bpf_task_cpu(o));
	bpf_task_release(o);
	c = cpu_ctx_of(v >= 0 ? v : bpf_get_smp_processor_id());
	if (!c)
		return;
	c->fx_pull = pid;
	if (v >= 0) {
		cnt_inc(AEGIS_CNT_FX_KICK);
		scx_bpf_kick_cpu(v, SCX_KICK_PREEMPT);
	}
}

/* --futex-boost: dispatch() on a CPU asked to pull a holder; true if it was moved here. */
static __always_inline bool fx_pull_here(s32 cpu)
{
	struct cpu_ctx *c = cpu_ctx_of(cpu);
	struct scx_dispatch_q *q;
	struct task_struct *o, *t;
	u64 dsq;
	u32 pid, k = 0;
	bool moved = false;

	if (!c || !c->fx_pull)
		return false;
	pid = c->fx_pull;
	c->fx_pull = 0;
	o = bpf_task_from_pid(pid);
	if (!o)
		return false;
	q = o->scx.dsq;
	dsq = q ? BPF_CORE_READ(q, id) : SCX_DSQ_FLAG_BUILTIN;
	bpf_task_release(o);
	if (dsq & SCX_DSQ_FLAG_BUILTIN)
		return false;
	bpf_for_each(scx_dsq, t, dsq, 0) {
		if (++k > 128)
			break;
		if (t->pid != pid)
			continue;
		if (!bpf_cpumask_test_cpu(cpu, t->cpus_ptr))
			break;
		scx_bpf_dsq_move_set_slice(BPF_FOR_EACH_ITER, cp_loan_slice_ns);
		if (scx_bpf_dsq_move(BPF_FOR_EACH_ITER, t, SCX_DSQ_LOCAL, 0)) {
			cnt_inc(AEGIS_CNT_FX_PULL);
			moved = true;
		}
		break;
	}
	return moved;
}

void BPF_STRUCT_OPS(aegis_quiescent, struct task_struct *p, u64 deq_flags)
{
	if (feat_futex_boost && (deq_flags & SCX_DEQ_SLEEP))
		fx_on_sleep(p);
	if (deq_flags & SCX_DEQ_SLEEP)
		cnt_inc(AEGIS_CNT_QUIESCENT_SLEEP);
	else
		cnt_inc(AEGIS_CNT_QUIESCENT_OTHER);
	if (feat_cg_weight || feat_cg_max) {
		struct tw_state *st = bpf_task_storage_get(&tw_store, p, 0, 0);
		struct cg_cnt *c;

		if (feat_cg_hier && st && st->cg_key) {
			cg_hier_add(st->cg_key, -1);
			st->cg_key = 0;
		} else if (st && st->cg_key) {
			c = bpf_map_lookup_elem(&cg_nr, &st->cg_key);
			if (c && __sync_fetch_and_sub(&c->nr, 1) == 1 && feat_cg_share && c->w) {
				__sync_fetch_and_sub(&cg_wsum, c->w);
				c->w = 0;
			}
			st->cg_key = 0;
		}
	}
}

/* Called for every task in the system when the scheduler loads, and for each new task. */
s32 BPF_STRUCT_OPS(aegis_init_task, struct task_struct *p, struct scx_init_task_args *args)
{
	cnt_inc(AEGIS_CNT_INIT_TASK);
	return 0;
}

void BPF_STRUCT_OPS(aegis_exit_task, struct task_struct *p, struct scx_exit_task_args *args)
{
	cnt_inc(AEGIS_CNT_EXIT_TASK);
	if (feat_groups && classify_enabled) {
		struct tw_state *gs = bpf_task_storage_get(&tw_store, p, 0, 0);

		if (gs)
			grp_account(p, gs, false, true, bpf_ktime_get_ns());
	}
	if (classify_enabled)
		tw_on_exit(p, bpf_ktime_get_ns());
}

/* Task enters sched_ext (in partial mode: only when its policy is SCHED_EXT). */
void BPF_STRUCT_OPS(aegis_enable, struct task_struct *p)
{
	cnt_inc(AEGIS_CNT_ENABLE);
	__sync_fetch_and_add(&nr_ext_tasks, 1);
	/*
	 * Phase 41: the partial-mode safety check, in the kernel. The loader used to scan every
	 * /proc/<pid>/task/<tid>/sched once per second for threads on sched_ext without the
	 * SCHED_EXT policy: 21 ms of CPU per second on a desktop (1,135 threads), the main cost
	 * of an idle Aegis. p->policy is set before the class switch (__setscheduler_params()
	 * precedes switching_to_scx() in __sched_setscheduler(); a forked child inherits it), so
	 * a task entering sched_ext here with another policy is a real violation.
	 */
	if (partial_mode && p->policy != 7 /* SCHED_EXT */)
		cnt_inc(AEGIS_CNT_POLICY_VIOLATION);
	scx_bpf_task_set_dsq_vtime(p, vtime_now);
}

void BPF_STRUCT_OPS(aegis_disable, struct task_struct *p)
{
	cnt_inc(AEGIS_CNT_DISABLE);
	__sync_fetch_and_sub(&nr_ext_tasks, 1);
}

s32 BPF_STRUCT_OPS_SLEEPABLE(aegis_init)
{
	s32 ret = scx_bpf_create_dsq(SHARED_DSQ, -1);

	if (!ret)
		ret = scx_bpf_create_dsq(LAT_DSQ, -1);
	if (!ret)
		ret = scx_bpf_create_dsq(BATCH_DSQ, -1);
	if (!ret && llc_batch) {
		u32 i, n = nr_llcs < AEGIS_MAX_LLCS ? nr_llcs : AEGIS_MAX_LLCS;

		bpf_for(i, 0, n) {
			ret = scx_bpf_create_dsq(BATCH_LLC_BASE + i, -1);
			if (ret)
				break;
		}
	}
	if (!ret && feat_cg_max) {
		u32 zero = 0;
		struct thr_timer_val *tv = bpf_map_lookup_elem(&thr_timer, &zero);

		ret = scx_bpf_create_dsq(THROTTLE_DSQ, -1);
		if (!ret && !tv)
			ret = -ENOENT;
		if (!ret)
			ret = bpf_timer_init(&tv->t, &thr_timer, AEGIS_CLOCK_MONOTONIC);
		if (!ret)
			ret = bpf_timer_set_callback(&tv->t, thr_timer_cb);
	}
	if (!ret && llc_lat) {
		u32 i, n = nr_llcs < AEGIS_MAX_LLCS ? nr_llcs : AEGIS_MAX_LLCS;

		bpf_for(i, 0, n) {
			ret = scx_bpf_create_dsq(LAT_LLC_BASE + i, -1);
			if (ret)
				break;
		}
	}
	if (ret) {
		scx_bpf_error("failed to create DSQs (%d)", ret);
		return ret;
	}
	/* always initialised in adaptive mode: tun.lat_timer_ns may be enabled at runtime */
	if (adaptive()) {
		u32 zero = 0;
		struct lat_timer_val *v = bpf_map_lookup_elem(&lat_timer, &zero);

		if (!v)
			return -ENOENT;
		ret = bpf_timer_init(&v->t, &lat_timer, AEGIS_CLOCK_MONOTONIC);
		if (!ret)
			ret = bpf_timer_set_callback(&v->t, lat_timer_cb);
		if (ret) {
			scx_bpf_error("lat timer init failed (%d)", ret);
			return ret;
		}
	}
	return 0;
}

void BPF_STRUCT_OPS(aegis_exit, struct scx_exit_info *ei)
{
	UEI_RECORD(uei, ei);
}

/*
 * .flags: SWITCH_PARTIAL compiled from the build kernel's BTF; the loader rewrites it before
 * load as SWITCH_PARTIAL (+ ENQ_LAST for adaptive+smt) valued from the running kernel's BTF:
 * if SCX_OPS_SWITCH_PARTIAL did not exist, this would not compile (no silent fallback).
 * The loader re-checks the value against the BTF of the kernel it runs on, and after attach
 * verifies /sys/kernel/sched_ext/switch_all == 0.
 * timeout_ms: watchdog — eject the scheduler if a runnable SCHED_EXT task waits longer than
 * this, whatever the cause (also starvation by higher classes, ext.c:3626). The loader sets it.
 */
/*
 * --futex-boost (SERVER-02 L1): tracing side. Loaded only with the option (the loader disables
 * autoload otherwise). A task about to wait on a contended glibc mutex names its holder.
 */
SEC("fentry/futex_wait")
int BPF_PROG(aegis_futex_wait, u32 *uaddr, unsigned int flags, u32 val)
{
	struct task_struct *cur, *o;
	struct tw_state *st, *os;
	u32 owner = 0;
	u64 now;

	if (!feat_futex_boost || val != 2)
		return 0;
	cur = bpf_get_current_task_btf();
	st = bpf_task_storage_get(&tw_store, cur, 0, 0);
	if (!st || task_cls(cur) == TW_CLASS_CPU_BOUND)
		return 0;
	if (bpf_probe_read_user(&owner, sizeof(owner), (void *)uaddr + 8) || !owner ||
	    owner == (u32)cur->pid || owner > 0x3fffffff)
		return 0;
	o = bpf_task_from_pid(owner);
	if (!o)
		return 0;
	if (o->tgid == cur->tgid) {
		os = bpf_task_storage_get(&tw_store, o, 0, 0);
		if (os) {
			now = bpf_ktime_get_ns();
			os->fx_boost_ns = now;
			st->fx_owner = owner;
			st->fx_set_ns = now;
			cnt_inc(AEGIS_CNT_FX_WAIT);
			if ((fx_mode & 8) && o->on_cpu) {
				struct cpu_ctx *c = cpu_ctx_of(scx_bpf_task_cpu(o));

				if (c)
					c->fx_hold = owner;
			}
		}
	}
	bpf_task_release(o);
	return 0;
}

/* The holder hands the lock over (unlock of a contended mutex): its boost ends. */
SEC("fentry/futex_wake")
int BPF_PROG(aegis_futex_wake, u32 *uaddr)
{
	struct tw_state *st;

	if (!feat_futex_boost)
		return 0;
	struct task_struct *cur = bpf_get_current_task_btf();

	st = bpf_task_storage_get(&tw_store, cur, 0, 0);
	if (st && st->fx_boost_ns)
		st->fx_boost_ns = 0;
	if (fx_mode & 8) {
		struct cpu_ctx *c = cpu_ctx_of(bpf_get_smp_processor_id());

		if (c && c->fx_hold == (u32)cur->pid)
			c->fx_hold = 0;
	}
	return 0;
}

SCX_OPS_DEFINE(aegis_ops,
	       .select_cpu		= (void *)aegis_select_cpu,
	       .enqueue			= (void *)aegis_enqueue,
	       .dispatch		= (void *)aegis_dispatch,
	       .tick			= (void *)aegis_tick,
	       .runnable		= (void *)aegis_runnable,
	       .running			= (void *)aegis_running,
	       .stopping		= (void *)aegis_stopping,
	       .quiescent		= (void *)aegis_quiescent,
	       .init_task		= (void *)aegis_init_task,
	       .exit_task		= (void *)aegis_exit_task,
	       .enable			= (void *)aegis_enable,
	       .disable			= (void *)aegis_disable,
	       .init			= (void *)aegis_init,
	       .exit			= (void *)aegis_exit,
	       .flags			= SCX_OPS_SWITCH_PARTIAL,
	       .timeout_ms		= 5000,
	       .name			= "aegis");
