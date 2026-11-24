# Phase 39 — L3-aware placement of cache-heavy tasks (`--cache-spread`, opt-in)

The 3900X has four CCXs, each with its own 16 MiB L3. Two tasks whose working set fills one L3
(for example 12 MiB each) that end up on the same CCX evict each other: each of them runs 4 to 5
times slower than on its own CCX. EEVDF and default Aegis are both blind to this: they place by
idleness and by core, never by cache footprint. This phase measures each task's L3 traffic with
a hardware counter and spreads the heavy ones over the CCXs.

The idea comes from a discussion about memory placement (page colouring, graph partitioning,
a cost function mixing misses, latency and bandwidth). Inside a CPU scheduler, the useful,
measurable part is the **co-location cost**: which tasks share an L3. Page placement and NUMA
are out of scope (one NUMA node, no kernel change).

## 1. Measuring L3 pressure per task

- One perf event per CPU, `PERF_COUNT_HW_CACHE_MISSES`, opened by the loader
  (`perf_event_open`, `cpu = N`, `pid = -1`) and stored in a `PERF_EVENT_ARRAY` map (`cs_pmu`).
  On Zen 2 the generic event counts L2 misses, that is the traffic that reaches the L3.
  The BPF side reads it with `bpf_perf_event_read_value(BPF_F_CURRENT_CPU)`, as `scx_cosmos`
  already does in `struct_ops` (`lib/pmu.bpf.c`).
- In `running`, a sample is opened (counter value and the CPU-time sum); in `stopping`, the
  rate in misses per µs of CPU is folded into a per-task EWMA (`(3·old + new)/4`, task storage
  `cs_store`). Samples shorter than 50 µs or longer than 10 s are dropped.
- **Hysteresis**: a task becomes *heavy* at ≥ `--cache-heavy-rate` misses/µs (default 20) and
  stops being heavy below half of it.
- **Calibration** (pinned, 3900X, misses/µs): pointer chase 1 MiB 96, 4 MiB 119, 12 MiB 86,
  64 MiB 15 (DRAM-bound, the rate falls), `cpu-burn` 0, `xz` 25. Threshold 20 separates them.
- **Cost bound**: one sample every 8 context switches per task, plus one at each slice renewal
  (a task that keeps its CPU never passes through `running`/`stopping`). Tasks of the latency
  class are never sampled nor marked.

## 2. Placement

Each CPU's `cpu_ctx` holds `heavy_tgid`, the tgid of the heavy task running on it (0 if none).
The pick (`cs_pick_cpu`, a flat `__weak` global function: nested `bpf_for` loops inlined into
`select_cpu` made the verifier fail with `-E2BIG`):

1. count, per LLC, the CPUs running a heavy task of **another** process (threads of the same
   process share their data; `--cache-spread-threads` counts them too);
2. if the own LLC has none, stay (most wakeups stop here);
3. otherwise take the LLC with the fewest heavy tasks, strictly fewer than the own LLC
   (ties go to the one with a whole idle core), and claim an idle CPU there, whole core first.

It is called at three points:

| point | when | counter |
|---|---|---|
| `select_cpu` | a heavy task wakes up | `cache_spread_wake` |
| `enqueue` with `SCX_ENQ_LAST` | a heavy task's slice ends with nothing else to run | `cache_miss_*`, move |
| `dispatch` (slice renewal) | a heavy task would keep its CPU, at most every `--cache-move-gap-ms` (100) | `cache_spread_skip` then `cache_spread_move` |

**Bug found on the way**: two co-located walkers whose slices end at the same time both saw an
empty LLC (`stopping` had cleared their marks) and both moved to it, so they were co-located again.
The dispatch path now **reserves** the target: `heavy_tgid` is written on the target CPU at
decision time, and the move is carried out at the next enqueue (`ms->target`); a lost claim
drops the reservation (`cache_miss_race`).

## 3. Reproducer (`benchmarks/phase39/walk.c`, pointer chase)

Pinned, million loads/s per walker: 12 MiB alone on a CCX ≈ 70; two on the same CCX 17 each;
the same two on two CCXs 80–92 each. At 8 MiB: 50–68 on the same CCX against ≈ 100 apart.

Unpinned (`benchmarks/scripts/phase39-cache.sh`, each walker is a separate process):

`20261119T004407Z-phase39-cache`, 3 rounds, 6 s per scenario, million loads/s per walker, median
[min..max]. `cs` = `--cache-spread`, `cst` = `--cache-spread --cache-spread-threads`.
(In this run the report's "CCX used" column also counts the walker's main thread, which sleeps
in `pthread_join`: it is biased and not used here; the script now skips it.)

| scenario | EEVDF | Aegis | `cs` | `cst` |
|---|---:|---:|---:|---:|
| 2 × 12 MiB | 19.7 [19.6..103.7] | 107.0 | 107.2 | 105.5 |
| 3 × 12 MiB | 67.3 [52.0..70.4] | 95.4 [61.8..99.5] | 102.9 [100.1..105.3] | 100.8 |
| 4 × 12 MiB | 37.3 [33.0..40.1] | 38.6 [27.2..98.5] | **99.9** [95.8..100.9] | 87.6 |
| 4 × 12 MiB + 8 hogs | 37.5 | 61.0 [60.2..75.3] | **98.1** [97.8..99.5] | 97.4 |
| 4 × 8 MiB + 16 hogs | 105.0 | 96.9 [89.6..105.0] | 104.2 | 104.1 |
| 4 × 12 MiB + 24 hogs (saturated) | **83.0** [68.0..83.4] | 46.0 | 47.6 | 49.5 |
| 1 process, 4 threads, shared 12 MiB | 112.1 | 105.9 | 106.5 | 105.5 |
| 1 process, 4 threads, private 12 MiB each | 38.7 | 59.1 [36.2..62.4] | 60.7 | **91.1** [86.7..96.7] |

- With idle CPUs, `--cache-spread` turns a lottery into a certainty: at 4 walkers, default
  Aegis ranges from 27 to 99 depending on where they land, `cs` gives 96 to 101 every round
  (×2.6 against EEVDF, whose idle-CPU choice packs them on two CCXs).
- Threads of one process with **private** data need `--cache-spread-threads` (×1.5 against
  `cs`). With shared data, spreading changes nothing, as expected.
- **Saturated** (24 hogs + 4 walkers on 24 CPUs), EEVDF is better (83 against 46–50): it
  time-slices the walkers over all CPUs, while Aegis keeps them on their CPU (long batch slices,
  ADR 0016) and the pick finds no idle CPU to claim. The effect also exists without the option.
  It is a known trade-off of the batch path, not a regression of this phase.

## 4. Full campaign

Gate A with `--cache-spread`: 0 failures at 0, 12 and 48 hogs (`20261118T235744Z-gate-a-aegis`,
`…235815Z…-hogs12`, `…235846Z…-hogs48`). Campaign, 3 rounds, `aegis-x` = default +
`--cache-spread`: `20261118T235927Z-phase06` (S1 to S6) and `20261119T001456Z-phase09` (R1 to R9).

| measurement | EEVDF | Aegis | `--cache-spread` |
|---|---:|---:|---:|
| S1 probe p99.9, 2N (µs) | 2,593 | 14.9 | 16.9 |
| S2 interactive p99 (µs) | 1,320 | 9.67 | 9.89 |
| S3 bursts p99 (µs) | 1,632 | 9.79 | 9.97 |
| S6 warm cache p99 (µs) | 1,476 | 10.3 [10..11.3] | 11.6 [11.5..12.5] |
| R1 build (s) / interactive p99 (µs) | 29.8 / 3,821 | 28.7 / 41.1 | 28.6 / 41.0 |
| R3 xz (s) / probe p99 (µs) | 22.7 / 20.3 | 22.6 / 20.7 [20.5..20.9] | 23.0 / 25.3 [24..33.1] |
| R5 hackbench (s) | 19.5 | 18.7 | 18.8 |
| R6 SQLite transactions/s | 580 | 800 | 807 |
| R7 encode (s) / interactive p99 (µs) | 16.7 / 4,135 | 13.0 / 43.9 | 13.7 / 38.9 |
| R8 requests/s | 161,706 | 153,971 | 153,660 |
| R9 requests/s | 82,972 | 78,768 | 78,544 |

A first campaign, before 1-in-8 sampling (`20261118T231658Z-phase06`,
`20261118T233227Z-phase09`, R1 to R7), had shown a systematic +0.3 to 0.7 µs on interactive
p50 and +3 µs on R1/R7 interactive p99. Sampling removed most of it: what remains is the R3
probe p99 (+4.6 µs, disjoint ranges: `xz` threads are heavy, so each of their slice ends runs
the pick), the S6 warm-cache p99 (+1.3 µs) and R7 encode (+5%, overlapping in the first
campaign).

## 5. Decision: stays opt-in

The gain is real and large, but only where several **processes** with L3-sized working sets
share the machine: ×2 to ×5 per task in the reproducer, where EEVDF leaves them co-located.
None of the real applications of R1 to R9 is in that situation (`xz`, x264 and Blender are
one process each, whose threads share their data), so none of them gains, and three
measurements lose a little. The promotion rule ("regresses nowhere") is not met.

`--cache-spread` stays available for machines running several independent memory-heavy jobs
at once (simulations, analytics, several databases or build caches side by side). Settings:
`--cache-heavy-rate` (misses/µs, default 20), `--cache-move-gap-ms` (default 100),
`--cache-spread-threads` (also separate threads of one process, for multi-threaded jobs with
private per-thread data).

Possible follow-ups, not done: a per-LLC heavy counter kept up to date in `running`/`stopping`
so that the pick does not scan all CPUs; sampling only tasks of the batch class.

## Acceptance checklist

- [x] design note, PMU calibration, verifier constraint (flat global function)
- [x] reproducer pinned and unpinned, synchronized-move bug fixed by reservation
- [x] Gate A 0/12/48: 0 failures
- [x] full campaign S1 to S6 and R1 to R9, twice (before and after 1-in-8 sampling)
- [x] decision: opt-in, reasons recorded
