# Phase 03 — Replay and evaluation of the classifier (`aegis-analyze classify-*`)

Offline evaluation of the rule-based classifier of ADR 0009 (normative specification, **revision
r2**; r1 remains selectable to replay data recorded with the r1 BPF). Both
commands only read files. They require no privilege and load nothing.

```sh
DEVLOCK_AGENT=<name> scripts/devlock.sh build -- cargo build --release -p aegis-analyze
aegis-analyze classify-replay --taskwin F.jsonl [--taskwin F2 ...] [--param NAME=V ...] [--windows] [--json OUT]
aegis-analyze classify-eval   --taskwin F.jsonl ... --synth F.json ... [--param NAME=V ...] [--replay]
                              [--cpu-comm NAME ...] [--json OUT]
```

Exit codes: 0 ok, 1 input error, 2 usage, **3 equivalence failed** (replay ≠ BPF).

## 1. What the tool does

### 1.1 `classify-replay`: bit-exact replay
- `analysis/src/classify.rs` is a faithful copy of `tw_classify()` (`scheduler/bpf/taskwin.bpf.h`).
  All arithmetic is in `u64`, with truncating division, in the same order of operations and
  with the same caps (`x_wake`, `x_burst` ≤ 10⁷). `lg` is piecewise linear and `d = 0`
  counts as 1 ns. The EWMA is duration-weighted, `a = min(1000, ALPHA·d/W)`, with
  `W = window_ns` from the header. The hysteresis, the K confirmation and the confidence `streak × 250`
  are those of the ADR.
- r2: `x_cpu` and `x_blk` are relative to the task's own time `own = cpu + blocked S + D`, excluding queue
  wait. If `own = 0` and the state is already initialized, `x = e` is used (averages unchanged).
  `--param rev=1` restores r1 (`x_cpu` and `x_blk` relative to `d`, without substitution).
- Windows are replayed per task `(pid, tgid, start_time_ns)`, sorted by `win_start_ns`.
  `x_burst` is the mean of the window's closed bursts, or `open_burst_ns` if there is none.
  The decision is taken when the window closes, with the fields of that window.
- **Equivalence**: for each window, 11 fields are compared (`class`, `rule`, `confidence`,
  `class_changes`, `pending`, `e_cpu`, `e_wake`, `e_lburst`, `e_blk`, `e_dfrac`, `obs_ns`). The
  report gives the number of diverging windows and the first 5 per file, with the two
  decisions side by side. The check only takes place if all parameters are those of the ADR for
  the chosen revision (`rev` does not count as an override).
- `--windows` prints the replayed decision of each window (the JSON always contains it).
- `--param` (integers; burst thresholds are in `lg` units): `rev`, `window_ns`, `alpha`,
  `k`, `min_obs` (multiples of W), `io_d.blk`, `io_d.dfrac`, `cpu.cpu`, `cpu.lburst`,
  `int.lburst`, `int.wake`, `slp.blk`, `slp.wake`, `stay_cpu.cpu`, `stay_cpu.lburst`,
  `stay_int.lburst`, `stay_int.wake`, `stay_slp.d_blk`, `stay_slp.d_dfrac`, `stay_slp.blk`,
  `stay_slp.wake`. Default values: those of ADR r2.

### 1.2 `classify-eval`: comparison with ground truth
- Evaluated threads: the `worker`, `ping` and `pong` threads listed in a synth JSON, matched by
  `(tgid, tid)`. The io-pipe feeder and the main thread are not evaluated. Expected class:
  "Expected mapping" table of ADR 0009.
  `--cpu-comm NAME` adds as expected `cpu_bound` the threads named `NAME` absent from the synth
  files (for example the `stress-ng-cpu` hogs of the Aegis trace). They form the variant
  `comm:NAME` and do not enter the "transition rate of steady workloads".
- `mixed`: the true class of a window is that of the phase (`phase_changes` of the thread) that covers
  the largest part of the window. For dynamic metrics, a window is attached to
  the phase in effect at its **closing**, that is, at the instant the decision exists.
- Class sources: by default, the BPF classes written in the files; with `--replay`
  or `--param`, the replayed classes. This allows evaluating a tuning offline.
- Metrics:
  - confusion matrix (true × decided), in windows and weighted by window duration;
  - precision and recall per class, computed over decided windows (excluding `unknown`);
  - share of `unknown` (minimum observation);
  - per variant: accuracy, warm-up (closing of the first decided window minus start of
    observation), class changes after warm-up and transition rate (changes per
    task and per second of decided time);
  - for `mixed`, at each true transition:
    - **delay**: closing of the first window carrying the expected class minus the instant of
      the transition;
    - **MISSED**: the expected class is never reached before the next phase;
    - **held**: the expected class was already in effect before the transition, because the
      previous phase was missed. This is not a reaction, so these cases are excluded from the
      delay statistics;
    - **intermediate**: off-target classes, other than the class of the previous phase and
      `unknown`, taken before reaching the target. The number of episodes and their duration
      (time during which the decision was in effect, from closing to closing) are given;
    - **relapse**: leaving the target after having reached it;
    - **unjust.**: class changes in the phase other than the first arrival on the
      target.

## 2. Data

| Set | Path (`~/dev/AEGIS/benchmarks/results/…`) | BPF | Conditions |
|---|---|---|---|
| D1 | `20261113T155026Z-phase03-dataset-eevdf/` | r1 | EEVDF, no contention, 9 variants × 3 |
| D2 | `20261113T155955Z-phase03r2-eevdf/` | r2 | EEVDF, no contention, 9 variants × 3 |
| D3 | `20261113T160255Z-phase03r2-eevdf-contention/` | r2 | EEVDF + 24 `stress-ng` hogs (fair), 5 variants × 2 |
| D4 | `20261113T160255Z-phase03r2-aegis-contention/` | r2 | Aegis (20 ms slice) + 24 `SCHED_EXT` hogs, trace written by Aegis (`source: aegis callbacks`), 5 variants × 2 |

D1 to D3: `lost = 0` in all end lines. **D4: the 10 files have no end
line** (warning "record loss unknown"). Loss is therefore not measured there. The D4 replay
shows no divergence. This is indirect evidence: a window lost in the middle of a task
would have shifted its EWMAs. A loss at the end of a task, however, would remain invisible.

Commands (from the worktree, release binary; `$D` = directory of the set):

```sh
aegis-analyze classify-replay $(for f in $D/*.taskwin.jsonl; do echo --taskwin $f; done) [--param rev=1]
aegis-analyze classify-eval $(for f in $D/*.taskwin.jsonl; do echo --taskwin $f; done) \
                            $(for f in $D/*.synth.json; do echo --synth $f; done) [--cpu-comm stress-ng-cpu] [--param ...]
```

## 3. BPF ↔ Rust equivalence: results

| Set | Replayed revision | Windows compared | Divergences | Output |
|---|---|---|---|---|
| D1 | `--param rev=1` | 2754 | **0** | `EQUIVALENCE OK: 2754 windows compared, 0 mismatch` |
| D2 | r2 (default) | 2791 | **0** | `EQUIVALENCE OK: 2791 windows compared, 0 mismatch` |
| D3 | r2 | 1210 | **0** | `EQUIVALENCE OK: 1210 windows compared, 0 mismatch` |
| D4 | r2 | 14113 (including the hogs and all `SCHED_EXT` tasks) | **0** | `EQUIVALENCE OK: 14113 windows compared, 0 mismatch` |

Negative control: D1 replayed in r2 (wrong revision) gives
`equivalence check failed: 2741 mismatching window(s)` and exit code 3. The check therefore
does detect a discrepancy, even in a single field (first discrepancy shown: `e_cpu` on the main thread
`synth-load`). The test `classify_replay_hand_made_v2_windows` also checks that a difference of 1 on
`e_lburst` is detected and named.

Excerpt (D1, `--param rev=1`):

```
file            tasks  windows  compared  mismatches  no_bpf
--------------  -----  -------  --------  ----------  ------
cpu-burn-r1         3       59        59           0       0
...
mixed-500ms-r3      3       89        89           0       0
pingpong-r1         3      124       124           0       0
...
sleepy-r3           3       75        75           0       0
windows replayed: 2754  EQUIVALENCE OK: 2754 windows compared, 0 mismatch
```

## 4. Evaluation of the BPF classes (r2): three conditions

### 4.1 Summary

| | D2 EEVDF | D3 EEVDF + contention | D4 Aegis + contention |
|---|---|---|---|
| evaluated threads / windows | 54 / 2,557 | 20 / 1,070 | 20 / 1,080 (+240 hogs / 12,874) |
| `unknown` (warm-up) | 2.9% | 3.4% | 3.3% |
| accuracy after warm-up (windows / time) | 88.4% / 85.7% | 94.1% / 94.3% | 95.0% / 95.3% |
| steady workloads: accuracy | 100% except cpu-burn 97.2% | 100% | 100% |
| steady workloads: changes after warm-up | 2 (0.0097 /task/s) | 0 | 0 |
| `stress-ng-cpu` hogs (`--cpu-comm`) | — | — | 99.0%; 64 changes, 0.031 /task/s; 3% of time in `mixed` |
| mixed: true transitions / missed / held | 108 / 28 / 14 | 20 / 0 / 0 | 20 / 0 / 0 |
| mixed: mean / p50 / max delay (ms) | see 4.4 | 456 / 477 / 735 | 384 / 351 / 518 |
| mixed: intermediate episodes (total duration) | 39 (10.5 s) | 10 (2.1 s) | 7 (1.5 s) |

Exact `SUMMARY` lines:

```
D2 bpf      SUMMARY acc=88.4% acc.t=85.7% unk=2.9% steady.changes=2 steady.rate=0.0097 mixed: changes=108 missed=28 held=14 delay.mean=475 delay.max=1095 unjust=62 interm=39 (10523 ms) relapses=6
D3 bpf      SUMMARY acc=94.1% acc.t=94.3% unk=3.4% steady.changes=0 steady.rate=0.0000 mixed: changes=20 missed=0 held=0 delay.mean=456 delay.max=735 unjust=10 interm=10 (2122 ms) relapses=0
D4 bpf      SUMMARY acc=95.0% acc.t=95.3% unk=3.3% steady.changes=0 steady.rate=0.0000 mixed: changes=20 missed=0 held=0 delay.mean=384 delay.max=518 unjust=7 interm=7 (1474 ms) relapses=0
D4 bpf+hogs SUMMARY acc=98.7% acc.t=97.3% unk=2.2% steady.changes=0 steady.rate=0.0000 mixed: changes=20 missed=0 held=0 delay.mean=384 delay.max=518 unjust=7 interm=7 (1474 ms) relapses=0
D1 bpf(r1)  SUMMARY acc=87.9% acc.t=84.5% unk=3.0% steady.changes=2 steady.rate=0.0098 mixed: changes=108 missed=32 held=22 delay.mean=472 delay.max=993 unjust=71 interm=36 (9637 ms) relapses=11
```

Caution: D3 and D4 contain neither `cpu-burn`, nor `pingpong`, nor `mixed-500ms`, nor `mixed-2s`.
Their overall accuracy is therefore not directly comparable to that of D2: the most
difficult variant, `mixed-500ms`, is not included.

### 4.2 D2 — EEVDF without contention (exact output)

```
Confusion matrix, windows (rows: expected class, columns: decision)
true \ pred        unknown  interactive  cpu_bound  sleepy_or_io_like  mixed  total
-----------------  -------  -----------  ---------  -----------------  -----  -----
interactive             36         1292         96                  0     91   1515
cpu_bound               19           83        335                  0     18    455
sleepy_or_io_like       19            0          0                568      0    587

Confusion matrix, time-weighted (seconds of window duration)
true \ pred        unknown  interactive  cpu_bound  sleepy_or_io_like  mixed   total
-----------------  -------  -----------  ---------  -----------------  -----  ------
interactive           3.66       131.56      10.02               0.00   9.55  154.80
cpu_bound             3.05        20.33      70.39               0.00   5.50   99.27
sleepy_or_io_like     2.55         0.00       0.00              70.05   0.00   72.60

Per class, over windows decided (unknown excluded); P/R = by windows, Pt/Rt = by time
class              true win  pred win     P%     R%    Pt%    Rt%
-----------------  --------  --------  -----  -----  -----  -----
interactive            1515      1375   94.0   87.4   86.6   87.0
cpu_bound               455       431   77.7   76.8   87.5   73.2
sleepy_or_io_like       587       568  100.0  100.0  100.0  100.0
mixed                     0       109    0.0      -    0.0      -
windows 2557  excluded (no truth) 0  unknown 74 (2.9% of windows, 2.8% of time)  accuracy after warm-up 88.4% (time 85.7%)  incl. unknown 85.8%

variant      threads  win  unk%   acc%  acc.t%  warmup.ms  changes  rate/s  decided time by class (%): int/cpu/slp/mix
-----------  -------  ---  ----  -----  ------  ---------  -------  ------  ------------------------------------------
cpu-burn           6  146   2.7   97.2    95.9        432        2   0.059  0/96/0/4
interactive        6  348   3.4  100.0   100.0        311        0   0.000  100/0/0/0
io-disk            6  366   3.3  100.0   100.0        300        0   0.000  0/0/100/0
io-pipe            6  360   3.3  100.0   100.0        303        0   0.000  100/0/0/0
mixed-1s           6  260   3.1   62.7    60.9        346       45   1.327  45/42/0/13
mixed-2s           6  230   1.3   85.9    80.8        354       17   0.502  37/56/0/6
mixed-500ms        6  260   1.5   38.3    34.3        351       75   2.213  49/32/0/19
pingpong           6  366   3.3  100.0   100.0        300        0   0.000  100/0/0/0
sleepy             6  221   3.2  100.0   100.0        400        0   0.000  0/0/100/0
steady workloads: 2 class change(s) after warm-up over 205.5 s of decided thread time => 0.0097 changes/(task*s)

Mixed: summary per variant (true phase changes only, # >= 1; delay stats exclude missed and held)
variant      changes  missed  held  delay.mean  delay.p50  delay.max  unjust.chg  interm.runs  interm.ms.tot  interm.ms.max  relapses  relapse.ms
-----------  -------  ------  ----  ----------  ---------  ---------  ----------  -----------  -------------  -------------  --------  ----------
mixed-1s          30       1     1         532        523        889          16           17           4341            686         0           0
mixed-2s          12       0     0         560        523       1095           2            5           1770            575         0           0
mixed-500ms       66      27    13         376        361        500          44           17           4412            436         6        2529
```

### 4.3 D3 — EEVDF + 24 hogs, and D4 — Aegis + 24 hogs (exact outputs)

D3:
```
true \ pred        unknown  interactive  cpu_bound  sleepy_or_io_like  mixed  total
interactive             16          530         22                  0     20    588
cpu_bound                7           19         64                  0      0     90
sleepy_or_io_like       13            0          0                379      0    392
(time, s)
interactive           1.63        54.25       2.31               0.00   2.10  60.29
cpu_bound             0.71         2.19       9.39               0.00   0.00  12.29
sleepy_or_io_like     1.75         0.00       0.00              46.65   0.00  48.40
class              true win  pred win     P%     R%    Pt%    Rt%
interactive             588       549   96.5   92.7   96.1   92.5
cpu_bound                90        86   74.4   77.1   80.3   81.1
sleepy_or_io_like       392       379  100.0  100.0  100.0  100.0
mixed                     0        20    0.0      -    0.0      -
variant      threads  win  unk%   acc%  acc.t%  warmup.ms  changes  rate/s  decided time by class (%): int/cpu/slp/mix
interactive        4  232   3.4  100.0   100.0        311        0   0.000  100/0/0/0
io-disk            4  244   3.3  100.0   100.0        301        0   0.000  0/0/100/0
io-pipe            4  240   3.3  100.0   100.0        301        0   0.000  100/0/0/0
mixed-1s           4  206   3.4   69.3    71.9        313       30   1.319  41/50/0/9
sleepy             4  148   3.4  100.0   100.0        408        0   0.000  0/0/100/0
variant   changes  missed  held  delay.mean  delay.p50  delay.max  unjust.chg  interm.runs  interm.ms.tot  interm.ms.max  relapses  relapse.ms
mixed-1s       20       0     0         456        477        735          10           10           2122            216         0           0
```

D4 (with `--cpu-comm stress-ng-cpu`):
```
true \ pred        unknown  interactive  cpu_bound  sleepy_or_io_like  mixed  total
interactive             16          533         24                  0     14    587
cpu_bound              275           14      12564                  0    128  12981
sleepy_or_io_like       12            0          0                374      0    386
(time, s)
interactive           1.65        54.88       2.50               0.00   1.48    60.50
cpu_bound            42.42         1.56    2074.11               0.00  54.24  2172.32
sleepy_or_io_like     1.76         0.00       0.00              46.61   0.00    48.38
variant             threads    win  unk%   acc%  acc.t%  warmup.ms  changes  rate/s  decided time by class (%): int/cpu/slp/mix
comm:stress-ng-cpu      240  12874   2.1   99.0    97.4        523       64   0.031  0/97/0/3
interactive               4    235   3.4  100.0   100.0        306        0   0.000  100/0/0/0
io-disk                   4    238   3.4  100.0   100.0        308        0   0.000  0/0/100/0
io-pipe                   4    234   3.4  100.0   100.0        314        0   0.000  100/0/0/0
mixed-1s                  4    225   3.6   76.0    76.2        298       27   1.184  42/52/0/6
sleepy                    4    148   2.7  100.0   100.0        406        0   0.000  0/0/100/0
variant   changes  missed  held  delay.mean  delay.p50  delay.max  unjust.chg  interm.runs  interm.ms.tot  interm.ms.max  relapses  relapse.ms
mixed-1s       20       0     0         384        351        518           7            7           1474            217         0           0
```
Without `--cpu-comm` (synth threads only): interactive P/R 97.4/93.3%, cpu_bound 78.0/85.9%,
sleepy 100/100%, `mixed` decided on 14 windows.

**Effect of r2 under contention** (replay of the same files with `--param rev=1`): on D4,
`io-disk` drops to **0% accuracy** (100% of the time classified `interactive`) and the overall
accuracy goes from 95.0% to 72.2%. On D3, `io-disk` stays at 100%, but `mixed-1s` goes from 69.3
to 56.8%. Without contention (D2), r1 and r2 give identical decisions: same `SUMMARY`
lines, different `e_*` values. r2 therefore fixes contention without costing anything outside
contention.

### 4.4 Transient behavior on `mixed`

Per-phase excerpt (D2, `mixed-1s-r1`, one thread):
```
run                tid   #  change                    t.ms    delay.ms  intermediate (class:ms)  relapses (class:ms)  unjust.
mixed-1s-r1     186947   0  start -> cpu_bound           0         383  -                        -                          0
mixed-1s-r1     186947   1  cpu_bound -> interactive  1000         538  mixed:211                -                          1
mixed-1s-r1     186947   2  interactive -> cpu_bound  2000         568  -                        -                          0
mixed-1s-r1     186947   3  cpu_bound -> interactive  3000         509  mixed:203                -                          1
mixed-1s-r1     186947   4  interactive -> cpu_bound  4000      MISSED  -                        -                          0
mixed-1s-r1     186947   5  cpu_bound -> interactive  5000  530 (held)  mixed:203                -                          2
```

- **cpu → interactive goes through `mixed` for about 200 ms**, as expected from r1/r2. The
  `cpu_bound` stay rule drops as soon as `e_cpu < 500`, after 1 to 2 windows. The
  `INTERACTIVE` entry waits for `e_lburst ≤ 2 ms`, and `e_lburst` must first come down from about
  19,900 (burst of about 1 s) to 10,953: this takes 3 to 4 windows with `ALPHA = 400`. In between
  the two, the `DEFAULT` rule applies, which gives a confirmed `mixed` (K = 2). Episode
  durations are 202 to 217 ms under contention, and almost always 2 windows in D2 (the
  maximum of 575 to 686 ms corresponds to the initial acquisition). Delay of this transition (excluding
  MISSED and held), in min / mean / max: D2 257 / 429 / 541 ms (38 cases), D3 322 / 479 /
  533 ms, D4 329 / 434 / 518 ms.
- **interactive → cpu does not go through `mixed`**. The `CPU` entry is reached from the first
  long window, then confirmed at the next one. Delay, in min / mean / max: D2 328 / 538 /
  1095 ms (28 cases), D3 322 / 420 / 735 ms, D4 244 / 309 / 383 ms. It is bounded by the frequency
  of windows (below).
- **CPU phases missed without contention (D2: 28 out of 108, of which 27 on `mixed-500ms`)**. The cause
  was verified in the windows. Without contention, a CPU-bound thread emits no event, and
  its window only closes at the next event (about 450 to 600 ms later, or at the end of
  the phase). Number of windows that close during a CPU phase of D2: 0 to 4 for
  `mixed-500ms` (1 phase with 0 windows, 8 with 1 window, 15 with 2), 2 to 6 for `mixed-1s`. But
  K = 2 counts **windows**, not time: a CPU phase that produces only one or two
  "voting" windows is never confirmed. The following interactive phases then appear
  as "held". A second effect makes the first worse. The window entering the CPU phase
  still contains the short bursts of the end of the interactive phase: `bursts.n > 0`, so
  `x_burst` is their mean and the open burst of several hundred ms is ignored. In
  D2-mixed, 27 + 17 + 12 windows have more than 50% CPU, closed bursts and an open burst
  > 5 ms. Example (D1, `mixed-1s-r1`, tid 175283): window of 472 ms at 92% CPU, open burst
  of 433 ms, and yet `e_lburst = 8113` (≈ 280 µs).
- **Under contention (D3, D4), no phase is missed** (20 out of 20). The hogs preempt the thread,
  which produces events, hence windows of about 100 ms. Under Aegis, the 20 ms
  slice produces the same effect. The mean delay is 384 ms (Aegis) and 456 ms (EEVDF + hogs).
- **Steady workloads**: no oscillation, except 2 changes on `cpu-burn` in D2 (same type in
  D1). These are two-step acquisitions. First `mixed` (DEFAULT): the first window
  lasts 430 to 535 ms, is at 88–90% CPU and contains 1 or 2 short closed bursts, hence
  `e_lburst` ≈ 5600 instead of ≈ 19,000. Then `cpu_bound`. They make up the 4% of cpu-burn's decided time in
  `mixed`. D4 hogs: 3% of `mixed`, 0.031 changes per task per second.
- The classes `sleepy_or_io_like` (sleepy, io-disk) and `interactive` (interactive, io-pipe,
  pingpong) are 100% correct after warm-up, in all three conditions. All errors
  come from `mixed`: CPU phases, transients, and windows straddling a transition.

## 5. Experiment: alternative parameters (offline, r2 replayed)

This is **not a decision**: the ADR remains unchanged. Each row is a complete replay of the set with
`--param`. "interm." = intermediate episodes (total duration); "delay" = mean / maximum
in ms, excluding MISSED and held.

D2 (EEVDF, no contention, 108 mixed transitions):

| Parameters | acc. (win. / time) | steady changes | MISSED / held | delay | unjust. | interm. | relapses |
|---|---|---|---|---|---|---|---|
| **ADR r2** (α 400, K 2) | 88.4 / 85.7 | 2 | 28 / 14 | 475 / 1095 | 62 | 39 (10.5 s) | 6 |
| α 300 | 85.9 / 83.5 | 3 | 41 / 6 | 534 / 1095 | 76 | 63 (20.0 s) | 5 |
| α 500 | 91.1 / 88.1 | 2 | 20 / 20 | 405 / 1095 | 39 | 19 (5.5 s) | 6 |
| K 1 | 91.9 / 90.9 | 2 | 9 / 7 | 381 / 869 | 74 | 71 (13.2 s) | 0 |
| K 3 | 86.8 / 83.7 | 2 | 32 / 26 | 501 / 1277 | 30 | 17 (7.9 s) | 12 |
| K 1, α 500 | 94.0 / 92.6 | 2 | 8 / 7 | 328 / 869 | 71 | 67 (10.1 s) | 1 |

D3 (EEVDF + hogs, 20 transitions) and D4 (Aegis + hogs, 20 transitions):

| Parameters | D3 acc. | D3 delay | D3 unjust. / interm. | D4 acc. | D4 delay | D4 unjust. / interm. |
|---|---|---|---|---|---|---|
| **ADR r2** | 94.1 | 456 / 735 | 10 / 10 (2.1 s) | 95.0 | 384 / 518 | 7 / 7 (1.5 s) |
| α 300 | 92.0 | 555 / 735 | 14 / 16 (4.3 s) | 92.7 | 502 / 623 | 12 / 13 (2.8 s) |
| α 500 | 96.5 | 306 / 447 | 3 / 3 (0.6 s) | 96.9 | 279 / 416 | 1 / 1 (0.2 s) |
| K 1 | 95.6 | 359 / 447 | 15 / 15 (2.6 s) | 96.0 | 332 / 416 | 17 / 17 (2.6 s) |
| K 3 | 94.1 | 475 / 836 | 0 / 0 | 94.4 | 421 / 490 | 0 / 0 |
| K 1, α 500 | 97.0 | 280 / 447 | 18 / 18 (2.3 s) | 97.4 | 251 / 311 | 16 / 16 (1.8 s) |
| r1 (`rev=1`) | 91.7 (1 MISSED) | 566 / 900 | 17 / 20 (6.0 s) | 72.2 | 429 / 518 | 13 / 13 (2.8 s) |

No configuration creates oscillation on the steady workloads (0 to 3 changes, all
during the acquisition of `cpu-burn`). The trade-off lies entirely on `mixed`:

- **α 500** is the only variant that improves everything at once: accuracy, delay and transients.
  The passage through `mixed` gets shorter, because `e_lburst` comes down faster. Under contention, it
  drops to 1 to 3 episodes over 20 transitions. Without contention, it does not solve the problem of
  single-window CPU phases (20 MISSED and 20 held in D2).
- **K 1** removes almost all missed phases without contention (9 instead of 28) and the
  relapses. The price: each isolated candidate becomes a decision, and the passage through `mixed`
  becomes systematic and more frequent (71 episodes instead of 39 in D2; 15 to 17 instead of 7 to
  10 under contention). K = 1 removes the temporal hysteresis: only the hysteresis on
  the thresholds remains.
- **K 3** is the most stable variant (0 intermediate episodes under contention). On the other hand,
  without contention, it misses more phases and has the longest delays.
- **α 300** is worse on all axes.

The underlying problem, without contention, is not a parameter problem: confirmation
counts windows while the windows of a CPU-bound thread are rare. Several directions
would need evaluating, as ADR changes, and are not implemented:
- make the confirmation temporal (`pending_ns ≥ K·W`);
- in `x_burst`, take the open burst into account when `bursts.n > 0`, for example with
  `max(mean, open_burst)` or a time-weighted mean;
- close windows on tick, on the Aegis side: with Aegis, each slice end is already an
  event.

## 6. Tests

`DEVLOCK_AGENT=sub scripts/devlock.sh build -- cargo test -p aegis-analyze`: 42 unit tests and
10 integration tests passed, no failures. `cargo fmt` and `cargo clippy --all-targets -- -D
warnings` are clean.

Unit tests (`classify.rs`):
- `lg`: reference points of the ADR (lg(0) = lg(1) = 0, lg(1000) = 9953, lg(2000) = 10953,
  lg(4000) = 11953, lg(5000) = 12220), and identity with the BPF loop from 0 to 5000 and at the bounds;
- EWMA: truncation toward `e`, `a` capped, `a` proportional to duration;
- `x_burst`: `open_burst_ns` used only without a closed burst;
- order of the entry rules;
- stay thresholds and "never" rule for `mixed` and `unknown`;
- K confirmation (2 and 1), streak cap, reset of `pending`;
- minimum observation (3 W, then `min_obs = 5`);
- r2: own time, `own = 0` giving `x = e`, and comparison with r1;
- `d = 0`; parsing of `--param`; `rev` not counting as an override.

Unit tests (`classeval.rs`): truth by majority, delay, intermediate episodes and
relapses, held, MISSED, accuracy.

Integration tests:
- hand-made v2 fixture: 4 windows of a CPU-bound thread, decisions computed by hand
  from the ADR. Equivalence is checked in `rev=1` and `rev=2`, detection of a difference of 1
  (exit code 3), the NOT CHECKED mode when a parameter is overridden, and an unknown
  parameter (code 2);
- `classify-eval` on this fixture, with the BPF classes, `--replay` and `--param k=1`.

## 7. Limits and open questions
- D4 has no end line, so record loss is not measured there (see §2).
- `mixed`: true class by overlap majority. A long window straddling a
  transition counts entirely for the majority phase.
- The delay is measured at the window's closing, that is, at the moment the decision exists.
  It is not a latency in the scheduler sense.
- The thresholds were tuned on these same synthetic workloads: the figures above do not
  generalize.
- To be decided by the main agent: should there be a temporal confirmation, should the
  open burst be taken into account in `x_burst`, or should α 500 be adopted? Each of these options requires a revision of
  the ADR (r3) and of the BPF, then a new equivalence check.
