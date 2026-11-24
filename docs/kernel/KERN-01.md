# KERN-01 — Aegis as an EEVDF patch (plan step 8, variant B), kernel 7.3.5, VM

> 2026-11-23. Plan step 8 ("B: Aegis as an in-kernel EEVDF patch, BORE-style, in a VM first").
> User: "ok go faire 1 puis on lance 2". VM only: nothing was installed or loaded on the host.

## Question
TUNE-01 showed what stock EEVDF knobs cannot do: a per-wakeup decision, and the handling of
short-lived tasks that end before they are classified (R1 kernel build, R7 desktop). The
Phase 28 port (`docs/phase-28-kernel.md`, kernel 7.2.11) put the `p10` policy into
`kernel/sched/fair.c`. Does that port, brought to 7.3.5 and to the current default, keep Aegis's
latency gains and drop the sched_ext mechanism cost?

## The patch
- Branch `aegis-fair-7.3` in the worktree `~/dev/AEGIS-kernel`, on `v7.3.5` (the host
  kernel). Exported to `vm/kfair/patches/aegis-fair-7.3/` (4 patches, 6 files, +866 / −7).
  1. The Phase 28 port, rebased. Conflicts with 7.3: `requeue_delayed_entity` (`h_nr_queued`),
     `wakeup_preempt_fair` (resched-pending exit now only without `PREEMPT_SHORT`),
     `put_prev_task_fair` (curr put back in the tree).
  2. 7.3 API changes: `set_next_buddy()` takes the cfs_rq; `find_matching_se()` is gone (flat
     hierarchy).
  3. The rules made default since Phase 28, each behind its own `SCHED_FEAT` (all off by default,
     so the kernel is EEVDF until they are switched on):

| sched_ext rule | kernel feature | port |
|---|---|---|
| ADR 0026 `--preempt-unknown` | `AEGIS_PREEMPT_UNKNOWN` | an unclassified wakee may preempt a cpu_bound task |
| ADR 0030 `--preempt-mixed` | `AEGIS_PREEMPT_MIXED` | a mixed wakee with CPU share ≤ 500‰ may preempt a cpu_bound task |
| ADR 0035 `--unknown-churn-pm 150` (+ 5 ms `unknown_batch`) | `AEGIS_CHURN` | per-CPU run time of unclassified tasks, 500 ms windows rolled by `cmpxchg`; above 150‰ of the machine for 2 windows, an unclassified task whose current burst ≥ 5 ms is treated as mixed (no short slice, no preemption) |
| ADR 0036 `--lat-cpu-cap 800` gated at 250‰ | `AEGIS_LATCAP` | same windows; latency-class tasks above 800‰ (600‰ while on, off after 6 cool windows) are treated as mixed |
| ADR 0022 automatic massive background | `AEGIS_AUTOBG` (patch 4) | 128-slot table of comm groups (jhash of `comm`), fed at each classifier window close; at each 500 ms gate roll, a group of ≥ 32 tasks using ≥ 4 CPUs with a mean burst ≤ 500 µs is background: its tasks are treated as cpu_bound |

The class demotion lives in `aegis_cls()` (effective class), so the slice, preemption, victim and
timer paths all see it. New counters in `aegis_stats`: `unk_hot`, `lat_hot`, `preempt_unknown`,
`preempt_mixed`, `bg_group`.

## Method
- `vm/kfair/run-vm.sh --mode b8 --rounds 3`: QEMU/KVM, 16 vCPUs (2 sockets), 8 GiB, the same
  kernel binary for all configurations, order rotated per round.
- Configurations: `eevdf` (all `AEGIS_*` off), `kaegis` (all on, 14 features), `scx` (all off,
  current `aegis-sched` default loaded with sched_ext, partial mode).
- Workloads W1–W6 as in Phase 28, plus two new ones (`vm/kfair/guest-init.sh`):
  - W8: 8 interactive threads beside N CPU hogs (phase06 S2);
  - W9: 8 interactive threads beside N loops of 60 ms `cpu-burn` processes, the build-like case
    where tasks end before they are classified.
- Smoke first (`vm/results/20261123T142448Z-kfair-smoke`, 1 round), a first campaign without
  `AEGIS_AUTOBG` (`vm/results/20261123T142708Z-kfair-b8`), then the final one with it
  (`vm/results/20261123T145803Z-kfair-b8`, kernel `68856bfc3`). 0 abnormal sched_ext exits
  (`SCX_EXIT_UNREG` at each stop).

## Results (final campaign, medians of 3 rounds, VM)
| workload | EEVDF | Aegis in the kernel | Aegis via sched_ext |
|---|---|---|---|
| W8 interactive + N hogs, p99 | 1,151 µs | **10.5 µs** | 12.1 µs |
| W9 interactive + short tasks, p99 | 2,774 µs | **146 µs** (−95%) | 977 µs (−65%) |
| W9 interactive + short tasks, p50 | 8.67 µs | 8.78 µs | 28.5 µs |
| W9 short tasks completed | 1,696 | 1,568 (−8%) | 1,648 (−3%) |
| W1 probe, 2N hogs, p99.9 | 2,270 µs | 65.5 µs [14..218] | 15.3 µs |
| W1 probe, 2N hogs, p50 | 3.87 µs | 3.77 µs | 5.98 µs |
| W4 client/server, requests/s | 118,256 | 116,617 (−1.4%) | 113,916 (−3.7%) |
| W5 rpc chain, requests/s | 56,845 | 56,517 (−0.6%) | 54,558 (−4.0%) |
| W5 rpc chain, p50 | 66.0 µs | 67.6 µs | 75.8 µs |
| W3 hackbench, duration | 3.10 s | **3.21 s (+3%)** | 4.37 s (+41%) |
| W3 hackbench, probe p99.9 | 3,591 µs | 463 µs | 162 µs |
| W6 CPU throughput, N hogs | 23,912 | 23,981 | 23,927 |

Effect of `AEGIS_AUTOBG` (first campaign without it → final): hackbench +21% → +3%, W9 p99
251 → 146 µs, W9 short tasks completed 1,696 → 1,568 (−8%), W1 p99.9 18.9 → 65.5 µs (one round
218). `bg_group` fired 7 windows in each W3 run, 20–22 in W9 and 1 in W1.

## Reading
- **The latency gains survive in the kernel.** Interactive p99 beside hogs is divided by 110
  (sched_ext: 95), and the worst wakeup under saturation by 35 (sched_ext: 150).
- **Short-lived tasks: the case TUNE-01 could not handle.** Beside a stream of 60 ms processes,
  the kernel version divides the interactive p99 by 19, against 2.8 for sched_ext, and keeps the
  median at EEVDF's level (sched_ext: ×3.3). Both gates fired (`unk_hot`, `bg_group`). Cost: the
  short tasks complete 8% less often, since `AEGIS_AUTOBG` tags the 60 ms loops as background.
- **The mechanism cost goes away.** Client/server throughput is at −1.4% and −0.6% of EEVDF,
  against −3.7% and −4.0% for sched_ext; the rpc chain median is EEVDF's. This matches Phase 28
  and Phase 42: most of Aegis's server gap is the sched_ext path, not its policy.
- **Hackbench is closed.** With `AEGIS_AUTOBG`, the kernel version is 3% slower than EEVDF in
  this VM (sched_ext: 41%), and its probe tail under hackbench is still 8× better than EEVDF's
  (463 µs against 3,591; sched_ext 162).
- **Open, then closed by the ablation:** the W1 p99.9 went from 19 to 66 µs between the two
  campaigns (one round 218 µs); the ablation shows it is noise, not `AEGIS_AUTOBG` (below).
  W9 completions are 8% below EEVDF.
- **Not measured:** real applications (root over 9p, no disk), energy, cgroups, the host. ~7
  samples beyond p99.9 per run, so p99.9 is noisy.

## Ablation of the 5 new features (`vm/results/20261123T164315Z-kfair-ablation`)
All 14 features on, then each new one off in turn; W1, W3, W4, W8, W9; 3 rounds, order rotated.
Medians; Δ against all on.

| feature off | W9 p99 (all on: 141 µs) | hackbench (3.27 s) | hackbench probe p99.9 (272 µs) | W1 p99.9 (16.7 µs) | W4 req/s |
|---|---|---|---|---|---|
| `AEGIS_CHURN` | **427 µs (+204%)** | ≈ | 189 µs | ≈ | ≈ |
| `AEGIS_LATCAP` | 200 µs (+42%) | ≈ | 186 µs | ≈ | −0.5% |
| `AEGIS_AUTOBG` | 196 µs (+40%) | **3.69 s (+13%)** | 691 µs (+154%) | ≈ | ≈ |
| `AEGIS_PREEMPT_UNKNOWN` | 182 µs (+30%) | ≈ | **74.5 µs (−73%)** | 24.1 µs (+44%) | ≈ |
| `AEGIS_PREEMPT_MIXED` | 152 µs (+8%) | ≈ | 220 µs | ≈ | ≈ |

- Every gated rule earns its place on the short-lived-task case; `AEGIS_CHURN` most of all
  (without it W9 p99 triples).
- `AEGIS_AUTOBG` is what closes hackbench (+13% without it) and halves its probe tail.
- `AEGIS_PREEMPT_UNKNOWN` trades: it worsens the probe tail under hackbench (272 against 74.5 µs)
  and helps W1 and W9. Kept, as in the sched_ext default.
- `AEGIS_PREEMPT_MIXED` is neutral here; it targets game loops (GAMING-01), not measured in the VM.
- **The W1 p99.9 regression of the final campaign was noise**: here all-on gives 16.7 µs
  (one round 177), and turning `AEGIS_AUTOBG` off does not change it (16.5).
- **W9 completions**: all six configurations complete 1,568–1,584 short tasks, so the −8% against
  EEVDF (1,696) is the policy as a whole (short tasks wait behind the interactive threads), not
  `AEGIS_AUTOBG`.

## Next
1. Done: ablation (above). All 14 features stay on in `linux-aegis`.
2. Variant A (step 9): a full fair-class replacement, in the VM.
3. Step 10: `linux-aegis`, a package of 7.3.5 + this patch with the `AEGIS_*` features on at boot.
   Booting the host on it needs the user's OK.

## Checklist
- [x] design note (this file), patch exported, all features off by default
- [x] VM smoke, then 3-round campaign, raw data in `vm/results/`
- [x] results with the noise caveats (VM, 3 rounds, ~7 samples beyond p99.9)
- [x] hackbench (ADR 0022 port, `AEGIS_AUTOBG`): +21% → +3%
- [x] ablation of the 5 new features
- [ ] real applications on bare metal
