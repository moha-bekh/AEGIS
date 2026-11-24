# Phase 14 — Online auto-tuning (closed loop in user space)

> 2026-11-14. Branch `p14-autotune`. Prerequisite: live-tunable settings (Phase 11, ADR 0014).
> Status: implemented, tested; VM validation (arch-c8, 3 rounds): no gain, within the noise of
> P10;
> **host campaign run** afterwards by the main agent (`20261115T063618Z-phase14`, see below).

## Hypothesis and exit criterion (roadmap §3b)
Fixed settings (LAT timer period, light-sleeper threshold, LAT burst, slices) are not optimal for
all workloads; a slow user-space controller can adjust them per workload. Criterion: on a
sequence of changing workloads, the auto-tuned scheduler matches or beats the best fixed
configuration chosen a posteriori, **with no cost added to the hot path** — or the proof that it
does not.

## Design

### Where the controller runs
In the loader process (`loader::run`), in the loop that already reads the counters at each
statistics interval (1 s by default). No thread, no additional BPF program.
At each interval: counter deltas → `Signals` → `objective()` → possible decision → write of the
`.data` section (the same `write_tunables` as `aegis-sched tune`).
The module `scheduler/userspace/src/autotune.rs` is pure and deterministic (seeded PRNG); the
loader does all I/O (freeze switch, log, BPF write).

Option: `aegis-sched start --autotune off|observe|hill|bandit|ctx` (default `off`),
`--autotune-window N` (intervals per evaluation window, [2, 60], default 4),
`--autotune-seed S` (default 1), `--autotune-slow-us U` ("slow wakeup" threshold, [50, 20000],
default 500). Refused with `--policy simple` (and therefore without the classifier).

### Signals (no new work on the hot path by default)
Existing counters, as deltas per interval: `starve_pick`, `dispatch_hit`, `preempt_wake`,
`lat_timer_kick`, `tick_bound`, `running`, `run_ns`.

A per-class census does not exist in the counters (the class lives in per-task storage) and
latency was only measured in traces. Five counters were therefore added (`intf.h`, at the end of
the enumeration), **active only with `--autotune`** (rodata flag `autotune_signals`: when
disabled, the verifier eliminates the code and the hot path is unchanged):

| counter | where | cost when active |
|---|---|---|
| `at_wake_n`, `at_wake_ns`, `at_wake_slow` | `running()`, before `tw_on_switch_in()`, from the classifier timestamps (`t_runnable`, `runnable_is_wake`) for latency-class tasks | 1 task-storage read + 2–3 `cnt_add` per LAT wakeup |
| `at_migrate` | same place (`last_cpu`) | 1 `cnt_add` per migration |
| `at_run_batch_ns` | `charge_used()` (which now returns the charged time), class read from `cpu_ctx` | 1 `cpu_ctx` read + 1 `cnt_add` per charge of a cpu_bound task |

`struct cpu_ctx` unchanged (64 bytes, `_Static_assert`). BPF diff: +45 lines, self-contained.
New exact invariant: `at_wake_slow <= at_wake_n`.
Cost measured in VM: +65 ns per `running()` (see Results); to be confirmed on the host:
`phase14.sh --bpf-stats` compares `aegis_running`/`aegis_stopping` of `p10` (signals off) and
`p14obs` (signals on).

Derived signals (`Signals::from_delta`, normalized per CPU and per second): number of LAT
wakeups, mean wait (µs), fraction of slow wakeups (> threshold), cpu_bound CPU share
(`at_run_batch_ns / (CPU × interval)`), total utilization, `starve_pick / dispatch_hit`,
migrations per switch-in, forced preemptions per CPU·s, LAT wakeups per CPU·s.

### Objective (pure function, `autotune::objective`, tested)
Larger = better. Each term is bounded to [0, 1] before weighting.

    J = 0.5 × cpu_bound_share
      − 1.0 × slow_LAT_wakeup_fraction
      − 0.25 × min(mean_LAT_wait / threshold, 4) / 4
      − 0.25 × starve_pick / dispatch_hit
      − 0.1  × migrations / switch_ins
      − 0.05 × min(forced_preemptions per CPU·s / 1000, 1)

- Latency terms ignored (0) if fewer than 50 LAT wakeups in the interval (noise).
- The weights are published in `stats.json` and in the header of `autotune.jsonl`
  (`params.weights`).
- The interactive tail deliberately dominates: one point of slow fraction (0.01) is worth as much
  as 2 points of cpu_bound CPU share.
- Known limit: `cpu_bound_share` depends mostly on the workload's demand; it is only comparable
  between windows of the same workload, hence the workload signature below.

### Workload signature (context)
3 classes of LAT wakeup rate per CPU·s (< 50, < 500, ≥ 500) × 3 classes of cpu_bound share
(< 0.25, < 0.75, ≥ 0.75) = 9 contexts. A signature change is retained only after
`ctx_confirm` = 2 consecutive intervals (unconfirmed intervals are discarded); it interrupts the
ongoing evaluation (a comparison between two workloads is meaningless).

### Policies
- **`observe`**: computes signals and objective, logs one line per window, never changes
  anything. Used to measure the cost of the signals and to choose the best fixed configuration.
- **`hill`** (bounded hill climbing): knobs `lat_timer_us` {100, 250, 500, 1000, 2000},
  `clamp_head_pm` {0, 15, 30, 60}, `lat_burst` {2, 4, 8, 16}; `slice_batch_us`
  {5000, 10000, 20000, 40000} and `slice_lat_us` {1000, 3000, 6000} only if class slices are
  active (not in the P10 profile, where they are inert). Cycle: reference window (N intervals) on
  the accepted configuration → a single knob moves by **one grid step** → 1 stabilization
  interval discarded → trial window. Accepted if
  `J_trial > J_ref + max(0.005, sem_ref + sem_trial)` (then same knob, same direction: momentum),
  otherwise return to the accepted configuration, direction reversed for this knob, next knob,
  new reference.
- **`bandit`** (epsilon-greedy, ε = 0.15) over 6 arms: the starting configuration (P10:
  250 µs / 30 ‰) then `lat_timer` {250, 500, 1000} µs × `clamp_head` {0, 30} ‰. Each untried arm
  is tried first, in order; then exploitation of the best or random exploration (seeded
  SplitMix64). Reward = mean of J over the window, exponential moving average (α = 0.3) to track
  a non-stationary workload. On a confirmed signature change, the simple bandit **forgets** its
  table (rewards are only comparable within the same workload: the VM pilot showed it
  "exploiting" during the RPC phase an arm scored during S2, where the objective is structurally
  higher).
- **`ctx`**: the same bandit with one table per workload signature (contextual), kept when the
  workload comes back.

### Safeguards
- Bounded steps: one grid step (hill) or a predefined arm (bandit); all grid values pass
  `Tunables::validate` (test); the loader revalidates each proposal with the same rules as a
  manual `tune` before writing `.data` (defense in depth).
- Rollback on regression: during a trial/arm, if an interval's slow-wakeup fraction exceeds that
  of the reference (reference window, or best arm) by more than 0.15, immediate return without
  waiting for the end of the window.
- Freeze: file `<run-dir>/autotune.freeze`, created by `aegis-sched tune --freeze`, removed by
  `--unfreeze`. Frozen: the ongoing trial returns to the last accepted configuration, then no
  more changes. An applied manual `tune` always wins: the controller adopts it as the accepted
  configuration and the loader creates the freeze file. A freeze file left over from a previous
  run is removed at startup (logged).
- Log: each event (`try`, `accept`, `revert`, `pull`, `freeze`, `unfreeze`, `context`, `window`,
  `adopt`) is written to stdout (`aegis: autotune …`) and appended to `<run-dir>/autotune.jsonl`
  (`aegis.autotune/v1`: header with parameters, grids, arms; then `t_s`, `unix`,
  `event{kind, old, new, reason, objective, context}`, `signals`).
- `stats.json`: field `autotune` (policy, state, freeze, context, last objective, reference
  objective, accepted and current configuration, changes, rollbacks, windows, arms).

## Tests
- Unit (`autotune::tests`, `config::tests::autotune_validation`): objective (exact value,
  monotonicity, insufficient samples, bounds), signals from counters (and zero interval), bounded
  and valid steps (grid edge, off-grid value), hill climbing (acceptance + momentum, rollback,
  noise under the margin refused, immediate return on regression), freeze (return to accepted,
  hold, unfreeze), context change (trial cancelled), deterministic PRNG, arm selection (init,
  ε = 0, ε = 1, identical sequences with equal seed), bandit (all arms tried then the best pulled
  the most), context (one table per signature), the simple bandit forgets its table on signature
  change, `observe` changes nothing, adoption of a manual setting, slice knobs only with class
  slices.
- CLI (`tests/run.sh`, `tests/refusals.sh`): `--autotune off|observe|hill|bandit|ctx` accepted in
  `--dry-run`; refused: unknown policy, with `--policy simple` (with or without classifier),
  window 1 or 61, threshold 49 µs, `tune --freeze --unfreeze`, `tune --freeze` without a
  directory.

## Results

### Tests
`make test` in the worktree: 41 ok, 3 failures `gate-a dry-run*` due only to the absence of
`third_party/` in the worktree (bpftool lookup); rerun with a temporary link to `third_party`
(removed afterwards): all 3 pass. `aegis-sched` unit tests: all green (19 `autotune` tests),
`cargo fmt --check` and `clippy -D warnings` clean.
Smoke test of `phase14.sh` under EEVDF only (`--reps 1 --phase-s 6 --scheds eevdf`,
`benchmarks/results/20261114T222634Z-phase14/`): the 4 phases run, `runs.jsonl` and `report.md`
produced.

### VM (distroproof, arch-c8: 8 vCPUs, kernel 7.2.11-arch1-1, partial mode)
Sequence S2 → PP (pingpong 2N threads) → RPC → OV (2N hogs), 30 s per phase, one instance per
configuration, 3 interleaved rounds, 3-interval window.
`vm/results/20261114T224438Z-autotune-c8/` (binaries: commit 531fc80 + `worktree.diff`, which
contains the "bandit forgets" fix).
**Noise: host load 175 at start (other jobs), 8 at the end** — the gaps of a few % below are
within VM noise.

| median [min..max] | p10 | p10t1000 | p10c0 | p14hill | p14bandit | p14ctx | eevdf |
|---|---|---|---|---|---|---|---|
| S2 interactive p99 (µs) | 14 [13..14] | 14 [13..15] | 14 [14..16] | 16 [15..17] | 16 [15..17] | 15 [14..17] | 1,626 |
| S2 probe p99.9 (µs) | 16 | 14 | 14 | 17 | 15 | 16 | 618 |
| S2 hogs (bogo/s) | 27,066 | 27,099 | 27,104 | 27,058 | 27,055 | 27,090 | 27,088 |
| PP round trips/s | 424,239 | 426,783 | 422,723 | 422,697 | 424,685 | 424,174 | 2,423,272 |
| RPC req/s | 142,013 | 141,859 | 141,752 | 141,603 | 141,970 | 142,166 | 151,828 |
| RPC p99 (µs) | 486 | 520 | 515 | 529 | 514 | 495 | 1,379 |
| OV probe p99.9 (µs) | 11 | 12 | 12 | 12 | 12 | 12 | 1,625 |

- 21/21 instances stopped cleanly (`SCX_EXIT_UNREG*`), no ejection, no exact invariant violated;
  the BPF object with signals passes the verifier.
- **The three fixed configurations are indistinguishable from each other, and so are the three
  controllers** (within ±5%, within noise); the controllers are at most slightly worse on S2
  interactive p99 (15–16 versus 14 µs: exploration + signal cost, not significant here). On these
  workloads, at 8 vCPUs, the objective landscape is **flat**: windows of the same context differ
  by ≤ 0.003 between arms (slow-wakeup fraction 0 to 0.5% at the 500 µs threshold); hill cancels
  each trial (3 rollbacks per phase), the bandit changes arms 6 to 9 times per 30 s phase with no
  measurable gain. In PP, the objective (−0.087) consists only of the migrations term (86% of
  switch-ins), which no setting changes.
- Pilot (`20261114T222802Z-autotune-pilot`, 12 s phases): revealed the simple bandit's defect
  (rewards mixed across workloads), fixed before the campaign.

### Hot-path cost (VM, bpf_stats, `20261114T232743Z-autotune-c8-cost`)
p10 (signals off) versus p14obs (signals on, no setting change), 3 rounds, 20 s phases:

| ns per call, median [min..max] | p10 | p14obs |
|---|---|---|
| `aegis_running` | 273 [269..273] | 338 [336..344] |
| `aegis_stopping` | 210 [207..211] | 201 [201..203] |
| `aegis_enqueue` | 375 | 381 |
| `aegis_dispatch` | 2,033 | 2,017 |

**Signal cost: +65 ns per `running()`** (task-storage read + counters), nothing measurable
elsewhere (`at_charge` in `stopping` is below noise). Without `--autotune`, the code is
eliminated by the verifier (rodata flag). To be compared again on the host (`--bpf-stats`).

### Provisional verdict
Complete and safe mechanism (freeze, rollback, validation, log), zero cost by default and
~65 ns per context switch when enabled. **In VM, no gain: nothing to tune**, P10 is already on a
plateau for these workloads; the controller stays within the noise of the best fixed
configuration (it does not strictly match it on S2 p99, without statistical significance). The
exit criterion must be decided on the host (24 threads, HZ, real workloads where `lat_timer`
250/1000 µs has already shown effects, Phase 10). If the host confirms the plateau, the conclusion
is "auto-tuning brings nothing above P10": do not promote it, keep `observe` as an instrument.

### Host (`20261115T063618Z-phase14`, commit 18b70d8, 3 rounds, 45 s phases)
Configurations: eevdf, p10, p10c0 (clamp 0), p10t1000 (lat-timer 1000 µs), p14obs, p14hill,
p14bandit, p14ctx (subset of the planned list, 45 s phases instead of 60 s to fit in ~1 h). Gate
A beforehand: `--autotune hill` and `bandit`, 0 and 48 hogs, 0 failures. **No ejection**
(21 Aegis instances, all `SCX_EXIT_UNREG`).

| metric | p10 | best fixed | p14hill | p14bandit | p14ctx |
|---|---|---|---|---|---|
| S2 probe p99.9 (µs) | 12.2 | p10t1000 10.3 | 10.5 ≈ | 10.8 ≈ | 11.2 ≈ |
| HB probe p99 (µs) | 2,222 | p10 2,222 | 2,228 ≈ | 4,508 **worse (+103%)** | 3,930 **worse (+77%)** |
| HB probe p99.9 (µs) | 12,743 | p10 | 12,857 ≈ | 14,801 worse (+16%) | 14,469 worse (+14%) |
| HB duration (s) | 2.93 | p10t1000 2.87 | 2.94 ≈ | 2.92 ≈ | 2.97 ≈ |
| RPC p99.9 (µs) | 21,091 | — | 21,089 ≈ | 21,091 ≈ | 21,091 ≈ |
| KB probe p99.9 (µs) | 683 | p10 | 777 **worse (+14%)** | 702 ≈ | 750 ≈ |

All other metrics (S2 interactive, hog throughput, RPC req/s and p99, KB): ≈ everywhere. The
controller moves (7–11 changes per phase, 2–5 rollbacks for hill) but almost always returns to
`lt250/ch30`; bandit/ctx explore `ch0` and `lt500` during HB and KB, which costs the hackbench
tail (p10c0 alone: HB p99 7,987 µs). The 21 ms rpc p99.9 is not a tuning problem: no value in
the space (lat-timer, clamp, burst) moves it.

**Host verdict: exit criterion NOT met.** No policy beats the best fixed configuration; hill
matches it up to one regression (KB p99.9), bandit and ctx are worse on HB. The space of
live-tunable settings is flat around P10. Decision: `--autotune` stays an option (default
`off`); `observe` is kept as an instrument (objective and workload signature in `stats.json`).
No promotion. Host cost (bpf_stats) not measured: moot since nothing is promoted.

## Host campaign (to be launched by the main agent; not run by the sub-agent)
Sequence per scheduler instance (never restarted between phases): S2 (N hogs + 8 interactive
threads) → HB (hackbench `-g 24 -l 2000` in a loop) → RPC (`synth-load rpc` 24/4, 20 µs) →
KB (`make -j2N kernel/ mm/ fs/`, stopped at the end of the phase, + 8 interactive tasks), 1 ms
probe on each phase. Metrics per phase: interactive p50/p99, probe p99/p99.9, hog throughput,
hackbench duration per run, rpc requests/s and p99/p99.9, objects compiled.

    make build && make test
    DEVLOCK_AGENT=main scripts/devlock.sh bench -- benchmarks/scripts/phase14.sh --reps 3 --phase-s 60 \
        --scheds eevdf,p10,p10c0,p10t500,p10t500c0,p10t1000,p10t1000c0,p14obs,p14hill,p14bandit,p14ctx
    benchmarks/scripts/phase14-report.py benchmarks/results/<UTC>-phase14
    # hot-path cost (signals on vs off), separate campaign:
    DEVLOCK_AGENT=main scripts/devlock.sh bench -- benchmarks/scripts/phase14.sh --reps 3 --phase-s 60 \
        --scheds p10,p14obs --bpf-stats

HB starts hackbench runs as long as the phase is not over: the phase overruns by at most one run
(~2.6 s on the idle host, measured during the smoke test).

Duration: 11 configurations × 4 × 60 s × 3 rounds ≈ 2 h 15 (+ startups). The report chooses, for
each metric and each phase, the best fixed configuration (p10*) a posteriori and compares each
auto-tuned policy to it and to P10 with the Phase 06 noise rule; it also gives, per phase, the
changes, rollbacks and the configuration at the end of the phase. Checks: sched_ext `disabled`
between configurations, stop "stopped (signal)" and `exit.kind_name = SCX_EXIT_UNREG*` required
for each Aegis instance (otherwise `ejections.txt`). Independent omn cross-check: separate runs,
as in Phase 10.

VM (reproduction):

    DEVLOCK_AGENT=<name> scripts/devlock.sh build -- vm/build-portable.sh
    DEVLOCK_AGENT=<name> scripts/devlock.sh build -- vm/run-autotune.sh --only arch-c8 --reps 3 \
        --phase-s 30 --configs "eevdf p10 p10t1000 p10c0 p14hill p14bandit p14ctx" --tag c8
    DEVLOCK_AGENT=<name> scripts/devlock.sh build -- vm/run-autotune.sh --only arch-c8 --reps 3 \
        --phase-s 20 --configs "p10 p14obs" --tag c8-cost --bpf-stats

## Acceptance checklist
- [x] Opt-in controller, default `off`, in the loader loop
- [x] Explicit, weighted, pure, tested objective
- [x] hill / bandit / ctx policies (+ observe)
- [x] Safeguards: bounded steps, validation, freeze, rollback, log, `stats.json`
- [x] Zero hot-path cost by default (code eliminated by the verifier without `--autotune`)
- [x] Cost measured with signals (bpf_stats) in VM: +65 ns per `running()` — host not measured (moot, no promotion)
- [x] Exit criterion on the host: campaign `20261115T063618Z-phase14` — **not met**, no promotion (omn not rerun: nothing to settle)
