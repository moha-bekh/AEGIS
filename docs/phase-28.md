# Phase 28 — Closing the remaining gaps against EEVDF: report

> 2026-11-16. Host `test-host` (Ryzen 9 3900X, 24 threads, 4 LLCs of 3 cores, kernel 7.2.11,
> HZ 1000, `amd-pstate-epp` active, EPP `balance_performance`). Partial mode, 0 ejections.
> User request: "run all the steps to get the most out of it" (« lancer toutes les étapes pour
> en tirer un max »), plus a version of the scheduler outside sched_ext to compare on a level
> playing field (kernel part: `docs/phase-28-kernel.md`).

## Starting gaps (Gate J)
rpc client/server −8 to −9%, rpc chain −6%, hackbench +10 to +13% duration, median latency
under saturation +12 to +16%, energy per rpc request at low load +16 to +23%, cgroup `cpu.weight`
and `cpu.max` ignored.

## Step 0 — attribute the gap before coding
Tool: `benchmarks/scripts/phase28-cost.sh` (+ `phase28-cost-report.py`). One scheduler start
per scenario, BPF cost per program (`kernel.bpf_stats_enabled=1`), configurations
EEVDF, `aegis` (default), `simple` (`--policy simple`) and `floor` (`--policy simple --no-classify`,
the thinnest thing that can be loaded).

| measure | EEVDF | aegis | simple | floor |
|---|---|---|---|---|
| Q5 rpc 24/4 (req/s, without bpf_stats) | 159,149 | 145,831 | 145,894 | 146,927 |
| Q6 rpc chain (req/s) | 82,565 | 77,389 | 67,846 | 68,959 |
| Q4 hackbench (s, bpf_stats) | 6.66 | 7.43 | 13.7 | – |
| BPF per wakeup, Q5 (ns) | – | 1,532 | 1,241 | – |

Results `20261116T051847Z-phase28-cost` (with bpf_stats) and `20261116T052824Z-phase28-cost`
(without). **Aegis's own BPF work does not explain the rpc gap**: the sched_ext floor achieves
the same throughput (146.9k against 145.8k). On the rpc chain, the Aegis policy already recovers
a lot (77k against 68k for the floor).

### Diagnosis: `perf` profile and observer
`perf record -a -g` (the user set `kernel.perf_event_paranoid` to 0) and the
tp_btf observer (`aegis-sched observe`) on Q5:
- the 4 servers are 100% busy in both cases (31.8 s of CPU over 8 s), but serve 10%
  fewer requests under Aegis: **+2.6 µs of overhead per request on the server side** (25.1 →
  27.7 µs for 20 µs of fixed work);
- under Aegis, the server's CPU itself performs the activation of the woken client
  (`ttwu_do_activate`, `enqueue_task_scx`, psi); under EEVDF this work goes to the target CPU
  via IPI (`ttwu_queue_wakelist`);
- cause: `ttwu_queue_cond()` (core.c:4029) refuses the wakeup queue for sched_ext as long as the
  scheduler does not set `SCX_OPS_ALLOW_QUEUED_WAKEUP` (disabled by default because
  `ops.select_cpu()` can then be skipped). p2dq, lavd, cake, scx_eevdf set it.

## Step 1 — `--queued-wakeup` (the lever found)
The loader sets `SCX_OPS_ALLOW_QUEUED_WAKEUP` (value read from the kernel BTF). Aegis already handles
an `enqueue()` without a prior `select_cpu()`; nothing in the classifier depends on the current
task. Gate A 0/12/48: 0 failures (one false census failure, see below).

Quick screenings `20261116T060613Z-quick` then `20261116T064817Z-quick` (base):

| metric | EEVDF | default | `--queued-wakeup` |
|---|---|---|---|
| Q5 rpc (req/s) | 159,573 | 145,731 | **156,162** (+7%) |
| Q5 rpc p99.9 (µs) | 285 | 317 | **271** |
| Q6 rpc chain (req/s) | 82,766 | 77,562 | **81,208** (+5%) |
| Q6 p99 (µs) | 213 | 247 | **212** |
| Q4 hackbench: probe p99 (µs) | 2,813 | 1,978 | **549** (−67%) |
| Q4 hackbench (s) | 6.51 | 7.38 | 7.59 (+2%, to be confirmed) |
| Q1 2N hogs: probe p99.9 (µs) | 2,662 | 15.4 | 18.7 (~8 samples) |

rpc gap brought from −9% to −2%, chain from −6% to −2%, tails at EEVDF's level or better.

### Null trials of step 1
- `--llc-lat` (one LAT queue per LLC): `dispatch()` cost 3.7 µs per call under hackbench,
  hypothesis "LAT queue lock contention". Sort `20261116T053616Z-quick`: hackbench
  = (7.36 s), probe under hackbench +65%. Hypothesis refuted, option kept off.
- `--local-dispatch` on top of `--queued-wakeup` (`20261116T064817Z-quick`): everything ≈.

## Step 2 — hackbench and median (in progress)
The hackbench profile (EEVDF against Aegis) shows more contention on the wait-queue lock
of the receiving socket (`__wake_up_sync_key` → `_raw_spin_lock_irqsave`: 1.16%
against 0.28%) and more remote slab frees: Aegis runs more senders in
parallel toward the same receiver, where EEVDF brings wakee and waker together (wake-affine on
sync hint). Touching the sync rule is risky (R8 trap, Phase 13e): decision after the
kernel comparison (`docs/phase-28-kernel.md`), which separates policy and mechanism.

## Step 3 — energy at low load
`phase17.sh`, 3 rounds, `20261116T071055Z-phase17`, `aegis-x` = `--queued-wakeup --pack 12`:

| metric | EEVDF | default | `--pack 12` | `--queued-wakeup --pack 12` |
|---|---|---|---|---|
| E0 idle (W) | 25.3 | 25.7 | 26.2 | 27.1 |
| E1 interactive: W above idle | 9.22 | 10.6 | 8.96 | **7.96** |
| E1 wakeup p99 (µs) | 17.5 | 117 | 17.5 | 16.4 |
| E2 rpc 4/1: µJ per request | 999 | 1,225 | 1,159 | **1,048** (+5%) |
| E2 req/s | 40,607 | 36,699 | 36,300 | 39,197 |

The rpc energy overhead goes from +23% to +5% (within the noise band); the interactive
workload consumes 14% less than EEVDF. Idle at +7% remains to be watched (within the band).

## Step 4 — cgroup compliance
- `--cgroup-weight`: `tg->scx.weight` (maintained by the kernel even without `ops.cgroup_*`) divides the
  vtime charge, shared among the group's runnable tasks (`cg_nr` table, counted in
  `runnable()`/`quiescent()`). Exact between sibling groups; hierarchy flattened at the leaf.
- `--cgroup-max`: group budget per aligned period (`bw_quota_us` / `bw_period_us`), cut
  at the tick, tasks parked in `THROTTLE_DSQ` (key = end of period) and released by a BPF timer
  (`scx_bpf_dsq_move_vtime`, original vtime restored), a one-tick overrun carried over to the
  next period. Requires the adaptive policy with `SCX_OPS_ENQ_LAST`.

Audit `20261116T062758Z-phase20b` (`--cgroup-weight --cgroup-max`):

| test | expected | EEVDF | Aegis |
|---|---|---|---|
| C3 cpu.weight 100 against 1000: share of the 100 | 9.1% | 9.1% | **9.0%** |
| C4 cpu.max 20% | 20.0% | 20.0% | **20.4%** (21.8% without carry-over) |
| nice (C1, C1b, C1c) | 75.3 / 98.6 / 5.1% | same | 75.1 / 98.8 / 5.3% |

Still non-compliant: `SCHED_IDLE` in partial mode (the task stays in the fair class, a property
of partial mode).

## Defect fixed along the way: false Gate A failure
`recover.sh --census` came back empty about once in ~25 under load: gawk aborts ("fatal:
cannot open file") when a listed thread disappears before its `/proc` file is opened, without
running `END`. Fix: `BEGINFILE { if (ERRNO != "") nextfile }`; `gate-a.sh` additionally reruns
an empty census.

## Confirmation campaign
3 rounds, rotated order, partial mode, 0 ejections (18 `SCX_EXIT_UNREG` stops), final state
`disabled`. `aegis-x` = `--queued-wakeup`, `aegis-y` = `--queued-wakeup --pack 12`.
Results `20261116T073527Z-phase06` (S1–S6) and `20261116T075551Z-phase09` (R1–R9).

| metric | EEVDF | default | `--queued-wakeup` | `+ --pack 12` |
|---|---|---|---|---|
| R8 client/server (req/s) | 159,524 | 145,792 (−9%) | **156,022** (−2%) | 154,436 (−3%) |
| R8 p99.9 (µs) | 285 | 287 | **268** | 272 |
| R9 rpc chain (req/s) | 83,261 | 77,563 (−7%) | **81,166** (−2.5%) | 78,435 (−6%) |
| R9 p99 / p99.9 (µs) | 206 / 274 | 246 / 310 | **212 / 267** | 234 / 295 |
| R5 hackbench (s) | 19.5 | 21.4 | 21.7 | 21.7 |
| R5 probe p99 (µs) | 2,822 | 3,337 | **480** | 1,352 |
| R2 x264 (s) / probe p50 (µs) | 19.3 / 7.2 | 19.6 / 6.9 | 19.6 / 7.0 | 20.6 / 9.2 |
| R7 encoding under compilation (s) | 16.3 | 11.2 | 7.96 [7.78..12.5] | 13.1 |
| S1 2N: probe p99.9 (µs) | 2,588 | 11.4 | 13.6 | 11.2 |
| S6 2 MiB walk (µs) | 36.2 | 59.0 | 47.5 | 47.7 |

- `--queued-wakeup` **confirms**: rpc gap brought to −2 / −2.5%, rpc tails at EEVDF's level
  or better, probe under hackbench ÷7 relative to the default. No regression elsewhere: S1–S6 and
  R1–R4, R6, R7 identical to the default (within the noise band). Hackbench stays +11% (policy,
  see the kernel part: `AEGIS_LAT_SLICE`).
- `--pack 12` on top costs throughput (R9 −3 points, R2 +5%, R2 probe p50 +27%): to be reserved
  for the energy profile, not the default.
- Kernel part (`docs/phase-28-kernel.md`): the policy in `fair.c` does −1% in rpc; the rest
  of the gap is specific to running under sched_ext.

## Next
- **`--queued-wakeup` promoted** into `p10` (user consent on 2026-11-16, ADR 0020). Gate A
  on the promoted binary: 0 failures at 0/12/48 hogs (`20261116T090942Z`, `…091013Z`, `…091044Z`),
  `ops_flags` = 42 (`ENQ_LAST` | `SWITCH_PARTIAL` | `ALLOW_QUEUED_WAKEUP`). Switch-all: to be done
  with the user present.
- Hackbench: see step 5.

## Step 5 — hackbench (default = `p10` + `--queued-wakeup`)
Under hackbench, Aegis forces ~840 k wakeup preemptions and ~940 k slice ends in 7 s
(counters `20261116T051847Z-phase28-cost`, Q4). Quick screenings (Q1, Q4, Q5, 2 rounds):

| candidate | Q4 duration | Q4 probe p99 | rest |
|---|---|---|---|
| `--lat-timer-us 0` (`091738Z`) | −7% | ×6 (worse than EEVDF) | ≈ |
| `--no-tick-bound` (`091945Z`) | −15% (−25, −4) | 219 → 842 µs | ≈ |
| `--lat-burst 16` (`092151Z`) | **+107%** | ≈ | ≈ |
| `--wake-group` (`092410Z`) | ≈ | −63% | ≈ |
| `--lat-burst 1` (`092616Z`) | −5% | ×15 | ≈ |

Same trade-off as in the kernel: what gives back duration removes the probe's protection.
3-round sorts (Q1, Q2, Q4, Q5, Q6): `--no-tick-bound` −10% [−20..−2], probe ×5
(`092855Z`); `--no-tick-bound --wake-group` −4%, probe −30% (`093403Z`); short Q4 is too
noisy (the default varies from 7.2 to 8.4 s).

Long measurement, 5 rounds, R5 + R7 (`20261116T093935Z-phase09`, 0 ejections):

| metric | EEVDF | default | `--no-tick-bound` | `+ --wake-group` |
|---|---|---|---|---|
| R5 hackbench (s) | 19.6 | 21.4 [21.2..21.8] | 21.0 [20.9..21.4] | **20.8 [20.6..21.1]** |
| R5 probe p50 / p99 (µs) | 11.9 / 2,835 | 16.8 / 642 | 17.1 / 1,209 | **14.7 / 152** |
| R7 interactive p99 (µs) | 4,073 | 188 | 224 | 218 |
| R7 probe p99.9 (µs) | 3,021 | 285 | 272 | 273 |

`--no-tick-bound --wake-group`: hackbench −3% (ranges disjoint from the default; gap to
EEVDF +9 → +6%), probe under hackbench better, R7 within noise. Modest gain: the hackbench
gap remains structural (policy, cf. kernel part). Full campaign (S1–S6, R1–R9,
3 rounds) launched before any promotion proposal.

### Full campaign of `--no-tick-bound --wake-group`
3 rounds, 0 ejections, final state `disabled`: `20261116T095710Z-phase06` (S1–S6),
`20261116T101228Z-phase09` (R1–R9).

| metric | EEVDF | default | `--no-tick-bound --wake-group` |
|---|---|---|---|
| R5 hackbench (s) | 19.6 | 21.5 [21.3..21.7] | **20.8 [20.7..20.9]** |
| R5 probe p50 / p99 (µs) | 12.1 / 2,818 | 17.1 / 786 | **14.5 / 123** |
| R1 interactive p99 (µs) | 3,878 | **153 [140..154]** | 214 [196..216] |
| R7 interactive p99 (µs) | 3,927 | **187 [172..205]** | 232 [216..268] |
| R1 / R7 probe p50 (µs) | 10.3 / 9.91 | 12.4 / 12.5 | 12.9 / 13.0 |

The hackbench gain is confirmed (−3%, probe ÷6), but it is paid for on the interactive tail of
desktop workloads: R1 +40% and R7 +24%, disjoint ranges (still ~18× better than EEVDF).
S1–S6, R2–R4, R6, R8, R9: identical to the default. **Not promoted**: the interactive tail is
Aegis's reason for being, hackbench a synthetic workload. Remains a documented option.
