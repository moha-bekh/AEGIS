# Phase 02 — Offline analysis (`aegis-analyze`)

Crate `analysis/` (binary `aegis-analyze`). Reads the files produced during Phase 02 and
answers the questions of §5 and §6 of `docs/phase-02-plan.md`: per-task signatures, separation
of labeled loads, BPF ↔ procfs cross-validation, detection of profile changes.
Requires no privilege, loads nothing and only reads files.

Inputs:

- `aegis.taskwin/v1` (JSONL, `tp_btf` observer, `docs/schemas/taskwin-v1.md`, ADR 0008);
- `aegis.synth/v1` (JSON, ground truth from `synth-load`, `docs/phase-02-workloads.md`);
- `aegis.procstat/v1` (JSONL, `procstat-sampler`).

Dependencies: `serde 1.0.229` and `serde_json 1.0.154`, already present in `Cargo.lock`, so nothing
new to download.

```sh
DEVLOCK_AGENT=<nom> scripts/devlock.sh build -- cargo build --release -p aegis-analyze
DEVLOCK_AGENT=<nom> scripts/devlock.sh build -- cargo test -p aegis-analyze
```

## 1. Interface

```
aegis-analyze signatures   --taskwin F.jsonl [--synth F.json ...] [--labeled-only]
aegis-analyze separation   --taskwin F.jsonl [--synth F.json ...] [--min-window D] [--min-n N]
aegis-analyze crosscheck   --taskwin F.jsonl --procstat F.jsonl [--tolerance 0.05]
                           [--min-ns 1000000] [--min-count 20] [--max-edge 0.2]
aegis-analyze changepoints --taskwin F.jsonl --synth MIXED.json [--lambda-scale 1] [--min-window D]
common option: --json OUT   (machine-readable results, envelope below)
durations: suffixes ns/us/ms/s (bare number = ns). Exit: 0 ok, 1 input error, 2 usage.
```

Each command writes a readable table to stdout. With `--json OUT`, it also writes an object
`{tool, version, command, inputs, taskwin_header, taskwin_end, lost, warnings, result}`.

## 2. Reader robustness

- Unknown fields ignored, missing fields = 0 / `null` (no `deny_unknown_fields`).
- Invalid JSON lines and unknown record types: ignored and **counted**, with a
  warning.
- Missing header, missing end line (truncated file), `records` ≠ number of windows read,
  number of buckets ≠ 24: warning on stderr, copied into `warnings` in the JSON.
- `lost > 0`: `!!!` warning on stderr **and** banner on stdout (a table without that
  line must not pass for complete). `lost` also appears in the JSON.
- Histogram longer than 24 entries: the excess is poured into the last (open) bucket, it
  is not lost. Shorter or missing histogram: accepted.
- Identity of a task: `(pid, tgid, start_time_ns)`. The `comm` may change: the first
  window of a thread often still carries the parent's name. The last non-empty `comm`
  is kept, along with the list of all names seen.
- Tasks without windows: a thread listed in a synth JSON but absent from the taskwin file
  appears with `windows = 0`, and a warning is emitted.
- Zero-duration window: no rate, no panic.

## 3. Methods

### 3.1 `signatures`

For each task, all windows are summed. Observed time `span` = sum of the
window durations. `last end − first start` is not used, so as to stay correct if there are
gaps. Overlapping windows are counted and reported.

| Column | Definition |
|---|---|
| `cpu%` | Σ`cpu_ns` / span |
| `bursts`, `b.mean` | Σ`bursts.n`, Σ`bursts.sum_ns` / Σ`bursts.n` |
| `b.p50/p90/p99` | quantiles of the merged histogram (§3.2), bounded by the largest `max_ns` |
| `wl.p50/p99` | same on `wake_lat` |
| `rq%`, `rq.p99` | Σ`rq_wait_ns` / span; quantile of the `rq_wait` histogram (without `max_ns`) |
| `blk%` | (ΣS + ΣD) / span. Can exceed 1: blocked time is attributed to the window of the wakeup |
| `S:D` | S and D shares of the blocked time |
| `wk/s`, `vol/s`, `invol/s`, `mig/s` | counters / span |

Label: a tid listed in a synth JSON, with tgid equal to the JSON's `pid`, takes priority.
Otherwise, the `comm` is read as `synth-<short>-<i>` (`cpu`→`cpu-burn`, `int`→`interactive`,
`slp`→`sleepy`, `io`→`io-pipe`, `mix`→`mixed`, `pp`→`pingpong`, even i = `ping`, odd = `pong`)
or as `synth-io-feed` (role `feeder`). The `synth-load` main thread is not labeled.

### 3.2 Quantiles of log2 histograms

Buckets (in µs): 0 = [0, 1); i ∈ [1, 22] = [2^(i−1), 2^i); 23 = [2^22, +∞).

1. Target rank r = q·n (continuous).
2. Take the first non-empty bucket whose cumulative count reaches r.
3. Assume the values are spread **uniformly** in that bucket and interpolate
   linearly: `lo + (r − cumul_before)/count · (hi − lo)`.
4. If `max_ns` is known, it replaces the upper bound of the last non-empty bucket. This also
   closes the open bucket. Without `max_ns`, the open bucket yields its lower bound (a lower bound).

Guarantee: the true quantile is in the same bucket as the estimate, since the counts
are enough to determine the bucket. The relative error is therefore < ×2 for i ≥ 1, and < 1 µs for
bucket 0. On the fixture (uniform bursts 50–500 µs, n = 357), the error measured against the
simulator's exact values is 0.6 % (p50), 0.5 % (p90) and 0.2 % (p99). Uniform interpolation
favors uniform durations; for a very skewed distribution within a
bucket, the error can approach the bucket width.

### 3.3 `separation`

A deliberately simple and explainable method:

- Population of a kind = **all the windows** of all tasks of that kind having a working
  role (`worker`, `ping`, `pong`; the `feeder` is excluded). Only windows of
  duration ≥ `--min-window` are kept, by default window_ns/2 from the header, otherwise 50 ms: short
  windows, notably exit windows, give extreme rates.
- Per-window metrics: `cpu_share`, `burst_mean_us`, `wake_lat_mean_us`, `rq_wait_share`,
  `blocked_share`, `d_share_of_blocked`, `wakeups_per_s`, `vol_per_s`, `invol_per_s`,
  `migrations_per_s`. The definitions are copied into the JSON. A metric that is undefined in
  a window, for example with no burst, is omitted for that window.
- For each kind and each metric, p10, p50 and p90 are computed (type 7 percentiles).
- A pair (A, B) is **separated on a metric** if the intervals [p10, p90] are
  disjoint. At least 80 % of each population is then outside the central interval of
  the other. The effect size is the ratio of medians (larger / smaller), written `x-`
  if a median is zero.
- Fewer than `--min-n` (5) values on one side: `n/a`.
- Verdict per pair: `SEPARATED on k/M: …` (M = testable metrics) or `NOT SEPARATED`.
- `mixed` alternates two regimes: its windows form a bimodal distribution and normally overlap
  `cpu-burn` and `interactive`. This is expected and the table says so.

Limitation: the windows of the same task are not independent, and a task with many
windows weighs more. The criterion is descriptive, it is not a statistical test.

### 3.4 `crosscheck`

For each procstat tid:

1. Pick the taskwin task with `pid == tid` and `tgid == procstat pid`. In case of pid
   reuse, keep the identity that overlaps the sampled period the most, and note it.
2. Compared period [ta, tb]: first and last procstat samples located within the
   BPF coverage [first `win_start`, last `win_end`].
3. procfs value = counter(tb) − counter(ta).
4. BPF value = Σ of the windows weighted by their overlap with [ta, tb] (uniform
   distribution within the two edge windows). `edge%` = share of the BPF value that comes from
   partially covered windows, i.e. the approximate share.
5. Relative error = (bpf − procfs) / procfs. Statuses:
   - `FLAG` if |err| > `--tolerance` (5 %);
   - `small` if max(bpf, procfs) is below the floor (1 ms or 20 events);
   - `edge` if `edge%` > `--max-edge` (20 %).

   The last two statuses are **not judged**.

Compared pairs: `cpu_ns`↔schedstat `cpu_ns` (sum_exec_runtime), `rq_wait_ns`↔schedstat
`rq_wait_ns` (run_delay), `preempt_vol`↔`voluntary_ctxt_switches`,
`preempt_invol`↔`nonvoluntary_ctxt_switches`, `switch_in`↔schedstat `timeslices` (pcount).

The `edge` status comes from a real case in the fixture. The main thread of a process forms a
single window of about 3 s, and its CPU is consumed before the first sample. The uniform
distribution attributes 1.96 ms to it while procfs sees 0. It must neither be counted as an error
nor hidden.

### 3.5 `changepoints`

The `worker` threads of the `mixed` JSON are found by tid and tgid. The ground truth is
`phase_changes[1..]`: entry 0 corresponds to entering the first phase at start, it
is not a change. Only windows that **start** in [`start_ns`, `end_ns`) and
last ≥ `--min-window` (10 ms) are used. The first window of a thread also covers its
pre-start sleep, which belongs to no phase and caused a false alarm.

Series (one value per window, missing value = window skipped):

| Series | Definition | δ | λ |
|---|---|---|---|
| `cpu_share` | `cpu_ns` / duration | 0.05 | 0.5 |
| `busy_share` | 1 − (`rq_wait_ns` + S + D) / duration, clamped to [0, 1] | 0.05 | 0.5 |
| `log_burst_us` | ln(mean burst in µs); window with no completed burst but with CPU: ln(`cpu_ns` in µs), lower bound of the burst in progress | 0.25 | 3 |
| `log1p_wakeups_per_s` | ln(1 + wakeups/s) | 0.25 | 3 |

Detector: two-sided Page-Hinkley, online.

- m_t denotes the running mean since the last reset.
- U_t = Σ(x − m − δ); "increase" alarm if U_t − min U > λ.
- L_t = Σ(x − m + δ); "decrease" alarm if max L − L_t > λ.
- After an alarm, the test restarts from zero at the **next** sample. Reseeding with
  the alarm sample, often a window straddling the change, caused a second
  false alarm (unit test `ph_no_second_alarm_after_transitional_sample`).
- Detection time = `win_end_ns` of the window that triggers the alarm, i.e. the earliest
  an online consumer can know.
- δ is chosen at about 1 to 2 standard deviations of the intra-phase noise on the transformed scale, and
  λ so that a cpu-burn ↔ interactive jump triggers within 1 to 2 windows.
- `--lambda-scale` multiplies all λ to study sensitivity.

Scoring: each real change c_k owns the interval [c_k, c_{k+1}). The first detection
in that interval is a hit, with delay = detection − c_k. Any other detection, or
any detection before c_1, is a false positive. A change without detection is missed.

## 4. Findings on the observer's semantics (important for Phase 03)

The fixture generator applies exactly the attribution rules of
`scheduler/bpf/taskwin.bpf.h`, read on 2026-11-13 in the main tree, while it was being written:

- the window is closed by `tw_get()` **before** the triggering event is applied;
- exit (`tw_on_exit`) does not close a window and emits while the task is still on
  the CPU.

These rules have three measurable consequences on the fixtures. They are design
consequences, **not verified on the kernel**:

1. **The per-window CPU share is very noisy for a CPU-bound task.** The whole slice is
   attributed at switch-out. With slices as long as a window, a window in the CPU phase
   of `mixed` ranges from 0 % to 255 % (fixture, tid 4601), and the p10–p90 pair of `cpu-burn` is
   0.61–1.48. Over the whole task, the sum stays correct. `cpu_share` in change detection
   gives 1 to 2 false positives per thread, whereas `busy_share` (quantities attributed in small
   pieces) gives none. Lead for the observer: when closing a window, attribute
   the already-run portion of the current slice (`sum_exec_runtime − sum_in`, ahead
   by at most one tick).
2. **A purely CPU-bound task never records a burst.** A burst is recorded on
   blocking, and the exit window is emitted before the last switch-out. For `cpu-burn`, the
   `b.*` columns only reflect the initialization burst. `log_burst_us` works around the
   problem with the lower bound ln(`cpu_ns`).
3. **The first burst after a long CPU phase dominates the mean.** For `mixed`, the burst
   of about 1 s is recorded at the first blocking, and `b.mean` ≈ 9 ms versus a median of
   290 µs. The quantiles are more telling than the mean.

Another limitation, structural: a task that sleeps for a long time produces a single long window. The
uniform distribution of `crosscheck` loses its meaning there, hence the `edge` status.

## 5. Test plan

No real taskwin data exists yet: the observer has not been loaded, and this task
forbids itself root and BPF. The tests therefore rely on:

- **Generated fixtures** (`analysis/tests/common/mod.rs`, deterministic): a mini-simulator
  produces for each thread the sequence of slices (becomes runnable → switch-in → switch-out).
  The **same** event stream is used to derive:
  - the taskwin windows, according to the rules of §4;
  - the procstat samples (cumulative counters like procfs);
  - the `mixed` synth JSON with the real change times.

  The parameters reuse the 2026-11-13 demonstration from `docs/phase-02-workloads.md`. They
  are **not** measurements. Six processes (one per kind, plus their main threads), 3 s,
  100 ms windows. The procfs run_delay of tid 4202 is deliberately inflated by 25 % to
  check that it is flagged.
  Files: `analysis/tests/fixtures/{taskwin.jsonl, procstat.jsonl, synth-mixed.json}`.
  The `fixtures_match_generator` test fails if the files diverge from the generator; to
  regenerate them: `AEGIS_REGEN_FIXTURES=1 cargo test -p aegis-analyze --test cli fixtures_match_generator`.
- **Hand-written fixture** `taskwin-edge.jsonl`:
  - no header;
  - an unknown field;
  - an invalid line;
  - an unknown type;
  - an 11-entry histogram;
  - a zero-duration window without histograms;
  - D blocked time;
  - inconsistent `records`;
  - `lost = 2`.
- **Unit tests**:
  - bucket bounds, interpolation, bounding by `max_ns`, open bucket, merge, monotonicity
    in q;
  - Page-Hinkley: silence on a noisy stationary signal, immediate jump, small jump within
    3 to 8 samples, no second alarm after a transition window;
  - hit / missed / false positive scoring;
  - distribution of edge windows;
  - `comm` labels;
  - arguments;
  - tolerant readers.
- **Real unprivileged run**: `synth-load mixed --threads 2 --duration 3s --seed 7
  --cpu-phase 1s --interactive-phase 1s`, with `procstat-sampler --interval 100ms`, to exercise
  the synth and procstat readers on real files.

## 6. Results (2026-11-13)

### Tests

`cargo fmt --check` clean; `cargo clippy -p aegis-analyze --all-targets -- -D warnings` without
warnings; `cargo test -p aegis-analyze`:

- 24 unit tests (library) passed;
- 8 integration tests (`tests/cli.rs`) passed;
- 0 failures.

Highlights of the integration tests on the generated fixtures:

- `separation`: cpu-burn | interactive separated on 7/7 testable metrics; pingpong separated from
  all others on `wakeups_per_s`; interactive | sleepy separated on `wake_lat_mean_us`
  (×13.8); interactive | io-pipe only on 3/10 (`cpu_share`, `wakeups_per_s`,
  `vol_per_s`); cpu-burn | mixed and interactive | mixed not separated (bimodal, expected).
- `crosscheck`:
  - tid 4201, unmodified thread: errors of +0.58 % (cpu), +0.13 % (rq), +0.34 % (vol) and
    +0.51 % (switch_in), due only to the edge distribution;
  - tid 4202: `rq_wait_ns` −20.3 % → `FLAG`, as expected after the 25 % inflation;
  - main thread: `edge`.
- `changepoints`, on 2 threads × 2 changes: `busy_share`, `log_burst_us` and
  `log1p_wakeups_per_s` have 0 missed, 0 false positives and a delay of 104 to 279 ms;
  `cpu_share` has 0 missed but 2 and 1 false positives (§4.1).

### Real run (2026-11-13T15:33:27Z)

Conditions: kernel 7.2.11-arch1-1, sched_ext disabled (fair class / EEVDF), loadavg 0.24,
rustc 1.99.1, nice 19 (via devlock). A single run.

- `procstat-sampler`: 31 samples, end `pid_exited`, read without warnings.
- `synth-load`: read without warnings.
- Real changes recorded in the JSON (ms after `start_ns`): thread 0 at 1000.001 and
  2000.118; thread 1 at 1000.000 and 2000.120.
- `crosscheck` on the real procstat with the edge fixture: 3 tids, each marked "no BPF windows
  for this tid", exit code 0.
- **Pipeline check only, circular by construction.** A pseudo-taskwin is
  derived from the procstat deltas by a throwaway script outside the repository: windows = sampling
  intervals, wakeups ≈ `vol_cs`. Results:
  - `crosscheck` gives 0.00 % everywhere, which validates the tid matching, the choice of the
    period and the distribution on real timestamps, **not** the accuracy of the BPF;
  - `changepoints` on these procfs series: `cpu_share`, `log_burst_us` and `log1p_wakeups_per_s`
    find the 2 changes of each thread, with no false positive, with a delay of 100 to
    150 ms (1 to 1.5 intervals);
  - `busy_share` detects nothing, which is expected: procfs does not provide blocked time.

The raw files (`mixed.json`, `mixed.procstat.jsonl`, `env.txt`, pseudo-taskwin, JSON
outputs) stayed in the agent's scratchpad. They are **not archived** in the repository.

## 7. Verified / not verified

- Verified:
  - the readers (fixtures, real synth and procstat files);
  - the quantile estimator against exact values;
  - Page-Hinkley and its scoring;
  - detection of an injected discrepancy;
  - tolerance to degraded inputs.
- **Not verified**:
  - everything concerning real taskwin data: none exists;
  - the exact conformance of the generator to the final observer. The BPF code was read while
    being written, and the attribution of `wakeup_new`, the wakeups ignored when `t_in ≠ 0` and the
    first observation of an already-running task are not modeled;
  - the values of δ and λ on real noisy data (contention, Aegis);
  - separation on real measurements. The verdicts above are on simulated
    data.

## 8. Open questions

1. Attribute the run portion of the current slice when closing a window (§4.1)? This
   would make per-window `cpu_share` usable, for a negligible BPF cost.
2. Emit a burst at exit (on `tw_on_exit`, if `burst_acc + current slice > 0`) so
   that `cpu-burn` has a burst signature (§4.2)? Or document "burst = until
   blocking, exiting is not blocking"?
3. The schema does not say in which window the triggering event falls. The code places it
   in the new one: should this be written in `taskwin-v1.md`?
4. The [p10, p90] separation criterion is descriptive. Is a per-task criterion needed (median
   of a task's windows, then comparison across tasks) once several repeated
   runs are available?

## 9. Acceptance checklist

- [x] `signatures`, `separation`, `crosscheck`, `changepoints` with stdout table and `--json`
- [x] histogram quantiles documented and tested against exact values
- [x] Page-Hinkley documented (parameters, reset, scoring) and tested
- [x] robustness: unknown fields, missing header, `lost > 0` reported loudly, tasks without
      windows, invalid lines
- [x] deterministic fixtures and no-drift test; hand-written degraded-input fixture
- [x] readers exercised on real `synth-load` and `procstat-sampler` files
- [x] fmt + clippy `-D warnings` clean
- [ ] validation on real taskwin data (under EEVDF then under Aegis) — waiting for
      the observer
