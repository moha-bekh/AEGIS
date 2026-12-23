# ADR 0008 — Where to measure task behavior (Phase 02)

- Status: accepted (2026-11-13, start of Phase 02)

## Context
Phase 02 must measure, per task, CPU bursts, wakeup latency, queue wait, blocked
time (S/D), preemptions and migrations, and show that these measurements distinguish labeled
workloads. Phase 01 showed that EEVDF and Aegis must be compared **with the same
instrumentation**, and that every BPF measurement must be checked against an independent source (lessons R1–R3).

## Options
1. Aegis callbacks (`runnable/running/stopping/quiescent`): sees only
   `SCHED_EXT` tasks, and only when Aegis is loaded; does not see state D.
2. `tp_btf` observer on `sched_wakeup(_new)`, `sched_switch`, `sched_process_fork/exit`:
   independent of the scheduler, sees `prev_state` (S vs D), identical cost under EEVDF and Aegis.
3. `/proc/<pid>/task/<tid>/schedstat` + `status` (`procstat-sampler`, Phase 02.0): unprivileged,
   coarse, but **independent of BPF**.

## Decision
- **Main measurement: the `tp_btf` observer (option 2)**, delivered as the subcommand
  `aegis-sched observe` (same build chain, same `vmlinux.h`, same sudoers rule).
- The aggregation logic lives in a shared BPF header (`scheduler/bpf/taskwin.bpf.h`),
  called by abstract events (wakeup, entry on CPU, exit from CPU with state, task
  exit). It will be plugged into the Aegis callbacks in 02.1/Phase 03, when classification
  has to live in the scheduler — same definitions, same format.
- **Systematic cross-validation** against `procstat-sampler` (cpu_ns, queue wait,
  voluntary/involuntary context switches).
- Per-task state in `BPF_MAP_TYPE_TASK_STORAGE` (freed with the task, no PID confusion);
  exported identity `(pid, tgid, start_time)`.
- Filtering: set of watched tgids (map), automatically extended to children through
  `sched_process_fork`; optional "whole system" mode.
- Export: one record per task and per window in a ring buffer, losses counted
  (`docs/schemas/taskwin-v1.md`).

## Consequences
- Root required for the observer (covered by the `aegis-sched` sudoers rule).
- A window is emitted only on an event of the task: a task asleep for a long time
  emits a longer window when it wakes up (actual duration exported).
- The cost (one `bpf_ktime_get_ns` + one task storage access per event) must be measured:
  ABA with/without observer and `kernel.bpf_stats_enabled` (step 02.4).
