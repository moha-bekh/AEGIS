# FAIR profile — research brief (parked)

> Received 2026-11-22 from the project owner. **Status: parked** — to start after the current
> literature explorations (`docs/research/`). First step when resumed: FAIR-00 only (literature +
> repository audit, no implementation), then stop for approval.
>
> Already known when parked: SERVER campaigns `20261122T091738Z` / `20261122T093253Z` showed
> that task-level `SCHED_IDLE` does not act across sibling cgroups (the batch group keeps its
> weight); the group-level equivalent is `cpu.idle=1` (`CPUWeight=idle`, config `eevdf-cgidle`).

The brief, as received:

---

**AEGIS — FAIR Profile Research Brief**

Agent mission: Explore, specify and experimentally evaluate an optional `--fair` scheduling
profile for AEGIS. Start with research and baselines only. Do not implement or activate a new
policy until the user approves the design and experiment plan.

## 0. Context
AEGIS is a Linux CPU scheduler written in Rust and eBPF through sched_ext. Its default policy
uses observed task behavior, latency-sensitive wakeup preemption, classification and CPU
placement. The existing project has already studied EEVDF, nice, SCHED_IDLE, cpu.weight,
cpu.max, locality, starvation bounds, latency/throughput trade-offs, and textbook schedulers.

Representative findings from the user's Nov. 18–21 campaigns (verify against current repository
data, which takes precedence):
- Under 48 CPU-bound tasks, wakeup probe p99.9 ~2,646 µs (EEVDF) versus ~15.2 µs (AEGIS), with
  slight median overhead.
- Equal-weight 48-hog Jain fairness index ~0.994 (EEVDF) versus 1.000 (AEGIS) in one homogeneous
  test. This does not establish fairness for heterogeneous or hierarchical workloads.
- AEGIS has historically verified nice behavior and tested cgroup cpu.weight/`cpu.max` as
  options; check current code paths, especially in switch-all mode.
- Prior priority/cgroup experiments can degrade latency or throughput. Retain default
  Desktop/P10 behavior and validated server/gaming/inference findings.
- An EEVDF-like fairness policy is not simply identical time slices: it combines proportional
  service, eligibility/lag, and virtual deadlines. Avoid equating fair with round-robin or
  per-task 1/N in heterogeneous settings.

The goal is not to add `--fair` merely as a marketing flag. First determine which fairness
properties AEGIS already satisfies, which it fails, and whether a new profile gives users a
meaningful, measurable trade-off.

## 1. Central research questions
1. For continuously runnable tasks, does AEGIS deliver the correct long-run CPU shares relative
   to weights (nice, cpu.weight)?
2. Under mixes of CPU-bound, bursty interactive, I/O-bound and wakeup-heavy tasks, how much
   temporary service advantage or debt accumulates? Is service debt eventually repaid?
3. Are there unbounded or pathological starvation cases, especially when short-lived/unknown
   tasks repeatedly arrive or latency tasks continuously wake?
4. How does fairness behave inside and across cgroups, with hierarchy, quotas, affinities, CPU
   hotplug and CPU topology?
5. Can a fair variant retain useful AEGIS latency benefits without making predictable service
   worse than EEVDF?
6. Is a lightweight service-credit / lag accounting layer sufficient, or is an independent
   weighted-virtual-time/eligible-deadline policy needed?
7. Where is the clean implementation boundary: Rust control plane, BPF per-task state, DSQ
   placement/selection, or cgroup API?
8. Would letting Linux's native EEVDF scheduler run instead of an AEGIS `--fair` profile be a
   simpler and better-supported answer for strict fairness requirements?

## 2. Define FAIR before coding
Propose explicit, independently verifiable semantics rather than promising that all tasks
always get identical CPU time.
- Weighted proportional share: for N always-runnable entities competing for a constrained CPU
  set, compare observed service to expected weighted share. Example: four equal-weight tasks on
  one CPU should converge toward ~25% each; unequal weights should not.
- Windowed service deviation: measure excess/deficit at short (e.g., 10 ms), medium (100 ms,
  1 s), and long (10 s+) windows. Specify acceptable lag/service error per configuration
  instead of inventing a universal bound.
- Bounded starvation/progress: characterize maximum runnable wait and worst service deficit
  under adversarial mixes, at p99/p99.9 and maxima. A statistical percentile is not proof of a
  hard starvation bound.
- Hierarchical fairness: distinguish fairness among cgroups from fairness among tasks within a
  cgroup. Confirm actual Linux cgroup semantics on sched_ext and what AEGIS implements.
- Quota semantics: cpu.max is a hard bandwidth cap, not just a weight. Ensure caps are respected
  under preemption, migrations and multi-CPU concurrency.
- Work conservation: idle CPU availability should not be discarded unnecessarily while runnable
  eligible work exists; respect cpusets/affinities and throttling.
- Latency trade-off: quantify losses and gains separately; fairness never implies that all
  workloads have the same deadline or response time.
- Scope of guarantees: distinguish observed statistical fairness from formally established
  bounds. Be explicit about RT/DL tasks, kernel tasks, SMT and sched_ext partial vs switch-all
  modes.

Deliver a Fairness Contract with a scope, formulas, assumptions, tolerances, and what `--fair`
will not guarantee. No generic statement such as "same CPU time for everyone" except for
equal-weight and equally eligible cases.

## 3. Prior work to inspect
### AEGIS internal sources — mandatory
Locate and read the latest versions of:
- docs/synthesis.md, all relevant ADRs and performance results, current policy implementation
  and CLI option plumbing.
- Existing fairness/Jain, nice/`SCHED_IDLE`, cgroups cpu.weight / cpu.max, migration and
  watchdog/starvation tests.
- Phase 20/20b/28/29/30/31b/35, `--server` SERVER-00–06, queue/preemption algorithms and
  pathologic-load fixes.
- The existing scx-textbook implementations, if still in the repository: avoid treating
  simplified textbook implementations as native CFS/EEVDF baselines.
- Any Phase 42 measurements of sched_ext framework overhead.

Never infer current behavior solely from historical reports; check code and latest benchmark
artifacts.

### External research and implementation — mandatory
Read source papers or primary code/documentation (verify exact versions and URLs):
1. Stoica et al. (1996), "A Proportional Share Resource Allocation Algorithm for Real-Time,
   Time-Shared Systems" — foundational EEVDF ideas, eligibility/lag and virtual deadlines.
   DOI: https://doi.org/10.1109/REAL.1996.563725
2. Linux EEVDF documentation: https://docs.kernel.org/scheduler/sched-eevdf.html — modern Linux
   semantics and caveats.
3. Linux sched_ext documentation: https://docs.kernel.org/scheduler/sched-ext.html — APIs,
   fallback, cgroups, capabilities and version-dependent behavior.
4. Shubhang Kaushik (2026), "Restoring Fair Hrtick Re-arming After Same-Task Repicks in the
   Linux EEVDF Scheduler" — arXiv: https://arxiv.org/abs/2611.19893 ; note that its SNT_REPICK
   fix is for the fair scheduling class and must not be assumed directly applicable to a
   sched_ext BPF scheduler.
5. Anna Arpaci-Dusseau, "Benchmarking Linux CGroup and Schedule Idle" — arXiv:
   https://arxiv.org/abs/2611.23655 ; compare fairness/isolation versus LC latency and BE
   throughput. Its CFS/kernel 5.15 results are not EEVDF results; cite accordingly.
6. Linux kernel source for kernel/sched/fair.c, cgroup CPU controller, and relevant sched_ext
   examples. Compare actual semantics with proposed accounting.
7. Existing sched_ext fair/weighted schedulers, including scx_simple weighted vtime and
   applicable cgroup-oriented examples. Inspect source, not names or README claims alone.

Optional: LFOC/LFOC+ if the proposed fairness contract extends beyond CPU time to performance
fairness under LLC contention; do not conflate cache fairness with weighted CPU-share fairness.

For each source: list exact claim, algorithm/invariant, required assumptions, relevant code,
expected benefit, known limitations, and citation. If source code doesn't match paper claims,
document the discrepancy. Cite all borrowed algorithms/designs in ADRs and documentation; honor
licenses.

## 4. Baselines and experimental methodology
Do not code a new scheduling profile before establishing baselines. Reuse existing harness and
independent measurement instrumentation (e.g. Omniscient) when valid. Capture kernel version,
sched_ext version, BIOS frequency state, CPU topology, isolation, load mode, config and git SHA.
Avoid mixing historical 7.2.x benchmarks with 7.3.x campaigns.

Minimum comparisons:
- A. Native Linux EEVDF (untuned).
- B. EEVDF with explicit nice/`SCHED_IDLE`, cpu.weight, and cpu.max as appropriate to the
  scenario; don't compare unlike configurations.
- C. Current AEGIS default, both partial and switch-all where meaningful.
- D. Relevant AEGIS existing cgroup options / `--server` when comparing tenant fairness.
- E. One established fair sched_ext reference if available and comparable.
- F. Candidate FAIR prototypes only after approval.

Include: 3+ rounds, order rotation, cold/warm runs as required, medians and variability (and
intervals when possible), raw traces, and independent validation. Use workload arrival rates,
service times, completion progress and actual CPU service, not just Jain's index.

### Required workload matrix
1. Homogeneous: 2/4/8/24/48 always-runnable hogs, equal weights; single CPU, cpuset, and whole
   machine, where feasible.
2. Weighted: pairs and groups with nice -5/0/5/19, plus equal and unequal cpu.weight; expected
   service ratios explicitly derived from effective kernel weights, not assumed linear in nice.
3. Heterogeneous: interactive periodic sleepers, I/O-heavy, mixed and CPU-bound workers.
   Compare tail latency and long-window service debt.
4. Adversarial: streams of new short-lived tasks; many tasks repeatedly sleeping and waking;
   high-frequency wakeup preemption; workloads designed to monopolize AEGIS latency class.
5. Hierarchy: multiple levels of cgroups, equal and unequal weights, nested tasks, runnable
   groups of unequal size; separately test cpu.max quotas and throttling.
6. Constrained CPUs: affinities, cpusets, SMT siblings and different LLC topology; distinguish
   unavailable CPUs from unfair scheduler service.
7. Regression suite: compile, x264/xz/Blender, hackbench, SQLite, R8/R9 RPC, SERVER V4/V5/M2,
   interactive tail, 0 A.D. replay and any latest Gaming/Inference workloads available.
   Prioritize well-controlled workloads if full application data isn't available.
8. Long run / reliability: watchdog, 10,000-thread scaling, task churn and recovery, within
   safe budget and with user approval.

### Metrics
- Per-task and per-cgroup actual CPU runtime over multiple windows.
- Expected weighted CPU allocation; normalized service error, per-entity lag, max debt and time
  to repay it.
- Jain fairness only after normalization for expected weighted shares, and with raw service
  distributions; a high Jain value across equal tasks alone cannot validate cgroup fairness.
- Runnable latency p50/p95/p99/p99.9/max, starving-time distribution and missed wakeups.
- Throughput and goodput of foreground/background workloads.
- CPU utilization/idle waste, migrations, context switches, BPF callback overhead, memory
  overhead, watchdog ejections.
- Cgroup throttling and enforcement error where applicable.

Pre-register acceptance criteria based on measured baseline noise. Do not select thresholds
post hoc simply to make a change pass.

## 5. Candidate mechanisms — research, not commitments
Rank proposals by complexity, overhead and novelty, then test in increasing order of
invasiveness.
- **FAIR-A — Audit existing service accounting.** Verify that CPU consumption is charged
  accurately when a task is preempted, repicked, migrates, sleeps, wakes, exits and changes
  group/weight. Investigate existing work conservation and starvation guards. This may be
  sufficient: NO NEW PROFILE is a valid result.
- **FAIR-B — Bounded latency credit + service debt.** Allow latency-sensitive wakeup preemption
  but bound its temporary advantage. Track weighted service debt/lag and repay or cap it at a
  scale chosen experimentally; preserve enough responsiveness to make AEGIS worthwhile. Study
  the risks of priority inversion, oscillation, unfair competition and accounting
  amplification.
- **FAIR-C — Weighted virtual service selection.** Compare an independent
  weighted-vtime/eligibility mechanism against FAIR-B, and only consider EEVDF-inspired virtual
  deadlines if a simple mechanism fails. EEVDF source code is a reference, not a specification
  to clone blindly.
- **FAIR-D — Hierarchical and tenant fairness.** If distinct from task-level fairness, evaluate
  a group-service model with clear separation between group share and group-internal policy.
  Test against native EEVDF+cgroups and scx_layered/appropriate baselines, not just AEGIS
  current.
- **FAIR-E — Prefer native EEVDF.** If the profile cannot reproduce EEVDF fairness with
  acceptable cost, recommend/document native EEVDF for fairness-focused deployments instead of
  adding complexity or misleading users. Determine whether the user-facing semantics should be
  `--fair`, `--balanced`, or explicit `--policy fair` only after the contract is clear.

Keep each candidate independently toggleable for ablation; never silently enable all fairness
tweaks at once.

## 6. Implementation constraints (after GO and explicit approval)
- Do not mutate the existing default policy, `--server` or experimental Gaming/Inference flags
  when evaluating FAIR; work on a dedicated branch/worktree.
- No privileged load, switch-all, host kernel modifications, reboot, BIOS changes or unattended
  long tests without the user's explicit approval and safe recovery path.
- Verify kernel and sched_ext API support; do not assume the paper's fair-class hrtick
  implementation maps to the BPF interface.
- Use bounded data structures and low-overhead integer arithmetic for the BPF fast path; handle
  migration and task deletion correctly.
- Respect existing fallback/watchdog logic, affinity, cpusets, nice, SCHED_IDLE, cgroup
  hierarchies/quotas, kernel/RT/DL tasks where applicable.
- Avoid artificially boosting unknown or newly created tasks without a bound; protect against
  adversarial task churn.
- Document priority semantics and fair service accounting; measure cost separately from
  benefits.
- Keep fair mode opt-in until there is a full comparison and regression gate.

## 7. Phased roadmap
- **FAIR-00 — Literature + repository audit (START HERE).** Map existing fairness semantics,
  identify missing guarantees, study papers/kernel code, define workload matrix and initial
  hypotheses. No implementation changes.
- **FAIR-01 — Measurement harness and baseline.** Build or extend per-task/per-cgroup service
  accounting and checks for weights, latency and progress. Validate against independent kernel
  measurements. Run current AEGIS versus EEVDF variants.
- **FAIR-02 — Fairness failure characterization.** Produce reproducible counterexamples or show
  that current AEGIS already meets proposed requirements. Attribute each violation to
  accounting, selection, preemption, cgroup behavior, topology or test limitations.
- **FAIR-03 — Minimal opt-in prototype.** After approval, implement the smallest promising
  mechanism in a separate profile/flag. Define rollback/fallback and targeted tests.
- **FAIR-04 — Weighted/group fairness and adversarial validation.** Measure hierarchical
  weights, quotas, churn, bursty tasks and starvation. Include stress, cgroup concurrency and
  isolated-CPU scenarios.
- **FAIR-05 — Full application regression and Pareto analysis.** Compare fair mode to AEGIS
  default and EEVDF across latency, throughput, application goodput, energy and fairness. Show
  Pareto fronts rather than one blended score alone.
- **FAIR-06 — Decision and documentation.** Publish GO/NO-GO; promote only with user approval,
  clear semantics, instructions, caveats, ADR and raw reproduction materials.

## 8. Deliverables
Suggested paths (adapt to repository conventions):
- docs/fair/FAIR-00-literature.md — annotated bibliography; citations and applicability to
  sched_ext.
- docs/fair/FAIR-00-audit.md — actual existing AEGIS fairness mechanisms and missing support.
- docs/fair/fairness-contract.md — formal/operational definition of fair mode.
- docs/fair/benchmark-plan.md — workload matrix, baselines, statistical methodology, controls.
- docs/fair/hypotheses.md — testable hypotheses, null expectations, GO/NO-GO thresholds.
- docs/fair/decision.md — recommend FAIR-A/B/C/D/E, expected trade-offs, risks and effort.
- Later only: raw benchmark results, ablations, implementation ADR, comparative plots.

## 9. Required response format for FAIR-00
1. Summary verdict: Is FAIR worth exploring? What is the most important uncertainty?
2. Existing behavior: What AEGIS currently guarantees vs what was only measured in narrow tests.
3. Formal fairness contract: target shares, lags, windows, group hierarchy, starvation and
   failure modes.
4. Literature comparison: EEVDF (original + Linux), fair hrtick paper, cgroups/SCHED_IDLE
   benchmark, sched_ext examples.
5. Ranked hypotheses: top 3–5, cheapest falsifying experiment, cost/risks, expected metrics.
6. Baseline matrix: EEVDF, configured EEVDF, current AEGIS, existing references.
7. GO/NO-GO gate: what result warrants a new `--fair` profile instead of documenting native
   EEVDF.
8. Questions requiring user approval before any implementation or privileged benchmark.

Stop after FAIR-00 and ask for approval before implementation. A negative recommendation is a
valid, useful research result.
