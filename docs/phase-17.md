# Phase 17 — Energy-aware placement (energy branch): report

> 2026-11-15. Host `test-host` (Ryzen 9 3900X, 12 cores / 24 threads, 4 CCX of 3 cores), kernel
> 7.2.11, governor `powersave`, EPP `balance_performance`. Partial mode. RAPL energy of the whole
> package (`intel-rapl:0/energy_uj`, sudoers `52-aegis-rapl`), hence of **the whole machine**, and
> not only of the measured tasks. The "cache" branch (PMU signals) is **not
> started**.

## Design

- `--pack N`: on wakeup, before the default idle-CPU search, take an idle CPU
  among the first N of a fill order (`pack_order`, built by the loader from
  sysfs: physical cores first, CCX by CCX). Goal: group light load on few
  cores/CCX so the others stay in deep idle. Counter `PACK`.
- No frequency change: the governor stays the system's.

## Test plan

`benchmarks/scripts/phase17.sh`, 20 s per scenario, scheduler order rotated:

| scenario | workload | measurements |
|---|---|---|
| E0 | nothing | idle power |
| E1 | `synth-load interactive`, 8 threads | W, wakeup latency |
| E2 | `synth-load rpc` 4 clients / 1 server, 20 µs per request | W, µJ/request, throughput, latency |
| E3 | `synth-load media` (2 audio + 1 render) | W, xruns, frame interval p99 |

Configurations: EEVDF, P10 (binary default, sync guard included), P10 + `--pack 6` (1 CCX),
P10 + `--pack 12` (2 CCX). Gate A with `--pack=6` at 0 and 48 hogs: 0 failures.

## Results (`benchmarks/results/20261115T134539Z-phase17`, 2 rounds, 0 ejections)

| metric | EEVDF | P10 | pack 6 | pack 12 |
|---|---|---|---|---|
| E0 idle (W) | 22.8 | 25.4 [22.9..27.9] | 23.2 | 23.9 |
| E1 interactive (W) | 33.8 | 36.1 | 34.3 | 34.3 |
| E1 wakeup p50 (µs) | 4.11 | 5.63 | 4.28 | 4.38 |
| E2 rpc (W) | 39.7 | 46.2 | 40.7 | 41.1 |
| E2 energy per request (µJ) | 978 | 1,267 | 1,121 | 1,137 |
| E2 requests/s | 40,756 | 36,606 | 36,474 | 36,308 |
| E2 latency p99 (µs) | 153 | 169 | 170 | 170 |
| E3 media (W) | 35.6 | 35.9 | 35.7 | 35.4 |
| E3 xruns / frame p99 | 0 / 21.9 ms | 0 / 21.9 ms | 0.5 / 21.9 ms | 0 / 21.9 ms |

Verdicts (Phase 06 noise rule, band ≥ 10%):

1. **P10 costs energy at low load**: on light rpc, +16% power and +30%
   energy per request compared with EEVDF, with 10% less throughput. At idle and in
   interactive, the gaps stay within noise, but the trend is the same (+7–12%).
   Hypothesis, not verified: wakeups, kicks and preemptions that keep cores from reaching
   deep C-states. To be measured (C-state residency with `turbostat`, kick counters).
2. **`--pack` reduces this overhead without erasing it**: rpc power brought down to +3–4% over EEVDF
   (−12% vs P10), energy per request to +15% (−12% vs P10). Throughput and latency
   stay those of P10: packing does not recover the gap to EEVDF. 6 and 12 CPUs cannot be
   told apart.
3. Media (E3): no quality difference (load too light to separate them).

**Exit criterion** ("a measured gain per sub-branch … or a documented null result"):
energy branch: measured gain **vs P10** (−12% µJ/request), **null result vs EEVDF**.
`--pack` remains an option, not promoted. Cache branch: not tested.

## Next steps

- Measure C-state residency (P10 vs EEVDF, E0–E2) to confirm the cause of the overhead.
- P10's rpc throughput gap (−10%) is the same as in R8/R9 (Phase 13): common lead.
- Cache branch (PMU, LLC misses): to do.

## Acceptance checklist

- [x] Design, test plan, raw results kept, 0 ejections, `disabled` state at the end.
- [x] Gate A `--pack=6` (0 and 48 hogs).
- [ ] Cache branch.
- [ ] Explanation of P10's energy overhead (C-states).
