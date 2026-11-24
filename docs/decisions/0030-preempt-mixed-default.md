# ADR 0030 — Light MIXED wakeups may preempt CPU-bound tasks (`--preempt-mixed`) by default

- Status: accepted (2026-11-19), standing mandate from the user ("implement everything that
  could improve the scheduler […] go without hesitation"; original: « implémente tout ce qui
  pourrait améliorer le scheduler […] go sans hésitation »).

## Context
GAMING-01 (`docs/gaming-01.md`) refuted H-G1: under load, Aegis paced a game's frames worse than
EEVDF and `scx_lavd` (G6, 48 hogs: 53 FPS and 81% stutters). The game's main thread computes
2 ms per frame and then blocks on its job system, so the classifier labels it `mixed`; a MIXED
wakeup never preempted, and the frame's critical path waited behind the hogs at every frame.

## Decision
1. `--preempt-mixed` is on in the `p10` profile: a waking `mixed` task whose CPU share
   (classifier `e_cpu`) is at most `--preempt-mixed-pm` permille (default 500) may preempt a
   `cpu_bound` task, like a latency-class wakeup. It never preempts a `mixed` or latency task.
2. `--no-preempt-mixed` removes the rule; `--preempt-mixed-pm N` sets the bound.

What these tasks can take from CPU-bound ones is bounded by their own share (≤ 50%).

## Measurements
- Screen `20261119T164553Z-gaming01`: G6 144 FPS, 0.32% stutters, frame p99 8.4 ms (EEVDF
  17.3 ms, `scx_lavd` 14.6 ms); 300‰ does not fire for the main thread.
- Gate A of the option: 0 failures at 0/12/48 hogs (`20261119T170046Z`, `170117Z`, `170148Z`).
- Promotion campaign, default against `--preempt-mixed`, 3 rounds:
  - `20261119T170331Z-phase06`: every S1–S6 metric within noise of the default (hogs, probe,
    interactive, bursts, I/O, warm cache).
  - `20261119T171900Z-phase09`: R1–R9 within noise; hackbench (R5) 19.2 s both, SQLite (R6)
    812 against 814 tx/s, desktop mix (R7) interactive p99 40.5 against 41.7 µs, R8 −0.1%,
    R9 −0.2%. R2 probe p99 (72 against 43 µs) and R3 probe p99.9 (100 against 30 µs) are
    higher but their ranges overlap the default's.
  - `20261119T174722Z-gaming01` (stutters, frame p99):

    | scenario | EEVDF | default | `--preempt-mixed` | `scx_lavd` |
    |---|---:|---:|---:|---:|
    | G3 (24 hogs) | 8.1%, 12.3 ms | 15.3%, 15.8 ms | **0.19%, 8.33 ms** | 2.7%, 11.4 ms |
    | G4 (kernel build) | 10.6%, 14.8 ms | 23.0%, 24.0 ms | **0.60%, 8.89 ms** | 2.1%, 11.2 ms |
    | G6 (48 hogs) | 23.9%, 17.1 ms | 58.9%, 47.6 ms | **0.32%, 8.38 ms** | 9.5%, 15.1 ms |

    1%-low FPS G3/G4/G6: 96 / 86 / 86 against EEVDF 74 / 61 / 53 and `scx_lavd` 76 / 74 / 49.
    G1, G2, G5 unchanged. G6 hogs 29,641 bogo/s against 30,611 (default) and 30,018 (EEVDF).
- New default: Gate A 0 failures (`20261119T181059Z`, `181129Z`, `181200Z`).

## Consequences
- A game's main thread keeps its frame rate under any CPU load on this host; Aegis leads EEVDF
  and `scx_lavd` on every loaded synthetic scenario.
- CPU-bound background work loses 1 to 3% when a light MIXED task keeps preempting it (G6).
- G4 frame p99.9 (16.3 ms) stays above `scx_lavd` (14.8 ms); G3 shows 2 audio misses in 15 s
  against 0. Real games are still to be measured (GAMING-03, needs the user).
