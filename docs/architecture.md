# Aegis architecture

> State as of November 19, 2026: default configuration = profile `p10` + ADR 0015 to 0027, 0029 and 0030. This
> document describes what the default binary does, path by path, and points to the decision and
> the phase that justify each mechanism. Experimental options that were not promoted are listed
> at the end. Kernel mechanisms used: [`sched-ext-notes.md`](sched-ext-notes.md).

## 1. Overview

```text
              user space (Rust)                                  kernel
 ┌───────────────────────────────────────────┐   ┌──────────────────────────────────────────┐
 │ aegis-sched start                         │   │ sched_ext (ext class)                    │
 │  ├ checks the kernel BTF, resolves the    │   │  struct sched_ext_ops "aegis" (eBPF/C)   │
 │  │ constants, sets up .rodata             ├──▶│   select_cpu · enqueue · dispatch        │
 │  ├ loads, attaches, checks sysfs state    │   │   runnable · running · stopping · tick   │
 │  ├ 1 s loop: counters → stats.json        │◀──┤  per-task state (task storage):          │
 │  ├ auto-bg: spots background work         ├──▶│   windows, class, vtime                  │
 │  └ tune: live tunables (tunables.json)    ├──▶│  per-CPU state (cpu_ctx) · LAT timer     │
 └───────────────────────────────────────────┘   └──────────────────────────────────────────┘
```

- **Hot path**: every wakeup, insertion and task choice happens in eBPF, in constant or bounded
  time, with no round trip to user space.
- **Slow path**: every second, the loader reads the counters, publishes `stats.json`, applies
  the settings requested by `aegis-sched tune` and the automatic background-work tag.
- **Safe fallback**: if the loader stops, sched_ext detaches the scheduler and all tasks
  return to EEVDF. A task that waits longer than the watchdog (5 s by default) also causes
  ejection.

## 2. Observe and classify (ADR 0009, Phases 02 and 03)

The classifier lives in `scheduler/bpf/taskwin.bpf.h`. For each task, the callbacks
`runnable`, `running`, `stopping` and `quiescent` measure, over 100 ms windows:
- the share of CPU consumed;
- the number of wakeups;
- the burst length (time spent on the CPU between two blocks);
- the share of time blocked, and within it the share waiting for I/O (state `D`).

Integer moving averages smooth these signals. Fixed rules derive a class from them:

| class | rule (simplified) | treatment |
|---|---|---|
| `sleepy_or_io_like` | often blocked, mostly on I/O; or rarely woken | latency |
| `cpu_bound` | ≥ 70 % CPU and bursts ≥ 5 ms | compute, possible victim |
| `interactive` | bursts ≤ 2 ms and ≥ 20 wakeups per window | latency |
| `mixed` | everything else | BATCH queue, never a victim |
| `unknown` | observed for fewer than 3 windows (300 ms) | LAT queue, may preempt (ADR 0026) |

A class change must be confirmed for 200 ms. Against the ground truth of labeled workloads,
the class is right in 93 to 99 % of cases ([`phase-03.md`](phase-03.md)).

## 3. Placing a wakeup: `select_cpu`

The kernel calls `select_cpu` on every wakeup. Aegis tries, in order:

1. **Packing at low load** (`--pack`, ADR 0025): while fewer than a quarter of the CPUs are
   busy, the wakeup takes an idle CPU from a small fixed set, whole cores and LLC by LLC.
   Synchronous wakeups are excluded, because of the rpc chain R9. The goal is energy and
   cache.
2. **Idle previous CPU** (`--prev-idle`, ADR 0016): it keeps the cache warm, instead of jumping
   to another fully idle core as the default search would.
3. **Default search** of sched_ext (`scx_bpf_select_cpu_dfl`): a fully idle core
   first, then any idle CPU.

An idle CPU that is found receives the task directly in its local queue, without going through `enqueue`.
The synchronous wakeup hint (`SCX_WAKE_SYNC`, "I am going to sleep, take my CPU") is
kept only if it is reliable. This is the role of the guard (`--sync-guard`, ADR 0015) and of
per-waker learning (`--sync-learn`, ADR 0019). A waker keeps the hint if, in 75 %
of its recent synchronous wakeups, it did block within the following 50 µs. Before this guard, the client/server tail rose to
21 ms ([`phase-13.md`](phase-13.md), [`phase-21.md`](phase-21.md)).

## 4. Busy machine: `enqueue`

With no idle CPU, the task goes through `enqueue`.

### Special cases first
- **Kernel thread pinned to a CPU** (`--kthread-boost`, ADR 0017): it preempts its CPU. This case
  matters in switch-all mode, where kernel threads come under Aegis: without it, SQLite lost 17 %.
- **Returning preemption victim** (`--victim-local`, P08): it is put back in the local
  queue of its own CPU, to keep its cache. Two exceptions send it back to the shared
  queues: its CPU has not served its queues for 100 ms (`--victim-drain`, ADR 0016), or it
  is more than one slice ahead of the head of BATCH (Phase 31, respect for `nice`).
- **Synchronous wakeup from another CCX** under saturation (`--wake-llc`, ADR 0024): the task goes
  to the CPU of the task that wakes it, to stay in the same L3 cache.

### Wakeup preemption (ADR 0010 A)
A latency-class task that wakes up looks for a CPU running a `cpu_bound` task. Since ADR 0026
(`--preempt-unknown`), so does a task still classified `unknown` (its first 300 ms).
The order is: its previous CPU, then the first allowed CPU. The CPU found is
reserved, so that only one preemption targets it at a time, and the task is inserted at the head of its local
queue with `SCX_ENQ_PREEMPT`. An `interactive`, `sleepy_or_io_like`, `mixed` or
`unknown` task is never preempted: the advantage granted stays bounded.

### Otherwise, two families of queues
- **LAT**: latency classes and `unknown`, ordered by vtime weighted by `nice`.
- **BATCH**, one queue per L3 cache (`--llc-batch`, ADR 0024): `cpu_bound` and `mixed`. A CPU serves
  the queue of its own LLC first, then steals from another one, the most loaded or the most behind.

The vtime follows the idea of CFS: each task advances by its consumed time divided by its weight.
Several bounds are added:
- **Sleep credit**: bounded to one slice. A task that slept for a long time does not jump
  ahead of everyone.
- **Light sleepers**: a task that consumes at most 3 % of the CPU goes to the head of the queue
  (`--clamp-head-pm 30`, P10). Otherwise it ended up behind hundreds of tasks.
- **`vtime_now` clock**: it does not advance when a task resumes after a preemption
  (`--vclock-fresh`, ADR 0023). Without this rule, `nice 19` tasks received 6 to 9 % of the CPU
  instead of about 1.5 %.

## 5. Choosing the next task: `dispatch`

When its local queue is empty, a CPU:
1. **Keeps the previous task** if its slice has expired but its vtime is not after the
   head of BATCH, and no LAT task is waiting (`--fair-keep`, ADR 0018). Without this rule,
   two tasks of different weights alternated strictly (`nice` ignored).
2. **Serves LAT**, then BATCH. After 4 LAT picks in a row while BATCH is waiting, it serves a BATCH
   task (anti-starvation, `--lat-burst 4`).
3. **Prefers in BATCH a task that ran on this CPU** (`--local-dispatch-batch`), within a
   strict limit: 32 entries examined, back to the order after 16 picks, or if the head has been waiting
   for 250 ms.
4. **Keeps the previous task** if no queue has work.

The slice is 10 ms for everyone (ADR 0037; 20 ms before November 24): profile `p10` removed per-class slices, and
wakeup preemption is enough to protect latency.

## 6. Bounding the LAT wait: the timer (P10, [`lat-timer.md`](lat-timer.md))

A task inserted into LAT without having preempted arms a 250 µs BPF timer. If it expires while
LAT still has waiting tasks, it kicks CPUs that run compute work (`cpu_bound`
or `mixed`), in turn. This timer is independent of `CONFIG_HZ`; the old tick-based bound
waited up to 1 ms, or 4 ms on 250 Hz kernels ([`nixos-6.12.md`](nixos-6.12.md)).

Before ADR 0026, this timer set a floor of about 266 µs on the interactive p99 latency: during
its first 300 ms, each task was classified `unknown`, went into LAT and could not preempt
(Phase 37, [`phase-37.md`](phase-37.md)). With `--preempt-unknown` the timer arms about 8 times
less often and the interactive p99 under 24 hogs drops from 267 to 9 µs.

## 7. The loader (`scheduler/userspace`)

- **Before loading**:
  - the sched_ext constants are read from the BTF of the running kernel, with no silent fallback
    (ADR 0006);
  - an object compiled for other values is refused;
  - `SCX_OPS_SWITCH_PARTIAL` is mandatory, except `--switch-all` in a VM or with an operator
    present (ADR 0003).
- **After attaching**: the loader checks `/sys/kernel/sched_ext`, namely the state, the name and
  partial mode. It detaches at the slightest deviation.
- **During**: `stats.json` contains the counters, checked invariants (for example
  "preemptions ≤ wakeups") and kernel events. `aegis-sched status` displays them.
- **Automatic reload** when the kernel detaches Aegis for a CPU change (hotplug).
  It is limited to 10 per minute (Phase 20b).
- **Automatic background-work tag** (`--auto-bg`, ADR 0022): a group of at least 32
  threads with the same name, consuming at least 4 CPUs in short bursts, is treated as `cpu_bound`.
  Under hackbench, the probe latency goes from 1.2 ms to 23 µs.
- **Live settings**: `aegis-sched tune` changes the timer, the slices, `lat_burst` and the
  head-of-queue threshold (ADR 0014).

## 8. Table of default mechanisms

| mechanism | option | decision | phase |
|---|---|---|---|
| rule-based classifier | (always, except `--no-classify`) | ADR 0009 | 03 |
| wakeup preemption, LAT/BATCH queues | `--no-preempt`, `--no-dsqs` for ablations | ADR 0010 | 04 |
| fast search, local victim, 250 µs timer, 3 % head of queue | `--profile p10` | ADR 0013 | 08, 10 |
| synchronous wakeup guard | `--sync-guard` | ADR 0015 | 13 |
| victim drain, idle previous CPU | `--victim-drain`, `--prev-idle` | ADR 0016 | 13, 18 |
| preemption by pinned kernel threads | `--kthread-boost` | ADR 0017 | 20 |
| previous task kept if it is not ahead | `--fair-keep` | ADR 0018 | 20b |
| sync hint learned per waker | `--sync-learn` | ADR 0019 | 21 |
| queued wakeups allowed (`ALLOW_QUEUED_WAKEUP`) | `--queued-wakeup` | ADR 0020 | 28 |
| automatic tag for massive background work | `--auto-bg` | ADR 0022 | EXP-01 |
| vtime clock not advanced by resumes | `--vclock-fresh` | ADR 0023 | 30 |
| BATCH per LLC, sync wakeups in the waker's CCX | `--llc-batch`, `--wake-llc` | ADR 0024 | 12, 31 |
| packing at low load | `--pack` | ADR 0025 | 17, 32 |
| wakeups of `unknown` tasks may preempt | `--preempt-unknown` | ADR 0026 | 37 |
| near-zero idle cost: partial-mode check in `ops.enable()`, `/proc` census every 30 s, `dispatch()` exits when nothing is on sched_ext or queued | `--no-fast-dispatch` (last part only) | ADR 0027 | 41 |
| sync wakeups in the waker's LLC while fewer than 1/8 of the CPUs are busy | `--no-sync-affine`, `--sync-affine-busy N` | ADR 0029 | 33, 42 |
| wakeups of `mixed` tasks using at most half a CPU may preempt a `cpu_bound` task | `--no-preempt-mixed`, `--preempt-mixed-pm N` | ADR 0030 | GAMING-02 |

Each default option has a `--no-…` form or a value 0 for ablations; see
`aegis-sched start --help`.

## 9. What was tried and set aside

All these options remain in the code, disabled. Their report explains why they were
not promoted:

| lead | phase | verdict |
|---|---|---|
| burst prediction (`--predict`) | 05 | no gain, bursts ×2; removed (ADR 0011, 0014) |
| distilled learned policy, core dedicated to an engine | 15, EXP-00 | no configuration beats the best fixed one (ADR 0021) |
| online autotuning (`--autotune`) | 14 | no policy beats the best fixed configuration |
| application roles, QoS classes (`--roles`, `--qos`) | 16, 27 | useful when roles are described in a file (audio, rendering); nothing automatic to promote |
| LAS, CoDel in LAT (`--las`, `--codel`) | 22, 23 | null result |
| per-LLC queues with work stealing, one LAT queue per LLC (`--llc-lat`) | 24, 28 | almost never triggered; `--llc-lat`: probe under hackbench +65 % |
| CPPC preferred cores (`--prefcore`), core reallocation (`--realloc`) | 25, 26 | null result, or mechanism almost never triggered |
| victim yielded to LAT, `mixed` victim (`--victim-lat-yield`, `--victim-any`) | 35, 37 | never triggered: the cause of the floor is elsewhere |

For the full list, with the numbers of each phase, see [the phase index](README.md#phases)
and [`experiments.md`](experiments.md).
