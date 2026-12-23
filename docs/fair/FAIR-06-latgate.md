# FAIR-06 — Gated latency cap (`--lat-cap-gate-pm`, FAIR-F) and exact nice weights (`--exact-nice`, FAIR-G)

> 2026-11-23. User: "ok go" (the F4c fix, then nice 19), then "tu peux avancer en autonomie pour
> tout faire". Both mechanisms are on by default since ADR 0036.

## 1. FAIR-F: gate `--lat-cpu-cap` at the machine level
**Problem.** Tasks running 90–95% of the time with very short sleeps classify as latency (FAIR-01
F4, FAIR-05 F4c). They then preempt CPU hogs at every wakeup and take most of the machine:

| scenario | share error, default Aegis | share error, EEVDF |
|---|---|---|
| F4 | 79% | — |
| F4c | 51–73% | 7.9% |

`--lat-cpu-cap 800` removes the latency class from a task that computes more than 80% of its own
time (FAIR-02). Always on, it cost the mixed-tenant server: V5 p99.9 went from 15 to 37 ms over
5 rounds, because the API's busy threads lost the class too.

**Mechanism.** The cap applies only while latency-class tasks above it (`e_cpu` > cap) use more
than PM‰ of the machine for two 500 ms windows in a row.
- The accounting reuses the FAIR-E window (`ops.stopping`, per-CPU sums, a cmpxchg roll every
  500 ms). The per-CPU value is now `struct unk_acc {unk, lat}`.
- Counter `lat_hot_win` counts the windows with the cap on.
- PM = 250 means six CPUs' worth of latency-class hogs. The API tenant of the server scenarios uses
  10–19% of the machine in total, so it stays below the gate. F4/F4c use more than 50%.

## 2. FAIR-G: exact nice weights
sched_ext hands BPF schedulers `p->scx.weight`, the fair weight rounded to the cgroup scale
(1..10000, nice 0 = 100). The rounding distorts high nice values:

| nice | fair-class share vs nice 0 | after sched_ext rounding |
|---|---|---|
| 19 | 15/1024 = 1.46% | 1% (weight 1) |
| 18 | 18/1024 = 1.76% | 2% |

`--exact-nice` charges vtime with `sched_prio_to_weight[static_prio - 100]` (SCHED_IDLE: 3), the
kernel's own table. At nice 0 it is identical to the old path (1024/1024 = 100/100).

## Measurements
| run | what | result |
|---|---|---|
| Gate A `20261123T061702Z` | gated cap, 48 hogs | 0 failures |
| `20261123T061756Z-fair01` | F4, F4b, F4c, F1b, 2 rounds, aegis vs `--lat-cpu-cap 800 --lat-cap-gate-pm 250` | see below |
| `20261123T062149Z-server02` | V5, M1, M2, 3 rounds | cap never on (`lat_cap` 0, `lat_hot_win` 0); V5 p99.9 14 → 34 ms (ranges 9.5–39) |
| `20261123T062738Z-server02` | A/A control, V5 and M2 | M2 p99.9 16 vs 7 ms with disjoint ranges: 3 rounds of pure noise give this |
| `20261123T063139Z-server02` | V5, M2, 5 rounds | cap never on; V5 p99.9 16.8 → 10.9 ms, M2 19.6 → 16.5 ms: noise |
| `20261123T063806Z-quick` | all Q rows, `--server`, 2 rounds | cap never on. Q8 turns > 50 ms 50 → 38; Q4 (bimodal, FAIR-05) and Q10 (+17%, +658%) not attributable |
| Gate A `20261123T064709Z` | `--exact-nice`, 48 hogs | 0 failures |
| `20261123T064749Z-fair01` | F2a–d, eevdf vs aegis vs `--exact-nice`, 2 rounds | see below |
| Full ladder, both options | phase06 `065327Z`, phase09 R1–R9 `070233Z`, SERVER-02 `072140Z`, gaming03 `073030Z` | cap never on, no niced task in these rows: no code path differs from the default; all moves within known noise (V5 p99 one round at 47 ms) |
| Gate A, new default | `20261123T081929Z`, `082010Z`, `082050Z` (0/12/48 hogs) | 0 failures |

**Gated cap** (`061756Z-fair01`), share error:

| scenario | default | gated cap | other references |
|---|---|---|---|
| F4 | 78.9% | **20.3%** | — |
| F4c | 73.1% | **6.3%** | always-on cap 16.6%, EEVDF 7.9% |
| F4b | 2.6% | 2.8% | — |
| F1b | 0.89% | 0.98% | — |

On F4c the gated cap beats the always-on cap: the task stays in the cap regime, which it entered
on a machine-level signal.

**Exact nice** (`064749Z-fair01`), share error:

| scenario | EEVDF | Aegis | `--exact-nice` |
|---|---|---|---|
| F2a (nice 0 vs 5) | 0.40% | 0.42% | 0.50% |
| F2b (nice 0 vs 19) | 10.7% | 27.8% | **1.5%** |
| F2c (0 / 5 / 19) | 6.8% | 42.5% | **4.1%** |
| F2d (whole machine) | 3.5% | 33.0% | 18.2% (2.9 / 33.5) |

F2d stays bimodal: one round at EEVDF's level, the other unchanged. That points to a second,
machine-wide cause (placement of nice-19 tasks across CPUs), not the weight.

## Decision
Both are the default under p10 (ADR 0036):
- `--lat-cpu-cap 800 --lat-cap-gate-pm 250` and `--exact-nice`.
- Opt-outs: `--lat-cpu-cap 0` (no cap), `--lat-cap-gate-pm 0` (always-on cap), `--no-exact-nice`.

## Default, full matrix, partial and switch-all (2026-11-23)
Runs: `20261123T082141Z-fair01` (partial) and `083438Z-fair01` (switch-all, `--switch-all
--attended-host`, kernel.sysrq=1, every task on sched_ext). EEVDF vs the new default, 2 rounds.
`fair01.py --switch-all` is new: no `chrt -e`, Aegis loaded with `--switch-all --attended-host`,
lavd refused.

| scenario | EEVDF partial | Aegis partial | EEVDF switch-all | Aegis switch-all |
|---|---|---|---|---|
| F1a / F1b equal hogs | 0.37 / 0.84% | **0.26 / 0.60%** | 0.41 / 0.95% | **0.27 / 0.70%** |
| F2b nice 0 vs 19 | 0.98% | 1.5% | 8.5% | **2.5%** |
| F2c 0 / 5 / 19 | 4.0% | 4.1% | 0.46% | 4.1% |
| F2d whole machine | 3.6% | 11.1% | 4.0% | 14.3% |
| F4 (90% duty) | 11.6% | 13.1% | 11.0% | 17.5% |
| F4b (50% duty) | 21.7% | **2.0%** | 21.3% | **2.7%** |
| F4c (95% duty) | 9.7% | 29.2% (20 / 38) | 8.7% | **5.8%** |
| F6 affinity | 3.3% | **0.58%** | 4.9% | **1.2%** |
| F7 churn | 5.6% | 10.4% | 5.4% | 9.8% |
| F5a / F5c cgroups | 1.2 / 0.6% | 99 / 198% (ignored, `--cgroup-*` opt-in) | 2.8 / 0.5% | 98 / 197% |
| F5b nested cgroups | 81% | 138% | 82% | 138% |

- Switch-all agrees with partial: kernel threads and the desktop under Aegis do not change the
  shares.
- **F4c flapped in partial** (20 / 38%): only 8–22 of ~48 windows had the gate on. Two fixes
  followed:
  - **Hysteresis.** The gate turns off only after 6 cool windows (3 s), not 1.
  - **Lower threshold while on.** While the gate is on, the per-task threshold is 3/4 of the cap
    (600‰). A capped task waits more, its `e_cpu` fell under 800 and it took the latency class
    back.
- With both fixes (`20261123T085412Z-fair01`, 4 rounds):
  - F4 11.4% (EEVDF 11.6%);
  - F4c 22.3% [18.6..31.1];
  - F4b 2.7%.
- **Open: the F4c residual is now the other way.** The capped 95%-duty tasks get 34–41% of a CPU
  against 50% fair. The hogs get 58–65%. EEVDF reaches 8–10%.
- Gate A on the final version: 0 failures (`20261123T085746Z`, `085827Z`). The hysteresis and the
  threshold act only while the gate is on, which no ladder row reached.
