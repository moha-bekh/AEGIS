# Night of November 23–24, 2026: tuned EEVDF, and server / inference / game against the 7 scx schedulers

Commit of the scheduler: current default (p10 + ADR 0015–0027, 0029, 0030, 0032, 0035, 0036).
Host: Ryzen 9 3900X, Linux 7.3.5. Every value is the median of 3 rounds, order rotated; [min..max]
in the reports. Chain: `night.sh` (2026-11-23 20:42 → 2026-11-24 01:48), 0 failed steps.

| campaign | mode | configurations | report |
|---|---|---|---|
| `20261123T194238Z-phase06` | partial | eevdf, eevdf-batch, eevdf-nice, eevdf-tune, aegis | `report.md` |
| `20261123T200507Z-phase09` (R1–R9) | partial | same | `report.md` |
| `20261123T205236Z-server02` | switch-all | eevdf, aegis, 7 scx (scx 1.1.4, defaults) | `report.md` |
| `20261123T214502Z-inf03` | switch-all | same | `report.md` |
| `20261123T225035Z-gaming03` (`--short`) | switch-all | same | `report.md`, `ejections.txt` |

## 1. Hand-tuned EEVDF (four ways) against Aegis

| measure | EEVDF | SCHED_BATCH | nice 19 | eevdf-tune | Aegis |
|---|---:|---:|---:|---:|---:|
| probe p99.9, 2N hogs (µs) | 1,787 | 2,114 | 14.1 (range 9.8–1,243) | 660 | **12.6** |
| interactive p99, N hogs (µs) | 1,282 | 1,292 | 1,045 | 13.5 | **10.1** |
| R1 kernel build: interactive p99 (µs) | 4,089 | 4,180 | 1,781 | 1,137 | **41.4** |
| R7 busy desktop: interactive p99 (µs) | 4,262 | 4,446 | 2,992 | 1,358 | **43.7** |
| R5 hackbench (s) | 18.7 | 18.7 | 18.8 | 21.1 | **18.6** |
| R8 client/server (req/s) | 158,044 | **158,257** | 158,276 | 157,766 | 153,816 (−2.7%) |

- `SCHED_BATCH` on the hogs does nothing for latency on 7.3 (batch tasks still run full slices).
- `nice 19` helps the probe in most rounds but not reliably (one round at 1.2 ms) and barely helps
  real applications.
- `eevdf-tune` (TUNE-01) matches Aegis on the stable mix (13.5 vs 10.1 µs) but not where tasks
  are short-lived or change fast (build ×27, desktop ×31, hackbench +13% slower).

## 2. Server (SERVER-02, whole machine)

| scenario | measure | EEVDF | Aegis | best scx | worst scx |
|---|---|---:|---:|---|---|
| V1 closed loop, alone | req/s | **55,896** | 53,586 (−4.1%) | flash −4.3% | bpfland −51.7% |
| V2 TCP closed loop | req/s | 49,177 | 46,236 (−6.0%) | cosmos **+1.1%** | bpfland −53.7% |
| V4 80% load + N hogs | dropped | 60.0% | **6.9%** | cosmos 37.7% | p2dq 92.8% |
| V5 50% load + 2N hogs | within 1 ms SLO | 0.01% | **97.5%** | cosmos 7.6% | p2dq / rusty / rustland 0% |
| M1 two tenants 100/100 | within SLO | 0.01% | **97.6%** | rusty 13.2% (0–22.9) | rustland 0% |
| M2 tenants 100/400 | within SLO | 0.03% | **97.7%** | rusty 19.9% | flash / rustland ≈ 0% |
| V5 / M1 | batch throughput | **29,871 / 29,565** | −8.1% / −7.3% | p2dq +4.6% (but 0% SLO) | — |

Aegis is the only scheduler that keeps the latency tenant inside its SLO under contention; the
others leave 87–100% of requests late. It pays 4–6% of closed-loop throughput (the known sched_ext
cost, KERN-01) and 7–8% of the batch tenant's throughput.

## 3. LLM inference (INF-03, vLLM, whole machine)

| load | measure | EEVDF | Aegis | next best | worst |
|---|---|---:|---:|---|---|
| idle | TTFT p50 (ms) | 35.2 | 35.1 | all within ±3% | — |
| 48 hogs | TTFT p50 (ms) | 63.4 | **36.3** | rustland 40.4 | p2dq 89.2 |
| 96 hogs | TTFT p50 (ms) | 119 | **36.1** | rustland 40.4, cosmos 42 | p2dq 230, flash 160 |
| 96 hogs | TPOT p50 (ms) | 11.1 | **4.55** | cosmos 4.55, bpfland 4.56 | flash 19.9 |
| 96 hogs | ITL p99 (ms) | 64.7 | **17.4** | rustland 19.4 | flash 91 |

The hogs' throughput is the same everywhere (±4%). Aegis keeps the server at its unloaded level.

## 4. Game (GAMING-03 short, 0 A.D., whole machine)

| test | measure | EEVDF | Aegis | best | worst |
|---|---|---:|---:|---|---|
| G1 alone | replay (s) | **6.61** | 7.15 (+8%) | flash 6.49 | Aegis, lavd +8% |
| G1 alone | 1% low FPS | **74.2** | 71.8 | eevdf, cosmos 74 | bpfland 64.3 |
| G3 + 24 hogs | replay (s) | 13.4 | 10.5 | lavd **9.61** | p2dq 11.8 |
| G3 + 24 hogs | 1% low FPS | 32.7 | **59.8** | flash 60.2, rustland 59.8 | p2dq 28.3 |
| G4 + build | 1% low FPS | 31.0 | **52.6** | bpfland 49.7 | p2dq 25.0 |
| G6 + 48 hogs | replay (s) | 17.5 | 18.4 (+5%) | lavd 16.4 | Aegis |

- Under load, Aegis is in the leading group for frames (×1.7–1.8 the 1% low of EEVDF), with flash,
  rustland and bpfland. lavd has the fastest replays (simulation).
- Alone and with the heaviest background, Aegis's replay is 5–8% slower than EEVDF: the main loop
  waits behind the 20 ms batch slices more than under EEVDF's 3 ms. Recorded as a limitation.
- `scx_rusty` exited by itself once (round 2, "Expected nonzero load transfer", its own error); the
  other 8 configurations completed every run.

## What changes in the paper and the site
- Tuned EEVDF section (paper §5.1–5.2, site Results): four tuning variants instead of one.
- Server, inference and game get the 7 scx schedulers (paper §5.4–5.6, site heatmap domains).
- Limitations: the 5–8% replay cost alone / with heavy background.
