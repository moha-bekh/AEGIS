# MANUAL-01 — guided campaign with the operator at the machine

> 2026-11-20. Status: **ready, not run** (waiting for the operator). Script:
> `benchmarks/scripts/manual01.sh`, report: `benchmarks/scripts/manual01-report.py`.

## Goal
Every Aegis campaign so far used synthetic or scripted workloads (probe, hackbench, 0 A.D.
replay, headless gamescope). MANUAL-01 measures real use: the operator plays a real game (a
heavy Steam title through Proton, or a native game) and uses the desktop, while background work
runs, under each scheduler, **blind** (configurations shown as X, Y, Z; the mapping is sealed in
`sealed-mapping.txt` and revealed only by the report).

## What is measured per step
- Objective: a 1 ms periodic wakeup probe (p99, p99.9) in every step; the game's frame times from
  MangoHud's log, sliced by the step's start/end time (average FPS, 1% low, frame time p99,
  stutters > 1.5× the median); the background work (kernel objects/s, hog bogo ops/s); for G4 the
  local AI server's TTFT/TPOT.
- Subjective: a 1–5 smoothness rating and a free comment typed after each step.

## Scenarios
| id | activity | background |
|---|---|---|
| D1 | desktop: browse, scroll, video | kernel build -j N |
| D2 | desktop: type, Alt+Tab, open apps | 2N CPU hogs |
| G1 | game alone | none (reference) |
| G2 | game | kernel build -j N |
| G3 | game | 2N CPU hogs |
| G4 | game | local vLLM server (0.5B, 10 req/s, same GPU) + N hogs |

Configurations (default): `eevdf`, `aegis` (default), `aegis-gpu` (`--gpu-fg`); `scx-lavd`
optional. Each scenario runs every configuration `--reps` times (default 2) in a shuffled order;
90 s per step; the full default campaign is ~78 min, `--only G1,G2,G3 --reps 1` ~25 min.

## Mode and safety
Default **switch-all** (the whole machine under the tested scheduler, as a desktop would run
it): allowed only with the operator at the keyboard (ADR 0003, standing authorization of
2026-11-17) and `kernel.sysrq` enabling SysRq-S (Alt+SysRq+S returns to the Linux scheduler).
`--partial` keeps the desktop on EEVDF; the game must then be started with `chrt -e 0`.

## Operator checklist
1. A heavy game installed (Steam is not installed on the host: installing it is a package change,
   done by the operator). Launch option for MangoHud logging:
   `MANGOHUD_CONFIG=output_folder=$HOME/.cache/aegis/manual/mangohud,autostart_log=1,log_interval=0 mangohud %command%`
2. A busy, repeatable scene; graphics settings unchanged during the campaign.
3. `make build`; then in a terminal on the machine: `benchmarks/scripts/manual01.sh` (or with
   `--only` / `--reps` / `--scheds`). The script asks for each step and rating.

## Results
Not run.

## Built-in benchmark round (GAME-CP, 2026-11-21)
The operator preferred objective runs to blind ratings: `benchmarks/scripts/cp2077-bench.sh` runs
Cyberpunk 2077's built-in benchmark (fixed camera path, ~64 s, `summary.json` + `frames.csv` with
every frame time) once per scheduler and load, scheduler order rotated each round, switch-all mode.
The game stays open in its menu; the script loads the scheduler and the background load, rings,
the operator clicks Settings > Benchmark, and the script detects the new result by itself.
Probe windows (20 s, back to back) and hog throughput are recorded per run; `--gpu-fg-gfx` runs
keep `roles.json` (threads given `fg`). Report: `benchmarks/scripts/cp2077-report.py`.

Host prerequisites (2026-11-21): the game crashes at start on this RTX 2080 Ti with NVIDIA
620.73.04 (SIGILL in `libnvidia-gpucomp` compiling one compute shader, vkd3d-proton issue 3405).
Workaround: the shader `2169eb1a6850d504` optimized with `spirv-opt -O` in `~/cp2077-override`,
launch options `VKD3D_SHADER_OVERRIDE=$HOME/cp2077-override VKD3D_DISABLE_EXTENSIONS=VK_KHR_opacity_micromap %command%`.
Steam runs under niri through xwayland-satellite.

    benchmarks/scripts/cp2077-bench.sh --scheds eevdf,aegis,aegis-gfx --rounds 3 --loads none,hogs
