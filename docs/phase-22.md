# Phase 22 — Least Attained Service (LAS) in the LAT queue: report

> 2026-11-16, night, autonomously. Host `test-host`, kernel 7.2.11, partial mode. Level 1
> (`quick.sh`) only: no variant passed triage.

## Hypothesis
Serving first the task that has received the least CPU (LAS, foreground-background) is optimal
for the latency tail when service times follow a heavy-tailed distribution, without
prediction. It would replace the hand-tuned thresholds (r3, clamp-head).

## Design (`--las`, off by default)
- The LAT queue is ordered by a key in the time domain:
  `key = insertion time + las_w × min(service received since wakeup, las_cap)` (v1, default
  `las_w` 4, `las_cap` 2 ms). A fresh wakeup is FIFO; a task preempted mid-burst
  goes behind.
- `scx_bpf_dsq_insert_vtime()` writes the key into `p->scx.dsq_vtime`, which is also the task's
  fair vtime: it is saved in task storage (`las_fair_vt`) and restored at
  `running()` or on reinsertion (`las_restore()`).
- v2 `--las-pm-ns N`: + `e_cpu` (classifier CPU share, ‰) × N ns, service received over the
  classifier window.
- v3 `--las-head`: a light task (`e_cpu` ≤ `clamp_head_pm`) takes the head's key (like
  clamp-head in the vtime domain).
- Counters `las_fresh` / `las_aged`.

## Results (quick screening, B = default + option, 2 paired rounds)

| metric | EEVDF | v1 `--las` (`235544Z`) A → B | v2 `--las-pm-ns 10000` (`000642Z`) | v3 + `--las-head` (`010025Z`) |
|---|---|---|---|---|
| Q4 hackbench: probe p99 (µs) | 2,813 | 1,596 → 10,374 (**+716%**) | 1,243 → 9,992 (**+705%**) | 2,372 → 1,011 (−50%) |
| Q4 hackbench: duration (s) | 6.51 | 7.24 → 7.06 | 7.25 → 6.98 (−4%) | 7.30 → 7.20 |
| Q3 compilation: probe p99.9 (µs) | 2,749 | 47 → 67 (+44%) | 75 → 62 (−17%) | 54 → 68 (+26%) |
| Q1 probe p99.9 (µs) | 2,662 | 15.6 → 27 (+67%) | 10.6 → 11.7 | 18.6 → 27.3 (±) |
| Q5, Q6 (rpc throughput and tails) | | ≈ | ≈ | ≈ |

Reading:
1. **v1 and v2 break the probe under hackbench** (×7). All hackbench wakeups have zero
   service received at wakeup: LAS degenerates into FIFO, and the probe waits behind ~400 tasks.
   This is exactly the problem that clamp-head had solved (Phase 09). The CPU share over the
   window (v2) is not enough: hackbench tasks block often, so their `e_cpu` stays low.
2. **v3** brings back the jump to the head for light tasks: the probe under hackbench improves
   (−50%), but the probe under compilation degrades (+26%) and the hackbench duration gain
   (−1%) is within noise. No net gain over clamp-head; one more option.

## Verdict
**Null result.** LAS alone does not replace clamp-head; LAS + clamp-head (v3) brings nothing
measurable. Exit criterion (tails ≤ P10 on S1–S6, better hackbench p99.9, fewer
settings): not met. Code kept (off) for reproduction.

## Checklist
- [x] Design, Gate A (v1, v2, v3 at 0/12/48 hogs; one isolated empty census failure of `recover.sh
  --census` at 12 hogs in v3, back to PASS on rerun, unrelated to the scheduler).
- [x] Level 1 (3 variants). [ ] Level 2/3: not launched (negative triage).
