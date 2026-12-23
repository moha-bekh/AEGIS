# FAIR-01 — Baseline: how fair are EEVDF, Aegis and scx_lavd today?

> 2026-11-22. Campaign `20261122T131330Z-fair01`: 11 scenarios, 5 configs, 3 rounds of 10 s, partial mode,
> config order rotated. Measurement only, no scheduling code for FAIR. Plan and hypotheses:
> `benchmark-plan.md` (written before the run). Metrics: `fairness-contract.md`.
> `aegis-x` here is `--cp-loan` **before** its same-process fix (see §4).

## 1. Results (medians of 3 rounds; full tables in the campaign's `report.md`)
Per-task CPU share, as % of one CPU, by entity group (round 1). Then the contract's metrics.

| scenario | expected | EEVDF | Aegis | Aegis `--cgroup-*` | scx_lavd |
|---|---|---|---|---|---|
| F2c nice 0 / 5 / 19, one CPU | 74.5 / 24.4 / 1.09 | 74.3 / 24.3 / 1.09 | 74.6 / 24.5 / 0.63 | 76.1 / 23.0 / 0.63 | 47.4 / 33.8 / 18.5 |
| F2d same, 72 tasks unpinned | 74.5 / 24.4 / 1.09 | 71.0 / 22.7 / 1.03 | 75.3 / 23.2 / 0.83 | 71.4 / 26.7 / 1.25 | 58.4 / 29.2 / 11.6 |
| F4 24 hogs + 24 tasks running 90% with frequent sleeps | 50 / 50 | 55.9 / 43.2 | **17.9 / 81.3** | 12.3 / 86.9 | 32.9 / 66.4 |
| F5b slice P {p1 12, p2 36 hogs} vs slice Q {12 hogs} | 50 / 16.7 / 100 | 44.7 / 29.6 / 64.9 | 39.8 / 39.7 / 39.8 | 64.3 / 23.4 / 64.3 | 36.3 / 40.8 / 39.9 |

| metric (median) | EEVDF | Aegis | Aegis `--cgroup-*` | scx_lavd |
|---|---|---|---|---|
| F1a 4 hogs, one CPU: max lag / longest wait | 10.8 / 82 ms | 18.2 / 126 ms | 18.7 / 126 ms | 23.2 / 98 ms |
| F1b 48 hogs on 24 CPUs: Jain / 1 s window error p99 / max lag | 0.995 / 49% / 1,267 ms | **1.000 / 5% / 72 ms** | 1.000 / 4% / 53 ms | 0.980 / 89% / 4,446 ms |
| F2a nice 0 vs 5: share error | 0.38% | 0.44% | 0.43% | 102% |
| F2b nice 0 vs 19: share error / longest wait | 1.0% / 294 ms | 27.5% / 2,225 ms | 27.5% / 2,226 ms | 3,337% / 59 ms |
| F3 48 hogs + probe: Jain / probe p99.9 | 0.993 / 2,565 µs | 1.000 / 15 µs | 1.000 / 12.7 µs | 0.962 / 10,024 µs |
| F4 adversarial: share error / Jain | 12.4% / 0.977 | **64.2% / 0.666** | 75.5% / 0.617 | 34.3% / 0.876 |
| F5a cpu.weight 100 vs 300: share error | 1.5% | 98.4% (ignored) | **2.7%** | 107% |
| F5b hierarchy: share error | 77.8% | 138% | 35.3% | 138% |
| F5c cpu.max 400%: share error | 0.42% | 198% (ignored) | **0.55%** | 198% |
| work conservation (all) | ≥ 98.6% | ≥ 99.2% | ≥ 99.2% | ≥ 99.3% |

## 2. Hypotheses (from `benchmark-plan.md`)
- **H1 weights: holds.**
  - nice 0 vs 5 is within 0.1 point of EEVDF.
  - The nice-19 error (27.5%) is the predicted sched_ext quantisation: weight 1/100, so 0.99% against nice 0 instead of 1.44%. With three tasks, 0.63% instead of 1.09%, quantisation plus rounding of nice 5 to 33.
  - The cost of that is the nice-19 task's longest wait: 2.2 s under Aegis vs 0.3 s under EEVDF. It gets 20 ms slices about every 2 s, where EEVDF gives short slices more often. This is not starvation, but it is a coarser service.
- **H2 lag: holds.**
  - On one CPU, Aegis's max lag is 18 ms against EEVDF's 11 ms (20 ms slices vs 0.7 ms base); it stays below the 40 ms bound.
  - On the whole machine, Aegis is far better: 72 ms against 1,267 ms. EEVDF's per-CPU queues drift; Aegis's shared vtime queue does not.
- **H3 adversarial: confirmed, by far.**
  - The tasks that run 90% of the time and sleep often get 81% of a CPU each; the hogs get 18% instead of 50%.
  - EEVDF: 43 / 56. lavd: 66 / 33.
  - The latency class rewards whoever sleeps often, however much it computes. CoDel demotion does not stop it, probably because the LAT queue rarely has a standing backlog here (not checked).
  - This is the first concrete case for **FAIR-B** (a bounded latency credit).
- **H4 cgroups: holds as predicted, with one surprise.**
  - Default Aegis ignores cpu.weight and cpu.max (F5a ≈ 50/50, F5c capped group at 12 CPUs instead of 4).
  - `--cgroup-*` meets F5a (2.7%) and F5c (0.55%).
  - F5b (hierarchy, groups of unequal size) fails everywhere. `--cgroup-*` misses by 35%, but **EEVDF misses by 78%**: slice Q gets 7.8 CPUs instead of 12.
  - So "use native EEVDF for strict hierarchy" is not a safe recommendation on this kernel either. To be confirmed with longer runs (10 s may not be enough for the cgroup load averages to settle).
- **H5 `--cp-loan`: refuted, then fixed.**
  - Under `--cp-loan`, F3 (hogs + probe) lost fairness: 1 s window error 54% vs 5%, max lag 1,077 ms.
  - A targeted rerun counted 6,800 loans in F3 and 0 in F1b. The probe's wakeups were charged to the hog they interrupted, so those hogs looked like wakers of latency work.
  - Fix: only a waker of the **same process** is stamped. Rerun of F3: 0 loans, and the metrics equal plain Aegis (`20261122T135*-fair01`).

## 3. Reading against the brief's questions
1. **Long-run shares** (Q1): right for nice, except the sched_ext quantisation of nice 19. cpu.weight and cpu.max are only right with `--cgroup-*`.
2. **Service debt** (Q2): equal hogs are served more evenly than under EEVDF on the whole machine. On one CPU the lag is larger, about one slice.
3. **Pathological starvation** (Q3): no unbounded case. The adversarial mix gives a 4.5 : 1 split in favour of sleep-often tasks, a large unfairness but not starvation (hogs keep 18%).
4. **cgroups and hierarchy** (Q4): Aegis is flat; nobody passes F5b.
5. **Native EEVDF** (Q8): the right answer for nice precision and cgroups by default. It is not better for hierarchy here, and much worse for equal hogs across CPUs.

## 4. Status and next step
**Update (same day):** FAIR-B was approved and is done as the opt-in `--lat-cpu-cap 800`. F4 drops
from 62.9% to 14.9% share error, EEVDF's level, with nothing else moving: `FAIR-02-latcap.md`.
**Update (FAIR-D):** the opt-in `--cgroup-hier` brings F5b from 34% (flat) to 2.0% share error. EEVDF stays at
76–79% at 10, 30 and 60 s: `FAIR-04-hier.md`.

- Proposed next step (needs approval, brief §7): **FAIR-B prototype** behind its own flag, a bounded latency credit. A task keeps LAT privileges only while its CPU use since wakeup stays below a budget proportional to its weight. Measured on F4 first, then on the regression suite.
- Before that, cheaper checks:
  - F4 with longer runs and other duty cycles (50–95%);
  - F5b at 60 s.
- Not covered yet: switch-all, the application suite. Affinity mixes (F6), task churn (F7) and other
  duty cycles (F4b 50%, F4c 95%) are measured in `FAIR-05-churn.md`.

**Update (FAIR-05, 2026-11-23):**
- F6 (affinity): Aegis 1.0% share error vs EEVDF 2.9%.
- F4b: 3.1% vs 19.7%.
- F4c (95% duty): 51% (17% with `--lat-cpu-cap 800`).
- **F7: a stream of new 50 ms tasks starves long-running hogs under default Aegis** (91% error,
  hogs at 9% of their share). `--unknown-churn-pm 150` brings it to 9.5% (EEVDF 4.6%); default since ADR 0035.
- `--lat-cpu-cap 800` always on is not promoted (server cost at 5 rounds, `FAIR-02-latcap.md`); gated at 250‰ it is the default since ADR 0036 (`FAIR-06-latgate.md`), with `--exact-nice`.
