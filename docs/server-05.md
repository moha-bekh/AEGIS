# SERVER-05 — Multi-tenant isolation

> 2026-11-20. Plan: `docs/server-roadmap.md` §SERVER-05.

## Starting point
- SERVER-02: Aegis already serves a latency tenant beside batch tenants far better than
  EEVDF + cgroups (M2 p50 266 µs against 201 ms), close to `scx_layered` with `preempt`
  (M2 p99 1,250 against 1,032 µs).
- SERVER-03 screening: `--cgroup-weight` makes the API tenant worse (Q10 p99 +58%, probe
  latency +25%). Cause, in `cg_scale()`: a task's charge is multiplied by its group's runnable
  count × 100 / weight, as if the whole machine were one CPU. A multi-threaded latency tenant
  that uses less than its share is still charged ×nr_runnable.

## Mechanism (`--cgroup-share`, implies `--cgroup-weight`)
A group with runnable tasks is entitled to `nr_cpus × w / Σw` CPUs (Σw over the groups that have
runnable tasks, maintained on each group's 0 ↔ 1 runnable transitions). Its tasks are charged
`× nr_runnable / entitled` only when the group has more runnable tasks than entitled CPUs;
below that, task weight only. This is the multi-CPU reading of cpu.weight (EEVDF reaches it by
per-CPU group entities and load balancing). Not done: per-group DSQs (`scx_layered`-like), since
the class order inside the shared DSQs already serves the latency tenant first (SERVER-02).

## Hypothesis (written before the run)
H-C': with `--cgroup-share`, the API tenant's p99 is not worse than the default (Q10, M1, M2)
and the batch tenant's CPU follows its weight at least as well as `--cgroup-weight`; desktop
rows (Q1–Q6) within noise. Refuted if Q10 p99 is worse than the default in both rounds.

## Results (`20261120T015457Z-quick`, 2 paired rounds, A = default + `--wake-llc-mode 9`)
Gate A `--cgroup-share`: 0 failures at 0, 12, 48 hogs (`20261120T015316Z`, `015347Z`, `015418Z`).

| metric | A | B1 `--cgroup-share` | B2 `--cgroup-weight` |
|---|---:|---:|---:|
| Q10 API tenant p99 (µs) | 1,139 | 4,979 (+642%, +11%: worse) | 1,371 (+14%, +28%: worse) |
| Q10 batch tenant CPU | 88.0% | 87.6% | 87.8% |
| Q9 chain p99 (µs) | 101,163 | 178,578 (+76%) | 193,348 (+92%) |
| Q1 probe p50 / p99 (µs) | 6.22 / 8.73 | ≈ | +12% / +11% |
| Q8 turns > 50 ms | 42 | 16 | 18 |
| other rows | | within ±10% or "to confirm" | |

**H-C' refuted.** The multi-CPU entitlement removes the ×nr_runnable penalty but the API tenant
is still worse than without any cgroup charge, and the service chain too (Q9, where the service
and the hogs share one session cgroup and the other active groups shrink its entitlement).
Batch CPU is the same everywhere: the API tenant never uses its share, so the weights have
nothing to arbitrate. The class order (latency classes first, then vtime) already gives the
latency tenant what isolation would; a cgroup charge only adds a second, coarser order on top.

## Decision
- No cgroup-aware default. `--cgroup-share` stays opt-in (for a machine where a batch tenant
  must be held to its weight), documented as worse for the latency tenant.
- H-C (latency tenant better than EEVDF + cgroups at equal shares) holds with the default by a
  large margin (M2 p99 1.26 ms against 209 ms, `20261120T012442Z-server02`), and the
  SERVER-03 change (`--wake-llc-mode 9`) brings Aegis to `scx_layered`'s level without tenant
  configuration. Per-group DSQs were not built: nothing measured calls for them.
