# Phase 03 — Rule-based dynamic classification: report

> 2026-11-13. Normative specification: ADR 0009 (revision r3). Detailed r2 evaluation and
> parameter sweep: `docs/phase-03-eval.md`. Journal: `docs/experiments.md`.

## 1. Verdict

**Roadmap exit criterion met**: the classifier reacts to phase changes
**without oscillation** (0 spurious class changes on steady workloads, 0 relapses, mean
delay 250–330 ms), and each window carries the trace of its decision (rule chosen and smoothed
values). It runs in the observer **and in Aegis** with identical decisions, and an offline
Rust reimplementation reproduces it **bit for bit**.

## 2. What was built

| Element | Where |
|---|---|
| Specification in integer arithmetic (duration-weighted EWMA, burst on a log scale, ordered entry rules, stay with hysteresis, time-based confirmation, minimum observation, confidence) | ADR 0009 r3 |
| BPF classifier, shared by the observer and by Aegis | `scheduler/bpf/taskwin.bpf.h` (`tw_classify`) |
| Aegis: fed by the callbacks, optional trace | `aegis-sched start --trace FILE` / `--no-classify` |
| Format with decision trace | `aegis.taskwin/v2` (`docs/schemas/taskwin-v1.md`) |
| Exact replay + equivalence check; evaluation against ground truth | `aegis-analyze classify-replay`, `classify-eval` |

## 3. Checks

- **BPF ↔ Rust equivalence**: 0 discrepancies over 20,868 windows (r1/r2, four sets) and
  **12,955 windows (r3)**; negative control (replaying r1 as r2): 2,741 discrepancies detected.
- **Aegis ↔ observer** on the same run: identical decisions on 88/88 windows.
- **Cost in Aegis**: not detectable above noise (pingpong, ABA).
- Aegis trace: end line with loss counter (0 losses).

## 4. Results (r3, classes computed by the BPF)

| Condition | Accuracy after startup | `unknown` | Missed phases | Mean delay | Transients |
|---|---|---|---|---|---|
| EEVDF, no contention (observer) | 93.2% | 2.9% | 4 / 72 | 326 ms | 17 (4.0 s) |
| Aegis + 24 `SCHED_EXT` hogs (Aegis trace, hogs included) | **99.8%** | 1.9% | 0 / 20 | 250 ms | **0** |

EEVDF confusion matrix (windows; rows = expected class):

| expected \ decided | unknown | interactive | cpu_bound | sleepy_or_io_like | mixed |
|---|---|---|---|---|---|
| interactive | 24 | **904** | 59 | 0 | 26 |
| cpu_bound | 13 | 24 | **270** | 0 | 5 |
| sleepy_or_io_like | 13 | 0 | 0 | **379** | 0 |

The `interactive → cpu_bound` errors and their reverse are all in `mixed` (windows right after
a phase change: reaction delay). **Steady workloads: 100% after startup** in
all conditions (interactive, pingpong, io-pipe → interactive; sleepy, io-disk →
sleepy_or_io_like; cpu-burn and hogs → cpu_bound).

## 5. Specification revisions (all motivated by measurements)

| Revision | Measured problem | Change |
|---|---|---|
| r1 (before evaluation) | linear EWMA of the burst dominated by the CPU phase; "sleep" stay rule capturing interactive tasks | burst smoothed on a log scale; "sleep" conditioned on wakeup frequency |
| r2 | under Aegis contention, io-disk (97% in queue) classified interactive | CPU/blocked shares over the task's own time (excluding queue wait) |
| r3 | `K` in windows: short CPU phases never confirmed (28 missed); ongoing burst ignored; α | time-based confirmation (200 ms); ongoing burst counted; α 500 |

Gain r2 → r3 in replay on the same data: EEVDF 88.4 → 93.6%, missed 28 → 7;
Aegis + hogs 95.0 → 96.9%, transients 7 → 1.

## 6. Limits

- Thresholds tuned on 2-thread synthetic workloads; no real application evaluated.
- Event-triggered windows: a short CPU phase **without any context switch** closes
  no window and cannot be seen (the 4 missed phases, all of 500 ms, under EEVDF without
  contention). Under contention, preemptions close the windows: 0 missed.
- cpu → interactive transition: ~200 ms through `mixed` without contention (burst smoothing).
- `io-pipe` is classified `interactive` by choice (ADR); the classifier does not know what an I/O is
  beyond state D.
- The classification describes recent behavior; it is neither a truth nor a priority.

## 7. Checklist (roadmap Phase 03)

- [x] Classes `interactive`, `cpu_bound`, `sleepy_or_io_like`, `mixed` (no `background`: no
      intent signal available).
- [x] EWMA, hysteresis, minimum observation, confidence, re-evaluation at each window.
- [x] Configurable thresholds (offline: `--param`) and decision reasons exported.
- [x] Confusion matrix and transition rate against labeled workloads.
- [x] Reaction to phase changes without oscillation.
- [x] Works in Aegis, undetectable cost.
