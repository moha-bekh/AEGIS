# Steam Deck test host

Second test host, set up 2026-11-20. Status: **Gate A passed** (Aegis, 16 hogs).

## Host
| Item | Value |
|---|---|
| Machine | Steam Deck, AMD Custom APU 0932 (Zen 2), 4 cores / 8 threads, 1 LLC, 14 GiB |
| OS | SteamOS (holo), read-only root (`steamos-readonly` enabled, 837 MiB free on `/`) |
| Kernel | `7.2.7-valve2-2-neptune-72-g31504582a073`, `CONFIG_SCHED_CLASS_EXT=y`, BTF present |
| `kernel.sysrq` | 16 (as on the main host: SysRq-S only through `/proc/sysrq-trigger`) |
| Shipped scheduler | `/usr/bin/scx_lavd` 1.1.3, `scx.service` disabled |
| Access | local (screen + keyboard); no Tailscale |

## Toolchain (no `pacman` on the host)
Build inside distrobox `aegis-build` (image `archlinux:latest`, home shared with the host):
rustc/cargo 1.99.1 (rustup, pinned), clang 23.1.5, bpftool 7.8.0 (package `bpf`).

```
distrobox enter aegis-build -- bash -lc 'cd ~/dev/AEGIS && DEVLOCK_AGENT=main scripts/devlock.sh build -- make build'
```

- The `vmlinux.h` comes from the host's `/sys/kernel/btf/vmlinux` (`aegis-sched check`: build kernel = running kernel).
- `aegis-sched`, `wakeup-probe`, `scx_rustland` and `scx_lavd` (third_party) run natively on the host.
- `third_party/.../bpftool` does **not** run on the host (it needs libcrypto.so.4 and libLLVM from the container).
  `gate-a.sh` then reads `SCX_OPS_SWITCH_PARTIAL` with `aegis-sched`'s BTF reader.
- SteamOS has no `stress-ng`, and root's `secure_path` covers only the read-only root. So
  `third_party/bin/stress-ng` is a **static** 0.22.01 build (`make STATIC=1`, AppArmor removed
  from `config`/`config.h`, because there is no `libapparmor.a`). `gate-a.sh` puts `third_party/bin` first in `PATH`.

## Privileges
`/etc/sudoers.d/zz-aegis`: the same closed list as `50-aegis` + `51-aegis-lavd` on the main host, with
the Deck's paths. The name must sort **after** `wheel`, because sudo applies the last matching rule
and SteamOS's `wheel` (`(ALL) ALL`, with a password) would otherwise win.

## Adapting loads
8 threads instead of 48: set the hog counts and `make -j` to the Deck's size (oversubscription = 16).

## Results
| Date | Test | Result | Evidence |
|---|---|---|---|
| 2026-11-20 | `aegis-sched start --duration 30` (operator, no enrolled task) | enable/unregister OK, invariants OK | terminal output |
| 2026-11-20 | `gate-a.sh --scheduler aegis --ext-hogs 16` | **0 failures**; probe p50 9.3 µs, p99 47.1 µs, p99.9 260 µs, max 3.9 ms (7 missed of 19993); hogs CPU share 0.926; run_ns/rusage 1.001 | `benchmarks/results/20261120T225611Z-gate-a-aegis-hogs16` |
| 2026-11-21 | `phase06.sh --scheds eevdf,aegis,lavd --reps 3` (AC power while charging from 53 %, governor powersave/EPP balance_performance; lavd = third_party scx 1.1.4 `--partial`) | see below | `benchmarks/results/20261120T230324Z-phase06` |

### Phase 06 on the Deck (median of 3 rounds; verdicts from `phase06-report.py`)
| metric | EEVDF | Aegis | scx_lavd (partial) |
|---|---|---|---|
| probe p50 idle / N/2 / N / 2N (µs) | 34.2 / 6.77 / 6.40 / 6.67 | 34.3 / 6.79 / 8.66 / 8.46 | 40.8 / 40.3 / 781 / 752 |
| probe p99 / p99.9, 2N (µs) | 54.3 / 2 787 | 19.9 / 102.5 | 3 816 / 4 880 |
| missed probe periods, 2N | 49 | 0 | 1 401 |
| interactive p99 + N hogs (µs) | 2 116 | **23.3** (−99 %) | 4 044 |
| bursts p99 + N hogs (µs) | 2 785 | **25.9** (−99 %) | 3 894 |
| disk reads/s + N hogs / I/O p99 (µs) | 47 423 / 964 | **60 569 / 121** | 17 075 / 2 972 |
| hog throughput (S1 2N / S5) | 8 104 / 7 071 | 8 075 / 6 605 (−7 %, within noise) | 8 076 / 7 652 |
| hog Jain fairness 2N | 0.995 | 1.000 | 0.912 |

The ranking is the same as on the 48-thread host: Aegis wins clearly on tail latency under load (p99 −99 %, I/O p99 −87 %).
It pays +27–35 % on the probe p50 under N and 2N hogs (≈ +2 µs, outside the noise band), and its S5 hog
throughput is lower (−7 %, within noise). `scx_lavd --partial` is unfavorable by construction (it has no hold
on the fair tasks, so it hits the tick floor, as in `docs/results.md` §6). A fair comparison with lavd, which is
SteamOS's default use case, needs switch-all mode (run below).

### Phase 06 in switch-all on the Deck (2026-11-21, `20261120T235352Z-phase06`)
User consent for this campaign ("on va deja comparer en switch-all"); `kernel.sysrq=1` set by the user for the
session; no external keyboard (no SysRq key on the Deck: emergency path = sched_ext watchdog,
`/proc/sysrq-trigger`, long press on the power button). Before the campaign: 15 s smoke tests of Aegis
`--switch-all --attended-host` (937 tasks, clean unregister) and scx_lavd 1.1.4 (≈ 6 s to enable, clean unregister).
3 rounds, AC power, no ejection, state `disabled` at the end.

| metric | EEVDF | Aegis | scx_lavd |
|---|---|---|---|
| probe p50 idle / N/2 / N / 2N (µs) | 34.5 / 6.79 / 6.41 / 6.61 | 33.9 / 6.83 / 7.18 / 7.23 | 40.6 / 29.2 / 732 / 713 |
| probe p99 / p99.9, 2N (µs) | 330 / 2 956 | **16.3 / 35.7** | 3 664 / 4 874 |
| missed probe periods, 2N | 81 | 0 | 1 410 |
| interactive p99 + N hogs (µs) | 2 189 | **18.6** (−99 %) | 4 025 |
| bursts p99 + N hogs (µs) | 2 543 | **16.4** (−99 %) | 3 777 |
| disk reads/s + N hogs / I/O p99 (µs) | 22 786 / 1 073 | **25 777 / 241** | 3 210 / 3 963 |
| hog throughput (S1 2N / S5) | 8 158 / 7 652 | 8 143 / 7 533 | 8 152 / 8 035 |
| hog Jain fairness 2N | 0.995 | 1.000 | 0.974 |

In switch-all, Aegis's p50 cost under load drops to +9–12 % (≈ +0.7 µs). The −99 % tail gains hold, and the
I/O p99 improves by −78 %. lavd keeps a p50 of ≈ 0.7 ms under N hogs, as on the 48-thread host in switch-all
(`20261115T154619Z-phase06`: lavd 709 µs, and the other scx schedulers 460–920 µs). This probe pits a 1 kHz
waker against CPU hogs of equal weight, and none of the scx schedulers preempts for it: the finding is not
specific to the Deck. These scenarios are synthetic. The gaming verdict needs the manual test (MANUAL-01).

## MANUAL-01 on the Deck (2026-11-21, `20261121T010548Z-manual01`)
The Witcher 3 Remastered (DX12, Proton), Novigrad market, desktop mode, AC power, switch-all,
`--only G1,G3,D2 --scheds eevdf,aegis,scx-lavd --reps 1` (1 repetition: indicative only).
Blind labels revealed by the report: X = aegis, Y = scx-lavd, Z = eevdf. In D2 the game stayed
open, so D2's frame figures are the game running beside the desktop and the hogs.

| step | sched | rating | avg FPS | 1% low | frame p99 (ms) | stutters | probe p99 (µs) | CPU W | GPU MHz | CPU MHz |
|---|---|---|---|---|---|---|---|---|---|---|
| G1 | EEVDF | 4 | 46.0 | 27.2 | 33.8 | 1.5 % | 1 830 | 4.9 | 1 314 | 2 749 |
| G1 | Aegis | 2 | 39.7 | 24.4 | 33.5 | 0.19 % | 394 | 6.7 | 1 100 | 3 049 |
| G1 | lavd | 3 | 43.1 | 24.0 | 35.9 | 3.2 % | 2 750 | 6.2 | 1 172 | 2 899 |
| G3 (+16 hogs) | EEVDF | 1 | 16.0 | 7.6 | 120 | 14 % | 2 650 | 10.0 | 425 | 3 099 |
| G3 | Aegis | 2 | 23.7 | 11.2 | 75.9 | 4.1 % | 557 | 8.8 | 612 | 2 944 |
| G3 | lavd | 3 | 28.1 | 10.0 | 84.8 | 18 % | 3 530 | 8.5 | 716 | 2 881 |
| D2 (+16 hogs) | EEVDF | 2 | 10.1 | 1.2 | 625 | 32 % | 2 230 | 10.4 | 384 | 3 073 |
| D2 | Aegis | 3 | 18.6 | 6.7 | 123 | 8.4 % | 215 | 9.5 | 452 | 3 031 |
| D2 | lavd | 4 | 38.1 | 18.3 | 46.5 | 4.7 % | 2 430 | 7.6 | 969 | 2 830 |

CPU W, GPU MHz and CPU MHz are the medians of MangoHud's samples inside each step. Temperatures
were flat (CPU 75–79 °C, GPU 69–74 °C), so thermal drift does not explain the order. Hog throughput
(bogo ops/s): G3 EEVDF 5 010, Aegis 4 020, lavd 3 940; D2 5 650 / 4 710 / 2 950.

**Reading (hypothesis, 1 repetition).** The game is GPU-bound (GPU load 84–98 %), and the Deck's
APU splits one power budget between CPU and GPU. In every step, the GPU clock, and hence the FPS,
follows the CPU power inversely: the scheduler that lets the CPU draw less leaves more watts to the
GPU. Aegis wins the wakeup latency everywhere (probe p99 ÷4 to ÷10) and the worst frames under load
against EEVDF (G3 frame p99 75.9 vs 120 ms). Alone (G1), though, it draws +1.8 W of CPU more than
EEVDF, and the GPU then runs at 1 100 instead of 1 314 MHz (−14 % FPS). lavd, which is
power-aware (autopilot, core compaction), gives the GPU the most under load (G3 716 MHz, D2 969 MHz)
and gets the best averages and ratings there. None of the Aegis results on the 3900X + discrete GPU
host could show this, because their CPU and GPU have separate budgets.

Next: 3 repetitions to confirm, then Aegis's power-related options on G1/G3 (`--pack`,
`--cpuperf=util|class`) to see whether lowering the CPU's draw returns the watts to the GPU.

## Power reproducer without the game (2026-11-21, `deck-power.sh`)
Question: does Aegis itself make the CPU draw more for the same work (MANUAL-01 G1: +1.8 W at lower
CPU load)? `benchmarks/scripts/deck-power.sh` runs synthetic loads in switch-all, with sensors
readable without root: APU socket power (amdgpu `power1_input`, GPU idle, 10 Hz), CPU frequency,
cpuidle residency and entries, LOC interrupts, context switches. AC power, machine idle beforehand
(the script refuses otherwise), variant order rotated each round. Report: `deck-power-report.py`.

| scenario (median W, Δ vs EEVDF) | EEVDF | Aegis p10 | --no-preempt | --pack 0 | --pack 4 | --lat-timer-us 0 | --no-smt | scx_lavd |
|---|---|---|---|---|---|---|---|---|
| E0 idle (3 rounds) | 3.57 | +0.34 | +0.07 | +0.04 | −0.05 | +0.25 | +0.18 | +0.35 |
| E1 8 light threads (3) | 3.92 | +0.15 | +0.04 | +0.04 | +0.03 | +0.12 | +0.02 | +0.27 |
| F1 frame load, 38 % busy (3) | 9.77 | +0.48 | +0.09 | −0.05 | −0.11 | +0.21 | +0.39 | +0.24 |
| F2 heavy frame load, 72 % busy (5) | 13.63 | −0.02 | −0.05 | −0.10 | −0.07 | – | – | – |

Evidence: `benchmarks/results/20261121T091318Z-deck-power` (E0/E1/F1, 8 variants) and
`20261121T094425Z-deck-power` (F2, 5 variants). Round-to-round spread of one variant: 0.5–1 W in
E0/F1 (charging from 79 to 92 % during the first campaign), ±0.25 W in F2. No ejection, state
`disabled` at the end.

**Reading.** No variant's gap is outside the noise. At the game's CPU load (F2, 72 % busy) Aegis
draws the same as EEVDF (−0.02 W) at the same frequency (3 454 vs 3 455 MHz) and the same work done.
Aegis's mechanisms do not, by themselves, cost the +1.8 W seen in Witcher 3. What differs in the game
is the game's own behaviour under each scheduler (CPU load 70 % vs 76 % but 3 049 vs 2 749 MHz):
frame pacing, Proton's futex waits, or the GPU/CPU split chosen by the firmware. The synthetic CPU
loads do not exercise that, and the in-game result rests on 1 repetition. Next: repeat the
measurement in the game itself (fixed spot, no ratings, several rounds per scheduler).

## In-game rounds, Witcher 3 standing still (2026-11-21, `deck-game-power.sh`)
The player stands still in a village (fire, NPCs, guards); the script cycles the schedulers
(switch-all, order rotated each round, 10 s settle + 60 s measured) and cuts the MangoHud log on
each window. No ratings. AC power. Report: `deck-game-power-report.py`.

**EEVDF / Aegis / lavd, 4 rounds** (`20261121T100933Z-deck-game-power`):

| sched | FPS | 1% low | CPU % | CPU W | GPU MHz | CPU MHz |
|---|---|---|---|---|---|---|
| EEVDF | 49.3 | 30.6 | 74.6 | 5.6 | 1 254 | 2 849 |
| Aegis p10 | 44.3 (−10 %) | 26.8 | 67.1 | 6.5 (+0.9) | 1 137 (−9 %) | 3 070 |
| scx_lavd 1.1.4 | 48.8 (−1 %) | 28.5 | 76.5 | 5.7 (+0.2) | 1 238 | 2 854 |

Aegis's +0.9 W holds in every round (6.4–6.5 W vs 5.5–5.9 W): MANUAL-01's G1 finding is confirmed.

**Aegis variants, 3 rounds, with per-CPU busy and cpuidle snapshots** (`20261121T102536Z-deck-game-power`):

| variant | FPS | 1% low | CPU % | CPU W | GPU MHz | CPU MHz | deep idle % | idle entries/s |
|---|---|---|---|---|---|---|---|---|
| EEVDF | 49.4 | 29.5 | 72.8 | 4.9 | 1 309 | 2 775 | 85.2 | 15 178 |
| p10 | 47.8 (−3 %) | 33.5 (+13 %) | 65.6 | 5.8 (+1.0) | 1 204 | 2 998 | 86.7 | 17 692 |
| --pack 0 | 47.7 (−3 %) | 30.8 | 65.9 | 5.8 (+1.0) | 1 200 | 2 989 | 86.6 | 17 573 |
| --pack 4 | 47.4 (−4 %) | 27.3 | 66.1 | 6.0 (+1.1) | 1 188 | 2 975 | 86.5 | 17 793 |
| --no-preempt | **48.9 (−1 %)** | **33.6 (+14 %)** | 69.8 | **5.4 (+0.6)** | 1 245 | 2 900 | 87.0 | **16 295** |
| --no-smt | 47.4 (−4 %) | 29.3 | 65.8 | 5.9 (+1.0) | 1 195 | 3 000 | 87.3 | 17 342 |

**Reading.** The spreading hypothesis is refuted: under every scheduler all 8 CPUs are 59–86 % busy,
and the deep idle share is the same (85–87 %). Busy % × MHz is about the same under EEVDF and Aegis
(202 k vs 197 k): the game needs the same cycles, but under Aegis the firmware (amd-pstate-epp,
autonomous) delivers them at a higher clock, which costs more watts (voltage) and takes them from the
GPU. CPU power follows the idle entries per second across all six configurations (EEVDF 15.2 k → 4.9 W,
--no-preempt 16.3 k → 5.4 W, the other Aegis variants 17.3–17.8 k → 5.8–6.0 W). The more fragmented
the CPUs' busy time (more short runs and idles), the higher the clock the firmware chooses. Wakeup
preemption is the one mechanism that moves this: without it Aegis is at −1 % FPS with a better 1% low
than EEVDF (+14 %). The two campaigns differ in absolute numbers (in-game time of day moves
on), so only the deltas inside a campaign are comparable. Next: cut idle entries further
(--no-preempt with --lat-timer-us 0, longer LAT slices) and decide whether a shared-budget APU
profile is worth it.

**Round 3: no preemption, then without the LAT timer or with longer LAT slices, 4 rounds**
(`20261121T105208Z-deck-game-power`):

| variant | FPS | 1% low | CPU % | CPU W | GPU MHz | CPU MHz | idle entries/s |
|---|---|---|---|---|---|---|---|
| EEVDF | 49.4 | 31.0 | 71.7 | 5.0 | 1 303 | 2 788 | 15 755 |
| --no-preempt | 47.4 (−4 %) | 29.4 | 68.6 | 5.5 (+0.5) | 1 247 | 2 899 | 16 508 |
| --no-preempt --lat-timer-us 0 | 47.3 (−4 %) | 27.9 | 69.8 | **5.1 (+0.1)** | 1 280 | 2 849 | **15 799** |
| --no-preempt --slice-lat-us 20000 | 47.2 (−5 %) | 29.1 | 68.6 | 5.5 (+0.5) | 1 248 | 2 898 | 16 659 |

Without preemption and without the 250 µs LAT timer, Aegis has EEVDF's idle entries (15.8 k/s) and
its CPU power (+0.1 W): the power mechanism is identified (both create short busy/idle fragments, and
the firmware answers with a higher clock). The FPS gap does not close with it (−4 %, round spread
≈ ±2 FPS; --no-preempt was −1 % in round 2 and −4 % here), and the GPU clock is only 2 % lower. So a
second, CPU-side cause remains (how the game's frame-critical threads are ordered), which is not the
power budget. Longer LAT slices change nothing.

## The render threads are misclassified (2026-11-21)
**Per-thread diagnosis** (`deck-game-threads.sh`, `20261121T112418Z-deck-game-threads`, 2 rounds × 40 s, game standing still):
`/proc/PID/task/TID/schedstat` and context switches per thread, and `--export-classes` under Aegis.
The class export shows the classifier's verdict, before roles apply (`aegis.bpf.c` task_cls).

| thread | metric | EEVDF | Aegis p10 | Aegis --no-preempt --lat-timer-us 0 |
|---|---|---|---|---|
| RenderThread (classified cpu_bound) | CPU ms/s | 976 | 737 (−25 %) | 798 |
| | run-queue wait ms/s | 35 | 322 | 243 |
| | involuntary switches/s | 367 | 1 523 | 390 |
| RenderDispatcher ×2 (cpu_bound) | run-queue wait ms/s | 58 | 380 | 178 |
| redTask1–5 workers (interactive) | run-queue wait ms/s | 131 | 9 | 44 |
| wineserver (interactive) | run-queue wait ms/s | 138 | 24 | 118 |

Each render thread uses most of a CPU, so the classifier makes it `cpu_bound`; the workers,
wineserver and vkd3d_queue it feeds are `interactive`, preempt it and go first. The frame pipeline's
bottleneck gets 25 % less CPU: the same defect as 0 A.D.'s main thread (`docs/gaming-03.md`).

**Fix test** (`deck-game-power.sh`, `20261121T113141Z-deck-game-power`, 3 rounds; rules file
`scheduler/roles/deck-witcher3.roles`: `render comm=RenderThread`, `render comm=RenderDispatche`):

| variant | FPS | 1% low | CPU W | GPU MHz | CPU MHz | idle entries/s |
|---|---|---|---|---|---|---|
| EEVDF | 45.1 | 28.1 | 5.4 | 1 265 | 2 872 | 15 080 |
| Aegis p10 | 38.3 (−15 %) | 25.0 | 6.4 (+1.0) | 1 148 | 3 097 | 16 762 |
| p10 + --roles deck-witcher3 | **45.2 (+0 %)** | 27.8 | **5.1 (−0.3)** | 1 280 | 2 848 | 14 890 |
| + --no-preempt --lat-timer-us 0 | 45.3 (+0 %) | 28.3 | 5.3 (−0.2) | 1 275 | 2 854 | 14 542 |
| p10 + --gpu-fg | 45.0 (−0 %) | 28.4 | 5.2 (−0.2) | 1 274 | 2 848 | 14 937 |

**Reading.** Giving the render threads the latency class closes the whole gap, FPS and power at once:
the extra watts came from the render threads being preempted (short busy fragments, higher clock),
not from preemption as such. `--gpu-fg` (every thread of a process holding a GPU device takes the fg
role) does the same without a per-game file, but ADR 0033 measured its worst case (CPU-bound GPU
holders as latency class: interactive p99 9 µs → 13 ms beside them) and keeps it opt-in. Not yet
measured: the same variants with the game under load (G3, + 16 CPU hogs), where Aegis's latency
gains came from.

**Under load: the game beside 16 CPU hogs** (`deck-game-power.sh --hogs 16`,
`20261121T115539Z-deck-game-power`, 3 rounds; the idle-state columns are meaningless at 100 % busy):

| variant | FPS | 1% low | frame p99 (ms) | CPU W | GPU MHz | hogs bogo ops/s |
|---|---|---|---|---|---|---|
| EEVDF | 36.6 | 14.3 | 59.3 | 8.0 | 835 | 3 423 |
| scx_lavd | 30.0 (−18 %) | 11.5 | 81.7 | 8.6 | 697 | 4 239 |
| Aegis p10 | 27.5 (−25 %) | 12.4 | 72.4 | 8.7 | 675 | 4 229 |
| p10 + --roles deck-witcher3 | 37.2 (+2 %) | **16.9 (+19 %)** | 50.8 | 7.8 | 871 | 3 050 |
| p10 + --gpu-fg | **43.8 (+20 %)** | **23.0 (+61 %)** | **36.1** | **7.0** | **1 067** | 2 452 |

Per round, every variant's FPS sits in a range disjoint from its neighbours' (gpu-fg 41.6–44.3,
EEVDF 35.3–37.0, roles 33.2–37.7, lavd 29.9–30.8, p10 25.6–28.5). Under load the render roles alone
reach EEVDF, and `--gpu-fg`, which puts every thread of the game in the latency class, beats it by
20 % (1% low +61 %), at the cost of the hogs' throughput (−28 % vs EEVDF; plain Aegis and lavd give
the hogs +24 %). On this shared-budget APU that trade also returns watts to the GPU (CPU 7.0 W vs 8.0).
Plain Aegis is the worst configuration here, below lavd. MANUAL-01's G3 (moving route, 1 repetition)
had ranked lavd first; with the player standing still and 3 rounds it is second to last.

## DECK-01 candidates: --sibling-guard and --gpu-fg-gfx (2026-11-21)
Two generic options, neither needing a per-game file:
- `--sibling-guard` (BPF): a wakeup never preempts a thread of its own process (`cpu_ctx.run_tgid`,
  counter `sib_nopreempt`), in the ordinary victim search, `--victim-any` and lag preemption.
- `--gpu-fg-gfx` (loader, `roles.rs`): `gfx=/dev/PREFIX` rules match a process that holds a GPU
  render node open **and** maps a graphics API library (`libvulkan.so`, `libGLX.so`, `libEGL.so`,
  `libGL.so`, `libGLESv2.so`); every thread of it takes the `fg` role. Headless GPU compute (vLLM,
  training, ADR 0033's hogs holding the device) maps none of these and is not matched. The loader
  now writes `<run-dir>/roles.json` (tids per role) so the roles can be checked without root.
  On the Deck it matched the game's 71 threads and the mostly idle graphical desktop (plasmashell,
  kwin_wayland, Xwayland, Steam and its web helpers, the overlay).

Witcher 3 standing still, 3 rounds each (`20261121T121819Z-deck-game-power` alone,
`20261121T123301Z-deck-game-power` with 16 CPU hogs):

| variant | alone FPS | alone 1% low | alone CPU W | + 16 hogs FPS | + hogs 1% low | + hogs frame p99 | hogs ops/s |
|---|---|---|---|---|---|---|---|
| EEVDF | 43.7 | 24.9 | 5.3 | 33.1 | 15.9 | 53.6 ms | 2 964 |
| Aegis p10 | 41.4 (−5 %) | 25.8 | 6.4 | 25.5 (−23 %) | 11.6 | 69.5 ms | 3 923 |
| p10 + --sibling-guard | 41.9 (−4 %) | 25.4 | 6.3 | 26.0 (−22 %) | 12.7 | 69.4 ms | 3 853 |
| p10 + --gpu-fg-gfx | **44.7 (+2 %)** | **26.3** | **5.0** | **39.1 (+18 %)** | **19.5 (+23 %)** | **45.3 ms** | 2 145 (−28 %) |

Rounds are tight (gfx under load 39.1–39.5, EEVDF 32.6–33.2, p10 24.1–25.9). `--sibling-guard`
changes nothing measurable: not being preempted is not enough while the render thread still queues
in BATCH behind the latency class. `--gpu-fg-gfx` matches the hand-written render roles alone and
`--gpu-fg` under load (+18 to +20 % FPS vs EEVDF), with the hogs paying the difference, as under
`--gpu-fg`. Status: **opt-in**. Not yet measured: the main host's level-3 campaigns with a desktop
session (the graphical desktop also takes `fg`; a CPU-heavy graphics process such as a Blender
render would too), and Gate A (its flag whitelist does not include the option; the option was
loaded 6 times in switch-all here, every stop clean).
