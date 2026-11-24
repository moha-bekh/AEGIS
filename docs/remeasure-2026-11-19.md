# Full remeasurement, 2026-11-19 (new baseline after BIOS Auto)

On 2026-11-18 at 23:16 the host's BIOS overclocking was set back to **Auto** (boost up to
4.67 GHz, frequency no longer pinned near 4.2 GHz; `docs/phase-38.md` §5). Absolute numbers
from before and after that date must not be mixed. This remeasurement is the new baseline for
the README and the presentation pages. Binary default: p10 + ADR 0015 to 0026, commit `7517ab9`
plus the Phase 40 code (off by default).

## 1. Partial mode: default Aegis against EEVDF

3 rounds, scheduler order rotated, medians: `20261119T021959Z-phase06` (S1 to S6),
`20261119T023528Z-phase09` (R1 to R9).

| measurement | EEVDF | Aegis | before the BIOS change (EEVDF / Aegis) |
|---|---:|---:|---:|
| S1 probe p50, 24 hogs (µs) | 4.93 | 6.07 | 4.9 / 6.0 |
| S1 probe p99.9, 48 hogs (µs) | 2,592 | 12.4 | 2,593 / 14.9 |
| S2 interactive p99, 24 hogs (µs) | 1,388 | 9.77 | 1,320 / 9.67 |
| S3 bursts p99 (µs) | 1,758 | 10.6 | 1,632 / 9.79 |
| S5 disk reads/s | 32,151 | 39,960 | 32,295 / 39,959 |
| S6 warm cache p99 (µs) | 1,504 | 10.9 | 1,476 / 10.3 |
| R1 build (s) | 29.8 | 28.2 | 29.8 / 28.7 |
| R1 interactive p99 (µs) | 3,932 | 40.6 | 3,821 / 41.1 |
| R2 x264 (s) | 20.0 | 20.3 | 20.0 / 20.4 |
| R3 xz (s) | 22.4 | 22.3 | 22.7 / 22.6 |
| R4 Blender (s) | 10.9 | 10.9 | 10.9 / 11.0 |
| R5 hackbench (s) | 19.6 | 18.5 | 19.5 / 18.7 |
| R6 SQLite tx/s | 583 | 810 | 580 / 800 |
| R7 interactive p99 (µs) | 4,036 | 40.8 | 4,135 / 43.9 |
| R8 requests/s | 162,795 | 154,035 (−5.4%) | 161,706 / 153,971 (−4.8%) |
| R9 requests/s | 83,325 | 79,136 (−5.0%) | 82,972 / 78,768 (−5.1%) |

("Before" = the Phase 39 campaign `20261118T235927Z-phase06` / `20261119T001456Z-phase09`,
which already ran after the reboot: the two agree within noise.) The client/server gap is now
about 5%, against 2 to 4% in the November 18 campaigns run with the old BIOS setting.

## 2. Energy (Phase 32 scenarios, `20261119T031544Z-phase32-energy`)

| scenario | EEVDF | Aegis | difference |
|---|---:|---:|---:|
| E0 idle, package power | 16.7 W | 19.4 W | +2.8 W (+16.5%) |
| E1 8 interactive threads, power | 32.7 W | 33.0 W | +0.8% |
| E2 light rpc, energy per request | 1,192 µJ | 1,298 µJ | +8.9% |
| E2 requests/s | 40,190 | 39,221 | −2.4% |

The E0 overhead is new information: E0 was not part of the earlier energy campaigns. With
Aegis loaded and nothing to schedule in partial mode, the package draws 2.8 W more (more IRQs,
hrtimers and idle entries per second, a higher Busy%). It is a lead for a later phase.

## 3. Switch-all ranking (12 measures, 9 schedulers)

`20261119T032312Z-phase06`, `20261119T040349Z-phase09` and `20261119T052236Z-phase09`
(R8/R9: the first phase09 run omitted them, `--only` was missing), 3 rounds each, switch-all
mode, default scx settings (scx v1.1.4). Score: geometric mean of the ratios to EEVDF, each
capped at ×10 (same formula as the presentation page).

| scheduler | score | latency (6) | throughput (6) |
|---|---:|---:|---:|
| **Aegis** | **2.20** | 4.54 | 1.07 |
| flash | 1.06 | 1.56 | 0.72 |
| EEVDF | 1.00 | 1.00 | 1.00 |
| bpfland | 0.94 | 1.44 | 0.62 |
| cosmos | 0.84 | 1.10 | 0.64 |
| rustland | 0.64 | 0.54 | 0.77 |
| lavd | 0.42 | 0.35 | 0.51 |
| rusty | 0.40 | 0.36 | 0.44 |
| p2dq | 0.38 | 0.30 | 0.49 |

Raw values per measure (EEVDF, Aegis, lavd, bpfland, cosmos, flash, p2dq, rusty, rustland):

| measure | values |
|---|---|
| probe p50, 24 hogs (µs) | 4.96, 5.41, 749, 482, 489, 500, 906, 808, 510 |
| probe p99.9, 48 hogs (µs) | 2,317, 12.9, 10,775, 1,027, 1,021, 1,022, 3,976, 1,975, 1,032 |
| interactive p99, 24 hogs (µs) | 1,298, 8.99, 4,306, 1,014, 996, 989, 16,790, 12,798, 1,261 |
| desktop interactive p99 (µs) | 4,034, 35.8, 3,948, 1,038, 1,599, 997, 12,138, 6,645, 2,518 |
| hackbench probe p99.9 (µs) | 7,584, 22.0, 21,831, 1,248, 3,164, 90.7, 18,244, 2,597, 18,860 |
| R8 latency p99.9 (µs) | 352, 368, 411, 273, 365, 292, 362, 21,094, 2,195 |
| disk reads/s, 24 hogs | 32,278, 40,245, 3,540, 13,754, 12,655, 14,091, 2,310, 3,099, 20,660 |
| kernel compile (s) | 29.9, 28.3, 28.8, 34.5, 31.9, 35.5, 30.4, 30.8, 28.0 |
| hackbench (s) | 19.7, 19.0, 20.3, 31.6, 40.8, 23.0, 21.3, 38.0, 20.9 |
| SQLite tx/s, 24 hogs | 573, 681, 150, 288, 290, 293, 108, 125, 321 |
| R8 requests/s | 163,127, 154,200, 128,119, 135,817, 144,578, 152,724, 141,797, 138,497, 144,158 |
| R9 requests/s | 82,902, 79,192, 61,584, 47,482, 71,530, 78,975, 74,795, 66,312, 53,652 |

Phase 20 (2026-11-15, old BIOS setting, Aegis of that date) gave Aegis 2.05 and flash 1.09.
Today's default is first again, by a wider margin, mostly through latency: on SQLite under 24
hogs in switch-all mode it now beats EEVDF (681 against 573 tx/s), where Phase 20 had it behind
(506 against 612).

## 4. Phase 39/40 campaigns run in the same session

Gate A with `--cache-spread` (`20261119T021816Z…`, 0 failures) and the cache reproducer
`20261119T030400Z-phase39-cache`: see `docs/phase-40.md`.
