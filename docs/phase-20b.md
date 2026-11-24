# Phase 20b — Conformance audit: report

> 2026-11-15/16. Host part: main agent, partial mode, unprivileged workloads
> (`benchmarks/scripts/phase20b.sh`). Root part (hotplug, suspend, RT): sub-agent, in a VM,
> see `docs/phase-20b-vm.md`.

## Method (host)
`stress-ng --cpu 1` hogs pinned to CPU 5 compete for that CPU; each one's share is
its CPU time (utime+stime, `/proc/PID/stat`) over a fixed 10 s window, measured while all of them
are running (start and end excluded). First version (shares computed from bogo-ops over the whole
duration) discarded: a nice 19 hog started late runs alone at the end, which biased the share.
3 rounds; under Aegis the hogs are `SCHED_EXT` (`chrt -e 0`, nice kept).

## Results

| test | expected | EEVDF | Aegis before (`211836Z`) | Aegis + `--fair-keep` (`213413Z`) |
|---|---|---|---|---|
| nice 0 vs nice 5: share of nice 0 | 75.3% | 75.3% | 50.0% | **75.1%** |
| nice 0 vs nice 19 | 98.6% | 98.6% | 50.1% | **98.9%** |
| nice 0 / 0 / 10: share of nice 10 | 5.1% | 5.1% | 5.4% | 5.4% |
| 24 nice 0 + 24 nice 19, not pinned | 98.6% | 95.4–95.8% | 72.4% | **93.3%** |
| normal vs `SCHED_IDLE`: share of normal | ≈ 100% | 99.8% | 5.0% | 5.0% (partial mode, see limits) |
| cgroup `cpu.weight` 100 vs 1000: share of 100 | 9.1% | 9.1% | 50.0% | 50.0% (not handled) |
| cgroup `cpu.max` 20% | 20% | 20.0% | 100% | 100% (not handled) |
| C5 affinity changed every 20 ms | no ejection | 30,362 bogo/s | 30,939 | 30,958 |

0 ejections.

## Gap fixed: `nice` between two tasks → `--fair-keep` (ADR 0018, promoted)
When the current task's slice expires, `dispatch()` is called **before** that task
is put back in the queue (`balance_one` → `ops.dispatch`, then `put_prev_task_scx`). Taking the head
of the queue unconditionally makes two tasks strictly alternate whatever their weights. With
`fair_keep`, a non-latency task whose charged vtime is not after the head keeps its CPU for
a new slice. Evidence and full campaign: ADR 0018. Promoted into the default on 2026-11-16
with the user's agreement; Gate A 0 failures at 0/12/48 on the promoted binary
(`20261115T234822Z`, `234842Z`, `234903Z`).

## Gap fixed (code, not measured): restart after hotplug
The loader reloads the scheduler after an `SCX_ECODE_ACT_RESTART` exit (CPU hotplug),
like the scx schedulers (`--no-restart`, `--restart-max`). Details and unit tests:
`docs/phase-20b-vm.md`. The VM runs did not complete: **not tested** in real conditions.

## Known limits (not fixed)
- **cgroups**: Aegis does not implement `ops.cgroup_set_weight` / `cgroup_set_bandwidth` /
  `cgroup_set_idle` (present in `kernel/sched/ext/internal.h` 7.2.11). `cpu.weight` and
  `cpu.max` are ignored: a service limited to 20% gets 100%.
- **`SCHED_IDLE` in partial mode**: `chrt -i` replaces the `SCHED_EXT` policy; the task stays
  in the fair class, which goes before sched_ext. It therefore takes 95% of the CPU against a
  `SCHED_EXT` task. A property of partial mode, not of Aegis; in switch-all it would be on sched_ext
  (not measured).
- **RT, suspend/resume, daily switch-all in a VM with a desktop**: not tested (VM runs lost,
  see `docs/phase-20b-vm.md`). Host: `sched_rt_runtime_us` = 1,000,000 and `ulimit -r` 0, no
  RT test possible without root.

## Exit criterion
Each item measured, or listed as a limit: **met for the host part**; RT, suspend and
hotplug remain "not tested".
