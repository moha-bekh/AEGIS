# Aegis — Adaptive & Predictive Linux CPU Scheduler

> Agent execution roadmap — experimental Linux `sched_ext` scheduler.
>
> Status: proposal. No code has been implemented or benchmarked by this document.

## 0. Mission

Build an experimental CPU scheduler that profiles runnable tasks, classifies their recent behavior, dynamically selects scheduling policies, and later predicts near-future CPU bursts. Validate with controlled benchmarks against Linux fair scheduling and other sched_ext schedulers.

**Core hypothesis:** behavior-aware scheduling can improve tail latency of interactive workloads under mixed load without an unacceptable loss of throughput, fairness, or power efficiency. This is a hypothesis to measure, not a presumed result.

**Non-goals initially:** patching the Linux kernel, production deployment, using ML before a statistical baseline, scheduling RT/deadline tasks, tuning the macOS host, and claiming bare-metal gains from VM-only measurements.

## 1. Architecture and implementation strategy

- Development: Mac over SSH to **dedicated physical Linux test host**.
- Target: supported Linux kernel with `CONFIG_SCHED_CLASS_EXT=y`, BPF/BTF and compatible sched_ext API.
- Implementation: begin with official `tools/sched_ext/scx_simple` (BPF/C + userspace loader), then implement our own policy. Alternatively prototype scheduling decisions with `scx_rustland` / its core, but measure userspace round-trip overhead separately.
- Rust for CLI, profiling/metrics, orchestration, replay and optional predictive component; BPF/C for low-cost in-kernel dispatch decisions when needed.
- Persist metrics and machine-readable benchmark results. CPU-bound/interactive/I/O-bound are **task behavior labels**, not necessarily Linux scheduling classes or cgroups.
- Keep Linux's standard RT/deadline handling intact. First tests should use partial switching via `SCX_OPS_SWITCH_PARTIAL`, if compatible with the chosen starter and kernel, to affect only intentionally designated `SCHED_EXT` tasks.
- Do not assume package names or struct-ops signatures are stable: inspect **the actual target kernel headers, samples and chosen scx revision** before writing/loading code.

### Suggested repository structure

```text
.
├── README.md
├── AGENTS.md
├── docs/
│   ├── design.md
│   ├── sched-ext-notes.md
│   ├── experiments.md
│   └── decisions/
├── scheduler/
│   ├── bpf/
│   └── userspace/
├── profiler/
├── workloads/
│   ├── cpu/
│   ├── interactive/
│   ├── io/
│   └── mixed/
├── benchmarks/
│   ├── configs/
│   ├── scripts/
│   └── results/
├── scripts/
│   ├── preflight.sh
│   ├── load.sh
│   ├── unload.sh
│   └── recover.sh
└── tests/
```

## 2. Agent operating rules — mandatory

1. **Inspect before changing:** read `uname -a`, `/sys/kernel/sched_ext/state`, running kernel config, architecture, BTF availability, tool versions, CPU topology, permissions and existing schedulers. Report incompatibilities; do not improvise kernel upgrades.
2. **No destructive/privileged action without explicit approval:** no reboot, kernel install, sysctl persistence, `sudo` BPF load, policy switch affecting host processes, remote networking/firewall modifications, or editing boot configuration unless user approves that specific action. The agent can prepare commands and ask for approval at the gate.
3. Never run experiments on shared production servers, Proxmox hosts with critical VMs, or other users' machines. Prefer dedicated physical test hardware with an out-of-band/local recovery path.
4. Maintain at least one independent SSH session and document a recovery path. Do not assume watchdog/fallback guarantees recovery from every kernel or BPF bug.
5. Implement the smallest working change, compile, run unit tests, capture output, then proceed. Keep commits focused and tag each milestone.
6. Every phase must include a short design note, test plan, results or explicit "not yet tested" status, and acceptance checklist.
7. Never invent results. Preserve raw logs, kernel version, scheduler commit, toolchain versions and workload configuration for every benchmark.
8. Avoid overfitting to a single workload. Measure fairness, throughput, p50/p95/p99 latency, context switches, migrations, CPU utilization and scheduler overhead where practical.
9. Keep a neutral baseline: standard Linux fair-class scheduler (EEVDF on applicable kernels); do not call every baseline 'CFS'.
10. Treat the BPF verifier, CPU affinity, task lifetime, concurrency, per-task state cleanup and starvation avoidance as first-class design constraints.

## 3. Milestone plan

### Phase 00 — Host qualification and reproducible lab

**Deliverables:** `scripts/preflight.sh`, `docs/environment.md`, `scripts/recover.sh`, baseline capture harness.

- Identify dedicated physical Linux machine, architecture, CPU topology, kernel and build IDs.
- Check `CONFIG_SCHED_CLASS_EXT=y`, `CONFIG_BPF=y`, `CONFIG_BPF_SYSCALL=y`, `CONFIG_BPF_JIT=y`, `CONFIG_DEBUG_INFO_BTF=y`, and `/sys/kernel/sched_ext/state`.
- Check clang/LLVM, bpftool, libbpf, Rust toolchain, kernel headers/source examples. Check secure environment policies for BPF permissions.
- Pin working kernel/toolchain/scx revisions; log exact compatibility.
- Confirm ability to run and stop known-compatible stock sched_ext examples. Loading requires user approval.
- Record idle baseline and mixed-load baseline on stock fair scheduler.

**Exit criterion:** repeatable build and rollback procedure; machine can return to baseline without requiring a normal agent session.

### Phase 01 — Minimal policy (FIFO / weighted-vtime baseline)

**Deliverables:** first custom `sched_ext` implementation, CLI start/stop/status, tests, debug counters.

- Start from `scx_simple` **version matching the target kernel**, understand `select_cpu`, `enqueue`, `dispatch`, `running`, `stopping`, and `sched_ext_ops`.
- Establish a working minimal DSQ implementation. Introduce a simple configurable time slice.
- Verify task lifecycle cleanup, CPU hotplug assumptions and enqueuing edge cases.
- Prefer partial switching first, and explicitly enroll only test tasks via `SCHED_EXT` where supported.
- Demonstrate activation, scheduling of a controlled test process, stopping and restoration of default scheduling.

**Exit criterion:** a real test task is scheduled with the custom policy, logs/counters agree and shutdown/fallback works.

### Phase 02 — Profiling and workload characterization

**Deliverables:** per-task state, metrics dump, synthetic workloads and dataset format.

Collect (where accessible, with documented caveats):
- CPU burst duration / exponentially smoothed runtime;
- inter-wakeup intervals, voluntary vs involuntary preemptions;
- runnable queue wait / wakeup-to-running latency;
- blocking time and a **heuristic** I/O-bound score (do not equate all sleeps with I/O);
- CPU migration counts, CPU affinity constraints and timestamps.

Generate controlled workloads: sustained CPU compute, short interactive bursts, sleeping/waking loop, I/O-like blocked worker, mixed workload. Use task identifiers safe against PID recycling; clean state on task exit.

**Exit criterion:** metrics differentiate test workloads and no obvious data races or unbounded map growth.

### Phase 03 — Rule-based dynamic classification (MVP core)

**Deliverables:** task classifier with configurable thresholds and reasons for decisions.

Start with `interactive`, `cpu_bound`, `sleepy_or_io_like`, `mixed`; optionally add `background` only with an explicit priority/intention signal (do **not** infer user importance only from CPU usage). Use EWMA of burst and wakeup metrics, hysteresis, minimum observation count, confidence and periodic reclassification. Do not assume a classification is a truth label.

Compare classifier output against deliberately labeled synthetic workloads, and calculate confusion matrix + transition rate.

**Exit criterion:** classifier demonstrably reacts to phase changes without oscillation; decision trace logs the relevant signals.

### Phase 04 — Adaptive dispatch and priority policies (first release)

**Deliverables:** multiple DSQs / policies, per-class scheduling configuration, tests and comparative results.

- Map classes to dispatch queues or virtual priority/deadline policy: interactive short wakeup-to-run latency; CPU-bound throughput; mixed/fair default; sleepy/I/O-like prompt service on wakeup.
- Preserve fairness and avoid starvation with aging, bounded priority advantages and periodic reevaluation.
- Respect affinity and CPU availability; avoid unnecessary migrations and cache thrash.
- Add tunable policy knobs and a safe default fallback.
- Compare against Phase 01 and the kernel baseline under identical workloads.

**Exit criterion:** functional adaptive scheduler and measured tradeoffs. A result worse than baseline still counts as meaningful experimental evidence.

### Phase 05 — Predictive version

**Deliverables:** predictor library, offline evaluator, ablation results, predictive scheduler flag.

Start with a simple CPU burst EWMA:

`pred_next = alpha * observed_last + (1 - alpha) * pred_prev`

Evaluate MAE/MAPE where meaningful, calibration and outliers. Avoid using future samples or label leakage. Add transition prediction only if it is supported by data and improves scheduling decisions. Keep prediction per-task bounded and cheap; update at safe, measured intervals rather than invoking costly inference in the hot path.

Run A/B: adaptive heuristic without predictor vs same policy with predictor. If prediction adds no benefit, retain it as optional experimental mode.

**Exit criterion:** reproducible prediction and evidence of its effect (positive, neutral or negative) on scheduler metrics.

### Phase 06 — Rigorous performance study

**Deliverables:** reproducible benchmark scripts, raw data, plots and `docs/results.md`.

Baselines: stock fair-class scheduling, our Phase 01, our Phase 04, our Phase 05, plus compatible `scx_lavd` and `scx_layered` if available. Test workloads repeatedly under identical host conditions. Include contention scenarios: 1, N/2, N, 2N runnable threads; mixed interactive + CPU-saturating; bursty service; optional disk-heavy load.

Capture: p50/p95/p99 wakeup-to-running latency, throughput, starvation/outliers, fairness, migrations, context switches, CPU utilization, BPF/user-space policy overhead, and idle power if measurable. Include the cost of instrumentation. Show medians and dispersion across multiple runs; label inconclusive results.

**Exit criterion:** a report honestly identifying where the algorithm helps, where it harms, and limits of measurement.

### Phase 07 — Optional research branch

Only after evidence from Phase 06:
- tiny user-space model (decision trees / online classifier), with BPF-friendly distilled decision rules;
- local vs global DSQs and cache locality;
- SMT/NUMA awareness where the test machine supports it;
- latency SLO feedback controller;
- energy/performance tradeoffs;
- predictive transitions and online adaptation with ablation tests.

**Exit criterion:** one hypothesis, one controlled experiment, and a measured conclusion per research branch.

## 3b. Research track (Part II, added 2026-11-14)

### Completed after Phase 07 (for context)

- **P08** (`docs/phase-08.md`): consolidated config, preempted victim kept on its own CPU (P08v).
- **P09** (`docs/phase-09.md`, `docs/vm-matrix.md`): real applications (kernel build, x264, xz,
  Blender, hackbench, SQLite, desktop mix); distroproof VM matrix across distro kernels, switch-all
  in VMs only; hackbench preemption storm found and fixed.
- **P10** (`docs/phase-10.md`, ADR 0013): BPF-timer LAT bound (HZ-independent), bounded head-of-queue
  for light sleepers, 6.12 kernel-bug workaround; **P10 is the default**. Independent verification
  with omniscient (`docs/phase-10-omn.md`). Migration experiment `--local-dispatch`
  (`docs/migrations.md`): hog migrations ÷11, not default.

State of the art in this repo: P10 beats EEVDF on every latency tail under load (5–200×), equals it
on throughput, loses ~0.4 µs median, slightly worse fairness (0.987 vs 0.993), 10–40× more
migrations, and hackbench (+10 % duration, probe p99.9 12 vs 8 ms). Every result below is measured
against **P10 and EEVDF**, with the Phase 06 contract (3+ rotated rounds, noise band, raw data,
independent omn cross-check, no ejection tolerated).

Cross-cutting rules for Part II:
- **Hot-path budget.** The wakeup path costs ~2.2 µs of BPF today and that *is* the median gap with
  EEVDF. Each phase reports its added cost per wakeup (`bpf_stats`) and the median impact; nothing
  that adds hot-path cost without a measured tail/throughput gain becomes default.
- **Intelligence off the hot path first.** Prefer decisions computed in user space or in slow BPF
  paths (timers, per-window updates) and published to BPF through maps, over per-event inference.
- **One option per mechanism, off by default**, promoted only after Gate A + synthetic + real-app +
  omn campaigns. Dead experiments are removed (Phase 11).
- Safety unchanged: partial mode on the host, switch-all only in VMs, watchdog/`.exit` checked in
  every campaign.

### Phase 11 — Consolidation and simplification

**Deliverables:** cleaned BPF policy, ADR on removed options, re-validated P10.

- Remove or archive options that measured no benefit (deadline, vtime-avg, no-jump, tick-bound-all,
  victim-local guard, preempt-min, predictor hot-path use, class slices) — keep their data and ADRs.
- Make tunables **runtime-writable** (a BPF array map instead of rodata) so later phases can adapt
  them without reloading; keep loader-side validation and bounds.
- Re-measure P10 after cleanup (must be within noise of the current P10).

**Exit criterion:** smaller BPF policy (target ≤ 1 200 lines), identical measured behaviour, tunables
writable at runtime with bounds enforced and logged.

### Phase 12 — Locality v2: per-LLC queues and BATCH-only locality

**Hypothesis:** migrations (10–40× EEVDF) cost cache warmth and part of the median; per-LLC (CCX)
structure removes them without the LAT penalty seen with `--local-dispatch`.

- Variant A: `--local-dispatch` restricted to BATCH (LAT stays strictly ordered).
- Variant B: one BATCH DSQ per LLC with bounded work stealing across LLCs (compare with
  `scx_bpfland` / `scx_lavd` designs in `third_party/scx`).
- Measure migrations, LLC misses/instr, IPC (omn), S6 cache walk, R1/R7, hackbench probe.

**Exit criterion:** migrations within 2× of EEVDF on S1 and R1 with no regression of interactive
p99, hackbench probe, or throughput — or a measured explanation of why not.

### Phase 13 — Wakeup-graph awareness (who wakes whom)

**Hypothesis:** tasks that communicate (producer/consumer, request chains, pipes, hackbench
groups) should be co-located and treated as a unit; this closes the remaining hackbench gap and
helps servers.

- Record waker→wakee edges cheaply (sampled, bounded per-task table, decay); detect stable pairs
  and groups.
- Policies to test: place the wakee on the waker's core/LLC (sync wakeups), group-level vtime,
  avoid preempting a partner of the waking task.
- Workloads: hackbench, pipes/pingpong, a small client/server (e.g. local HTTP or redis-like),
  SQLite with a client.

**Exit criterion:** hackbench duration and probe p99.9 at least at EEVDF level, or a quantified
limit; edge-tracking cost per wakeup reported.

### Phase 14 — Online self-tuning (closed loop, user space)

**Hypothesis:** fixed knobs (timer period, light-sleeper threshold, LAT burst, slices) are not
optimal across machines and workloads; a slow user-space controller can tune them per workload.

- Objective function from live counters (e.g. interactive tail proxy, throughput, migrations,
  fairness) with explicit weights and safety bounds.
- Start simple (hill-climbing / multi-armed bandit over a small knob grid, seconds timescale),
  then contextual bandit keyed by workload signature (class mix).
- Guard rails: bounded steps, revert on regression, freeze switch, every change logged.

**Exit criterion:** on a sequence of changing workloads, the tuned scheduler matches or beats the
best fixed config chosen offline, with zero hot-path cost added; or evidence it does not.

### Phase 15 — Learned policy, distilled for BPF

**Hypothesis:** a small model trained offline on Aegis traces (features: shares, burst histogram,
wake rate, D-state, wake-graph degree) beats the hand-written classifier on decisions that matter
(preempt or not, LAT vs BATCH, slice), once distilled to a BPF-friendly integer decision tree.

- Dataset from `--trace` across all workloads; labels from outcomes (latency met/missed, throughput)
  rather than hand labels; strict train/test split by workload, no leakage.
- Distill to a depth-bounded tree in fixed point; verifier-safe; measure cost per decision.
- A/B against the rule classifier (Phase 03 r3) on the full campaign set.

**Exit criterion:** measured scheduling benefit vs rules at equal or lower hot-path cost — Phase 05
showed per-task burst prediction alone gives nothing on i.i.d. workloads, so the bar is outcomes,
not prediction accuracy.

### Phase 16 — Application and user context

**Hypothesis:** what the user actually feels is foreground app, audio, compositor, input handling;
exposing that context (from user space) yields larger perceived gains than any per-task heuristic.

- User-space agent maps processes/cgroups to roles (foreground window, audio, compositor, game,
  background build) from available sources (cgroup layout, D-Bus/compositor where present, manual
  config); publishes role → priority/latency class to BPF.
- Requires a graphical session: test in a VM with a desktop or on a machine with local access;
  workloads: audio xrun count under build load, frame-time jitter of a rendering loop, input-to-
  photon proxy.

**Exit criterion:** fewer audio xruns / lower frame-time p99 than EEVDF and P10 under load, with no
throughput loss for background work.

### Phase 17 — Cache/memory-aware and energy-aware placement

- Cache: use PMU signals (LLC misses, memory bandwidth) sampled off the hot path to keep cache
  polluters away from latency-sensitive tasks' LLC.
- Energy: consolidate on fewer cores at low load, frequency/boost awareness; measure with
  turbostat/RAPL (package energy per unit of work), idle and partial load.

**Exit criterion:** one measured win per sub-branch (cache-sensitive task p99 or energy per work
unit) without regressing P10's latency gains, or a documented null result.

### Phase 18 — Hierarchical fairness and scale

- cgroup-aware fairness (per-application shares) on top of per-thread classes.
- Scale and robustness: thousands of `SCHED_EXT` tasks, fork storms, many-CCX topologies (VMs with
  synthetic topologies), long runs (hours) with watchdog margins.
- NUMA if a multi-node machine becomes available.

**Exit criterion:** fairness between applications within a stated bound, no ejection or
regression at scale.

### Phase 19 — Research synthesis

**Deliverables:** a consolidated report / paper draft: problem, method, every hypothesis with its
controlled experiment and outcome (positive, neutral, negative), costs, limits, reproducibility
package (scripts, raw data, VM matrix, omn cross-checks).

**Exit criterion:** an independent reader can reproduce the headline results from the repository.

### Part II gates

- **Gate E (after 11):** cleaned, runtime-tunable P10 within noise of the validated P10.
- **Gate F (after 12–13):** user reviews locality and wake-graph results before adding learning.
- **Gate G (after 14–15):** decide whether learned/self-tuned policies justify their complexity
  (same spirit as Gate D).
- **Gate H (before 16–18):** hardware/session availability (graphical session, multi-node, power
  measurement) confirmed by the user.

## 3c. Part III — closing the gaps, towards a distribution default (added 2026-11-15)

**Goal.** Aegis cannot realistically replace EEVDF as the kernel default (sched_ext is an
extension by design; mainline would require parity on servers, NUMA, EAS, cgroups, RT interplay
and hundreds of machines). The realistic target is the one scx_lavd (Steam Deck) and scx_bpfland
reached: a sched_ext scheduler good enough to be a distribution's or a use case's default. Part III
attacks the measured gaps of P10 (rpc throughput −9 %/−18 %, hackbench duration and p99.9,
10–40× migrations, +0.4 µs median at full load) with methods not yet explored, borrowed from other
scheduling domains. **It starts after Phase 19**, and opens with a wide comparison so that every
later phase is judged against the best sched_ext schedulers, not only EEVDF.

Same contract as Parts I–II: one hypothesis per phase, short host A/B (Gate A + R1/R5/R8/R9 + S1–S3,
3 rounds) before any full campaign, default promotion only after the full S1–S6 + R1–R9 campaign,
null results documented, `stats.json .exit` checked for ejections, partial mode on the host.

### Phase 20 — Comparison with other sched_ext schedulers

**Hypothesis:** the gaps of P10 are not all intrinsic; some are already solved by another
scheduler, whose mechanism tells us where to look.

- Schedulers (all from `third_party/scx`, same commit, partial mode where supported, default
  options unless the scheduler's README recommends a desktop profile): EEVDF, Aegis P10 (default),
  scx_lavd, scx_bpfland, scx_cosmos, scx_flash, scx_p2dq, scx_rusty, scx_rustland. Partial mode
  (checked in the source, scx e7b3a21): native in lavd (`--partial`), rusty and rustland; absent in
  bpfland, cosmos, flash and p2dq. For those four, a minimal local patch (`--partial` setting
  `SCX_OPS_SWITCH_PARTIAL`, no policy change, kept in `third_party/patches/`) is applied for the
  host; their unpatched switch-all behaviour is measured in VMs only (vmguard), never on the host.
- Campaigns: phase06 S1–S6, phase09 R1–R9, phase16 M0–M2, phase17 E0–E3, phase10-omn (migrations,
  context switches, IPC, LLC misses), VM matrix subset (Arch, Fedora, Debian HZ=250).
- Output: one table per metric with the per-metric winner, a per-scheduler profile (where it wins,
  where it loses, which mechanism explains it, from its source), and a ranked list of mechanisms to
  borrow. Feeds the order of Phases 21–27.
- Prerequisite (user): sudoers lines for each scx binary (start) and `pkill -INT -x <name>` (stop),
  like `51-aegis-lavd`.

**Exit criterion:** complete table with ≥ 3 rounds per scheduler, no unexplained ejection, the
mechanism behind every metric where another scheduler beats P10 by more than the noise band
identified (or marked unknown).

### Phase 20b — Conformance audit (prerequisite to any "default" claim)

- `nice` / `SCHED_IDLE` / weights honoured (CPU share ratios measured against EEVDF), cgroup
  `cpu.weight` and `cpu.max` (sched_ext cgroup ops), affinity changes, hotplug, suspend/resume
  (VM), RT tasks interplay, long runs (Phase 18 results), switch-all daily use in a VM with desktop.

**Exit criterion:** each item measured, gaps either fixed or listed as known limitations.

### Phase 21 — Learned sync hint (handoff when the waker really blocks)

Inspiration: direct process switch in L4 and Android Binder, weighted wake-affine of fair.c.
Per waker, measure whether it blocks within a few µs after a sync wakeup (EWMA). Honour
`SCX_WAKE_SYNC` (wakee on the waker's CPU, warm cache, no migration) only for wakers that do;
otherwise look for an idle CPU (current `--sync-guard`). Target: keep R8's fix, recover R9 and
hackbench throughput.
**Exit:** R9 req/s and hackbench duration within the noise band of EEVDF, R8 p99.9 unchanged.

### Phase 22 — Least Attained Service (queueing theory)

Priority to the task that has received the least CPU since its wakeup (LAS / foreground-
background), optimal for tail latency under heavy-tailed service times without any prediction.
A principled replacement for hand-tuned burst thresholds (Phase 15: reactivity beats a learned
model). Implemented as the LAT/BATCH ordering key (attained service since wakeup, bounded).
**Exit:** latency tails ≤ P10 on S1–S6, hackbench p99.9 better, fewer tunables than r3.

### Phase 23 — Sojourn-time control (CoDel-style queue management)

From network AQM (CoDel, fq_codel): control the time spent in a DSQ, not its length. When the
minimum sojourn over an interval exceeds a target (e.g. 1 ms for LAT), act: wake/kick an extra
CPU, demote the heaviest LAT tasks to BATCH, or shorten the running batch slice. Target:
hackbench p99.9 (12 ms vs EEVDF 7 ms) where the LAT DSQ overflows.
**Exit:** hackbench probe p99.9 ≤ EEVDF, no regression elsewhere.

### Phase 24 — Per-LLC queues with work stealing (Go, Tokio, Cilk, FreeBSD ULE)

Local queue per CPU or per CCX, steal only when empty, steal half, topology-aware thresholds
(ULE), cache-hot test on the previous CPU (time since it last ran). Successor of Phase 12 (which
halved migrations without a measured gain): this time measured with omn LLC misses and IPC.
**Exit:** migrations within 2–3× of EEVDF and a measured cache or throughput gain (S6, R1, R9).

### Phase 25 — Preferred cores (CPPC ranking)

Zen 2 exposes per-core boost ranking (`/sys/devices/system/cpu/cpu*/acpi_cppc/highest_perf`,
amd-pstate preferred cores). Place latency-class tasks on the highest-ranked idle cores, batch on
the others. Cheap, little explored outside scx_lavd.
**Exit:** median latency under load ≤ EEVDF (our only remaining median deficit) without
throughput loss.

### Phase 26 — Microsecond core reallocation (Shenango, Caladan, Shinjuku, ghOSt)

Datacenter schedulers reallocate cores every 5–10 µs from observed queueing delay. Here: a BPF
timer (as the LAT timer) samples per-DSQ queueing delay and grants/revokes cores between the
latency-critical and batch sets. Most ambitious item; prototype in VMs first.
**Exit:** rpc (R8/R9) p99 and throughput ≥ EEVDF at equal energy.

### Phase 27 — QoS classes (Apple-style user-interactive / utility / background)

Extension of Phases 16–17: roles map to QoS classes, each with its own core set (preferred cores
for interactive, packed CCX for background) and slice policy; frequency hints left to the
governor. Evaluated with phase16 and phase17 campaigns together.
**Exit:** media xruns and frame p99 ≤ P10 + roles, background throughput unchanged, energy per
unit of work lower at low load.

### Part III gates

- **Gate I (after 20):** user reviews the comparison and the ranked mechanisms; Phases 21–27 may
  be reordered from it.
- **Gate J (after 21–27):** default promotion of each winning mechanism (full campaign), then a
  decision on proposing Aegis (or its mechanisms) to `sched-ext/scx`.

## 3d. Part IV — Service-oriented scheduling (added 2026-11-19)

Goal: a scheduling policy aware of workloads (cgroup v2 services) and of their execution
dependencies (client → API → worker → DB), exposed as an opt-in `--server` profile built only
from mechanisms that won measured A/Bs, without any regression of the desktop default. Source:
the user's brief "AEGIS — Server-Aware Scheduling Research"; the user then gave a free hand on
the choices ("je te donne carte blanche sur les choix"). Audit and GO/NO-GO per axis:
`docs/server-00.md`; decision: ADR 0028; detailed phases: `docs/server-roadmap.md`.

| phase | content | gate |
|---|---|---|
| SERVER-00 | audit, sched_ext limits, GO/NO-GO for axes A–E | done (2026-11-19) |
| SERVER-01 | workload identity (cgroup v2), observation mode only | per-group CPU time within 2% of `cpu.stat`, < 100 ns per wakeup, no scheduling effect |
| SERVER-02 | multi-service benchmarks with per-request stage timestamps, open/closed loop; baselines EEVDF, EEVDF + cgroups, `p10` | decides axis B (stages wait in queues? waits-for inferable at ≥ 80% precision?) |
| SERVER-03 | Server minimal (`--cgroup-weight --cgroup-max`) + existing opt-ins on the new scenarios | no new algorithm |
| SERVER-04 | critical-path boost: shadow mode, then bounded and expiring | only if SERVER-02 validates axis B |
| SERVER-05 | multi-tenant isolation: latency inside each tenant's share | must beat EEVDF + cgroups |
| SERVER-06 | `--server` = the fixed set that won | `--no-server` identical to `p10` |
| SERVER-07 | final evaluation, `scx_layered` as a reference if its loading is authorised | done (2026-11-23, `docs/server-07.md`) |

### Part IV gates
- **Gate S0 (after SERVER-00):** validated by the user's free hand (2026-11-19).
- **Gate S1 (after SERVER-02):** GO/NO-GO for SERVER-04 from the two axis-B measurements.
- **Gate S2 (after SERVER-05):** content of `--server`; a mechanism improving only Aegis
  Desktop is not promoted.

## 4. Benchmarks and evaluation contract

Create `benchmarks/results/<UTC timestamp>/` holding:

- `machine.json`: CPU model/topology, RAM, boot/kernel version, relevant kernel config, governor and topology;
- `build.json`: project commit, scx/LLVM/Rust versions and flags;
- `workload.json`: command line, concurrency, input size, duration, repetitions, seeds;
- `metrics.csv` or `.jsonl`: sampled metrics, timestamps, IDs;
- `summary.json`: aggregates, dispersion, reasons for exclusions;
- `notes.md`: test anomalies and interpretation.

Use controlled clock/power configuration when permitted; do not silently change global power settings. Measure the observer effect of profiling.

## 5. Milestone gates

- **Gate A (after 00):** user confirms machine is dedicated/safe, grants permission to load BPF scheduler for controlled tests.
- **Gate B (after 01):** verify fallback, first scheduling event, independent recovery access.
- **Gate C (after 04):** review first benchmark results before adding predictive complexity.
- **Gate D (after 06):** decide whether predictive/ML branch is justified.

## 6. Agent's first assignment (copy into coding agent)

> You're building Aegis, an experimental Linux `sched_ext` CPU scheduler. Read this roadmap completely. Start **only Phase 00**. Inspect the SSH Linux host *read-only* and generate `docs/environment.md`, a non-destructive `scripts/preflight.sh`, a proposed compatible toolchain and `docs/phase-00-plan.md`. Check the current running kernel's `sched_ext` support and give an exact list of missing dependencies; do not guess compatibility. Identify the upstream `scx_simple` and `scx_rustland` revisions suitable for that kernel. Propose an explicit rollback plan. Do not run `sudo`, load a BPF scheduler, install a kernel, reboot, or change host settings without asking. Record checks and outputs. Stop at Gate A and report blockers.

## 7. Further reading (primary sources)

- Linux kernel `sched_ext` documentation: https://docs.kernel.org/scheduler/sched-ext.html
- Linux official sample schedulers: https://github.com/torvalds/linux/tree/master/tools/sched_ext
- `scx` schedulers and tooling: https://github.com/sched-ext/scx
- `scx_rustland` guide: https://sched-ext.com/docs/scheds/rust/scx_rustland
- Build instructions: https://github.com/sched-ext/scx/blob/main/CARGO_BUILD.md

