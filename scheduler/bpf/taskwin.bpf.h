/* SPDX-License-Identifier: MIT OR GPL-2.0 */
/*
 * Aegis Phase 02 — per-task behaviour aggregation, independent of where the events come from
 * (ADR 0008). The caller provides abstract events: wakeup, switch-in, switch-out (with the
 * state the task left in), exit. Today: tp_btf observer (observe.bpf.c). Later: Aegis callbacks.
 *
 * Concurrency: events of one task are serialized by the rq lock of the rq it is on (wakeup is
 * traced in ttwu with the target rq locked; switches run under the CPU's rq lock), so the
 * per-task state needs no lock. Windows are emitted lazily at the task's next event.
 */
#ifndef __AEGIS_TASKWIN_BPF_H
#define __AEGIS_TASKWIN_BPF_H

#include "taskwin.h"

#define TW_TASK_RUNNING		0x0000
#define TW_TASK_UNINTERRUPTIBLE	0x0002
#define TW_TASK_NOLOAD		0x0400

const volatile __u64 tw_window_ns = 100ULL * 1000 * 1000;
const volatile __u32 taskwin_rec_size = sizeof(struct taskwin_rec);
/* Classify but do not export (Aegis without --trace): nothing reads the ring buffer. */
const volatile bool tw_no_export;
/* Phase 32: publish class changes in aegis_classes (pinned by the loader, --export-classes). */
const volatile bool tw_export_classes;

struct tw_state {
	__u64 t_in;		/* switch-in time; 0 = not on CPU (as far as we saw) */
	__u64 t_runnable;	/* became runnable (wakeup or preemption); 0 = none pending */
	__u64 t_block;		/* blocked (voluntary switch-out); 0 = not blocked */
	__u64 queue_enter_ns;	/* shared DSQ enqueue timestamp for bounded locality */
	__u64 burst_acc;	/* CPU time since the last block */
	__u64 sum_in;		/* se.sum_exec_runtime at switch-in */
	__u32 last_cpu;
	__u8 last_cpu_valid;
	__u8 runnable_is_wake;
	__u8 block_is_d;
	__u8 placement_path;	/* Aegis diagnostic: most recent enqueue path */
	/* classifier state (ADR 0009) */
	__u8 cls_init;
	__u8 cls;
	__u8 role;		/* Phase 16: cached role (aegis_role), valid when role_gen matches */
	__u8 streak;
	__u32 class_changes;
	__u64 pending_ns;	/* r3: time the candidate has differed from the class */
	__u64 pred[3];		/* Phase 05: burst predictions (alpha 250, 500, 1000) */
	__u8 pred_init;
	__u64 e_cpu, e_wake, e_lburst, e_blk, e_dfrac, obs_ns;
	/* Phase 13 (--wake-group, docs/phase-13.md): decaying table of this task's wakers */
	__u32 wg_tid[4];
	__u16 wg_score[4];	/* +256 per wakeup, halved per elapsed epoch (2^27 ns ~ 134 ms) */
	__u32 wg_epoch;
	__u32 wg_group;		/* 0 = own pid (no group) */
	__u32 wg_group_epoch;	/* last epoch the group was confirmed */
	__u32 role_gen;		/* Phase 16: role_gen seen when `role` was read */
	/* Phase 21 (--sync-learn): does this task block soon after its sync wakeups? */
	__u64 sync_stamp;	/* time of its last unresolved sync wakeup; 0 = none */
	__u16 sync_score;	/* EWMA of "blocked within sync_learn_ns", 0..1024 */
	__u16 sync_n;		/* resolved samples (saturates) */
	/* Phase 22 (--las): fair vtime saved while the LAT DSQ key holds the LAS key */
	__u64 las_fair_vt;
	__u8 las_saved;
	/* Phase 30 (--vclock-fresh): preempted with slice left, next running() is a resume */
	__u8 vt_resume;
	/* GAMING-03 (--victim-not-waker): the last select_cpu() saw SCX_WAKE_SYNC */
	__u8 wake_sync;
	/* GAMING-04 (--batch-lag-mode bit 2): same-process wakeups this task made, decaying */
	__u16 fan_score;	/* +256 per wakeup, halved per wg epoch */
	__u32 fan_epoch;
	/* SERVER-04 (--cp-shadow): critical-path prediction, shadow mode */
	__u32 cp_pred;		/* pid predicted to wake this blocked task; 0 = none */
	__u64 cp_lend_ns;	/* a task blocked on this one while it was runnable-waiting; 0 = none */
	/* SERVER-02 L1 (--cp-loan): last wakeup of a latency-class task by this one; 0 = never */
	__u64 cp_wl_ns;
	__u64 cp_kick_ns;
	/* SERVER-02 L1 (--futex-boost) */
	__u64 fx_boost_ns;	/* holder side: a waiter blocked on this task's mutex; 0 = none */
	__u64 fx_set_ns;	/* waiter side: when fx_owner was named */
	__u32 fx_owner;		/* waiter side: holder of the mutex it is blocking on; 0 = none */
	/* Phase 28 (--cgroup-weight): task_group counted in cg_nr while runnable; 0 = none */
	__u64 cg_key;
	__u64 cg_saved_vt;	/* --cgroup-max: fair vtime while parked in THROTTLE_DSQ */
	/* SERVER-01 (--groups): deltas not yet added to the task's cgroup row */
	__u64 grp_wait;		/* run-queue wait since the last flush */
	__u64 grp_waker;	/* cgroup id of the last waker (0 = none / not seen) */
	__u32 grp_wakes;	/* wakeups since the last flush */
	__u64 grp_sum;		/* se.sum_exec_runtime when grp_cpu was last updated */
	__u64 grp_cpu;		/* CPU time not yet in the group row */
	__u64 grp_flushed;	/* time of the last flush */
	__u16 grp_runs;		/* runs not yet in the group row */
	__u16 grp_ewakes;	/* wakeups with a waker not yet in the edge row */
	struct taskwin_rec rec;	/* window being accumulated */
};

struct {
	__uint(type, BPF_MAP_TYPE_TASK_STORAGE);
	__uint(map_flags, BPF_F_NO_PREALLOC);
	__type(key, int);
	__type(value, struct tw_state);
} tw_store SEC(".maps");

struct {
	__uint(type, BPF_MAP_TYPE_RINGBUF);
	__uint(max_entries, 4 * 1024 * 1024);
} tw_ringbuf SEC(".maps");

struct {
	__uint(type, BPF_MAP_TYPE_PERCPU_ARRAY);
	__uint(key_size, sizeof(__u32));
	__uint(value_size, sizeof(__u64));
	__uint(max_entries, TW_NR_COUNTERS);
} tw_counters SEC(".maps");

/* Phase 32: tid -> class, for consumers outside the scheduler (cgroups daemon, qdisc marker). */
struct {
	__uint(type, BPF_MAP_TYPE_HASH);
	__uint(max_entries, 65536);
	__type(key, __u32);
	__type(value, struct tw_cls_rec);
} aegis_classes SEC(".maps");

static __always_inline void tw_cnt(__u32 idx)
{
	__u64 *c = bpf_map_lookup_elem(&tw_counters, &idx);

	if (c)
		__sync_fetch_and_add(c, 1);
}

static __always_inline __u32 tw_bucket(__u64 ns)
{
	__u64 us = ns / 1000;
	__u32 b = 0;
	int i;

	if (!us)
		return 0;
	/* b = 1 + floor(log2(us)), bounded loop for the verifier */
	for (i = 0; i < TW_NR_BUCKETS - 1; i++) {
		b++;
		us >>= 1;
		if (!us)
			break;
	}
	return b < TW_NR_BUCKETS ? b : TW_NR_BUCKETS - 1;
}

static __always_inline void tw_hist_add(struct tw_hist *h, __u64 ns)
{
	__u32 b = tw_bucket(ns);

	h->n++;
	h->sum_ns += ns;
	if (ns > h->max_ns)
		h->max_ns = ns;
	if (b < TW_NR_BUCKETS)
		h->b[b]++;
}

/* ---- classifier (ADR 0009: normative integer arithmetic, mirrored in analysis/) ---- */
#define TW_ALPHA	500ULL		/* r3 (r1/r2: 400) */
#define TW_K		2
#define TW_CAP		10000000ULL

static __always_inline __u64 tw_min(__u64 a, __u64 b)
{
	return a < b ? a : b;
}

static __always_inline __u64 tw_ewma(__u64 e, __u64 x, __u64 a)
{
	return x >= e ? e + (x - e) * a / 1000 : e - (e - x) * a / 1000;
}

/* lg(x) = 1000*floor(log2 x) + 1000*(x - 2^k)/2^k: piecewise-linear 1000*log2(x) (ADR 0009) */
static __always_inline __u64 tw_lg(__u64 x)
{
	__u64 k = 0, p = 1;
	int i;

	if (!x)
		return 0;
	for (i = 0; i < 40; i++) {	/* x <= TW_CAP < 2^24 */
		if (p << 1 > x)
			break;
		p <<= 1;
		k++;
	}
	return 1000 * k + 1000 * (x - p) / p;
}

#define TW_LG_2MS	10953ULL
#define TW_LG_4MS	11953ULL
#define TW_LG_5MS	12220ULL

static __always_inline bool tw_stay(__u8 c, struct tw_state *st)
{
	switch (c) {
	case TW_CLASS_CPU_BOUND:
		return st->e_cpu >= 500 && st->e_lburst >= TW_LG_2MS;
	case TW_CLASS_INTERACTIVE:
		return st->e_lburst <= TW_LG_4MS && st->e_wake >= 10;
	case TW_CLASS_SLEEPY_IO:
		return (st->e_blk >= 200 && st->e_dfrac >= 300) ||
		       (st->e_blk >= 400 && st->e_wake < 40);
	default:
		return false;
	}
}

static __always_inline void tw_classify(struct tw_state *st, __u64 d)
{
	struct taskwin_rec *r = &st->rec;
	__u64 blk = r->blocked_s_ns + r->blocked_d_ns;
	__u64 x_cpu, x_wake, x_burst, x_blk, x_dfrac, a, own;
	__u8 cand, rule;

	if (!d)
		d = 1;
	/* r2: shares over the task's own time (cpu + blocked), excluding runnable wait */
	own = r->cpu_ns + blk;
	x_cpu = own ? tw_min(1000, r->cpu_ns * 1000 / own) : 0;
	x_wake = tw_min(TW_CAP, (__u64)r->wakeups * 1000000000ULL / d);
	/* r3: the open burst counts as one more burst */
	x_burst = r->bursts.n + (st->burst_acc ? 1 : 0);
	x_burst = x_burst ? (r->bursts.sum_ns + st->burst_acc) / x_burst / 1000 : 0;
	x_burst = tw_lg(tw_min(TW_CAP, x_burst));	/* log domain from here on */
	x_blk = own ? tw_min(1000, blk * 1000 / own) : 0;
	x_dfrac = blk ? r->blocked_d_ns * 1000 / blk : 0;

	if (!own && st->cls_init) {	/* only waited: no information on cpu/blocked shares */
		x_cpu = st->e_cpu;
		x_blk = st->e_blk;
	}
	if (!st->cls_init) {
		st->e_cpu = x_cpu;
		st->e_wake = x_wake;
		st->e_lburst = x_burst;
		st->e_blk = x_blk;
		st->e_dfrac = x_dfrac;
		st->cls_init = 1;
	} else {
		a = tw_min(1000, TW_ALPHA * d / tw_window_ns);
		st->e_cpu = tw_ewma(st->e_cpu, x_cpu, a);
		st->e_wake = tw_ewma(st->e_wake, x_wake, a);
		st->e_lburst = tw_ewma(st->e_lburst, x_burst, a);
		st->e_blk = tw_ewma(st->e_blk, x_blk, a);
		st->e_dfrac = tw_ewma(st->e_dfrac, x_dfrac, a);
	}
	st->obs_ns += d;

	if (tw_stay(st->cls, st)) {
		cand = st->cls;
		rule = TW_RULE_STAY;
	} else if (st->e_blk >= 300 && st->e_dfrac >= 500) {
		cand = TW_CLASS_SLEEPY_IO;
		rule = TW_RULE_IO_D;
	} else if (st->e_cpu >= 700 && st->e_lburst >= TW_LG_5MS) {
		cand = TW_CLASS_CPU_BOUND;
		rule = TW_RULE_CPU;
	} else if (st->e_lburst <= TW_LG_2MS && st->e_wake >= 20) {
		cand = TW_CLASS_INTERACTIVE;
		rule = TW_RULE_INTERACTIVE;
	} else if (st->e_blk >= 500 && st->e_wake < 20) {
		cand = TW_CLASS_SLEEPY_IO;
		rule = TW_RULE_SLEEPY;
	} else {
		cand = TW_CLASS_MIXED;
		rule = TW_RULE_DEFAULT;
	}

	if (st->obs_ns < 3 * tw_window_ns) {
		st->cls = TW_CLASS_UNKNOWN;
		st->pending_ns = 0;
		st->streak = 0;
	} else if (st->cls == TW_CLASS_UNKNOWN) {
		st->cls = cand;
		st->class_changes++;
	} else if (cand == st->cls) {
		st->pending_ns = 0;
		if (st->streak < 4)
			st->streak++;
	} else {
		/* r3: confirmation by time (K windows' worth), not by window count */
		st->pending_ns += d;
		if (st->pending_ns >= TW_K * tw_window_ns) {
			st->cls = cand;
			st->pending_ns = 0;
			st->streak = 0;
			st->class_changes++;
		}
	}

	r->cls = st->cls;
	r->rule = rule;
	r->confidence = (__u32)st->streak * 250;
	r->class_changes = st->class_changes;
	r->pending = (__u32)(st->pending_ns / 1000000);	/* ms */
	r->e_cpu = st->e_cpu;
	r->e_wake = st->e_wake;
	r->e_lburst = st->e_lburst;
	r->e_blk = st->e_blk;
	r->e_dfrac = st->e_dfrac;
	r->obs_ns = st->obs_ns;
	r->open_burst_ns = st->burst_acc;
	r->pred_burst_ns = st->pred[1];
}

static __always_inline void tw_reset(struct tw_state *st, struct task_struct *p, __u64 now)
{
	__builtin_memset(&st->rec, 0, sizeof(st->rec));
	st->rec.win_start_ns = now;
	st->rec.pid = p->pid;
	st->rec.tgid = p->tgid;
	st->rec.start_time_ns = p->start_time;
}

static __always_inline void tw_emit(struct tw_state *st, struct task_struct *p, __u64 now,
				    __u32 reason)
{
	struct taskwin_rec *out;
	__u32 old_cls = st->cls;

	st->rec.win_end_ns = now;
	st->rec.reason = reason;
	tw_classify(st, now - st->rec.win_start_ns);
	if (tw_export_classes) {
		__u32 tid = p->pid;

		if (reason == TW_REASON_EXIT) {
			bpf_map_delete_elem(&aegis_classes, &tid);
		} else if (st->cls != old_cls) {
			struct tw_cls_rec cr = {
				.tgid = p->tgid,
				.cls = st->cls,
				.cgid = BPF_CORE_READ(p, cgroups, dfl_cgrp, kn, id),
				.since_ns = now,
			};

			bpf_map_update_elem(&aegis_classes, &tid, &cr, BPF_ANY);
		}
	}
	if (tw_no_export)
		return;
	st->rec.policy = p->policy;
	/* comm read at emit time: threads rename themselves, exec changes it */
	bpf_probe_read_kernel_str(st->rec.comm, sizeof(st->rec.comm), p->comm);
	st->rec.last_cpu = st->last_cpu;
	out = bpf_ringbuf_reserve(&tw_ringbuf, sizeof(*out), 0);
	if (!out) {
		tw_cnt(TW_CNT_LOST);
		return;
	}
	__builtin_memcpy(out, &st->rec, sizeof(*out));
	bpf_ringbuf_submit(out, 0);
	tw_cnt(TW_CNT_EMITTED);
}

/* Get (or create) the state of @p and roll its window if it has elapsed. */
static __always_inline struct tw_state *tw_get(struct task_struct *p, __u64 now)
{
	struct tw_state *st;

	st = bpf_task_storage_get(&tw_store, p, 0, BPF_LOCAL_STORAGE_GET_F_CREATE);
	if (!st) {
		tw_cnt(TW_CNT_STORAGE_FAIL);
		return NULL;
	}
	tw_cnt(TW_CNT_EVENTS);
	if (!st->rec.win_start_ns) {
		tw_reset(st, p, now);
	} else if (now - st->rec.win_start_ns >= tw_window_ns) {
		/*
		 * Task on CPU: charge the part of the current run already accounted by the kernel
		 * (up to its last update_curr) to the closing window, so a long run is not charged
		 * entirely to the window of its switch-out. The triggering event itself is applied to
		 * the new window.
		 */
		if (st->t_in) {
			__u64 sum = p->se.sum_exec_runtime;

			if (sum > st->sum_in) {
				st->rec.cpu_ns += sum - st->sum_in;
				st->burst_acc += sum - st->sum_in;
				st->sum_in = sum;
			}
		}
		tw_emit(st, p, now, TW_REASON_WINDOW);
		tw_reset(st, p, now);
	}
	return st;
}

static __always_inline void tw_on_wakeup(struct task_struct *p, __u64 now)
{
	struct tw_state *st = tw_get(p, now);

	if (!st || st->t_in)	/* woken before it even left the CPU: not a real wakeup */
		return;
	if (st->t_block) {
		__u64 d = now - st->t_block;

		if (st->block_is_d)
			st->rec.blocked_d_ns += d;
		else
			st->rec.blocked_s_ns += d;
		st->t_block = 0;
	}
	st->rec.wakeups++;
	st->t_runnable = now;
	st->runnable_is_wake = 1;
}

/* Phase 05 (ADR 0011): score then update the burst predictors with a completed burst. */
static const __u64 tw_pred_alpha[3] = { 250, 500, 1000 };

static __always_inline void tw_predict_burst(struct tw_state *st, __u64 b)
{
	struct taskwin_rec *r = &st->rec;
	int i;

	if (st->pred_init) {
		r->pred_n++;
		r->pred_actual_ns += b;
		for (i = 0; i < 3; i++) {
			__u64 e = b > st->pred[i] ? b - st->pred[i] : st->pred[i] - b;
			__u64 ape = b ? e * 1000 / b : 10000;

			r->pred_abs_err_ns[i] += e;
			r->pred_ape_pm[i] += ape < 10000 ? ape : 10000;
			st->pred[i] = tw_ewma(st->pred[i], b, tw_pred_alpha[i]);
		}
	} else {
		for (i = 0; i < 3; i++)
			st->pred[i] = b;
		st->pred_init = 1;
	}
	r->pred_burst_ns = st->pred[1];
}

static __always_inline void tw_on_switch_out(struct task_struct *p, __u64 now, bool preempt,
					     unsigned int prev_state)
{
	struct tw_state *st = tw_get(p, now);

	if (!st)
		return;
	if (st->t_in) {
		/*
		 * CPU time from the kernel's own accounting, not from tracepoint timestamps: the
		 * runtime of @p was updated by put_prev before trace_sched_switch (core.c __schedule),
		 * and timestamp deltas lose a fraction of a microsecond per switch (measured
		 * 2026-11-13: -3..-10% cpu_ns at ~130k switches/s).
		 */
		__u64 sum = p->se.sum_exec_runtime;
		__u64 d = sum >= st->sum_in ? sum - st->sum_in : 0;

		st->rec.cpu_ns += d;
		st->burst_acc += d;
		st->t_in = 0;
	}
	if (preempt || prev_state == TW_TASK_RUNNING) {
		st->rec.preempt_invol++;
		st->t_runnable = now;
		st->runnable_is_wake = 0;
	} else {
		st->rec.preempt_vol++;
		tw_hist_add(&st->rec.bursts, st->burst_acc);
		tw_predict_burst(st, st->burst_acc);
		st->burst_acc = 0;
		st->t_block = now;
		st->block_is_d = (prev_state & TW_TASK_UNINTERRUPTIBLE) &&
				 !(prev_state & TW_TASK_NOLOAD);
	}
}

static __always_inline void tw_on_switch_in(struct task_struct *p, __u64 now, __u32 cpu)
{
	struct tw_state *st = tw_get(p, now);

	if (!st)
		return;
	if (st->t_runnable) {
		__u64 w = now - st->t_runnable;

		st->rec.rq_wait_ns += w;
		tw_hist_add(&st->rec.rq_wait, w);
		if (st->runnable_is_wake)
			tw_hist_add(&st->rec.wake_lat, w);
		st->t_runnable = 0;
	}
	st->t_block = 0;	/* first sighting, or a wakeup we did not see */
	st->rec.switch_in++;
	if (st->last_cpu_valid && st->last_cpu != cpu)
		st->rec.migrations++;
	st->last_cpu = cpu;
	st->last_cpu_valid = 1;
	st->t_in = now;
	st->sum_in = p->se.sum_exec_runtime;
}

static __always_inline void tw_on_exit(struct task_struct *p, __u64 now)
{
	struct tw_state *st = bpf_task_storage_get(&tw_store, p, 0, 0);

	if (!st)
		return;
	if (st->t_in) {
		/* still on CPU: the runtime since the last update_curr (<= 1 tick) is not counted */
		__u64 sum = p->se.sum_exec_runtime;
		__u64 d = sum > st->sum_in ? sum - st->sum_in : 0;

		st->rec.cpu_ns += d;
		st->burst_acc += d;
		st->t_in = 0;
	}
	/* exit closes the burst in progress (a CPU-bound task otherwise never records one) */
	if (st->burst_acc)
		tw_hist_add(&st->rec.bursts, st->burst_acc);
	st->burst_acc = 0;
	tw_emit(st, p, now, TW_REASON_EXIT);
	bpf_task_storage_delete(&tw_store, p);
}

#endif /* __AEGIS_TASKWIN_BPF_H */
