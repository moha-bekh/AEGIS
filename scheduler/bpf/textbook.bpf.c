/* SPDX-License-Identifier: MIT OR GPL-2.0 */
/*
 * scx-textbook — classic CPU scheduling policies on sched_ext, as reference points for Aegis
 * (docs/phase-35.md). One BPF object, the policy is chosen by the loader (rodata `policy`):
 *
 *   0 fifo     one global FIFO queue, no preemption (1 s safety slice: watchdog)
 *   1 rr       one global FIFO queue, fixed quantum (slice_ns, default 10 ms)
 *   2 mlfq     OSTEP ch. 8: 8 levels, quantum 2 ms << level, demotion when the allotment of the
 *              level is used (rule 4), new tasks at the top (rule 3), periodic boost to the top
 *              every boost_ns (rule 5), a higher level preempts a lower one (rule 1)
 *   3 lottery  OSTEP ch. 9: random winner weighted by tickets (= nice weight), quantum slice_ns
 *   4 stride   OSTEP ch. 9: pass += quantum used * 100 / tickets, lowest pass runs; a waking
 *              task never runs behind the global pass (no sleeper credit), no preemption
 *   5 cfs      Linux 2.6.23-6.5 CFS model: vruntime, sleeper credit (min_vruntime - latency/2),
 *              slice = max(latency / nr_running, min_granularity), wakeup preemption when the
 *              wakee's vruntime is ahead by more than the wakeup granularity
 *   6 o1       Linux 2.6.0-2.6.22 O(1) model: 40 static levels +- 5 sleep_avg bonus, active and
 *              expired arrays, timeslice from nice (100 ms at nice 0), interactive tasks go back
 *              to the active array unless the expired array starves, priority preemption
 *   7 bfs      Con Kolivas' BFS: one queue ordered by virtual deadline = now + rr_interval *
 *              prio_ratio(nice), rr_interval 6 ms, preempts the running task with the latest
 *              deadline
 *   8 sjf      shortest predicted burst first (exponential average, alpha = 1/2), non
 *              preemptive, with ageing: key = enqueue time + 8 * predicted burst
 *
 * An idle CPU found at wakeup (scx_bpf_select_cpu_dfl) runs the task at once in every policy.
 * Partial mode only: only SCHED_EXT tasks are scheduled here.
 */
#include <scx/common.bpf.h>

char _license[] SEC("license") = "Dual MIT/GPL";

enum { P_FIFO, P_RR, P_MLFQ, P_LOTTERY, P_STRIDE, P_CFS, P_O1, P_BFS, P_SJF, P_NR };

const volatile u32 policy;
const volatile u64 slice_ns = 10ULL * 1000 * 1000;
const volatile u64 boost_ns = 1000ULL * 1000 * 1000;	/* MLFQ rule 5 period */
const volatile u32 nr_cpus_rd = 1;
const volatile u64 compiled_switch_partial = SCX_OPS_SWITCH_PARTIAL;
/* CFS tunables, scaled like the kernel (factor 1 + ilog2(min(ncpus, 8))): set by the loader */
const volatile u64 cfs_latency_ns = 24ULL * 1000 * 1000;
const volatile u64 cfs_min_gran_ns = 3ULL * 1000 * 1000;
const volatile u64 cfs_wakeup_gran_ns = 4ULL * 1000 * 1000;

UEI_DEFINE(uei);

#define SAFETY_SLICE	(1000ULL * 1000 * 1000)
#define FIFO_DSQ	0
#define VTIME_DSQ	1
#define MLFQ_DSQ0	10	/* 10..17 */
#define MLFQ_LEVELS	8
#define MLFQ_Q0		(2ULL * 1000 * 1000)
#define O1_DSQ0		100	/* 100..149 active set 0, 150..199 active set 1 */
#define O1_LEVELS	50
#define O1_MAX_SLEEP	(1000ULL * 1000 * 1000)
#define O1_STARVE	(1000ULL * 1000 * 1000)
#define BFS_RR		(6ULL * 1000 * 1000)
#define SJF_AGE_SHIFT	3
#define MAX_CPUS	512

struct tstate {
	u64 vtime;		/* stride pass / cfs vruntime / bfs deadline / sjf key */
	u64 used;		/* mlfq: time used at the current level */
	u64 started;		/* running(): start of the current run */
	u64 sleep_start;	/* quiescent(): o1 sleep_avg accounting */
	u64 sleep_avg;		/* o1 */
	u64 pred;		/* sjf: predicted burst */
	u64 burst;		/* sjf: CPU time of the current burst */
	u32 level;		/* mlfq level / o1 dynamic priority */
	u32 epoch;		/* mlfq boost epoch */
	u32 woke;		/* cfs/stride: next enqueue follows a wakeup */
	u32 expired;		/* o1: goes to the expired array on next enqueue */
};

struct {
	__uint(type, BPF_MAP_TYPE_TASK_STORAGE);
	__uint(map_flags, BPF_F_NO_PREALLOC);
	__type(key, int);
	__type(value, struct tstate);
} tstore SEC(".maps");

/* key of the task running on each CPU (lower = more urgent), for preemption decisions */
struct ccur {
	u64 key;
	u32 busy;
	u32 pad;
};
struct {
	__uint(type, BPF_MAP_TYPE_ARRAY);
	__uint(max_entries, MAX_CPUS);
	__type(key, u32);
	__type(value, struct ccur);
} curmap SEC(".maps");

u64 vtime_now;		/* stride/cfs: global pass / min_vruntime estimate (monotonic) */
u32 o1_active;		/* o1: which set is active (0/1) */
u64 o1_expired_since;	/* o1: when the first task went to the expired set */
u64 nr_preempt, nr_dispatch, nr_direct, nr_lottery_miss;

static __always_inline struct tstate *ts_of(struct task_struct *p)
{
	return bpf_task_storage_get(&tstore, p, 0, 0);
}

static __always_inline bool vbefore(u64 a, u64 b)
{
	return (s64)(a - b) < 0;
}

static __always_inline u64 weight_of(struct task_struct *p)
{
	u64 w = p->scx.weight;

	return w ? w : 1;
}

static __always_inline u32 nice_idx(struct task_struct *p)	/* 0 (nice -20) .. 39 (nice 19) */
{
	s32 sp = p->static_prio - 100;

	if (sp < 0)
		sp = 0;
	if (sp > 39)
		sp = 39;
	return sp;
}

/* O(1): timeslice from the static priority (kernel/sched.c, 2.6.22: DEF 100 ms, 5..800 ms) */
static __always_inline u64 o1_slice(struct task_struct *p)
{
	u32 sp = nice_idx(p) + 100;
	u64 ms = sp < 120 ? (140 - sp) * 20 : (140 - sp) * 5;

	return ms * 1000 * 1000;
}

static __always_inline u32 o1_bonus(struct tstate *t)	/* 0..10, 5 = neutral */
{
	u64 b = t->sleep_avg * 10 / O1_MAX_SLEEP;

	return b > 10 ? 10 : b;
}

static __always_inline u32 o1_prio(struct task_struct *p, struct tstate *t)
{
	s32 d = (s32)nice_idx(p) + 5 - (s32)o1_bonus(t);

	if (d < 0)
		d = 0;
	if (d >= O1_LEVELS)
		d = O1_LEVELS - 1;
	return d;
}

/* BFS prio_ratio: 128 at nice -20, +10 % per nice level (1.1^39 ~ 41) */
static __always_inline u64 bfs_ratio(struct task_struct *p)
{
	u64 r = 128;
	u32 i, n = nice_idx(p);

	bpf_for(i, 0, 40) {
		if (i >= n)
			break;
		r = r * 11 / 10;
	}
	return r;
}

static __always_inline u64 cfs_slice(void)
{
	u64 nr = (u64)scx_bpf_dsq_nr_queued(VTIME_DSQ) / (nr_cpus_rd ? nr_cpus_rd : 1) + 1;
	u64 s = cfs_latency_ns / nr;

	return s < cfs_min_gran_ns ? cfs_min_gran_ns : s;
}

static __always_inline u64 slice_of(struct task_struct *p, struct tstate *t)
{
	switch (policy) {
	case P_FIFO:
	case P_SJF:
		return SAFETY_SLICE;
	case P_MLFQ: {
		u64 q = MLFQ_Q0 << (t ? (t->level & 7) : 0);
		u64 left = t && t->used < q ? q - t->used : q;

		return left < 100000 ? 100000 : left;
	}
	case P_CFS:
		return cfs_slice();
	case P_O1:
		return o1_slice(p);
	case P_BFS:
		return BFS_RR;
	default:
		return slice_ns;
	}
}

/* urgency key of @p for preemption (lower = more urgent); only for preemptive policies */
static __always_inline u64 key_of(struct task_struct *p, struct tstate *t)
{
	switch (policy) {
	case P_MLFQ:
	case P_O1:
		return t->level;
	default:
		return t->vtime;
	}
}

static __always_inline bool preemptive(void)
{
	return policy == P_MLFQ || policy == P_CFS || policy == P_O1 || policy == P_BFS;
}

/* Kick the allowed CPU running the least urgent task if @p is more urgent by > margin. */
static __always_inline void maybe_preempt(struct task_struct *p, struct tstate *t)
{
	u64 k = key_of(p, t), worst = 0, margin = 0;
	s32 victim = -1;
	u32 i;

	if (policy == P_CFS)
		margin = cfs_wakeup_gran_ns * 100 / weight_of(p);
	bpf_for(i, 0, nr_cpus_rd) {
		struct ccur *c;

		if (i >= MAX_CPUS)
			break;
		c = bpf_map_lookup_elem(&curmap, &i);
		if (!c || !c->busy || !bpf_cpumask_test_cpu(i, p->cpus_ptr))
			continue;
		if (victim < 0 || (policy == P_MLFQ || policy == P_O1 ? c->key > worst : vbefore(worst, c->key))) {
			worst = c->key;
			victim = i;
		}
	}
	if (victim < 0)
		return;
	if (policy == P_MLFQ || policy == P_O1 ? k < worst : vbefore(k + margin, worst)) {
		scx_bpf_kick_cpu(victim, SCX_KICK_PREEMPT);
		__sync_fetch_and_add(&nr_preempt, 1);
	}
}

static __always_inline void mlfq_boost(struct tstate *t)
{
	u32 e = scx_bpf_now() / boost_ns;

	if (t->epoch != e) {
		t->epoch = e;
		t->level = 0;
		t->used = 0;
	}
}

s32 BPF_STRUCT_OPS(tb_select_cpu, struct task_struct *p, s32 prev_cpu, u64 wake_flags)
{
	struct tstate *t = ts_of(p);
	bool idle = false;
	s32 cpu;

	cpu = scx_bpf_select_cpu_dfl(p, prev_cpu, wake_flags, &idle);
	if (idle && t) {
		if (policy == P_MLFQ)
			mlfq_boost(t);
		scx_bpf_dsq_insert(p, SCX_DSQ_LOCAL, slice_of(p, t), 0);
		__sync_fetch_and_add(&nr_direct, 1);
	}
	return cpu;
}

void BPF_STRUCT_OPS(tb_enqueue, struct task_struct *p, u64 enq_flags)
{
	struct tstate *t = ts_of(p);
	u64 now = scx_bpf_now(), sl;

	if (!t) {
		scx_bpf_dsq_insert(p, FIFO_DSQ, slice_ns, enq_flags);
		return;
	}
	sl = slice_of(p, t);
	switch (policy) {
	case P_FIFO:
	case P_RR:
	case P_LOTTERY:
		scx_bpf_dsq_insert(p, FIFO_DSQ, sl, enq_flags);
		break;
	case P_MLFQ:
		mlfq_boost(t);
		scx_bpf_dsq_insert(p, MLFQ_DSQ0 + (t->level & 7), sl, enq_flags);
		break;
	case P_STRIDE:
		if (t->woke && vbefore(t->vtime, vtime_now))
			t->vtime = vtime_now;
		t->woke = 0;
		scx_bpf_dsq_insert_vtime(p, VTIME_DSQ, sl, t->vtime, enq_flags);
		break;
	case P_CFS: {
		u64 floor = vtime_now - cfs_latency_ns / 2;

		if (t->woke && vbefore(t->vtime, floor))
			t->vtime = floor;	/* GENTLE_FAIR_SLEEPERS credit */
		t->woke = 0;
		scx_bpf_dsq_insert_vtime(p, VTIME_DSQ, sl, t->vtime, enq_flags);
		break;
	}
	case P_O1: {
		u32 set = o1_active & 1;

		t->level = o1_prio(p, t);
		if (t->expired) {
			set ^= 1;
			t->expired = 0;
			if (!o1_expired_since)
				o1_expired_since = now;
		}
		scx_bpf_dsq_insert(p, O1_DSQ0 + set * O1_LEVELS + t->level, sl, enq_flags);
		break;
	}
	case P_BFS:
		scx_bpf_dsq_insert_vtime(p, VTIME_DSQ, sl, t->vtime, enq_flags);
		break;
	case P_SJF:
		t->vtime = now + (t->pred << SJF_AGE_SHIFT);
		scx_bpf_dsq_insert_vtime(p, VTIME_DSQ, sl, t->vtime, enq_flags);
		break;
	}
	if (preemptive() && !(enq_flags & SCX_ENQ_PREEMPT))
		maybe_preempt(p, t);
}

static __always_inline bool lottery_pick(void)
{
	struct task_struct *q;
	u64 total = 0, win, acc = 0;

	/* DSQ iterators are bounded by the kernel: no loop counter (it kept the verifier from
	 * converging: 1M instructions) */
	/* raw weight (never 0 for a live task): weight_of()'s branch made each term a constant
	 * and the verifier never converged ("sequence of 8193 jumps is too complex") */
	bpf_for_each(scx_dsq, q, FIFO_DSQ, 0)
		total += q->scx.weight;
	if (!total)
		return false;
	win = bpf_get_prandom_u32() % total;
	bpf_for_each(scx_dsq, q, FIFO_DSQ, 0) {
		acc += q->scx.weight;
		if (acc > win) {
			if (scx_bpf_dsq_move(BPF_FOR_EACH_ITER, q, SCX_DSQ_LOCAL, 0))
				return true;
			break;
		}
	}
	__sync_fetch_and_add(&nr_lottery_miss, 1);
	return scx_bpf_dsq_move_to_local(FIFO_DSQ, 0);
}

void BPF_STRUCT_OPS(tb_dispatch, s32 cpu, struct task_struct *prev)
{
	u32 i;

	__sync_fetch_and_add(&nr_dispatch, 1);
	switch (policy) {
	case P_FIFO:
	case P_RR:
		scx_bpf_dsq_move_to_local(FIFO_DSQ, 0);
		return;
	case P_LOTTERY:
		lottery_pick();
		return;
	case P_MLFQ:
		bpf_for(i, 0, MLFQ_LEVELS) {
			if (scx_bpf_dsq_move_to_local(MLFQ_DSQ0 + i, 0))
				return;
		}
		return;
	case P_O1: {
		u32 set = o1_active & 1;

		bpf_for(i, 0, O1_LEVELS) {
			if (scx_bpf_dsq_move_to_local(O1_DSQ0 + set * O1_LEVELS + i, 0))
				return;
		}
		/* active set empty: swap arrays (2.6 O(1) array switch) */
		bpf_for(i, 0, O1_LEVELS) {
			if (scx_bpf_dsq_nr_queued(O1_DSQ0 + (set ^ 1) * O1_LEVELS + i) > 0) {
				__sync_val_compare_and_swap(&o1_active, set, set ^ 1);
				o1_expired_since = 0;
				break;
			}
		}
		set = o1_active & 1;
		bpf_for(i, 0, O1_LEVELS) {
			if (scx_bpf_dsq_move_to_local(O1_DSQ0 + set * O1_LEVELS + i, 0))
				return;
		}
		return;
	}
	default:
		scx_bpf_dsq_move_to_local(VTIME_DSQ, 0);
		return;
	}
}

void BPF_STRUCT_OPS(tb_runnable, struct task_struct *p, u64 enq_flags)
{
	struct tstate *t = ts_of(p);
	u64 now;

	if (!t)
		return;
	now = scx_bpf_now();
	t->woke = 1;
	if (policy == P_O1 && t->sleep_start) {
		t->sleep_avg += now - t->sleep_start;
		if (t->sleep_avg > O1_MAX_SLEEP)
			t->sleep_avg = O1_MAX_SLEEP;
	}
	if (policy == P_BFS && vbefore(t->vtime, now))
		t->vtime = now + BFS_RR * bfs_ratio(p) / 128;	/* deadline expired while asleep */
}

void BPF_STRUCT_OPS(tb_running, struct task_struct *p)
{
	struct tstate *t = ts_of(p);
	u32 cpu = bpf_get_smp_processor_id();
	struct ccur *c;

	if (!t)
		return;
	t->started = scx_bpf_now();
	if ((policy == P_STRIDE || policy == P_CFS) && vbefore(vtime_now, t->vtime))
		vtime_now = t->vtime;
	c = bpf_map_lookup_elem(&curmap, &cpu);
	if (c) {
		c->key = key_of(p, t);
		c->busy = 1;
	}
}

void BPF_STRUCT_OPS(tb_stopping, struct task_struct *p, bool runnable)
{
	struct tstate *t = ts_of(p);
	u32 cpu = bpf_get_smp_processor_id();
	struct ccur *c;
	u64 now, ran;

	c = bpf_map_lookup_elem(&curmap, &cpu);
	if (c)
		c->busy = 0;
	if (!t)
		return;
	now = scx_bpf_now();
	ran = now - t->started;
	switch (policy) {
	case P_MLFQ:
		t->used += ran;
		if (t->used >= (MLFQ_Q0 << (t->level & 7))) {	/* rule 4: allotment = quantum */
			if (t->level < MLFQ_LEVELS - 1)
				t->level++;
			t->used = 0;
		}
		break;
	case P_STRIDE:
	case P_CFS:
		t->vtime += ran * 100 / weight_of(p);
		break;
	case P_O1:
		t->sleep_avg = t->sleep_avg > ran ? t->sleep_avg - ran : 0;
		if (runnable && !p->scx.slice) {	/* timeslice used up */
			bool interactive = o1_bonus(t) >= 7;	/* TASK_INTERACTIVE at nice 0 */
			bool starving = o1_expired_since && now - o1_expired_since > O1_STARVE;

			t->expired = !interactive || starving;
		}
		break;
	case P_BFS:
		if (runnable && !p->scx.slice)
			t->vtime = now + BFS_RR * bfs_ratio(p) / 128;
		break;
	case P_SJF:
		t->burst += ran;
		if (!runnable) {
			t->pred = (t->pred + t->burst) / 2;
			t->burst = 0;
		}
		break;
	}
}

void BPF_STRUCT_OPS(tb_quiescent, struct task_struct *p, u64 deq_flags)
{
	struct tstate *t = ts_of(p);

	if (t)
		t->sleep_start = scx_bpf_now();
}

s32 BPF_STRUCT_OPS(tb_init_task, struct task_struct *p, struct scx_init_task_args *args)
{
	struct tstate *t = bpf_task_storage_get(&tstore, p, 0, BPF_LOCAL_STORAGE_GET_F_CREATE);
	u64 now = scx_bpf_now();

	if (!t)
		return -ENOMEM;
	t->vtime = policy == P_BFS ? now + BFS_RR * bfs_ratio(p) / 128 : vtime_now;
	t->sleep_avg = O1_MAX_SLEEP / 2;	/* neutral bonus */
	t->pred = 1000 * 1000;			/* 1 ms initial guess */
	t->epoch = now / boost_ns;
	return 0;
}

s32 BPF_STRUCT_OPS_SLEEPABLE(tb_init)
{
	s32 ret;
	u32 i;

	ret = scx_bpf_create_dsq(FIFO_DSQ, -1);
	if (ret)
		return ret;
	ret = scx_bpf_create_dsq(VTIME_DSQ, -1);
	if (ret)
		return ret;
	bpf_for(i, 0, MLFQ_LEVELS) {
		ret = scx_bpf_create_dsq(MLFQ_DSQ0 + i, -1);
		if (ret)
			return ret;
	}
	bpf_for(i, 0, 2 * O1_LEVELS) {
		ret = scx_bpf_create_dsq(O1_DSQ0 + i, -1);
		if (ret)
			return ret;
	}
	return 0;
}

void BPF_STRUCT_OPS(tb_exit, struct scx_exit_info *ei)
{
	UEI_RECORD(uei, ei);
}

SCX_OPS_DEFINE(textbook_ops,
	       .select_cpu		= (void *)tb_select_cpu,
	       .enqueue			= (void *)tb_enqueue,
	       .dispatch		= (void *)tb_dispatch,
	       .runnable		= (void *)tb_runnable,
	       .running			= (void *)tb_running,
	       .stopping		= (void *)tb_stopping,
	       .quiescent		= (void *)tb_quiescent,
	       .init_task		= (void *)tb_init_task,
	       .init			= (void *)tb_init,
	       .exit			= (void *)tb_exit,
	       .flags			= SCX_OPS_SWITCH_PARTIAL,
	       .timeout_ms		= 30000,
	       .name			= "textbook");
