# Paper v1 R3: whole machine against the 7 sched_ext schedulers, on paper-v1-rc1

2026-11-24, tag `paper-v1-rc1` (`d18bf41a`, 10 ms slice), switch-all, 3 rounds, scx v1.1.4 defaults. Ranking by `benchmarks/scripts/ranking.py` (reproduces the site score of the 23 Nov campaign exactly: Aegis 2.23, flash 1.08).

## Ranking (phase06 S1–S5 + phase09 R1–R9)

Sources: `20261124T085244Z-phase06`, `20261124T093324Z-phase09`; ratio to eevdf, capped at ×10.

| scheduler | score | latency (6) | throughput (6) | rounds |
|---|---:|---:|---:|---:|
| aegis | 2.23 | 4.54 | 1.09 | 3 |
| scx-flash | 1.05 | 1.49 | 0.75 | 3 |
| eevdf | 1.00 | 1.00 | 1.00 | 3 |
| scx-bpfland | 0.95 | 1.42 | 0.63 | 3 |
| scx-cosmos | 0.85 | 1.10 | 0.66 | 3 |
| scx-rustland | 0.63 | 0.51 | 0.78 | 3 |
| scx-lavd | 0.41 | 0.32 | 0.52 | 3 |
| scx-rusty | 0.40 | 0.36 | 0.45 | 3 |
| scx-p2dq | 0.39 | 0.30 | 0.51 | 3 |

Medians (site M order):

| measure | aegis | scx-flash | eevdf | scx-bpfland | scx-cosmos | scx-rustland | scx-lavd | scx-rusty | scx-p2dq |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| Probe p50, N hogs | 5.681 | 488.7 | 4.981 | 462 | 491.5 | 502.3 | 705.2 | 788.7 | 907.9 |
| Probe p99.9, 2N hogs | 13.17 | 1025 | 1751 | 1026 | 1018 | 1511 | 1.373e+04 | 1962 | 3982 |
| Interactive p99 + N hogs | 9.559 | 987.2 | 1257 | 1002 | 1006 | 1223 | 4175 | 1.171e+04 | 1.701e+04 |
| Busy desktop: interactive p99 | 35.76 | 993.5 | 4459 | 1033 | 1600 | 2535 | 4006 | 6759 | 1.299e+04 |
| hackbench: probe p99.9 | 27.22 | 109.6 | 8875 | 1306 | 3041 | 1.869e+04 | 3.192e+04 | 2576 | 1.908e+04 |
| Client/server R8: p99.9 | 370.3 | 333.3 | 370.4 | 280.1 | 367 | 2194 | 403.7 | 2.109e+04 | 382.3 |
| Disk reads + N hogs | 4.001e+04 | 1.38e+04 | 3.239e+04 | 1.341e+04 | 1.217e+04 | 2.074e+04 | 3511 | 2744 | 2220 |
| Kernel compile | 28.5 | 33.16 | 29.09 | 33.89 | 30.32 | 28.41 | 29.09 | 29.89 | 30.32 |
| hackbench: duration | 18.95 | 23.09 | 18.88 | 31.09 | 40.43 | 21.05 | 20.26 | 37.9 | 20.79 |
| SQLite + N hogs | 701.6 | 293.9 | 480.5 | 291.1 | 288.8 | 318.1 | 154.7 | 124.1 | 113.8 |
| Client/server R8: throughput | 1.531e+05 | 1.521e+05 | 1.586e+05 | 1.342e+05 | 1.461e+05 | 1.432e+05 | 1.295e+05 | 1.376e+05 | 1.402e+05 |
| R9 rpc chain: throughput | 7.915e+04 | 7.878e+04 | 8.225e+04 | 4.624e+04 | 7.105e+04 | 5.423e+04 | 5.844e+04 | 6.626e+04 | 7.526e+04 |

## Server, inference, game

### Server (`20261124T110235Z-server02`, 3 rounds of 15 s, full tables in its `report.md`)

| scenario | measure | EEVDF | Aegis | best other scx |
|---|---|---:|---:|---:|
| V1 unloaded chain | req/s | 55,897 | 53,799 (−3.8%) | flash 53,516 |
| V4 chain 80% + 2N hogs | dropped (%) | 48.3 | **6.7** | bpfland 37.9 |
| V5 chain 50% + 2N hogs | within 1 ms SLO (%) | 0.01 | **97.7** | rusty 18.7 [0..31], cosmos 8.2 |
| V5 | end-to-end p99 (ms) | 210 | **1.29** | bpfland 203 |
| M1 mixed tenants | within 1 ms SLO (%) | 0.03 | **97.8** | rusty 12.6, flash 9.5 |

Unloaded (V1–V3) Aegis costs 4–6% of throughput and a few % of latency, like flash; under
saturation (V4, V5, M1) it is the only scheduler that keeps the chain inside its SLO.

### LLM inference (`20261124T115503Z-inf03`, vLLM Qwen2.5-0.5B, 10 req/s, 3 runs, medians)

| load | measure | EEVDF | Aegis | best other scx |
|---|---|---:|---:|---:|
| idle | TTFT p50 (ms) | 34.7 | 34.9 | flash 34.4 (all within 2%) |
| 48 hogs | TTFT p50 (ms) | 57.0 | **36.1** | rustland 39.8 |
| 48 hogs | ITL p99 (ms) | 32.7 | **16.6** | rustland 18.9 |
| 96 hogs | TTFT p50 (ms) | 131 | **36.2** | rustland 40.2, cosmos 42.3 |
| 96 hogs | TPOT p50 (ms) | 13.5 | 4.53 | bpfland 4.51 (tie) |
| 96 hogs | ITL p99 (ms) | 70.3 | **16.4** | cosmos/rustland 19.0–19.3 |

Idle: every scheduler within a few % of EEVDF (Aegis TTFT p99 +7%). Under 96 hogs Aegis keeps
the idle TTFT (36 ms); flash is worse than EEVDF (156 ms), p2dq near it (108 ms).

### Game (`20261124T130001Z-gaming03`, 0 A.D. 0.28, switch-all, 3 rounds, medians)

Replay = simulation turns of a 4-AI game (CPU-bound), visual = the rendered game for 45 s.
G1 alone, G3 + N hogs, G4 + kernel build -j N, G6 + 2N hogs.

| scenario | measure | EEVDF | Aegis | best other scx |
|---|---|---:|---:|---:|
| G1 alone | replay total (s) | 6.12 | 6.38 (+4%) | flash 6.08 |
| G1 alone | 1% low FPS | 72.3 | 69.3 (−4%) | p2dq 76.0 |
| G3 + N hogs | replay turn p99.9 (ms) | 113 | **48.3** | flash 43.1 |
| G3 + N hogs | 1% low FPS | 33.8 | **59.8** | cosmos/rustland 58.4–58.5 |
| G4 + kernel build | 1% low FPS | 33.0 | **52.4** | lavd 47.2, bpfland 47.1 |
| G4 + kernel build | frame time p99.9 (ms) | 37.8 | **21.6** | cosmos 24.2 |
| G6 + 2N hogs | 1% low FPS | 28.6 | **61.4** | rustland 59.2 |
| G6 + 2N hogs | stutters (% frames) | 23.5 | **6.50** | rustland 6.90 |
| G6 + 2N hogs | replay turn p99 (ms) | 26.0 | 41.2 (+59%) | rustland 13.9 |

Rendering under load is where Aegis leads: best 1% low FPS, stutters and frame-time tails in
G3, G4 and G6, with the background hogs' throughput unchanged (±0.2%). Two costs: alone (G1)
it is 4% slower than EEVDF and its replay p99.9 is +17%; and under 2N hogs (G6) the
simulation turns (a batch-like, CPU-bound thread) are slower than EEVDF (p99 +59%, total
+12%), where rustland, lavd and cosmos are faster. p2dq and rusty degrade rendering under load
(G6 p2dq frame p99.9 142 ms).

