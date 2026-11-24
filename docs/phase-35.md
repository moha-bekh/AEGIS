# Phase 35 — Aegis against textbook schedulers and older Linux schedulers

> 2026-11-18. User request: test Aegis against previous Linux schedulers and the textbook ones
> (OSTEP: FIFO, round-robin, MLFQ…). Measurements in the distroproof VM (4 vCPUs, QEMU/KVM
> on the `test-host` host), 3 rounds, medians. Host measurements (§ 4) came later, once the
> sudoers line for `scx-textbook` was installed.

## 1. Design

### Textbook policies, rewritten in sched_ext (`scx-textbook`)
One BPF object (`scheduler/bpf/textbook.bpf.c`) and one loader
(`scheduler/userspace/src/bin/scx-textbook.rs`). Partial mode only, with the same strict checks
as Aegis (`SCX_OPS_SWITCH_PARTIAL` read from the kernel BTF, check after attach).
In every policy, an idle CPU found at wakeup takes the task immediately.

| policy | reference | implemented model |
|---|---|---|
| `fifo` | OSTEP ch. 7 | one queue, no preemption; 1 s safety slice (otherwise the 30 s watchdog ejects) |
| `rr` | OSTEP ch. 7 | one queue, 10 ms quantum |
| `sjf` | OSTEP ch. 7, Silberschatz | predicted burst (exponential average, α = 1/2), no preemption, aging: key = arrival + 8 × predicted burst |
| `mlfq` | OSTEP ch. 8 | 8 levels, quantum 2 ms << level, demotion when the level's allotment is used up (rule 4), arrival at the top (rule 3), global boost every second (rule 5), preemption of a lower level (rule 1) |
| `lottery` | OSTEP ch. 9 | winner drawn at random, weighted by tickets (= `nice` weight) |
| `stride` | OSTEP ch. 9 | pass += time × 100 / tickets; at wakeup, never behind the global pass; no preemption |
| `cfs` | Linux 2.6.23 to 6.5 | vruntime, wakeup credit (`min_vruntime − latency/2`), slice = max(latency / nr, min granularity), wakeup preemption beyond the wakeup granularity; tunables × (1 + log2 min(ncpu, 8)) as in the kernel |
| `o1` | Linux 2.6.0 to 2.6.22 | 40 static levels ± 5 of bonus (`sleep_avg`), active and expired arrays, slice by `nice` (100 ms at nice 0), interactive tasks stay in the active array unless starvation, priority preemption |
| `bfs` | Con Kolivas, 2009 | one queue sorted by virtual deadline = now + 6 ms × ratio(`nice`), preemption of the task with the latest deadline |

These are **models**, not the historical code. They run on the sched_ext machinery
(global DSQs, no per-CPU queues and no load balancing). The emulated CFS and O(1) therefore do not
reproduce everything of their originals. This is why the real CFS is measured separately (§ 3).

Load check: all 9 policies pass the BPF verifier of kernel 7.3. Lottery
needed two fixes: no loop counter, and the raw weight, so that the
verifier converges.

### The real Linux schedulers
- **EEVDF**: Arch guest kernel (7.3.4) and Debian 13 (6.12).
- **CFS**: Debian 12 (6.1.0-56), the last CFS in a major distribution. Debian 12 and 13 have the
  same kernel configuration for what matters here: `HZ=250`, `voluntary` preemption,
  `NO_HZ_FULL`, `SCHED_AUTOGROUP`. The Debian 12/13 pair therefore isolates CFS against EEVDF.
- **O(1)** (2.6.22): impossible to boot with a modern userspace; only the model is measured.

### Bench (`vm/tb-run.sh`, `vm/tb-guest.sh`, `vm/tb-summary.py`)
- **S1**: wakeup probe (1 ms period, 1 ms jitter) and 2N hogs.
- **S2**: 8 interactive threads and N hogs.
- **H**: 4N ping-pong pairs (bursts of 5 to 50 µs) and the probe.

Duration 6 s, N = 4 vCPUs. The measured tasks and the hogs are `SCHED_EXT` for Aegis and `scx-textbook`
(`chrt -e 0`), and `SCHED_OTHER` for the native scheduler.

## 2. Results: the textbook policies (Arch 7.3, `20261118T132440Z-tb-full`)

| scheduler | S1 probe p50 | S1 p99 | S1 p99.9 | S2 interactive p99 | H probe p99 | H round trips | hogs throughput |
|---|---|---|---|---|---|---|---|
| EEVDF (native) | 3.2 µs | 7.6 µs | 1,310 µs | 1,955 µs | 186 µs | **64.6 k/s** | 1.79 M/s |
| **Aegis** | 3.8 µs | **6.9 µs** | **10.1 µs** | 267 µs | 30 µs | 59.5 k/s | 1.79 M/s |
| FIFO | 1.0 s | 2.0 s | 2.0 s | 974 ms | 142 µs | 59.8 k/s | 1.79 M/s |
| SJF (aging) | 1.0 s | 2.0 s | 2.0 s | 975 ms | 29 µs | 59.4 k/s | 1.79 M/s |
| round-robin 10 ms | 13.9 ms | 19.9 ms | 20.0 ms | 10.8 ms | 142 µs | 59.9 k/s | 1.73 M/s |
| lottery | 10.3 ms | 49.9 ms | 59.0 ms | 19.9 ms | 563 µs | 56.6 k/s | 1.73 M/s |
| stride | 3.0 ms | 11.0 ms | 16.9 ms | 10.3 ms | 31 µs | 59.8 k/s | 1.73 M/s |
| MLFQ | 6.7 µs | 13 µs | 137 ms | **164 µs** | **20 µs** | 59.1 k/s | 1.79 M/s |
| CFS (model) | 7.3 µs | 50 µs | 7.8 ms | 452 µs | 29 µs | 56.3 k/s | 1.79 M/s |
| O(1) (model) | 7.2 µs | 12 µs | 15.8 µs | **18 µs** | 39 µs | 55.0 k/s | 1.79 M/s |
| BFS (model) | 10 µs | 8.8 ms | 9.9 ms | 3.3 ms | 262 µs | 53.8 k/s | 1.79 M/s |

No ejection in 99 loads.

Reading:
- **FIFO and SJF** show the textbook convoy effect: an interactive task waits behind
  computations that never yield (here, the 1 s safety slice), hence 1 to 2 s.
  SJF's burst estimate is useless when the CPU is never released.
- **Round-robin, lottery, stride**: the latency is about one quantum per queued task (10 to
  20 ms). Lottery adds randomness on top (p99 50 ms).
- **MLFQ** does what OSTEP promises: short tasks stay at the top and go first
  (interactive p99 164 µs, better than Aegis). But the global boost every second puts
  the hogs back at the top, and the probe then waits for whole quanta: p99.9 of 137 ms.
- **O(1)** is the best on interactive (18 µs): the sleep bonus gives interactive
  tasks strict priority, and preemption is immediate. It loses 15% on
  ping-pong, and its S1 tail (15.8 µs) stays at Aegis's level.
- **Aegis** has the best tail under saturation (S1 p99.9 of 10 µs) and the best p99, with
  hogs throughput intact. It is beaten on S2 interactive by O(1) and MLFQ (267 µs against 18
  and 164). This finding opened the lead in § 5.

## 3. Results: CFS against EEVDF, the real ones (`20261118T133905Z-tb-native`)

| kernel (scheduler) | S1 p99 | S1 p99.9 | S2 interactive p99 | H probe p99 | H round trips |
|---|---|---|---|---|---|
| Debian 12, 6.1 (**CFS**) | 5.3 µs | **8.9 µs** | **247 µs** | **5.4 µs** | 64.9 k/s |
| Debian 13, 6.12 (EEVDF) | 6.2 µs | 4,731 µs | 3,728 µs | 124 µs | 64.6 k/s |
| Arch, 7.3 (EEVDF, `lazy` preemption) | 8.5 µs | 1,505 µs | 1,878 µs | 186 µs | 64.6 k/s |

(The full `tb-full` pass gives the same CFS: S2 229 µs, S1 p99.9 9.9 µs.)

- **Under load, CFS served interactive tasks much better than EEVDF**: 15 times better on S2,
  500 times at the probe's p99.9, with equal kernel configuration. Most likely explanation:
  CFS's sleep credit (`GENTLE_FAIR_SLEEPERS`) and its wakeup preemption handed the CPU
  immediately to a task that had been sleeping. EEVDF places the woken task by its deadline and
  its "lag", without this credit.
- **Aegis recovers CFS's behavior on top of EEVDF**: S1 p99.9 of 10 µs (CFS 8.9) and S2
  267 µs (CFS 247), on a different kernel (Arch 7.3). A direct Aegis-versus-CFS comparison
  on the same kernel is impossible: CFS kernels do not have sched_ext.
- The `scx-textbook` CFS **model** does clearly worse than the real one (S2 452 µs, p99.9
  7.8 ms). Without per-CPU queues and load balancing, part of CFS's behavior cannot be reproduced
  on a global DSQ.

## 4. Results on the host (Ryzen 9 3900X, 24 CPUs, 3 rounds)

Campaigns `20261118T141707Z-phase06` (synthetic, S1 to S6) and `20261118T151322Z-phase09`
(R1, R5 to R9), commit `a48c915`. Prior quick test `20261118T141601Z-phase35-smoke`: all 9
policies load, stop on signal and return the state to `disabled`, with no ejection at all.

| measurement (median) | EEVDF | Aegis | O(1) | MLFQ | CFS model | BFS | RR | stride | lottery | SJF | FIFO |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| S1 probe p99.9, 2N hogs (µs) | 2,249 | **13.9** | 22.6 | 19,746 | 4,644 | 8,008 | 14,921 | 13,445 | 51,021 | 1.0 s | 1.0 s |
| S1 lost periods (out of ~6,660) | 17 | **0** | 133 | 285 | 131 | 1,194 | 6,164 | 2,226 | 6,140 | 7,362 | 7,383 |
| S2 interactive p99 (µs) | 1,160 | 266 | **20.8** | 29.2 | 224 | 2,117 | 8,926 | 9,614 | 10,043 | 402 ms | 833 ms |
| S3 bursts p99 (µs) | 1,191 | 267 | **20.3** | 382 | 186 | 2,322 | 6,250 | 7,885 | 9,878 | 487 ms | 506 ms |
| S5 I/O latency p99 (µs) | 1,418 | 165 | 156 | **152** | 154 | 201 | 2,054 | 3,984 | 3,997 | 352 ms | 545 ms |
| S6 2 MiB walk (µs, cache) | **32.8** | 41.9 | 95.4 | 89.0 | 95.9 | 96.6 | 152 | 140 | 130 | 130 | 136 |
| R1 compilation (s) | 29.0 | 27.7 | 27.4 | 27.3 | 27.5 | 29.1 | 27.6 | 28.4 | 27.6 | 26.5 | **26.3** |
| R1 interactive p99 (µs) | 3,845 | 147 | **107** | 295 | 2,245 | 6,460 | 11,986 | 11,326 | 43,400 | 146 ms | 228 ms |
| R5 hackbench (s) | 19.4 | **18.6** | 38.6 | 47.3 | 201 | 34.2 | 20.6 | 20.7 | 358 | 20.1 | 20.6 |
| R6 SQLite tx/s (+24 hogs) | 617 | 835 | **836** | 595 | 793 | 801 | 237 | 235 | 238 | 6 | 6 |
| R7 encoding (s) | 16.1 | 13.5 | **8.06** | 12.5 | 8.51 | 14.2 | 24.4 | 15.4 | 21.6 | 29.4 | 29.4 |
| R7 interactive p99 (µs) | 4,072 | 164 | **118** | 134 | 800 | 2,050 | 5,917 | 4,644 | 10,171 | 46 ms | 64 ms |
| R8 requests/s | **159,498** | 155,987 | 143,965 | 144,342 | 144,829 | 145,582 | 145,498 | 145,433 | 145,169 | 144,285 | 144,951 |
| R9 rpc chain, requests/s | **83,583** | 80,368 | 62,514 | 68,694 | 69,314 | 69,743 | 69,763 | 69,711 | 69,709 | 69,764 | 69,809 |

CPU-bound task throughput is the same everywhere, within ±4%: every policy keeps
the CPUs busy. Only latency separates them.

Reading:
- **Policies with no notion of interactivity collapse.** FIFO and SJF make the probe wait
  1 s (the safety slice). RR, stride and lottery make it wait a 10 ms slice
  behind each CPU-bound task: the p99 lies between 9 and 50 ms. SQLite drops to 6 tx/s
  with FIFO and SJF, and to 240 with RR.
- **The policies that reward sleeping are the ones that win**: O(1), MLFQ and, to a lesser
  degree, the CFS model. They preempt for a wakeup.
- **O(1) beats Aegis on interactive latency**: S2 20.8 µs against 266, S3 20.3 against 267,
  R1 107 against 147, R7 118 against 164. This is Aegis's 266 µs floor seen in § 5.
- **Aegis stays ahead on the far tail and overall.** S1 p99.9 13.9 µs with no
  lost period at all (O(1): 22.6 µs, 133 lost). Hackbench 18.6 s, against 38.6 for O(1). R8 and
  R9 are within 2 to 4% of EEVDF, against −10 to −25% for all the textbook policies.
  The cache is the warmest of all the models (41.9 µs against 89 to 152).
- **The price of a global DSQ.** All the textbook policies lose cache warmth
  (S6 about ×3) and R8/R9 (about −10%, −25% for O(1)). Lottery and the CFS model
  collapse on hackbench (358 s and 201 s): thousands of tasks go through a single queue.
- **R7 encoding**: O(1) and the CFS model finish in 8 s, against 13.5 for Aegis. The 4
  encoding threads, interactive at times, benefit from aggressive preemption.

Summary: O(1) shows that one can go well below 266 µs with preemption based on the
current priority, without looking at the class of the preempted task. § 5 ruled out a first explanation; Phase 37 tests this lead.

## 5. Lead opened by O(1): `--victim-lat-yield` (Phase 36)

Aegis counters on S2 (VM, 1 round):
- 3,533 interactive wakeups preempted immediately;
- 267 waited in the shared LAT DSQ;
- 167 were released by the 250 µs timer;
- 3,530 victims were put back into their CPU's local queue (`victim_local`).

The local queue is served before the shared DSQs: when the interactive task yields, the
CPU resumes the victim, and the waiting LAT task has to wait for the timer. This is where the
floor of about 266 µs comes from, on every topology.

Option `--victim-lat-yield`: a victim is no longer kept locally when a LAT task is waiting
in the LAT DSQ. Gate A: 0 failures (0, 12 and 48 hogs).

**Result on the host: negative.** A/B `20261118T134405Z-phase06` and `135934Z-phase09`. The floor
stays at 266 µs (S2 266.8 against 266.4; bursts 265.9 against 266.6), the rest is within noise.
The option fired 5 times for 435,000 preemptions: when a victim comes back, the LAT DSQ
is almost always empty. The hypothesis was wrong. The LAT tasks waiting for the timer did not
find a victim to claim: either no CPU was running a `CPU_BOUND` task, or all of them
were already reserved. The `enq_lat` counter (13,000, i.e. 3% of preemptions) mixes these cases with
re-enqueues not tied to a wakeup. Next step: a dedicated counter (LAT wakeup without a victim,
with the reason), then the O(1)-inspired attempt: preempt the CPU running the lowest-priority
task, whatever its class. The option stays in the code, with no measured effect.

## 6. Limitations
- The tables in § 2 come from a VM (noise, 4 vCPUs); those in § 4 come from the host alone.
- The models are not the historical code (see § 1).
- FIFO and SJF have a 1 s safety slice, because of the sched_ext watchdog.
- The comparison with CFS is made across kernels (6.1, 6.12, 7.3).

## Acceptance checklist
- [x] 9 policies, loading validated in VM, no ejection.
- [x] Real CFS against EEVDF with equal configuration (Debian 12/13).
- [x] VM matrix, 3 rounds, raw data kept (`vm/results/*-tb-*`).
- [x] Measurements on the host: phase06 with S6 and phase09 (R1, R5 to R9), 3 rounds, 11 schedulers.
- [x] `--victim-lat-yield`: negative (option kept, off by default).
