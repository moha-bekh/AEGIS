# Phase 18 — Robustness and scaling ("scale" part): report

> 2026-11-15. Sub-agent `p18agent`, worktree `AEGIS-p18`, branch `p18-scale`. **All
> measurements come from distroproof VMs** (QEMU/KVM, distribution kernels, root in the guest);
> nothing was loaded on the host. Hierarchical per-cgroup fairness (Phase 18, first item of the
> roadmap) is out of scope for this report.

## Summary

1. **P10 gets ejected by the sched_ext watchdog** (`SCX_EXIT_ERROR_STALL`, a task not
   run for 5.4 to 6.8 s) as soon as **all** CPUs are preempted by wakeups more
   often than once per slice (20 ms) **and** a task is waiting in a shared DSQ.
   6 ejections reproduced (Arch 7.2.11 and Fedora 6.19, 4 vCPUs, partial mode), and waits of
   0.4 to 3.8 s without ejection on 8 vCPUs. Established cause: `--victim-local` (in P10) puts the
   victim of a preemption back into its CPU's local DSQ **with a fresh slice**. The local DSQs
   therefore never drain, `ops.dispatch()` is almost never called, and `LAT`/`BATCH`
   are starved. The candidate fix (`vm/p18-patches/victim-local-fix.patch`, 1 condition)
   removes all ejections (0 out of 27 "fix" loads) and brings the maximum wait of
   sleepers from a few seconds down to ~1 ms in switch-all. **Must be fixed before any wider use.**
2. **Progress guard `--progress-guard`** (loader, user space, zero cost on the
   hot path): it detects the 13d livelock, which the watchdog does not see, reproduced in a VM
   (13d without guard: 3 compilations in 60 s vs 64 under P10, one workload stuck; with the guard:
   detach after 5 s, reason in `stats.json`). No false positive over 54,557 historical
   intervals from the host and the VMs, nor in the 163 loads of this phase
   made with the final version, including `sched_yield()` loops, which the first version of
   the rule confused with the livelock.
3. **CPU hotplug**: Aegis does not implement `ops.cpu_online/offline`. The kernel therefore detaches it
   cleanly on every change (`SCX_EXIT_UNREG_KERN`, "cpu N going offline, exiting
   scheduler", code `ACT_RESTART|RSN_HOTPLUG`): 15 cases out of 15, without incident. The system
   goes back to EEVDF, but Aegis also stops on every suspend/resume.
4. **Scale**: up to 10,000 SCHED_EXT threads (5,000 on NixOS, capped by the guest),
   ~200,000 forks/execs/thread creations per case, 30 min of mixed load: no other
   ejection, no exact-invariant failure (apart from the fixed hotplug false failure), `init_task` =
   `exit_task` everywhere, no kernel anomaly (BUG/WARNING/hung task/lockup/OOM) in the 185
   `dmesg`. Notable cost: the loader's `/proc` census takes **~16 ms per 1,000 threads**
   per interval (160–195 ms per second at 10,000 threads).
5. **Median latency under `make -j`** (one repetition, in a VM): the probe has a **p50 of 190–300 µs
   under P10 vs 9 µs under EEVDF**. The p99 is better (966–985 vs 2,127–3,308 µs). Not
   related to fix 1; to be checked on the host.

## Method

### Tools added

- `scale-load` (`workloads/src/bin/scale_load.rs`, static binary for the VMs):
  - `sleepers`: N periodic threads (sleep until a random deadline, CPU burst),
    fixed-size log2 histogram of wakeup delay per thread, 64 KiB stacks, which allows
    10,000 threads;
  - `fork`: bounded process storm (`--total`, `--concurrency`, `--rate`), the child runs
    `--work` then `_exit`; with `--exec PATH`, an `execv` storm;
  - `threads`: storm of thread creations/terminations;
  - `yield`: threads that loop on `sched_yield()` (false-positive check for the guard).
- `vm/p18-run.sh` (under `devlock build`), `vm/p18-guest.sh` (POSIX sh), `vm/p18-setup.sh`
  (installs `make`/`gcc` if possible), `vm/p18-qemu.sh` (the number of LLCs comes from the target
  name `…-c<N>-l<S>`: `-smp N,sockets=S`), `vm/p18-matrix.toml`, `vm/p18-cases/*.txt` (one case
  per line: name, mode, configuration, scenario, duration, target), `vm/p18-summary.py` (reports
  each ejection, guard stop, invariant failure, stuck workload, notable `dmesg` line and
  missing file).
- Loader: `stats.json` gains `stop_reason`, `progress_guard` and `loop_timing` (duration of the
  `/proc` census and of the stats loop, last and maximum; maximum lateness of an
  interval).

### Scenarios (`vm/p18-guest.sh`)

N = vCPUs. In partial mode, all workloads go through `aegis-sched run --`; in switch-all
(`AEGIS_ALLOW_SWITCH_ALL=vm`, guest only), they run in SCHED_OTHER. The
`--progress-guard` guard is active in **all** loads (false-positive test), unless marked
`noguard`. Probe: `wakeup-probe` 1 ms ± 1 ms, in 60 s slices.

| scenario | workload |
|---|---|
| `manyK` (K = 1,000, 5,000, 10,000) | K sleepers (period 50–500 ms, burst 20 µs) + N hogs + probe |
| `fork` | unpaced fork storm (4N live children, 20 µs of work) + N/2 hogs + probe |
| `exec` | `fork`+`execv(true)` storm (2N live) + probe |
| `threads` | thread storm (4N live, 10 µs) + probe |
| `make` | `make -j2N` in a loop on a C project of 200 units + probe |
| `yield` | 2N `sched_yield()` threads + probe |
| `live` | 13d conditions: 2N hogs + 8 interactive + one `make -j2N` |
| `mixed` | N/2 hogs + 1,000 sleepers + 2N pingpong + 5,000 forks every 30 s + probe |
| `hotplug` | N hogs + 200 sleepers + probe; at t = 5 s `echo 0 > cpuN-1/online`, at t = 10 s `echo 1` |

Configurations: `eevdf` (no BPF scheduler), `p10` (`aegis-sched start` with no option),
`lt` (`--local-timer`), `wg` (`--wake-group`), `llc` (`--llc-batch --local-dispatch-batch`),
`hill` (`--autotune hill`), `fix` (P10 + candidate fix, work build), `ly` (P10 +
`--local-timer --local-yield`, BPF from the reverted commit c0b6ddce, work build; only for
reproducing 13d).

The `fix` and `ly` work builds are compiled in copies outside the repository. Their differences
from this branch are in `vm/p18-patches/`; the branch's BPF code is **unchanged**
(`struct cpu_ctx` stays at 64 bytes).

### Campaigns (raw outputs: `vm/results/<UTC>-p18-*/`)

| directory | targets (kernel, vCPU × LLC) | cases |
|---|---|---|
| `20261115T084031Z-p18-smoke` | arch-c4 (7.2.11, 4×1) | 7 |
| `20261115T090047Z-p18-diag` | arch-c4, arch-c8 (8×1) | 13 × 2 |
| `20261115T095639Z-p18-scale` | arch-c8-l2 (8×2), fedora-previous-c4 (6.19.10, 4×1), nixos-c4 (6.12.63, 4×1) | 28 × 3 |
| `20261115T102052Z-p18-topo-small` | arch-c2-l2 (2×2), arch-c4-l4 (4×4), arch-c8-l8 (8×8) | 11 × 3 |
| `20261115T103628Z-p18-topo-c16` | arch-c16-l2, -l4, -l8 (16 × 2/4/8) | 11 × 3 |
| `20261115T111716Z-p18-long` | arch-c8-l2 (switch-all P10), arch-c8 (partial P10 + hill) | 1 × 2, 1,800 s |

Each directory contains `campaign.env`, `worktree.diff`, `binaries.sha256`, `cases.txt`,
`summary.md`/`summary.json` and, per target, `collect/<target>/out/` (`facts.env`, `status.tsv`,
`raw/<case>.{loader.log,stats.json,dmesg,mem.log,probe*.json,…}`). A single repetition per point:
gaps of less than a factor of ~2 cannot be interpreted (see `docs/vm-matrix.md`, Limits).
At most 16 vCPUs at once; **32 vCPUs not tested** (host rule: ≤ 16 vCPUs at a time).

## Results

### 1. P10 ejections by the watchdog (main finding)

| campaign / target | case | kernel message |
|---|---|---|
| smoke / arch-c4 | p10-part-many1000 | `scale-load[1126] failed to run for 6.769s` |
| smoke / arch-c4 | ly-part-live (P10 + local-yield) | `synth-cpu-4[…] failed to run for 5.507s` |
| diag / arch-c4 | p10-part-many1000-b (1 of 2) | `scale-load[2327] failed to run for 6.765s` |
| diag / arch-c4 | p10-part-live | `synth-cpu-7[6999] failed to run for 5.938s` |
| scale / fedora-previous-c4 | p10-part-many1000 | `scale-load[12216] failed to run for 5.959s` |
| topo-small / arch-c4-l4 | p10-part-live | `synth-cpu-2[69013] failed to run for 5.401s` |

All have `exit.kind_name = SCX_EXIT_ERROR_STALL`, automatic return to EEVDF, final state
`disabled`. On 8 vCPUs and more, no ejection, but waits of the same order: maximum delay
of a sleeper under P10 from 0.38 to 2.5 s (arch-c8-l2), 3.6 s (fedora, many1000 switch-all), 3.8 s
(nixos, many1000 partial), vs 15–70 ms under EEVDF with 10,000 sleepers.

**Mechanism** (counters from `diag/arch-c4`, per second):

| case | dispatch | preempt_wake | victim_local | enq_batch |
|---|---:|---:|---:|---:|
| p10-part-live (ejected) | 347 | 1,532 | **1,532** | 70 |
| fix-part-live | 477 | 392 | 0 | 403 |
| p10-part-many1000-b (ejected) | 394 | 3,492 | **3,492** | 116 |

With `--victim-local`, each `cpu_bound` task preempted by a wakeup (`preempt_wake`) goes back
into its CPU's local DSQ (`enqueue_adaptive`, `scx_bpf_dsq_insert(p, SCX_DSQ_LOCAL, slice,
…)`) with a **fresh** 20 ms slice. When each CPU is preempted more than once per
slice (1,000 sleepers + probe on 4 vCPUs: ~1,000 wakeups/s per CPU; 8 interactive + probe:
~400/s per CPU), the victim never exhausts its slice, the local DSQ is never empty, and
`ops.dispatch()` (the only path that serves `LAT`/`BATCH`) is almost never called. Tasks in
`BATCH` (the main thread that creates the 1,000 sleepers, the extra N hogs in `live`) wait
until the watchdog. The LAT timer only rescues waits in `LAT`, not those in `BATCH`.
This case did not show up on the host: with 24 CPUs, the campaigns (S2: N hogs, none in `BATCH`;
S1: 2N hogs but a single probe at 1 kHz) did not preempt *all* CPUs more than once per
slice.

**Candidate fix** (`vm/p18-patches/victim-local-fix.patch`): the victim stays local only
if the `BATCH` DSQ served by this CPU and `LAT` are empty
(`!scx_bpf_dsq_nr_queued(batch_dsq_of(cpu)) && !scx_bpf_dsq_nr_queued(LAT_DSQ)`, two calls on the
victim path only). `fix` results: 0 ejections out of 27 loads (scale, topo, diag, including
the cases that ejected P10), maximum sleeper delay 0.9–1.2 ms in switch-all with 10,000
threads (P10: 0.39 s, 8.9 ms, 206 ms depending on the target), `many10000` probe p99 74–78 µs on Fedora
(P10: 308–315 µs, EEVDF 191 µs). The hot path is not measured (`bpf_stats` not enabled in the VM).
**Not validated on the host**: an A/B P10 / P10+fix is needed (Gate A, Phase 06/09 campaigns) to
check that P08v's locality (victim cache gain) is preserved where `BATCH` is
empty.

In partial mode, the fix leaves a maximum delay of 75–153 ms at 10,000 sleepers (EEVDF: 15–70
ms). The residual case is not analyzed: it is probably the creation of the 10,000 threads by
the main thread, competing with the hogs.

### 2. Progress guard (`--progress-guard`)

**Design** (`scheduler/userspace/src/progress.rs`, pure logic, 6 unit tests +
CLI test). At each stats interval, from the deltas of existing counters:

| condition | threshold | 13d host | 13d VM (4 / 8 vCPUs) | hackbench host | `sched_yield()` VM |
|---|---|---:|---:|---:|---:|
| "still runnable" stops (`stop_preempted`) /s/CPU | ≥ 2,000 | 20,440 | 70,254 / 35,492 | 30,485 | 80,000–287,000 |
| share of these stops among all stops | ≥ 80% | 100% | 99.8% | 49.4% | 99.9% |
| CPU charged per stop (`run_ns`/stops) | ≤ 10 µs | 1.85 | 3.44 / 3.41 | 16.4 | 3.5–5.1 |
| `ops.enqueue` per runnable stop | ≤ 0.2 | **0.000** | **0.000** | 2.0 | **1.0** |

All four conditions during `--progress-guard-window` consecutive intervals (5 by default,
[2, 60]) trip the guard. The loader logs the reason, detaches (`disabled` state,
`exit = SCX_EXIT_UNREG`), writes `stop_reason = "progress guard"` and
`progress_guard.tripped = {t_s, reason, metrics}` to `stats.json`, then exits with status 1.
The fourth condition characterizes the livelock: tasks hand the CPU to each other via the local DSQ
without going back through the BPF policy. A `sched_yield()` loop (legitimate busy-wait) goes back through
`ops.enqueue` on each yield (ratio 1.0). Without this condition, the guard stopped it wrongly (smoke,
`p10-part-yield` and `p10-sw-yield`).

The second requested detector, "runnable task not run for more than N s", is not
implemented: that is exactly what the sched_ext watchdog already does (`timeout_ms`, 5 s), as
the 6 ejections above show. The gap to fill was the case where tasks run without
making progress. The per-task version (reading `/proc/<tid>/schedstat` of SCHED_EXT tasks) would cost at
least as much as the current census (see §4).

**Calibration** (no load needed): replay of the rule on the `[t] …` lines of all
available `loader.log` files (host: 332 files, 29,446 intervals; VM: 10,673; this
phase: the rest, 54,557 in total). Only `20261114T233743Z-phase09/raw/r1-p13ly.loader.log` (the
13d livelock) trips it, over 1,702 consecutive intervals.

**Reproduction in a VM** (`diag`, BPF from c0b6ddce reapplied in a copy outside the repository,
`vm/p18-patches/local-yield-13d-repro.patch`, `make` scenario 60 s):

| target | P10 | 13d without guard | 13d with guard |
|---|---|---|---|
| arch-c4 | 64 compilations (947 ms) | **3 compilations**, 1 workload stuck (killed), stop at the maximum duration | stop by the guard at ~5 s, then 58 compilations |
| arch-c8 | 120 (495 ms) | **3**, 1 workload stuck | stop by the guard, 113 |

Recorded reason (arch-c4): `livelock: 70254 runnable stops/s per CPU (>= 2000), 99.8% of
stops runnable (>= 80%), 3.44 us of CPU per stop (<= 10.0), 0.000 enqueue per runnable stop
(<= 0.2) for 5 consecutive intervals`. With 2N hogs (`ly-part-live`), 13d in a VM shows up
first as the §1 ejection (the `ly` build contains P10 without the fix).

False positives: **0** over the 163 guarded loads outside `ly` made with the final version of the
rule (diag, scale, topo, long); `max_streak` is 0 everywhere, no suspicious interval, even
isolated. The 2 stops of the three-condition version (smoke, `yield`) are the ones described above.

### 3. Fork/exec/thread storms

arch-c8-l2 (7.2.11) / fedora-previous-c4 (6.19) / nixos-c4 (6.12), 30 s, P10:

| scenario | EEVDF /s | P10 partial /s | P10 switch-all /s | max probe p99 (EEVDF → P10 partial / sw) µs |
|---|---|---|---|---|
| fork (arch) | 28,101 | 23,630 | 23,799 | 415 → 88 / 32 |
| fork (fedora) | 20,301 | 18,775 | 21,167 | 1,717 → 72 / 52 |
| fork (nixos) | 22,157 | 21,808 | 21,939 | 1,015 → 158 / 76 |
| exec (arch / fedora / nixos) | — | 16,898 / 10,493 / 3,692 | 17,004 / 10,363 / 3,618 | 127 / 220 / 767 (partial) |
| threads (arch / fedora / nixos) | — | 36,395 / 32,587 / 43,525 | 36,965 / 34,763 / 47,580 | 65 / 63 / 103 (partial) |
| make -j2N (arch / fedora) | 128 / 72 builds | fix: 121 / 73 | 121 / 72 | 2,127 / 3,308 → 966 / 981 (p50: 9 → 193 / 300) |

- No ejection, no fork failure, no child in error. `init_task` = `exit_task` in
  each case: 0.3 to 1.4 million tasks per case. Task storage does not leak (slab back
  to its level). Options `lt`, `wg`, `llc`, `hill`: same orders of magnitude, without incident
  (`summary.md` of `p18-scale`).
- **Fork throughput under P10 −16% on Arch 8 vCPUs** (−7% in partial and +4% in switch-all on
  Fedora, equal on NixOS; one repetition); `make` −5% (Arch) / equal (Fedora).
- **`fork()` latency seen by the parent**: maximum 4–6 ms (Arch), 24–84 ms (Fedora), 3–23 ms
  (NixOS) under P10, vs ~1.2 ms under EEVDF. The parent, very active, is preempted by its own
  children (`LAT` by default as long as they are not classified).
- **Probe median under `make`: 193–300 µs (P10, partial or switch-all, with or without fix)
  vs 8.6–9.4 µs (EEVDF)**; under `exec`, 17–131 µs. The value (~ the 250 µs period of the
  LAT timer) suggests that the probe waits for a timer tick behind the compiler processes,
  newly created and unclassified (`TW_CLASS_UNKNOWN` → `LAT`, 20 ms slice
  without class slices). Hypothesis not verified. On the host, R1 gives a probe p50
  of 11.8 µs (`p13s`) vs 9.54 µs under EEVDF (`20261115T123506Z-phase09`): the 190–300 µs
  of the VM **do not reproduce** on the host.

### 4. Many tasks

10,000 sleepers + N hogs, 30 s, arch-c8-l2 (Fedora: same conclusions; NixOS caps at 4,658
threads per process in the guest, EAGAIN from `pthread_create`: a limit of the environment, the
probe could not start beyond that).

| config | mode | sleepers: p99 / max delay | max probe p99 µs | max census ms | slab MB (start → max) |
|---|---|---|---|---|---|
| EEVDF | — | ≤ 1 ms / 70 ms | 62 | — | 80 → 193 |
| P10 | partial | ≤ 128 µs / 378 ms | 19 | 160 | 100 → 213 |
| P10 | switch-all | ≤ 128 µs / 390 ms | 17 | 149 | 108 → 213 |
| `lt` / `wg` / `llc` / `hill` | partial | max 1.2 s / 1.5 s / 0.66 s / 0.51 s | 17–19 | 159–161 | → 209–213 |
| fix | partial / switch-all | max 145 ms / **0.9 ms** | 17 | 143–162 | → 208–209 |

- Memory: +~110 MB of slab for 10,000 threads, identical under EEVDF (kernel stacks and
  `task_struct`). BPF task storage cannot be told apart from this noise. Loader RSS: 4–6 MB
  (19 MB on NixOS, identical static binary: measurement difference not analyzed).
- **Loader cost**: the `/proc/*/task/*/sched` census (check for partial-mode
  violations) takes **~16 ms per 1,000 threads** per interval: 160–195 ms per second at
  10,000 threads, i.e. 16–20% of a vCPU. Interval lateness stays ≤ 16 ms (`max_late_ms`).
  The guard and the stop on violation stay timely, but this cost grows linearly.
- No overflow or counter drift (u64; `slice_ns`, the fastest, reaches 2.3·10¹³ in
  30 min, ~10⁵ years before overflow).

### 5. Topologies (2 to 16 vCPUs, 1 to 8 LLCs)

`mixed` case, 60 s (max probe p99, µs):

| target | EEVDF | P10 partial | P10 sw | llc partial | llc sw | fix partial |
|---|---:|---:|---:|---:|---:|---:|
| arch-c2-l2 | 2,790 | 196 | 229 | 193 | 188 | 126 |
| arch-c4-l4 | 3,048 | 60 | 61 | 60 | 60 | 50 |
| arch-c8-l8 | 2,842 | 35 | 35 | 35 | 35 | 29 |
| arch-c16-l2 | 60 | 25 | 24 | 24 | 24 | 22 |
| arch-c16-l4 | 51 | 24 | 25 | 24 | 24 | 22 |
| arch-c16-l8 | 47 | 24 | 24 | 24 | 24 | 22 |

The 66 `topo` loads all detach cleanly, except `p10-part-live` on arch-c4-l4
(the §1 ejection) and the hotplugs (below). `--llc-batch` works from 2 to 8 LLCs (including
1 CPU per LLC) without incident.

**Hotplug** (15 cases: 6 targets × partial P10 / switch-all llc, diag arch-c4/c8 switch-all, smoke arch-c4 partial): when
the last CPU goes offline, the kernel detaches Aegis (`SCX_EXIT_UNREG_KERN`, `exit_code` =
`0x1000100000000` = `SCX_ECODE_ACT_RESTART | SCX_ECODE_RSN_HOTPLUG`, message `cpu N going
offline, exiting scheduler`, `ext.c` `handle_hotplug()`). The loader exits with status 0 and the
workloads continue under EEVDF; bringing the CPU back online goes without incident. No kernel
error. Fixed here: the `run_ns_le_capacity` invariant used the number of CPUs **after**
the offlining and failed wrongly (smoke). It now takes the maximum between start and end.

### 6. Long run (30 min, `mixed` load, 8 vCPUs)

| run | probe p99 per minute (µs) | ejection | max slab | `init_task`/`exit_task` |
|---|---|---|---|---|
| P10 switch-all (arch-c8-l2) | 24–34, stable; 24 → 30 after 20 min | no | 81 → 96 MB | 304,712 / 304,712 |
| P10 + hill partial (arch-c8) | 24–33, same profile | no | 81 → 95 MB | 304,722 / 304,722 |

- No drift: the step from 24 to 30 µs around 20 min appears in both runs at the same time,
  so it is tied to the load, not the scheduler (see below).
- **autotune hill over 30 min**: 375 windows, 191 trials, 184 rollbacks, 6 acceptances;
  final configuration `lat_timer` 1 ms (instead of 250 µs), with no measurable gain on the probe.
  **Hill does not converge**: it keeps trying permanently, so it perturbs the
  configuration endlessly. To be considered before making it a default (automatic freeze after K consecutive
  rejections, for example).
- Both runs report "1 workload stuck": this is a **harness defect**, not an Aegis one. The
  pingpong restart loop (capped at 600 s by `synth-load`) waits 598 s *after* the end
  of the previous one: pingpong ran from 0 to 1,198 s then from 1,796 s to the end, and the last
  instance exceeded the bound (it was running normally, `pp2.err`). This pingpong gap also
  explains the probe's step.

## Recommendations (before any wider use)

1. **Fix `--victim-local`** (P10 by default): integrate the candidate fix or a
   variant (keep the remaining slice rather than a fresh slice, or go through `BATCH` after K
   consecutive local re-insertions), then A/B on the host (Gate A + Phase 06 + Phase 09 + omn)
   and add to Gate A a "2N hogs + interactive" case and a "1,000 sleepers + N hogs" case on few
   CPUs (for example by restricting affinity to 4 CPUs), which reproduces the ejection on the host in
   partial mode.
2. **Add `--progress-guard` to campaigns** (zero cost, no false positive observed);
   consider it as a default after a full host campaign with the guard active.
3. **Hotplug**: either implement `ops.cpu_online/offline` (no more detach), or
   restart automatically in the loader when `exit_code` carries `SCX_ECODE_ACT_RESTART`
   (as the scx schedulers do), with a bound on restarts.
4. **Cost of the `/proc` census**: space it out (for example every 10 s, or only when
   `enable` changes) or replace it with a BPF counter; today ~16 ms per 1,000 threads
   per second.
5. **Median latency under `make`** (190–300 µs vs 9 µs): measure the probe p50 under R1
   on the host; if confirmed, study the classification of newly created tasks (`UNKNOWN`
   → `LAT` with a 20 ms slice).
6. **Autotune hill**: add a stopping criterion.
7. Not tested: 32 vCPUs (≤ 16 vCPU rule), NUMA, Debian sid (not run, for lack of time), more than one
   repetition per point.

## Test plan and acceptance checklist

- [x] Guard logic unit-tested (`progress::tests`, 6 tests including real samples
  from the host and the VMs) and via CLI (`progress_guard_is_opt_in_and_bounded`).
- [x] `make test` (fmt, clippy `-D warnings`, unit and integration tests): see the commit.
- [x] 13d livelock reproduced in a VM and detected by the guard.
- [x] Each ejection recorded, with its logs and its cause.
- [ ] Roadmap exit criterion ("no ejection or regression at scale"): **not met**
  by P10 (§1 ejections); met in a VM by the candidate fix, **to be validated on the host**.
- [ ] Hierarchical per-cgroup fairness: out of scope.

## Validation on the host (main agent, 2026-11-15)

**Reproduction** (`benchmarks/results/20261115T120701Z-p18-host-stall`, script `stall-host.sh`
in the folder; partial mode, workloads restricted to CPUs 0–3 by `taskset`, `--progress-guard`
active):

| case | P10 (current default) | P10 + `--victim-drain` |
|---|---|---|
| 8 cpu-burn + 8 interactive + probe | **`SCX_EXIT_ERROR_STALL`**, probe p99 20 µs, max 3.8 ms | `SCX_EXIT_UNREG`, probe p99 6.5 µs, max 15 µs |
| 1,000 sleepers + 4 cpu-burn + probe | **`SCX_EXIT_ERROR_STALL`**, probe p99 30 µs, max 1.7 ms | `SCX_EXIT_UNREG`, probe p99 7.6 µs, max 62 µs |

The stall described in the VM is therefore real on the host, as soon as Aegis tasks are confined to few
CPUs (affinity, container, cpuset cgroup). The fix is integrated as the option
`--victim-drain` (`aegis.bpf.c`, victim path; `gate-a.sh` accepts it). Full campaign
(Gate A 0/12/48 hogs, S1–S6, R1–R9; eevdf, default, default + victim-drain, + prev-idle) in progress
before promotion.
