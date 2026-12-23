# Gaming roadmap (GAMING-00 to GAMING-04)

> 2026-11-19. Requested by the user ("avant de commencer la compagne sur le server et le
> gaming"). Same method as Part IV (`docs/server-roadmap.md`): a refutable hypothesis and
> metrics fixed before each run, EEVDF and a gaming-oriented sched_ext scheduler as references,
> negative results kept.

## GAMING-00 — What can be measured here
- **Host**: Ryzen 9 3900X (24 threads, 4 CCX), GeForce RTX 2080 Ti (NVIDIA 615.78), a Wayland
  session (niri) on the physical display, reached remotely over Tailscale SSH.
- **Installed**: `vkcube`, `vulkaninfo`; no game, no frame-time logger (MangoHud), no
  `gamescope`, no GPU benchmark (`glmark2`, `vkmark`, Unigine).
- **Consequence**: the first campaign measures the CPU side of a game engine with a synthetic
  workload, without the GPU or the display. Real games need packages (user's decision) and
  either the user at the screen or a headless compositor.
- **What earlier phases already say**: Aegis' interactive latencies under load are 100× better
  than EEVDF (phase06/phase09); the media loops (`synth-load media`, Phase 16) stay within
  their deadlines; but a game frame is neither a short interactive burst nor a fixed periodic
  loop: the main and render threads compute several milliseconds per frame (cpu_bound-like
  duty cycles of 30–45%) and the job system wakes every worker each frame.

## GAMING-01 — Synthetic frame pipeline (prepared and run 2026-11-19)
- `synth-load game` (`workloads/src/game.rs`, 3 unit tests): paced main loop (144 FPS),
  game logic on the main thread (2 ms ±20%), 24 jobs of 250 µs (±50%) fanned out to 6 workers
  and joined, a render thread (3 ms ±20%) one frame behind, an input thread at 1 kHz, an audio
  callback (256 frames at 48 kHz, 0.5 ms). Reports average and 1%-low FPS, stutters (frames
  longer than 1.5 periods), frame time p50/p99/p99.9, input-to-present latency, fork-join wall
  time, audio misses.
- `benchmarks/scripts/gaming01.sh` / `gaming01-report.py`: G1 alone; G2/G3/G6 with N/2, N, 2N
  CPU hogs; G4 with a kernel build (-j N); G5 with a real-time 1080p60 x264 encode on 4 threads
  ("streaming while playing"). EEVDF, Aegis, `scx_lavd` (partial; built for gaming), 3 rounds.
- **Hypothesis H-G1**: Aegis keeps 1%-low FPS and stutters at least as good as EEVDF in every
  scenario and better under load. Refuted if any scenario is worse beyond the noise band.

## GAMING-02 — Classification of game threads (done: `--preempt-mixed`, ADR 0030)
- Hypothesis: the main and render threads, computing 2–3 ms per frame at 144 FPS, are
  classified as CPU-bound and compete with the hogs at batch priority, while the short job
  workers are favoured. Measure the classes (`--export-classes`), then test the existing
  levers (`--roles` with a render/audio role file, Phase 16/27) and a periodic-deadline signal
  (a task that blocks once per frame at a stable period is frame work, whatever its duty
  cycle).

## GAMING-03 — Real games (done: 0 A.D., [gaming-03.md](gaming-03.md))
- Result: best rendering under load; replay (simulation flat out) 19–28% slower than EEVDF
  under heavy load; `--batch-lag-preempt` halves the G6 gap but regresses hackbench: opt-in.
- Packages (`pacman`, user's decision): MangoHud (frame-time logs), `gamescope` (headless
  compositor: runs a game without the user's display), one or two games with a reproducible
  benchmark (e.g. SuperTuxKart's benchmark mode, 0 A.D. replays), possibly Steam/Proton titles
  with built-in benchmarks.
- Display: on the physical screen only with the user present (a game window appears); headless
  with `gamescope --headless` otherwise.

## GAMING-04 — Switch-all comparison
- Everything on sched_ext (a real game session is not one process tree): Aegis, `scx_lavd`,
  `scx_bpfland`, `scx_flash`, EEVDF; same scenarios plus the desktop campaigns.

## Gates
Same as Part IV: refutable hypothesis, ≥ 2 references (EEVDF, `scx_lavd`), noise band, no
regression on phase06/phase09; a gaming change is not promoted on synthetic frames alone.
