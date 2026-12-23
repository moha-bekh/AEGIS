# Phase 25 — Preferred cores (CPPC ranking): report

> 2026-11-16, night, autonomously. Host `test-host` (Ryzen 9 3900X, `amd-pstate-epp`,
> `prefcore` enabled), partial mode. Level 1 only.

## Hypothesis
Zen 2 exposes a per-core boost ranking (`acpi_cppc/highest_perf`: 216 for CPUs
0/2/12/14, down to 166 for 11/23). Placing latency-class wakeups on the best-ranked
cores should reduce median latency under load, our last median deficit vs EEVDF.

## Design (`--prefcore N`, off by default)
- The loader sorts CPUs by decreasing `highest_perf` (`sysfs::prefcore_order`, core then
  CPU on ties; empty if the file is missing or if all ranks are equal).
- `select_cpu()` of a latency-class task: its `prev_cpu` if it is free and among the first N,
  otherwise the first of the N whose whole core is free, otherwise the first free one of the N
  (`prefcore_pick`, counter `prefcore`). Otherwise, the usual path.

## Results (quick screening `20261116T001616Z-quick`, B = default + `--prefcore 8`)

| metric | EEVDF | A | B | verdict |
|---|---|---|---|---|
| Q1 probe p50 under 2N hogs (µs) | 4.96 | 5.57 | 5.63 | ≈ |
| Q1 probe p99.9 (µs) | 2,662 | 9.8 | 13.8 | +40% (p99.9 noise at 8 samples) |
| Q6 rpc chain: req/s | 82,766 | 75,031 | 72,624 | −3% (two rounds) |
| Q6 p99 (µs) | 213 | 274 | 289 | +5% |
| others | | | | ≈ |

Reading: under saturation (Q1) no CPU is free, so the rule does not apply; the median does not
move. At medium load (rpc), grouping wakeups on 8 CPUs increases migrations and
contention on those cores: −3% throughput. The frequency gain of a preferred core (a few %)
does not show at the scale of 20 µs wakeups.

## Verdict
**Null result**, slightly negative on rpc. Exit criterion (median under load ≤ EEVDF without
throughput loss) not met. Reused by Phase 27 (QoS) for the `fg` roles.

## Checklist
- [x] Design, Gate A at 0/12/48 hogs. [x] Level 1. [ ] Levels 2/3: not launched (negative triage).
