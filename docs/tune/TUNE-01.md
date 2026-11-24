# TUNE-01 — Aegis's classifier driving stock EEVDF (`aegis-sched eevdf-tune`)

> 2026-11-23. User: "il faut tester aussi sans passer par sched_ext pour avoir le moins
> d'overhead possible". Step 7 of the plan (`aegis-tune`).
>
> The kernel variants follow:
> - B: an in-kernel EEVDF patch;
> - A: a full fair-class replacement.

## Question
How much of Aegis's gain survives with no sched_ext scheduler, using only the fair class's own
knobs? sched_ext has a mechanism cost. `scx_null` loses the same 4–6% as Aegis on V1/V2 and R9
(SERVER-02, SERVER-07); `tune` pays none of it.

## Mechanism
`aegis-sched eevdf-tune` loads the Phase 02 observer (`observe.bpf.c`: tp_btf on sched_wakeup(_new),
sched_switch, fork and exit; no struct_ops). It runs the same classifier as the scheduler
(`taskwin.bpf.h`) and reads one window record per task. When a task holds a class for `--stable`
windows (default 2 × 100 ms), it applies a policy:

| class | fair-class policy | effect under EEVDF |
|---|---|---|
| interactive, sleepy_or_io_like | SCHED_OTHER, `sched_runtime` = `--lat-slice-us` (default 500 µs) | shorter slice: earlier virtual deadline, so served first; a waking task with a shorter slice may preempt (kernel ≥ 6.12) |
| cpu_bound | SCHED_BATCH (`--no-batch`: unchanged) | no wakeup preemption by it; the default slice |
| mixed, unknown | the task's original attributes | — |

- **Kept:** the nice value, and `SCHED_RESET_ON_FORK` is not set.
- **Never touched:** RT, DL and IDLE tasks, kernel threads (empty cmdline), and tune itself.
- **Restore:** every changed task gets its original attributes back at the end. That is
  `--duration`, SIGINT/SIGTERM, or the end of CMD.
- **Modes:**
  - `--dry-run` classifies and logs without changing anything.
  - `--log FILE` writes one JSON line per change.
  - The end line is `aegis.tune/v1`: applied, restored, failed, skipped, tracked.

## What it cannot do (by design)
- Granularity is one decision per window and task (≥ 100 ms), not per wakeup.
- There are no Aegis queues: no LAT/BATCH DSQs, no vtime of its own, no lag preemption, no
  `--unknown-churn` gate, no locality policy.
- It needs root to change other users' tasks.
  - The sudoers entry already allows `aegis-sched` with any arguments.
  - The user authorised it on the host on 2026-11-23 ("je t'autorise de faire tous").

## Test plan
1. Unit: target mapping and nice kept; `sched_attr` VER1 size (56 bytes).
2. Smoke, in a distroproof VM (root, disposable):
   - `eevdf-tune --all --duration 20` beside stress-ng;
   - check that the interactive probe gets `sched_runtime` 500 µs and the hogs SCHED_BATCH;
   - check that everything is restored at exit.
3. On the host, three columns: EEVDF, EEVDF + `tune`, and Aegis default.
   - phase06 S1–S3;
   - phase09 R1, R5, R7, R8, R9;
   - quick Q8 (game replay);
   - SERVER-02 V5, M1.
   - Also the observer's cost with `--all` (`kernel.bpf_stats_enabled=1`, `prog_stats`).

## Results (2026-11-23, host, partial mode for Aegis, 3 rounds)
Runs: `benchmarks/results/20261123T102115Z-phase06` and `103452Z-phase09` (R1–R9).

`eevdf-tune` = stock EEVDF plus `aegis-sched eevdf-tune --all`. Per round in phase09:
- about 4,300 changes applied, 0 failed;
- all changed tasks restored at the end;
- no `aegis-sched` left after the campaign.

| row | EEVDF | EEVDF + tune | Aegis |
|---|---|---|---|
| S2 interactive p99 + N hogs | 1,360 µs | **13.8 µs** | 10.3 µs |
| S3 bursts p99 + N hogs | 1,327 µs | **13.6 µs** | 10.5 µs |
| S5 I/O latency p99 + N hogs | 1,101 µs | 153 µs | 144 µs |
| S1 probe p99.9, 2N hogs | 2,475 µs | 616 µs | 19 µs |
| R1 kernel build: interactive p99 | 4,278 µs | 1,046 µs (−76%) | 40 µs (−99%) |
| R5 hackbench: duration / probe p99 | 18.9 s / 4,625 µs | **21.1 s (+12%)** / 1,916 µs | 18.7 s / 14 µs |
| R6 SQLite + 24 hogs: tx/s / p50 | 479 / 1,335 µs | 503 / 1,784 µs (+34%) | **797** / 1,152 µs |
| R7 desktop: encode / interactive p99 | 15.8 s / 4,397 µs | 16.8 s / 1,364 µs | **8.3 s** / 42 µs |
| R8 client/server req/s | 158,255 | 157,512 (−0.5%) | 153,625 (−2.9%) |
| R9 rpc chain req/s | 82,002 | 80,910 (−1.3%) | 79,063 (−3.6%) |

### Reading
- **Simple, stable workloads: tune gives about 99% of Aegis's gain.** These are the long-lived
  interactive threads beside long-lived hogs (S2, S3, I/O). Two fair-class knobs are enough when
  every task keeps its class for seconds: a 500 µs slice request for the sleeper, SCHED_BATCH for
  the hog.
- **Real applications: about 60–76% of the tail gain.** Examples: R1 −76% against Aegis −99%, R7
  −69% against −99%, R5 −59% against −100%. The rest is beyond `tune`'s reach:
  - Tasks that live under ~200 ms (compiler jobs in R1/R7, hackbench workers) end before the
    classifier has 2 windows, so they keep SCHED_OTHER and keep preempting. Aegis handles exactly
    these through its `unknown` class and the FAIR-E churn gate.
  - Decisions happen per window, not per wakeup.
  - There are no Aegis queues: R7 encode (8.3 s against 16.8 s) and SQLite throughput (+67%) come
    from Aegis's own dispatch, which EEVDF knobs cannot express.
- **Costs of tune.**
  - hackbench is 12% slower: its 1,000 short-lived threads get SCHED_BATCH or short slices
    halfway through their life.
  - SQLite p50 is +34%: the SQLite thread classifies interactive, gets a short slice and is cut
    more often.
- **Overhead.** Without sched_ext, the throughput rows stay at EEVDF's level (R8 −0.5%, R9 −1.3%).
  Aegis pays its known −3 to −4% sched_ext mechanism cost there. The observer with `--all` costs
  less than these rows can resolve.

### Verdict
`eevdf-tune` is a valid "Aegis-lite" for kernels without sched_ext and for throughput-first
servers.
- It keeps the large gains on stable desktop mixes and pays no sched_ext overhead.
- It does not replace Aegis on churn-heavy or queue-bound workloads (builds, hackbench, the
  desktop encode).
- This also says what the kernel variants (B: EEVDF patch, A: full class) must bring: a
  per-wakeup decision and the `unknown`-class handling of short-lived tasks.
