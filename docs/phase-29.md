# Phase 29 — Autonomous follow-up: median cost, cgroups by default, migrations, VM, switch-all

> 2026-11-16. User authorization: "I want you to do the 5 points autonomously, I give you my
> authorization" (« je veux que tu face les 5 points en autonomie, je te donne mon
> autorisation ») (the 5 points: median latency cost, cgroup options by
> default, migrations, VM hotplug/RT/suspend tests, a switch-all pass). Measured default:
> `p10` + ADR 0015–0020.

## 1. Median latency under load
EEVDF keeps ~+15% on the probe median under load (5.5 against 4.7 µs). The kernel version
(`docs/phase-28-kernel.md`) does +3 to +6%: most of it is the sched_ext path.

BPF cost per call (`20261116T051847Z-phase28-cost`, Q1 2N hogs): `dispatch` 9.7 µs per call
(contention on the shared BATCH DSQ), but the probe's wakeup path only goes through
`select_cpu` (~0.2 µs), `enqueue` (~0.5), `stopping` (~0.3) and `running` (~0.4).

Hypothesis tested: the diagnostic counters (76 sites, per-CPU map + `lock xadd`) weigh on
this path. Temporary option `--no-stats` (counters off), sort `20261116T115140Z-quick`
(3 rounds): Q1 p50 −1%, rpc +0 to +1%, everything within noise. **Refuted**; option removed.
Conclusion: the median overhead is not in Aegis's own work; it remains that of the
sched_ext execution path (class change, local DSQ, preemption IPI).

## 2. cgroup options by default?
Campaign `--cgroup-weight --cgroup-max` against the default, 3 rounds, 0 ejections, final state
`disabled`: `20261116T115734Z-phase06`, `20261116T121253Z-phase09`.

| metric | EEVDF | default | `+ cgroups` |
|---|---|---|---|
| S1 probe p50, N / 2N hogs (µs) | 4.79 / 5.06 | 5.50 / 5.58 | **6.44 / 6.40** (+15 to +17%) |
| R1 / R7 probe p50 (µs) | 10.3 / 10.3 | 12.8 / 13.1 | 14.2 / 14.0 |
| R5 probe under hackbench p50 / p99 (µs) | 10.6 / 2,810 | 17 / 1,391 | **560 / 12,044** |
| R8 / R9 req/s | 159,290 / 83,300 | 155,864 / 81,192 | 155,732 / 80,633 |

The rest (throughput, SQLite, disk, tails under saturation) is identical to the default. **Not promoted**:
per-group accounting (hash table `cg_nr` updated in `runnable()`/`quiescent()`)
costs ~0.9 µs on the median, and the probe under hackbench collapses (960 tasks in the same
group). Leads if we come back to it: `BPF_MAP_TYPE_CGRP_STORAGE` storage instead of hashing,
and activation only when a group has a non-default weight or quota.

## 3. Migrations
`--migration-stats` diagnostic (`20261116T130907Z-quick`, Q1 + Q3 compilation + Q5 rpc, 32 s):
~50 k migrations, split between the shared BATCH DSQ (`mig_batch` 35%), the shared LAT DSQ
(`mig_lat` 35%), idle-CPU placement in `select_cpu` (`mig_direct` 28%) and
preemption (2%). The corresponding levers have already been measured without gain: per-LLC BATCH
(`--llc-batch`, Phase 12), per-LLC LAT (`--llc-lat`, Phase 28), local dispatch
(`--local-dispatch`, Phase 10: migrations ÷2 to ÷11, but probe degraded). **No new
lever**: migrations are a symptom of the shared queues, with no measurable cost on throughput
(identical IPC, `docs/phase-10-omn.md`); only S6 (cache walk, very noisy) keeps a
trace of them.

## 4. VM hotplug / RT / suspend tests
Sub-agent `p29vm`, details in `docs/phase-20b-vm.md` (VM arch-c4, guest kernel 7.3.4,
`vm/results/20261116T*-p29-*`). Cause of the lost runs of 2026-11-15: collection only at
clean VM shutdown, and a hang of the `conform` batch (inherited stdout); tooling fixed (one
VM per case, live step log).
- **Hotplug**: automatic restart validated in partial and switch-all mode (4/4, 20/20, burst
  40/40 in switch-all, 36/40 in partial), outage ~170–200 ms, invariants OK.
- **RT**: no ejection with the default deadline servers (27 cases); a task behind a
  CPU taken by FIFO waits up to ~0.95 s, as under EEVDF (more often under Aegis), p99
  better under Aegis; without servers, `SCX_EXIT_ERROR_STALL` (kernel protection).
  `--cpu-release` not implemented (deprecated callback): open decision.
- **Compliance in switch-all**: nice compliant except C1d (many unpinned nice 19: 4–9%
  instead of 1.5%, a real gap); SCHED_IDLE compliant; cgroups compliant with the Phase 28 options.
- **Suspend**: `pm_test` freezer/devices handled without unloading; core×mem and real S3:
  unloaded then reloaded in 99–182 ms. Real s2idle: the VM does not wake up, even under EEVDF
  (not tested).

## 5. Switch-all pass (current default, whole machine)
20 s trial (`aegis-sched start --switch-all --attended-host`, `kernel.sysrq=1`): `ops_flags`
= 34 (`ENQ_LAST` | `ALLOW_QUEUED_WAKEUP`, without `SWITCH_PARTIAL`), invariants OK, remote access
preserved, back to `disabled`. Then campaign EEVDF against current default, 3 rounds, 0 ejections, final
state `disabled`: `20261116T133036Z-phase06` (S1–S6), `20261116T134048Z-phase09` (R1–R9),
`campaign.json`: `switch_all: true`.

| metric | EEVDF | current Aegis (switch-all) |
|---|---|---|
| S1 probe p50, N / 2N hogs (µs) | 4.78 / 5.03 | **5.01 / 5.03** (≈) |
| S1 probe p99.9, 2N (µs) | 2,584 | **11.6** |
| S2 interactive p99 (µs) | 1,265 | **266** |
| S5 disk reads/s | 40,444 | **53,155** |
| R1 compilation (s) / interactive p99 (µs) | 27.6 / 3,955 | 26.7 / **153** |
| R5 hackbench (s) | **19.5** | 21.5 |
| R6 SQLite + 24 hogs (tx/s) | 611 | **689** (p50 1,119 → 1,237 µs) |
| R8 / R9 req/s | **159,721 / 83,126** | 155,409 / 81,390 (−2.7 / −2.1%) |
| R7 interactive p99 (µs) | 3,851 | **163** |

- **In switch-all mode, the probe median catches up with EEVDF** (5.01 against 4.78 µs at N, 5.03 against
  5.03 at 2N), whereas it stayed at +15% in partial mode: part of the median overhead comes
  from partial mode itself (two scheduling classes competing on each CPU).
- SQLite under load: +13% transactions (kthread-boost), but median latency +10%.
- The rest reproduces partial mode.
- Overall ranking (12 measures, EEVDF = 1) with this row: score 1.65 (latency 2.59,
  throughput 1.05), first; the "current Aegis" row is now measured under the same
  conditions as the 7 scx schedulers of Phase 20.
