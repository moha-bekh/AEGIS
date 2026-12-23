# AEGIS: An Empirical Study of Adaptive, Workload-Aware CPU Scheduling on Linux

> **Draft 2, 2026-12-21.** Numbers from tag `paper-v1-rc1` (2026-11-24), except §5.7 (three more
> bare-metal machines, December 4–11, after ADR 0038). One final global measurement on the stable
> version will replace them before submission.
> Sources are given as campaign ids under `benchmarks/results/` or `vm/results/`.

## Abstract

Linux's fair scheduler (EEVDF) gives every runnable task its share, but it cannot tell an
interactive thread that wakes for 50 µs from a compiler process that would run for seconds. On a
saturated machine this costs interactive work milliseconds per wakeup. The kernel offers fixes
(`nice`, `SCHED_BATCH`, `SCHED_IDLE`, cgroups), but they must be set by hand, per task. We present
Aegis, a sched_ext scheduler that classifies every task online from eBPF counters (93–99% agreement
with ground truth) and maps four classes, plus gates against its own mistakes, to time slices,
wakeup preemption and CPU placement. We evaluate it on a 24-thread desktop machine across
micro-benchmarks, nine real applications, a client/server stack, a local LLM inference server and
two games, against EEVDF, EEVDF tuned by hand four ways, seven published sched_ext schedulers and
nine textbook policies, and repeat the headline measures on three more bare-metal machines (an AMD
server, two hybrid Intel desktops). During a kernel build, the p99 wakeup latency of interactive threads falls
from 4.3 ms to 40 µs (÷106); a game beside 48 CPU-bound tasks runs at 75 instead of 26 FPS; Aegis
ranks first of nine schedulers on a 12-measure score. It costs 3–4% of saturated client/server
throughput, and we show that this cost belongs to the sched_ext mechanism, not to the policy: the
same policy ported into the kernel costs 0.6–1.4%.

## 1. Introduction

A desktop or a small server spends much of its life oversubscribed: a build, a render or a batch job
fills every core while a user types, a game draws frames or a service answers requests. Linux's
fair-class scheduler, EEVDF since 6.6, is designed to be fair in CPU time. Under saturation it
lets a freshly woken interactive task wait behind CPU-bound tasks for up to a slice each; on our
24-thread machine with 48 CPU-bound tasks, the worst wakeups of a periodic probe reach 2.5 ms
(p99.9), and an interactive thread beside a kernel build waits 4.3 ms at p99.

The tools to avoid this exist. A user can `nice` the build, put it in `SCHED_BATCH` or an idle
cgroup, or give the game a shorter slice. We measured these (§5.3): tuned by hand, EEVDF recovers
most of the gain on simple, stable mixes. But it needs someone to know which task is which, and it
fails on mixes that change every few milliseconds: short-lived compiler processes, message-passing
benchmarks, an encoder that alternates between bursts and waits.

sched_ext (Linux 6.12) [sched_ext] lets a BPF program replace the scheduling policy at run time, with a
watchdog that returns every task to the fair class if the program misbehaves. This makes policy
experiments cheap and safe on real machines. Aegis uses it to ask a simple question: *if the
scheduler classified every task itself, online and continuously, how much of the hand-tuning gain
could it recover, on which workloads, and at what cost?*

**Contributions.**
1. **An online classifier in eBPF** (§3.2) that labels each task interactive, sleepy-I/O, mixed,
   CPU-bound or unknown from integer counters over 100 ms windows, with hysteresis; 95% agreement
   with ground truth after warm-up, 100% on steady workloads.
2. **A class-driven policy with self-gates** (§3.3–3.4): a latency queue for interactive work,
   wakeup preemption of CPU-bound tasks that keeps the victim's cache, a 250 µs latency
   bound, and three gates that switch the policy off where its classification would be wrong at
   scale (task churn, latency cap, massive background).
3. **A broad empirical study** (§5): 42 phases, each with a design note, a test plan and a decision
   record; nine real applications, a server stack, LLM inference, games; 19 compared policies.
   Negative results are kept (§8).
4. **A cost accounting** (§6): controls that load a sched_ext scheduler deciding nothing, and an
   in-kernel port of the same policy, separate what the mechanism costs from what the policy costs.
5. **An artefact**: code, raw campaigns, scripts that regenerate every table, and a 15-distribution
   VM matrix (§9).

## 2. Background

**EEVDF.** Since Linux 6.6 the fair class picks, among eligible tasks (those not ahead of their
share, lag ≥ 0), the one with the earliest virtual deadline (vruntime + slice / weight). A woken
task is placed with its lag preserved (`PLACE_LAG`) and preempts the current task only if its
deadline is earlier. The base slice is 0.75 ms scaled by 1 + log2(min(CPUs, 8)), i.e. 3 ms here; per-task slices are settable through `sched_attr.sched_runtime`. A task woken behind
2 CPU-bound tasks per core can therefore wait several slices.

**sched_ext.** A BPF `struct_ops` program implements callbacks (`select_cpu`, `enqueue`, `dispatch`,
`running`, `stopping`...) and moves tasks through dispatch queues (DSQs); each CPU runs its local
DSQ. In *partial* mode only tasks with policy `SCHED_EXT` are handled and the fair class keeps
priority over them; in *switch-all* mode every normal task is handled. A watchdog unloads the
program if a runnable task waits longer than its timeout (5 s here) and every task falls back to
the fair class.

**Motivating measurement.** A probe that sleeps 1 ms ± 1 ms and measures its wakeup delay, beside
2N CPU-bound `stress-ng` workers (N = 24): EEVDF p50 5.2 µs, p99.9 2,475 µs, and 19 periods lost
in 10 s (`20261123T102115Z-phase06`). The median is fine; the tail is not. Figure {fig:problem} shows why, on one CPU.

## 3. Design
Aegis has two parts (Figure {fig:arch}). A BPF program, loaded through sched_ext, runs inside the
kernel and takes every decision at every scheduling event. A user-space loader, `aegis-sched`
(Rust), installs it, sets its parameters through BPF maps, marks large thread groups as background
and reads the statistics; it is never on the decision path. The program observes each task (§3.1),
classifies it (§3.2) and maps the class to placement, preemption and queue order (§3.3), under
gates against errors at scale (§3.4).

### 3.1 Observation
For each task, the callbacks `runnable`, `running`, `stopping` and `quiescent` measure, over
100 ms windows: the share of its own time spent on the CPU (excluding time waiting to run), the
wakeup rate, the mean burst length (time on the CPU between two blocks, the open burst included)
and the share of blocked time spent in uninterruptible (D) sleep. Each window updates integer
exponential moving averages, `e ← e + α(x − e)` with α = 0.5 per window (scaled by the window's
actual length); burst lengths are averaged in a piecewise-linear log2 domain so that one 100 ms
burst does not swamp a hundred 50 µs ones. No floating point, no user-space round trip (Figure {fig:observe}).

### 3.2 Classification
Fixed rules over the averages (ADR 0009 r3) decide among five classes (Figure {fig:classes}):

| class | rule (entry) | treatment |
|---|---|---|
| *sleepy_io* | blocked ≥ 30% of its time and ≥ 50% of that in D; or blocked ≥ 50% and < 20 wakeups/s | latency |
| *cpu_bound* | on CPU ≥ 70% of its time and mean burst ≥ 5 ms | batch, may be preempted |
| *interactive* | mean burst ≤ 2 ms and ≥ 20 wakeups/s | latency |
| *mixed* | everything else | batch, never preempted |
| *unknown* | observed for less than 3 windows (300 ms) | latency, may preempt (ADR 0026) |

A task leaves its class only when looser "stay" thresholds fail (e.g. cpu_bound stays while on CPU
≥ 50% and bursts ≥ 2 ms), and a new class must hold for 200 ms of windows before it is adopted
(hysteresis). Against labelled workloads under contention, agreement is 95.0% of windows (95.3% of
time) after warm-up, 100% on steady workloads, with 3.3% unknown (`phase-03-eval.md`, D4). Burst
prediction and a learned decision tree were tried and dropped (§8).

**Table 3: classifier agreement with ground truth** (`phase-03-eval.md`, labelled synthetic workloads).

| set | threads / windows | unknown (warm-up) | agreement after warm-up (windows / time) | steady workloads | mixed: transitions caught, mean delay |
|---|---|---|---|---|---|
| EEVDF, no contention (D2) | 54 / 2,557 | 2.9% | 88.4% / 85.7% | 100% (cpu-burn 97.2%) | 80 of 108 |
| EEVDF + 24 hogs (D3) | 20 / 1,070 | 3.4% | 94.1% / 94.3% | 100% | 20 of 20, 456 ms |
| Aegis + 24 hogs (D4) | 20 / 1,080 | 3.3% | 95.0% / 95.3% | 100% | 20 of 20, 384 ms |

The CPU hogs themselves are classified cpu_bound 99.0% of the time (3% in mixed). The ~5% left are
mostly phase changes caught 350–500 ms late, which the hysteresis trades for stability (0 class
changes on steady workloads).

### 3.3 Policy
- **Placement (`select_cpu`).** At low load, wakeups are packed on a few whole cores (ADR 0025);
  otherwise the previous CPU if idle (cache), then any idle core. The synchronous-wakeup hint
  ("take my CPU, I am going to sleep") is trusted only from wakers that, in 75% of their recent
  sync wakeups, did block within 50 µs (ADR 0015, 0019). A task that finds an idle CPU goes
  straight to it.
- **Wakeup preemption (`enqueue`, Figure {fig:wakeup}).** With no idle CPU, a latency-class or unknown task, or a
  *mixed* task using at most half a CPU (ADR 0030), takes a CPU that runs a *cpu_bound* task,
  inserted at the head of its local queue with `SCX_ENQ_PREEMPT`. The CPU is reserved so that one
  preemption targets it at a time. Latency, mixed and unknown tasks are never preempted.
- **Victims keep their cache.** The preempted task returns to its own CPU's local queue (P08),
  unless that CPU has not served the shared queues for 100 ms (ADR 0016) or the task is more than a
  slice ahead in vtime.
- **Two queue families.** LAT (latency classes and unknown) and BATCH, one per LLC (ADR 0024),
  each ordered by weighted virtual time: a task advances by its CPU time × 1024 / weight(nice),
  with the kernel's exact weight table (ADR 0036), sleep credit bounded to one slice, light
  sleepers (≤ 3% CPU) at the head, and a clock that does not advance when a preempted task
  resumes (ADR 0023).
- **Choosing (`dispatch`, Figure {fig:pick}).** LAT first, but after 4 LAT picks in a row a waiting BATCH task is
  served; BATCH prefers a task that last ran on this CPU, within strict bounds; a task whose slice
  expired keeps the CPU if it is not ahead of the BATCH head (ADR 0018). The slice is 10 ms for
  every class (ADR 0037, from the R5 sensitivity study): preemption, not short slices, protects latency.
- **Latency bound.** A task queued in LAT without preempting arms a 250 µs BPF timer; on expiry,
  CPUs running batch work are kicked. Independent of `CONFIG_HZ`.
- **Kernel threads and fan-out tasks.** A kernel thread pinned to a CPU preempts it (ADR 0017).
  A task that has woken ≥ 8 threads of its own process (a game's main loop, a build driver) may
  preempt on wakeup when it lags more than 2 ms behind the head of BATCH (ADR 0032).

### 3.4 Gates against misclassification at scale
A classifier right 95% of the time is wrong thousands of times per second on a busy machine.
Three gates bound the damage, each measured in 500 ms windows:
- **Churn gate** (ADR 0035, 0038). Tasks that live less than 300 ms never leave *unknown*, and
  unknown tasks preempt: a stream of 50 ms tasks starved 24 hogs to 9% of their share (FAIR-05).
  - **Rule.** While unknown tasks use more than 4% of the CPU time Aegis schedules, for two
    windows in a row, an unknown task whose open burst reaches 5 ms is sent to BATCH. The rule then
    stays on for four quiet windows. Hogs' share error 92% → 10%.
  - **Base.** The share was first taken over the whole machine (15%). That missed a build confined
    to 16 of 24 CPUs, which a third-party program revealed (§5.6).
- **Gated latency cap** (ADR 0036). A task that runs 90% of its time with frequent short sleeps
  classifies *interactive* and preempts hogs at every wakeup (211k preemptions in 12 s, FAIR-01).
  A latency-class task above 80% CPU queues as *mixed*, but only while such tasks use more than 25%
  of the machine, so that a game's busy render thread keeps its priority on a desktop.
- **Automatic background** (ADR 0022). The loader tags a group of ≥ 32 same-named threads that
  together use ≥ 4 CPUs in short bursts (hackbench, a worker pool) as *cpu_bound*: their short
  bursts would otherwise classify them interactive. Probe under hackbench 1.2 ms → 23 µs.

### 3.5 Safety
A progress guard requeues any task that has waited longer than a bound in the batch queue;
victims are never left off-queue (a Phase 18 watchdog stall came from this). In 432 switch-all
runs of the ranking campaigns, the watchdog never fired.

## 4. Methodology

**Machine.** AMD Ryzen 9 3900X (Zen 2, 12 cores / 24 threads, 4 CCX with separate 16 MiB L3, one
NUMA node), 62 GiB, NVIDIA RTX 2080 Ti; Linux 7.3.5 (Arch, `PREEMPT_DYNAMIC`, `HZ = 1000`),
`amd-pstate-epp` powersave / balance_performance. Three more bare-metal machines repeat the headline measures (§5.7):
an AMD EPYC 8124P server and two hybrid Intel desktops (i7-13700, i7-12700).

**Rounds and statistics.** Each campaign runs every configuration in each round, with the order
rotated by one per round; we report the median and [min..max] of 3 rounds (10 rounds with
bootstrap 95% CIs for the headline results). A difference is called better or worse only
if it exceeds max(10%, relative spread of either side). The 10-round campaign (`20261124T063246Z-phase06`,
`071743Z-phase09`, partial mode, paired bootstrap over rounds, B = 10,000, `docs/paper/r2-ci.md`) puts
every headline ratio's interval away from 1: probe p99.9 beside 2N hogs ×0.0084 [0.0058, 0.026],
interactive + N hogs ×0.0073 [0.0067, 0.0078], build + interactive ×0.0096 [0.0094, 0.0098], SQLite
×1.69 [1.67, 1.71]; the costs too: client/server R8 ×0.969 [0.968, 0.971], R9 ×0.958 [0.956, 0.962].

**Partial and switch-all.** The host is reachable only over Wi-Fi, so most campaigns run in partial
mode: the measured application, the probe and the hogs are all `SCHED_EXT`, other system tasks stay
fair. The ranking and the game, server and inference campaigns run in switch-all mode (§5.3).

**Workloads.** Synthetic S1–S6 (probe + {0, N/2, N, 2N} hogs; 8 interactive threads + N hogs;
bursty threads; direct-I/O readers); real applications R1–R9 (kernel build + interactive threads,
x264 encode, `xz`, Blender Cycles, hackbench, SQLite with fsync beside hogs, a build + encode
"desktop", two client/server RPC stacks); server scenarios V1–V5, M1–M2 (open and closed loops,
SLOs, tenants); LLM inference (vLLM, Llama-3.2-3B on the GPU, beside hogs); games (0 A.D. headless
render and replay, Cyberpunk 2077 built-in benchmark, Witcher 3 on a Steam Deck).

**Baselines.** EEVDF; EEVDF tuned by hand: hogs at nice 19, hogs in `SCHED_BATCH`, an idle cgroup,
and `eevdf-tune`, a user-space daemon that applies these rules from `/proc` (TUNE-01); seven
sched_ext schedulers from scx 1.1.4 [scx] (lavd, bpfland, flash, rusty, cosmos, p2dq, rustland) at
defaults and in their loader's documented gaming / low-latency modes `[R4]`; scx_layered for the
server; nine textbook policies implemented as sched_ext schedulers (FIFO, RR, SJF, MLFQ, stride,
lottery, CFS-2.6, BFS, EDF; Phase 35), the first six as described in [Arpaci-Dusseau 23]; BORE (§5.11) and CFS in a VM.

**Independent measurement.** Latencies come from the workloads themselves, never from Aegis's
counters. An external tracer (kernel tracepoints and PMU) confirms rankings in separate runs.

## 5. Evaluation

### 5.1 Latency under saturation (Table 1, Figure {fig:lat})
| measure (median of 3) | EEVDF | eevdf-tune | Aegis |
|---|---:|---:|---:|
| probe p99.9, 2N hogs (µs) | 2,475 | 616 | **18.9** |
| probe periods lost, 2N (of 6,660) | 19 | 0 | 0 |
| interactive p99, N hogs (µs) | 1,360 | 13.8 | **10.3** |
| bursty p99, N hogs (µs) | 1,327 | 13.6 | **10.5** |
| direct-I/O reads/s, N hogs | 34,012 | 37,539 | **39,802** (+17%) |
| hog throughput, 2N (bogo/s) | 31,409 | 31,366 | 31,324 (−0.3%) |
| probe p50, 2N (µs) | **5.2** | 5.8 | 6.6 |

Source `20261123T102115Z-phase06`. Aegis cuts the worst wakeups by two orders of magnitude without
taking throughput from the hogs. Two honest observations: hand-tuned EEVDF matches it on the
simple interactive-plus-hogs mix (13.8 vs 10.3 µs), and Aegis's median wakeup is 1.4 µs slower
(the sched_ext path, §6).

**Four ways of tuning EEVDF by hand** (`20261123T194238Z-phase06`, `200507Z-phase09`). With the hogs
in `SCHED_BATCH`, nothing changes (probe p99.9 2,114 µs, interactive p99 1,292 µs): batch tasks
still run full slices. With the hogs at `nice 19`, the probe tail falls to 14 µs in most rounds but
not reliably (one round at 1.2 ms), and real applications barely move (build interactive p99
1,781 µs). `eevdf-tune` is the best of the four (13.5 µs on the stable mix) and still 27× behind
Aegis during a build (1,137 vs 41 µs) and 31× on the busy desktop (1,358 vs 44 µs).

### 5.2 Real applications (Table 2, Figure {fig:apps})
| application | EEVDF | eevdf-tune | Aegis |
|---|---:|---:|---:|
| R1 kernel build: interactive p99 (µs) | 4,278 | 1,046 | **40.3** (÷106) |
| R1 build time (s) | 29.1 | 29.3 | 28.2 |
| R5 hackbench: time (s) / probe p99.9 (µs) | 18.9 / 10,641 | 21.1 / 3,556 | **18.7 / 41** |
| R6 SQLite + hogs: tx/s | 479 | 503 | **797** (+66%) |
| R7 desktop: encode time (s) | 15.8 | 16.8 | **8.3** (÷1.9) |
| R7 desktop: interactive p99 (µs) | 4,397 | 1,364 | **42** |
| R2 x264 / R3 xz / R4 Blender time (s) | 19.9 / 22.4 / 10.4 | 20.1 / 22.4 / 10.4 | 20.3 / 22.3 / 10.4 |
| R8 client/server (req/s) | **158,255** | 157,512 | 153,625 (−2.9%) |
| R9 RPC chain (req/s) | **82,002** | 80,910 | 79,063 (−3.6%) |

Source `20261123T103452Z-phase09`. Here tuning helps far less: the build spawns thousands of short
processes that no static rule catches in time, and hackbench gets *slower* with tuning. Throughput
jobs (x264, xz, Blender) are unchanged. The client/server stacks lose 3–4% (§6, §7).

### 5.3 The ranking (Figure {fig:ranking})
Whole machine under each scheduler (switch-all), 12 measures (6 latency, 6 throughput), each the
ratio to EEVDF capped at ×10, combined by geometric mean. Aegis scores 2.23 (latency ×4.54,
throughput ×1.09); the next are flash 1.05 and EEVDF 1.00, then bpfland 0.95
(`20261124T085244Z-phase06`, `093324Z-phase09`, tag `paper-v1-rc1`; 432 runs, 0 failures; the
2026-11-23 campaigns gave the same order). The nine textbook policies
all score below EEVDF: each optimises one axis and pays on the other (Phase 35, measured in a separate partial-mode campaign against its own EEVDF, so
kept out of Figure {fig:ranking}). The scx
loader's own gaming and low-latency modes for lavd and bpfland (R4, `20261124T030745Z-phase06`,
`033934Z-phase09`) leave their latency where the defaults are (lavd 4–10 ms, bpfland ~1 ms at p99
against 10–40 µs for Aegis); bpfland's low-latency mode only recovers its client/server throughput.

### 5.4 Server
Service chain under contention (SERVER-02, whole machine, against EEVDF and the seven scx
schedulers, `20261124T110235Z-server02`, tag `paper-v1-rc1`). With an open load at 50% of capacity
plus 2N batch hogs (V5), 97.7% of requests meet their 1 ms SLO under Aegis (end-to-end p99 1.29 ms,
EEVDF 210 ms); the best scx scheduler (rusty) reaches 18.7%, spread 0–31% over the rounds, EEVDF
0.01%. With two tenants (M1, M2) Aegis keeps 97.7–97.8% against at most 12.6% for any other
scheduler; at 80% load (V4) it drops 6.7% of requests against 38–95%. scx_layered, configured by
hand with explicit layers, reaches 98.8% (SERVER-07). The price: closed-loop throughput alone −3.8%
(V1) and −5.6% (V2 TCP), and 8–11% of the batch tenant's throughput.

### 5.5 LLM inference
vLLM serving a small model (Qwen2.5-0.5B) on the GPU beside CPU hogs, whole machine
(`20261124T115503Z-inf03`, tag `paper-v1-rc1`). Unloaded, every scheduler is within 2% of EEVDF.
With 96 hogs, time to first token p50 is 131 ms under EEVDF and 36.2 ms under Aegis, its unloaded
level (34.9 ms); the best scx schedulers reach 40–42 ms (rustland, cosmos), flash is worse than
EEVDF (156 ms) and p2dq close to it (108 ms). Time per output token p50 13.5 → 4.53 ms, inter-token
p99 70.3 → 16.4 ms; the hogs' throughput is the same under every scheduler (±4%). An earlier
campaign with Llama-3.2-3B (INF-03, `20261120T130952Z-inf03`) gives the same ordering against EEVDF
with nice 19 (41 ms) and lavd (57 ms).

### 5.6 Games and streaming
- **Cyberpunk 2077** built-in benchmark beside 48 hogs (`20261121T155620Z-cp2077`): EEVDF 25.7 FPS,
  1% low 4.4, frame p99 228 ms; Aegis 75.1 FPS (its unloaded level), 1% low 45.3, p99 22 ms; the
  hogs give up 23% of their throughput.
- **0 A.D.** against the seven scx schedulers, whole machine (`20261124T130001Z-gaming03`, tag
  `paper-v1-rc1`): beside 24 hogs, 1% low FPS 33.8 under EEVDF and 59.8 under Aegis, in the leading
  group with rustland and cosmos (58.4–58.5); beside a kernel build, 33.0 → 52.4 (best); beside 48
  hogs, 28.6 → 61.4 (best) and stutters 23.5% → 6.5% of frames, the hogs' throughput unchanged.
  Alone, Aegis's replay is 4% slower than EEVDF's; beside 48 hogs 12% slower, where rustland, lavd
  and cosmos are 27–38% faster (§7).
- **Steam Deck** (Zen 2 APU, 8 threads): Gate A and Phase 06 pass; probe p99.9 at 2N ÷27 to ÷83 against EEVDF (`steam-deck.md`).
- **Streaming on one PC** `[STREAM-00]`: game + x264 encode + capture, frames dropped and encode lag.
- **A third-party program: Kyber remote desktop** (`docs/kyber/`). Kyber is an open-source
  remote-desktop stack: Xvfb capture, pixel conversion, x264, QUIC. Its host side ran on 16 CPUs
  beside synthetic loads, and the client read Kyber's own per-frame metrics, capture to display.
  - **Wins, 1 session.** Aegis beat EEVDF where it was expected to: saturated host, bursts, idle.
  - **A blind spot.** Beside a kernel build confined to the same 16 CPUs, Aegis lost (p99 190 ms
    against 122 ms, 127 stalls per session against 1). Each new `cc1` stays *unknown*, and unknown
    tasks queued ahead of Kyber's *mixed* encoder threads. The churn gate never fired, because the
    build used only 14% of the whole machine. Taking the share over Aegis's own run time
    (ADR 0038) fixed it: p99 64 ms, 5 stalls. The full campaign ladder showed no regression.
  - **An open case: 4 sessions on a saturated host.** Aegis stays behind (p99 395 against
    242 ms; 25 against 32 frames/s). Each session's 16 light conversion threads take latency
    priority ahead of the encoder that limits the frame rate. Capping latency priority for every
    thread above 10% CPU fixes it (176 ms, 42 frames/s), but costs a service chain 80% of its
    throughput, so it remains an option (KYBER-02).
  - **A remote client** at another site (Linux VM, across a relay) kept 58.6–59 frames/s under
    load, against 52–57 for EEVDF, with 2–3× fewer stalls. End-to-end latency was dominated by the
    relay and is not compared.

### 5.7 Other machines
The R1 bundle (`vm/bundle/paper-r1.sh`, same scx binaries) reran the headline scenarios on three more
bare-metal machines, 3 rounds, partial and whole machine (`r1-results.md`):

- **AMD EPYC 8124P** (Zen 4c, 16 cores / 32 threads, 4 L3 instances): Scaleway server, Ubuntu 26.04,
  kernel 7.0.
- **Intel Core i7-13700** (hybrid: 8 P-cores with SMT and 8 E-cores, 24 CPUs): desktop at 42 Paris,
  Ubuntu 26.04 live USB, kernel 7.0.
- **Intel Core i7-12700** (hybrid: 8 P-cores with SMT and 4 E-cores, 20 CPUs): desktop at 42 Paris,
  installed Fedora 41, the distribution's kernel 6.17.

| whole machine, median (EEVDF → Aegis) | EPYC 8124P | i7-13700 | i7-12700 |
|---|---|---|---|
| 8 interactive + N hogs: p99 (µs) | 984 → **14.8** (÷67) | 987 → **6.1** (÷162) | 2,520 → **10.7** (÷235) |
| probe + 2N hogs: p99.9 (µs) | 2,499 → **16.1** (÷155) | 141 → **16.8** (÷8.4)† | 3,079 → **23.5** (÷131) |
| best other scx, interactive p99 (µs) | 1,004 (cosmos) | 994 (flash) | 987 (flash) |
| client/server: requests/s vs EEVDF | −1.6% | −2.4% | −3.4% |
| saturated ping-pong: round trips/s vs EEVDF | −93% | −89% | −85% |

† EEVDF is bimodal on the i7-13700: 2.2–2.6 ms in 3 of the 6 rounds (partial and whole machine),
18–141 µs in the other 3. Aegis stays at 8–27 µs and is lower in every round (partial median ÷242).

- **Latency.** The interactive gain holds on all three machines, by two orders of magnitude, across
  core types, cache layouts, kernels (6.17, 7.0) and distributions. No other scheduler gets below
  ≈1 ms on these two rows.
- **Client/server.** −1.6 to −3.4%, inside the band of §7. On the Intel machines, flash and cosmos
  lose less (+1.1 to −1.7%).
- **Saturated ping-pong.** −85 to −93%. On the Intel machines lavd, rusty, flash and cosmos lose as
  much (−83 to −88%), which points to the mechanism cost of §6.
- **Probe tail during ping-pong.** Mixed: EEVDF is lower on the EPYC and the i7-13700, Aegis on the
  i7-12700 (71 against 1,007 µs).
- **Not covered.** No arm64 bare metal and no kernel-build scenario. The EPYC run used an earlier
  bundle, before ADR 0038, whose gate none of these scenarios triggers.

The 15-distribution VM matrix
already shows the loader and the S2 gain on Arch, Fedora, Ubuntu, Debian, openSUSE, NixOS and
others, x86-64 and arm64 (`vm/results/20261113T235107Z`).

### 5.8 Ablation and sensitivity
Every rule of the default was added by an ADR that required no regression on the full campaign.
The in-kernel port gives a clean ablation (KERN-01, `vm/results/20261123T164315Z-kfair-ablation`):
on a build + interactive mix (W9), switching off the churn gate takes p99 from 141 to 427 µs, the
latency cap to 200 µs, automatic background to 196 µs (and hackbench +13%), the unknown preemption
to 182 µs. **Sensitivity** (R5, `docs/paper/r4-r5-results.md`): ±50% on seven thresholds (classifier
window, slice, LAT timer, churn gate, latency cap and its gate, batch lag), 3 paired rounds each.
Throughput stays within ±2% for every variant; the window has a cliff above its value (150 ms: probe
p99.9 +83%, probe during a build ×4, short tasks classified too late); the others sit on a plateau.
The one parameter with a better value was the slice: 10 ms removed the game's simulation stutters
under load with no cost elsewhere, and became the default before the frozen campaigns (ADR 0037).

### 5.9 Fairness and conformance
Aegis keeps `nice` weights exactly (FAIR-03) and honours `SCHED_IDLE` and cgroup weights; Jain's
index over 48 hogs is 1.00 (EEVDF 0.993).

### 5.10 Overhead
| cost | value | source |
|---|---|---|
| BPF time per wakeup (`dispatch`, saturated client/server) | 433 ns (734 before Phase 41) | `phase-41.md`, `bpf_stats` |
| BPF `dispatch` on an idle CPU | 117 ns per call (1,101 before ADR 0027) | `phase-41.md` |
| loader (user space) | 0.63% of one CPU (one 4.4 ms pass per second) | `phase-41.md` |
| package power, idle machine | 18.1 W vs 18.7 W EEVDF (level) | `20261119T063132Z-phase32-energy` |
| median wakeup when nothing contends | +0.5 to 3 µs (the sched_ext path) | Phase 29, Table 1 |
| energy per request, lightly loaded server | +9% | Phase 33, §7 |

### 5.11 Against BORE (in-kernel, VM)
BORE [BORE] 7.0.0 on v7.3.5, in the same VM harness and night as the in-kernel Aegis (16 vCPU, 3 rounds; each
ratio against the EEVDF of its own kernel; `vm/results/20261124T230432Z-kfair-bore`, `231917Z-kfair-b8`,
`docs/paper/r6-bore.md`). BORE is the strongest competitor measured, and wins one case outright:
interactive threads beside a stream of short-lived tasks (W9, the build pattern) reach 35 µs at p99
under BORE against 526 µs for Aegis in the kernel and ~970 µs through sched_ext; its burst score
penalises the short tasks as they fork, the case Aegis's classifier sees too late (§7). Aegis wins
the worst wakeups under oversubscription (probe p99.9 with 2N hogs 14–15 µs against 159 µs) and
message passing (during hackbench BORE makes the probe's tail worse than EEVDF, +67%; Aegis −81% in
the kernel). On a typical interactive load both are ~100× better than EEVDF (8.7 and 10 µs).
BORE keeps client/server throughput and costs least on hackbench (+12% against +20%), but costs at
light load (p99 +63% with N/2 hogs). No single winner; a VM result, directions rather than
bare-metal magnitudes.

## 6. Where the costs come from
Aegis's throughput loss on client/server stacks (−2.9% to −3.8%) could come from its policy or from
sched_ext itself. Two controls separate them (Phase 42): `scx_null`, a sched_ext scheduler that
only forwards tasks to the global queue, and `scx_nullsel`, which also picks the idle CPU like the
fair class. Both lose 3–4% on the same stacks: the cost is the sched_ext wakeup path (an extra
BPF round trip and DSQ hand-off per wakeup, Figure {fig:path}), present before any policy decision. Conversely, the
same policy ported into the fair class as EEVDF patches (KERN-01, 14 scheduler features, in a VM)
costs −1.4% and −0.6% on the client/server workloads (Figure {fig:cost}) and +3% on hackbench, while keeping the
latency gains (build + interactive p99 2,774 → 146 µs; scx Aegis 977 µs in the same VM). The policy
is cheap; the mechanism is not. Paper 2 is the in-kernel version.

## 7. Limitations
- **Saturated client/server throughput −3 to −4%**, explained in §6.
- **Lock-holder inversion.** Background threads that hold a lock shared with the latency path are
  demoted with it; in SERVER-02 L1, requests within SLO fall from 96% to 11%. A server option limits
  it (61%); a lock-aware fix is open.
- **Energy on a lightly loaded server:** +9% per request (idle power is level).
- **Median latency** +0.5 to 3 µs when nothing contends.
- **Short CPU-heavy tasks** complete a little slower beside interactive work (−8% completions in
  the in-kernel W9): part of the latency gain is bought from them, by design.
- **Not an upstream candidate as is.** The in-kernel version adds ~830 lines to `fair.c` (16,000
  lines), as much as BORE (822), which was never merged; the obstacle is not size but nature:
  classification heuristics and 106 parameters, where EEVDF replaced heuristics with a provable
  algorithm. sched_ext is Aegis's natural home; a single isolated mechanism could be proposed,
  measured on several machines.
- **Game simulation under the heaviest load** finishes ~12% later than under EEVDF (0 A.D. replay
  beside 48 hogs, turn p99 +59%), while rustland, lavd and cosmos finish 27–38% earlier. The 10 ms
  slice removed most of its stutters (turns over 50 ms 58 → 7 in ADR 0037, 6 in the frozen
  campaign, EEVDF 4), but the main loop still waits behind batch slices longer than EEVDF's 3 ms.
- **Saturated ping-pong.** On pure wakeup ping-pong (4N threads, no work between wakeups), Aegis
  delivers 86–93% fewer round trips than EEVDF (3900X and EPYC).
  - Most of it is the sched_ext mechanism: `scx_null`, which schedules nothing itself, already
    loses 78% on the 3900X.
  - Aegis's policy adds 38% on top, more than lavd or rustland.
  - Hackbench and the client/server chains do not show it (`r1-results.md`).
- **Partial mode** in the main campaigns; whole-machine campaigns confirm the direction.

**Threats to validity.** One main machine (mitigated by three more bare-metal machines, §5.7, and the VM matrix); synthetic
interactive models (mitigated by real games, inference and the desktop mix; no human perception
study); Aegis was developed on these benchmarks (mitigated by the no-regression rule, workloads
added after tuning: server, inference, Cyberpunk, Steam Deck, streaming, and by reporting negative
results); campaigns span 7.2.11 and 7.3.5 (the `paper-v1` set reruns on 7.3.5).

## 8. Negative results
Ideas that measured worse and were dropped, each with its campaign: burst prediction (Phase 05);
online auto-tuning (Phase 14); a learned decision tree (Phase 15); local yield (livelock);
three drain criteria; LLC-local dispatch (Phases 10, 12); cache-spread placement; a
critical-path CPU loan (`--cp-loan`, ADR 0034); four hackbench-specific leads; learned gates and
hold times (Phase 42); and a whole scenario: one-PC streaming (game + live x264 on the same
machine, STREAM-00), where no scheduler, Aegis included, had anything to fix on a 24-thread machine
(encoder never late, game frames equal under EEVDF, Aegis and lavd). We report them because the space of plausible scheduler heuristics is large
and most of it does not survive measurement.

## 9. Related work
**Classic policies.** FIFO, round robin, shortest job first, multi-level feedback queues, and
lottery and stride scheduling [Arpaci-Dusseau 23] each trade response time against throughput or
fairness. We implement nine of them as sched_ext schedulers and use them as baselines. Multi-level
feedback is the closest ancestor: it too infers interactivity from behaviour. Aegis keeps that
idea but measures it per 500 ms window, checks it against ground truth (Table 3), and bounds the
damage of its mistakes.

**Fair-share scheduling in Linux.**
- EEVDF [Stoica 95] replaced CFS's task selection in Linux 6.6. The fair class's load balancer,
  whose bugs once left cores idle while work waited [Lozi 16], was kept.
- Both are deliberately free of workload heuristics: CFS was designed to have "no heuristics
  whatsoever" [CFS doc].
- Out-of-tree patch sets such as BORE [BORE] add one burst heuristic to EEVDF; latency-nice
  [latency-nice] let applications declare a latency preference, and was never merged.

Aegis is the opposite design point: a set of explicit, individually measured heuristics (one ADR
each). It runs beside EEVDF through sched_ext and, in its kernel form, inside it (§5.11 compares
it with BORE).

**Pluggable scheduling.** ghOSt [ghOSt] and Syrup [Syrup] delegate decisions to user space or
to per-application policies. Enoki [Enoki] and Plugsched [Plugsched] make kernel
schedulers faster to develop or update live, and Skyloft [Skyloft] schedules in user space at
microsecond scale. sched_ext (Linux 6.12) [sched_ext] made BPF schedulers a mainline mechanism, and its
collection [scx] (lavd, bpfland, flash, rusty, cosmos, p2dq, rustland) is our main comparison. These
works provide mechanisms, or policies tuned for one workload. Aegis contributes a general-purpose
policy, evaluated against seven of those schedulers on the same harness. It also measures what the
mechanism itself costs (§6 and the `scx_null` control of §7).

**Microsecond data planes.** Shinjuku [Shinjuku], Caladan [Caladan] and Concord [Concord] solve
the same tension between tail latency and throughput, with preemption at microsecond granularity
(Shinjuku), fast core reallocation at microsecond timescales (Caladan), or a cooperative runtime
with a dispatcher core (Concord). All three require their own runtime and cores it controls. Aegis targets unmodified
applications on a shared general-purpose machine.

**Interactivity detection and declared classes.**
- Linux's O(1) scheduler had an interactivity estimator, removed in 2.6.23 for CFS [Linux 2.6.23].
- MuQSS, out of tree, kept a simple deadline design with essentially one tunable, the
  round-robin interval [MuQSS].
- Commercial systems ask developers to declare intent: Apple's QoS classes [Apple QoS], Windows
  EcoQoS [EcoQoS].
- Counter-based classification has been used to share caches [LFOC, LFOC+].

Aegis infers classes online, without declarations. Unlike the O(1) estimator, it gates its own
misclassifications at scale: churn gate, latency cap, automatic background (§3.4).

**Concurrent 2026 work.** UFS [Bilodeau-Savaria 26] is a selectively unfair sched_ext scheduler
for mixed database workloads. MorphSched [MorphSched] generates sched_ext schedulers with a language model. A
study measures cgroup and `SCHED_IDLE` isolation [Arpaci-Dusseau A. 26], and an EEVDF fix
re-arms hrtick on repick [Kaushik 26]. Aegis differs from the first two by needing neither
application knowledge nor offline generation. The last two are baselines or fixes it can sit
beside (§5, manual tuning).

## 10. Conclusion
An online classifier plus a small class-driven policy recovers, without any configuration, the
latency that hand-tuned EEVDF gets on simple mixes, and much more on mixes that change too fast
for static rules: builds, message passing, desktops, games beside batch work. Its throughput cost
belongs to the sched_ext mechanism, not to the policy. Paper 2 will measure the in-kernel version
(`linux-aegis`) on bare metal and turn the classes into declarative, per-role profiles.

## Author's note and use of AI tools
AEGIS started from a one-line personal question: could a scheduler observe what a process does
and assign it to a different policy accordingly? The author, a self-taught programmer and a student at 42 Paris, carried out
the work alone, from the first sched_ext prototype to the campaigns reported here; the design
moved from that first idea of prediction to the online classification of §3 through many
measured and rejected variants (§8). AI coding agents were used extensively and openly
as prototyping tools: most of the code, the benchmark harnesses, the literature search and the
editing of this text were produced with them. The author set the research questions and the
hypotheses, decided which variants to keep or drop on the measurements, analysed the raw data, and checked
every claim with reproducible tests in several environments (the VM matrix of distributions and
kernels, and four bare-metal machines). The author is responsible for every interpretation and conclusion. We consider the contribution
to be the ideas and the measured results, not the way the code was typed; what matters is that
they can be checked: every number in this paper comes from a campaign whose raw data, scripts and
code are released with the artefact, and the R1 bundle reruns the headline measures on any
machine with sched_ext.

## Artefact
- Code, scripts and the sources of this paper: https://github.com/moha-bekh/AEGIS (tag `paper-v1`);
  `docs/reproduce.md` rebuilds every campaign.
- Project site, with the results, the journal and the diagrams of this paper: https://aegis.devutils-org.com
- Summary page on DevUtils: https://devutils-org.com/tools/aegis/
- Raw campaigns: archive on Zenodo, DOI to be added before submission.
- The R1 bundle (`vm/bundle/paper-r1.sh`) runs the headline measures on any machine with sched_ext.

## References
> Every entry was checked on 2026-12-23 against the publisher's record (DOI / Crossref), the authors' PDF, the arXiv page or the primary mailing-list archive; the log of that check is `docs/paper/references-audit.md`.

- [Apple QoS] Apple. *Prioritize Work with Quality of Service Classes*, Energy Efficiency Guide for iOS Apps, 2016. https://developer.apple.com/library/archive/documentation/Performance/Conceptual/EnergyGuide-iOS/PrioritizeWorkWithQoS.html
- [Arpaci-Dusseau A. 26] Anna Arpaci-Dusseau. *Benchmarking Linux CGroup and Schedule Idle*. arXiv:2611.23655, November 2026.
- [Arpaci-Dusseau 23] Remzi H. Arpaci-Dusseau, Andrea C. Arpaci-Dusseau. *Operating Systems: Three Easy Pieces*. Arpaci-Dusseau Books, version 1.10, November 2023. https://pages.cs.wisc.edu/~remzi/OSTEP/
- [Bilodeau-Savaria 26] Carl-Elliott Bilodeau-Savaria, Jan Kristof Nidzwetzki, Stefanie Scherzinger, Bettina Kemme. *Unfair by design: eBPF-based scheduling of mixed database workloads*. arXiv:2605.02377, May 2026.
- [BORE] Masahito Suzuki. *BORE (Burst-Oriented Response Enhancer)*. https://github.com/firelzrd/bore-scheduler, since 2021.
- [Caladan] Joshua Fried, Zhenyuan Ruan, Amy Ousterhout, Adam Belay. *Caladan: Mitigating Interference at Microsecond Timescales*. OSDI 2020, pp. 281–297.
- [CFS doc] *CFS Scheduler*. Linux kernel documentation, https://docs.kernel.org/scheduler/sched-design-CFS.html (§4).
- [Concord] Rishabh Iyer, Musa Unal, Marios Kogias, George Candea. *Achieving Microsecond-Scale Tail Latency Efficiently with Approximate Optimal Scheduling*. SOSP 2023. DOI 10.1145/3600006.3613136.
- [EcoQoS] Microsoft. *Quality of Service*, Win32 documentation (EcoQoS, `SetProcessInformation` / `SetThreadInformation`). https://learn.microsoft.com/windows/win32/procthread/quality-of-service
- [Enoki] Samantha Miller, Anirudh Kumar, Tanay Vakharia, Ang Chen, Danyang Zhuo, Thomas Anderson. *Enoki: High Velocity Linux Kernel Scheduler Development*. EuroSys 2024, pp. 962–980. DOI 10.1145/3627703.3629569 (preprint: *Agile Development of Linux Schedulers with Ekiben*, arXiv:2306.15076).
- [ghOSt] Jack Tigar Humphries, Neel Natu, Ashwin Chaugule, Ofir Weisse, Barret Rhoden, Josh Don, Luigi Rizzo, Oleg Rombakh, Paul Turner, Christos Kozyrakis. *ghOSt: Fast & Flexible User-Space Delegation of Linux Scheduling*. SOSP 2021, pp. 588–604. DOI 10.1145/3477132.3483542.
- [Kaushik 26] Shubhang Kaushik. *Restoring Fair Hrtick Re-arming After Same-Task Repicks in the Linux EEVDF Scheduler*. arXiv:2611.19893, November 2026.
- [latency-nice] Vincent Guittot. *Add latency priority for CFS class*, LKML patch series, March 2022 to v12 (February 24, 2023), building on Parth Shah, *Introduce per-task latency_nice for scheduler hints*, LKML, v1 (November 2019) to v5 (February 2020). Not merged.
- [LFOC] Adrián García-García, Juan Carlos Sáez, Fernando Castro, Manuel Prieto-Matías. *LFOC: A Lightweight Fairness-Oriented Cache Clustering Policy for Commodity Multicores*. ICPP 2019. DOI 10.1145/3337821.3337925; arXiv:2402.07578.
- [LFOC+] Juan Carlos Saez, Fernando Castro, Graziano Fanizzi, Manuel Prieto-Matias. *LFOC+: A Fair OS-level Cache-Clustering Policy for Commodity Multicore Systems*. IEEE Transactions on Computers 71(8):1952–1967, 2022. DOI 10.1109/TC.2021.3112970; arXiv:2402.07693.
- [Linux 2.6.23] *Linux 2.6.23*. kernelnewbies.org/Linux_2_6_23, released October 9, 2007.
- [Lozi 16] Jean-Pierre Lozi, Baptiste Lepers, Justin Funston, Fabien Gaud, Vivien Quéma, Alexandra Fedorova. *The Linux Scheduler: A Decade of Wasted Cores*. EuroSys 2016. DOI 10.1145/2901318.2901326.
- [MorphSched] Yifan Zhang, Hengxuan Lou, Xinkui Zhao, Rengrong Xiong, Naibo Wang, Chang Liu, Guanjie Cheng, Shuiguang Deng, Jianwei Yin. *MorphSched: Workload-Aware Adaptive Scheduler Generation for Linux*. arXiv:2611.08509, 2026.
- [MuQSS] Con Kolivas. *[ANNOUNCE] Multiple Queue Skiplist Scheduler version 0.120*. LKML, October 29, 2016.
- [Plugsched] Teng Ma, Shanpei Chen, Yihao Wu, Erwei Deng, Zhuo Song, Quan Chen, Minyi Guo. *Efficient Scheduler Live Update for Linux Kernel with Modularization*. ASPLOS 2023, pp. 194–207. DOI 10.1145/3582016.3582054.
- [sched_ext] *Extensible Scheduler Class*. Linux kernel documentation, https://docs.kernel.org/scheduler/sched-ext.html (merged in Linux 6.12, kernelnewbies.org/Linux_6.12).
- [scx] sched-ext/scx scheduler collection, tag v1.1.4 (October 2026). https://github.com/sched-ext/scx
- [Shinjuku] Kostis Kaffes, Timothy Chong, Jack Tigar Humphries, Adam Belay, David Mazières, Christos Kozyrakis. *Shinjuku: Preemptive Scheduling for µsecond-scale Tail Latency*. NSDI 2019, pp. 345–360.
- [Skyloft] Yuekai Jia, Kaifu Tian, Yuyang You, Yu Chen, Kang Chen. *Skyloft: A General High-Efficient Scheduling Framework in User Space*. SOSP 2024, pp. 265–279. DOI 10.1145/3694715.3695973.
- [Stoica 95] Ion Stoica, Hussein Abdel-Wahab. *Earliest Eligible Virtual Deadline First: A Flexible and Accurate Mechanism for Proportional Share Resource Allocation*. TR-95-22, Department of Computer Science, Old Dominion University, 1995 (revised January 1996). https://people.eecs.berkeley.edu/~istoica/papers/eevdf-tr-95.pdf
- [Syrup] Kostis Kaffes, Jack Tigar Humphries, David Mazières, Christos Kozyrakis. *Syrup: User-Defined Scheduling Across the Stack*. SOSP 2021, pp. 605–620. DOI 10.1145/3477132.3483548.
