/* SPDX-License-Identifier: MIT OR GPL-2.0 */
/*
 * Phase 15 (docs/phase-15.md): user-space harness for the generated BPF header
 * scheduler/bpf/learned_tree.h. Compiles the header unchanged with the host compiler and
 * evaluates it on samples written by `aegis-analyze learn --check-c`:
 *   stdin, one line per sample: 12 features (struct lt_in order, long_pm included),
 *   bursts.n, burst-histogram buckets 12..23, open_burst_ns
 *   stdout, one line per sample: long_pm recomputed by lt_long_pm(), lt_decide() (0/1)
 * lt_decide() is fed the features with long_pm replaced by the C-computed value.
 *
 *   clang -O2 -Wall -I scheduler/bpf -o lt_check analysis/tools/lt_check.c
 */
#include <stdbool.h>
#include <stdio.h>
#include <linux/types.h>

#ifndef __always_inline
#define __always_inline inline __attribute__((always_inline))
#endif

#include "learned_tree.h"

int main(void)
{
	unsigned long long v[12], n, b[12], open;
	struct tw_hist h;
	struct lt_in f;
	int i;

	for (;;) {
		for (i = 0; i < 12; i++)
			if (scanf("%llu", &v[i]) != 1)
				return 0;
		if (scanf("%llu", &n) != 1)
			return 1;
		for (i = 0; i < 12; i++)
			if (scanf("%llu", &b[i]) != 1)
				return 1;
		if (scanf("%llu", &open) != 1)
			return 1;
		__builtin_memset(&h, 0, sizeof(h));
		h.n = (__u32)n;
		for (i = 0; i < 12; i++)
			h.b[12 + i] = (__u32)b[i];
		f.e_cpu = v[0];
		f.e_wake = v[1];
		f.e_lburst = v[2];
		f.e_blk = v[3];
		f.e_dfrac = v[4];
		f.x_cpu = v[5];
		f.x_wake = v[6];
		f.x_lburst = v[7];
		f.x_blk = v[8];
		f.long_pm = lt_long_pm(&h, open);
		f.rule_lat = v[10];
		f.rule_cpu = v[11];
		printf("%llu %d\n", (unsigned long long)f.long_pm, lt_decide(&f) ? 1 : 0);
	}
}
