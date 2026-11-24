# Paper v1 — outline

> Working title: *AEGIS: An Empirical Study of Adaptive, Workload-Aware CPU Scheduling on Linux*.
> Every number below is a placeholder until the `paper-v1` campaigns (R2/R3) replace it; the
> source column says where today's value comes from. Readiness: [`v1-readiness.md`](v1-readiness.md).

## Abstract (≈150 words)
Problem (fair scheduling cannot tell interactive work from computation; manual tuning is rare),
approach (a sched_ext scheduler that classifies every task online from eBPF counters and maps
classes to slices, preemption and placement), evaluation (one 24-thread machine plus N more,
micro-benchmarks, real applications, server, inference, games, streaming; against EEVDF, tuned
EEVDF, 7 published sched_ext schedulers and 9 textbook policies), headline results (interactive
p99 ÷100 during a kernel build, ranking 1st/9, costs −3 to −4% client/server throughput), and the
limits.

## 1. Introduction
- The gap: EEVDF's fairness vs perceived latency; `nice`/cgroups/`SCHED_IDLE` exist but nobody
  sets them (TUNE-01: tuning recovers most of the gain only in simple mixes).
- sched_ext (6.12) makes policy experiments cheap and safe (watchdog fallback).
- Contributions: (1) an online integer classifier in eBPF (93–99% vs ground truth), (2) a policy
  that maps 4 classes + gates to slices, preemption, victim choice, placement, (3) a 40-phase
  empirical study with negative results kept, (4) an honest cost accounting (what sched_ext costs
  vs what the policy costs), (5) artefact.

## 2. Background and motivation
- EEVDF in 7.x (lag, eligibility, slices, `PLACE_LAG`, delayed dequeue), CFS history.
- sched_ext: DSQs, ops, partial vs switch-all, watchdog.
- Motivating measurement: probe + 2N hogs, EEVDF p99.9 ≈ 2–3 ms (Phase 06).

## 3. Design
- 3.1 Observation: per-task counters (bursts, wakeups, S/D blocking), 500 ms windows, EWMAs.
  Source: `docs/design.md`, Phase 02–05.
- 3.2 Classification: interactive, sleepy_io, mixed, cpu_bound, unknown; hysteresis; accuracy
  (R9). Source: `phase-03-eval.md` (95.0% after warm-up, steady workloads 100%), Phase 05.
- 3.3 Policy p10: latency DSQ and short slice, wakeup preemption of cpu_bound, victim choice,
  250 µs latency timer, sync-wakeup learning, kthread boost, batch lag. ADR 0015–0036.
- 3.4 Gates against misclassification at scale: churn gate (ADR 0035), gated latency cap
  (ADR 0036), automatic massive background (ADR 0022), exact nice (FAIR).
- 3.5 Safety: progress guard, victim requeue (Phase 18 watchdog stall), partial mode.

## 4. Methodology
- Host, kernel, HZ, governor; rotated rounds, medians, noise band; bootstrap CIs (R2).
- Partial vs switch-all; why partial for the main campaigns (remote host), switch-all for the
  ranking.
- Workloads: S1–S6 synthetic, R1–R9 applications, SERVER V1–M2, INF, GAMING, STREAM.
- Baselines: EEVDF, tuned EEVDF (nice 19, batch, `eevdf-tune`, idle cgroup), 7 scx schedulers
  (defaults + best documented mode, R4), 9 textbook policies (Phase 35), CFS (VM).
- Independent measurement: omniscient (tracepoints, PMU).
- Threats to validity (R12).

## 5. Evaluation
| § | question | figures/tables | source today |
|---|---|---|---|
| 5.1 | latency under saturation | probe p50/p99/p99.9 vs hogs; interactive p99 | 20261123T102115Z-phase06 |
| 5.2 | real applications | compile ÷106, SQLite, desktop, hackbench, x264/xz/Blender throughput | 20261123T103452Z-phase09 |
| 5.3 | the ranking | heatmap, score (Aegis 2.23, flash 1.08, EEVDF 1) | 20261123T113831Z-phase06, 121910Z-phase09 |
| 5.4 | server | service chain under contention, tenants, SERVER-07 | docs/server-07.md |
| 5.5 | inference | vLLM TTFT/TPOT beside hogs and a build | docs/inference/ |
| 5.6 | games and streaming | 0 A.D., Cyberpunk 2077, Witcher 3 (Deck), STREAM-00 | gaming-03.md, gaming-cp2077.md, steam-deck.md |
| 5.7 | other machines | R1 table | R1 |
| 5.8 | sensitivity and ablation | R5 table; per-ADR ablations | R5, phase docs |
| 5.9 | fairness and conformance | nice, cgroups, SCHED_IDLE | docs/fair/ |
| 5.10 | overhead | BPF time per op, median cost, idle power (R10) | phase-41.md, phase-29.md, ADR 0027 |

## 6. Where the costs come from
- sched_ext mechanism vs policy: scx_null/nullsel controls (Phase 42), the in-kernel port
  (Phase 28 → KERN-01 as a preview of paper 2): client/server −4% via sched_ext, −1% in-kernel.

## 7. Limitations (R11)
Client/server −3 to −4%, lock-holder inversion (SERVER-02 L1), light-server energy, VM
ping-pong, partial mode semantics, one main machine (mitigated by R1).

## 8. Negative results
Each abandoned lead with its measurement (site "abandoned leads": yield livelock, hackbench
leads, cache spread, cp-loan...): useful to others and a mark of method.

## 9. Related work (R7)
## 10. Conclusion and paper 2 (in-kernel, `linux-aegis`, profiles as code)

## Artefact (R8)
Tag `paper-v1`, `docs/reproduce.md`, raw campaigns archive (Zenodo DOI), site.
