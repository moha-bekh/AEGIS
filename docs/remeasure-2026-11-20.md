# Remeasurement on the current default, 2026-11-20 (evening)

Default binary: p10 + ADR 0015 to 0027, 0029, 0030, 0032 (commit `5cd8c382`). Since the 19 November
baseline (`docs/remeasure-2026-11-19.md`) three changes became the default (ADR 0029 sync-affine,
0030 preempt-mixed, 0032 batch-lag mode 37). Partial mode, 3 rounds unless noted, medians.
The switch-all ranking against the 7 scx schedulers is **not** part of this run (planned for the
night; the site keeps the 19 November ranking until then).

## Campaigns
| campaign | content |
|---|---|
| `20261120T214909Z-phase06` | S1–S6, EEVDF vs Aegis |
| `20261120T215922Z-phase09` | R1–R9 (with R8/R9), EEVDF vs Aegis |
| `20261120T221820Z-phase32-energy` | E0 idle, E1 8 interactive threads, E2 light rpc |
| `20261120T222538Z-phase10-omn-wide` | omniscient, S0/S1/S2/S6/R1/R7/R5, `--wide` sources (OMN-02) |
| `20261120T223822Z-server02` | V3/V4/V5/M1/M2, EEVDF, EEVDF + cgroups, Aegis, 2 rounds |

## Partial mode: Aegis vs EEVDF
| measure | EEVDF | Aegis | 19 Nov (EEVDF / Aegis) |
|---|---:|---:|---:|
| S1 probe p50, 24 hogs (µs) | 5.05 | 6.18 | 4.93 / 6.07 |
| S1 probe p99.9, 48 hogs (µs) | 2,646 | 15.2 | 2,592 / 12.4 |
| S2 interactive p99, 24 hogs (µs) | 1,293 | 9.74 | 1,388 / 9.77 |
| S3 bursts p99 (µs) | 1,390 | 9.96 | 1,758 / 10.6 |
| S5 disk reads/s | 32,094 | 39,896 | 32,151 / 39,960 |
| S6 warm cache p99 (µs) | 1,450 | 10.6 | 1,504 / 10.9 |
| R1 build (s) | 29.5 | 28.6 | 29.8 / 28.2 |
| R1 interactive p99 (µs) | 3,883 | 42.7 | 3,932 / 40.6 |
| R2 x264 (s) | 20.0 | 20.5 | 20.0 / 20.3 |
| R3 xz (s) | 22.7 | 22.3 | 22.4 / 22.3 |
| R4 Blender (s) | 10.8 | 10.9 | 10.9 / 10.9 |
| R5 hackbench (s) | 20.2 | 19.0 | 19.6 / 18.5 |
| R6 SQLite tx/s | 601 | 824 | 583 / 810 |
| R7 interactive p99 (µs) | 3,963 | 39.7 | 4,036 / 40.8 |
| R8 requests/s | 161,472 | 153,093 (−5.2%) | −5.4% |
| R9 requests/s | 82,700 | 78,646 (−4.9%) | −5.0% |

Same profile as on 19 November, within noise everywhere.

## Energy
| scenario | EEVDF | Aegis |
|---|---:|---:|
| E0 idle, package power | 20.9 W | 20.5 W |
| E1 8 interactive threads, power | 33.7 W | 33.9 W |
| E1 wakeup p99 | 19.8 µs | 10.4 µs |
| E2 light rpc, energy per request | 1,181 µJ | 1,247 µJ (+5.6%) |

Idle is level (ADR 0027 holds); light rpc energy +5.6% (+8.9% on 19 Nov, before ADR 0029).

## Server (SERVER-02, current default)
V4 (chain at 80% + 24 tasks): dropped 57% (EEVDF + cgroups) vs 8.3% (Aegis). V5 (chain at 50% + 48
tasks): p99 207 ms vs **3.88 ms** (16.4 ms on 20 Nov early morning, before ADR 0032). M2 (API tenant
beside batch tenant): p99 209 ms vs 8.07 ms (rounds 2.9 and 13.2 ms; 2.46 ms before). No contention
(V3): same throughput, p99 +12%, p99.9 +28%.

## omniscient, wide (OMN-02)
New sources per run: mem.cache_tlb, mem.cache_l1, cpu.branch_misses, cpu.cycles (both trees) and, over
the application window, power.energy, power.cstate, sched.irq, sched.interrupts, cpu.pressure,
power.freq (whole machine). Highlights: saturation probe p99 seen by omn 1,644 vs 11.8 µs (265 µs on
18 Nov); hogs wait longer under Aegis (mean 7.8 vs 2.9 ms; PSI some 97% vs 81%) while the busy
desktop waits less (PSI 12% vs 23%); the probe misses L1 and branches more (it migrates more); idle
power and interrupts equal. Not usable: package power of the R5 runs (read above the package
limit under tracing) and the A-tree "cycles per on-CPU ns" (tree CPU time not comparable).

## Switch-all ranking (run the same night)
`20261120T235251Z-phase06` (S1–S5) and `20261121T003316Z-phase09` (R1–R9), 9 schedulers, 3 rounds,
switch-all, scx v1.1.4 defaults. Score (geometric mean of 12 ratios to EEVDF, capped at ×10):

| scheduler | score | latency (6) | throughput (6) |
|---|---:|---:|---:|
| **Aegis** | **2.22** | 4.61 | 1.06 |
| flash | 1.06 | 1.56 | 0.72 |
| EEVDF | 1.00 | 1.00 | 1.00 |
| bpfland | 0.92 | 1.37 | 0.61 |
| cosmos | 0.85 | 1.12 | 0.64 |
| rustland | 0.64 | 0.53 | 0.76 |
| lavd | 0.44 | 0.38 | 0.50 |
| rusty | 0.41 | 0.38 | 0.44 |
| p2dq | 0.38 | 0.29 | 0.49 |

19 November: Aegis 2.20, flash 1.06. Raw values are in the site's `M` array (reference pages).
