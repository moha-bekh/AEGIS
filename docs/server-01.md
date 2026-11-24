# SERVER-01 — Workload model, observation only (`--groups`)

> Part IV, `docs/server-roadmap.md`. Observation only: no scheduling decision reads these rows.
> Status: implemented and validated 2026-11-19 (opt-in; H-A.1 and H-A.2 pass, H-A.3 partly).

## Design note

**Identity.** A workload is a cgroup v2 leaf, identified by its 64-bit cgroup id
(`p->cgroups->dfl_cgrp->kn->id`, the inode number of its directory under `/sys/fs/cgroup`).
Never process names. Grouping to an ancestor (a systemd `*.service` or `*.scope`) is left to the
reader of the rows (the path is exported), not done in BPF.

**State** (`scheduler/bpf/aegis.bpf.c`, `feat_groups`):
- `grp_stats`, LRU hash, 4096 rows, key = cgroup id: CPU time, run-queue wait, wakeups, runs,
  time of the last update.
- `grp_edges`, LRU hash, 4096 rows, key = (waker cgroup id, wakee cgroup id): wakeup count.
- Per-task pending deltas in `tw_state` (`grp_cpu`, `grp_wait`, `grp_wakes`, `grp_runs`,
  `grp_ewakes`, `grp_waker`), added to the group row every 16 runs, 1 ms of CPU time or 10 ms
  (`stopping()`, `tick()` for a task that keeps its CPU, `exit_task()`): a snapshot misses at
  most that much per task. Edge weights are the wakeups since the last flush, attributed to the
  last waker's group. CPU time comes from `se.sum_exec_runtime`, the source the classifier already uses;
  run-queue wait from the classifier's `t_runnable` (read in `running()` before
  `tw_on_switch_in()` consumes it). `--groups` therefore needs the classifier.
- No `ops.cgroup_*` callbacks: a removed cgroup's row ages out of the LRU map (cgroup ids are
  never reused), so no cleanup path can race with task exit or cgroup removal. Loss on exit:
  the CPU time of the last slice of an exiting task (at most one slice).
- The waker is the task running on the CPU that calls `runnable()` with `SCX_ENQ_WAKEUP`,
  outside interrupt context (`wg_in_irq()`, Phase 13: NMI, hard IRQ, serving softirq); wakeups
  from interrupts (timers, NIC receive) or from the idle task have no edge. The first Gate A
  run, without that filter, attributed 19,968 timer wakeups of the probe to the hogs' group.

**Export.** `stats.json` → `groups`: the 64 groups with the most CPU time and the 64 heaviest
edges, each id named by its path (`scheduler/userspace/src/groups.rs`, path cache rescanned
when an id is unknown). Cumulative since load; a reader takes differences between two files.

## Hypothesis H-A and refutation (from `docs/server-00.md` §6)
1. Per-group CPU time within 2% of the cgroup's `cpu.stat` `usage_usec` over the same window,
   for a group whose tasks are all on sched_ext (partial mode, `chrt -e 0`, SERVER-02 tenants).
2. Cost under 100 ns per wakeup (`phase28-cost.sh`, Q5 and Q6, `--x --groups` against the
   default: BPF ns per wakeup).
3. No effect on scheduling: Gate A, then `phase06`/`phase09` within noise of the default.
Refuted if any of the three fails.

## Safety tests
- cgroup removed while its tasks run, removed and recreated under the same name (new id),
  task moved between cgroups mid-run (its next flush goes to the new group; the pending wait
  of the old one is charged to the new one: at most one slice of error);
- fork storms (Phase 18 tools) with `--groups`: Gate A at 0/12/48 hogs;
- LRU full (more than 4096 groups): rows evicted, no error, counts `group_rows`.

## Test plan
1. Unit tests (`groups.rs`: row parsing, id → path from inodes, sorting and cut).
2. Gate A with `--groups` (0/12/48 hogs).
3. H-A.1: SERVER-02 tenants, `cpu.stat` against the rows (script to add).
4. H-A.2: `phase28-cost.sh --cfgs eevdf,aegis,aegis-x --x "--groups" --only Q5,Q6`.
5. H-A.3: full campaign only if 1–4 pass and the mode is to be kept as an option.

## Results
Three iterations; every step kept.

| version | H-A.1 (CPU vs `cpu.stat`, 3 runs) | H-A.2 (BPF ns per wakeup, Q5 / Q6) | Gate A |
|---|---|---|---|
| flush in `stopping()` only | API ±0.2%, batch −0.9 to −3.5% | — | 0 failures; false edges |
| + IRQ filter, + flush in `tick()` | ±0.04% | +273 / +295 ns (`20261119T154949Z-phase28-cost`) | 0 failures |
| batched flushes (kept) | **±0.06%** | **+87 / +90 ns** (`20261119T155407Z-phase28-cost`) | **0 failures** (`155809Z`, `155840Z`, `155911Z`) |

- H-A.1 test (`benchmarks/scripts/server01-accuracy.sh`: `aegis-sched start --groups`, an API scope running the V3 chain with 32
  clients and a batch scope with 12 `stress-ng` workers, all `SCHED_EXT`; CPU rates over 8 s,
  each side on its own clock): API 4.27–4.29 CPUs, batch 11.86–11.89 CPUs, both within 0.06% of
  `cpu.stat`.
- The first version under-counted CPU-bound tasks: Aegis gives a CPU-bound task its next slice
  without switching it out (`keep_prev`, `fair_keep`), so `stopping()` rarely ran; `tick()`
  now accounts a running task.
- The first Gate A run showed 19,968 "wakeups" from the hogs' group to the probe's: timer
  interrupts over a hog. Fixed with the Phase 13 interrupt filter.
- H-A.2: one flush per run cost +273 ns per wakeup (`stopping` +205 ns: two hash lookups and
  the cgroup-id pointer chain); batching brings it to +87 / +90 ns (`stopping` +7, `runnable`
  +38, `running` +29 ns). Throughput unchanged (Q5 154,175 against 154,065 req/s, Q6 78,591
  against 78,822).
- H-A.3: Gate A at 0/12/48 hogs and the Q5/Q6 throughputs show no effect; the full campaign is
  not run (the option is observation-only and opt-in).

## Acceptance checklist
- [x] Design note, hypothesis and refutation criteria written before measuring.
- [x] Unit tests pass (`groups.rs`, 2 tests; `make test` 61).
- [x] Gate A with `--groups` (0 failures at 0/12/48 hogs).
- [x] H-A.1 accuracy (±0.06%), H-A.2 cost (+87 / +90 ns, under 100).
- [ ] H-A.3 full campaign (not needed while opt-in); cgroup move and LRU-overflow safety tests.
