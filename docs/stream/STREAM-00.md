# STREAM-00 — one-PC streaming: game + live encoder (design note, plan)

> 2026-11-23. User: "ajouter un profil stream : les streamers utilisent 2 PC pour jouer, voir si
> on peut optimiser le process sur une machine". Status: **plan**, nothing measured.

## The problem
Streamers who encode in software (x264 for quality at low bitrate, SVT-AV1) often use a second PC:
on one machine, the game and the encoder fight for the CPU.
- Under EEVDF they share it fairly. The game loses frames at the worst moments, and the encoder,
  which has a hard per-frame deadline (16.7 ms at 60 fps), falls behind when the game peaks.
  OBS reports this as "skipped frames due to encoding lag".
- Under default Aegis, x264's worker threads look `cpu_bound` and are demoted behind everything
  latency-class: the game is smooth, but the stream drops frames. Not measured yet; expected from
  the classifier.

GPU encoding (NVENC, AMF, QSV) removes most of the conflict. The niche is software encoding: x264
or SVT-AV1 quality, older or encoder-less GPUs, or 1440p/4K streams where the GPU encoder costs FPS.

## What a `--stream` profile would do
Three tiers instead of two:
1. game and input path: latency class, as today (`--gpu-fg-gfx` for render threads);
2. **encoder: a reserved CPU share with a deadline**: it may not preempt the game's frame, but
   it gets its measured need back before the frame deadline (EEVDF-like bandwidth for one group,
   identified by process: obs, ffmpeg, the encoder threads of OBS);
3. everything else (browser, chat, downloads, compiles): background.
Mechanisms Aegis already has: `--roles` (per-process class), `--gpu-fg-gfx`, cgroup weights, the
batch lag of ADR 0032. New: a "reserved" class with a share and a per-period budget.

## Measurement (automatic, no OBS needed for the first step)
- Game: 0 A.D. visual test in a headless gamescope (GAMING-03 harness, frame times from
  `gameshim`), 144 fps cap.
- Encoder: `ffmpeg -re` capturing the game's output, or a synthetic 1080p60 source, encoding live
  with libx264 (`veryfast` and `medium`) and SVT-AV1; metrics: frames late against the 16.7 ms
  deadline, dropped/duplicated frames, encoding speed (≥ 1.0× needed).
- Background: browser-like load (synth-load mixed), optionally a kernel build.
- Configurations: eevdf, eevdf + nice for the encoder (what a streamer would try), aegis,
  aegis + `--roles` (encoder fg), scx-lavd (the gaming scheduler), then the `--stream` prototype.
- Win condition: game 1% low within 5% of "game alone", encoder ≤ 0.1% late frames, where EEVDF
  and default Aegis each fail one of the two.
- Second step: real OBS (obs-studio + obs-websocket stats: `outputSkippedFrames`,
  `renderMissedFrames`), recording to a file (same encoder load as streaming, no network).

## Steps
1. Reproducer (`benchmarks/scripts/stream00.sh`): game + live x264, eevdf / aegis / lavd.
   Confirms or refutes the problem on this machine.
2. If confirmed: ADR for the reserved class, `--stream` prototype, staged ladder.
3. Real OBS round; then a site section and, if it holds, the profile in the paper's discussion.

## Result of step 1 (2026-11-24, `benchmarks/results/20261124T021933Z-stream00`)
3 rounds, partial mode, eevdf / aegis / scx-lavd, 0 A.D. at 1080p (cap 144 FPS) + live libx264.

| scenario | game 1% low FPS (eevdf / aegis / lavd) | encoder late frames | encoder speed |
|---|---|---|---|
| S1 game alone | 74.5 / 73.6 / 69.8 | – | – |
| S2 + x264 veryfast 6 Mb/s | 68.0 / 67.7 / 66.6 | 0 / 0 / 0 % | 1.01× everywhere |
| S3 + x264 medium 6 Mb/s | 65.8 / 65.6 / 64.5 | 0 / 0 / 0 % | 1.01× everywhere |
| S4 S2 + N/2 hogs | 60.8 / 58.5 / 60.2 | 0 / 0 / 0 % | 1.01× everywhere |

**Verdict: the problem does not reproduce on this machine.** With 12 cores / 24 threads, a 1080p60
x264 encoder (even `medium`) never falls behind under any scheduler, and the game's frames are the
same within noise under all three (the encoder costs the game ~10% of its 1% low, equally). No
reserved class or `--stream` profile is justified by this measurement; step 2 is not started.
The case may still exist on smaller machines (8 threads, Steam Deck class) or with heavier presets
(x264 `slow`, 1440p): a candidate scenario for the R1 machines, not a v1 result. Reported in the
paper as a negative result.
