# Phase 02 — Observing task behavior: report

> 2026-11-13. Plan: `docs/phase-02-plan.md`. Decision: ADR 0008. Format: `docs/schemas/taskwin-v1.md`.
> Detailed log and evidence: `docs/experiments.md`, `benchmarks/results/*-phase02-*`.

## 1. Verdict

**Roadmap exit criteria met**:
- the metrics distinguish the labeled synthetic loads (7 loads, all pairs
  separated except `mixed`, bimodal by construction, whose **phases** are detected 4/4 with no
  false positive);
- no unbounded growth and no orphan entry (10,002 / 10,002 short-lived tasks tracked and
  released; per-task state in task storage deleted at exit);
- instrumentation cost measured and published (≈ 130 ns per event; −8.6 % in the worst case);
- raw data, versions and configuration kept.

**Deferred to Phase 03** (sequencing decision, ADR 0008): hooking
`taskwin.bpf.h` onto Aegis's callbacks (steps 02.1/02.2 of the plan). The `tp_btf` observer
covers measurement under both schedulers; aggregation inside the scheduler is only needed for
online classification, the subject of Phase 03.

## 2. Deliverables

| Deliverable | Where | Role |
|---|---|---|
| Labeled loads | `synth-load` (`workloads/`) | cpu-burn, interactive, sleepy, io-pipe (S state), **io-disk** (D state, `O_DIRECT`), mixed (phases), pingpong; seed, JSON ground truth |
| Unprivileged ground truth | `procstat-sampler` | `schedstat` + per-thread context switches |
| Observer | `aegis-sched observe` (`scheduler/bpf/observe.bpf.c`, `taskwin.bpf.h`) | per-task windows, JSONL `aegis.taskwin/v1`, losses counted |
| Offline analysis | `aegis-analyze` (`analysis/`) | signatures, separation, cross-validation, change points (Page-Hinkley) |

## 3. Validation

**Against the `synth-load` ground truth**: per-thread CPU time identical to the millisecond
(cpu-burn, interactive, pingpong); bursts ±1 %.

**Against `/proc` (independent of the BPF)**: `cpu_ns` −0.3 to −0.7 %, switches and voluntary/involuntary
preemptions −0.1 to −2.9 %, on the 7 loads. **`rq_wait` after a wakeup cannot be
verified through `/proc`**: after a wakeup that triggers a reschedule, the kernel skips the
next clock update (`core.c:2311`, `RQCF_ACT_SKIP`) and `schedstat` measures ≈ 0; the BPF
uses `bpf_ktime_get_ns`. For waits after preemption, the two agree (−3 %).

**Under Aegis**: the observer's total `cpu_ns` for `SCHED_EXT` tasks (26.0818 s)
agrees with Aegis's `run_ns` (26.0810 s) to 0.003 % — two independent measurements.

## 4. Results (EEVDF, 2 threads per load, 5 s)

| load | CPU | burst p50 | wakeups/s | blocked S:D | wakeup latency p50 |
|---|---|---|---|---|---|
| cpu-burn | 98.5 % | (one burst = the whole lifetime) | ~0 | — | — |
| interactive | 3.3 % | 280 µs | 118 | 100:0 | 2–2.5 µs |
| sleepy | 0.2 % | 270 µs | 8 | 100:0 | 9 µs |
| io-pipe | 5.6 % | 280 µs | 198 | 100:0 | 1.9 µs |
| io-disk | 33 % | 23 µs | 14,600 | **1:99** | 1 µs |
| pingpong | 39–45 % | 3.3 µs | 124,500 | 100:0 | 1–1.4 µs |
| mixed | 60 % | bimodal | 46 | 100:0 | 1.7 µs |

Separation (disjoint [p10, p90] ranges): 2 to 8 metrics per pair; `interactive` vs
`io-pipe` differ only by wakeup frequency (same work per burst, by construction).
Change points on `mixed` (100 ms windows): 4/4 per thread and per series, 0 false positives, delay
134–293 ms.

Same loads **under Aegis** (no contention): signatures preserved; `pingpong` +15 %
wakeups/s; `interactive` wakeup latency ~4× higher (9–10 vs 2–2.5 µs), to be studied with
the policy (Phase 04).

## 5. What Phase 02 taught us about Phase 01

- **The −7 % throughput at N/2 with short slices** comes from placement: CPU time per hog
  identical (14.95 vs 14.96 s), but 2.3–3 hogs share an SMT core under Aegis 1 ms versus 0
  under EEVDF (nothing moves a task to a free core outside a wakeup). Lead for Phase 04.
- **Aegis's `oncpu_ns` underestimates** the runs that end in sleep (`stopping()` called
  at dequeue, `ext.c:2214`); `run_ns` is exact. Invariant downgraded to information.

## 6. Defects found during the phase (all fixed)

1. CPU time from timestamps: −3 to −10 % at high switch rates → `sum_exec_runtime`.
2. Watched set of 4,096 tgids silently saturated → removal at `group_dead`, counter.
3. Launch stuck (`spawn`/pipe deadlock) → parent watched during fork.
4. Thread name captured before renaming → read at emission.
5. Windows: the run in progress entirely attributed to the switch-out window; no burst for
   a purely CPU-bound task → partial attribution at close, burst closed at exit.
6. `HOME=/root` passed to the command launched under sudo → user's environment.

## 7. Limits

- One machine, one session; synthetic loads with 2 threads; one repetition per load for
  the signatures (the cost ABAs have 3 repetitions).
- A window is only emitted on an event of the task; a purely CPU-bound task produces
  long windows (real duration exported).
- The observer only sees the watched tasks (or the whole system with `--all`, costly).
- Separation thresholds and Page-Hinkley parameters set on this data; to be revalidated under
  contention.

## 8. Acceptance checklist

- [x] Metrics defined, measured and documented (versioned schema).
- [x] Labeled loads covering CPU, interactive, long sleep, S and D I/O, phases, ping-pong.
- [x] Cross-validation with an independent source.
- [x] Load separation and reaction to phase changes demonstrated.
- [x] fork/exit robustness, bounded memory.
- [x] Cost measured (ABA + `bpf_stats`).
- [x] Same instrumentation under EEVDF and under Aegis.
- [ ] Aggregation inside Aegis (callbacks) → Phase 03.
