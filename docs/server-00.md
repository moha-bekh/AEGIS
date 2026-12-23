# SERVER-00 — Audit for a service-oriented profile, and GO/NO-GO per axis

> 2026-11-19. Research step only: no code, no measurement. Requested by the user through the
> brief "AEGIS — Server-Aware Scheduling Research" (French original, kept in the conversation),
> first mission: "Commence uniquement par SERVER-00 […] Ne commence pas l'implémentation avant
> validation de SERVER-00." Companion documents: `docs/decisions/0028-server-profile-research.md`
> (ADR, accepted) and `docs/server-roadmap.md` (refined phases SERVER-01 to 07).
> Default at the time of writing: `p10` + ADR 0015 to 0027 (commit `31c9e24c`).

## 0. Two corrections to the brief's starting figures

1. **R8/R9 (−5%) is not a policy gap.** Phase 28 (`docs/phase-28.md`, step 0) and Phase 41
   (`docs/phase-41.md` §2) attribute it to the sched_ext mechanism: the thinnest loadable policy
   (`floor`, `scxsimple`) loses as much as Aegis (Q5 146.9k against 145.8k req/s), the same
   Aegis policy written in `fair.c` loses only ~1% (`docs/phase-28-kernel.md`, VM), and two
   cuts of the BPF cost (−15% and −20%) left throughput unchanged. In R8/R9 at the measured
   load, 99.99% of `dispatch()` calls find every DSQ empty: **every wakeup lands on an idle
   CPU; nothing waits in a run queue.** A placement or priority policy has no queue to act on.
   *Addendum (Phase 42, `docs/phase-42-kernel.md` §4b):* on the host a no-policy sched_ext
   scheduler (`scx_nullsel`) loses 3 to 4% on R8 and R9, Aegis about 5%: **1 to 2 points are
   Aegis' own code**, mostly `select_cpu()` time on the saturated servers (§4c there), not a
   queueing decision.
   A kernel fast path recovers ≤ 0.4% (VM).
2. **E2 (+9% energy per request) is closed** by `--sync-affine`, default since ADR 0029 (Phase
   42): 1,206 µJ against EEVDF 1,212, `20261119T111218Z-phase32-energy`. It is a low-load
   placement rule, not a service-awareness feature.

Consequence for the whole programme: **a server profile will not be justified by R8/R9 as they
are configured today.** It must be justified by scenarios where tasks of a service *do* wait
behind other work: over-subscription, multi-tenancy, mixed batch + latency services. This is
also where Aegis's measured advantage already is (S1/S2/R1/R6/R7: tails ÷100 under load).

## 1. What already exists in Aegis

| mechanism | where | status | relevant to axis |
|---|---|---|---|
| per-task behaviour classifier r3 (interactive, light sleeper, `cpu_bound`…) | ADR 0009, Phase 03 | default | all |
| class slices, LAT/BATCH DSQs, LAT timer 250 µs, tick mechanism E | ADR 0010, Phase 10 | default | D, E |
| wakeup graph measurement (offline, bpftrace) | Phase 13 §1 | tool | B |
| `--wake-group`: do not preempt a member of the waker's group | Phase 13 | opt-in | B |
| `--sync-guard`, `--sync-learn`: per-waker learned trust of `SCX_WAKE_SYNC` | ADR 0015, 0019 | default | B, D |
| `--prev-idle`, `--victim-drain` | ADR 0016 | default | D |
| `--queued-wakeup` (`SCX_OPS_ALLOW_QUEUED_WAKEUP`) | ADR 0020, Phase 28 | default | D |
| `--wake-llc`, `--pack` (low-load packing, skips sync wakeups) | ADR 0024, 0025 | default | D, energy |
| `--sync-affine` (sync wakeup near the waker at low load) | Phase 33 / 42 | opt-in, being re-measured | D, energy |
| `--sync-local` (wakee into the waker's local DSQ when saturated) | Phase 38 | opt-in | B, D |
| `--llc-batch`, `--steal-cold-us` (per-LLC queues, stealing) | Phases 12, 24 | opt-in | D |
| `--cache-spread`, `--cache-queue` (L3-aware placement from a PMU event) | Phases 39, 40 | opt-in | D |
| `--cgroup-weight` (`tg->scx.weight` divides the vtime charge, flattened at the leaf) | Phase 28 step 4 | opt-in | A, C |
| `--cgroup-max` (group budget per period, `THROTTLE_DSQ`, BPF timer) | Phase 28 step 4 | opt-in | C |
| `--roles FILE` (comm / cgroup substring / pid → audio, render, fg, bg) | Phase 16 | opt-in | A, E |
| `--auto-bg` (automatic background detection) | ADR 0022 | default | C, E |
| `--progress-guard` (livelock detector), victim drain bound, 30‰ head bound | Phase 18, ADR 0016 | opt-in / default | safety |
| per-program BPF cost (`phase28-cost.sh`), energy (`phase32-energy.sh`), migration trace (`phase34-migtrace.sh`) | Phases 28, 32, 34 | tools | metrics |
| client/server workloads `synth-load rpc` (R8: 24 clients / 4 servers; R9: + 2 backends, think time) | Phase 13 §2, Phase 09 | bench | bench |

Compliance measured in Phase 28/29: with both cgroup options, `cpu.weight` 100 against 1000
gives 9.0% (EEVDF 9.1%), `cpu.max` 20% gives 20.4% (EEVDF 20.0%).

## 2. Tried and abandoned (or kept opt-in), with the reason

| idea | phase | result | lesson for SERVER |
|---|---|---|---|
| online auto-tuning (hill, bandit, ctx) | 14 | flat landscape in VM; bandit/ctx worse under hackbench (p99 +103%, +77%) | brief §8 is right: fixed configurations first |
| learned decision tree instead of rules | 15 | worse outside the training workload (8.6–24% error against 3.1%) | no learned dependency model without ground truth |
| `--wake-group` | 13 | hackbench probe −11%, ~150 ns per wakeup, criterion not met | grouping communicating tasks is weak on its own |
| `--tick-local`, `--local-timer` | 13b/c | R8 p99.9 ÷17 to ÷42 but p99 ×1.9 to ×4.6, throughput −4% | waiting next to the partner trades median for tail |
| `--local-yield` | 13d | livelock (842 M yields), not seen by the watchdog | any "give the CPU to my partner" rule needs a bound and the progress guard |
| local-victim drain v1/v2 | 18 | hackbench ×10, ×4 | starvation guards must be time-based and loose |
| `--local-dispatch`, `--llc-batch` | 10, 12 | migrations ÷2 to ÷11, no throughput gain, tails worse | brief §7 is right: fewer migrations is not a win in itself |
| cgroup options by default | 29 | probe p50 +15 to +17% under load | per-group accounting on the hot path has a measurable cost |
| `--cache-spread`, `--cache-queue` | 39, 40 | reproducer gains, no real-app gain; hurts with 8 hogs | locality wins only on cache-bound workloads |
| `--sync-local` | 38 | VM ping-pong gap −9.5% → −3.3%, probe p99 ×3.7 | saturated partner placement costs latency elsewhere |
| BPF cost cuts for R8/R9 | 29, 41 | −15 to −20% BPF time, 0 throughput | the gap is not in our code |

## 3. Limits that belong to sched_ext (kernel 7.2.11), not to the policy

- **Wakeup path**: the class path costs a fixed few µs per request/response (enqueue on the
  waker CPU, no `wake_affine`, IPI pattern); Phase 28 measured +2.6 µs per request on the
  server side. Not reachable from BPF.
- **Partial mode** (ADR 0003, mandatory on this host): only tasks with `SCHED_EXT` policy are
  scheduled. A server profile in partial mode needs a launcher that sets the policy for the
  service tree (as the campaigns already do). `SCHED_IDLE` stays in the fair class.
- **cgroups**: `tg->scx.weight` is maintained without `ops.cgroup_*`; Aegis does not implement
  `ops.cgroup_init/exit/move/set_weight/set_bandwidth` yet (present in
  `kernel/sched/ext/internal.h`). Hierarchy is flattened at the leaf. A cgroup id is available
  per task through the kfunc `scx_bpf_task_cgroup()` (`kernel/sched/ext/ext.c:10658`, acquire:
  must be released).
- **No blocking-reason information**: at `ops.runnable/quiescent` the kernel tells that a task
  slept or woke, and who woke it (current task at wakeup), never *what it waits for*. A
  "waits-for" edge can only be inferred (waker history), or declared by the application.
- **Priority inheritance** exists only for rt_mutex/PI futexes, outside sched_ext's control;
  proxy execution is not enabled in the host kernel (`/proc/config.gz` has no `PROXY_EXEC`).
- **Hotplug**: Aegis detaches at each CPU change (Phase 18 #43).
- **Watchdog**: a starved runnable task ejects the scheduler (`SCX_EXIT_ERROR_STALL`); any
  boosting or budget rule must stay well under that bound (Phases 10, 18).

## 4. What could really benefit from a server profile

A scheduler policy can beat EEVDF only where **a latency-critical task waits behind other
runnable work**. Candidates:
1. **Multi-tenant over-subscription**: an API tenant (request/response) sharing CPUs with a
   batch tenant (build, encode, workers). EEVDF + `cpu.weight` gives each tenant its share but
   not a latency bound inside the share; Aegis already gives ÷100 tails to interactive tasks
   under hogs (S2, R1, R7). Untested: whether that holds for a *service chain* with weights.
2. **Chains under contention**: client → API → worker → DB where each stage competes with
   hogs. A boosted stage holding the chain may shorten end-to-end latency (axis B). This only
   exists when the chain's tasks are queued; it must be shown first (SERVER-02 measurement).
3. **Isolation of a noisy tenant** (`cpu.max`/budget per workload) with latency preserved for
   the others: the combination EEVDF cannot do in one mechanism.
4. **Low-load energy per request** (small servers): `--sync-affine`, `--pack` (already in
   progress, not service-aware).

Not candidates (current data): R8/R9 as configured (no queue), raw throughput of CPU-bound
batch (Aegis already equal or better: R1 28.2 against 29.8 s, R5, R6).

## 5. Missing data to identify application dependencies

1. **Run-queue wait per task and per stage** in R8/R9 and in the new scenarios (sched_wakeup →
   sched_switch-in, bpftrace, allowed): does any stage wait at all, under which load?
2. **Ground truth of the request path**: per-request stage timestamps (enqueue, start, end,
   reply) inside `synth-load rpc` and the new services (we own the load generator, so this is
   cheap and exact), optionally USDT probes for real servers.
3. **Waits-for versus wakes**: on the same runs, compare the wakeup graph (who wakes whom,
   Phase 13 tool) with the ground truth: precision and recall of "A blocked, its usual waker B
   is runnable" as a waits-for predictor.
4. **Cgroup tree of real services**: systemd places user services in `app.slice/*.scope`;
   check stability of cgroup ids across restarts and fork storms.
5. **Cost** of a cgroup-id lookup and of a per-group table update per `runnable()`
   (`phase28-cost.sh`), given Phase 29's +15% p50 for the existing cgroup accounting.

## 6. Minimal experiments that can confirm or refute each hypothesis

| hypothesis | minimal experiment | refuted if |
|---|---|---|
| H-A: cgroup v2 identifies workloads stably and cheaply | observation mode: per-cgroup CPU time, runnable time, wakeup edges exported; compare with `cpu.stat` | per-group CPU time differs > 2% from `cpu.stat`, or BPF cost > 100 ns per wakeup |
| H-B0: chain stages wait in a queue under contention | run-queue wait per stage, chain + 0/12/24/48 hogs, EEVDF and Aegis | wait < 5% of end-to-end latency at every load |
| H-B1: the wakeup graph predicts waits-for | precision/recall of the inference against stage timestamps | precision < 80% |
| H-B2: boosting the runnable holder shortens the chain | shadow mode first (log decisions), then bounded boost, A/B | end-to-end p99 not better beyond noise, or other tenants' p99 worse |
| H-C: per-workload latency isolation beats EEVDF + cgroups | API tenant + batch tenant, weights 1:1 and 1:4, offered load fixed | API p99 not better than EEVDF+cgroups, or shares off by > 2 points |
| H-D: a server placement set improves throughput | existing opt-ins (`--sync-affine`, `--llc-batch`, `--cache-spread`, `--sync-local`) on the new scenarios | within noise everywhere (as on R1–R9) |
| H-E: a fixed `--server` set beats `p10` on server scenarios without losing elsewhere | combined set, full campaign | loses on any desktop measure, or wins nowhere |

## 7. Risks

- **Performance**: per-group accounting on the hot path (Phase 29: +15% p50); graph upkeep
  (Phase 13: ~150 ns per wakeup); map lookups in `select_cpu`.
- **Fairness**: priority amplification (a whole service boosted through a cycle of wakeups),
  inversion (a boosted holder blocked behind a throttled group), starvation of the batch
  tenant; budgets that interact with `cpu.max` twice (kernel and BPF).
- **Safety**: watchdog ejection if a boosted or budgeted rule starves a runnable task; group
  tables keyed by ids of deleted cgroups or exited tasks; livelock patterns of Phase 13d
  (any yield-to-partner rule); affinity/cpuset violations in placement (Gate A checks them).
- **Measurement**: R7 probe p99.9 varies ×2 between identical configurations (Phase 42 A/A);
  R9 needs ≥ 3 rounds to see a 1% effect; multi-tenant scenarios add variance from the
  offered-load generator itself (to be calibrated before any A/B).

## 8. Comparison strategy

Configurations, in every SERVER campaign (rotated order, ≥ 3 rounds, noise band from the
spread):
1. EEVDF default.
2. EEVDF + cgroups (`systemd-run --user --scope -p CPUWeight=… -p CPUQuota=…`; the `cpu`
   controller is delegated to the user manager on this host, so no root is needed).
3. Aegis `p10` (Desktop, default).
4. Aegis Server minimal (`p10` + `--cgroup-weight` + `--cgroup-max`).
5. Aegis Server + each mechanism alone; 6. combined.
7. `scx_layered`: source in `third_party/scx/scheds/rust/scx_layered`, not built yet. Building is
   allowed; **loading it needs a new sudoers entry** (like `51-aegis-lavd`), i.e. the user's
   consent. A comparable configuration = one layer per tenant with the same weights.

Workloads: R8, R9, R6 SQLite + hogs, R5 hackbench, R1 build, S1 CPU-bound, R7 mixed, plus the new
service scenarios of SERVER-02 (unix sockets and TCP loopback, API + workers, API + DB,
weighted tenants, blocking chains), each with a fixed offered load (open loop) as well as the
current closed loop.

## 9. GO / NO-GO per axis

| axis | verdict | condition / reason |
|---|---|---|
| A — Workload identity | **GO (observation only)** | cheap to build on cgroup v2, already partly there (`--cgroup-weight`, `--roles cgroup=`); needed by C and B. No scheduling effect until SERVER-05. |
| B — Dependency / critical path | **CONDITIONAL** | GO for SERVER-02 measurements (H-B0, H-B1) only. The policy (SERVER-04) is NO-GO unless chain stages are shown to wait in a queue and the inference reaches ≥ 80% precision. It cannot help R8/R9 as configured. |
| C — Workload isolation | **GO** | the most plausible added value against EEVDF + cgroups: latency inside a share. Builds on existing `--cgroup-*`. Must beat EEVDF + cgroups, not just EEVDF. |
| D — Throughput-aware | **NO-GO for new mechanisms** | twelve placement/locality phases already explored; reuse the existing opt-ins on the new scenarios (H-D) and add nothing new without a lead from the data. |
| E — Server profiles | **GO as a configuration, later** | a fixed set selected by SERVER-03/05 measurements; no auto-tuning (Phase 14). Defined in SERVER-06 only from mechanisms that won. |

## Acceptance checklist

- [x] existing mechanisms, abandoned ideas and sched_ext limits listed with their sources
- [x] missing data and minimal experiments with refutation criteria
- [x] risks and comparison strategy (EEVDF, EEVDF + cgroups, `scx_layered`)
- [x] GO/NO-GO per axis; ADR 0028; refined roadmap
- [x] user validation of SERVER-00 (free hand, 2026-11-19)
