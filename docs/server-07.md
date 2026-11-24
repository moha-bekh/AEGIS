# SERVER-07 — Final server evaluation (switch-all, `scx_layered` reference)

> 2026-11-23. Roadmap Part IV, last phase: final evaluation on the current default (p10 + ADR 0015
> to 0036). User: "tu peux avancer en autonomie pour tout faire".

## Setup
- Campaign: `benchmarks/results/20261123T090523Z-server02`.
- Command: `server02.sh --switch-all --layered-preempt --reps 3`.
- Scenarios: V1–V5, M1, M2.
- kernel.sysrq=1. Every task of the machine runs under the tested scheduler.
- 0 abnormal exits; sched_ext `disabled` at the end.

| config | what |
|---|---|
| eevdf-cg | EEVDF with the tenants' cgroup weights (API 100, batch 100 or 400) |
| aegis | Aegis default, `--switch-all --attended-host`, no configuration |
| aegis-srv | Aegis default + `--cgroup-weight --cgroup-max` |
| scx-layered | `scx_layered` 1.1.4: one Open layer per tenant cgroup (`CgroupRegex`), the API layer with `preempt: true`. This means it is told which tenant is latency-sensitive. |

## Results (medians of 3 rounds)
| scenario | measure | EEVDF + cgroups | Aegis | Aegis + cgroups | `scx_layered` |
|---|---|---:|---:|---:|---:|
| V1 unix, closed loop | requests/s | **55,623** | 53,494 (−3.8%) | 53,744 | 52,881 (−4.9%) |
| V2 TCP, closed loop | requests/s, p99.9 | **49,060**, 1,062 µs | 45,932, 2,254 µs | 45,596, 1,448 µs | 46,922, 1,078 µs |
| V3 50%, alone | p99 / p99.9 (µs) | **642 / 1,045** | 676 / 1,100 | 684 / 1,104 | 688 / 1,116 |
| V4 80% + N hogs | dropped, within SLO, p50 | 65%, 0.01%, 203 ms | 6.7%, 4.5%, 6.8 ms | 9.1%, 0.2%, 139 ms | **0.0%, 48.9%, 1.0 ms** |
| V5 50% + 2N hogs | within SLO, p99 | 0.03%, 210 ms | 97.5%, 1.32 ms | 96.2%, 1.51 ms | **98.8%, 1.05 ms** |
| M1 tenants 100/100 | within SLO, p99 / p99.9 | 0.02%, 210 / 212 ms | 97.7%, 1.27 / 2.18 ms | 96.4%, 1.48 / 2.63 ms | **99.1%, 0.98 / 1.71 ms** |
| M2 tenants 100/400 | within SLO, p99 | 0.00%, 217 ms | 97.7%, 1.27 ms | 96.4%, 1.48 ms | **99.1%, 0.97 ms** |
| M1 | batch throughput (bogo/s) | **29,846** | 27,495 (−7.9%) | 27,277 | 27,049 (−9.4%) |

## Reading
- **Contention without configuration.** Aegis serves the latency tenant at 97.5–97.7% within the
  1 ms SLO, against 0% for EEVDF with cgroup weights. `scx_layered`, which is told the latency
  tenant and allowed to preempt for it, reaches 98.8–99.1%, with p99 about 25% lower. Aegis gets
  there with no configuration.
- **The gap left is saturation (V4, 80% of capacity + N hogs).**
  - `scx_layered` serves every request (48.9% within the SLO).
  - Aegis drops 6.7% and has 4.5% within the SLO. That is unchanged since 2026-11-19 (6.5%, 5.6%).
  - This is the only row where knowing the tenant matters more than inferring it.
- **Without contention (V1–V3)** the three sched_ext schedulers are within 1–2% of each other,
  and 4–6% below EEVDF.
  - This is the known sched_ext mechanism cost (`scx_null` control, SERVER-02); it is not
    Aegis's policy.
  - V2's p99.9 under Aegis (2.25 ms, ranges 1.1–2.6) is the only tail outlier.
- **The cgroup options (`aegis-srv`) cost here.** They are worse than the plain default on every
  contended row: SLO −1.3 points, and V4 p50 139 ms. They stay opt-in, for quota and weight
  enforcement only.
- **Batch throughput.** All sched_ext schedulers give the batch tenant 8–10% less than EEVDF,
  which does not serve the API at all.

## Gate
- Roadmap gate "desktop campaigns without regression": the full ladder on the same default
  (phase06, phase09 R1–R9, gaming03, 2026-11-23, ADR 0036) is within noise of the previous default.
- **SERVER-07 closed.** Aegis without configuration is the best scheduler here that needs no
  tenant knowledge.
- Open item: saturation (V4). A configured `scx_layered` stays ahead there.
