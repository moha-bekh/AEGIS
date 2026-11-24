# Phase 05 — Offline evaluation of the burst predictor (`aegis-analyze predict-eval`)

Status: tool implemented and tested **on fixtures only**. No real data recorded
with the predictor (ADR 0011) existed at the time of writing: no measurement result
is reported here.

## Inputs

- `aegis.taskwin/v2` (observer or Aegis scheduler) with, per window, the `pred` object:

  | field | meaning |
  |---|---|
  | `alphas_pm` | `[250, 500, 1000]`: α of the three predictors, order of the arrays |
  | `n` | number of bursts scored in the window |
  | `actual_ns` | sum of these bursts |
  | `abs_err_ns[i]` | sum of \|actual − predicted\| of predictor i |
  | `ape_pm[i]` | sum of min(10000, 1000·\|err\|/actual) (‰, cap 10×) |
  | `burst_ns` | α 500 prediction at the end of the window (for the next burst) |

- `aegis.synth/v1` (optional, `--synth`, repeatable): thread labels (as in
  `classify-eval`). Files without a `pred` object (taskwin/v1, v2 prior to ADR 0011):
  accepted, reported as "no predictor data" (never counted as zero error).

## Method

1. **No leakage.** In the BPF (`tw_predict_burst`), at each completed burst `b`, the error is
   computed with the prediction made **before** observing `b`, then the predictor is updated
   (`pred ← pred + (b − pred)·α/1000`). The first burst of a task initializes the three
   predictors and is not scored. The tool only sums: it cannot introduce leakage.
2. **Predictors**: `ewma250` (α = 250 ‰), `ewma500` (α = 500 ‰, the one the policy
   uses with `--predict`), `last` (α = 1000 ‰ = "last value", naive reference).
3. **Aggregation** per task (identity pid, tgid, start_time), per workload and overall,
   exclusively as **ratios of sums**:
   - `MAE = Σ|err| / n` (ns);
   - `MAE% = Σ|err| / Σ burst`: MAE relative to the mean burst;
   - `MAPE = Σ ape_pm / n / 10` (%), each burst capped at 1000%.
   The three predictors are scored on **the same bursts**: comparing the sums amounts to
   comparing the means. Best predictor = smallest sum, separately for MAE and MAPE
   (exact ties shown as `a=b`).
4. **Why two metrics.** The MAPE gives the same weight to each burst: a 3 µs burst
   predicted at 30 µs weighs 900%, as much as a thousand bursts well predicted at 1%. The cap (10×) bounds
   this effect without removing it. The MAE (and MAE%) weights by duration: it says what the
   error costs in CPU time, hence what matters for a predicted slice. When the two
   point to different predictors, both are reported; the intended use
   (slice, preemption barrier at 2 ms) decides.
5. **Labels**: thread listed in a synth with role `worker`/`ping`/`pong` → label
   (`label`, or `kind`) of the synth; other role (io-pipe feeder) → `label/role`; thread absent
   from every synth → `other`.

## Usage

```
aegis-analyze predict-eval --taskwin RUN.taskwin.jsonl [--taskwin ...] \
    [--synth S.json ...] [--series TID] [--json OUT.json]
```

Text output:

- header: predictors, number of files, of tasks (labeled, with scored bursts), and one
  line `<file>: no predictor data` per file without a `pred` object;
- **Per workload**: `tasks`, `bursts` (scored), `mean.us` (mean burst), then for each
  predictor `MAEus`, `MAE%`, `MAPE%`, and `best.MAE` / `best.MAPE`. `ALL` row = overall;
- **Per synth-labeled task**: same columns per thread; **Other tasks**: the 10 unlabeled
  tasks with the most scored bursts (all of them in the JSON);
- a `no predictor data` cell (no `pred` object) or `no scored bursts` (`pred` objects
  present, `n = 0`) replaces the scores;
- `--series TID`: one line per window of the thread — true phase (synth `mixed`; `a>b` if the
  phase changes within the window), `n`, observed mean burst (`actual_ns/n`), α 500 prediction at the
  start of the window (`pred.before` = `burst_ns` of the previous window) and at the end
  (`pred.after`), MAE per predictor within the window. On a `mixed` task, this shows the tracking
  lag: how many windows after `cpu-burn>interactive` the prediction catches up with the observed
  burst;
- **Notes** recalling the limits below.

JSON (`--json`): `result.predictors`, `result.files[]` (status per file),
`result.workloads[]`, `result.overall`, `result.tasks[]` (raw sums `sums` + `summary`),
`result.series` (or `null`), `result.notes`; `warnings` contains all warnings.

Exit codes: 0 ok; 1 input error; 2 usage (no `--taskwin`, non-integer `--series`).
A `--series` on an absent tid is only a warning.

## Limits

- **Per-window aggregation**: only sums are exported. The per-burst distribution
  (median, p99 of the error, error by burst size) is not available.
- **No "class mean" reference**: a predictor that would predict the mean burst of
  the task's class would require the individual bursts; it cannot be computed from
  these sums. The only naive reference is `last`.
- **MAPE inflated by tiny bursts** (see Method §4), even capped.
- **MAE% dominated by long bursts**: a workload mixing 10 µs and 100 ms bursts is
  summarized by its long bursts.
- A burst is only scored at its end (blocking): a purely CPU thread (never blocked) has
  almost no scored burst; `open_burst_ns` does not enter the evaluation.
- `pred.before` assumes consecutive windows: in case of lost records
  (`lost > 0`, reported), it may date from more than one window earlier.
- Windows whose `pred` object is malformed (arrays ≠ 3 elements, different `alphas_pm`,
  `ape_pm` > 10000·n): ignored and reported.

## Test plan and results

Unit tests (`analysis/src/predeval.rs`) on hand-built v2 windows: ratios
of sums, MAE/MAPE disagreement and ties, absence of `pred` object vs `n = 0`, rejection of malformed
objects, synth/feeder/other labeling, series (previous prediction, phases).
Integration tests (`analysis/tests/cli.rs`) on `tests/fixtures/taskwin-pred.jsonl`
(written by hand, expected values computed by hand) + `synth-mixed.json`, and on the old
`taskwin.jsonl` (v1 → "no predictor data").

Results: see the sub-agent's report. **Not tested on real data.**
