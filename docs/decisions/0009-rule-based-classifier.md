# ADR 0009 — Rule-based classifier (Phase 03): normative specification

- Status: accepted (2026-11-13, start of Phase 03) — revisions **r1** (first trial on
  `mixed`, before evaluation), **r2** (contention) and **r3** (evaluation), see "History"

## Context
The roadmap asks for an explainable classifier (`interactive`, `cpu_bound`, `sleepy_or_io_like`,
`mixed`), with EWMA, hysteresis, minimum observation, confidence, periodic reclassification and
a trace of decisions; it must not oscillate during phase changes. The same logic
must run **in BPF** (observer, then Aegis) and **offline in Rust** (replay of
windows for evaluation and tuning): both implementations must produce
**bit-for-bit identical** decisions on the same windows. Hence an integer arithmetic fixed
here, which is authoritative.

## Inputs: a closed window (`aegis.taskwin`)
`d = win_end_ns − win_start_ns` (ns, ≥ 1). Raw values of the window, unsigned 64-bit integers,
integer division (truncation):

| Quantity | Formula | Unit |
|---|---|---|
| `own` | `cpu_ns + blocked_s_ns + blocked_d_ns` (the task's own time: **excluding queue wait**) | ns |
| `x_cpu` | if `own > 0`: `min(1000, cpu_ns × 1000 / own)`; otherwise 0 | ‰ |
| `x_wake` | `wakeups × 1e9 / d` | wakeups/s |
| `x_burst` | `n' = bursts.n + (open_burst_ns > 0 ? 1 : 0)`; if `n' > 0`: `(bursts.sum_ns + open_burst_ns) / n' / 1000`, otherwise 0 — the burst in progress at closing (`burst_acc`) counts as one more burst (r3; r1/r2: mean of the completed bursts, or the burst in progress only if there is none) | µs |
| `x_blk` | if `own > 0`: `min(1000, (blocked_s_ns + blocked_d_ns) × 1000 / own)`; otherwise 0 | ‰ |
| `x_dfrac` | if `blocked_s_ns + blocked_d_ns > 0`: `blocked_d_ns × 1000 / (blocked_s_ns + blocked_d_ns)`; otherwise 0 | ‰ |

If `own = 0` (the task only waited in a queue) and the state is already initialized:
`x_cpu = e_cpu` and `x_blk = e_blk` (no information, the averages do not move).

`x_burst` and `x_wake` are capped at 10,000,000 (avoids any downstream overflow).

The burst is smoothed **on a logarithmic scale**: `x_lburst = lg(x_burst)` with
`lg(0) = 0` and, for `x > 0`, `k = ⌊log2 x⌋`, `lg(x) = 1000·k + 1000·(x − 2^k) / 2^k` (integer
division; piecewise-linear approximation of `1000·log2 x`). Reference points: `lg(1000 µs) = 9953`,
`lg(2000) = 10953`, `lg(4000) = 11953`, `lg(5000) = 12220`.

## Smoothing (duration-weighted EWMA)
`a = min(1000, ALPHA × d / W)` with `ALPHA = 500` (per mille; 400 in r1/r2) and `W = tw_window_ns` (100 ms by default).
For each smoothed quantity (`cpu`, `wake`, `lburst`, `blk`, `dfrac`), state `e` (u64):
- first observed window of the task: `e = x`;
- otherwise: if `x ≥ e` then `e = e + (x − e) × a / 1000`, otherwise `e = e − (e − x) × a / 1000`.

`obs_ns += d` (total observed time).

## Rules (on the smoothed values)
Classes: `0 unknown`, `1 interactive`, `2 cpu_bound`, `3 sleepy_or_io_like`, `4 mixed`.
Reasons: `0 none`, `1 IO_D`, `2 CPU`, `3 INTERACTIVE`, `4 SLEEPY`, `5 DEFAULT`, `6 STAY`.

**Entry** conditions (evaluated in this order, the first true one wins):
1. `IO_D` → `sleepy_or_io_like`: `e_blk ≥ 300` and `e_dfrac ≥ 500`
2. `CPU` → `cpu_bound`: `e_cpu ≥ 700` and `e_lburst ≥ 12220` (≥ 5 ms)
3. `INTERACTIVE` → `interactive`: `e_lburst ≤ 10953` (≤ 2 ms) and `e_wake ≥ 20`
4. `SLEEPY` → `sleepy_or_io_like`: `e_blk ≥ 500` and `e_wake < 20`
5. `DEFAULT` → `mixed`

**Stay** conditions (hysteresis), tested first for the current class `c`:
- `cpu_bound`: `e_cpu ≥ 500` and `e_lburst ≥ 10953` (≥ 2 ms)
- `interactive`: `e_lburst ≤ 11953` (≤ 4 ms) and `e_wake ≥ 10`
- `sleepy_or_io_like`: (`e_blk ≥ 200` and `e_dfrac ≥ 300`) or (`e_blk ≥ 400` and `e_wake < 40`)
- `mixed`, `unknown`: never (the entry rules are re-evaluated)

Candidate: if the stay condition of `c` is true → `cand = c`, reason `STAY`; otherwise
`cand` = first true entry rule, with its reason.

## Decision
- While `obs_ns < 3 × W`: class `unknown` (minimum observation), `pending = 0`, `streak = 0`.
- Otherwise, if `c == unknown`: `c = cand` immediately (`changes += 1`).
- Otherwise if `cand == c`: `pending = 0`, `streak = min(streak + 1, 4)`.
- Otherwise: `pending_ns += d`; if `pending_ns ≥ K × W` (`K = 2`, i.e. 200 ms): `c = cand`,
  `pending_ns = 0`, `streak = 0`, `changes += 1`. (r3: confirmation **in time**; r1/r2 counted
  windows, `pending += 1`, `pending ≥ K`.) In the other branches, `pending_ns = 0`.
- The exported field `pending` equals `pending_ns / 1 000 000` (ms) in r3 (number of windows in r1/r2).
- Confidence: `conf = streak × 250` (per mille, 0 to 1000).
- Exported reason: that of the window's candidate.

These computations take place **at each window close** (including the exit window), before
emission; the emitted window carries the decision that concludes it.

## Output (schema `aegis.taskwin/v2`)
v1 + `class`, `reason`, `confidence`, `class_changes` (cumulative for the task), `pending`,
`e_cpu`, `e_wake`, `e_lburst`, `e_blk`, `e_dfrac`, `obs_ns`, `open_burst_ns`. These fields are the
**decision trace**: each window says which rule was chosen and on which values.

## Expected mapping to workloads (ground truth for evaluation)
| Workload | Expected class | Note |
|---|---|---|
| cpu-burn | cpu_bound | |
| interactive | interactive | |
| pingpong | interactive | bursts of a few µs, very frequent wakeups |
| io-pipe | interactive | wakeup by message, short work: from the scheduler's point of view it is interactive; do not equate all sleep with I/O (roadmap) |
| sleepy | sleepy_or_io_like | |
| io-disk | sleepy_or_io_like | through `IO_D` (state D) |
| mixed | cpu_bound in CPU phase, interactive in interactive phase | truth per instant (`phase_changes`) |
| synth-load main thread, feeder | not evaluated | |

## Consequences
- The thresholds are **hypotheses** tuned on the synthetic workloads; the evaluation will publish
  the confusion matrix, the transition rate and the reaction delay, and every tuning will be
  versioned here.
- The classification is not a truth: it describes the recently observed behavior.

## History
- **r0 → r1 (2026-11-13, before evaluation)**: first trial on `mixed` (1 s phases):
  (1) the linear EWMA of the burst, dominated by the ~900 ms burst of the CPU phase, took ~12
  windows to drop back below 2 ms (longer than the phase) → smoothing on a log scale (≈ 3 windows);
  (2) the stay condition of `sleepy_or_io_like` (`e_blk ≥ 400`) also captured interactive tasks
  (blocked ~90 % of the time) → "sleep" stay conditioned on `e_wake < 40` (hysteresis
  around the interactive entry threshold of 20/s); (3) `SLEEPY` entry conditioned on `e_wake < 20`
  (a task that wakes up often is not "asleep"; avoids a transient pass through
  `sleepy_or_io_like` between CPU and interactive phases). Trace: `docs/experiments.md`.
- **r1 → r2 (2026-11-13, data under contention)**: under Aegis with 24 `SCHED_EXT` hogs,
  `io-disk` spent 97 % of its time waiting in a queue (no wakeup preemption); its share of
  blocked time fell to 3–6 % (versus 67 % without contention) and it was classified `interactive`.
  The CPU and blocked shares included the wait imposed by the scheduler: they measured
  contention as much as the task. r2 computes them on the **own time** `cpu + blocked` (excluding
  queue wait); `io-disk` under contention: 64 % blocked, as without contention. `d` is still
  used for `x_wake` and the EWMA weight.
- **r2 → r3 (2026-11-13, evaluation `docs/phase-03-eval.md`)**: (1) `K` counted windows;
  a CPU thread without events emits only rare long windows (450–600 ms), hence short CPU
  phases never confirmed (28 phases missed on EEVDF) → confirmation in time
  (`pending_ns ≥ K·W`); (2) the burst in progress was ignored as soon as a short burst had ended
  in the window → it counts as one more burst; (3) `ALPHA` 400 → 500 (the only tested setting
  that improved precision, delay and transients at once). Offline replay on the three r2 sets:
  EEVDF 88.4 → 93.6 % (missed phases 28 → 7, delay 475 → 330 ms, spurious changes 2 → 0);
  EEVDF + hogs 94.1 → 96.6 % (transients 10 → 3); Aegis + hogs 95.0 → 96.9 % (7 → 1, delay
  384 → 279 ms). Remaining limit: a 500 ms CPU phase without any context switch closes no
  window and cannot be seen.
