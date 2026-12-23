# Phase 41 — The remaining gaps: idle power, client/server throughput, light-server energy

After the 2026-11-19 remeasurement (`docs/remeasure-2026-11-19.md`), three measurements still
favoured EEVDF: saturated request/response throughput (R8, −5.4%), the service chain (R9,
−5.0%) and the energy per request of a small, almost idle server (E2, +8.9%). The same run also
measured, for the first time, the package power of an idle machine with Aegis loaded: +2.8 W
(+16.5%).

## 1. Idle power: found and fixed

**Diagnosis.** With Aegis loaded in partial mode and nothing switched to `SCHED_EXT`:
- the counts of wakeups, hrtimers and IRQs per second (bpftrace, 10 s, Aegis loaded against
  not loaded) did not differ: the LAT timer does not fire;
- the loader (`aegis-sched start`) used **2.6% of one CPU**: each second it scanned every
  `/proc/<pid>/task/<tid>/sched` (1,135 threads on this desktop) to check that no thread
  without the `SCHED_EXT` policy ran on sched_ext. That census cost 21 ms per pass
  (`loop_timing` in `stats.json`);
- the kernel still called `ops.dispatch()` each time a CPU went idle: about 2,300 calls/s at
  1.1 µs each (`bpf_stats`), with nothing to dispatch.

**Fixes** (all in the default):
1. The partial-mode check moves into the kernel: `ops.enable()` counts a task entering
   sched_ext without the `SCHED_EXT` policy (counter `policy_violation`; `p->policy` is set
   before the class switch, `__setscheduler_params()` precedes `switching_to_scx()`). The loader
   reads that counter every second and detaches if it moves. The full `/proc` census still runs,
   as defence in depth, every 30 intervals (30 s) or at once when the counter moves.
2. `nr_ext_tasks` (enable − disable): `ops.dispatch()` returns at once when no task is on
   sched_ext.

**Result.** Loader 2.6% → 0.63% of one CPU (loop 25.6 → 4.4 ms per second);
`aegis_dispatch` at idle 1,101 → 117 ns per call. Energy campaign `20261119T063132Z-phase32-energy`
(3 rounds): idle (E0) 18.7 W EEVDF against **18.1 W** Aegis (was +2.76 W, now −0.6 W, within
noise); E1 (8 interactive threads) 33.6 W both.

## 2. Client/server throughput: not the cost of the BPF code

`phase28-cost.sh` (per-program `bpf_stats`), Q5 = rpc 24 clients / 4 servers:
- Aegis spends ~2 µs of BPF per wakeup (60% of one CPU in total); the largest item is
  `dispatch` (723 ns per wakeup), then `select_cpu` (495), `stopping` (340), `runnable` (190),
  `running` (170).
- 99.99% of `dispatch()` calls found nothing (2,479,997 misses of 2,480,023): every wakeup went
  to an idle CPU from `select_cpu`, and each idle transition walked LAT, the four BATCH DSQs and
  the steal paths.

**Fast exit** (`fast_dispatch`, default; `--no-fast-dispatch` removes it): when there is no prev
to keep and every DSQ that `dispatch()` serves is empty (`scx_bpf_dsq_nr_queued`, the same
unlocked read as the full path; THROTTLE is drained by its own timer), return at once (counter
`dispatch_empty`). Q5: `dispatch` 734 → 433 ns per wakeup, total BPF −15% (59.7% → 51.0% of a
CPU, `20261119T0*-phase28-cost`).

**But throughput does not move**: Q5 154,140 → 154,189 req/s. A second experiment bounds the
cost of the statistics counters: a build with every counter except the safety ones disabled
(`--lean-stats`, not kept) lowered BPF to 48.1% of a CPU, again with no throughput change
(154,395 against 154,359). Both cuts act off the critical path (CPUs going idle) or are too
small. This confirms Phase 28 (`docs/phase-28-kernel.md`): a minimal policy under sched_ext
(`scxsimple`) loses as much as Aegis on rpc (−5% against −6%), while the same Aegis policy
written in the kernel is at −1%. The remaining 4–5% belongs to the sched_ext mechanism (ext
class path, no `wake_affine`); recovering it needs a kernel-side change, to be prototyped in a
worktree and tested in a VM only.

## 3. Light-server energy (E2)

E2 stays at +6 to 9% energy per request (`20261119T063132Z`, `20261119T065405Z`; the second run
is noisy, E0 ranging 24 to 31 W with the desktop in use). The extra IPIs are small: over 8 s of
E2, 173k against 162k remote-wakeup IPIs (+7%), fewer migrations under Aegis. Placing the wakee
next to the waker at low load (`--sync-affine`, Phase 33) remains the known lever; it costs
throughput under load and stays opt-in.

## 4. Promotion campaign

Gate A of the new default: first run 1 failure at each level, `dispatch_split` (the loader's
invariant `dispatch = hit + miss + fair_keep` did not know the new exit; bookkeeping only, every
other invariant held). Invariant fixed (`+ dispatch_empty`), Gate A again: 0 failures at 0, 12
and 48 hogs (`20261119T075007Z-gate-a-aegis`, `…075038Z…-hogs12`, `…075109Z…-hogs48`).

Full campaign, 3 rounds, `aegis-x` = default + `--no-fast-dispatch` (`20261119T070453Z-phase06`,
`20261119T072022Z-phase09`): every measurement within noise between the two; R5 hackbench
18.6 against 19.0 s. Against the 02:00 remeasurement, several tails are slightly higher in both
columns (S1 p99.9 18.5 and 17.8 against 12.4 µs, R7 interactive p99 47.5 [39.7..49.6] and 39.1
against 40.8 µs); the fixes do not touch scheduled tasks (`nr_ext_tasks` acts only with zero
tasks, the census is userspace) and the morning runs had the desktop in use: run-to-run drift.

## 5. Decision

ADR 0027: the in-kernel partial-mode check, the sparse census, the `nr_ext_tasks` exit and the
`fast_dispatch` exit are the default. The R8/R9 gap is documented as a sched_ext mechanism cost;
the next step there is a kernel prototype (VM only).

## Acceptance checklist

- [x] idle power diagnosed (bpftrace, loader CPU, bpf_stats) and fixed, energy campaign
- [x] BPF cost per program measured; fast exit; two experiments bounding the BPF-cost hypothesis
- [x] Gate A 0/12/48: 0 failures (after the invariant fix); full campaign within noise
- [x] ADR 0027
