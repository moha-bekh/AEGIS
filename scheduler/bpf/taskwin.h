/* SPDX-License-Identifier: MIT OR GPL-2.0 */
/*
 * Aegis — per-task window record (schema aegis.taskwin/v2: v1 + classifier, ADR 0009).
 * Shared by the BPF side (taskwin.bpf.h) and mirrored in Rust (scheduler/userspace/src/observe.rs);
 * the BPF object exports sizeof(struct taskwin_rec) so the loader refuses a layout mismatch.
 */
#ifndef __AEGIS_TASKWIN_H
#define __AEGIS_TASKWIN_H

#define TW_NR_BUCKETS	24	/* 0: <1us; i>=1: [2^(i-1), 2^i) us; 23: >= 2^22 us */
#define TW_COMM_LEN	16

/* Classifier (ADR 0009). */
enum tw_class {
	TW_CLASS_UNKNOWN = 0,
	TW_CLASS_INTERACTIVE = 1,
	TW_CLASS_CPU_BOUND = 2,
	TW_CLASS_SLEEPY_IO = 3,
	TW_CLASS_MIXED = 4,
};

enum tw_rule {
	TW_RULE_NONE = 0,
	TW_RULE_IO_D = 1,
	TW_RULE_CPU = 2,
	TW_RULE_INTERACTIVE = 3,
	TW_RULE_SLEEPY = 4,
	TW_RULE_DEFAULT = 5,
	TW_RULE_STAY = 6,
};

enum tw_reason {
	TW_REASON_WINDOW = 0,	/* window elapsed (emitted at the task's next event) */
	TW_REASON_EXIT = 1,	/* sched_process_exit */
};

struct tw_hist {
	__u32 n;
	__u32 b[TW_NR_BUCKETS];
	__u64 sum_ns;
	__u64 max_ns;
};

struct taskwin_rec {
	__u64 win_start_ns;
	__u64 win_end_ns;
	__u64 start_time_ns;	/* task_struct::start_time: disambiguates recycled pids */
	__s32 pid;
	__s32 tgid;
	char comm[TW_COMM_LEN];
	__u32 policy;
	__u32 reason;		/* enum tw_reason */
	__u64 cpu_ns;
	__u64 rq_wait_ns;
	__u64 blocked_s_ns;
	__u64 blocked_d_ns;
	__u32 wakeups;
	__u32 switch_in;
	__u32 preempt_vol;
	__u32 preempt_invol;
	__u32 migrations;
	__u32 last_cpu;
	struct tw_hist bursts;
	struct tw_hist wake_lat;
	struct tw_hist rq_wait;
	/* classifier decision trace (ADR 0009), computed when the window closes */
	__u32 cls;
	__u32 rule;
	__u32 confidence;	/* permille */
	__u32 class_changes;	/* cumulative for the task */
	__u32 pending;		/* r3: ms the candidate has differed from the class */
	__u32 pad0;
	__u64 e_cpu;		/* smoothed cpu share, permille */
	__u64 e_wake;		/* smoothed wakeups per second */
	__u64 e_lburst;		/* smoothed lg(burst us) = ~1000*log2(us), ADR 0009 */
	__u64 e_blk;		/* smoothed blocked share, permille */
	__u64 e_dfrac;		/* smoothed D share of blocked time, permille */
	__u64 obs_ns;		/* total observed time */
	__u64 open_burst_ns;	/* burst in progress when the window closed */
	/*
	 * Phase 05 burst predictors (ADR 0011): for each burst completed in the window, the
	 * error of the prediction made BEFORE that burst was observed (no leakage). Three
	 * predictors: EWMA alpha 250 and 500 permille, and last value (alpha 1000).
	 */
	__u32 pred_n;			/* bursts scored */
	__u32 pad1;
	__u64 pred_actual_ns;		/* sum of the scored bursts */
	__u64 pred_abs_err_ns[3];	/* sum |actual - predicted| */
	__u64 pred_ape_pm[3];		/* sum of min(10000, 1000*|err|/actual): MAPE in permille */
	__u64 pred_burst_ns;		/* current prediction of the alpha-500 predictor */
};

/* Per-CPU observer counters (index into the tw_counters array). */
enum tw_counter {
	TW_CNT_EVENTS,		/* tracepoint hits on tracked tasks */
	TW_CNT_EMITTED,		/* records submitted to the ring buffer */
	TW_CNT_LOST,		/* ring buffer full: record dropped */
	TW_CNT_STORAGE_FAIL,	/* task storage could not be created */
	TW_CNT_FORK_WATCH,	/* child processes added to the watch set */
	TW_CNT_WATCH_FULL,	/* child NOT added: watch set full (must be 0) */
	TW_CNT_WATCH_DONE,	/* thread groups removed from the watch set at exit */
	TW_NR_COUNTERS,
};

/*
 * Phase 32: one entry of the exported class map (aegis_classes, key: tid), mirrored in Rust
 * (scheduler/userspace/src/classexport.rs). Written only on class changes, deleted at exit.
 */
struct tw_cls_rec {
	__u32 tgid;
	__u32 cls;		/* enum tw_class (classifier output, before --roles overrides) */
	__u64 cgid;		/* cgroup v2 id (kernfs node id) at the time of the change */
	__u64 since_ns;		/* bpf_ktime_get_ns() of the change */
};

#endif /* __AEGIS_TASKWIN_H */
