# EXP-01 — Automatic "massive background work" label (`--auto-bg`)

> 2026-11-16. Follow-up to EXP-00 (ADR 0021, lightweight lead kept). User's consent: "go
> for My proposal" (« go pour Ma proposition »), then "implement everything that could improve the scheduler"
> (« implémente tout ce qui pourrait améliorer le scheduler »).
> Promotion decision: ADR 0022.

## 1. Design
`scheduler/userspace/src/autobg.rs`. At each statistics interval (1 s), the loader:
1. groups the system's threads by exact `comm` (read once per thread, reread every
   10 passes);
2. for the groups of at least `--auto-bg-min-tasks` threads (32) only, reads
   `/proc/PID/task/TID/schedstat` (CPU time, number of runs on a CPU);
3. labels `bg` a group that, over the interval, has ≥ 32 live threads, consumes
   ≥ `--auto-bg-min-cpus` CPUs (4.0) **and** whose mean burst per run is
   ≤ `--auto-bg-max-slice-us` (500 µs);
4. keeps the label for 3 intervals after the condition ends (no flapping);
5. publishes the labeled tids in the Phase 16 `role_map` (`Role::Bg`: class
   `cpu_bound`, never preempts, always preemptible), without ever overwriting a
   `--roles` rule.

`--auto-bg-shadow` computes the label without publishing it. `stats.json` → `auto_bg`: labeled
groups, history, scan duration.

Why the burst filter: a chatty pool (hackbench, 960 tasks that wake up in a
loop, bursts of a few tens of µs) is the target; a compute farm (threads of an
encoder, of Blender, bursts of several ms) is not: its own latency matters (frames
of the R7 desktop).

## 2. Measurements
Partial mode, 3 rounds, rotated order, 0 ejections, final state `disabled`.

**Gate A** with `--auto-bg`: 0 failures at 0, 12 and 48 hogs (`20261116T154808Z`, `154839Z`,
`154910Z`, then `20261116T164615Z` with the burst filter).

**Shadow** (`20261116T154940Z-quick`): labels `cc1`, `sched-messaging`, `stress-ng-cpu`.
Scan 3.6 ms on average, 38 ms at worst (under 960 tasks).

**Rule without burst filter** (`20261116T155149Z-phase09`, `20261116T162903Z-phase06`):
probe under hackbench at the oracle level (p50 16.9 → 7.5 µs, p99 1,496 → 22 µs), S1–S6
neutral, but `blender` and the encoder pool (`vf#0:0`) were labeled: R7 desktop
encoding 11.9 → 21.6 s, R7 probe p99.9 216 → 486 µs. Rejected.

**Rule with burst filter** (`20261116T164645Z-phase09`, R1 R2 R4 R5 R7): only
`sched-messaging` is labeled (19–20 intervals per round); scan ≤ 70 ms at worst.

| metric | EEVDF | default | `--auto-bg` |
|---|---|---|---|
| R5 hackbench (s) | 19.7 | 21.6 | 21.7 |
| R5 probe p50 / p99 / p99.9 (µs) | 9.8 / 3,111 / 9,051 | 17.0 / 1,454 / 10,693 | **7.4 / 22.6 / 35.3** |
| R1 compilation (s) / interactive p99 (µs) | 27.7 / 3,928 | 26.8 / 155 | 26.7 / 171 |
| R2 x264 (s) / probe p99.9 (µs) | 19.3 / 1,635 | 19.5 / 365 | 19.6 / 375 |
| R4 Blender (s) / probe p99.9 (µs) | 9.92 / 1,496 | 9.91 / 268 | 9.92 / 287 |
| R7 encoding (s) / interactive p99 (µs) | 16.5 / 3,910 | 10.8 / 201 | 7.6 / 184 |

Under hackbench, the probe goes below EEVDF on all quantiles (p99 ÷140 versus EEVDF);
elsewhere, nothing moves beyond noise. hackbench itself does not go faster (like
the EXP-00 oracle: its gap to EEVDF is not a classification problem).

## 3. Promotion (ADR 0022)
`--auto-bg` implied by `--profile p10`, removed by `--no-auto-bg`. Gate A of the new default:
0 failures at 0/12/48 hogs (`20261116T170539Z`, `170609Z`, `170640Z`). Campaign EEVDF / new
default / `--no-auto-bg`, 3 rounds, 0 ejections: `20261116T170711Z-phase06` (S1–S6),
`20261116T172229Z-phase09` (R1–R7), R8–R9: `20261116T174853Z-phase09`.

| metric | EEVDF | default (`auto-bg`) | `--no-auto-bg` |
|---|---|---|---|
| S1 probe p50 N / 2N (µs) | 4.78 / 5.06 | 5.60 / 5.71 | 5.49 / 5.63 |
| S1 probe p99.9 2N, S2–S6 | | ≈ `--no-auto-bg` | |
| R1 compilation (s) / interactive p99 (µs) | 27.4 / 3,846 | 26.7 / 159 | 27.4 / 150 |
| R3 xz (s) | 21.9 | 21.7 | 21.5 |
| R5 hackbench (s) | 19.6 | 21.7 | 21.5 |
| R5 probe p50 / p99 / p99.9 (µs) | 14.2 / 2,820 / 7,345 | **7.57 / 23.4 / 49.3** | 17.5 / 1,247 / 11,430 |
| R6 SQLite (tx/s) | 596 | 825 | 820 |
| R7 encoding (s) / interactive p99 (µs) | 16.2 / 3,942 | 11.5 / 198 | 7.97 / 185 |
| R8 / R9 req/s | 159,422 / 82,310 | 155,821 / 80,973 | 155,916 / 81,027 |
| R8 / R9 latency p99 (µs) | 259 / 219 | 261 / 214 | 261 / 213 |

R7 encoding is bimodal in both conditions (7.2 to 13.1 s depending on the round); the ranges
overlap. No other row stands out from the noise.
