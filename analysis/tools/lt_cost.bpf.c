/* SPDX-License-Identifier: MIT OR GPL-2.0 */
/*
 * Phase 15 (docs/phase-15.md): static cost of the learned tree vs the rule classifier.
 * Never loaded: compiled with the scheduler's BPF flags and disassembled
 * (benchmarks/phase15/cost.sh) to count BPF instructions per function.
 */
#include "vmlinux.h"
#include <bpf/bpf_helpers.h>
#include "taskwin.bpf.h"
#include "learned_tree.h"

char _license[] SEC("license") = "Dual MIT/GPL";

/* the rule classifier as called at every window close */
__attribute__((noinline)) int cost_tw_classify(struct tw_state *st, __u64 d)
{
	tw_classify(st, d);
	return st->cls;
}

/* the learned decision alone (features already in hand) */
__attribute__((noinline)) int cost_lt_decide(const struct lt_in *f)
{
	return lt_decide(f);
}

/* feature assembly that tw_classify does not already compute (long_pm) + decision */
__attribute__((noinline)) int cost_lt_long_pm(const struct tw_hist *h, __u64 open_ns)
{
	return (int)lt_long_pm(h, open_ns);
}

/* hot path today: lat_class(cls) on a class byte; with the tree: a byte load as well */
__attribute__((noinline)) int cost_lat_class(__u32 c)
{
	return c == TW_CLASS_INTERACTIVE || c == TW_CLASS_SLEEPY_IO;
}
