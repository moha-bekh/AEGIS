# FAIR-00 — Literature: CPU fairness for an optional Aegis `--fair` profile

Status: literature/code review only. Nothing was loaded, measured or run as root.
Date: 2026-11-22. Local tree: `third_party/linux` = **Linux 7.3.5** (top `Makefile`,
HEAD "Linux 7.3.5"; shallow clone, so commit IDs cannot be looked up locally).
Running kernel config checked through `/proc/config.gz`: `CONFIG_SCHED_CLASS_EXT=y`,
`CONFIG_EXT_GROUP_SCHED=y`, `CONFIG_FAIR_GROUP_SCHED=y`, `CONFIG_CFS_BANDWIDTH=y`,
`CONFIG_SCHED_HRTICK=y`, `CONFIG_HRTIMER_REARM_DEFERRED=y`, `CONFIG_HZ=1000`,
`CONFIG_SCHED_AUTOGROUP=y` (`kernel.sched_autogroup_enabled=1`).
Line numbers refer to the 7.3.5 tree and are given so the reader can find the code. They are not stable.

Conventions: **Claim** = what the source says. **Code** = what the 7.3.5 source does.
**Δ** = a disagreement between paper/doc and code. "Inference" marks a conclusion from
reading code that no measurement has confirmed.

---

## 1. Stoica et al. 1996 — EEVDF

**Citation.** I. Stoica, H. Abdel-Wahab, K. Jeffay, S. K. Baruah, J. E. Gehrke, C. G. Plaxton,
"A Proportional Share Resource Allocation Algorithm for Real-Time, Time-Shared Systems",
IEEE RTSS 1996, DOI 10.1109/REAL.1996.563725.
**Copy read:** UNC tech report copy, https://www.cs.unc.edu/techreports/96-038.pdf
(PDF metadata: "rts6.dvi", created 1998-02-22). The title and author list match. I did
not read the IEEE Xplore version (paywalled), so I cannot tell whether the two texts are identical.
The kernel doc cites the 1995 tech report instead (Stoica and Abdel-Wahab, TR-95-22,
https://people.eecs.berkeley.edu/~istoica/papers/eevdf-tr-95.pdf, **not read**). The
1996 paper defers its full proofs to that "extended version [14]".

**Definitions (exact, from the paper).**
- Share: `f_i(t) = w_i / Σ_{j∈A(t)} w_j` (Eq. 1).
- Lag: `lag_i(t) = S_i(t0_i, t) − s_i(t0_i, t)` (Eq. 3). S is the ideal fluid-flow service and s is the service received.
- Virtual time: `V(t) = ∫_0^t 1/Σ_{j∈A(τ)} w_j dτ` (Eq. 4), so `S_i(t1,t2) = (V(t2) − V(t1))·w_i` (Eq. 6).
- Request k of length r: `ve(1) = V(t0_i)`, `vd(k) = ve(k) + r(k)/w_i`, `ve(k+1) = vd(k)`
  (Eq. 9–11). With partial use u(k): `ve(k+1) = ve(k) + u(k)/w_i` (Eq. 12).
- **EEVDF rule:** "A new quantum is allocated to the client which has the eligible request
  with the earliest virtual deadline." A request is eligible when `ve ≤ V(t)`, that is, when lag ≥ 0.
- Join/leave: the analysis assumes clients join with zero lag. A client with negative lag that wants
  to leave is delayed (a "dummy request") until its lag reaches 0. A client with positive lag may leave at once,
  and V is then corrected (Eq. 14) so that its lag is spread over the remaining clients. Changing a weight is
  treated as a leave followed by a rejoin. All operations take O(log n).

**Proved bounds (Section 6; the paper sketches them and the full proofs are in [14]).**
- Def. 1, S-system: clients join and leave with zero lag. Def. 2, PS-system: clients join with zero lag,
  may leave with positive lag, and V follows Eq. 14.
- Thm 1 (S-system): a request is fulfilled before `d + q`. If `f > d`, then lag < q on `[d, f)`.
- Thm 2 (S-system): `−r < lag_k(t) < max(r, q)`, where r is the client's own current request. The bound is asymptotically tight.
- Thm 3 (PS-system): `−r < lag_k(t) < max(R_max, q)`, where R_max is the largest request of *any* client. The bound is tight.
- Corollary: if every request ≤ q, then `−q < lag < q`. The Lemma says this is optimal for any proportional-share algorithm.
- Prototype: FreeBSD 2.0.5, 75 MHz Pentium, quantum = request = 10 ms.

**Assumptions.** A single resource (uniprocessor). Quanta are discrete with maximum size q.
Scheduling overhead is ignored. A client is active for the whole interval. Bounds are per client and
hold while a request is pending.

**Benefit for sched_ext.** The bounds give a precise target for a `--fair` profile: per-runqueue
lag within about one slice. They also say what to measure: service received versus the fluid ideal
`w_i/Σw · elapsed` over a window.

**Limitations.** The bounds are uniprocessor results. They say nothing about SMP, migrations or
per-CPU queues, which is where sched_ext schedulers live. The theory needs the zero-lag join/leave rules,
and real kernels approximate them.

**Δ paper vs kernel.** The comment above `entity_lag()` (fair.c ~l.849) says "EEVDF gives
the following limit for a steady state system: `-r_max < lag < max(r_max, q)`". The paper states
`−r < lag < max(r, q)` for S-systems (steady) and `max(R_max, q)` only for PS-systems. The kernel
does not enforce either one: it clamps (see §2).

---

## 2. Linux EEVDF (fair class), docs and `kernel/sched/fair.c` (7.3.5)

**Citation.** "EEVDF Scheduler", https://docs.kernel.org/scheduler/sched-eevdf.html. The online
copy is now rendered for **7.4.0-rc3**. The local `Documentation/scheduler/sched-eevdf.rst`
(43 lines) is the 7.3.5 text I used.

**Doc claims.** EEVDF assigns each task a virtual runtime. Lag > 0 means the task is owed time. Tasks
with lag ≥ 0 are eligible, and the earliest virtual deadline wins. Shorter slices (set through `sched_setattr()`)
get earlier deadlines. Sleepers keep negative lag through "deferred dequeue", so lag "decays".
Δ (doc): the doc says Linux began transitioning "in version 6.6 (as a new option in 2024)".
EEVDF replaced CFS in 6.6, which was released in October 2023. The phrase "new option in 2024" is inaccurate, but this is minor.

**Code — key functions (fair.c, 7.3.5).**
- `entity_lag()` (l.862): `vlag = V − v_i`, clamped to `±calc_delta_fair(cfs_rq_max_slice + TICK_NSEC, se)`.
  Δ: the comment says "Limit this to either double the slice length with a minimum of
  TICK_NSEC", but the code uses *max queued slice + one tick*.
- `update_entity_lag()` (l.889): stores `se->vlag` at dequeue. When the dequeue is delayed (`sched_delayed`),
  it keeps `max(new, old)` and clips to ≤ 0 under `DELAY_ZERO` (features.h: `DELAY_DEQUEUE=true`,
  `DELAY_ZERO=true`). As a result, a sleeper does not keep positive lag.
- `vruntime_eligible()` / `entity_eligible()` (l.922/967): `lag_i ≥ 0 ⇔ Σ(v_j−v0)w_j ≥ (v_i−v0)·Σw_j`.
  The function is exact and avoids division (int128 when available). The running entity is included in the average.
- `place_entity()` (l.6386): `vruntime = V − lag'` with `lag' = vl·(W + w_i)/W`. This inflates the stored lag
  so that it survives the change in V when the entity is inserted (PLACE_LAG = paper "strategy #1").
  Placing with zero lag would be the paper's model. The slice is reset to `sysctl_sched_base_slice`
  unless the task has a custom slice.
- `update_deadline()` (l.1289): `deadline = vruntime + calc_delta_fair(slice, se)`, which is the paper's `vd = ve + r/w`
  with ve ≈ vruntime. The comment "XXX: strictly: vd_i += N*r_i/w_i" admits the approximation.
- `pick_eevdf()` (l.1187): the augmented RB-tree is sorted by deadline, with `min_vruntime` used for pruning. It picks the
  leftmost task if eligible, otherwise runs a heap search for the earliest deadline among eligible tasks. The current task is kept while
  `protect_slice()` holds (RUN_TO_PARITY). `PICK_BUDDY` may return `cfs_rq->next` ("affects latency
  but not fairness").
- `set_protect_slice()` (l.1128): with `RUN_TO_PARITY`, protection lasts until the shortest queued slice or the
  0-lag point. `PREEMPT_SHORT` lets a waking task with a shorter slice cancel the protection (`wakeup_preempt_fair()`, l.10137).
- Slice: `sysctl_sched_base_slice = 700000` ns (l.85, 0.70 ms, before the CPU-count scaling done by
  `sched_update_scaling()`). Custom slice from `sched_attr.sched_runtime`, clamped to [0.1 ms, 100 ms]
  (`__setparam_fair()`). `/proc/sys/kernel/sched_base_slice_ns` does not exist on this host. The knob lives in debugfs (root).

**Nice → weight** (`sched_prio_to_weight[]`, core.c l.10673): nice −5 = **3121**, 0 = **1024**,
5 = **335**, 19 = **15**. SCHED_IDLE tasks get `WEIGHT_IDLEPRIO = 3` (sched.h l.2548, `set_load_weight()`,
core.c l.1539). Expected long-run CPU shares for two CPU-bound tasks on **one** CPU in the **same** group:

| pair | fair weight ratio | fair shares | sched_ext `p->scx.weight` | scx ratio → shares |
|---|---|---|---|---|
| nice 0 vs 5 | 1024/335 = 3.057 | 75.35 % / 24.65 % | 100 vs 33 | 3.030 → 75.19 / 24.81 % |
| nice 0 vs 19 | 1024/15 = 68.27 | 98.56 % / 1.44 % | 100 vs 1 | 100.0 → 99.01 / 0.99 % |
| nice −5 vs 0 | 3121/1024 = 3.048 | 75.30 % / 24.70 % | 305 vs 100 | 3.050 → 75.31 / 24.69 % |
| nice 0 vs SCHED_IDLE | 1024/3 = 341.3 | 99.71 % / 0.29 % | 100 vs 1 | 100.0 → 99.01 / 0.99 % |

The sched_ext column uses `sched_weight_to_cgroup(w) = clamp(round(w·100/1024), 1, 10000)`
(sched.h l.266). Δ/caveat: the conversion loses precision at the low end. Nice 19 (1.46) and SCHED_IDLE (0.29)
both become weight **1**, so a sched_ext scheduler that uses only `p->scx.weight` cannot tell them apart,
and nice 19 gets 0.99 % instead of 1.44 %.
Measurement caveat: these ratios hold only between sibling entities. With autogroup enabled,
tasks in the root cgroup from different sessions sit in different autogroups. Under cgroup v2, tasks in
different cgroups compete through their group weights. In both cases a nice difference may not show.
`proc_sched_autogroup_set_nice()` (autogroup.c ~l.240) calls `sched_group_set_shares()` only and
**never** `scx_group_set_weight()` (inference: autogroup nice is invisible to sched_ext).

**cgroup v2 CPU controller (core.c, 7.3.5; table `cpu_files[]` l.~10580).**
- `cpu.weight` → `cpu_weight_write_u64()` (l.10459). The valid range is [1, 10000] and the default is 100 ↦ shares
  `sched_weight_from_cgroup() = round(w·1024/100)` (sched.h l.261). The handler calls `sched_group_set_shares()`
  and then `scx_group_set_weight(tg, cgrp_weight)`. `cpu.weight.nice` (l.~10497) maps through the nice table.
  In the fair class a group is one entity per CPU whose weight is shared out across CPUs by load (`__sched_group_set_shares()`, fair.c l.15736).
- `cpu.idle` → `cpu_idle_write_s64()` (l.10289) → `sched_group_set_idle()` (fair.c l.15786). It marks the
  group's cfs_rqs idle and updates `h_nr_idle`. It sets shares to `WEIGHT_IDLEPRIO` (3) when idle and **resets them to
  NICE_0_LOAD when un-idled**, so a previous `cpu.weight` is lost (code fact). Idle entities never preempt
  non-idle ones, and non-idle wakers always preempt idle ones (`wakeup_preempt_fair()`, l.10190). Idle entities are not used as the
  next buddy (l.6586). `sched_idle_rq()` / `choose_sched_idle_rq()` (l.8120) steer wakeups toward
  CPUs that run only idle tasks. Then `scx_group_set_idle()` is called.
- `cpu.max` / `cpu.max.burst` → `cpu_max_write()` (l.10556) → `tg_set_bandwidth()`. This calls
  `tg_set_cfs_bandwidth()` (CFS throttling: `throttle_cfs_rq()` l.7213 / `unthrottle_cfs_rq()` l.7278)
  and then `scx_group_set_bandwidth()` (l.10200).

**Benefit for sched_ext.** EEVDF is the reference ("neutral baseline = fair class") and gives a
concrete, checkable model: per-CPU weighted average V, eligibility lag ≥ 0, clamped lag kept across
sleep, and a deadline of slice/w.
**Limitations.** Fairness is per cfs_rq, that is, per CPU. Fairness across CPUs depends on load balancing (PELT),
which has no lag guarantee. Several features (RUN_TO_PARITY, PICK_BUDDY, DELAY_DEQUEUE) trade exactness for latency or throughput.

---

## 3. sched_ext — docs and `kernel/sched/ext/` (7.3.5)

**Citation.** "Extensible Scheduler Class", https://docs.kernel.org/scheduler/sched-ext.html
(online copy is **7.4.0-rc3**). The local 7.3.5 `Documentation/scheduler/sched-ext.rst` (582 lines) was used.
The code is in `kernel/sched/ext/ext.c`, `types.h` and `internal.h`.

**Claims (doc).** "The system integrity is maintained no matter what the BPF scheduler does".
The default behaviour comes back on error, on a runnable-task stall, or on SysRq-S. With `SCX_OPS_SWITCH_PARTIAL`,
only `SCHED_EXT` tasks go to sched_ext. NORMAL, BATCH and IDLE stay on the fair class, "which has higher
sched_class precedence". In the section "Scheduler-Dependent Knobs" the doc says the fair class
enforces `cpu.max`, `cpu.weight` and `cpu.idle`. For sched_ext tasks these settings are only *reported*
through `ops.cgroup_init()` / `ops.cgroup_set_*()`, and per-task nice is reported through `ops.set_weight()`.
"Each BPF scheduler is responsible for implementing the scheduling semantics of these settings and may choose to ignore them."

**Code.**
- Class order (`include/asm-generic/vmlinux.lds.h` l.155–162): stop > dl > rt > **fair > ext** > idle.
  `next_active_class()` (sched.h l.2840) skips fair only when `scx_switched_all()`.
- Task weight: `scx_enable_task()` (ext.c ~l.4048) sets `p->scx.weight = sched_weight_to_cgroup(prio_to_weight
  or WEIGHT_IDLEPRIO)` before `ops.enable()`. `reweight_task_scx()` (~l.4396) updates it and calls
  `ops.set_weight(p, w)` with w in [1..10000] (internal.h l.563) only while the task is in SCX_TASK_ENABLED.
- cgroup ops (all exist in 7.3.5, under `CONFIG_EXT_GROUP_SCHED`):
  `scx_group_set_weight()` l.5085 → `ops.cgroup_set_weight`; `scx_group_set_idle()` l.5101 →
  `ops.cgroup_set_idle`; `scx_group_set_bandwidth()` l.5118 → `ops.cgroup_set_bandwidth(cgrp, period_us,
  quota_us, burst_us)` (may block, internal.h l.783). `ops.cgroup_init` receives weight and bandwidth
  (l.~4938). These ops are called only if the op is implemented and the value changed. They go to the
  *parent's* scheduler (sub-scheduler support, internal.h l.775).
- `cpu.max` on SCX tasks (inference): CFS throttling acts on `cfs_rq`s, and SCX tasks are not on
  them. Unless the BPF scheduler implements `cgroup_set_bandwidth` itself, `cpu.max` does not limit SCX tasks.
  `cpu.idle` likewise only toggles `tg->scx.idle` and leaves `tg->scx.weight` unchanged (unlike fair, which sets it to 3).
- Watchdog: `check_rq_for_timeouts()` (~l.3835) exits the scheduler with `SCX_EXIT_ERROR_STALL` when a task on
  `runnable_list` has not run for `watchdog_timeout`, which is `ops.timeout_ms` or the default
  `SCX_WATCHDOG_MAX_TIMEOUT = 30*HZ` (types.h l.20, 30 s). Values above that are rejected with −E2BIG (l.8255). The check runs
  every timeout/2 (l.6490). This is a *liveness* bound only: 30 s is no fairness guarantee.
- Bypass: `scx_bypass()` (l.6275). While bypassing, `ops.enqueue/dispatch/select_cpu` are ignored. Tasks are
  queued in global FIFO order, with slice `sched_ext.slice_bypass_us` (default 5000 µs, `SCX_SLICE_BYPASS`). The running
  task rotates on each tick. `bypass_lb_intv_us` (default 500 ms) balances between CPUs. **Weights are ignored in
  bypass**, which is active during load, unload and errors.
- Default slice `SCX_SLICE_DFL = 20 ms` (`include/linux/sched/ext.h` l.30). The slice is decremented in
  `update_curr_scx()` (l.1415) and expiry is seen at the tick (`task_tick_scx()` l.3922). sched_ext has **no hrtick**
  (no `hrtick` in `ext/*.c`), so slice overrun can reach one tick (1 ms at HZ=1000).
- `ext_server`: a deferred DL server per rq, 50 ms / 1000 ms (`sched_init_dl_servers()`, deadline.c
  l.1842). `ext_server_init()` (ext.c ~l.3541) and `dl_server_update()` in `update_curr_scx()`. It is the
  counterpart of `fair_server`. Inference (not measured): starved SCX tasks get about 5 % per CPU even
  against RT and fair (partial mode). The exact semantics of the defer mechanism were not verified.

**Fair-class features that do NOT apply to SCHED_EXT tasks** (per code): EEVDF lag, eligibility and deadlines;
`sched_attr.sched_runtime` custom slice (goes to `se->slice` only); RUN_TO_PARITY/PREEMPT_SHORT; delayed
dequeue; CFS bandwidth (`cpu.max`) and `cpu.idle` semantics unless the BPF scheduler implements them; SCHED_IDLE and
SCHED_BATCH preemption rules (IDLE becomes weight 1); autogroup nice; fair hrtick; PELT-based load
balancing, NUMA balancing and misfit handling (the BPF scheduler does its own placement).

**Benefit / limitations.** sched_ext gives everything needed for weighted fairness (weights,
cgroup knobs, `dsq_vtime` priority queues). It *guarantees* none of it, apart from the 30 s liveness bound
and the ext_server floor.

---

## 4. Kaushik 2026 — fair hrtick re-arming after same-task repicks (SNT_REPICK)

**Citation.** S. Kaushik (Ampere Computing), "Restoring Fair Hrtick Re-arming After Same-Task
Repicks in the Linux EEVDF Scheduler", arXiv:2611.19893v1, 15 Nov 2026, CC BY 4.0,
https://arxiv.org/abs/2611.19893 (abstract and HTML v1 read through a fetch tool that summarizes pages). Submitted to JPDC.

**Claims.** An expired one-shot fair hrtick is not restarted when the fair class picks the current task again.
The same-task fast path skips `set_next_task_fair()`, which is where the hrtick is armed. The fix adds
`enum snt_e { SNT_NORMAL, SNT_PICK, SNT_REPICK }` to `set_next_task()`. On `SNT_REPICK` the fair class jumps
to a `repick:` label that calls `hrtick_start_fair()`. DL deliberately does nothing (stale runtime). RT, idle, stop and
**ext** return immediately. Proposition 1: with the periodic tick active, the extra delay is `0 < ΔS ≤ 1/HZ`.
The bound does not apply to tickless CPUs. Commit `c72945693b`, "sched: Restart fair hrtick after same-task repicks",
was reported as merged into mainline, but the page names no release. Tested on an 80-core Altra. A 0-Day
report shows +34.2 % stress-ng rawudp, and the author explicitly does not claim it as causal.

**Local check (7.3.5).** `grep -rn "SNT_\|snt_e" kernel/sched include/linux/sched.h` finds nothing.
`put_prev_set_next_task()` (sched.h l.2796) still contains `if (next == prev) return;` and `set_next_task(rq, p,
bool first)`. **The fix is absent in 7.3.5.** Fair hrtick is active on this host: `HRTICK` is true under
`CONFIG_HRTIMER_REARM_DEFERRED=y` (features.h l.67–69). `hrtick_start_fair()` is at fair.c l.8016, and the call in
`set_next_task_fair()` (l.~15593) is guarded by `first`.

**Applicability to sched_ext.** The fix does not apply: sched_ext has no hrtick and returns on SNT_REPICK. It matters indirectly in two ways.
(1) The EEVDF baseline on 7.3.5 can overrun a slice by up to one tick after a repick. This is a known
baseline artifact when comparing slice-precision fairness. (2) In partial mode, fair tasks above Aegis inherit it.

---

## 5. Arpaci-Dusseau 2026 — Benchmarking Linux CGroup and Schedule Idle

**Citation.** A. Arpaci-Dusseau, "Benchmarking Linux CGroup and Schedule Idle", arXiv:2611.23655v1,
18 Nov 2026, 11 pp., https://arxiv.org/abs/2611.23655 (HTML v1 read through a fetch tool that summarizes pages).

**Setup.** Kernel **5.15.0-86-generic, i.e. CFS (pre-EEVDF)**. EEVDF is not mentioned. CloudLab, 2 nodes × 16
cores at 2000 MHz. The LC workload is a C++ TCP server, thread per client, 16 clients, doing no work, a 100×100 matmul or a 500×500 matmul per request.
The BE workload is NumPy 500×500 matmul, started at 30 s. No CPU pinning.

**Findings (reasonable load, 100×100; % vs the same config without BE).** Without any knob, BE raises
P99 by +30 % and P99.99 by +50 %. cpu.weight: P99 +15 %, P99.99 +30 %. cpu.weight + SCHED_IDLE: P99 +12 %,
**P99.99 +65 %**. SCHED_IDLE alone: P99 +0.1 %, P99.99 +0.4 %, but **BE throughput falls 7.5×**.
At light load, weight + SCHED_IDLE removes the worst spikes (P99.99 650 µs vs 2.79 ms with weight only).
At heavy load, the BE-induced P50 increase is 57 % without idle and 32 % with idle.
**cpu.idle, cpu.max and nice: no results reported.** cpu.max was "tested" but not shown.
The cause (fewer migrations or more affinity under SCHED_IDLE) is a stated, unconfirmed hypothesis. The author
calls the results early, with tracing and pinning left as future work, and some scenario descriptions are inconsistent.

**Relevance.** This is CFS 5.15 data, so it does not transfer to EEVDF 7.3.5 or sched_ext. It shows the expected
tension: strict BE demotion (SCHED_IDLE) protects LC tails but starves BE. It does not answer
SCHED_IDLE vs cpu.idle.

---

## 6. sched_ext example schedulers — weighted vtime

Sources: `third_party/linux/tools/sched_ext/` (7.3.5 tree). The scx repo is at `third_party/scx` (v1.1.4,
`e7b3a21`), and this checkout has no `scheds/c`, so the C examples live in the kernel tree.
Helpers are in `tools/sched_ext/include/scx/common.bpf.h` l.972–983:
`scale_by_task_weight(v) = v·w/100` and `scale_by_task_weight_inverse(v) = v·100/w`.

**scx_simple** (`scx_simple.bpf.c`).
- Charge: `simple_stopping()` adds `scale_by_task_weight_inverse(p, SCX_SLICE_DFL − p->scx.slice)` to `dsq_vtime`.
  This charges the slice *consumed* according to the kernel's slice countdown, × 100/weight.
- Clock: `simple_running()` sets `vtime_now = max(vtime_now, p->dsq_vtime)`. The comment admits this is racy across CPUs.
  The clock is the max over running tasks' vtime, not a weighted average V as in EEVDF.
- Idle credit cap: `simple_enqueue()` clamps `vtime ≥ vtime_now − SCX_SLICE_DFL`, which allows one 20 ms slice of
  credit. The cap is the same for all weights (not ×100/w), unlike EEVDF's weight-scaled clamp.
- New tasks: `simple_enable()` sets `dsq_vtime = vtime_now`.
- Δ/limits: wakeups that find an idle CPU go to `SCX_DSQ_LOCAL` and skip the vtime order, which is fine when a CPU is idle.
  There is one shared DSQ and no preemption (the header says so). As the comment says, a yield sets the slice to 0 and is
  charged a full slice. The header's "global weighted vtime scheduler" is accurate. There is no eligibility and no deadline:
  it is a WFQ/virtual-clock scheduler, not EEVDF.

**scx_flatcg** (`scx_flatcg.bpf.c`, 978 lines).
- Hierarchy flattening: `cgrp_refresh_hweight()` (l.192) computes `hweight = Π_level w/Σ(active sibling w)`
  in FCG_HWEIGHT_ONE fixed point, counting only *active* children (`nr_active`). The result is cached by a global
  `hweight_gen`, which is bumped on weight or tree changes (`fcg_cgroup_set_weight()` l.589).
- Two levels of vtime. (a) Cgroups: an rbtree keyed by `cvtime`. `fcg_dispatch()` charges a **full**
  `cgrp_slice_ns·ONE/hweight` upfront (l.690, "prevents lowpri thundering herd") and trues it up later with
  `cvtime_delta` = (actual − slice)·ONE/hweight (l.775–786). (b) Tasks in a cgroup: the same charge as
  scx_simple (l.555) against a per-cgroup `tvtime_now`, with the same 1-slice cap (l.399).
- Idle credit cap for cgroups: `cgrp_cap_budget()` (l.250) clamps `cvtime ≥ cvtime_now −
  cgrp_slice_ns·nr_cpus·hweight/(2·ONE)`. The cap scales with hweight ("a full-hweight cgroup can immediately take up
  half of the CPUs").
- Moving a cgroup keeps the relative vtime (`fcg_cgroup_move()`, l.940). Time spent bypassed is charged afterwards (l.570).
- Δ/limits (README/header vs code): the header's "outperforms CFS by ~3% / ~10%" is a historical,
  unreproduced claim against CFS, with no EEVDF data. The header itself admits that thundering herds of cgroups
  under a low-priority parent can exceed their entitlement. **Only `cgroup_set_weight` is implemented: there are no
  `cgroup_set_bandwidth` and no `cgroup_set_idle` ops** (SCX_OPS_DEFINE l.~960), so `cpu.max` and `cpu.idle` are ignored.
  Fairness across CPUs comes only from the shared cgroup tree plus per-cgroup DSQs, with no per-CPU lag.

**Also present, README only:** `third_party/scx/scheds/rust/scx_eevdf` (v1.1.4) describes itself as "a port of the
kernel's own EEVDF scheduler to sched_ext". It names its deviations, for example an eligibility test on a
snapshot or trylock and a costlier yield. I read the README only, not the code. It is a useful oracle for `--fair`.

---

## 7. LFOC / LFOC+ (short)

A. García-García, J. C. Sáez, F. Castro, M. Prieto-Matías, "LFOC: A Lightweight Fairness-Oriented
Cache Clustering Policy for Commodity Multicores", ICPP 2019, DOI 10.1145/3337821.3337925
(arXiv:2402.07578). J. C. Sáez et al., "LFOC+: A Fair OS-level Cache-Clustering Policy for Commodity
Multicore Systems", arXiv:2402.07693. **Not read beyond search snippets.** These papers target fairness in
*slowdown* from LLC sharing, using Intel CAT partitions. That is a different property from CPU-time proportional share:
two tasks can get exactly the CPU time their weights say and still slow down unequally. Out of scope for `--fair`
except as a caveat.

---

## Implications for an Aegis `--fair` profile

1. **Checkable by measurement (CPU share):** pin N CPU-bound tasks of known nice to one CPU, in one cgroup,
   with autogroup bypassed. Compare `sum_exec_runtime` (from `/proc/<pid>/sched` or schedstat) against the
   table in §2. Use the scx-weight column as the target and the fair column for the EEVDF baseline (they differ at nice 19 and SCHED_IDLE).
2. **Checkable by measurement (lag):** sample per-task service against the fluid ideal `w_i/Σw·Δt` and
   report the max |lag| per window. The target is about one slice (paper corollary: |lag| < q). EEVDF 7.3.5 clamps at
   max_slice + 1 tick.
3. **Checkable by measurement (cgroup weights):** two cgroups with `cpu.weight` 100:300 on saturated CPUs should
   split about 25/75. Aegis must implement `ops.cgroup_set_weight`, or the knob is silently ignored (doc §3).
4. **Checkable by measurement (sleeper credit):** a periodic sleeper against a hog. Its credit should be bounded
   (scx_simple: 1 slice, unweighted; EEVDF: clamped and DELAY_ZERO ≤ 0 for sleepers).
5. **Code inspection only:** the charge formula (consumed ns × 100/w), the clock definition (max vs weighted
   average), and the cap on idle credit. Also whether it is weight-scaled, and the handling of new and migrated tasks (`ops.enable`, cross-DSQ
   vtime rebasing, as in flatcg l.940).
6. **Code inspection only:** whether `cgroup_set_bandwidth` and `cgroup_set_idle` are implemented. If they are not,
   document that `cpu.max` and `cpu.idle` are inert for SCHED_EXT tasks (inference from ext.c and fair.c, §3).
7. **Code inspection only:** that the `--fair` path never uses `SCX_SLICE_INF` or unbounded local-DSQ
   batching that breaks the slice-based lag bound.
8. **Weight precision:** `p->scx.weight` is quantized (nice 19 = SCHED_IDLE = 1). If exact parity with fair matters,
   derive the weight from `p->static_prio` / policy (read-only task fields) instead.
9. **Cannot guarantee, partial mode:** fair-class tasks always preempt SCX tasks (fair > ext). The `--fair`
   property can only hold *among SCHED_EXT tasks* and on the CPU time fair tasks leave over. Only the
   ext_server (about 50 ms/1 s, inference) bounds starvation.
10. **Cannot guarantee, any mode:** RT, DL and stop classes, IRQ and softirq time all sit above ext. Measured shares must
    subtract them, or be taken on quiet CPUs.
11. **Cannot guarantee:** behaviour during bypass (load, unload, error). Scheduling is then global FIFO with 5 ms slices and no weights.
    Exclude these windows from fairness metrics, using `SCX_EV_BYPASS_*` in `/sys/kernel/sched_ext/root/events`.
12. **Liveness, not fairness:** the watchdog only ensures every runnable task runs within `timeout_ms` (≤ 30 s).
    A starvation test should assert a much tighter bound of its own.
13. **Slice precision:** SCX slices are enforced at the tick (≤ 1 ms overrun at HZ=1000, no hrtick). EEVDF 7.3.5
    may also overrun after a repick (Kaushik fix absent). Compare at about 1 ms resolution, not finer.
14. **SMP:** all proved bounds (Stoica) and the EEVDF lag are per runqueue. Fairness across CPUs (N+1 hogs on N CPUs)
    has to be measured separately. Neither EEVDF nor scx_simple or flatcg has a formal bound for it.
15. **LC vs BE:** the only knob data (Arpaci-Dusseau) is CFS 5.15. Any claim about SCHED_IDLE or `cpu.idle` under Aegis or EEVDF
    7.3.5 needs our own measurement. Cache-sharing fairness (LFOC) is a separate property and must not be claimed.
