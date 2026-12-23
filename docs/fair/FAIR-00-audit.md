# FAIR-00 — Repository audit: what Aegis guarantees about CPU fairness

> 2026-11-22. Source: code at the working tree of 2026-11-22 (`scheduler/bpf/aegis.bpf.c`,
> `scheduler/userspace/src/`), latest measurements. Companion: `FAIR-00-literature.md`
> (sources), `fairness-contract.md`, `benchmark-plan.md`. No code change in FAIR-00.

## 1. Service accounting (code)
| property | how Aegis does it | where | verified by |
|---|---|---|---|
| CPU charged = CPU used | `charge_used()`: delta of `p->se.sum_exec_runtime` since the run started, at every stop and re-grant; a mismatch charges 0 and is counted (`acct_mismatch`) | `charge_used` | Phase 31 (re-grant fix), counters in every stats file |
| weight | vtime += used × 100 / `p->scx.weight` (scx_simple's formula); optional ×cgroup factor (`--cgroup-weight`) | `charge_used`, `cg_scale` | Phase 20b nice tests |
| weight precision | `p->scx.weight` is the fair weight / 1024 × 100, rounded: nice 19 = 1 (target 0.99% vs nice 0 instead of 1.44%), `SCHED_IDLE` = 1 too | kernel `ext.c` | literature §3 (inference) |
| clock | `vtime_now` = max vtime of tasks starting a fresh run (not a weighted average); resumes do not advance it (`--vclock-fresh`, Phase 30) | `aegis_running` | Phase 30 C1d |
| sleep credit | a waking task's vtime is clamped to `vtime_now − one slice` (same bound for every weight); light sleepers (CPU share ≤ 30‰) go to the queue head | `enqueue_adaptive` | Phase 09/10 |
| expired task keeps CPU when behind the head | `--fair-keep` (ADR 0018, default) | `aegis_dispatch` | Phase 20b: nice 0 vs 5 = 75.1% (exp. 75.3) |
| locality preference | `dispatch_locality`: picks a task that last ran here only within one slice of the head vtime | `dispatch_locality` | Phase 31 (C1d) |
| migration / new task | a task keeps its `dsq_vtime` across DSQs (one global clock); a task entering sched_ext starts at `vtime_now` (no inherited debt or credit: a fork stream gets fresh tasks at the clock) | `aegis_enable` | not measured separately |

## 2. Deliberate departures from proportional share (code)
Aegis is a two-class scheduler; these break weighted fairness on purpose, each with a bound:
- **LAT before BATCH.** Latency-class tasks (classifier: short bursts, frequent sleeps) are
  dispatched first and preempt BATCH tasks on wakeup. Bound: after `lat_burst` = 4 consecutive LAT
  dispatches while BATCH waits, one BATCH pick (`starve_pick`). This is a count bound, not a time bound;
  with 3 ms LAT slices, BATCH gets at least 1 dispatch in 5. **Not proven as a CPU-share bound.**
- **CoDel demotion.** While the LAT queue has a standing backlog, LAT tasks using more than
  `codel_ecpu_pm` = 50‰ of their time on CPU queue in BATCH (Phase 23). This limits the "monopolise
  the latency class" attack; it has not been measured adversarially.
- **Class slices.** LAT 3 ms, BATCH 20 ms. EEVDF: base slice 0.70 ms; lag is bounded by about one slice, so
  Aegis's short-window service error is expected to be larger in BATCH.
- **Victim kept local** (`--victim-local`): a preempted BATCH task restarts on its CPU with a fresh slice only
  within one slice of the BATCH head (Phase 31 bound).
- **Batch-lag preemption** (ADR 0032): a lagging fan-out cpu_bound waker may preempt.
- **`--cp-loan` (new, opt-in, 2026-11-22).** A BATCH task that woke a latency task within the last 1 s
  re-enters BATCH at the head with a 1 ms slice, and preempts a CPU-bound task at most once per
  20 ms. Its weighted share is unbounded in theory. **To be measured in FAIR-01** (aegis-x).

## 3. Starvation and liveness
- sched_ext watchdog: `timeout_ms` = 5,000 ms (kernel maximum 30 s): ejection, not fairness.
- `--progress-guard` (Phase 18) catches livelocks the watchdog misses; `--victim-drain` bounds the
  local-DSQ starvation of shared queues (Phase 18).
- In partial mode, any runnable fair-class task goes before every SCHED_EXT task. The kernel's ext
  deadline server reserves about 50 ms per 1 s per CPU (literature §3, inference). So any fairness claim holds
  only **among SCHED_EXT tasks**.

## 4. Cgroups (code + measurements)
| knob | Aegis default | option | measured |
|---|---|---|---|
| `cpu.weight` | ignored | `--cgroup-weight` (Phase 28): vtime charge × group factor, shared among the group's runnable tasks | 100 vs 1000: 9.0% (exp. 9.1) with the option, 50% without (Phase 20b/28) |
| `cpu.max` | ignored | `--cgroup-max`: per-group bandwidth, tasks over quota parked in `THROTTLE_DSQ` | 20% → met with the option (Phase 28) |
| `cpu.idle` | ignored | none | — |
| hierarchy | flat (the task's own `task_group` only) | — | not tested |
- Not default (Phase 29): the per-group accounting costs ~0.9 µs on the probe median, and the probe under
  hackbench collapses (960 tasks in one group, p99 1.4 → 12 ms).
- `--cgroup-share` (SERVER-05) was refuted.

## 5. What has been measured, and what has not
| claim | evidence | scope |
|---|---|---|
| equal hogs share equally | Jain at 2N hogs 1.00 vs EEVDF 0.988 (phase06 S1) | whole run, equal weights, work counted as bogo ops |
| nice ratios | 0 vs 5: 75.1%, 0 vs 19: 98.9%, 0/0/10: 5.4% (exp. 75.3 / 98.6 / 5.1) | one CPU, pinned, 10 s windows |
| nice, unpinned | 24 nice 0 + 24 nice 19: 93.3% (exp. 98.6, EEVDF 95.5) | whole machine |
| `SCHED_IDLE` | 5% in partial mode, because the task stays in the fair class | partial-mode artefact |
| cgroups | weight and quota with the options; nothing by default | one level only |
| short-window lag, service debt, repayment | **never measured** | — |
| adversarial monopoly of the LAT class | **never measured** (CoDel designed against it) | — |
| hierarchy, nested groups of unequal size | **never measured** | — |
| switch-all fairness | C1d switch-all residual noted (Phase 31) | partial |

## 6. Gaps found by the audit
1. No per-window service or lag measurement exists: every fairness figure is a whole-run share.
2. The LAT starvation bound is in dispatches, not time or CPU share.
3. Cgroup fairness is off by default and one level deep.
4. nice 19 and `SCHED_IDLE` are quantised to weight 1 by sched_ext itself.
5. `--cp-loan` adds a new, unbounded-in-theory advantage that needs a fairness measurement before
   any promotion.
