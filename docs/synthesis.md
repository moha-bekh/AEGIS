# Aegis — research synthesis (Phase 19, draft paper)

> 2026-11-15. Base: commit `52b6ba19` (default = profile `p10` with ADR 0013, 0015 and 0016).
> Every number comes from a `docs/*.md` report or a `benchmarks/results/<id>/report.md`
> (or their raw files); the source folder is cited. "not measured" means that no
> measurement exists in the repository. Step by step to reproduce the headline results:
> [`docs/reproduce.md`](reproduce.md).

## 1. Problem and contribution

**Problem.** Under mixed CPU load, the Linux fair class (EEVDF) lets interactive tasks
wait up to several milliseconds on wakeup: p99 of 1.0 to 1.4 ms for 8 interactive
threads with N = 24 CPU-bound tasks, p99.9 of 1.7 to 2.5 ms for a periodic probe at 2N
(`20261115T121442Z-phase06`).

**Contribution.** Aegis is a `sched_ext` scheduler (BPF/C policy, Rust loader and tools)
in **partial mode**. It classifies tasks by rules (ADR 0009 r3), serves two queues (LAT/BATCH),
preempts on wakeup, bounds the LAT wait with a 250 µs BPF timer, keeps the victim of a
preemption on its CPU and protects sync wakeups and the previous CPU.

**Headline results**, measured against EEVDF in the same campaign (configuration `p13s`, i.e. the
current default without `--victim-drain` or `--prev-idle`):
- interactive p99 under N hogs: 1,228 → 266 µs (−78%);
- probe p99.9 at 2N: 2,287 → 10.6 µs;
- disk reads under load: +31%;
- kernel compilation: probe p99.9 2,743 → 60 µs, interactive p99 3,857 → 164 µs;
- SQLite under load: +36% transactions;
- CPU-bound task throughput within noise.

Sources: `20261115T121442Z-phase06` and `20261115T123506Z-phase09`.

**Measured costs**:
- median +9% at 2N, +24% under compilation;
- hackbench +11%, and p99.9 of its probe +74%;
- rpc throughput −9% (R8) and −18% (R9) before `--prev-idle`, then −8% and −10% with the current default;
- energy per request +30% on a light rpc (`20261115T134539Z-phase17`).

**Promotion of the current default** (level 3, against `p13s`): everything stays within noise except R9 (+10%
throughput) and R2 (encoding +8%). The watchdog stall (2/2 ejections) disappears (0/2).

**Negative results**: burst prediction (Phase 05), auto-tuning (Phase 14), the learned
tree (Phase 15, NO-GO), `--local-yield` (livelock), three drain criteria, LLC
locality (Phase 12) and `--local-dispatch` (Phase 10).

## 2. Context

| item | value | source |
|---|---|---|
| Machine | `test-host`, AMD Ryzen 9 3900X (Zen 2), 12 cores / 24 threads, SMT, 1 NUMA node, **4 CCXs** with separate L3 (16 MiB each) | `docs/environment.md` |
| Kernel | 7.2.11-arch1-1, `PREEMPT_DYNAMIC`, **HZ = 1000**, `SCHED_CLASS_EXT=y`, BTF | `docs/environment.md` |
| Distribution | Arch Linux; glibc 2.44 | `docs/environment.md` |
| Frequency | `amd-pstate-epp`, governor `powersave`, EPP `balance_performance`, boost on | `docs/environment.md`, `docs/phase-17.md` |
| Pinned sources | linux v7.2.11 `a2de78ee`, scx v1.1.4 `e7b3a219` | `scripts/third-party.lock` |
| Access | Tailscale SSH over Wi-Fi only; `kernel.sysrq=16` (SysRq-S via `/proc/sysrq-trigger`) | `AGENTS.md`, `docs/phase-01-report.md` |

**`sched_ext`.** It is a scheduling class whose policy is a BPF `struct_ops`
program. The kernel ejects it and falls back to fair on error or stall: the watchdog sees a
runnable task not served for `timeout_ms`, 5,000 ms here (`docs/phase-01.md` §1).
The scheduler sees tasks only through its callbacks and its DSQs. There is one local DSQ
per CPU; a CPU runs only its local DSQ.

**Partial mode** (`SCX_OPS_SWITCH_PARTIAL`, ADR 0003):
- only `SCHED_EXT` tasks (`chrt -e 0`, `aegis-sched run --`) are scheduled by Aegis;
- the fair class comes **before** ext: any runnable fair task goes ahead of an Aegis task;
- in 7.2, a deferred deadline server limits starvation of ext tasks (`docs/phase-01.md` §1.1);
- in all campaigns, the whole measured load (application, probe, hogs) is in `SCHED_EXT`;
- switch-all mode is used only in VMs. It is locked by `AEGIS_ALLOW_SWITCH_ALL=vm`, the
  `hypervisor` CPU flag and a VM detection (`docs/vm-matrix.md`).

**Neutral reference**: the fair class, **EEVDF** on this kernel (never called "CFS"), with
tasks in `SCHED_OTHER` under the same governor.

**Other `sched_ext` schedulers**:
- `scx_lavd --partial` (scx 1.1.4) was compared in Phases 06 and 09. In partial mode, it has no
  hold on competing fair tasks, and the comparison is unfavorable to it by
  construction (`docs/results.md` §6);
- the broad comparison with other schedulers is the subject of Phase 20 (not done).

## 3. Method

### 3.1 Measurement contract (roadmap §4)

Each campaign writes `benchmarks/results/<UTC>-<type>/`, which contains:
- `machine.json`: output of `scripts/preflight.sh`, with CPU, kernel, configuration and governor;
- `campaign.json`: commit, number of modified files (`dirty_files`), schedulers,
  scenarios, rounds and application versions;
- `runs.jsonl`, one record per run;
- `raw/`, with the raw outputs of each tool, `*.loader.log` and `*.aegis-stats.json`. The
  `.exit` field of the latter indicates any ejection;
- `report.md`, produced by the report script from `runs.jsonl` and `raw/` only.

Common rules:
- each round runs each scheduler, and the order is rotated by one position per round;
- we keep the median and the [min..max] interval of the rounds;
- each stop of Aegis is checked: `SCX_EXIT_UNREG` expected, `SCX_EXIT_ERROR_STALL` = ejection;
- the `disabled` state is checked after each run, otherwise the script stops (`phase06.sh`, `phase09.sh`).

**Check done for this synthesis**: `phase06-report.py` and `phase09-report.py`, rerun on
copies of `20261115T121442Z-phase06`, `20261115T123506Z-phase09`, `20261115T150018Z-phase06`,
`20261115T151031Z-phase09` and `20261115T152650Z-phase09`, give back a `report.md` **identical
byte for byte** in all 5 cases. Phase 06 also had an independent verification:
a sub-agent recomputed 7 numbers out of 7 with its own code, within 1%
(`20261113T183136Z-phase06/independent-verification/`).

### 3.2 Instruments

| tool | measurement | notes |
|---|---|---|
| `wakeup-probe` (`workloads/src/bin/wakeup_probe.rs`, ADR 0004) | delay between a timer's expiry and the resumption in user space; p50/p99/p99.9, lost periods | period 1 ms **+ jitter 1 ms**: a fixed 1 ms period phase-locked with the tick (defect R4, `docs/phase-01-report.md` §3) |
| `synth-load` | labeled workloads: `interactive`, `cpu-burn`, `io-disk`, `pingpong`, `rpc` (Phase 13), `media` (Phase 16); latency per thread | JSON ground truth |
| `scale-load` | `sleepers`, `fork`, `threads`, `yield` (Phase 18) | VM |
| `stress-ng --cpu` | hogs; throughput in bogo-ops/s; fairness (Jain index on work per instance) | |
| `aegis-sched` `stats.json` | 62 BPF counters, exact and approximate invariants, `exit`, `loop_timing` | `docs/phase-01.md` part 2 |
| `omn` (omniscient, external, unprivileged) | kernel tracepoints and PMU, independent of Aegis: `wake_ns`, migrations, LLC misses, IPC | `docs/phase-10-omn.md`; it serves to **rank** schedulers, not to give absolute values: tracing perturbs latencies |
| `bpf_stats` (`kernel.bpf_stats_enabled=1`) | average cost per callback | Phases 02, 07, 13, 14 |
| RAPL `intel-rapl:0/energy_uj` | package energy, whole machine | Phase 17 |

### 3.3 Scenarios

N = 24 (nproc).

**Synthetic** (`benchmarks/scripts/phase06.sh`, 10 s per measurement):

| id | load | metrics |
|---|---|---|
| S1 | probe + {0, N/2, N, 2N} hogs | probe p50/p99/p99.9, lost periods, throughput, Jain at 2N |
| S2 | 8 interactive threads + N hogs | interactive p50/p99, throughput |
| S3 | 8 bursty threads (5% bursts of 10 ms) + N hogs | p50/p99, burst work |
| S5 | 4 `io-disk` threads (`O_DIRECT`) + N hogs | reads/s, I/O p99, throughput |
| S6 (`--s6`) | S2 with a walk over a private 2 MiB buffer after each burst | CPU time of the walk (hot cache) |

**Real applications** (`benchmarks/scripts/phase09.sh`, `--prepare` for the files). The
applications R1 to R7 run with the probe.

| id | load | metrics |
|---|---|---|
| R1 | `make -j2N kernel/ mm/ fs/` (linux 7.2.11 defconfig) + 8 interactive | duration, probe, interactive |
| R2 | ffmpeg libx264 `-preset slow`, 3,000 1080p frames | duration, probe |
| R3 | `xz -T N -8` on a 670 MB archive | duration, probe |
| R4 | Blender Cycles CPU, default scene, 768 samples | duration, probe |
| R5 | `perf bench sched messaging -g 24 -l 15000` (hackbench) | duration, probe |
| R6 | SQLite (WAL, fsync at each commit) 15 s + N hogs | tx/s, latency |
| R7 | `make -jN` + ffmpeg (4 threads) + 8 interactive | both durations, probe, interactive |
| R8 | `synth-load rpc`, 24 clients / 4 servers, 20 µs per request, 15 s | req/s, p99, p99.9 |
| R9 | rpc chain, 24 / 4 / 2 backends, think time 200 µs | req/s, p99, p99.9 |

**Quick screening** (`benchmarks/scripts/quick.sh`, ~10 min, A = binary default, B = A + `--cand`):

| id | load |
|---|---|
| Q1 | 2N hogs + probe, 8 s |
| Q2 | N hogs + 8 interactive |
| Q3 | `make -j2N kernel/` + probe |
| Q4 | hackbench `-l 5000` + probe |
| Q5 | rpc 24/4 |
| Q6 | rpc chain 24/4/2 |
| Q7 (`--media`) | `synth-load media` + 2N hogs (xruns, frame interval p99) |

The 8 s probe gives only ~8 samples at p99.9: it is a screening value.

**Other campaigns**:
- `phase10-omn.sh`: S1, S2, S6, R1, R7, R5, under omn;
- `phase14.sh`: sequence S2 → HB → RPC → KB;
- `phase17.sh`: E0 to E3, energy;
- Phase 18 VM scenarios (`vm/p18-guest.sh`).

### 3.4 Noise rule

A difference is declared "higher / lower" only if it exceeds the band
**max(10%, relative spread of the reference rounds, relative spread of the
candidate rounds)**, otherwise "within noise". The relative spread is (max − min) / median
(`phase06-report.py`, l. 117–121). At level 1 (`quick.sh`), the verdict also looks at the sign of
the difference **in each paired round**: "to confirm" when the signs differ
(`docs/test-strategy.md`).

### 3.5 Gate A

`scripts/gate-a.sh --scheduler aegis [--aegis-arg FLAG] [--ext-hogs 0|12|48]` loads Aegis for at most
30 s in partial mode, with the probe in `SCHED_EXT` and N `SCHED_EXT` hogs. It fails if:
- the activation is not real, or `switch_all` ≠ 0;
- the per-thread census finds a non-`SCHED_EXT` task on sched_ext;
- the hogs' CPU time (rusage) is < 80% of min(N, nproc) × duration;
- Aegis's `run_ns` deviates by more than 10% from rusage;
- the state is not `disabled` at the end;
- `journalctl -k` contains an error.

An `EXIT` trap runs `scripts/recover.sh --apply` on any anomaly. Every candidate option passes
Gate A at 0 and 48 hogs (often also at 12) before any campaign. For the current default:
`20261115T153107Z-gate-a-aegis` and `20261115T153138Z-gate-a-aegis-hogs48`, 36 checks each,
0 failures.

### 3.6 Staged strategy (`docs/test-strategy.md`, since 2026-11-15)

| level | tool | duration | decision |
|---|---|---|---|
| 0 | Gate A + reproducer of the targeted case (e.g. `stall-host.sh`) | 2–3 min | safety |
| 1 | `quick.sh --cand FLAGS` (2 paired rounds A,B / B,A) | ~10 min | "worse" ⇒ drop; difference > 30% with the same sign ⇒ early stop |
| 2 | `phase06.sh` + `phase09.sh --reps 1` (candidate against default, without EEVDF) | ~25 min | gain holds without regression |
| 3 | full campaign, 3 rounds | ~1 h 30 | bundle promotion + ADR |

Before 2026-11-15, each phase used full 3-round campaigns directly.

### 3.7 VM matrix (distroproof)

External tool `distroproof`, expected in `$HOME/dev/distroproof` (variable `DISTROPROOF`). It
boots QEMU/KVM VMs from the official image of each distribution, **with its kernel**.

| role | detail |
|---|---|
| Binaries | static glibc (`vm/build-portable.sh`), BPF object compiled on 7.2 (CO-RE) |
| What it measures | loading, switch-all, number of vCPUs from 2 to 16, synthetic LLC topologies (`-smp N,sockets=S`) |
| What it does not measure | latencies comparable to the host: one repetition, shared vCPUs; differences of less than a factor of ~2 cannot be interpreted (`docs/vm-matrix.md`, Limits) |
| Main campaign | `vm/results/20261113T235107Z/`, 15 targets |
| Targeted campaigns | Phases 10, 12, 14 and 18 (`vm/results/*`) |

### 3.8 Independent cross-check with omn

The campaign `20261114T101045Z-phase10-omn` covers EEVDF, P08v and P10, in 3 rounds over 6 scenarios
(54 runs). omn launches each run in two separately tracked trees. It confirms the ranking of
our tools except under hackbench, and reveals the migrations (§6.4). omn archives larger than 1 MB
are not versioned (the folder's `.gitignore`).

## 4. The current default: profile `p10` (ADR 0013, 0015, 0016)

`aegis-sched start` without options is equivalent to `--policy adaptive --profile p10`. The code is in
`scheduler/userspace/src/main.rs` (l. 353–388) and `scheduler/bpf/aegis.bpf.c`. In campaigns,
the same configuration is written as explicit options under the name **`p18dp`**. The former default, that
of ADR 0015, is called **`p13s`**.

| mechanism | option / setting | what it does | origin and evidence |
|---|---|---|---|
| Classifier r3 | (always on) | per-task windows, duration-weighted EWMA, log-scale burst, hysteresis, 200 ms confirmation. Classes: `interactive`, `cpu_bound`, `sleepy_or_io_like`, `mixed`, `unknown` | Phase 03, ADR 0009; accuracy 93.2% (EEVDF) and 99.8% (Aegis + 24 hogs) |
| vtime base | 20 ms slice, 5,000 ms watchdog | nice-weighted vtime; capped sleep credit; `run_ns` taken from `sum_exec_runtime` | Phase 01, ADR 0007 |
| A — wakeup preemption | (on) | a latency-class task with no idle CPU preempts a `cpu_bound` task (`SCX_DSQ_LOCAL_ON` + `SCX_ENQ_PREEMPT`), one victim at a time | ADR 0010; ablation: without A, p50 at saturation 6 → 480–520 µs (`20261113T185501Z-phase06`) |
| B — LAT / BATCH queues | `lat_burst` = 4 | `BATCH` is served at least once after 4 `LAT` picks if it is waiting | ablation: probe 2N p99 9.4 → 25 µs without B |
| D — SMT and kicks | (on) | wakes an idle CPU, idle core first; migration out of a shared SMT pair | ablation: throughput N/2 −2% without D |
| E — tick bound | (on) | at the tick, if LAT is waiting, the slice of a non-latency task is set to 0 | ablation: interactive p99 465 → 3,081 µs without E |
| C removed | `feat_slices` = 0 | no per-class slices | Phase 07 b3: no measurable effect |
| `fast-select` | | under saturation, keeps `prev_cpu` instead of searching for an idle CPU that does not exist | Phase 07: probe p50 −7/−8% |
| Local victim | `--victim-local` | the preempted victim returns to its CPU's local DSQ, not to `BATCH` | P08: probe 2N p50 6.34 → 5.54 µs; hackbench 205 → 20.7 s |
| LAT timer | `lat_timer` = 250 µs | a global `bpf_timer`; as long as LAT is waiting, `SCX_KICK_PREEMPT` to a CPU running CPU-bound work. Independent of HZ | P10: interactive p99 435 → 266 µs |
| Bounded queue head | `clamp_head_pm` = 30 | a sleeper whose CPU share is ≤ 3% enters at the level of the queue head | P10; without the bound: ejection under hackbench |
| 6.12 workaround | (automatic) | on 6.12–6.18.18 and 6.19.0–6.19.8, follows the remote insertion with a `SCX_KICK_PREEMPT` (`SCX_ENQ_PREEMPT` bit truncated, fixed upstream by 57ccf5ccdc56) | NixOS 6.12 VM: interactive p99 15 → 0.6 ms (`docs/nixos-6.12.md`) |
| Sync guard | `feat_sync_guard` | removes `SCX_WAKE_SYNC` when the waker is not a latency-class Aegis task | ADR 0015: R8 p99.9 21,091 → 285 µs |
| Victim drain | `feat_victim_drain` | the victim goes to a shared DSQ only if its CPU has not called `dispatch()` for 100 ms **and** a shared DSQ served by this CPU is not empty | ADR 0016: stall 2/2 → 0/2 |
| Idle previous CPU | `feat_prev_idle` | a wakeup takes `prev_cpu` if it is idle, before the search for an idle core | ADR 0016: R9 +10% |
| Runtime settings | `aegis-sched tune` | `lat_timer_ns`, `clamp_head_pm`, `lat_burst`, slices; validated bounds | ADR 0014 |

**Options kept but disabled**: `--local-dispatch`, `--local-dispatch-batch`,
`--llc-batch`, `--victim-order`, `--wake-group`, `--tick-local`, `--local-timer`, `--autotune`,
`--roles`, `--pack`, `--progress-guard`, `--migration-stats`, `--switch-all` (VM only).

**Removed** (ADR 0014 and revert `e63f60e`): `--predict` (on the hot path), `--deadline`,
`--vtime-avg`, `--no-jump`, `--tick-bound-all-us`, `--preempt-min-us`, `--victim-local-guard`,
`--local-yield`.

## 5. All hypotheses tested (Phases 01–18)

Legend: **+** positive; **=** neutral; **−** negative. Decision: **D** promoted to default;
**O** option kept; **X** dropped or removed; **—** not applicable (tool or finding).
Folders: `benchmarks/results/` except `vm/results/` (prefix `vm:`).

| # | phase | hypothesis | experiment (folder) | measured result | outcome | decision |
|---|---|---|---|---|---|---|
| 1 | 01 | a minimal FIFO/vtime policy (derived from `scx_simple`) schedules correctly in partial mode | `aba-20261113T1*`, `20261113T143158Z-stop-paths` | throughput = EEVDF at saturation; without wakeup preemption, floor ≈ U[0, 1 tick] (p50 464–791 µs at N vs 4.8); stops in 113–131 ms | = | — (base) |
| 2 | 01 | shortening the slice reduces latency | ABA slices 1, 5, 20 ms | below ~5 ms, the median no longer drops (tick floor); −7% throughput at N/2 | − | X |
| 3 | 02 | per-task metrics (tp_btf) separate the labeled workloads | `20261113T153721Z-phase02-signatures-eevdf`, `…153036Z-phase02-observer-cost` | all pairs separated except `mixed`; 130 ns per event; −8.6% in the worst case | + | — (tool) |
| 4 | 03 | rules (EWMA + hysteresis) classify without oscillation | `20261113T161417Z-phase03r3-*`, `…160633Z-phase03-classify-cost` | 93.2% (EEVDF) and 99.8% (contention); 0 spurious transitions; cost not detectable | + | D |
| 5 | 04 | per-class policies (A–E) reduce the tail without throughput loss | ABA `aba-20261113T174915Z-all-adaptive-slice20000us.txt` | p99.9 2N 2,378 → 13.9 µs; median +1.5 to 2 µs; throughput = | + | D |
| 6 | 04/06 | ablation: each mechanism matters | `20261113T185501Z-phase06` | A and E essential, B useful, D moderate, **C no effect** | + (C =) | C → X (Phase 07) |
| 7 | 05 | predicting the burst (EWMA) improves preemption and the slice | `20261113T191313Z-phase05-pred-eevdf`, `20261113T183136Z-phase06` | MAE ~41% on i.i.d. bursts; **bursts p99 430 → 859 µs**; the rest within noise | − | X (ADR 0014) |
| 8 | 06 | `scx_lavd --partial` is a competitive reference | `20261113T183136Z-phase06`, `20261113T224844Z-phase09` | probe 2N p99 8,240 µs, disk 3,926 reads/s; worse everywhere except hackbench | − (for lavd) | — |
| 9 | 07 | the median overhead comes from the remote IPI (`--victim-order here`) | `20261113T192403Z-phase06` | ≈ P04 on all metrics; the code review had already refuted it | = | X |
| 10 | 07 | the median overhead comes from the BPF callbacks; `--fast-select` | `20261113T195026Z-phase07-locality` (`bpf_stats`), `…192403Z-phase06` | ≈ 2.2 µs of BPF per wakeup; p50 at N 6.22–6.43 → 5.73–5.91 µs | + | D (P08) |
| 11 | 07 | a nearby victim (`--victim-order locality`) keeps the cache hot | `20261113T195026Z-phase07-locality` | walk 62 → 42 µs (−30%), p99 +15% | + / − | O |
| 12 | 08 | keeping the victim on its CPU (`--victim-local`) closes the median gap | `20261113T214643Z-phase06` | probe 2N p50 6.34 → 5.54 µs (EEVDF 5.07); p99 7.42 (EEVDF 7.56); fairness 0.996 | + | D |
| 13 | 09 | the synthetic gains hold on real applications | `20261113T224844Z-phase09` | tails ÷10 to ÷60 (R1, R7); SQLite +36%; compute throughput = | + | — |
| 14 | 09 | (defect found) wakeup preemption under hackbench | same, `20261114T000000Z-phase09-hackbench-diag` | P04: 205 s vs 19 s (8.7 M preemptions); P08v: 20.7 s | − (P04) | fixed by #12 |
| 15 | 09 | `--deadline`, `--vtime-avg`, `--no-jump` reduce the hackbench tail | `*-sweep.sh` (Phase 09, 2 rounds) | no effect on the tail | = | X |
| 16 | 09 | `--preempt-min-us`, `--victim-local-guard` | same | throughput without the tail / hackbench 109 s | − | X |
| 17 | 09B | Aegis loads on other kernels, and in switch-all | `vm:20261113T235107Z` | loading OK on all kernels with sched_ext (6.12 → 7.2.15), partial and switch-all, 2 to 16 vCPUs; S2 advantage lost at HZ = 250 | + | — |
| 18 | 10 | a 250 µs LAT timer makes the bound independent of HZ | `vm:20261114T0738*-lat-timer-*`, `20261114T084401Z-phase06`, `…090425Z-phase09` | interactive p99 435 → **266 µs** (spread ~0); R1 interactive 247 → 175 µs | + | D |
| 19 | 10 | an **unbounded** queue head for light sleepers | Phase 10 (hackbench diagnosis) | starvation up to ejection (`SCX_EXIT_ERROR_STALL`, 6.8 s) | − | X → 30 ‰ bound (D) |
| 20 | 10 | `--tick-bound-all-us` | ADR 0014 | makes it worse (18 vs 15 ms) | − | X |
| 21 | 10 | work around the 6.12 `SCX_ENQ_PREEMPT` bug | `vm:20261114T080545Z-nixos-fix1` | interactive p99 15 → 0.6 ms (NixOS 6.12) | + | D |
| 22 | 10-omn | an independent source confirms the ranking | `20261114T101045Z-phase10-omn` | confirmed except hackbench (omn: EEVDF 5.9 vs P10 7.4 ms); **migrations ×9 (R1) to ×16 (S1)** | + / finding | — |
| 23 | 10 | `--local-dispatch` reduces migrations | `20261114T141517Z-phase06`, `…143542Z-phase09`, `…145128Z-phase10-omn` | hog migrations S1 ÷11, R1 ÷2.2; hackbench probe p50 17 → 34 µs; R1 p99.9 54 → 125 µs | + / − | O |
| 24 | 11 | clean up the code and make the settings changeable at runtime without changing behavior | `20261114T153734Z/154911Z/160833Z-phase06` | identical counters; **false sharing of `cpu_ctx`** (S6 39 → 58 µs), fixed by 64 B padding (43 µs) | + | D |
| 25 | 12A | `--local-dispatch-batch` (BATCH only) | `vm:…p12-arch-c8/c16/compat`, `20261114T211757Z-phase09`, `…214523Z-phase06`, `…221053Z-phase10-omn` | VM: S1 ÷15 at no cost; **host: no reduction** (1,491 vs 1,479 /s); R1 p99.9 57 → 124 µs | = | O |
| 26 | 12B | one BATCH DSQ per LLC with stealing (A+B) | same, `vm:20261114T172503Z-p12-arch-c16-ab` | host: S1 ÷2.5, R1 ÷1.7; no cache gain (S6 57 vs 40 µs); criterion ≤ 2× EEVDF not met | = / − | O |
| 27 | 13 | wakeup relations are stable and exploitable | `20261114T155933Z-p13-wakegraph` | pairs 90–100%; hackbench forms groups of 40; `WF_SYNC` true in 0–15% of cases (rpc, hackbench) | + (finding) | — |
| 28 | 13 | do not preempt a member of the waker's group (`--wake-group`) | `20261114T165159Z-p13-pairs`, `…165750Z-phase09`, `…170939Z-phase06` | hackbench probe −11%; R7 encoding −12%; cost ~150 ns per wakeup; hackbench at EEVDF's level: not reached | + (weak) | O |
| 29 | 13b | `--tick-local` fixes R8's 21 ms p99.9 | `20261114T211757Z-phase09` | p99.9 21,090 → 1,214 µs, but **p99 241 → 1,110 µs** | + / − | O |
| 30 | 13c | `--local-timer` (timer on the local queues) | `20261114T223232Z-phase09` | p99.9 ÷42; p99 ×1.9; throughput −4% | + / − | O |
| 31 | 13d | `--local-yield` (yield if the local queue is waiting) | `20261114T233743Z-phase09` | no effect alone; **livelock** with the local timer (842 M yields, R1 1,748 s), **not seen by the watchdog** | − | X (revert `e63f60e`) |
| 32 | 13e | the cause of R8 is a sync wakeup placed behind a `cpu_bound` server (`--sync-guard`) | `20261115T084359Z-phase09`; full: `20261115T091745Z-phase06`, `…093313Z-phase09` | R8 p99.9 21,091 → **285 µs** (EEVDF 388); R8 p99 242 → 282 µs; the rest ≈ | + | D (ADR 0015) |
| 33 | 13f | R9 migrates because the default search leaves an idle `prev_cpu` (`--prev-idle`) | `20261115T115053Z-phase09`, `…141844Z-quick`, `…123506Z-phase09` | R9 68,248 → 75,429 req/s (+10.5%); p99 327 → 271 µs; **R2 encoding +8%** | + / − | D (ADR 0016) |
| 34 | 14 | a user-space controller (hill, bandit, ctx) beats the best fixed configuration | `vm:20261114T224438Z-autotune-c8`, `20261115T063618Z-phase14` | VM: flat landscape; host: **bandit and ctx worse under hackbench** (p99 +103% and +77%), hill ≈ with a regression (KB p99.9 +14%); signal cost +65 ns per `running()` (VM) | − | O (`off`) |
| 35 | 15 | a learned and distilled tree beats the r3 rules | `benchmarks/phase15/out/`, capture `20261115T061925Z-phase15-capture` | outside the training workload (LOWO): r3 3.1% error, trees 8.6–24.4%; v1 (real traces): missed preemptions ÷2 but +56 harmful ones on the hogs and +25 to 40% class switches | − | X (**NO-GO**) |
| 36 | 16 | application roles (`--roles`) improve rendering and audio | `20261115T133522Z-quick`, `…134030Z-quick`, `…143959Z-quick` | frame p99 under 2N hogs 48.9 → 21.9 ms (−55%, EEVDF 38.6); xruns ≈; 1st version: probe p99.9 +83% (`/proc` walk), fixed by the incremental walk | + (level 1) | O (level 2 not done) |
| 37 | 17 | grouping the light load (`--pack`) reduces energy | `20261115T134539Z-phase17` | µJ per request −12% vs P10, **+15% vs EEVDF**; throughput unchanged | + / = | O |
| 38 | 17 | (finding) energy cost of P10 at low load | same | light rpc: +16% power, **+30% energy per request**, −10% throughput | − | — (limit) |
| 39 | 18 | P10 withstands scale and varied topologies | `vm:20261115T084031Z…111716Z-p18-*` | 10,000 threads, ~200,000 forks per case, 30 min: no incident, **except 6 ejections** (local victim) | − | fixed by #41 |
| 40 | 18 | the local victim starves the shared DSQs when all CPUs are preempted | `20261115T120701Z-p18-host-stall` | host, 4 pinned CPUs: **2/2 `SCX_EXIT_ERROR_STALL`** (probe max 3.8 ms and 1.7 ms) | + (diagnosis) | — |
| 41a | 18 | drain v1: as soon as a shared DSQ is not empty | `20261115T123506Z-phase09` (`p18d`) | **hackbench 21 → 202 s** | − | X |
| 41b | 18 | drain v2a: after 4 local re-inserts without `dispatch()` | `20261115T140653Z-quick` | Q4 hackbench 7.27 → 31.2 s (+328%) | − | X |
| 41c | 18 | drain v2b: after 10 ms without `dispatch()` | `20261115T141428Z-quick` | Q1 probe p99 +18%, p99.9 +28% | − | X |
| 41d | 18 | final drain: after 100 ms without `dispatch()` | `20261115T142816Z-quick`, `…142546Z-p18-host-stall`, `…153208Z-p18-host-stall` | Q1 and Q4 ≈; stall 0/2 (probe p99 6.3 and 7.9 µs) | + | D (ADR 0016) |
| 42 | 18 | a progress guard (`--progress-guard`) detects the livelock that the watchdog does not see | `vm:20261115T090047Z-p18-diag`, replay of 54,557 intervals | 13d detected in ~5 s; **0 false positives** (163 loads, `sched_yield` loops) | + | O |
| 43 | 18 | CPU hotplug | 15 VM cases | Aegis **detaches** at each change (`SCX_EXIT_UNREG_KERN`, `RSN_HOTPLUG`), without incident | − (limit) | — |
| 44 | 18 | cost of the `/proc` census | VM, `loop_timing` | ~16 ms per 1,000 threads per interval (160–195 ms per second at 10,000 threads) | − (limit) | — |

**Untested** hypotheses: NUMA (single-node machine); hierarchical fairness by cgroup (Phase 18,
out of scope); the PMU cache branch of Phase 17; real graphical session (Phase 16);
32 vCPUs.

## 6. Headline results: current default against EEVDF

**Three configurations, two series of campaigns.**
- *Comparison with EEVDF*: `20261115T121442Z-phase06` and `20261115T123506Z-phase09`, at commit
  `94ba23f`, 3 rounds. These campaigns measure `eevdf`, **`p13s`** and two variants `p18d`/`p18dp`
  with **drain v1**, which was dropped (#41a). The `p18dp` of these folders **is therefore not** the
  current default.
- *Promotion (level 3)*: `20261115T150018Z-phase06`, `20261115T151031Z-phase09` (R1–R7) and
  `20261115T152650Z-phase09` (R8, R9), at commit `dfb63aa`, 3 rounds. They measure only
  **`p13s`** and **`p18dp` = current default**, **without EEVDF**.
- There is therefore no campaign that measures EEVDF and the current default together. The
  "default" columns below are compared with EEVDF **from one campaign to another**. The `p13s` column,
  present in both series, gives the drift between campaigns.

### 6.1 Synthetic (S1–S6), median [min..max]

| metric | EEVDF (121442Z) | p13s (121442Z) | p13s (150018Z) | **default** (150018Z) |
|---|---|---|---|---|
| probe p50, N/2 (µs) | 6.25 | 5.46 | 5.18 | 5.42 |
| probe p50, N (µs) | **4.69** | 5.33 (+14%) | 5.21 | 5.28 |
| probe p50, 2N (µs) | **4.96** [4.95..4.98] | 5.43 (+9%, noise) | 5.42 | 5.40 [5.34..5.46] |
| probe p99, 2N (µs) | 7.15 | 7.05 | 7.05 | 7.63 |
| probe p99.9, 2N (µs) | 2,287 [1,744..2,522] | **10.6** [8.77..15.2] | 10.4 | **10.9** [10.8..11.0] |
| lost periods, 2N (out of ~6,660) | 17 | 0 | 0 | 0 |
| hog throughput N/2, N, 2N | 21,169 / 32,830 / 32,870 | within noise | — | 21,158 / 32,607 / 32,784 |
| Jain fairness, 2N | 0.991 | 0.987 | 0.988 | **1.00** |
| interactive p99, + N (µs) | 1,228 [1,042..1,372] | **266.1** | 265.6 | **266.1** [265.2..266.1] |
| bursts p99, + N (µs) | 1,346 | 266.2 | 265.9 | 265.9 |
| burst work (units/s) | 224,816 | 247,608 (+10%) | 248,090 | 247,705 |
| disk reads/s, + N | 40,462 | 52,816 (+31%) | 53,024 | 52,866 |
| I/O p99 (µs) | 1,365 | 97.2 (−93%) | 96.3 | 97.1 |
| hog throughput, S5 | 31,383 | 30,817 (−2%, noise) | 30,895 | 30,837 |
| hot cache p99, + N (µs) | 1,253 | 265.2 | 265.8 | 265.9 |
| 2 MiB walk, S6 (µs, lower = better) | **30.8** | 37.1 [37.0..54.1] | 42.5 | 42.7 [38.0..74.3] |

Verdicts within the same campaign (121442Z, `p13s` against EEVDF):
- **better**: probe p99.9 (−100%), interactive, bursts and cache p99 (−78 to −80%), disk (+31%),
  I/O p99 (−93%), burst work (+10%);
- **worse**: probe p50 at N (+14%);
- **within noise**: all throughputs, probe p50 and p99 at 2N, fairness, the S6 walk
  (+20%, band ±46%).

Level 3 (150018Z, default against `p13s`): everything is within the band. The only notable changes:
probe p99 at 2N +8% and fairness 0.988 → 1.00.

### 6.2 Real applications (R1–R9), median

| metric | EEVDF (123506Z) | p13s (123506Z) | p13s (151031Z / 152650Z) | **default** (151031Z / 152650Z) |
|---|---|---|---|---|
| R1 compilation (s) | 28.8 | 27.6 | 27.8 | 28.0 |
| R1 probe p50 (µs) | **9.54** | 11.8 (+24%) | 11.9 | 11.5 |
| R1 probe p99.9 (µs) | 2,743 | **59.8** | 63.1 | **59.7** |
| R1 interactive p99 (µs) | 3,857 | **164** | 164 | **154** |
| R2 x264 (s) | 19.3 | 18.2 | 18.2 | **19.6** (+8% vs p13s) |
| R2 probe p99.9 (µs) | 1,621 | 348 | 334 | 339 |
| R3 xz (s) | 22.7 | 22.1 | 21.9 | 22.2 |
| R4 Blender (s); probe p99.9 (µs) | 10.3; 1,666 | 10.2; 328 | 10.2; 331 | 10.2; 316 |
| R5 hackbench (s) | **19.2** | 21.3 (+11%) | 21.1 | 21.3 |
| R5 probe p99 / p99.9 (µs) | 2,823 / **7,114** | 2,969 / 12,414 (+74%) | 3,248 / 12,320 | 3,597 / 12,490 |
| R6 SQLite (tx/s); p99 (µs) | 621; 6,601 | **845**; 5,250 | 840; 5,204 | 838; 5,191 |
| R7 compilation; encoding (s) | 30.3; 16.4 | 30.2; 12.9 | 30.0; 12.6 | 30.0; **11.9** |
| R7 interactive p99 (µs) | 3,743 | 173 | 173 | 168 |
| R7 probe p99.9 (µs) | 2,690 | 249 | 94.1 | 211 [59.4..297] |
| R8 rpc (req/s) | **159,363** | 145,416 (−9%) | 145,308 | 146,588 |
| R8 p99 / p99.9 (µs) | 259 / 281 | 280 / 284 | 281 / 285 | 278 / 284 |
| R9 rpc chain (req/s) | **83,322** | 68,277 (−18%) | 68,180 | **75,306** |
| R9 p99 / p99.9 (µs) | 205 / 269 | 326 / 397 | 328 / 403 | 272 / 340 |

From one campaign to another, the current default gives against EEVDF: R8 −8%, R9 −10%, R5 +11%,
R2 +2%. Within the same campaign 123506Z, the `p18dp` with drain v1 gives R9 75,320 req/s (−10%) and
R2 19.7 s: the effect of `--prev-idle` on R9 and R2 is therefore reproduced within a single campaign.

### 6.3 Robustness

| case (`stall-host.sh`, 4 pinned CPUs, partial mode) | P10 before ADR 0016 (`20261115T120701Z`) | current default (`20261115T153208Z`) |
|---|---|---|
| 8 cpu-burn + 8 interactive + probe | `SCX_EXIT_ERROR_STALL`, probe p99 20.2 µs, max 3.8 ms | `SCX_EXIT_UNREG`, p99 6.3 µs, max 266 µs |
| 1,000 sleepers + 4 cpu-burn + probe | `SCX_EXIT_ERROR_STALL`, p99 29.9 µs, max 1.7 ms | `SCX_EXIT_UNREG`, p99 7.9 µs, max 77 µs |

These values are recomputed from `*.stats.json` and `*.probe.json`. No other ejection
occurred in the campaigns cited in §6.1 and §6.2 (ADR 0015 and 0016).

### 6.4 omn cross-check (P10, `20261114T101045Z-phase10-omn`)

| scenario | EEVDF p99 `wake` | P10 p99 `wake` | migrations/s (EEVDF → P10) |
|---|---|---|---|
| S1 probe (2N hogs) | 1,434 µs | **264** | hogs 97.9 → 1,529 |
| S2 interactive | 1,335 | **265** | interactive 1.17 → 32.4 |
| R1 probe / interactive | 2,085 / 3,961 | **248 / 197** | application 215 → 2,014 |
| R5 hackbench, probe | **5,903** | 7,417 | — |

Medians are lowest under EEVDF everywhere (≈ 2.6–4.5 µs vs 3.8–10 µs). Absolute
latencies under omn are not comparable to measurements without omn.

**The current default has no omn cross-check**: `phase10-omn.sh` knows neither `p13s` nor
`p18dp`. Its migrations, LLC misses and IPC are not measured.

### 6.5 Other kernels (VM, one repetition)

- Clean loading and detaching on Arch 7.2.11, Debian sid 7.2.15, Fedora 45 7.2.11, Fedora
  44 6.19.10, Gentoo 6.18.62 and NixOS 6.12.63, in partial and in switch-all, from 2 to 16 vCPUs (P04 and
  P08v, `vm:20261113T235107Z`).
- Clean refusal without sched_ext: Debian 13, Alpine virt, Ubuntu 24.04.
- P10 (with the timer) on topologies from 1 to 8 LLCs: probe p99 max 24–229 µs (partial or switch-all; with the drain fix in a VM: 22–126 µs), against
  47–3,048 µs under EEVDF (`vm:…p18-topo-*`).
- The matrix has **not** been rerun with the current default (ADR 0015 and 0016).

## 7. Costs and limits

### 7.1 Costs

| cost | value | configuration | source |
|---|---|---|---|
| BPF per wakeup at 2N | ≈ 2.2 µs (`select_cpu` 753 + `runnable` 208 + `enqueue` 482 + `stopping` 351 + `running` 368 ns) | P04 | `docs/phase-07.md`, `20261113T195026Z-phase07-locality` |
| `fast-select` | −0.5 µs of median | P08 | same |
| P10 callbacks on the host | `runnable` 101–113 ns, `enqueue` 503–545 ns | P10 | `docs/phase-13.md`, `20261114T165159Z-p13-pairs` |
| P10 callbacks in a VM | `running` 273, `stopping` 210, `enqueue` 375, `dispatch` 2,033 ns | P10, 8 vCPUs | `docs/phase-14.md`, `vm:20261114T232743Z-autotune-c8-cost` |
| `--wake-group`; `--autotune` signals | +~150 ns per wakeup; +65 ns per `running()` (VM) | options | Phases 13 and 14 |
| sync guard, drain, `prev-idle` | **not measured** (`bpf_stats` not recorded for `p13s` or for the default) | default | — |
| classifier; `tp_btf` observer | not detectable; 130 ns per event | — | Phases 02 and 03 |
| median gap against EEVDF | probe 2N: 4.96 → 5.43 µs (+0.47 µs, +9%); R1: 9.54 → 11.8 µs (+24%); R5: 9.83 → 16.7 µs; R7: 9.61 → 11.9 µs | p13s | 121442Z, 123506Z |
| energy at low load | light rpc 4/1: 39.7 → 46.2 W (**+16%**), 978 → 1,267 µJ per request (**+30%**), throughput −10%; idle +12% and interactive +7% (within noise) | P10 with sync guard (≈ p13s) | `20261115T134539Z-phase17` |
| energy of the current default | **not measured** | default | — |
| loader's `/proc` census | ~16 ms per 1,000 threads per interval (1 s) | P10 | `docs/phase-18.md` (VM) |
| `/proc` walk of `--roles` | 10–15 ms per interval, up to 43–73 ms before the incremental walk | option | `docs/phase-16.md` |
| migrations | ×16 (S1) and ×9 (R1) relative to EEVDF (omn) | P10 | `20261114T101045Z-phase10-omn` |
| S6 hot cache | walk +20% (same campaign, within noise) to +39% (from one campaign to another) | p13s, default | 121442Z, 150018Z |

### 7.2 Limits

- **Partial mode only on the host.**
  - Fair tasks go before Aegis. The loader and omn run in fair and take CPU from the
    measured tasks (Phase 16, finding 3).
  - Switch-all was measured only in VMs, over ~30 s per configuration and one repetition.
- **A single machine**, a single kernel on bare metal, one session, 24 threads, a single NUMA
  node, HZ = 1000. The interactive advantage depends on HZ without the timer (`docs/vm-matrix.md`).
- **No graphical session.** The roles (Phase 16) come from a static file, and the media
  is synthetic (`synth-load media`).
- **Hotplug and suspend**: the kernel detaches Aegis at each change of online CPUs (15 cases out of 15).
  `ops.cpu_online/offline` is not implemented.
- **rpc throughput** below EEVDF: R8 −8% and R9 −10% with the default, from one campaign to another. The light
  rpc of Phase 17 loses 10%.
- **R2 x264**: +8% with the default against `p13s`, reproduced twice (123506Z, 151031Z),
  attributable to `--prev-idle` (§6.2).
- **hackbench (R5)**: +11% duration and probe p99.9 ×1.7 against EEVDF. Phase 13 criterion not
  met.
- **Median**: EEVDF remains better on the median under load (§7.1).
- **Migrations** ×9 to ×16 with no cache gain measured by the Phase 12 variants.
- **Method**:
  - 3 rounds per point (2 in Phase 17); percentiles underestimated when the probe loses periods;
  - quick screening p99.9 on ~8 samples;
  - VMs on one repetition;
  - promotion campaign without EEVDF (§6).
- **Outside the repository**:
  - omn archives larger than 1 MB;
  - the Phase 15 traces (1.1 GB);
  - `distroproof` and `omn` (external tools);
  - the sudoers files;
  - the linux 7.2.11 sources and the `phase09.sh --prepare` corpus (downloaded).
- **Residual robustness**:
  - in partial mode, 10,000 sleepers keep a maximum delay of 75–153 ms (EEVDF: 15–70 ms) with the
    drain fix (VM);
  - `fork()` seen by the parent: 4–84 ms at most (VM, P10);
  - fork throughput −16% on Arch 8 vCPUs (one repetition).
- **Policy size**: `aegis.bpf.c` is 1,454 lines at commit `52b6ba19`. Phase 11
  aimed for ≤ 1,200 lines.

## 8. Reproducibility

### 8.1 Prerequisites

- Host with `CONFIG_SCHED_CLASS_EXT=y` and BTF (`make preflight`).
- Toolchain: pinned Rust (`rust-toolchain.toml`), clang.
- Third-party sources: `make third-party` (linux v7.2.11 `tools/sched_ext`, scx v1.1.4, bpftool).
- Campaign tools: `stress-ng`, `jq`, `python3`, `perf`, `ffmpeg`, `xz`, `blender`; SQLite via python3's `sqlite3` module.
  `phase09.sh` checks `ffmpeg xz blender perf python3 stress-ng`.

**sudo rules**: the closed list of `AGENTS.md`. The files themselves are not in the
repository; they must be recreated.
- `50-aegis`:
  - `target/release/aegis-sched start|stop`, partial mode, called by `sudo -n "$ROOT/target/release/aegis-sched"`;
  - `aegis-sched observe -- CMD`;
  - `scripts/gate-a.sh`, `benchmarks/scripts/phase01-aba.sh`, `scripts/recover.sh --apply`;
  - `pkill -KILL -x aegis-sched`, `tee /proc/sysrq-trigger`;
  - `sysctl kernel.bpf_stats_enabled=0|1`.
- `51-aegis-lavd`: `scx_lavd --partial`, `pkill -INT -x scx_lavd`.
- `52-aegis-rapl`: `/usr/bin/cat /sys/class/powercap/intel-rapl:0/energy_uj` (`phase17.sh`,
  `phase16.sh`).

All builds and all tests go through `scripts/devlock.sh build`, all
campaigns through `scripts/devlock.sh bench`.

### 8.2 Build and test (unprivileged)

```sh
git checkout 52b6ba19                      # current default (phase tags: git tag)
make preflight                             # 0 FAIL expected
make third-party
DEVLOCK_AGENT=me scripts/devlock.sh build -- make build
DEVLOCK_AGENT=me scripts/devlock.sh build -- make test     # tests/run.sh: 0 failures expected
target/release/aegis-sched check && target/release/aegis-sched start --dry-run   # nothing is loaded
```

### 8.3 Gate A (root, ≤ 30 s each)

```sh
sudo scripts/gate-a.sh --scheduler aegis --ext-hogs 0
sudo scripts/gate-a.sh --scheduler aegis --ext-hogs 48
# candidate option:
sudo scripts/gate-a.sh --scheduler aegis --aegis-arg --pack=6 --ext-hogs 48
```

The result is in `benchmarks/results/<UTC>-gate-a-aegis[-hogs48]/result.json`. We expect
`failures` = 0.

### 8.4 Campaigns

The durations below are read from the timestamps of successive folders.

| campaign | command | duration |
|---|---|---|
| synthetic, EEVDF + default | `scripts/devlock.sh bench -- benchmarks/scripts/phase06.sh --reps 3 --scheds eevdf,p13s,p18dp --s6` | ~15 min (2 configurations: ~10 min, 150018Z → 151031Z; 4: ~20 min, 121442Z → 123506Z) |
| application preparation | `benchmarks/scripts/phase09.sh --prepare` (downloads linux 7.2.11 and checks its sha256 sum, `defconfig`, corpus) | not measured |
| real applications R1–R7 | `scripts/devlock.sh bench -- benchmarks/scripts/phase09.sh --reps 3 --scheds eevdf,p13s,p18dp` | ~16 min for 2 configurations (151031Z → 152650Z); more with EEVDF |
| rpc R8/R9 | `… phase09.sh --reps 3 --scheds eevdf,p13s,p18dp --only R8,R9` | ~4 min for 2 configurations (152650Z → gate 153107Z) |
| quick screening | `quick.sh --ref-eevdf`, then `quick.sh --cand "--pack 6"` | ~10 min each; the reference expires after 24 h |
| omn (P10) | `… phase10-omn.sh --reps 3 --scheds eevdf,p08v,p10` (requires `omn` in `~/.local/bin`) | not measured |
| energy | `… phase17.sh --reps 2` (`p10` = **default of the current binary**) | not measured |
| stall | `benchmarks/results/20261115T120701Z-p18-host-stall/stall-host.sh` (line `cd ~/dev/AEGIS` to adapt; `p10` = binary default, `p10vd` = + `--victim-drain`) | ~3 min (4 cases of 30–40 s) |

The prefix `scripts/devlock.sh bench --` applies to all campaigns (`DEVLOCK_AGENT=me`).
Configuration names (identical in `phase06.sh` and `phase09.sh`):
- `p13s` = `--profile p04 --policy adaptive --no-class-slices --fast-select --victim-local
  --lat-timer-us 250 --clamp-head-pm 30 --sync-guard`;
- `p18dp` = the same with `--victim-drain --prev-idle`, which is equivalent to the default without options.

### 8.5 Regenerate the reports from the raw data

```sh
python3 -I benchmarks/scripts/phase06-report.py benchmarks/results/<id>-phase06   # report.md + fig-*.svg
python3 -I benchmarks/scripts/phase09-report.py benchmarks/results/<id>-phase09
python3 -I benchmarks/scripts/quick-report.py   benchmarks/results/<id>-quick      # automatic at the end of quick.sh
python3 -I benchmarks/scripts/phase10-omn-report.py benchmarks/results/<id>-phase10-omn
python3 -I benchmarks/scripts/phase17-report.py benchmarks/results/<id>-phase17
jq -r '.exit.kind_name' benchmarks/results/<id>/raw/*.aegis-stats.json | sort | uniq -c   # ejections
```

`phase06.sh` and `phase09.sh` do not run their report: it must be run by hand.
Regenerated on a copy, the 5 folders of §6 give a `report.md` identical to the one in the repository.

### 8.6 VM matrix (no root on the host)

```sh
DEVLOCK_AGENT=me scripts/devlock.sh build -- vm/build-portable.sh
DEVLOCK_AGENT=me scripts/devlock.sh build -- vm/run-matrix.sh [--only arch-c4] [--dur 6]
python3 vm/summarize.py vm/results/<UTC> > vm/results/<UTC>/summary.md
DEVLOCK_AGENT=me scripts/devlock.sh build -- vm/p18-run.sh --cases vm/p18-cases/<f>.txt --only <targets>
```

`distroproof` is required (`DISTROPROOF=…`). At most 16 vCPUs at a time.

### 8.7 Where the data are

| data | location |
|---|---|
| Host campaigns | `benchmarks/results/<UTC>-<type>/` (235 entries, 273 MB) |
| Quick screening EEVDF reference | `benchmarks/reference/eevdf-quick.json` |
| VM | `vm/results/<UTC>-<tag>/` |
| Phase 15 | `benchmarks/phase15/out/`. The `dataset-v0.csv` set is regenerated with `--dump`; the v1 traces are not versioned |
| Chronological log | `docs/experiments.md` |

## 9. Future work (roadmap, Part III)

All following phases start from the gaps measured here (`AEGIS_ROADMAP.md` §3c):

| phase | subject | targeted gap (§5–7) |
|---|---|---|
| 20 | comparison with lavd, bpfland, cosmos, flash, p2dq, rusty and rustland, plus omn of the default | reference beyond EEVDF; omn of the default missing |
| 20b | conformance audit: nice, `SCHED_IDLE`, `cpu.weight` / `cpu.max`, hotplug, suspend, RT, switch-all in a VM | hotplug (#43), cgroup fairness not tested |
| 21 | learned sync hint | R9 and hackbench (#27, #32) |
| 22 | Least Attained Service | hackbench p99.9, fewer settings |
| 23 | sojourn time control (CoDel) | hackbench p99.9 (12.5 ms vs 7.1 ms) |
| 24 | per-LLC queues with work stealing | migrations ×9–×16 (#25, #26) |
| 25 | preferred cores (CPPC) | median (+9 to +24%) |
| 26 | microsecond-scale core reallocation | rpc throughput (−8 / −10%) |
| 27 | QoS classes | follow-ups to Phases 16–17 (roles, energy +30%) |

Open points found in this document, to be handled before any "default" claim:
- record the `bpf_stats` cost and the energy of the current default;
- run a level 3 campaign **with EEVDF** and omn of the default;
- diagnose R2 x264 under `--prev-idle`;
- restart after hotplug (`SCX_ECODE_ACT_RESTART`);
- space out the `/proc` census;
- add a stop criterion to hill;
- add the pinned stall case to Gate A.


## Part III (Phases 20b–27, night of 2026-11-16)

Detailed review and pending decisions: `docs/gate-j.md`. In short: `--fair-keep` promoted
(ADR 0018); a single new clear gain, `--sync-learn` (R9 +3.3%, tails −10%), promoted (ADR 0019);
LAS, CoDel, cold-task stealing and preferred cores are null results on this
bench; core reallocation gives a small, rare gain; role-based QoS equals `--roles` +
`--pack`.
