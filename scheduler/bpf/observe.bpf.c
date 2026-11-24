/* SPDX-License-Identifier: MIT OR GPL-2.0 */
/*
 * Aegis Phase 02 — scheduler-independent observer (ADR 0008): tp_btf on the scheduler
 * tracepoints feeds taskwin.bpf.h. Works the same under EEVDF and under any sched_ext scheduler.
 * Only tasks of watched processes are tracked (watch_tgids, extended to forked children), unless
 * watch_all is set.
 */
#include "vmlinux.h"
#include <bpf/bpf_helpers.h>
#include <bpf/bpf_tracing.h>
#include <bpf/bpf_core_read.h>
#include "taskwin.bpf.h"

char _license[] SEC("license") = "Dual MIT/GPL";

const volatile bool watch_all;

struct {
	__uint(type, BPF_MAP_TYPE_HASH);
	__uint(max_entries, 65536);
	__type(key, __s32);
	__type(value, __u8);
} watch_tgids SEC(".maps");

static __always_inline bool tracked(struct task_struct *p)
{
	__s32 tgid = p->tgid;

	if (!p->pid)		/* idle task */
		return false;
	return watch_all || bpf_map_lookup_elem(&watch_tgids, &tgid);
}

SEC("tp_btf/sched_wakeup")
int BPF_PROG(tw_sched_wakeup, struct task_struct *p)
{
	if (tracked(p))
		tw_on_wakeup(p, bpf_ktime_get_ns());
	return 0;
}

SEC("tp_btf/sched_wakeup_new")
int BPF_PROG(tw_sched_wakeup_new, struct task_struct *p)
{
	if (tracked(p))
		tw_on_wakeup(p, bpf_ktime_get_ns());
	return 0;
}

SEC("tp_btf/sched_switch")
int BPF_PROG(tw_sched_switch, bool preempt, struct task_struct *prev, struct task_struct *next,
	     unsigned int prev_state)
{
	__u64 now = bpf_ktime_get_ns();

	if (tracked(prev))
		tw_on_switch_out(prev, now, preempt, prev_state);
	if (tracked(next))
		tw_on_switch_in(next, now, bpf_get_smp_processor_id());
	return 0;
}

/* A watched process forks a new process: watch the child's thread group too. */
SEC("tp_btf/sched_process_fork")
int BPF_PROG(tw_sched_process_fork, struct task_struct *parent, struct task_struct *child)
{
	__s32 ptgid = parent->tgid, ctgid = child->tgid;
	__u8 one = 1;

	if (watch_all || ptgid == ctgid || !bpf_map_lookup_elem(&watch_tgids, &ptgid))
		return 0;
	if (!bpf_map_update_elem(&watch_tgids, &ctgid, &one, BPF_NOEXIST))
		tw_cnt(TW_CNT_FORK_WATCH);
	else if (!bpf_map_lookup_elem(&watch_tgids, &ctgid))
		tw_cnt(TW_CNT_WATCH_FULL);	/* map full: this child is NOT tracked */
	return 0;
}

/* Thread exit. The last thread of a group removes the group from the watch set, so a long
 * fork/exit workload cannot fill it (found 2026-11-13: 4096-entry set full after 4096 children). */
SEC("tp_btf/sched_process_exit")
int BPF_PROG(tw_sched_process_exit, struct task_struct *p, bool group_dead)
{
	__s32 tgid = p->tgid;

	if (!tracked(p))
		return 0;
	tw_on_exit(p, bpf_ktime_get_ns());
	if (group_dead && !watch_all && !bpf_map_delete_elem(&watch_tgids, &tgid))
		tw_cnt(TW_CNT_WATCH_DONE);
	return 0;
}
