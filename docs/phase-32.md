# Phase 32 — Energy at low load (E0–E1) and class export

> 2026-11-17/18. Host `test-host` (Ryzen 9 3900X), kernel 7.2.11, `amd-pstate-epp` driver in
> `active` mode, `powersave` governor, EPP `balance_performance`. Partial mode. Roadmap:
> `../aegis-x/roadmap-energie.md` (its phases "29 and following" become 32 and following).

## 1. E0 — Hardware inventory

- `scaling_driver`: `amd-pstate-epp`, `amd_pstate/status` = `active`. Available governors:
  `performance` and `powersave` only, **no `schedutil`**.
- `scx_bpf_cpuperf_set` drives frequency only under `schedutil`: **Gate A fails as
  is**. To drive frequency, `amd_pstate` would have to be switched to `passive` or
  `guided` mode, which is a system configuration change (user consent
  required). Not done.
- Idle states: POLL, C1, C2 (C2 = the deepest exposed). `turbostat` and `perf` are
  available via sudoers.
- Consequence: E1 and E2 (attribution and fixes without frequency) move forward, E3 (per-class
  frequency) waits for the decision on the driver.

## 2. E1 — Attribution of the overhead

### Design
`benchmarks/scripts/phase32-energy.sh` reuses the E0 (idle), E1 (8 interactive
threads) and E2 (rpc 4 clients / 1 server, 20 µs per request) scenarios of Phase 17. For each
scenario, it adds a `turbostat` summary (Busy%, frequency, C2 residency, IRQs) and a system-wide
`perf` count of `sched_wakeup`, `cpu_idle`, `hrtimer_expire_entry` and `local_timer_entry`.
Variants (`phase32-variants.txt`): EEVDF, the default, then the default with a single mechanism
removed: LAT timer (`--lat-timer-us 0`), tick bound (`--no-tick-bound`), wakeup
preemption (`--no-preempt`), `--queued-wakeup`, and one addition, `--pack 12`.

### Results (`benchmarks/results/20261117T223154Z-phase32-energy`, 3 rounds of 20 s, 0 ejections)

| measure | EEVDF | default | no timer | no tick | no preemption | queued-wakeup | pack 12 |
|---|---|---|---|---|---|---|---|
| E0 idle (W) | 26.1 [22.1..29.6] | 23.1 [23.1..28.7] | 25.9 | 23.9 | 25.1 | 25.3 | 23.5 |
| E1 interactive (W) | 33.6 | 35.0 | 36.9 | 34.5 | 36.0 | 35.6 | 34.3 |
| E1 wakeup p99 (µs) | 18.0 | 18.3 | 18.4 | 18.4 | 18.6 | 18.5 | 13.8 |
| E2 rpc (W) | 40.9 | 43.1 | 44.3 | 43.6 | 42.5 | 43.3 | **40.2** |
| E2 energy per request (µJ) | 1,007 | 1,100 | 1,136 | 1,124 | 1,094 | 1,103 | **1,013** |
| E2 IRQs (/s) | 15,190 | 24,946 | 26,461 | 25,565 | 24,473 | 25,009 | **11,654** |
| E2 requests/s | 40,741 | 39,368 | 39,170 | 39,100 | 38,982 | 39,206 | 39,488 |
| E2 latency p99 (µs) | 154 | 157 | 159 | 158 | 159 | 158 | 158 |

Full report (C2, wakeups, hrtimers): the campaign's `report.md`.

### Reading
1. **At idle, there is no longer any measurable gap.** E0 varies from 22 to 30 W for EEVDF from one
   round to the next; the current default (23.1 W) is not above it. The 25.4 against 22.8 W gap of
   Phase 17 does not reproduce: it was within noise.
2. **The 250 µs timer is not the culprit.** It arms only 2 times over the whole duration
   of a variant (`lat_timer_arm`), and removing it does not lower consumption. The roadmap's
   "lead number one" is refuted.
3. **The overhead comes from wakeup placement.** On the light rpc, the default costs +9%
   energy per request (it was at +30% in Phase 17) and 65% more IRQs. The default wakes
   the task on its previous CPU when it is idle (`prev_idle`: 1.6 M times per variant),
   hence on scattered cores that must be brought out of idle by an interrupt. `--pack 12`
   takes the first free physical core in a fixed order: IRQs fall below
   EEVDF's, and energy per request comes back to +0.6% of EEVDF, with the same throughput and the same
   latency as the default. In interactive, it removes half of the small overhead (+4%).
4. Preemption, tick and `--queued-wakeup`: effects within noise.

**Gate B** (at least 50% of the overhead attributed): passed. Wakeup placement explains
94% of the rpc overhead and 55% of the interactive one.

## 3. E2 — Fix: wakeup packing by default (ADR 0025)

`--pack` has existed since Phase 17. It had stayed optional because it did not catch up with
EEVDF; on the current default, it does.

- `--pack 12` (`20261117T230412Z-phase06`, `231743Z-phase09`): phase06 within noise, but R2
  (x264 encoding) goes from 19.5 to 20.6 s (+6%, disjoint ranges), with probe p50 +30%. Packing
  stays active up to 12 busy CPUs, hence at medium load.
- `--pack 6` (`20261117T234201Z-phase32-energy`, `235208Z-phase09`): light rpc power
  equal to EEVDF (39.8 W against 43.2 W without pack), energy per request at +5% of EEVDF (+13% without
  pack), interactive wakeup p99 from 18.4 to 12.3 µs, and R2 unchanged.
- Gate A (`--pack=6`, 0, 12 and 48 hogs): 0 failures. Promotion campaign, 3 rounds
  (`20261117T235850Z-phase06`, `20261118T001221Z-phase09`, 0 ejections): everything within noise,
  hackbench 18.1 against 18.6 s.
- Promoted (ADR 0025): under p10, without an explicit `--pack`, a quarter of the CPUs (6 here) on
  machines with at least 8 CPUs. Trial of the default binary: 1,893 packed wakeups,
  `prev_idle` at 0, clean exit.

**Gate C** (light rpc energy per request within 10% of EEVDF, without regression):
passed, at +5%.

**R9 regression found afterwards, then fixed** (ADR 0025 addendum): the promotion
campaign had not run R8 and R9. Packing cost the R9 rpc chain 4.5% throughput.
The default no longer packs synchronous wakeups (`--pack-skip-sync`): R9 comes back to
80,382 requests/s (EEVDF 83,595), p99.9 at EEVDF's level. It keeps about 40% of the
light rpc energy gain and the interactive wakeup gain (p99 8.2 against 18 µs).

## 3b. E3 — Per-class frequency (`--cpuperf`): inconclusive (frequency fixed in the BIOS)

Design: under `schedutil`, the kernel sees sched_ext tasks only through the target set by
the scheduler (`cpufreq_schedutil.c:239`, `scx_cpuperf_target()`). `--cpuperf util` sets this
target from CPU utilization (smoothed average of sched_ext run time over
8 ms windows, +25% margin, with hysteresis). `--cpuperf class` does the same, plus
the maximum while a latency-class task is running. Driver switch:
`/usr/local/sbin/aegis-pstate` (sudoers 54-aegis-pstate, user consent on November 18).
`benchmarks/scripts/phase32-cpuperf.sh` restores `active` mode on exit, whatever the exit
(verified: `active` at the end).

Results (3 rounds; EPP `20261118T080612Z-phase32-energy`, schedutil `081329Z`):

| measure | EEVDF EPP | Aegis EPP | EEVDF schedutil | Aegis off | util | class |
|---|---|---|---|---|---|---|
| E1 power (W) | 33.1 | 34.0 | 33.2 | 33.9 | 34.2 | 34.8 |
| E1 wakeup p99 (µs) | 17.9 | 8.2 | 17.4 | 8.2 | 8.3 | 23.7 |
| E2 energy per request (µJ) | 966 | 1,111 | 965 | 1,064 | 1,092 | 1,085 |
| active frequency (MHz) | 4,199 | 4,200 | 4,199 | 4,200 | 4,200 | 4,200 |

Reading:
- The active frequency is **always at the maximum** (4.2 GHz), whatever the driver or
  the target: at these light loads, the processor goes to boost as soon as one core works. The
  frequency lever has nothing to drive here.
- `util` ≈ `off`. `class` is worse: +0.9 W in interactive and wakeup p99 ×3, with
  3.4 million target changes per variant.
- EEVDF consumes as much with EPP as with `schedutil`.
- **Correction (user, November 18)**: the frequency is **fixed at 4.2 GHz in the BIOS**.
  No driver and no target could therefore change it: this campaign says nothing about
  frequency control, only about the cost of `--cpuperf class` (3.4 M calls that degrade
  wakeup). **To be redone** once the BIOS is set back to its default setting. `--cpuperf` remains a
  disabled option; nothing is promoted.

## 4. Class export (`--export-classes`)

Common prerequisite for the cgroups, qdisc and THP side projects (`../aegis-x/`). Option, disabled by
default.

- BPF (`taskwin.bpf.h`): hash map `aegis_classes` (tid → `struct tw_cls_rec`: tgid,
  class, cgroup v2 id, time of change), written **only** when a task's class
  changes, and erased at its exit. The hot path is not touched. Without the option, the
  verifier removes the code.
- Loader (`classexport.rs`): pins the map at `/sys/fs/bpf/aegis/classes` before attach and
  removes the pin at stop. It also writes `/run/aegis-sched/classes.json` at each
  stats interval, per task and per cgroup (number of threads of each class, cgroup
  path). Reading this file requires no privilege.
- The exported class is the classifier's (ADR 0009), before `--roles` overrides.
- Real trial (partial mode, 12 s, `synth-load interactive` with 4 threads and a busy loop):
  the 4 threads are classified `interactive`, the loop `cpu_bound`, all in the same tmux
  scope, and the exit is clean (`SCX_EXIT_UNREG`). Removal of the pin was not checked
  by hand: `/sys/fs/bpf` is not readable without root.
- Tests: `classexport::tests` (record format, grouping by cgroup), `make test`
  54/54.

## Acceptance checklist
- [x] E0: inventory, Gate A documented (fails without a driver change).
- [x] E1: attribution, Gate B passed, raw data kept, 0 ejections, `disabled` at the end.
- [x] E2: `--pack 6` promoted (ADR 0025), Gate A, 3-round campaign.
- [ ] E3: to be redone with the default BIOS (frequency fixed at 4.2 GHz during the first campaign).
- [x] Class export: code, tests, real trial.
