# FAIR-02/03 — The latency-class monopoly and `--lat-cpu-cap` (FAIR-B, opt-in)

> 2026-11-22. User approval of FAIR-B: "ok go". Baseline: `FAIR-01-baseline.md`.

## Failure (FAIR-02)
FAIR-01 F4 has 24 CPU hogs and 24 `stress-ng --cpu-load 90` workers (busy 90% of the time, short
sleeps), all nice 0. Under default Aegis the workers get 81% of a CPU each and the hogs 18%. The
fair split is 50/50; EEVDF gives 43/56.
- Classes during the run (`--export-classes`): 21 of the 24 workers are `interactive`, the hogs `cpu_bound`.
- Counters over ~12 s: 211,588 wakeup preemptions, 0 CoDel demotions, `starve_pick` 1.
- Cause: the classifier keys on burst length, and these bursts are short, so the workers take the LAT
  class. Each wakeup preempts a hog. CoDel only demotes while the LAT queue has a standing backlog, and
  preempting wakeups never wait there.

## Mechanism (FAIR-03)
`--lat-cpu-cap PM` (BPF `lat_cpu_pm`, counter `lat_cap`): at enqueue, a latency-class task whose CPU
share of its own time (classifier `e_cpu`, permille) exceeds PM is treated as MIXED. It goes to BATCH
and preempts nothing. MIXED wakeup preemption (ADR 0030) still requires `e_cpu` ≤ 500.
This is CoDel's rule applied at all times, with a high threshold. The bound it gives: a task keeps
LAT privileges only while it computes less than PM‰ of its time.

## Measurements
| run | what | result |
|---|---|---|
| `20261122T141115Z-fair01` | PM 500, F4/F3/F1b, 2 rounds | F4 share error 76 → 14%; F3, F1b unchanged |
| `20261122T141409Z-fair01` | PM 800, same | F4 67 → 20% |
| `20261122T141717Z-quick` | PM 500 and 800, all Q, 2 rounds | 500: **Q9 service chain −89% requests/s, p99 +55%** (stage threads are heavy LAT tasks), rejected. 800: Q9 unchanged, Q3 build probe p99.9 −75%, Q1 p99 +17% (to confirm), Q8 turns over 50 ms 39 → 46 |
| `20261122T142945Z-quick` | PM 800, Q1/Q2/Q8, 3 rounds | Q1 p99 −8%, p99.9 +56% (one round +136%, ~8 samples), Q2 −10%, Q8 0 A.D. +0% (turns 40 → 37) |
| `20261122T143453Z-fair01` | PM 800, full matrix, 3 rounds | F4 share error **62.9 → 14.9%** (EEVDF 12.9), Jain 0.662 → 0.980 (EEVDF 0.983), max lag 4,119 → 845 ms; F1–F3, F5 unchanged |
| Gate A | PM 800 | 0 failures at 0/12/48 hogs (`20261122T142757Z`, `142828Z`, `142859Z`; `lat_cpu_pm` 800 in the stats) |

## Full ladder (2026-11-22, `AEGIS_X="--lat-cpu-cap 800"`, 3 rounds each, rotated order)
| campaign | result vs default Aegis |
|---|---|
| phase06 `20261122T151705Z` | in noise on every row (probe, hogs, bursts, I/O) |
| phase09 R1–R9 `20261122T152611Z` | in noise: build, encode, xz, Blender, hackbench, SQLite, R8/R9 all within ±2%; R7 probe p99.9 101 → 158 µs with overlapping ranges |
| SERVER-02 `20261122T154517Z` | V3, V4 equal. M1 slightly better (p99 8.5 → 7.1 ms). **M2 worse: p99 5.5 → 9.1 ms, SLO 95.5 → 94.7%** (ranges touch); V5 p99 5.8 → 7.7 ms, overlapping |
| gaming03 `20261122T155408Z` | in noise; G4 turns > 50 ms 27 → 22, G1 1% low 74.9 → 73.6 |
| SERVER-02 M1/M2/V5, **5 rounds** `20261122T225128Z` (2026-11-22, follow-up) | M2: SLO 95.7 → 95.5%, p99 3.3 → 4.2 ms, p99.9 21 → 44 ms, one round of 5 collapses (SLO 87.1%, p99 150 ms). **V5: p99 1.8 → 3.4 ms, p99.9 15.0 → 36.8 ms, ranges disjoint** [3.8..20.5] vs [26.2..118.6]. M1: p99 1.8 → 5.1 ms. Requests/s, batch throughput equal |
| fair01 F5a/F5b 60 s `20261122T164205Z` (eevdf vs aegis-cg) | F5b at 60 s: EEVDF 76.1%, `--cgroup-*` 34.3%. The 10 s result was not a settling artefact |

The ladder is clean except SERVER M2 (the mixed tenant with a latency-sensitive API under a
saturating batch tenant). Some API threads there compute more than 80% of their own time while
they are busy, so they lose LAT. The 3-round campaign could not tell this from noise; the 5-round
rerun (last table row) confirms it.

## Decision
- `--lat-cpu-cap 800` is the FAIR-B option: **accepted, opt-in**.
- It brings the adversarial case to EEVDF's level without measurable cost on the screened rows.
- **Not promoted (settled 2026-11-22).** The full ladder is neutral except the server mixes, and the
  5-round rerun confirms that cost: the API tail under a batch tenant doubles (V5 p99.9 15 → 37 ms,
  disjoint ranges; M2 p99.9 21 → 44 ms). API threads that compute more than 80% of their own time
  while busy lose LAT and wait behind the batch tenant.
  - Promotion is the user's call. The recommendation is to keep it opt-in and recommend it for
    machines that share CPUs between untrusted or batch users (it bounds a gaming tactic).
  - A per-process exemption (the API threads are not the adversary) or a cap measured over a
    longer window could remove the server cost; not tried.
- Remaining FAIR failures, not addressed by FAIR-B:
  - cgroups are off by default (`--cgroup-*` fixes one level);
  - hierarchy F5b fails for every default, EEVDF included (opt-in `--cgroup-hier` fixes it, FAIR-04);
  - nice 19 is quantised by sched_ext.
