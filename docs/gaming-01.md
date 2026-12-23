# GAMING-01 / GAMING-02 — Frame pacing of a game engine's CPU side; `--preempt-mixed` (default, ADR 0030)

> 2026-11-19. Plan: `docs/gaming-roadmap.md`. Workload: `synth-load game` (no GPU, no
> display): 144 FPS cap, game logic 2 ms (±20%) on the main thread, 24 jobs of 250 µs (±50%)
> on 6 workers (fork-join), render thread 3 ms (±20%) one frame behind, input at 1 kHz, audio
> callback 256 frames at 48 kHz. Campaign `benchmarks/scripts/gaming01.sh`, report
> `gaming01-report.py`; partial mode, the game and its background in `SCHED_EXT`.

## GAMING-01 (`20261119T162518Z-gaming01`, 3 rounds of 15 s)
Hypothesis H-G1: Aegis is at least as good as EEVDF everywhere, better under load. **Refuted.**

| scenario | measure | EEVDF | Aegis | `scx_lavd` |
|---|---|---:|---:|---:|
| G1 alone | 1% low FPS, stutters | 118, 0% | 118, 0% | 117, 0% |
| G2 + 12 hogs | 1% low FPS, stutters | 118, 0% | 116, 0% | 116, 0% |
| G5 + x264 stream | 1% low FPS, stutters | 118, 0% | 119, 0% | 116, 0% |
| G3 + 24 hogs | 1% low FPS / stutters / frame p99 | 71 / 8.4% / 12.5 ms | 58 / 14.9% / 15.3 ms | 74 / 2.9% / 11.5 ms |
| G4 + kernel build | 1% low FPS / stutters / frame p99 | 59 / 11.3% / 15.0 ms | 38 / 21.7% / 23.7 ms | 79 / 2.6% / 11.4 ms |
| G6 + 48 hogs | average FPS / stutters / frame p99 | 117 / 25% / 17.8 ms | **53 / 81% / 47.7 ms** | 142 / 7.2% / 13.0 ms |

Aegis was best on the job system (fork-join p99 1.35 ms against 5–11 ms) and on audio (0–1
miss against up to 10 and 32), and worst on frames under load.

**Cause.** Classes during a G6-like run (`--export-classes`): the render thread, the six
workers and the audio thread are `interactive`; the 48 hogs `cpu_bound`; **the main thread is
`mixed`** (2 ms of logic, then blocked on its job system). A MIXED wakeup never preempts: it
waits in BATCH for a CPU, behind the hogs, at every wakeup of the frame's critical path.

## GAMING-02 — `--preempt-mixed`
A waking MIXED task whose CPU share (classifier `e_cpu`) is at most `--preempt-mixed-pm`
permille (default 500) may preempt a `cpu_bound` task, like a latency-class task (never a
MIXED or latency task). What these tasks can take from CPU-bound ones is bounded by their own
share. Counter `preempt_mixed`.

Screen `20261119T164553Z-gaming01` (3 rounds; `aegis-x` = `--preempt-mixed`, `aegis-y` = the
same with 300‰):

| scenario | measure | EEVDF | Aegis | **`--preempt-mixed`** | 300‰ | `scx_lavd` |
|---|---|---:|---:|---:|---:|---:|
| G3 | 1% low / stutters / frame p99 / input p99 | 74.5 / 9.1% / 12.5 / 15.3 | 57.4 / 16.9% / 15.8 / 20.3 | **83.2 / 0.37% / 8.43 / 7.98** | 59.2 / 15.2% | 75.8 / 2.4% / 11.1 / 13.2 |
| G4 | 1% low / stutters / frame p99 / input p99 | 61.3 / 11.1% / 14.9 / 19.6 | 34.5 / 22.6% / 24.2 / 35.4 | **66.5 / 0.74% / 8.72 / 9.47** | 35.9 / 21.6% | 71.2 / 2.8% / 11.8 / 13.7 |
| G6 | avg FPS / stutters / frame p99 / input p99 | 116 / 24.3% / 17.3 / 24.2 | 55.5 / 67.2% / 45.5 / 90.2 | **144 / 0.32% / 8.40 / 7.91** | 38.5 / 87.1% | 138 / 7.7% / 14.6 / 22.7 |
| G6 | hogs (bogo/s) | 29,979 | 30,574 | 29,588 | 30,733 | 29,665 |

(frame and input times in ms.) With the rule the game holds 144 FPS with under 1% stutters in
every loaded scenario, better than `scx_lavd` and EEVDF; 1%-low FPS is better than EEVDF but
below `scx_lavd` in G4 (66.5 against 71.2, overlapping ranges) and its p99.9 is higher in G4.
The hogs lose 1.3% against EEVDF. At 300‰ the rule does not fire for the main thread (its
share is between 300 and 500‰) and nothing changes.

Gate A with `--preempt-mixed`: 0 failures at 0, 12 and 48 hogs (`20261119T170046Z`,
`170117Z`, `170148Z`).

## Promotion (ADR 0030)
Campaign default against `--preempt-mixed`, 3 rounds (`20261119T170331Z-phase06`,
`20261119T171900Z-phase09`, `20261119T174722Z-gaming01`):
- phase06 S1–S6 and phase09 R1–R9: within noise of the default. Watched cases: hackbench (R5)
  19.2 s both; SQLite (R6) 812 against 814 tx/s, p99 5.49 against 5.31 ms (overlapping ranges);
  desktop mix (R7) interactive p99 40.5 against 41.7 µs. R2 probe p99 and R3 probe p99.9 higher,
  ranges overlapping.
- Gaming (stutters / frame p99 / 1%-low FPS):

| scenario | EEVDF | Aegis before | **`--preempt-mixed`** | `scx_lavd` |
|---|---:|---:|---:|---:|
| G3 + 24 hogs | 8.1% / 12.3 ms / 74 | 15.3% / 15.8 ms / 56 | **0.19% / 8.33 ms / 96** | 2.7% / 11.4 ms / 76 |
| G4 + kernel build | 10.6% / 14.8 ms / 61 | 23.0% / 24.0 ms / 33 | **0.60% / 8.89 ms / 86** | 2.1% / 11.2 ms / 74 |
| G6 + 48 hogs | 23.9% / 17.1 ms / 53 | 58.9% / 47.6 ms / 18 | **0.32% / 8.38 ms / 86** | 9.5% / 15.1 ms / 49 |

G6 hogs: 29,641 bogo/s against 30,611 (before) and 30,018 (EEVDF). G4 frame p99.9 16.3 ms
against `scx_lavd` 14.8 ms. `preempt_mixed` fired 6,358 times over round 1 (six scenarios). Promoted; new default
Gate A 0 failures (`20261119T181059Z`, `181129Z`, `181200Z`).

## Next
GAMING-03 (real games, needs packages and the user) and GAMING-04 (switch-all comparison).
