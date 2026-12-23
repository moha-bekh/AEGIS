# Scaling matrix: smaller machines emulated on the 3900X (2026-11-24)

`benchmarks/scripts/confine.sh CORES MEM -- …`: cpuset of CORES physical cores (both SMT threads) and a
memory cgroup limit, partial mode, 3 rounds, eevdf / aegis / scx-lavd. Commit `f6158457` (paper-v1-rc1
code). Per config: STREAM-00 (game + live x264, `stream00`) then phase06. N = CPUs of the cpuset.
Medians (EEVDF / Aegis / lavd); S4 = game + live x264 veryfast + N/2 hogs.

| config | probe p99.9, 2N hogs (µs) | interactive p99 + N hogs (µs) | hogs S2 (bogo/s) | S4 game 1% low (FPS) | S4 stutters (%) | S4 encoder lag at end (s) |
|---|---|---|---|---|---|---|
| 4 cores, 8 GB | 2 803 / 9.92 / 540 744 | 2 562 / 10.3 / 535 056 | 10 817 / 10 800 / 10 926 | 39.1 / 62.0 / 21.0 | 27.8 / 6.15 / 33.8 | −0.17 / −0.15 / −1.97 |
| 6 cores, 8 GB | 1 987 / 10.8 / 507 584 | 1 367 / 10.5 / 519 434 | 16 054 / 16 044 / 16 226 | 47.0 / 66.7 / 54.5 | 13.9 / 5.43 / 13.7 | −0.23 / −0.20 / −0.23 |
| 8 cores, 8 GB | 2 153 / 11.0 / 465 261 | 1 984 / 10.3 / 524 575 | 20 623 / 21 107 / 21 343 | 56.6 / 63.7 / 57.9 | 9.73 / 6.11 / 10.1 | −0.27 / −0.25 / −0.27 |
| 12 cores, 8 GB | 2 433 / 14.8 / 5 757 | 1 193 / 9.78 / 4 268 | 31 122 / 31 175 / 31 109 | 54.9 / 65.1 / 63.8 | 6.60 / 5.98 / 5.70 | −0.27 / −0.25 / −0.27 |
| 4 cores, 32 GB | 2 804 / 9.94 / 443 142 | 2 497 / 10.5 / 367 266 | 10 785 / 10 759 / 11 074 | 40.7 / 64.8 / 23.6 | 27.9 / 5.87 / 35.6 | −0.18 / −0.15 / −1.57 |
| 6 cores, 32 GB | 1 694 / 11.4 / 435 868 | 1 499 / 10.5 / 563 433 | 16 056 / 16 011 / 16 267 | 55.3 / 62.2 / 53.1 | 13.7 / 6.00 / 14.6 | −0.23 / −0.20 / −0.23 |
| 8 cores, 32 GB | 1 733 / 11.0 / 499 754 | 2 092 / 10.6 / 500 013 | 21 180 / 21 119 / 21 450 | 56.3 / 66.2 / 58.6 | 8.60 / 5.46 / 9.51 | −0.27 / −0.25 / −0.27 |

Sources (stream00, phase06): 4c8G `20261124T154741Z`, `163555Z`; 6c8G `164937Z`, `173749Z`; 8c8G
`175132Z`, `183944Z`; 12c8G `215911Z`, `224723Z`; 4c32G `185327Z`, `194140Z`; 6c32G `195522Z`, `204334Z`;
8c32G `205716Z`, `214529Z`. 14 steps, rc=0 each, sched_ext disabled at the end.

## Reading

- **Aegis holds at every size**: probe p99.9 10–15 µs and interactive p99 ~10 µs from 4 to 12 cores,
  against 1.2–2.8 ms under EEVDF; hog throughput within ±2% of EEVDF everywhere.
- **The smaller the machine, the larger the streaming gain**: with 4 cores the game's 1% low goes
  39 → 62–65 FPS and stutters 28% → 6%; at 12 cores the gap is small (55 → 65, 6.6% → 6.0%). The
  encoder never falls behind under any scheduler except lavd on 4 cores.
- **Memory (8 vs 32 GB) changes nothing measurable** here: none of these workloads is memory-bound.
- **lavd under a cpuset is not lavd**: confined to 4–8 cores it shows 0.4–0.5 s latencies, at 12 cores
  (the whole CPU set) its usual 4–6 ms. The confinement, not the machine size, is the likely cause
  (lavd sizes its domains from all online CPUs). Not a valid small-machine result for lavd; not
  quoted. A real small machine (R1) is the test for it.
- **Limits**: same CPU (Zen 2, same caches and frequency), only the core count and the memory limit
  change; cache per core and memory bandwidth are those of the 3900X. Partial mode.
