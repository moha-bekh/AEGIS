# Technical audit — Phase 01 (before the first load)

Audit of 2026-11-13, unprivileged, against the **Linux v7.2.11** sources (`third_party/linux`,
identical to the running kernel). `file:line` references are relative to `kernel/sched/` unless stated.
Runtime status: **never loaded**.

## Summary

| # | Finding | Severity | Action |
|---|---|---|---|
| A1 | "sched_ext guaranteed ~5 % of the CPU": **inaccurate as worded** — *deferred* deadline reservation of 50 ms/1000 ms per CPU, delivered only at the zero-laxity point (wait of up to ~950 ms) | wrong doc | fixed (phase-01.md) |
| A2 | The watchdog also counts starvation caused by higher classes | ejection risk | watchdog min 1 s → **2 s**; benchmark rule |
| B1 | The `scx_enable_helper` kthread (persistent after the 1st load) was taken for a loader by `pgrep 'scx_'` | **blocking** for the 2nd test | fixed in recover.sh, gate-a.sh, preflight.sh + regression test |
| D1 | Configurable slice **not applied** when the task is alone: the kernel refills its slice to a fixed 20 ms | semantic bug | fixed: `SCX_OPS_ENQ_LAST` → **regression** (tasks stuck on an idle CPU, measured on 2026-11-13) → re-fixed: slice re-granted to `prev` in `dispatch` (ADR 0007 revised) |
| D2 | Double charging of time (inherited from `scx_simple`) when a task is preempted by a higher class with slice remaining | measurement bug | fixed: per-CPU record at `running()` |
| D3 | `stop_blocked` mixed sleep and change of ownership | ambiguity | counters `quiescent_sleep` / `quiescent_other` |
| D4 | Non-atomic per-CPU increments (init_task potentially preemptible) | rare loss | atomic increments |
| C1 | Possible false positive of the census (`/proc` read without a lock) | spurious stop (safe) | double confirmation at 200 ms |
| C2 | Post-attach failure without exit reason; final counters read before detach; kernel events not kept | observability | fixed |
| E | Measurement limits (1 ms tick, IRQ, non-BPF paths, noise) | methodology | documented below |

---

## A. fair / sched_ext precedence and the "5 % guarantee"

**Precedence — confirmed.** The class order is fixed by the link script
(`include/asm-generic/vmlinux.lds.h:156-161`): `stop > dl > rt > fair > ext > idle`, and
`sched_class_above(a, b) = (a < b)` (`sched.h:2828`). In partial mode, any runnable fair task
on a CPU goes ahead of the `SCHED_EXT` tasks of that CPU.

**The `ext_server` server — what it actually does:**
- It is a per-CPU **SCHED_DEADLINE** entity (`rq->ext_server`, initialized `ext.c:3426-3433`) that
  picks a sched_ext task (`ext_server_pick_task`, `ext.c:3415-3421`, `force_scx`). Being of the
  deadline class, it goes ahead of RT and fair.
- Default parameters: **runtime 50 ms, period 1000 ms** (`deadline.c:1849-1850, 1868-1874`),
  `dl_defer = 1`. Tunable through debugfs (`debug.c:498-561`, root).
- Its bandwidth reservation exists **only while a BPF scheduler is loaded**:
  detached at boot (`deadline.c:1878-1883`), attached at enable (`ext.c:7421-7441`, enabling
  fails if impossible), detached at disable (`ext.c:6327-6350`).
- It starts when the first ext task is enqueued on the CPU (`ext.c:2094-2095`).
- **Deferred mode** (state machine `deadline.c:1593-1660`): the server stays waiting
  (*zero_laxity-wait*) and only steps in at the zero-laxity point, i.e. when only
  the time strictly needed to consume its runtime before the deadline is left. Time spent
  running ext tasks normally (`ext.c:1364`) **and** idle time (`idle.c:565`,
  `deadline.c:1571-1582`) are deducted from its budget.

**Correct wording:** on a CPU saturated by fair tasks, the `SCHED_EXT` tasks of that CPU
get **at most ~50 ms per second, and only after ~950 ms of waiting** in the worst case;
these 50 ms are shared among all the ext tasks of the CPU. It is neither a continuous 5 % share,
nor a latency guarantee. (The symmetric `fair_server` protects fair against RT.)

**Consequences:**
1. The sched_ext watchdog (`check_rq_for_timeouts`, `ext.c:3614-3645`) ejects the scheduler as soon
   as a runnable task has not run for `timeout_ms`, **whatever the cause** (it does not
   distinguish starvation by fair). With several starved ext tasks on a CPU, the wait of
   each one can exceed 1 s → minimum watchdog raised to **2000 ms** (default 5000 ms).
2. **Benchmark rule**: no fair CPU load competing with the measured tasks; probe
   **and** hogs in `SCHED_EXT` (already the case in `baseline.sh --policy ext`). Background fair tasks
   (daemons, shell) always preempt the ext load: a bias to keep in mind.
3. sched_ext refuses to enable with `isolcpus=` (`ext.c:8014-8017`) → checked by
   `aegis-sched check` and at startup.

## B. Recovery paths

| Path | Mechanism (sources) | Status |
|---|---|---|
| End of `--duration` / SIGINT / SIGTERM / SIGHUP | `ctrlc` handler (feature `termination`) → `drop(link)` → `bpf_scx_unreg` → `scx_disable` + `scx_flush_disable_work` (`ext.c:8273-8281`, **synchronous**) | code reviewed; not tested for real |
| SIGKILL of the loader | closing the struct_ops link fd → same `bpf_scx_unreg` | same |
| Watchdog | `ext.c:3614-3645` → `SCX_EXIT_ERROR_STALL` | same |
| BPF / kernel error | `scx_bpf_error` → `scx_disable` via irq_work (`ext.c:6480-6485`) | same |
| SysRq-S | `/proc/sysrq-trigger` as root, whatever `kernel.sysrq` is (`ext.c:8487-8492`) | same |
| `scripts/recover.sh --apply` | SIGINT → SIGKILL → SysRq-S | status mode tested |
| Reboot | only resort in case of a freeze; remotely only **out of band** | — |

**B1 — bug fixed (blocking).** At the first load, the kernel creates a kthread
`scx_enable_helper` (`ext.c:8019-8030`) that is never destroyed; each scheduler also creates a
`sched_ext_helper` (`ext.c:7035`). `pgrep 'scx_|aegis-sched'` would have:
- made the `scx.no_loader` precondition of `gate-a.sh` fail for **every test after the first**;
- made `recover.sh` list/kill (with no effect) a kthread;
- produced a WARN in `preflight.sh`.
Fix: detection restricted to user processes (`ppid != 2`), anchored pattern `^(scx_|aegis-sched)`.
Regression test in `tests/run.sh` (no `pgrep … scx_` left).

## C. Races between enable, partial-mode check and detach

- **Synchronous enable**: `scx_enable` puts the work in the helper kthread then
  `kthread_flush_work` (`ext.c:8040-8042`): when `attach_struct_ops()` returns, the state is
  final (`enabled`, or failure). `scx_switching_all` is written during enable according to the flags
  (`ext.c:7560`). The post-attach check (`switch_all`, `ops`, `state`) is therefore reliable; it
  is only a safety net since the flags are checked three times before loading.
- **Residual window**: if (impossibly, after the prior checks) the partial flag
  were missing, all tasks would be under Aegis for the duration of the check and of the detach
  (a few ms). Acceptable given the upstream locks.
- **Asynchronous ejection** (irq_work → kthread): detected in ≤ 50 ms (`uei.kind` or `state`);
  the subsequent `drop(link)` is harmless (`scx_disable` on a scheduler that already exited does nothing
  more, then flush). Fix C2: on post-attach failure, the UEI exit reason is
  now reported.
- **Synchronous detach** (`bpf_scx_unreg` waits for the disable work to finish).
- **Another concurrent loader** between our `state == disabled` check and the attach → the attach
  fails (a single root scheduler): clean error.
- **Signals**: handler installed before loading; a signal before that kills the process while
  nothing is loaded.
- **Census (C1)**: `/proc/<pid>/sched` is read without a lock; a task that changes policy
  may appear half-updated → transient violation. Now confirmed by a second
  census 200 ms later before detaching (in both cases, the action is safe).
- **Non-atomic reads across counters**: a snapshot taken while running may violate
  `dispatch = hit + miss` by a few units → the exact invariants are evaluated only **after
  detach**, on the final counters (fix C2: before, they were read before the
  detach and missed the `disable`/`exit_task` of the unload).
- **Kernel events**: `/sys/kernel/sched_ext/root/events` disappears with the scheduler → read
  just before detach and recorded in `stats.json`.

## D. Counter consistency across callback paths

| Path | Callbacks (counters) | Reference |
|---|---|---|
| Wakeup, multi-CPU task, idle CPU found | `select_cpu`, `direct_local`, `runnable` — **no `enqueue`** | `ext.c:3505-3524`, `1930` |
| Wakeup, no idle CPU | `select_cpu`, `runnable`, `enqueue`+`enqueue_wakeup`, then `dispatch_hit` on a CPU | `ext.c:1942-1972` |
| Wakeup of a task pinned to 1 CPU | **no `select_cpu`**, `runnable`, `enqueue_wakeup` | `core.c:3636` |
| fork | `select_cpu` (WF_FORK) then enqueue **without** `SCX_ENQ_WAKEUP` (except direct) | `core.c` wake_up_new_task |
| exec | **no `select_cpu`** | `ext.c:3496-3497` |
| Slice exhausted, another task waiting | `stopping(runnable)`+`stop_slice_expired` → `enqueue` → `dispatch` | `ext.c:3691-3709`, `3124-3175` |
| Slice exhausted, **alone** | before: kept with a **20 ms** refill (`SCX_DSP_PREV`, `ext.c:2985-2991`, `3380-3382`, fixed `slice_dfl` `ext.c:7054`). **Now**: `dispatch` (empty DSQ) → `keep_prev`, our slice, `SCX_DSP_PREV` without going through idle (the `ENQ_LAST` version left the task stuck on an idle CPU) | D1 |
| Preempted by a higher class, slice remaining | `stopping(runnable)` without expiry → put back **at the head of the local DSQ** without `enqueue`; later `running` again | `ext.c:3148-3157` |
| Goes to sleep | `stopping(false)` **brought forward into the dequeue**, then `quiescent_sleep` | `ext.c:2214-2220` |
| Change of policy/affinity/nice while running | `stopping(false)` + `quiescent_other` (`SCX_DEQ_SCHED_CHANGE`) | `ext.c:2192-2193` |
| Internal migration between runqueues | `runnable`/`quiescent` **not called** | `ext.c:2087`, `2219` |
| Exiting task, migration disabled, bypass, offline CPU | `enqueue` **bypassed**, slice = 20 ms kernel; visible only in the kernel events (`SCX_EV_ENQ_SKIP_*`, `SCX_EV_BYPASS_DISPATCH`, `SCX_EV_REFILL_SLICE_DFL`) | `ext.c:1918-1955`, `1432-1436` |
| `sched_yield()` | slice set to 0 → counted `stop_slice_expired` | `ext.c:3844` |

**D2 — double charging (inherited from scx_simple).** `used = SLICE − p->scx.slice` assumes the
slice has just been granted. After a preemption by a higher class, the task resumes
with its *remaining* slice without going through `enqueue` again; at the next `stopping`, the formula counts
the already-charged time again. Fix: at `running()`, `p->scx.slice` is stored in a
**per-CPU** slot (running and stopping of a task happen on the same CPU, under its
runqueue lock, with no other ext task in between); `used = slice_at_run − slice_now` is exact whatever
the path, including kernel refills. An `acct_mismatch` counter measures the
`stopping` calls without a matching record.

**Invariants** (evaluated by `aegis-sched` at stop, recorded in `stats.json`, checked by
`gate-a.sh`):
- *exact* (failure = bug, makes Gate A fail): `dispatch = hit + miss`; `slice_expired ≤
  preempted`; `direct_local ≤ select_cpu`; `run_ns ≤ duration × nb_CPU`;
- *approximate* (WARN, depend on kernel paths): `|running − stopping| ≤ nb_CPU`;
  `runnable ≥ quiescent`; `enable ≥ disable` (equal after detach); `init_task ≥ exit_task`;
  `wakeup + last ≤ enqueue`; `acct_mismatch = 0`; `run_ns ≤ oncpu_ns`.
- The equality `direct_local + enqueue_wakeup = select_cpu` is **not** an invariant (forks,
  pinned tasks, wakeups whose direct dispatch is cancelled).

## E. Limits of quantum and CPU-time measurement

1. **Preemption granularity**: sched_ext does not use the hrtick (no reference in
   `ext.c`); expiry is noticed at the tick (`task_tick_scx`, HZ=1000 → 1 ms) or at another
   reschedule point. A 50 µs slice in practice lasts until the next tick; overrun of
   up to ~1 ms for any slice. Slices < 1 ms are not really honored.
2. **`run_ns`** = execution time accounted by the kernel (`update_curr_scx`, `ext.c:1349`),
   **excluding IRQ time** (`CONFIG_IRQ_TIME_ACCOUNTING=y`). **`oncpu_ns`** = wall-clock time between
   `running` and `stopping`, IRQs included. The difference measures the interrupt time suffered.
3. These counters only cover the `SCHED_EXT` tasks under Aegis: **no equivalent under
   EEVDF**. The EEVDF/Aegis comparison relies on common measurements (probe, stress-ng throughput);
   Phase 02 will add `/proc/<pid>/schedstat` (CPU time, runqueue wait) for both.
4. Non-BPF paths (exiting tasks, migration disabled, bypass) get the 20 ms kernel
   slice: not controlled, only counted by the kernel events.
5. The cost of the BPF callbacks themselves is not measured: requires `kernel.bpf_stats_enabled=1`
   (root sysctl, to be requested) or an A/B campaign with instrumentation disabled (Phase 02).
6. The probe measures end-to-end wakeup latency (hrtimer + IRQ + idle exit + runqueue
   wait), not just "wakeup-to-running"; period 1 ms, timer slack 1 ns.
7. **Inter-campaign noise** (A/A test, `phase01.sh verdict`): band ≈ 20 % on the p99.9 at N,
   ≈ 15 % at 2N; at idle and at N/2 the tail varies by more than 100 % → effects not detectable there.
8. Frequency and C-states not controlled (`powersave`, boost): identical across campaigns but
   drift possible → **ABA** plan (EEVDF / Aegis / EEVDF).
9. Census every 1 s: a brief violation of partial mode would be detected with that delay (the kernel
   enforces the rule; the census is only defense in depth).

## F. Refusal of dangerous configurations

`tests/refusals.sh` (23 cases, run unprivileged): slice/duration/watchdog/interval bounds,
start without root, gate-a out of bounds, benchmark without the expected scheduler, invalid affinity,
verdict on incomparable campaigns, etc.
Refusals verifiable **only at runtime**: sched_ext already active, `switch_all ≠ 0` after attach,
partial-mode violation, `isolcpus=` (unit-tested), BPF verifier failure.
