# Migrations: preliminary diagnosis

Status: opt-in variant implemented and tested in VMs; A/B on the host to be done by the other
session. The omniscient campaign alone does not make it possible to attribute migrations to the
placement paths; a VM instrumentation is described further below.

## Available data

The campaign `benchmarks/results/20261114T101045Z-phase10-omn/report.md` reports, as a median
over three rounds, 1,529 migrations/s for the S1 hogs under P10 versus 98 under EEVDF, and 2,014/s
for the R1 application versus 215/s. These figures measure the migrations, not their cause.

The counters `direct_local`, `enq_lat`, `enq_batch`, `preempt_wake`, `victim_local`,
`smt_migrate` and `idle_kick` count decisions or events, not observed
migrations. In addition, the files `raw/r*-p10.aegis-stats.json` are cumulative over the successive
scenarios of a round, and do not allow per-scenario values to be derived. As a
check, round 1 accumulates 277,549 BATCH insertions, 1,469,867 LAT insertions, 1,073,349
wakeup preemptions and 36 SMT migration decisions over 128.77 s; these figures are not
shares of migrations and cannot be compared directly with the S1 or R1 rates.

## Instrumentation approach

Attach to each task a marker of the last placement path, then count at the next
`running` the CPU changes per path, distinguishing the first run and the absence of a
marker. Check that resumptions, affinity changes and races do not produce
stale attribution. Plan per-scenario counters, reconciliation with the migrations
observed per task and a measurement of the instrumentation cost. A kick is an indirect cause:
the CPU that was woken must be distinguished from the CPU that finally serves the task.

## Kernel feasibility

On 7.2.11, `kernel/sched/ext/ext.c:9294` describes `scx_bpf_dsq_move`: call allowed from
`ops.dispatch`, the move depends on the task being present in the queue, and it can fail
if the task has already been consumed or removed. The code must therefore handle a failure and preserve
bounded progress. On 6.12.63, the equivalent is named `scx_bpf_dispatch_from_dsq`
(`kernel/sched/ext.c:6432`). The repository already provides a compatibility layer in
`scheduler/bpf/include/scx/compat.bpf.h:29`. Actual compatibility remains to be checked at
load time in a VM, in particular for the verifier and the affinity constraints.

## Plan and criteria

- [x] Measure the origin per path on S1, S2 and S6 in VMs.
- [x] Implement an opt-in variant with a bounded fallback and a targeted affinity check.
- [x] Run `make test`, clippy and the dry-runs under devlock, and keep their outputs.
- [x] Test the four requested VM targets, three repetitions per point, raw output and final state.
- [x] Provide medians and ranges, any ejections and the limits of the VM.
- [x] Prepare the campaign configurations and the exact host A/B command.

The final criterion remains a reduction of at least three times in S1 and R1 migrations, a warmer
cache, with no loss on interactive p99s, hackbench or throughput. **Not tested.**

## Measurements and variant in progress (November 14, 2026)

Reproducible loop under devlock: `vm/run-migrations.sh`, then
`vm/migrations-summary.py`. Migrations are the differences of `se.nr_migrations` of the
same `synth-load` threads; a changed set of threads invalidates the measurement. The VMs are
noisy and their topology is not that of the four real CCXs.

On Arch 7.2.11, 4 vCPUs, S1, three repetitions of 6 s, EEVDF produces 0.8 [0.0..1.2]
migrations/s and P10 183.2 [174.7..190.5] migrations/s. The outputs are in
`vm/results/20261114T112556Z-migrations-baseline2/`. The comparison uses a binary built
on this branch; the first attempt `20261114T112443Z-migrations-baseline` failed because the
portable binary copied from the other worktree predated `--profile`.

An optional instrumentation `--migration-stats` attaches the last placement path to
the task, then compares the CPU of its next `running` with its last actually observed CPU.
The marker is consumed even without a migration; `mig_other` counts migrations without a recognized
marker. The counters cover the whole activity period of the scheduler, including
warm-up and the hogs, and all enrolled tasks, not only the hogs' `/proc`
window. The queue category describes the last insertion, not a proof of exclusive
causality; a kick remains indirect. Over three instrumented S1 rounds
(`vm/results/20261114T112927Z-migrations-attribution/`), the BATCH/LAT counters are
1,385/840, 1,172/571 and 1,375/717 respectively; the other categories total 6, 7 and 5.
Instrumented P10 gives 176.7 [166.7..178.0] migrations/s versus 174.7 [160.3..179.0] without
instrumentation; this check does not demonstrate the absence of cost on all loads.

The `--local-dispatch` variant scans at most 32 entries in the queue that the policy
would normally serve, and favors a task whose last CPU is the dispatching CPU and whose
affinity allows it. After 16 consecutive local picks, or if the head has waited 250 ms, it
goes back to the normal ordered pick; the fallback also applies when there is no state, when the
transfer fails or when there is no candidate. These bounds apply **to dispatch calls**; they do not
guarantee an absolute delay if a local queue stays continuously busy. LAT/BATCH,
the existing anti-starvation, the timer and preemption are not changed. The transfer function can
fail when the task leaves the queue during the iteration: it is counted as a pick only
on success. The option is disabled by default and requires classification and the adaptive
policy.

Initial trial only, Arch 4 vCPUs, S1/S2/S6, 4 s, one repetition and instrumentation active:
7.7 migrations/s for the S1 hogs and S2 p99 268.1 µs; three `SCX_EXIT_UNREG` exits and final state
`disabled` (`vm/results/20261114T113352Z-migrations-scenarios-smoke/`). These values are not
enough to establish an improvement, nor the absence of regression; the matrix is still needed.

### Arch, 8 vCPUs, three repetitions

Campaign `vm/results/20261114T113456Z-migrations-arch-c8/`, S1/S2/S6 of 6 s, 8 vCPUs,
a single virtual LLC, host unchanged. Three repetitions and interleaved configurations; median
values [min..max]:

| measurement | EEVDF | P10 | P10 + local-dispatch |
|---|---:|---:|---:|
| S1, hogs migrations/s | 0.3 [0.2..0.6] | 349.8 [337.8..350.6] | 17.2 [16.4..18.1] |
| S1, probe p99 µs | 8.0 [7.7..8.4] | 10.0 [9.3..13.4] | 8.4 [7.9..9.0] |
| S2, interactive p99 µs | 1,696.6 [1,652.5..1,790.1] | 267.9 [267.7..268.9] | 268.3 [268.1..268.5] |
| S6, interactive p99 µs | 1,921.0 [1,708.9..1,996.5] | 268.3 [268.2..268.4] | 268.3 [268.2..268.4] |
| S6, 2 MiB walk µs | 30.4 [30.4..30.8] | 33.3 [30.6..35.8] | 34.5 [25.7..38.3] |
| S1, hogs throughput units/s | 3,571,388 | 3,574,389 | 3,573,742 |

The median S1 factor is 20.3 between P10 and the variant; the automated factor-3 test passes.
The S2 bound does not visibly change and the throughputs are close in this VM. The S6 walk
is not shown to be faster: the ranges overlap widely. The 27 Aegis loads
end in `SCX_EXIT_UNREG`, code 0, and the recorded states are `disabled`. These results
validate neither the LLC cache nor R1 or hackbench on the host.

The P10 attribution of this same campaign (all enrolled tasks, full scheduler
windows) gives as medians: S1 63.2 % BATCH and 36.5 % LAT; S2 47.5 % LAT, 23.6 % BATCH
and 27.3 % preemption; S6 51.0 % LAT, 24.1 % BATCH and 25.4 % preemption. The shares vary
across rounds; details and ranges in `summary.md`. Kicks are not an exclusive
category and the percentages are not causal proof.

The check `vm/results/20261114T114214Z-migrations-affinity/` runs eight hogs confined to
CPU 0 with N unconfined hogs for 20 s, under `--local-dispatch`. The nine threads of the
confined process do have `Cpus_allowed_list: 0`; each of the eight workers produces more than
1.1 million units on Arch 7.2.11 (8 vCPUs) and on NixOS 6.12.63 (4 vCPUs). Both guests
detach with `SCX_EXIT_UNREG`, code 0, and `disabled`. This check demonstrates progress in
this limited case, not a general proof of the absence of starvation.

### Procedure deviation

`preflight.sh`, run initially and then by `make test`, contains a `sudo -n true` call
despite its comment "never uses sudo". The call failed (no privilege obtained) and
no BPF was loaded on the host, but it violates the brief's prohibition. The
following checks use a blocking `sudo` executable placed at the head of `PATH`; the
VMs are still run as an unprivileged user on the host and as root in the guests.

## Proposed A/B on the host — to be run by the other session

After merging this branch into the tree used for measurements and rebuilding the
binary allowed by the local configuration, `p10m` denotes P10 + `--local-dispatch` and `p10vl`
P10 + `--victim-order locality`. The scripts load only partial mode. From that tree:

```sh
DEVLOCK_AGENT=principal scripts/devlock.sh build -- make build
DEVLOCK_AGENT=principal scripts/devlock.sh bench -- benchmarks/scripts/phase10-omn.sh --reps 3 --scheds eevdf,p10,p10m,p10vl --only S1,S2,S6,R1,R5,R7
DEVLOCK_AGENT=principal scripts/devlock.sh bench -- benchmarks/scripts/phase06.sh --reps 3 --scheds eevdf,p10,p10m,p10vl --s6
DEVLOCK_AGENT=principal scripts/devlock.sh bench -- benchmarks/scripts/phase09.sh --reps 3 --scheds eevdf,p10,p10m,p10vl --only R1,R5,R7
```

Before concluding, compare S1 and R1 (migrations ≥ 3 times lower), S6 (walk and LLC
misses), the interactive and probe p99s, R5 hackbench and throughput; keep the logs and reject
any ejected configuration. These commands are a proposal: **they have not been run
on the host by this agent**.

Throughput limit in the first VM campaigns: the hogs run five seconds longer than
the scenario duration, two seconds of which before the load starts and about three after.
The throughput `work_units_per_s` is computed over their whole duration: it can therefore mask a small
variation specific to the interactive window. It is not enough to conclude that there is no S2/S6
throughput loss on the host.

### Fedora and NixOS compatibility, three repetitions

`vm/results/20261114T114345Z-migrations-compat/`: Fedora 44 (6.19.10) and NixOS (6.12.63),
4 vCPUs each, two simultaneous VMs, one virtual LLC per VM. Medians [min..max]:

| target and measurement | EEVDF | P10 | P10 + local-dispatch | P10 + locality victim |
|---|---:|---:|---:|---:|
| Fedora S1 hogs migrations/s | 0.0 [0.0..0.8] | 171.2 [153.7..172.3] | 7.8 [7.8..7.8] | 170.9 [164.3..173.0] |
| Fedora S2 p99 µs | 2,218 [2,052..2,278] | 263.1 [263.1..263.6] | 263.5 [263.5..263.8] | 263.4 [261.0..263.5] |
| Fedora S6 walk µs | 38.9 [38.8..39.7] | 46.5 [46.0..46.7] | 44.3 [43.8..45.1] | 46.2 [45.7..49.9] |
| NixOS S1 hogs migrations/s | 0.8 [0.0..1.5] | 171.3 [169.3..173.8] | 8.0 [6.6..8.1] | 176.5 [173.9..177.4] |
| NixOS S2 p99 µs | 2,325 [2,186..2,348] | 262.9 [262.3..263.1] | 263.2 [263.2..263.7] | 262.8 [262.3..263.1] |
| NixOS S6 walk µs | 39.6 [39.5..40.6] | 48.1 [48.1..48.2] | 47.7 [46.5..52.1] | 47.8 [46.0..49.9] |

The factor-three S1 reduction criterion is met in both guests; the verifier
accepts the object on 6.19.10 and 6.12.63. The 54 Aegis exits are `SCX_EXIT_UNREG`, code 0;
the final states are `disabled`. Fedora's S6 gain is not confirmed by NixOS or Arch 8;
the local victim order alone does not improve S1 migrations in these VMs. The details of
throughput, interactive migrations and S6 are in the summary and the raw data.

In the instrumented Arch 8 campaign, `idle_kick` is 0/1/0 for S1,
0/0/1 for S2 and 0/2/0 for S6 over the three rounds; `smt_migrate` is zero everywhere.
These decisions therefore cannot directly explain most of the migrations observed
in these saturated VM scenarios. This does not settle their effect on the host or on a less
saturated load.

### Arch, 16 vCPUs, three repetitions

`vm/results/20261114T115113Z-migrations-arch-c16/`: Arch 7.2.11, VM alone, one virtual LLC,
6 s scenarios, medians [min..max]:

| measurement | EEVDF | P10 | P10 + local-dispatch |
|---|---:|---:|---:|
| S1, hogs migrations/s | 0.6 [0.0..3.2] | 734.6 [715.4..754.5] | 40.9 [39.9..41.3] |
| S1, probe p99 µs | 9.4 [8.9..9.6] | 9.7 [9.0..14.8] | 9.3 [9.1..10.9] |
| S2, interactive p99 µs | 1,106.7 [1,001.2..1,109.7] | 272.3 [270.8..275.5] | 271.9 [271.6..273.0] |
| S6, interactive p99 µs | 1,139.6 [1,083.3..1,294.9] | 271.3 [271.1..272.6] | 271.5 [270.8..272.3] |
| S6, 2 MiB walk µs | 26.2 [24.0..32.8] | 34.1 [27.5..37.4] | 32.8 [29.5..35.5] |
| S1, hogs throughput units/s | 6,819,399 | 6,822,931 | 6,811,621 |

The median S1 factor is 18.0; the automated factor-3 check passes. The 18 Aegis exits
are `SCX_EXIT_UNREG`, code 0, and all final states are `disabled`. The hogs throughput
here includes one second before and one second after the measured loads; its full ranges
are in `summary.md`. The S6 walk differences overlap and do not prove a warmer
cache.

## Checks and remaining limits

- [x] Instrumented S1/S2/S6 attribution on Arch 8; kicks remain an indirect mechanism.
- [x] Opt-in variant and a separate configuration for the victim order.
- [x] `make test`: 40 passes; `cargo clippy -p aegis-sched --release --all-targets -- -D warnings`;
  dry-run of both options and report tests. Outputs: `vm/results/validation-codex/`.
- [x] Arch 8 and 16, Fedora 6.19 and NixOS 6.12: three repetitions per configuration/scenario,
  check of the exits and the `stats.json` files. VMs limited to one virtual LLC.
- [x] Targeted affinity and progress on Arch and NixOS; this test does not prove the universal absence
  of starvation, and the fallback depends on the calls to `dispatch`.
- [ ] Gains and absence of regression on the host, notably R1 migrations, LLC misses, hackbench,
  throughput during the interactive window and S6 cache: left to the other session.

These results justify a controlled A/B, not enabling it by default. The goal of a warmer
cache is not established in VMs; the throughput of the first campaigns includes a load period
without interactive tasks and that of Arch 16 still includes two extra seconds.

## A/B on the host (main agent, 2026-11-14)

Gate A of P10m (`--local-dispatch`, 0/12/48 hogs): 0 failures. Campaigns, 3 rounds, rotated order,
no ejection (204 runs, all stops `SCX_EXIT_UNREG`): synthetic
`20261114T141517Z-phase06`, applications `20261114T143542Z-phase09` (R1, R5, R7), omniscient
`20261114T145128Z-phase10-omn`. P10m = P10 + `--local-dispatch`; P10vl = P10 +
`--victim-order locality`. Medians [min..max].

**Migrations and cache (omn)**

| measurement | EEVDF | P10 | P10m | P10vl |
|---|---|---|---|---|
| S1: hogs migrations/s | 116 | 1,558 | **139** [125..141] | 1,528 |
| R1 compilation: migrations/s | 221 | 2,021 | **917** | 2,075 |
| R1: probe / interactive migrations/s | 0.4 / 7 | 94 / 240 | 92 / 236 | **60 / 212** |
| S2: interactive migrations/s | 1.4 | 24 | 31 | 22 |
| S6: LLC misses / 1000 instr. (interactive) | 6.71 | 6.50 | **6.00** | 6.47 |
| S6: 2 MiB walk, omn / phase06 (µs) | 37.6 / 36.2 | 46.4 / 38.6 | 45.8 / 37.5 | 43.5 / 37.3 |
| R1: LLC misses / 1000 instr. (probe+inter.) | 3.25 | 3.70 | 3.70 | 3.64 |
| Application IPC | = | = | = | = |

**Latencies and throughputs (without omn)**

| measurement | EEVDF | P10 | P10m | P10vl |
|---|---|---|---|---|
| S1–S6: interactive / burst / cache p99 | ~1,100–1,300 | ~266 | ~266 | ~266 |
| probe 2N p50 / p99.9 (µs) | 4.97 / 2,291 | 5.41 / 10.1 | 5.38 / 10.4 | 5.35 / 9.5 |
| hogs throughputs (all scenarios) | — | — | within noise | within noise |
| R1 compilation (s) | 28.2 | 26.9 | 27.0 | 27.2 |
| R1 probe p99.9 / interactive p99 (µs) | 2,745 / 3,836 | **54 / 166** | 125 / 188 | 54 / 164 |
| R1 interactive p50 (µs) | 15.0 | 15.3 | 15.3 | 18.1 |
| R5 hackbench (s) | 19.2 | 21.1 | 21.5 | 21.1 |
| R5 probe p50 / p99 (µs) | 9.9 / 2,802 | 17.2 / 2,952 | **33.9 / 4,092** | 17.0 / 2,686 |
| R7 encoding (s) | 16.0 | 12.3 | 12.2 | **11.0** |

**Verdict**
- `--local-dispatch` reaches the goal on CPU-bound tasks: hogs migrations ÷ 11 in S1
  (at EEVDF's level), ÷ 2.2 in compilation (÷ 3 criterion not met on R1), with no loss of throughput
  or of interactive tail in the synthetic scenarios. Modest cache gain: S6 LLC misses
  −8 % (below EEVDF), S6 walk within noise, nothing visible on R1.
- Cost: under hackbench the probe doubles its median (17 → 34 µs) and its p99 rises by 39 %; in
  compilation, probe p99.9 54 → 125 µs. Consistent with the risk identified at review:
  the local preference also applies to `LAT`, which lets a local task go ahead of the
  interactive task at the head of the queue.
- `--victim-order locality`: neutral to slightly positive (desktop encoding −11 %, probe
  migrations −35 % in R1) but interactive p50 +18 % in R1.
- **Decision: neither becomes the default.** Obvious next step: apply
  `--local-dispatch` to `BATCH` only (keep `LAT` strictly ordered), then redo this A/B.
