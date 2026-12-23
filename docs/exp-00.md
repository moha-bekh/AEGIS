# EXP-00 — Predictive engine on a dedicated core: feasibility study

> 2026-11-16. User's brief "AEGIS — Experimental Research Brief, Dedicated CPU for
> Predictive Scheduling". Study carried out before any implementation, starting from existing
> measurements, then from three new measurements: offline predictability, gain ceiling
> of a perfect prediction, and cost of a reserved core. Verdict and decision: ADR 0021.

## 1. Already known (do not redo)
| hypothesis | work | result |
|---|---|---|
| predict the length of the next burst | Phase 05 | nothing in the past predicts the next length; bursts ×2 in latency |
| user-space engine that drives the BPF | Phase 14 (hill, bandit, ctx) | never better than the best fixed configuration; worse under hackbench; signal cost +65 ns per `running()` |
| learned classifier distilled into BPF | Phase 15 | NO-GO: missed preemptions ÷2, but extra harmful ones and switches +25 to 40 % |
| H1 wakeup relations | Phase 13 (graph), Phase 21 (`--sync-learn`, default) | stable pairs 90–100 %; exploitation: small gains, already integrated |
| declared application context | Phase 16 (`--roles`) | real gain on media (frames p99 49 → 22 ms) |
| remaining margin versus EEVDF | Phases 28–29 | rpc −2 % (sched_ext path, see kernel version), hackbench +10 % (policy); median tied in switch-all mode |

## 2. Offline predictability (H2, H3)
`benchmarks/exp/predictability.py` on the capture `20261115T061925Z-phase15-capture`
(~200,000 windows of 100 ms, training on round r1, test on r2; logistic regression
versus persistence or the base rate). Outputs: `benchmarks/exp/out/predictability-*.md`.

- **H2 (class change at the next window)**, excluding warm-up: 0.00 to 0.04 % of windows
  for R8, R9, S1–S6; 0.53 % for R1 (precision 4 % at 50 % recall: unpredictable); 6.9 %
  for hackbench R5 (AUC 0.90, precision 40 % at 50 % recall). **Almost nothing to predict, except
  hackbench.**
- **H3 (a task resuming activity without a wakeup)**: rare outside R1 and R5, where it is predictable
  (AUC 0.87–0.99), but a resume is not a latency deadline: usefulness not demonstrated.

## 3. Ceiling: perfect labels (oracle)
Labels written by hand with `--roles` (`scheduler/roles/exp00-oracle-a.roles`: hackbench
and compilation in the background, rpc clients in the foreground, servers in the background; `-b`: the whole rpc
chain in the foreground). Partial mode, 3 rounds, 0 ejections: `20261116T145818Z-phase09`.

| metric | EEVDF | default | oracle A | oracle B |
|---|---|---|---|---|
| R5 hackbench (s) | 19.7 | 21.3 | 21.8 | 21.5 |
| R5 probe p50 / p99 (µs) | 10.1 / 2,846 | 17.2 / 1,442 | **7.5 / 23** | **7.3 / 22** |
| R8 req/s | 159,228 | 156,114 | 155,963 | 155,869 |
| R9 req/s / p99 (µs) | 83,304 / 205 | 81,133 / 213 | 81,039 / 213 | 81,120 / 213 |
| R7 interactive p99 (µs) | 3,998 | 198 | **161** | 165 |
| R7 encoding (s) | 15.8 | 7.6 | 7.4 | 11.4 |
| R1 compilation (s) / probe p99.9 (µs) | 27.6 / 2,754 | 26.6 / 58 | 27.1 / 47 | 26.9 / 55 |

- **Throughput: no gain possible through prediction.** Even with perfect labels, neither
  hackbench, nor rpc, nor compilation go any faster: their gaps do not come from
  misclassification.
- **Latency: real but targeted ceiling.** Under hackbench, knowing that it is background work
  protects the probe (p99 1,442 → 23 µs, ×60); loaded desktop: interactive p99 −19 %.

## 4. Cost of a reserved core
Same workloads confined to 22 logical CPUs (`taskset -c 0-10,12-22`: physical core 11,
CPUs 11 and 23, left free), default and EEVDF, 3 rounds: `20261116T152004Z-phase09`.

| metric (default) | 24 CPUs | 22 CPUs |
|---|---|---|
| R1 compilation (s) | 26.6 | 28.4 (+7 %) |
| R5 hackbench (s) | 21.3 | 23.5 (+10 %) |
| R8 / R9 req/s | 156,114 / 81,133 | 155,797 / 80,933 (≈) |
| R7 interactive p99 (µs) | 198 | 218 (+10 %) |

A reserved core costs 7 to 10 % on compute workloads. The engine itself does not need a
core: a user-space engine consumes a fraction of a percent of CPU (Phase 14), and
in partial mode it runs under EEVDF, never starved by Aegis tasks (in switch-all mode, a
real-time priority is enough). Its reactivity is bounded by its sampling period (ms),
not by contention.

## 5. GO / NO-GO
Criterion set before the measurements: GO if the ceiling (oracle) exceeds the cost of the core plus noise
on at least one relevant workload, without disproportionate regression.
- **Dedicated core: NO-GO.** Certain cost (7–10 % throughput), no throughput gain possible, and no
  reactivity need that sharing does not already meet.
- **Heavy predictive engine (ML): NO-GO.** Transitions are too rare to be a target;
  what matters is a stable "background work" label, not a fine-grained forecast.
- **Lead kept, lightweight and without a dedicated core (config B of the brief):** automatically label
  "massive background work" (e.g. groups of dozens of threads that wake up in a loop,
  like hackbench) with a simple statistical rule in the loader, published through the existing
  `role_map` mechanism. Measured ceiling: probe under hackbench ÷60, desktop −19 %. To be tested first
  in observation mode (compare the automatic label to the oracle), then in A/B.

## 6. Checklist
- [x] Inventory of existing work (§1).
- [x] Offline predictability H2/H3, without train/test leakage (§2).
- [x] Oracle ceiling, 3 rounds (§3).
- [x] Reserved-core control, 3 rounds (§4).
- [x] GO/NO-GO verdict and ADR 0021.
- [x] Automatic "massive background" lead: EXP-01 (`docs/exp-01.md`), by default (ADR 0022).
