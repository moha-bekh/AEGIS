# Paper v1: R4 (scx modes) and R5 (sensitivity), results

## R4: the scx schedulers in their loader's documented modes (2026-11-24)
Whole machine, 3 rounds. `20261124T030745Z-phase06`, `20261124T033934Z-phase09`. Modes from
sched-ext/scx-loader `get_default_scx_flags_for_mode`: lavd gaming/lowlatency `--performance
--pinned-slice-us 500` (identical flags, run once as `@gaming`), bpfland gaming `-m all`, lowlatency
`-m performance -w`.

| measure | EEVDF | Aegis | lavd | lavd @gaming | bpfland | bpfland @gaming | bpfland @lowlatency |
|---|---:|---:|---:|---:|---:|---:|---:|
| probe p99.9, 2N hogs (µs) | 2,624 | **15.5** | 9,670 | 9,906 | 1,025 | 1,026 | 1,026 |
| interactive p99, N hogs (µs) | 1,323 | **9.75** | 4,097 | 4,129 | 1,004 | 1,006 | 1,005 |
| R1 build: interactive p99 (µs) | 4,241 | **38.4** | 10,650 | 9,562 | 1,002 | 997 | 1,002 |
| R5 hackbench (s) | **18.9** | 19.0 | 20.3 | 20.4 | 31.8 | 31.4 | 32.1 |
| R6 SQLite + hogs (tx/s) | 468 | **692** | 157 | 172 | 290 | 290 | 287 |
| R8 client/server (req/s) | **159,035** | 152,956 | 128,783 | 128,807 | 135,067 | 133,960 | 153,739 |
| R9 rpc chain (req/s) | **82,254** | 79,104 | 57,770 | 58,187 | 47,236 | 46,842 | 76,874 |

The documented modes leave latency where the defaults are (lavd ≈ 4–10 ms, bpfland ≈ 1 ms at p99;
Aegis 10–40 µs). bpfland's low-latency mode recovers client/server throughput (R8 −15% → −3%, R9
−43% → −7%), not latency. The "badly configured baselines" objection does not change the ranking.

## R5: sensitivity, ±50% on the main thresholds (2026-11-24)
`quick.sh`, 3 paired rounds per campaign, A = default. `20261124T005600Z-quick` (window 50/150 ms,
slice 10/30 ms, LAT timer 125/375 µs, churn 75‰) and `20261124T013746Z-quick` (churn 225‰, lat cap
400/1000‰, lat-cap gate 125/375‰, batch lag 1/3 ms). No ejection.

- Throughput (hogs, build, hackbench, two client/server, service chain, game replay): every variant
  within ±1–2% of the default.
- Window 150 ms is the one clear failure (probe p99.9 at 2N +83%, probe during a build ×4: short
  tasks are classified too late); 50 ms is neutral.
- LAT timer, lat cap, lat-cap gate, batch lag: within noise; the default gives the best probe tail
  during a build in the second campaign (55 µs vs 59–103 µs, ~8 samples, indicative).
- Slice 10 ms: interactive p99 −14%, game slow turns 52 → 9 (first campaign); slice 30 ms worse
  (71 slow turns, hackbench probe +28%). Being checked at level 3 (chain 3: phase06, phase09,
  GAMING-03, SERVER-02) before freezing `paper-v1`.

Conclusion for the paper: the default sits on a plateau; one parameter (window) has a cliff above
its value, one (slice) may have a better value below it.
