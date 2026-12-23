/* SPDX-License-Identifier: MIT OR GPL-2.0 */
/*
 * Aegis — interface shared between the BPF scheduler and userspace.
 *
 * The counter list below is the single source of truth: scheduler/userspace/build.rs
 * parses the AEGIS_CNT_* lines (in order) to generate the Rust name table, so the two
 * sides cannot drift. Keep one enumerator per line, with a trailing comment.
 */
#ifndef __AEGIS_INTF_H
#define __AEGIS_INTF_H

enum aegis_counter {
	AEGIS_CNT_SELECT_CPU,		/* ops.select_cpu() calls: wakeups of multi-CPU tasks + forks (not exec) */
	AEGIS_CNT_DIRECT_LOCAL,		/* select_cpu found an idle CPU: inserted straight into its local DSQ */
	AEGIS_CNT_ENQUEUE,		/* ops.enqueue() calls (all reasons) */
	AEGIS_CNT_ENQUEUE_WAKEUP,	/* ... with SCX_ENQ_WAKEUP: a wakeup not direct-dispatched */
	AEGIS_CNT_DISPATCH,		/* ops.dispatch() calls: a CPU ran out of local work */
	AEGIS_CNT_DISPATCH_HIT,		/* ... moved a task from the shared DSQ to the local DSQ */
	AEGIS_CNT_DISPATCH_MISS,	/* ... shared DSQ was empty */
	AEGIS_CNT_KEEP_PREV,		/* ... and prev still runnable: our slice re-granted, keeps the CPU */
	AEGIS_CNT_RUNNABLE,		/* ops.runnable(): task became runnable (not on internal migration) */
	AEGIS_CNT_RUNNING,		/* ops.running(): task got a CPU */
	AEGIS_CNT_STOP_PREEMPTED,	/* ops.stopping(runnable=true): left the CPU while still runnable */
	AEGIS_CNT_STOP_SLICE_EXPIRED,	/* ... of which the slice was fully consumed (or sched_yield) */
	AEGIS_CNT_STOP_BLOCKED,		/* ops.stopping(runnable=false): dequeued while running (sleep OR property change) */
	AEGIS_CNT_QUIESCENT_SLEEP,	/* ops.quiescent() with SCX_DEQ_SLEEP: task went to sleep */
	AEGIS_CNT_QUIESCENT_OTHER,	/* ops.quiescent() for another reason (policy/affinity/nice change...) */
	AEGIS_CNT_RUN_NS,		/* exact CPU time of SCHED_EXT tasks (ns), from se.sum_exec_runtime deltas */
	AEGIS_CNT_SLICE_NS,		/* slice consumed (ns): <= run_ns, the gap is the tick-granularity overrun */
	AEGIS_CNT_ONCPU_NS,		/* wall time running() -> stopping() (ns): includes IRQs, misses the dequeue-to-switch tail of sleeping runs */
	AEGIS_CNT_ACCT_MISMATCH,	/* stopping() without a matching running() record on this CPU (must be 0) */
	AEGIS_CNT_INIT_TASK,		/* ops.init_task(): task registered with the BPF scheduler (all tasks) */
	AEGIS_CNT_EXIT_TASK,		/* ops.exit_task(): task unregistered (exit or scheduler unload) */
	AEGIS_CNT_ENABLE,		/* ops.enable(): task entered sched_ext (SCHED_EXT policy) */
	AEGIS_CNT_DISABLE,		/* ops.disable(): task left sched_ext */
	AEGIS_CNT_PREEMPT_WAKE,		/* adaptive: latency-class wakeup preempted a cpu_bound task */
	AEGIS_CNT_ENQ_LAT,		/* adaptive: inserted into the LAT DSQ */
	AEGIS_CNT_ENQ_BATCH,		/* adaptive: inserted into the BATCH DSQ */
	AEGIS_CNT_IDLE_KICK,		/* adaptive: idle CPU kicked to serve a shared-DSQ insert */
	AEGIS_CNT_STARVE_PICK,		/* adaptive: BATCH served first (anti-starvation) */
	AEGIS_CNT_SMT_SKIP_KEEP,	/* adaptive: slice not re-granted, core shared + idle core exists */
	AEGIS_CNT_SMT_MIGRATE,		/* adaptive: ENQ_LAST task moved to a fully idle core */
	AEGIS_CNT_ENQ_LAST_LOCAL,	/* adaptive: ENQ_LAST task kept locally (own CPU kicked) */
	AEGIS_CNT_TICK_BOUND,		/* adaptive: tick ended a non-latency task's slice for waiting LAT tasks */
	AEGIS_CNT_VICTIM_LOCAL,		/* adaptive: preempted victim re-inserted into its own CPU's local DSQ */
	AEGIS_CNT_LAT_TIMER_ARM,	/* adaptive --lat-timer-us: LAT wait timer started (from enqueue or re-armed) */
	AEGIS_CNT_LAT_TIMER_FIRE,	/* ... timer callback ran */
	AEGIS_CNT_LAT_TIMER_KICK,	/* ... CPU running a non-latency task kicked with SCX_KICK_PREEMPT */
	AEGIS_CNT_LAT_TIMER_ERR,	/* ... bpf_timer_start() failed (must stay 0) */
	AEGIS_CNT_MIG_DIRECT,		/* diagnostic: migrated after idle direct dispatch */
	AEGIS_CNT_MIG_LAT,		/* diagnostic: migrated after LAT insertion */
	AEGIS_CNT_MIG_BATCH,		/* diagnostic: migrated after BATCH insertion */
	AEGIS_CNT_MIG_PREEMPT,		/* diagnostic: migrated after wakeup preemption */
	AEGIS_CNT_MIG_SMT,		/* diagnostic: migrated after ENQ_LAST idle-core placement */
	AEGIS_CNT_MIG_VICTIM,		/* diagnostic: migrated after victim-local insertion */
	AEGIS_CNT_MIG_OTHER,		/* diagnostic: migrated with no recognized placement */
	AEGIS_CNT_LOCAL_PICK,		/* local-dispatch: task selected on its previous CPU */
	AEGIS_CNT_LOCAL_FALLBACK,	/* local-dispatch: ordinary ordered DSQ selection */
	AEGIS_CNT_WG_ADOPT,		/* wake-group: a task adopted (or propagated) a group label */
	AEGIS_CNT_WG_NOPREEMPT,		/* wake-group: victim CPU skipped, its task is in the wakee's group */
	AEGIS_CNT_LLC_OWN,		/* llc-batch: BATCH task taken from the dispatching CPU's LLC DSQ */
	AEGIS_CNT_LLC_STEAL,		/* llc-batch: BATCH task taken from another LLC's DSQ */
	AEGIS_CNT_LLC_STEAL_AGED,	/* ... of which: foreign head older than own head by > 2 slices */
	AEGIS_CNT_LOCAL_TIMER_KICK,	/* local-timer: CPU kicked, cpu_bound task ahead of a local waiter */
	AEGIS_CNT_AT_WAKE_N,		/* autotune signals: wakeups of latency-class tasks that reached a CPU */
	AEGIS_CNT_AT_WAKE_NS,		/* ... sum of their wakeup-to-running wait (ns) */
	AEGIS_CNT_AT_WAKE_SLOW,		/* ... of which waited more than at_slow_ns (tail proxy) */
	AEGIS_CNT_AT_RUN_BATCH_NS,	/* autotune signals: CPU time charged to cpu_bound tasks (ns) */
	AEGIS_CNT_AT_MIGRATE,		/* autotune signals: task started on another CPU than its last one */
	AEGIS_CNT_SYNC_GUARD,		/* Phase 13e: sync wake hint dropped (waker not a latency task) */
	AEGIS_CNT_PREV_IDLE,		/* Phase 13f: wakeup kept on its idle prev_cpu before the idle-core search */
	AEGIS_CNT_ROLE_LOOKUP,		/* Phase 16: role_map lookups (cache refresh after a role_gen bump) */
	AEGIS_CNT_PACK,			/* Phase 17: wakeup placed on an idle CPU of the pack set */
	AEGIS_CNT_VICTIM_DRAIN,		/* Phase 18: victim sent to the shared DSQs (no dispatch() for 100 ms) */
	AEGIS_CNT_KTHREAD_BOOST,	/* Phase 20: waking per-CPU kthread inserted locally with preemption */
	AEGIS_CNT_FAIR_KEEP,		/* Phase 20b: expired prev kept (its vtime is not after the queue head) */
	AEGIS_CNT_SYNC_HIT,		/* Phase 21: sync waker blocked within sync_learn_ns */
	AEGIS_CNT_SYNC_MISS,		/* Phase 21: sync waker kept running (or woke again) */
	AEGIS_CNT_SYNC_HONOUR,		/* Phase 21: sync hint kept because the waker learned to block */
	AEGIS_CNT_LAS_FRESH,		/* Phase 22: LAT insert with no service attained since wakeup */
	AEGIS_CNT_LAS_AGED,		/* Phase 22: LAT insert with some service attained (key pushed back) */
	AEGIS_CNT_CODEL_ON,		/* Phase 23: window closed with min LAT sojourn > target */
	AEGIS_CNT_CODEL_OFF,		/* Phase 23: window closed with min LAT sojourn <= target */
	AEGIS_CNT_CODEL_DEMOTE,		/* Phase 23: heavy LAT task sent to BATCH while CoDel is on */
	AEGIS_CNT_PREFCORE,		/* Phase 25: latency wakeup placed on an idle preferred (CPPC) CPU */
	AEGIS_CNT_STEAL_COLD,		/* Phase 24: steal took a cache-cold task, not the head */
	AEGIS_CNT_STEAL_HOT_ONLY,	/* Phase 24: only cache-hot candidates seen, head taken */
	AEGIS_CNT_REALLOC_UP,		/* Phase 26: one more fast-turnover core granted to latency work */
	AEGIS_CNT_REALLOC_DOWN,		/* Phase 26: one fast-turnover core given back to batch */
	AEGIS_CNT_REALLOC_SHORT,	/* Phase 26: batch task started with a short slice on a granted CPU */
	AEGIS_CNT_QOS_BG,		/* Phase 27: bg-role wakeup placed in the pack set */
	AEGIS_CNT_QOS_FG,		/* Phase 27: audio/render/fg wakeup placed on a preferred core */
	AEGIS_CNT_LAT_STEAL,		/* Phase 28: --llc-lat, LAT task taken from another LLC's LAT DSQ */
	AEGIS_CNT_CG_THROTTLE,		/* Phase 28: --cgroup-max, task parked (group over quota) */
	AEGIS_CNT_CG_RELEASE,		/* Phase 28: --cgroup-max, parked task released */
	AEGIS_CNT_IMMED_REENQ,		/* Phase 30: --enq-immed, task handed back by the kernel (SCX_ENQ_REENQ) */
	AEGIS_CNT_IMMED_KICK,		/* Phase 30: --enq-immed, idle CPU kicked for a handed-back task */
	AEGIS_CNT_VCLOCK_RESUME,	/* Phase 30: --vclock-fresh, resume that did not advance vtime_now */
	AEGIS_CNT_SELF_BOOST,		/* Phase 30: --self-boost, loader thread inserted at the head of its CPU */
	AEGIS_CNT_VCLOCK_DIRECT,	/* Phase 31: --vclock-queued, direct local insert that did not advance vtime_now */
	AEGIS_CNT_ACCT_REGRANT,		/* Phase 31: slice grew during the run (re-grant); charged anyway */
	AEGIS_CNT_ACCT_MIS_OTHER,	/* Phase 31: charge skipped, the CPU's run record belongs to another task */
	AEGIS_CNT_ACCT_MIS_NONE,	/* Phase 31: charge skipped, no run record open on this CPU */
	AEGIS_CNT_ACCT_MIS_LOWW,	/* Phase 31: charge skipped for a task with weight < 100 (nice > 0) */
	AEGIS_CNT_VICTIM_BEHIND,	/* Phase 31: preempted victim too far behind the BATCH head: re-queued in order */
	AEGIS_CNT_WAKE_LLC,		/* Phase 31: --wake-llc, saturated wakeup moved to the waker's CPU (other LLC) */
	AEGIS_CNT_SYNC_AFFINE,		/* Phase 33: --sync-affine, sync wakeup placed on an idle CPU of the waker's LLC */
	AEGIS_CNT_CPUPERF_SET,		/* Phase 32 E3: --cpuperf, frequency target changed (scx_bpf_cpuperf_set) */
	AEGIS_CNT_VICTIM_LATY,		/* Phase 36: --victim-lat-yield, preempted victim sent to BATCH because a LAT task waits */
	AEGIS_CNT_LAT_NOVICTIM,		/* Phase 37: LAT wakeup with preemption enabled that found no cpu_bound victim */
	AEGIS_CNT_VICTIM_ANY,		/* Phase 37: --victim-any, a mixed CPU claimed instead */
	AEGIS_CNT_NV_AFFINITY,		/* Phase 37: --victim-any scan, CPU outside the task's affinity */
	AEGIS_CNT_NV_RESERVED,		/* Phase 37: --victim-any scan, CPU already reserved by another wakeup */
	AEGIS_CNT_NV_GROUP,		/* Phase 37: --victim-any scan, CPU runs the task's wake group */
	AEGIS_CNT_NV_UNKNOWN,		/* Phase 37: --victim-any scan, CPU idle or running an unclassified task */
	AEGIS_CNT_NV_LAT,		/* Phase 37: --victim-any scan, CPU runs a latency-class task */
	AEGIS_CNT_NV_RACE,		/* Phase 37: --victim-any scan, CPU turned cpu_bound since the first pass */
	AEGIS_CNT_PREEMPT_UNKNOWN,	/* Phase 37b: --preempt-unknown, UNKNOWN-class wakeup tried to preempt */
	AEGIS_CNT_SYNC_LOCAL,		/* Phase 38: --sync-local, saturated sync wakeup put in the waker's local DSQ */
	AEGIS_CNT_SYNC_LOCAL_YIELD,	/* Phase 38: --sync-local skipped after sync_local_burst inserts while shared DSQs waited */
	AEGIS_CNT_CACHE_HEAVY,		/* Phase 39: --cache-spread, a task became L3-heavy */
	AEGIS_CNT_CACHE_SPREAD_WAKE,	/* Phase 39: --cache-spread, heavy wakeup placed on a less loaded LLC */
	AEGIS_CNT_CACHE_SPREAD_SKIP,	/* Phase 39: --cache-spread, slice not re-granted to move a heavy task */
	AEGIS_CNT_CACHE_SPREAD_MOVE,	/* Phase 39: --cache-spread, heavy task moved at slice end */
	AEGIS_CNT_CACHE_MISS_NONE,	/* Phase 39: slice-end move found no other heavy task in the LLC any more */
	AEGIS_CNT_CACHE_MISS_NOBETTER,	/* Phase 39: slice-end move found no better LLC with an idle CPU */
	AEGIS_CNT_CACHE_MISS_RACE,	/* Phase 39: slice-end move lost the idle CPU claim */
	AEGIS_CNT_CACHE_SPREAD_QUEUE,	/* Phase 40: saturated, heavy task queued on a less loaded LLC */
	AEGIS_CNT_POLICY_VIOLATION,	/* Phase 41: partial mode, a task entered sched_ext without the SCHED_EXT policy */
	AEGIS_CNT_DISPATCH_EMPTY,	/* Phase 41: dispatch() with no prev to keep and every shared DSQ empty */
	AEGIS_CNT_PREEMPT_MIXED,	/* GAMING-02: --preempt-mixed, light MIXED wakeup tried to preempt */
	AEGIS_CNT_VICTIM_NOT_WAKER,	/* GAMING-03: --victim-not-waker, the waker's CPU skipped as victim */
	AEGIS_CNT_BATCH_LAG_PREEMPT,	/* GAMING-03: --batch-lag-preempt, lagging cpu_bound wakeup preempted */
	AEGIS_CNT_BATCH_LAG_TICK,	/* GAMING-03: --batch-lag-preempt, tick ended a slice for a lagging BATCH head */
	AEGIS_CNT_CP_PREDICT,		/* SERVER-04: --cp-shadow, a block predicted "waits for its usual waker" */
	AEGIS_CNT_CP_HIT,		/* SERVER-04: the next wakeup of a predicted block came from that waker */
	AEGIS_CNT_CP_MISS,		/* SERVER-04: the next wakeup came from another task or an interrupt */
	AEGIS_CNT_CP_HOLDER_RUNNING,	/* SERVER-04: at the block, the predicted holder was on a CPU */
	AEGIS_CNT_CP_HOLDER_WAITING,	/* SERVER-04: at the block, the holder was runnable but waiting */
	AEGIS_CNT_CP_HOLDER_BUILTIN,	/* SERVER-04: the waiting holder sat in a built-in (local/global) DSQ */
	AEGIS_CNT_CP_HOLDER_BLOCKED,	/* SERVER-04: the usual waker was blocked itself (no prediction) */
	AEGIS_CNT_CP_WAITED,		/* SERVER-04: holder run-queue waits measured (block -> holder runs) */
	AEGIS_CNT_CP_WAIT_NS,		/* SERVER-04: sum of those waits, ns (the most a boost could remove) */
	AEGIS_CNT_CP_WAIT_LONG,		/* SERVER-04: those waits over 50 µs */
	AEGIS_CNT_UNKNOWN_BATCH,	/* INF-03: CPU-heavy unknown-class task sent to BATCH instead of LAT */
	AEGIS_CNT_SIB_NOPREEMPT,	/* DECK-01: --sibling-guard, victim CPU skipped, it runs a thread of the wakee's process */
	AEGIS_CNT_CP_LOAN,		/* SERVER-02 L1: --cp-loan, a recent waker of latency work re-queued at the BATCH head */
	AEGIS_CNT_LAT_CAP,		/* FAIR-B: --lat-cpu-cap, latency-class task over its CPU share queued as MIXED */
	AEGIS_CNT_CP_LOAN_KICK,		/* SERVER-02 L1: --cp-loan, that requeue preempted a cpu_bound task instead */
	AEGIS_CNT_FX_WAIT,		/* SERVER-02 L1: --futex-boost, a waiter named a mutex holder of its process */
	AEGIS_CNT_FX_QUEUED,		/* SERVER-02 L1: --futex-boost, that holder waited in a user DSQ when the waiter slept */
	AEGIS_CNT_FX_KICK,		/* SERVER-02 L1: --futex-boost, a cpu_bound CPU was claimed and kicked to pull it */
	AEGIS_CNT_FX_PULL,		/* SERVER-02 L1: --futex-boost, dispatch() pulled the holder */
	AEGIS_CNT_FX_REQ,		/* SERVER-02 L1: --futex-boost, a boosted holder preempted/expired re-queued at the head */
	AEGIS_CNT_FX_RUNNING,		/* SERVER-02 L1: --futex-boost, the holder was running when the waiter slept */
	AEGIS_CNT_FX_LOCAL,		/* SERVER-02 L1: --futex-boost, the holder waited in a CPU's local DSQ (mode 2: that CPU kicked) */
	AEGIS_CNT_FX_OFF,		/* SERVER-02 L1: --futex-boost, the holder was in no DSQ and not running (blocked) */
	AEGIS_CNT_FX_NOPREEMPT,		/* SERVER-02 L1: --futex-boost mode 8, victim CPU skipped: it runs a holder with waiters */
	AEGIS_CNT_UNK_HOT_WIN,		/* FAIR-E: --unknown-churn-pm, 500 ms windows with the unknown-churn rule on */
	AEGIS_CNT_LAT_HOT_WIN,		/* FAIR-F: --lat-cap-gate-pm, 500 ms windows with the --lat-cpu-cap rule on */
	AEGIS_NR_COUNTERS,
};

/* Phase 16: user-space roles (role_map value), see userspace/src/roles.rs */
enum aegis_role {
	AEGIS_ROLE_NONE		= 0,
	AEGIS_ROLE_AUDIO	= 1,
	AEGIS_ROLE_RENDER	= 2,
	AEGIS_ROLE_FG		= 3,
	AEGIS_ROLE_BG		= 4,
};
#define AEGIS_ROLE_MAX_ENTRIES	16384

/* Bounds enforced by the loader (and asserted in BPF for defence in depth). */
#define AEGIS_SLICE_MIN_NS	(50ULL * 1000)		/* 50 us */
#define AEGIS_SLICE_MAX_NS	(100ULL * 1000 * 1000)	/* 100 ms */
#define AEGIS_SLICE_DFL_NS	(20ULL * 1000 * 1000)	/* 20 ms, same as kernel SCX_SLICE_DFL */

/* Phase 11 (ADR 0014): tunables writable at runtime (BPF .data, see aegis.bpf.c `tun`). */
struct aegis_tunables {
	__u64 lat_timer_ns;	/* LAT wait bound by a BPF timer, 0 = off (E/tick only) */
	__u64 slice_lat_ns;	/* class C slice for latency classes */
	__u64 slice_batch_ns;	/* class C slice for cpu_bound */
	__u32 clamp_head_pm;	/* light sleepers (e_cpu <= N permille) join the head, 0 = off */
	__u32 lat_burst;	/* LAT picks before BATCH is served (anti-starvation) */
};

#define AEGIS_MAX_CPUS		256
#define AEGIS_MAX_LLCS		32	/* --llc-batch: one BATCH DSQ per LLC */
#define AEGIS_POLICY_SIMPLE	0
#define AEGIS_POLICY_ADAPTIVE	1

#endif /* __AEGIS_INTF_H */
