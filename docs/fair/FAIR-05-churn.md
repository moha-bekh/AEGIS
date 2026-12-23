# FAIR-05 — Duty cycles, affinity mixes and task churn; `--unknown-churn-pm` (FAIR-E, default since ADR 0035)

> 2026-11-22/23. User request: "ok go tous faire, et je te laisse choisir ce qui est le plus pertinent".
> Closes the "not covered yet" list of `FAIR-01-baseline.md` §4: other duty cycles, affinity
> mixes, task churn. Switch-all and the application suite remain out of scope here.

## New scenarios (benchmarks/fair/fair01.py)
| id | entities | expected per task |
|---|---|---|
| F4b | 24 hogs + 24 `stress-ng --cpu-load 50` | 50 / 50% |
| F4c | 24 hogs + 24 `--cpu-load 95` | 50 / 50% |
| F6 | 12 hogs pinned to CPUs 0-3 + 24 unpinned hogs | 33.3 / 83.3% (max-min fair with nested CPU sets) |
| F7 | 24 hogs + 24 slots restarting a 50 ms busy task as soon as the previous exits | hogs 50% |

- Kind `loadNN` generalises `load90`, and the report uses NN% as the demand.
- In F7, the launched pid is the restart loop, so churn tasks are not measured. Only the hogs
  are: their share, Jain index, window errors and lag.
- The report's expectation handles F6 by capping the pinned tasks at their CPU set and sharing
  the rest. If the sets do not bind, it falls back to one machine-wide water-filling.

## Baseline (`20261122T233347Z-fair01`, 3 rounds of 10 s, partial mode)
| scenario | metric | EEVDF | Aegis | Aegis `--lat-cpu-cap 800` |
|---|---|---|---|---|
| F4b (50%) | share error | 19.7% | **3.1%** | 2.7% |
| F4c (95%) | share error / Jain | 7.9% / 0.994 | **50.9% / 0.646** | 16.6% / 0.971 |
| F6 affinity | share error / max lag | 2.9% / 1,746 ms | **1.0% / 784 ms** | 1.0% / 626 ms |
| F6 affinity | 100 ms window error p99 | 54% | 145% | 151% |
| F7 churn | hogs' share error / work | 4.6% / 105% | **90.9% / 9.1%** | 91.1% / 8.9% |

- **F4b, F6:** Aegis is fairer than EEVDF. The shared vtime queue keeps long-run shares, and
  pinned tasks get their CPU set. Short windows are lumpier (20 ms slices against EEVDF's
  0.7 ms base slice), as in F1a.
- **F4c:** the FAIR-02 monopoly at a higher duty cycle. Tasks running 95% of the time with short
  sleeps still classify as latency. `--lat-cpu-cap 800` brings the error from 51% to 17%; EEVDF
  is at 8%.
- **F7: a starvation-grade failure of the default.** The 24 long-running hogs get 9% of their
  share, about 4.5% of a CPU each, and their max lag reaches 4.6 s. EEVDF gives them their half.
  - Cause: the classifier needs three 100 ms windows before it knows a task. Until then the task
    is `unknown`, queues in LAT ahead of every BATCH task, and preempts like a latency task
    (`--preempt-unknown`, default under p10, ADR 0026).
  - A task that lives 50 ms never leaves `unknown`, so a stream of them takes the machine. This is
    the fairness side of the INF-03 compile trap (`make -j48` beside an inference engine).
  - `--lat-cpu-cap` does not apply: it caps latency classes, not `unknown`.

## Mechanism: `--unknown-churn-pm PM` (FAIR-E)
INF-03 rule version 2 (`--unknown-batch-us`): an `unknown` task whose open burst (CPU since it
last blocked) reaches 5 ms queues in BATCH as MIXED. It neither preempts nor jumps the queue.
That rule cost Q10 (+25%) and Q4 (hackbench probe p99 ×9) when always on (`inf-03.md`).
`--unknown-churn-pm` gates it at the machine level, as INF-03 version 3 proposed:
- `ops.stopping` adds each run of an `unknown` task to a global counter.
- Every 500 ms the window rolls (cmpxchg on the window start, by any CPU's `stopping()`).
- The rule is on while unknown tasks used more than PM‰ of the machine in each of the last two
  windows.

The INF-03 calibration gives the threshold PM = 150:
| workload | unknown use |
|---|---|
| `make -j48` | 327‰, sustained |
| hackbench | 29‰ |
| 24 starting hogs | above PM for one window only |

`--unknown-batch-us` keeps its meaning (the burst threshold, 5 ms when unset); counter
`unk_hot_win` counts the windows with the rule on.

## Measurements
| run | what | result |
|---|---|---|
| Gate A `20261122T234850Z` | `--unknown-churn-pm 150`, 48 hogs | 0 failures |
| `20261122T234930Z-fair01` | F7, F1b, 2 rounds, aegis vs `--unknown-churn-pm 150` | **F7 hogs' share error 91.4 → 9.5%**, work 8.6 → 110%, max lag 4.6 s → 0.73 s, 1 s window error p99 95 → 29%; rule on 25 windows per round, 6,500 tasks sent to BATCH. F1b unchanged (0.90 / 0.92%) |

| `20261123T000954Z-fair01` | full matrix (15 scenarios), 2 rounds, aegis vs `--unknown-churn-pm 150` | F7 92.4 → 9.6%; F1–F6 within the known spreads (F4 65 / 63%, F4c 72 / 53%, F6 0.97 / 0.92%). Only F2d moved: 24 → 42%. F2d is bimodal at ~23 / ~42% under any option (baseline `20261122T131330Z`: `--cgroup-*` round at 42.6%, `--cp-loan` at 42.5%), so the move is the nice-19 quantisation, not this rule. The rule was on 23–26 windows per round, at scenario starts (72 new hogs) and in F7 |
| `20261122T235141Z-quick` | all Q rows, 2 rounds, first build (global atomic counter) | Q3 build probe p99.9 −23% **better**, Q8 turns > 50 ms 45 → 34; Q4 hackbench probe p99 +806% (rounds +1611%, +1%), Q10 API p99 +28% (+37%, +18%); everything else ≈ |
| `20261122T235952Z-quick`, `20261123T000225Z-quick` | Q4, Q10 alone, 3 rounds | Q4 p99 +964% (3/3) **with the rule never on** (`unk_hot_win` 0, `unknown_batch` 0); Q10 +4% (+28%, −23%, +4%) and +4% (+4%, −40%, +33%): noise |
| `20261123T000543Z-quick` | Q4, per-CPU counters | +43% (+1689%, +4%, +43%); **default A also has a 359 µs round** |
| `20261123T000743Z-quick` | Q4 A/A control: B1 = `--profile p10` (the default), B2 = `--unknown-churn-pm 1000` (accounting, rule impossible) | B1 has a 294 µs round (+1322%); B2 clean 3/3 (20.6 / 22.8 / 20.8 µs) |

The Q4 probe p99 is bimodal: about 20 µs or 200–360 µs, under every configuration, the A/A
control included. Across older campaigns, the default's own Q4 p99 is 20 or 122 µs from one run
to the next (`20261122T125240Z` … `180519Z`). On Q4, `--unknown-churn-pm 150` behaves exactly
like `1000`: no window crossed the gate, so the rule did nothing. Its high rounds are not
attributable to it. The first build's global atomic counter was replaced by per-CPU counters
anyway, since they are cheaper.

## Decision
- `--unknown-churn-pm 150` is the FAIR-E option. It removes a starvation of long-running tasks
  by a stream of new ones: F7 drops from 91% to 9.5%. On the quick screen it touches nothing
  attributable, and it helps the build probe and the game replay.
- **Promoted to default on 2026-11-23 (ADR 0035)** after the full ladder:
  - phase06 `20261123T002640Z`, phase09 R1–R9 `003546Z`, SERVER-02 `005451Z` and gaming03
    `010341Z` all came out within noise.
  - The rule was on for 0–5 windows per round. The gaming03 1% low dip did not reproduce
    (`015208Z`).
  - Gate A passed at 0, 12 and 48 hogs.
  - `--unknown-churn-pm 0` turns the rule off.
