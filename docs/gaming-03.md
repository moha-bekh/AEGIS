# GAMING-03 — A real game engine: 0 A.D. (pyrogenesis 0.28)

> 2026-11-19. Plan: `docs/gaming-roadmap.md`. Packages installed by the user (`0ad`,
> `gamescope`, `mangohud`; SuperTuxKart needs a full system upgrade, kernel included, and was
> left out). Campaign `benchmarks/scripts/gaming03.sh`, report `gaming03-report.py`, timing shim
> `benchmarks/tools/gameshim.c`. Partial mode: the game, gamescope and the background in
> `SCHED_EXT`. Nothing is shown on the physical display.

## Method
- **replay**: the first 6000 turns (20 game minutes) of a recorded game, 4 Petra AIs at "very
  hard", random map Mainland, 256 tiles, seed 7 (`benchmarks/data/0ad/mainland-4petra-6000.txt`),
  replayed as fast as possible. A replay re-runs the whole simulation and the AIs; it is
  deterministic (same final state hash every run). The engine's main thread runs the
  simulation and the AI scripts (SpiderMonkey) and fans pathfinding out to 23 "Task Mgr"
  worker threads every turn. Measures: total time, time of each turn, turns over 50 ms.
- **visual**: a live 4-AI game (same map and seeds, observer, game speed 2), rendered with
  OpenGL on the RTX 2080 Ti inside a headless gamescope (1920×1080), engine FPS cap 144;
  45 s, the first 15 s (loading) dropped. Measures as in GAMING-01: average and 1%-low FPS,
  stutters (frames over 1.5 periods of the cap), frame-time percentiles.
- Timestamps: `gameshim.so` (LD_PRELOAD) stamps every `SDL_GL_SwapWindow()` and every
  "Turn N" line inside the game's own threads. MangoHud was not usable: it crashes the GL
  engine and logs nothing with the Vulkan renderer under headless gamescope.
- Scenarios: G1 alone, G3 + 24 CPU hogs, G4 + kernel build -j24 (restarted in a loop), G6 + 48
  CPU hogs. EEVDF, Aegis (default, ADR 0030), Aegis `--no-preempt-mixed`, `scx_lavd`; 3 rounds.

## Results (`20261119T183935Z-gaming03`, medians)

Visual (1%-low FPS / stutters / frame time p99):

| scenario | EEVDF | Aegis | Aegis `--no-preempt-mixed` | `scx_lavd` |
|---|---:|---:|---:|---:|
| G1 alone | 72 / 4.7% / 12.5 ms | 74 / 3.9% / 12.2 ms | 71 / 3.9% / 12.0 ms | 73 / 4.3% / 12.3 ms |
| G3 + 24 hogs | 36 / 13.9% / 23.5 ms | **63 / 6.4% / 13.9 ms** | 63 / 6.4% / 14.0 ms | 51 / 11.0% / 17.1 ms |
| G4 + kernel build | 33 / 15.8% / 25.3 ms | **50 / 6.5% / 16.1 ms** | 51 / 6.6% / 16.7 ms | 45 / 9.5% / 19.1 ms |
| G6 + 48 hogs | 30 / 24.4% / 28.6 ms | **60 / 6.8% / 14.0 ms** | 61 / 6.7% / 14.3 ms | 32 / 28.9% / 26.2 ms |

Average FPS under load: Aegis 148–150, EEVDF 123–137, `scx_lavd` 111–135.

Replay (total time of 6000 turns / turn p99 / turns over 50 ms):

| scenario | EEVDF | Aegis | Aegis `--no-preempt-mixed` | `scx_lavd` |
|---|---:|---:|---:|---:|
| G1 alone | 33.0 s / 15.8 ms / 1 | 33.5 s / 16.1 ms / 1 | 33.2 s / 15.9 ms / 1 | 36.1 s / 17.0 ms / 1 |
| G3 + 24 hogs | 56.7 s / 27.9 ms / 3 | 68.7 s / 35.5 ms / 11 | 68.7 s / 39.0 ms / 14 | **48.5 s / 23.3 ms / 2** |
| G4 + kernel build | 77.4 s / 38.2 ms / 17 | 81.1 s / 42.0 ms / 23 | 81.2 s / 43.1 ms / 30 | **72.9 s / 33.8 ms / 10** |
| G6 + 48 hogs | 86.0 s / 45.0 ms / 28 | 112 s / 69.1 ms / 299 | 117 s / 75.5 ms / 370 | **55.9 s / 28.4 ms / 3** |

Hogs' throughput is the same everywhere (±0.3%).

**Reading.** Rendering a real game under load, Aegis is the best of the four: twice EEVDF's
1%-low FPS with 48 hogs, a third of its stutters, and ahead of `scx_lavd` in every loaded
scenario. `--preempt-mixed` plays no part here (the render path is already `interactive`).
But when the engine's simulation runs flat out (replay), Aegis is the slowest under load:
+21% (G3) and +30% (G6) against EEVDF, ten times more turns over 50 ms in G6, while
`scx_lavd` is 35% faster than EEVDF.

## Diagnosis of the replay gap
Classes during a G6 replay (`--export-classes`): the main thread is `cpu_bound` (17 s of CPU in
40 s), the 23 workers `interactive`. The main thread showed **213,774 involuntary context
switches in 40 s** (5,300/s) for 457 voluntary ones: the workers it wakes preempt it (victim
order ADR 0013 tries the waker's or the wakee's previous CPU first; ~190k preemptions per 30 s,
~88 µs each). Under 48 hogs the main thread gets 26–45% of a CPU on Aegis against 52% on EEVDF.
It also blocks ~45 times per second on its workers and, `cpu_bound`, then waits behind the
hogs' 20 ms BATCH slices.

## Options tried (opt-in, commit `406c7fda`)
- `--victim-not-waker`: a non-sync wakeup never picks the waker's CPU as its victim. The fan-out
  then runs in parallel, but the main thread blocks more often and waits ~11.7 ms in BATCH each
  time: G6 replay 148 s (worse). Dropped.
- `--batch-lag-preempt [--batch-lag-us 2000]`: EEVDF-like lag for `cpu_bound` tasks. A waking
  `cpu_bound` task whose vtime is more than the threshold behind a running `cpu_bound` task
  preempts it (wakeup side); at the tick, a CPU whose BATCH head is that far behind ends the
  current slice (tick side). A/B G6 replay: 110–116 s → 93 s, turns over 50 ms 300–370 → 67,
  hogs unchanged; thresholds 5 and 10 ms were weaker. Gate A: 0 failures (`20261119T212741Z`,
  `212812Z`, `212843Z`). The tick side fires ~3,700/s, also between hogs.
- `--slice-us 3000` (diagnostic only): G6 replay 96.8 s, which confirms the cause is the BATCH
  wait, not the classification.

## Screening of `--batch-lag-preempt` (3 rounds, aegis-x = `--batch-lag-preempt`)
phase06 `20261119T212954Z-phase06`, phase09 `20261119T214523Z-phase09`, GAMING-03
`20261119T221400Z-gaming03`. Medians; aegis = default.

| measure | EEVDF | aegis | aegis `--batch-lag-preempt` |
|---|---:|---:|---:|
| G6 replay total / turns > 50 ms | 85.6 s / 32 | 109 s / 377 | **99.8 s / 139** |
| G3 replay total / turns > 50 ms | 56.9 s / 3 | 67.7 s / 9 | 64.3 s / 14 |
| G4 replay total / turns > 50 ms | 76.4 s / 20 | 81.2 s / 30 | 86.1 s / 77 (worse) |
| G1 visual stutters / 1%-low | 3.6% / 75 | 4.1% / 74 | 5.9% / 70 (worse) |
| G3/G4/G6 visual 1%-low | 39 / 31 / 32 | 61 / 53 / 60 | 61 / 51 / 60 |
| R5 hackbench (s) | 19.7 | 18.6 [18.5..19.0] | **22.3 [21.8..22.4] (+20%)** |
| R8 / R9 requests/s | 162k / 82.8k | 153k / 78.6k | 154k / 78.9k |
| phase06 (all rows) | | | within noise of aegis |
| hogs' throughput | | | within ±0.3% |

**Decision: not promoted, stays opt-in.** It halves the G6 gap but costs 20% on hackbench
(disjoint ranges), makes the kernel-build replay worse and adds stutters to the unloaded
render. The tick side cannot tell a lagging game thread from hackbench's many short
`cpu_bound` senders or from the compiler jobs. A narrower rule (lag accrued only while waiting
after a wakeup, or only for tasks that fan out to interactive workers, the waits-for relation of
H-B1) is the next candidate.

## Conclusion
On a real game, Aegis gives the best rendering under load of the four configurations (1%-low
FPS ~2× EEVDF with 48 hogs, a third of its stutters). The simulation running flat out is slower
than EEVDF under heavy load (+19–28%); no option tried so far fixes it without a regression
elsewhere. In actual play the simulation runs at a fixed turn rate far below its maximum, so
this gap shows up as rarer long turns, not as frame drops.

## Fan-out gate (`--batch-lag-mode`, 2026-11-20)
The narrower rule named above. `--batch-lag-mode` bits: 1 = wakeup side, 2 = tick side,
4 = only for a **fan-out task**, one that woke at least 8 threads of its own process in the last
wg epoch (~134 ms; score +256 per same-process wakeup, halved per epoch, threshold 2048).
0 A.D.'s main thread qualifies (it wakes its 23 pathfinder workers every turn); hackbench
(processes, not threads), compiler jobs and CPU hogs never do. Default 3 = the ungated rule of
GAMING-03. Gate A `--batch-lag-preempt --batch-lag-mode=7`: 0 failures (`20261120T035927Z`,
`035958Z`, `040029Z`); no lag preemption at all among 48 hogs.

Screening (`20261120T040117Z-quick`, 3 rounds, Q1, Q3, Q4, Q8; B1 mode 3, B2 mode 7, B3 mode 5):

| metric | A (default) | B1 mode 3 | B2 mode 7 | B3 mode 5 |
|---|---:|---:|---:|---:|
| Q8 replay 2000 turns + 48 hogs (s) | 32.3 | 19.2 (−41%) | **20.1 (−38%)** | 20.1 (−38%) |
| Q8 turns > 50 ms | 92 | 9 | 15 | 18 |
| Q4 hackbench (s) | 6.49 | **7.93 (+22%)** | 6.38 | 6.55 |
| Q3 build probe p99.9 (µs) | 63.6 | 66.8 | 76.8 (?) | 80.6 (+27%) |
| lag preemptions / tick ends, round 1 | 0 | 1.27 M / 122k | 581 / 289 | 430 / 0 |

The gate keeps the whole game gain for 0.06% of the preemptions and removes the hackbench cost.

Confirmation, mode 7 (`20261120T041455Z-gaming03`, `--short`, 3 rounds, aegis against aegis-x):

| scenario | measure | aegis | aegis mode 7 |
|---|---|---:|---:|
| G6 + 48 hogs | replay (s) / turns > 50 ms | 23.7 [21.9..30.5] / 32 | **21.0 [18.9..21.8] / 13** |
| G3 + 24 hogs | replay (s) | 14.0 [12.6..14.3] | 13.2 [11.2..13.7] |
| G3 | visual 1%-low / frame p99 | 62.1 / 13.7 ms | **56.2 / 14.7 ms (worse)** |
| G4 + kernel build | replay (s) / turns > 50 ms | 19.2 [18.9..19.8] / 5 | **21.1 [20.9..21.3] / 16 (worse)** |
| G1, G4 visual, G6 visual | | | within noise |

Better on the replay under hogs, worse with a kernel build beside the game and on the G3
render. Stopped before phase06/09 (early stop on a clear regression).

Two follow-ups, `--short`, 3 rounds, G3, G4 and G6, aegis against aegis-x:
- mode 5, wakeup side only (`20261120T044340Z-gaming03`): G6 replay 29.1 [23.7..32.2] →
  **22.6 [19.1..22.8] s**, turns > 50 ms 60 → 15; G6 1%-low 61 → 64; G3 replay 14.4 → 12.3 s,
  G3 render within noise (the mode-7 G3 render drop does not repeat); **G4 replay 19.0 → 21.5 s
  (3/3 rounds), turns > 50 ms 5 → 16**. The G4 cost is on the wakeup side.
- mode 13 (bit 3: wakeup-side victim on prev_cpu's LLC only, since the victim scan starts at
  CPU 0; `20261120T051150Z-gaming03`): G6 gain lost (21.7 → 21.1 s, turns 26 → 28), G4 still
  21.5 s, G3 replay worse (13.7 → 16.2 s). The cross-LLC move is what helps under hogs, and not
  what costs with the kernel build.

**Decision: not in the default, opt-in game setting** `--batch-lag-preempt --batch-lag-mode 5`
(or 7): under CPU hogs it brings the replay within ~20% of EEVDF (Q8 32.3 → 20.1 s against
17.8) with no hackbench cost, but with a kernel build beside the game the replay is 11–13%
slower in every round. Open: why preempting a compiler job slows the game (the job it preempts
may be one the game's workers then wait behind); phase06/09 were not run for it.

## G4 diagnosis: the lag-preemption victim kept its CPU (2026-11-20)
Reproducer (G4 replay `--short` + kernel build, one run per configuration, rotated; per-thread
`/proc/PID/task/*/schedstat` sampled during the replay, classifier trace `--trace`; scratch
script, not a campaign):

| configuration | replay (s) | main thread run / run-queue wait (s) | main waits 16–32 ms | lag preemptions |
|---|---:|---:|---:|---:|
| default | 19.1–19.4 (×5) | 18.8 / 4.8 | 26–35 | 0 |
| mode 4 (fan-out counted, no preemption) | 19.7, 18.9 | — | — | 0 |
| mode 5 | 21.4–21.7 (×6) | 18.2 / 7.3–7.7 | 204–213 | 307–386 |
| mode 21 (5 + bit 4: wakee not behind its BATCH head) | 21.5, 21.6 | — | — | 323 |
| **mode 37 (5 + bit 5)** | **16.9, 17.1** | 18.8 / **2.4** | **10** | 442 |

- The cost comes from the ~350 preemptions themselves (mode 4 is the default's time), ~6 ms
  each: the main thread's run-queue wait grows by 2.8 s, in about 190 extra waits of one BATCH
  slice (16–32 ms). Light turns get faster (median 7.8 → 7.5 ms), heavy turns slower (p90
  17 → 25 ms).
- Not a queue jump: with bit 4 the wakee is never behind the head of its BATCH queue and the
  cost is unchanged.
- Cause: `--victim-local` (P10 default, ADR 0013). The compiler job preempted by the main thread
  is marked as the CPU's victim and re-inserted into that CPU's **local DSQ with a fresh 20 ms
  slice**. When one of the game's workers then preempts the main thread (it is `cpu_bound`, the
  usual victim of its own interactive workers), the main thread is re-inserted as a victim
  behind the compiler job and waits for its whole slice.
- Fix, bit 5 of `--batch-lag-mode` (value 32): a victim of a lag preemption goes back to the
  vtime order instead of the local DSQ (`cpu_ctx.lag_res`, set by `lag_claim()`, read in
  `stopping()`). The main thread's wait falls below the default's (2.4 against 4.8 s) and the G4
  replay is **12% faster than the default** instead of 12% slower. Gate A with mode 37: 0
  failures at 0, 12, 48 hogs (`20261120T091657Z`, `091728Z`, `091759Z`).

Quick screening, 3 rounds (`20261120T092046Z-quick`, A = default; B1 mode 37, B2 mode 39 = 37 +
tick side, B3 mode 5): Q8 replay + 48 hogs 24.0 → **18.2 s with mode 37 (−22/−24/−28%)**, at
EEVDF's 17.8 s (mode 5: 21.0 s); mode 37 otherwise within noise except Q4 hackbench 6.45 → 6.95
s (+9/+4/+8%, below the ±10% bar in every round: to watch). Mode 39 multiplies the Q4 probe p99 by
9 (tick side): dropped.

Level 2/3 and promotion: GAMING-03 `--short`, 3 rounds (`20261120T094422Z-gaming03`): G3 replay
13.8 → 9.6 s, G4 19.7 → 17.5 s, G6 24.5 → 18.3 s, render 1%-low G3 58 → 65 and G6 55 → 61, G4
render ≈. phase06/phase09/G1, 3 rounds with EEVDF: within noise except R3 probe p99.9 29 → 124 µs
(EEVDF 93). **Default since ADR 0032** (`--no-batch-lag-preempt` to disable).

EEVDF reference for the `--short` replays (`20261120T113433Z-gaming03`, 3 rounds, separate campaign): G3 11.6, G4 16.9, G6 17.3 s; render 1%-low G3 39, G4 32, G6 30. With ADR 0032 Aegis is ahead on G3 (9.6 s) and 3–6% behind on G4/G6 (17.5, 18.3 s), from 15–40% behind before.
