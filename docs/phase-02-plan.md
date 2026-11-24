# Plan — Phase 02: observing process behavior

> Plan only: **not started**. Prerequisite: runtime validation of Phase 01 (Gate A then
> Gate B of the roadmap). No classification or prediction here (Phases 03/05).

## 1. Goal and question to settle

Measure, per task and at low cost, the signals that describe its scheduling behavior,
and show that they **distinguish known synthetic loads** (roadmap exit criterion),
without unbounded memory growth or data races.

Central design question: *where* to measure.
- **Inside Aegis** (sched_ext callbacks): free in terms of hook points, but only sees
  `SCHED_EXT` tasks and only when Aegis is loaded.
- **Independent observer** (tracepoints `sched_wakeup` / `sched_switch` in BPF `tp_btf`): sees
  all tasks under any scheduler (EEVDF included) → essential to compare
  EEVDF and Aegis with the **same** instrumentation. Requires root.
- **Unprivileged ground truth**: `/proc/<pid>/task/<tid>/schedstat` (CPU time, runqueue
  wait time, number of runs on a CPU) and `/proc/<pid>/status`
  (`voluntary_ctxt_switches` / `nonvoluntary_ctxt_switches`). Coarse sampling but without
  privilege or BPF: used to **validate** the BPF measurements.

Proposed decision (ADR to be written at the start of the phase): a common BPF collection module, mounted
either in Aegis (callbacks) or in the observer (tracepoints), with the **same output
format**; cross-validation through `/proc`.

## 2. Metric definitions

| Metric | Operational definition | sched_ext source (Aegis) | Tracepoint source (observer) |
|---|---|---|---|
| **CPU burst** | CPU time consumed between the moment the task becomes runnable and the moment it blocks (sum of runs on a CPU between `runnable` and `quiescent(SLEEP)`); also the duration of each run | `running`/`stopping` (already: `slice_at_run − slice`) | `sched_switch` in/out |
| **Wakeup latency** (wakeup-to-running) | `t(running) − t(runnable)` for a wakeup | `runnable` → `running` | `sched_wakeup(_new)` → `sched_switch` in |
| **Runqueue wait** (all causes) | time runnable without a CPU, including after preemption | `runnable`/`stopping(runnable)` → `running` | same + `sched_switch` out with state R |
| **Blocked time** | `t(runnable) − t(quiescent SLEEP)` | `quiescent(SCX_DEQ_SLEEP)` → `runnable` | `sched_switch` out with state S/D → `sched_wakeup` |
| **Wakeup frequency** | wakeups / s, and distribution of intervals between wakeups | `runnable` | `sched_wakeup` |
| Voluntary / involuntary **preemptions** | leaving the CPU by blocking vs while staying runnable (slice exhausted, preemption) | `stopping(runnable)` | prev state of `sched_switch` |
| **Migrations** | change of CPU between two runs | CPU of `running` | `sched_migrate_task` |
| **"I/O-like" score (heuristic)** | share of blocked time in D state (uninterruptible wait) vs S; **do not** treat all sleep as I/O (roadmap) | not visible from sched_ext → observer | `sched_switch` prev_state |
| **Profile change** | statistical break in the series of a metric (see §5) | derived | derived |

Aggregates per task and per window (e.g. 100 ms and 1 s): count, sum, min, max, exponential
moving average (configurable EWMA α), and logarithmic histogram (powers of 2, from
1 µs to ~1 s, ~20 bins) for quantiles without storing each event.

## 3. Collection design

**Per-task state**: `BPF_MAP_TYPE_TASK_STORAGE` (attached to the `task_struct`, released
automatically when the task dies → no leak, no PID-reuse problem).
Fields: timestamps of the last `runnable` / `running` / `quiescent`, accumulated current burst,
window aggregates, histograms.

**Stable identity**: export `(pid, tgid, start_time)` (the `task_struct`'s `start_time`
disambiguates a reused PID), plus `comm`.

**Export to user space** — two modes, to be compared in cost:
1. *Aggregates* (default): at the end of each window, the task pushes a compact record
   into a BPF **ring buffer**; throughput bounded by (nb of active tasks × window frequency).
2. *Raw traces* (diagnostic mode, short duration): one event per transition in the ring
   buffer, with a loss counter.

**Rust side** (`profiler/`): reads the ring buffer, writes **JSONL** (one record per
task and per window) + `machine.json`/`build.json`/`workload.json` from the roadmap's §4 contract.
Versioned schema (`aegis.taskwin/v1`): `ts_window_end`, `pid`, `tgid`, `start_time`, `comm`,
`policy`, `cpu_ns`, `bursts{n,sum,max,hist}`, `wakeup_lat{n,hist}`, `rq_wait{...}`,
`blocked{...,d_state_ns}`, `wakeups`, `preempt_vol`, `preempt_invol`, `migrations`.

**Bounds and safety**: fixed map sizes; ring buffer sized and losses counted;
no allocation in hot paths (storage created at `init_task` / first event);
all updates under the runqueue lock (sched_ext callbacks) or per CPU
(tracepoints); explicit cleanup in `exit_task` for data outside task storage.

**Cost to be measured** (roadmap "observer effect" requirement): `bpf_ktime_get_ns` and one task
storage access per transition (~tens of ns, to be measured). A/B plan: the same campaign with collection
disabled (rodata flag) then enabled, and `kernel.bpf_stats_enabled=1` (root sysctl, to be
requested) for the time spent in each program.

## 4. Labeled synthetic loads (ground truth)

Added to `workloads/` (Rust, unprivileged), each with reproducible parameters and a seed:

| Load | Behavior | Expected signature |
|---|---|---|
| `cpu-burn` | continuous compute loop | long bursts, few wakeups, involuntary preemptions |
| `interactive` | periodic wakeup (1–16 ms), short work (50–500 µs) | short bursts, frequent wakeups, wakeup latency = key metric |
| `sleepy-loop` | long sleep (≥ 50 ms), short work | blocked time dominant, S state |
| `io-like` | blocking on `O_DIRECT` disk reads (fio or native) / pipe | blocked time, share of D state (disk) vs S (pipe) |
| `mixed` | alternating phases (e.g. 2 s CPU, 2 s interactive) | **profile changes** at known times |
| `hackbench`-like | pairs of threads doing ping-pong over a pipe | cross wakeups, migrations |

Each run records the real phase-change times (ground truth for §5).

## 5. Profile-change detection (observation, not classification yet)

Phase 02 goal: **measure** that the metrics react to phase changes, to
prepare the hysteresis of Phase 03.
- Per-metric EWMA with several time constants (fast / slow); fast−slow gap.
- Simple and explainable change detector (CUSUM or Page-Hinkley test on log(burst)),
  computed **offline** in Rust on the JSONL.
- Evaluation: detection delay and false positives relative to the real phase times of the
  `mixed` load.

## 6. Validation

1. **Cross**: for each task, BPF `cpu_ns` vs `schedstat` (field 1) and BPF runqueue wait
   vs `schedstat` (field 2); expected differences < a few %.
2. **Discriminating**: the distributions (bursts, latency, blocked time, wakeups/s) of the loads of
   §4 are separated (table + graphs); this is the roadmap exit criterion.
3. **Robustness**: 10,000 short-lived tasks (fork/exit in a loop) → stable map memory,
   no orphan entry, PID reuse without confusion.
4. **Cost**: Phase 01 campaign replayed with and without collection (ABA verdict).
5. **Comparability**: the same collection (tracepoint observer) under EEVDF and under Aegis.

## 7. Steps and deliverables

| Step | Content | Privileges |
|---|---|---|
| 02.0 | "where to measure" ADR; `aegis.taskwin/v1` schema; synthetic loads of §4; `/proc` collector (schedstat/status) and offline analysis tools | **none** (doable before Gate B) |
| 02.1 | Task storage + timestamps in Aegis (runnable/running/stopping/quiescent), aggregates in a map, no export | loading (after Gate B) |
| 02.2 | Ring buffer export + Rust `profiler/` → JSONL; loss counter | same |
| 02.3 | Independent `tp_btf` observer (EEVDF and Aegis) sharing the same collection code | root |
| 02.4 | `/proc` cross-validation, fork/exit robustness tests, cost measurement (A/B, bpf_stats) | root |
| 02.5 | Analysis: load separation, reaction to phase changes; report `docs/phase-02.md` | none |

## 8. Exit criteria (roadmap)

- The metrics distinguish the labeled synthetic loads (documented separation).
- No unbounded map growth, no data race identified (review + fork/exit tests).
- Instrumentation cost measured and published.
- Raw data, versions and configuration kept according to the §4 contract.

## 9. Risks

- Verifier complexity (loops over histogram bins: bounded, unrolled).
- Cost of timestamps on very frequent paths (wakeups at > 100 kHz on 24 CPUs).
- Ring buffer saturated in raw-trace mode → losses to be counted, not hidden.
- sched_ext measurements limited to `SCHED_EXT` tasks; the EEVDF/Aegis comparison must use
  the tracepoint observer, whose cost adds identically to both.
- The "I/O score" will remain a heuristic (D state ≠ necessarily disk).
