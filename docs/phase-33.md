# Phase 33 — Synchronous wakeups: placement near the waker (`--sync-affine`)

> 2026-11-18. Host `test-host` (Ryzen 9 3900X, 4 LLCs of 6 CPUs), kernel 7.2.11, partial mode,
> frequency fixed at 4.2 GHz by the BIOS (see Phase 32 E3).

## Context

Phase 32 established that the default's energy overhead at low load comes from placing
wakeups on scattered previous CPUs. The ADR 0025 addendum removed synchronous wakeups
from packing (`pack_skip_sync`) to repair the R9 rpc chain. But the light rpc
(E2) then lost most of the gain: from 1,071 to 1,104 µJ per request depending on the pass, against 970
for EEVDF.
EEVDF, for its part, applies `wake_affine` to synchronous wakeups: the wakee is moved closer to the
waker's LLC.

## Design

`--sync-affine` (`sync_affine_pick`, `scheduler/bpf/aegis.bpf.c`) acts on a
`SCX_WAKE_SYNC` wakeup issued by one of our tasks (the waker has `tw_store` storage), when the
waker is not already on `prev_cpu`:

1. **Load guard**: the rule applies only if fewer than `sync_affine_busy` CPUs are
   busy. This threshold is `nr_cpus / 4`, like packing (ADR 0025).
2. **Same LLC**: if `prev_cpu` is in the waker's LLC and free, it is taken.
3. **Otherwise**: `scx_bpf_select_cpu_dfl(p, me)`, kept only if it returns a free CPU in the waker's
   LLC.

If no step succeeds, the usual path resumes (packing, then local wakeup).
Counter: `AEGIS_CNT_SYNC_AFFINE`. The rule is active even when packing is active;
it takes precedence over it.

## Results

### Version without load guard (first A/B)

| measure | EEVDF | default | `--sync-affine` without guard |
|---|---|---|---|
| E2 energy/request (µJ) | 972 | 1,102 | **982** |
| E2 requests/s | 40,810 | 39,324 | 40,524 |
| R8 requests/s | 159,383 | 156,153 | 126,342 (−19%) |
| R9 requests/s | 82,689 | 80,338 | 67,108 (−16%) |

Campaigns `20261118T094257Z-phase32-energy` and `20261118T093105Z-phase09`.

Under load, client/server pairs pile up in a single LLC. The load guard is therefore
necessary.

### Version with guard (A/B `20261118T100746Z-phase09`, `20261118T101937Z-phase32-energy`)

3 rounds, rotated order, medians [min..max].

| measure | EEVDF | default | `--sync-affine` |
|---|---|---|---|
| E1 power (W) | 33.3 | 33.9 | 34.0 |
| E1 wakeup p99 (µs) | 17.5 | 8.21 | 8.31 |
| E2 power (W) | 39.4 | 43.1 | **40.3** |
| E2 energy/request (µJ) | 970 [968..975] | 1,104 [1,085..1,129] | **1,001** [983..1,010] |
| E2 requests/s | 40,795 | 39,092 | **40,457** |
| E2 rpc latency p99 (µs) | 152 | 159 | 153 |
| E2 IRQs (/s) | 12,699 | 24,701 | 17,904 |
| R1 interactive p99 (µs) | 3,850 | 153 | 165 |
| R5 hackbench (s) | 19.3 | 18.6 | 18.7 |
| R8 requests/s | 159,705 | 156,062 | 155,870 |
| R9 requests/s | 83,755 | 80,251 [80,228..80,370] | 79,731 [79,685..79,808] |
| R9 latency p99 (µs) | 201 | 218 | 223 |

- **E2 (light rpc)**: 77% of the energy gap with EEVDF is closed (1,104 → 1,001 µJ), and
  throughput rises by 3.5%. Remote wakeup IPIs drop (IRQs 24,701 → 17,904).
- **E1 (8 interactive threads, no synchronous wakeups)**: nothing changes, as expected.
- **R8**: unchanged (the guard cuts the rule under load).
- **R9**: −0.6% throughput and +5 µs on p99. It is small but reproducible: the ranges do not
  overlap. During the phases where the chain occupies less than a quarter of the CPUs, the rule
  still activates.
- Gate A (`--sync-affine`, 0/12/48 hogs): 0 failures (`20261118T104340Z`, `104421Z`, `104501Z`).

### Promotion campaign (`20261118T104557Z-phase06` with S6, `20261118T110225Z-phase09` R1–R9)

3 rounds, rotated order. Differences between `--sync-affine` and the default (medians [min..max]):

| measure | EEVDF | default | `--sync-affine` |
|---|---|---|---|
| R1 compilation (s) | 28.9 | 27.3 [27.2..27.5] | 27.8 [27.6..27.8] |
| R1 lost periods | 50 | 0 [0..0] | 15 [0..31] |
| R7 probe p99.9 (µs) | 2,800 | 105 [63..130] | 214 [101..243] |
| R7 encoding (s) | 15.8 | 13.4 | 12.5 |
| R9 requests/s | 83,682 | 80,364 [80,346..80,366] | 79,759 [79,639..79,813] |
| R9 latency p99 (µs) | 201 | 217 | 223 |
| S6 2 MiB walk (µs) | 32.8 | 42.1 [41.8..59.8] | 50.3 [45.5..57.3] |

Everything else (S1–S5, R2–R6, R8) is within noise between the two.

## Decision

**Not promoted, the option stays opt-in.** The only gain is light rpc energy (E2: −9%,
+3.5% throughput). Under load, the guard should cut the rule, but several small and
reproducible losses appear: R1 (+1.8% time, and lost periods that come back), R9
(−0.75%), the p99.9 of R7. The compilation and the rpc chain go through phases where fewer than a
quarter of the CPUs are busy: the rule then activates and piles the tasks into the
waker's LLC, just before the load rises again. Aegis's rule is to promote only a
change that regresses nowhere, and light rpc energy does not weigh enough here.

Recommended use: `--sync-affine` for a lightly loaded machine serving small requests
(light server, laptop on battery).

Leads not tried:
- guard with hysteresis (load averaged over a few ms rather than instantaneous);
- rule reserved for waker/wakee pairs already observed as repeatedly synchronous.

## Acceptance checklist

- [x] Design note, counter, opt-in option, tests (56/56).
- [x] Targeted A/B (R1, R5, R8, R9, E1, E2).
- [x] Gate A.
- [x] Full campaign (phase06 S6 + phase09 R1–R9): not promoted, stays opt-in.
