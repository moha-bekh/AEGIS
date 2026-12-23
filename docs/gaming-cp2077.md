# GAME-CP: Cyberpunk 2077 built-in benchmark on the main host (2026-11-21)

Status: **done**, 1 campaign, 3 rounds. Campaign `benchmarks/results/20261121T155620Z-cp2077`
(`benchmarks/scripts/cp2077-bench.sh`, report `cp2077-report.py`, protocol in `docs/manual-01.md`).

## Setup
- Ryzen 9 3900X (24 threads), RTX 2080 Ti, NVIDIA 620.73.04, kernel 7.3.5, niri desktop (Wayland,
  Steam through xwayland-satellite), Proton Experimental 11.0-20261112, game 2.5.
- The game's built-in benchmark (fixed camera path, ~64 s of frames): preset Ultra without ray tracing,
  DLSS Quality, 1920×1080, no VSync, no FPS cap. Shader workaround for the driver crash (manual-01.md).
- Whole machine under each scheduler (switch-all, operator present), order rotated every round.
  Configurations: EEVDF, Aegis default (commit a0e5a020), Aegis `--gpu-fg-gfx` (DECK-01).
  Loads: game alone; game beside 48 CPU hogs (stress-ng, 2 per CPU).
- 1% low = 1000 / p99 frame time from `frames.csv`; probe = 1 ms wakeup probe, median of its 20 s windows.

## Results (median of 3 rounds [min..max])
| load | config | avg FPS | 1% low | frame p99 | probe p99.9 | hogs bogo ops/s |
|---|---|---|---|---|---|---|
| alone | EEVDF | 70.3 [58.4..72.9] | 52.2 | 19.1 ms | 334 µs | – |
| alone | Aegis | 71.0 [57.4..71.5] | 50.4 | 19.9 ms | 72 µs | – |
| alone | Aegis --gpu-fg-gfx | 72.6 [71.1..74.7] | 53.5 | 18.7 ms | 72 µs | – |
| 48 hogs | EEVDF | **25.7** [25.4..27.8] | **4.4** | **228 ms** | 2,761 µs | 29,436 |
| 48 hogs | Aegis | **75.1** [72.9..75.6] | 45.3 [44.2..45.4] | 22.1 ms | 64 µs | 22,528 (−23%) |
| 48 hogs | Aegis --gpu-fg-gfx | **71.5** [71.1..74.3] | **52.4** [51.3..57.0] | **19.1 ms** | 74 µs | 20,407 (−31%) |

## Reading
- **Alone, the three are level** (within the 10% noise rule). Two runs (one EEVDF, one Aegis) sat at a
  flat 53 and 56 FPS for the first 40 s and then recovered, while every other alone run is 70–75 FPS: a
  plateau shared by both schedulers, most likely a GPU clock state (GPU clocks were not logged in this
  campaign; the script records them since). The wakeup probe's tail is ÷4.6 under Aegis (334 → 72 µs).
- **Beside 48 CPU hogs, EEVDF collapses**: 25.7 FPS, 1% low 4.4 FPS (frame p99 228 ms), and the
  benchmark's loading phase took 436 to 515 s of wall time instead of ~90 s. The game's threads get
  their fair share among 48 equal-weight hogs, i.e. far less than they need.
- **Aegis keeps the game at its unloaded level** under load: 75.1 FPS (×2.9), 1% low ×10, frame p99
  ÷10. `--gpu-fg-gfx` trades 5% of average FPS for smoother frames: 1% low 52.4 against 45.3 and frame
  p99 19.1 against 22.1 ms, with disjoint round ranges. It matched all 69 game threads (and the
  desktop: niri, Steam's web helper; 247–249 fg threads in all).
- **Cost**: the hogs do 23% (default) and 31% (`--gpu-fg-gfx`) less work than under EEVDF: the CPU
  time the game now gets.
- **Unlike the Steam Deck**, default Aegis does not lose here: on the Deck (4 cores, Witcher 3) the
  render threads were classified CPU-bound and default Aegis lost 23% of FPS under load; here, with
  24 threads, Cyberpunk's pipeline stays in the latency classes. `--gpu-fg-gfx` is the configuration
  that wins on both machines.

## Not measured
Ray tracing presets (GPU-bound, 46 FPS: the scheduler should matter less alone), a kernel build as
the load, scx_lavd, and a blind subjective round (MANUAL-01) with this game.

## Next (noted 2026-11-21, not started)
1. Same campaign with the RayTracingUltra preset (GPU-bound, 46 FPS alone), `--rounds 2`: does the
   gap under load hold when the GPU is the limit?
2. A kernel build as the load (`--loads none,build`), closer to real use than 48 pure CPU hogs.
3. Add `scx-lavd` (SteamOS's gaming scheduler) as a fourth configuration.
The script now logs GPU clocks per run (`<tag>.gpu.csv`) to explain plateaus such as the two flat
53–56 FPS alone runs of this campaign.
