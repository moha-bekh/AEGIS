# AEGIS: An Empirical Study of Adaptive, Workload-Aware CPU Scheduling on Linux

> **Draft 0, 2026-11-23.** Full text with today's numbers. Every number is provisional until
> the `paper-v1` campaigns (10 rounds, bootstrap CIs, R2/R3 of `v1-readiness.md`) replace it;
> `[R1]`, `[R5]`, `[R6]` mark sections that wait for a campaign. Sources are given as campaign
> ids under `benchmarks/results/` or `vm/results/`.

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
nine textbook policies. During a kernel build, the p99 wakeup latency of interactive threads falls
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

sched_ext (Linux 6.12) lets a BPF program replace the scheduling policy at run time, with a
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
in 10 s (`20261123T102115Z-phase06`). The median is fine; the tail is not.

## 3. Design

### 3.1 Observation
For each task, the callbacks `runnable`, `running`, `stopping` and `quiescent` measure, over
100 ms windows: the share of its own time spent on the CPU (excluding time waiting to run), the
wakeup rate, the mean burst length (time on the CPU between two blocks, the open burst included)
and the share of blocked time spent in uninterruptible (D) sleep. Each window updates integer
exponential moving averages, `e ← e + α(x − e)` with α = 0.5 per window (scaled by the window's
actual length); burst lengths are averaged in a piecewise-linear log2 domain so that one 100 ms
burst does not swamp a hundred 50 µs ones. No floating point, no user-space round trip.

### 3.2 Classification
Fixed rules over the averages (ADR 0009 r3) decide among five classes:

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

### 3.3 Policy
- **Placement (`select_cpu`).** At low load, wakeups are packed on a few whole cores (ADR 0025);
  otherwise the previous CPU if idle (cache), then any idle core. The synchronous-wakeup hint
  ("take my CPU, I am going to sleep") is trusted only from wakers that, in 75% of their recent
  sync wakeups, did block within 50 µs (ADR 0015, 0019). A task that finds an idle CPU goes
  straight to it.
- **Wakeup preemption (`enqueue`).** With no idle CPU, a latency-class or unknown task, or a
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
- **Choosing (`dispatch`).** LAT first, but after 4 LAT picks in a row a waiting BATCH task is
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
- **Churn gate** (ADR 0035). Tasks that live less than 300 ms never leave *unknown*, and unknown
  tasks preempt: a stream of 50 ms tasks starved 24 hogs to 9% of their share (FAIR-05). While
  unknown tasks use more than 15% of the machine for two windows in a row, an unknown task whose
  open burst reaches 5 ms is sent to BATCH. Hogs' share error 92% → 10%.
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
`amd-pstate-epp` powersave / balance_performance. `[R1]` adds an Intel hybrid desktop, an Intel
Xeon server and an ARM server.

**Rounds and statistics.** Each campaign runs every configuration in each round, with the order
rotated by one per round; we report the median and [min..max] of 3 rounds (10 rounds with
bootstrap 95% CIs for the headline results, `[R2]`). A difference is called better or worse only
if it exceeds max(10%, relative spread of either side).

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
sched_ext schedulers from scx 1.1.4 (lavd, bpfland, flash, rusty, cosmos, p2dq, rustland) at
defaults and in their loader's documented gaming / low-latency modes `[R4]`; scx_layered for the
server; nine textbook policies implemented as sched_ext schedulers (FIFO, RR, SJF, MLFQ, stride,
lottery, CFS-2.6, BFS, EDF; Phase 35); BORE `[R6]` and CFS in a VM.

**Independent measurement.** Latencies come from the workloads themselves, never from Aegis's
counters. An external tracer (kernel tracepoints and PMU) confirms rankings in separate runs.

## 5. Evaluation

### 5.1 Latency under saturation (Table 1)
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

### 5.2 Real applications (Table 2)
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

### 5.3 The ranking (Figure 3)
Whole machine under each scheduler (switch-all), 12 measures (6 latency, 6 throughput), each the
ratio to EEVDF capped at ×10, combined by geometric mean. Aegis scores 2.23 (latency ×4.54,
throughput ×1.09); the next are flash 1.08 and EEVDF 1.00, then bpfland 0.99
(`20261123T113831Z-phase06`, `121910Z-phase09`; 432 runs, 0 failures). The nine textbook policies
all score below EEVDF: each optimises one axis and pays on the other (Phase 35, VM). The scx
loader's own gaming and low-latency modes for lavd and bpfland (R4, `20261124T030745Z-phase06`,
`033934Z-phase09`) leave their latency where the defaults are (lavd 4–10 ms, bpfland ~1 ms at p99
against 10–40 µs for Aegis); bpfland's low-latency mode only recovers its client/server throughput.

### 5.4 Server
Service chain under contention (SERVER-02, whole machine, against EEVDF and the seven scx
schedulers, `20261123T205236Z-server02`). With an open load at 50% of capacity plus 2N batch hogs
(V5), 97.5% of requests meet their 1 ms SLO under Aegis; the best scx scheduler (cosmos) reaches
7.6%, EEVDF 0.01%. With two tenants (M1, M2) Aegis keeps 97.6–97.7% against at most 20% for any
other scheduler; at 80% load (V4) it drops 6.9% of requests against 38–93%. scx_layered, configured
by hand with explicit layers, reaches 98.8% (SERVER-07). The price: closed-loop throughput alone
−4.1% (V1) and −6.0% (V2 TCP), and 7–8% of the batch tenant's throughput.

### 5.5 LLM inference
vLLM serving a small model on the GPU beside CPU hogs, whole machine (`20261123T214502Z-inf03`). With
96 hogs, time to first token p50 is 119 ms under EEVDF and 36.1 ms under Aegis, its unloaded level
(35.1 ms); the best scx schedulers reach 40–42 ms (rustland, cosmos) and two are worse than EEVDF
(flash 160 ms, p2dq 230 ms). Time per output token p50 11.1 → 4.55 ms, inter-token p99 64.7 →
17.4 ms; the hogs' throughput is the same under every scheduler (±4%). An earlier campaign with
Llama-3.2-3B (INF-03, `20261120T130952Z-inf03`) gives the same ordering against EEVDF with nice 19
(41 ms) and lavd (57 ms).

### 5.6 Games and streaming
- **Cyberpunk 2077** built-in benchmark beside 48 hogs (`20261121T155620Z-cp2077`): EEVDF 25.7 FPS,
  1% low 4.4, frame p99 228 ms; Aegis 75.1 FPS (its unloaded level), 1% low 45.3, p99 22 ms; the
  hogs give up 23% of their throughput.
- **0 A.D.** against the seven scx schedulers, whole machine (`20261123T225035Z-gaming03`): beside
  24 hogs, 1% low FPS 32.7 under EEVDF and 59.8 under Aegis, in the leading group with flash (60.2)
  and rustland (59.8); beside a kernel build, 31.0 → 52.6 (best). lavd has the fastest simulation
  replays. Alone and beside 48 hogs, Aegis's replay is 5–8% slower than EEVDF's (§7).
- **Steam Deck** (Zen 2 APU, 8 threads): Gate A and Phase 06 pass; probe p99.9 at 2N ÷27 to ÷83 against EEVDF (`steam-deck.md`).
- **Streaming on one PC** `[STREAM-00]`: game + x264 encode + capture, frames dropped and encode lag.

### 5.7 Other machines `[R1]`
Probe + 2N, interactive + N, ping-pong, client/server and (optionally) a kernel build, on each
machine, eevdf vs Aegis vs every scx scheduler found; table to come. The 15-distribution VM matrix
already shows the loader and the S2 gain on Arch, Fedora, Ubuntu, Debian, openSUSE, NixOS and
others, x86-64 and arm64 (`vm/results/20261113T235107Z`).

### 5.8 Ablation and sensitivity `[R5]`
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
BPF time per scheduling event: 433 ns per wakeup in dispatch after Phase 41; the loader takes 0.63%
of one CPU. Idle power is level with EEVDF (ADR 0027); a lightly loaded server costs +9% energy per
request (§7).

## 6. Where the costs come from
Aegis's throughput loss on client/server stacks (−2.9% to −3.8%) could come from its policy or from
sched_ext itself. Two controls separate them (Phase 42): `scx_null`, a sched_ext scheduler that
only forwards tasks to the global queue, and `scx_nullsel`, which also picks the idle CPU like the
fair class. Both lose 3–4% on the same stacks: the cost is the sched_ext wakeup path (an extra
BPF round trip and DSQ hand-off per wakeup), present before any policy decision. Conversely, the
same policy ported into the fair class as EEVDF patches (KERN-01, 14 scheduler features, in a VM)
costs −1.4% and −0.6% on the client/server workloads and +3% on hackbench, while keeping the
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
- **Game simulation under the heaviest load** finishes ~14% later than under EEVDF (0 A.D. replay
  beside 48 hogs). Its stutters are gone since the 10 ms slice (turns over 50 ms 58 → 7, EEVDF 4,
  ADR 0037), but the main loop still waits behind batch slices longer than EEVDF's 3 ms.
- **Partial mode** in the main campaigns; whole-machine campaigns confirm the direction.

**Threats to validity.** One main machine (mitigated by `[R1]` and the VM matrix); synthetic
interactive models (mitigated by real games, inference and the desktop mix; no human perception
study); Aegis was developed on these benchmarks (mitigated by the no-regression rule, workloads
added after tuning: server, inference, Cyberpunk, Steam Deck, streaming, and by reporting negative
results); campaigns span 7.2.11 and 7.3.5 (the `paper-v1` set reruns on 7.3.5).

## 8. Negative results
Ideas that measured worse and were dropped, each with its campaign: burst prediction (Phase 05);
online auto-tuning (Phase 14); a learned decision tree (Phase 15); local yield (livelock);
three drain criteria; LLC-local dispatch (Phases 10, 12); cache-spread placement; a
critical-path CPU loan (`--cp-loan`, ADR 0034); four hackbench-specific leads; learned gates and
hold times (Phase 42). We report them because the space of plausible scheduler heuristics is large
and most of it does not survive measurement.

## 9. Related work
*(Full draft in `related-work.md`; ≈1 page.)* Fair-share scheduling: EEVDF [Stoica 95], CFS and its
load-balancing pitfalls [Lozi 16], BORE and latency-nice. Pluggable scheduling: ghOSt [SOSP 21],
Syrup [SOSP 21], Enoki [EuroSys 24], Ekiben, Plugsched [ASPLOS 23], Skyloft [SOSP 24], and
sched_ext with its scheduler collection; Aegis differs by an explicit classifier measured against
ground truth and an ADR-backed policy. Microsecond data planes (Shinjuku, Caladan, Concord) solve
the same latency/throughput tension on dedicated cores; Aegis targets unmodified applications on
general-purpose machines. Interactivity estimation: the O(1) scheduler's sleep average, BFS/MuQSS,
OS QoS classes.

## 10. Conclusion
An online classifier plus a small class-driven policy recovers, without any configuration, the
latency that hand-tuned EEVDF gets on simple mixes, and much more on mixes that change too fast
for static rules: builds, message passing, desktops, games beside batch work. Its throughput cost
belongs to the sched_ext mechanism, not to the policy. Paper 2 will measure the in-kernel version
(`linux-aegis`) on bare metal and turn the classes into declarative, per-role profiles.

## Artefact
Tag `paper-v1`; `docs/reproduce.md`; raw campaigns (Zenodo DOI); the R1 bundle
(`vm/bundle/paper-r1.sh`) runs the headline measures on any machine with sched_ext.
