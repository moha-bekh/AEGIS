# LAT wait bound independent of CONFIG_HZ (`--lat-timer-us`)

Status: implemented (opt-in, disabled by default), validated in VMs (Arch HZ=1000, Debian sid HZ=250,
4 and 8 vCPUs, 5 repetitions; compatibility 6.12 / 6.18 / 6.19). **Not measured on the host**:
A/B campaign to be done by the main agent (see "Recommended host A/B").

## Problem

Mechanism E (ADR 0010 r1, `aegis_tick`): a latency-class (or `unknown`) task that could not
preempt (no free `cpu_bound` victim, or class still unknown) waits in `LAT_DSQ`.
At each tick, if LAT is not empty and the current task is not latency-class, its
slice is set to zero and dispatch serves LAT. The wait is thus bounded by **one tick**:
1 ms at HZ=1000 (host), 4 ms at HZ=250, 3.3 ms at HZ=300. The VM matrix (docs/vm-matrix.md)
showed it: in S2 (8 interactive threads + N hogs), Aegis's advantage disappears on Debian sid
(HZ=250) and shrinks on Gentoo (HZ=300).

## Design

Option `aegis-sched start --lat-timer-us N` (N = 0: disabled, default; otherwise N ∈ [50, 20000] µs,
`adaptive` policy only). Rodata `lat_timer_ns`. Mechanism E stays active and unchanged;
the timer is added on top.

- **Arming**: in `enqueue_adaptive`, after an insertion into `LAT_DSQ` (thus without
  successful preemption), `lat_timer_arm()` starts a single global `bpf_timer` at
  `now + N` if it is not already armed (`lat_timer_armed`, CAS 0→1). No storm: at most one
  pending timer for the whole scheduler; a `bpf_timer_start` failure resets the flag to 0
  and increments `lat_timer_err`.
- **Callback** (`lat_timer_cb`): resets `lat_timer_armed` to 0; reads `scx_bpf_dsq_nr_queued(LAT_DSQ)`
  (≤ 0: served in time, or scheduler detached → `-ENODEV`, nothing to do); then walks the CPUs
  round-robin (`lat_timer_rr`) and sends `scx_bpf_kick_cpu(cpu, SCX_KICK_PREEMPT)` to **one CPU
  per waiting task**, among those whose `cpu_ctxs[cpu].cls` is `cpu_bound` or `mixed` and with no
  preemption reservation in progress (`reserved`). The targeted CPU's current task loses its
  slice and the CPU reschedules; its dispatch serves LAT first.
- **Re-arming**: only if at least one CPU was kicked (kicks are asynchronous, we
  re-check one period later as long as LAT is waiting). If no CPU is eligible (all in
  latency class / `unknown`, or busy with fair tasks in partial mode), we do not re-arm:
  the next insertion into LAT will re-arm, and E (tick) remains the safety net.
- **Why not the `reserved` reservation**: setting it would trigger `victim-local` in
  `stopping()` (the victim reinserted into the CPU's local DSQ, which would then no longer go through
  dispatch and would not serve LAT). As for E, the interrupted task goes back to BATCH.
- **Verifier**: the loop state (remaining kick counter `lat_timer_left`, round-robin
  position) is in global variables; a version with a precise local counter was rejected
  on 7.2 (`The sequence of 8193 jumps is too complex`, `-E2BIG`, raw log in
  `vm/results/20261114T073320Z-lat-timer-smoke/`). Since the callback is unique (a single timer,
  re-armed only after the flag is reset to 0), these globals are not shared in practice;
  a race would only change the number of CPUs kicked.
- Initialization in `aegis_init` (sleepable): `bpf_timer_init(CLOCK_MONOTONIC)` then
  `bpf_timer_set_callback`, only if `adaptive && lat_timer_ns`; failure → `scx_bpf_error`.
  No `BPF_F_TIMER_CPU_PIN` (no reason to bind the timer to the inserting CPU, often busy).

### Kernel references (full tree `~/.cache/aegis/apps/linux-7.2.11`)

- `kernel/bpf/helpers.c:1351`: `hrtimer_setup(..., HRTIMER_MODE_REL_SOFT)` — a
  `bpf_timer` callback runs in **softirq** (`bpf_timer_cb`, helpers.c:1183-1213).
- `helpers.c:1393-1408`: accepted clocks `CLOCK_MONOTONIC`, `CLOCK_REALTIME`, `CLOCK_BOOTTIME`.
- `helpers.c:1515-1518` + `1520-1556`: `bpf_timer_start` called with IRQs masked (the case of `ops.enqueue`,
  under the rq lock) is **deferred through an irq_work** (`bpf_async_schedule_op`, helpers.c:1459);
  from the callback (softirq, IRQs enabled) it calls `hrtimer_start` directly. Accepted
  flags: `BPF_F_TIMER_ABS`, `BPF_F_TIMER_CPU_PIN` (helpers.c:1525, 1537;
  `include/uapi/linux/bpf.h:7694-7695`).
- `kernel/sched/ext/ext.c:9643-9651`: `scx_bpf_kick_cpu`; `ext.c:9621`: `SCX_KICK_PREEMPT`
  marks the CPU in `cpus_to_preempt`; `kick_one_cpu` (ext.c:8531-8575) sets
  `rq->curr->scx.slice = 0` if the current task is sched_ext (8551-8552) then `resched_curr`
  (8565); nothing if the CPU runs a higher class (8548-8549, 8566-8568).
- `ext.c:10684-10689`: `scx_bpf_kick_cpu` and `scx_bpf_dsq_nr_queued` are in
  `scx_kfunc_ids_any`; the context filter allows them from any SCX struct_ops program
  (`ext.c:10887`), hence also from a timer callback (subprogram of the `aegis_init` program).
  `scx_prog_sched(aux)` (`kernel/sched/ext/internal.h:1720`) finds the scheduler via the
  struct_ops associated with the program.
- 6.12 (`linux-6.12.63/kernel/sched/ext.c:6619, 6679, 7296-7298`): same kfuncs in
  `scx_kfunc_ids_any`, without an implicit argument; load verified in a VM (NixOS 6.12.63, below).

### Counters and invariant

New counters (`scheduler/bpf/intf.h`, names generated by build.rs): `lat_timer_arm`,
`lat_timer_fire`, `lat_timer_kick`, `lat_timer_err`. Invariant `lat_timer_fire_le_arm`
(informational): `fire ≤ arm` and `err == 0`. All stay at 0 without the option (checked in VM).

## Test plan

1. `make test` (39 checks) and `cargo clippy --all-targets -- -D warnings`; unit tests
   added: bounds of `--lat-timer-us` (49 µs, 20,000,001 ns, `simple` policy rejected;
   50 µs, 250 µs, 20 ms accepted), detection of `fire > arm`.
2. VM (distroproof, each distribution's kernel, **partial** mode, root in the guest):
   `vm/lat-timer.toml`, `vm/lat-timer-guest.sh`, `vm/run-lat-timer.sh`, `vm/lat-timer-summary.py`.
   Configurations interleaved at each repetition: `eevdf`, `p08v`
   (`--policy adaptive --no-class-slices --fast-select --victim-local`), `p08v-t250`, `p08v-t500`
   (+ `--lat-timer-us 250|500`). Scenarios identical to the matrix: S1 (wakeup-probe 1 ms ± 1 ms,
   0 / N / 2N hogs), S2 (synth-load interactive 8 threads + N hogs); 6 s per measurement;
   **5 repetitions**; stress-ng hogs.
3. Host: not done (forbidden to the sub-agent); see the recommendation.

## VM results

Values: median [min..max] over 5 repetitions. S2: wakeup latency p99 (median of the 8
threads), µs. S1: wakeup-probe p99, µs. Hogs throughput: stress-ng bogo-ops/s (S2).
Raw outputs: `vm/results/20261114T073806Z-lat-timer-c4/`, `vm/results/20261114T074918Z-lat-timer-c8/`
(`summary.md`, `collect/<target>/out/raw/`, `aegis-stats.json` per configuration and repetition,
`worktree.diff` = exact state of the measured code).

### S2 (8 interactive + N hogs) — p99 µs

| target | HZ | eevdf | p08v | p08v + timer 250 µs | p08v + timer 500 µs |
|---|---|---|---|---|---|
| arch-c4 | 1000 | 1,698 [1,614..1,814] | 625 [577..642] | **269** [268..269] | 515 [496..516] |
| arch-c8 | 1000 | 1,371 [1,164..1,552] | 619 [594..637] | **273** [271..273] | 499 [489..515] |
| debian-sid-c4 | 250 | 1,962 [1,949..1,988] | 2,627 [2,608..2,641] | **268** [267..269] | 517 [517..518] |
| debian-sid-c8 | 250 | 2,548 [2,538..2,579] | 2,687 [2,675..2,696] | **272** [272..273] | 522 [519..524] |

The S2 p99 becomes ≈ timer period + ~20 µs, **identical at HZ=250 and HZ=1000** (the tail of the
S2 distribution is precisely the wait in LAT). At HZ=250, P08v goes from worse than EEVDF to
7–9× better. At HZ=1000, the 250 µs timer improves P08v further (625 → 269 µs); 500 µs brings
little at HZ=1000 (625 → 515) since the tick already bounds at 1 ms. S2 p50 unchanged (4.4–6.5 µs everywhere).

### S1 (wakeup-probe) — p99 µs, 0 / N / 2N hogs

| target | eevdf | p08v | p08v-t250 | p08v-t500 |
|---|---|---|---|---|
| arch-c4 | 19 / 8.6 / 9 | 27 / 8.4 / 7.9 | 22 / 8.4 / 8.5 | 21 / 8.5 / 8.2 |
| arch-c8 | 27 / 9 / 8.8 | 29 / 9 / 11 | 28 / 10 / 10 | 28 / 10 / 10 |
| debian-sid-c4 | 18 / 8.4 / 12 | 21 / 7.2 / 7.1 | 26 / 7.2 / 8.0 | 26 / 7.4 / 7.3 |
| debian-sid-c8 | 26 / 7.7 / 10 | 27 / 10 / 9 | 27 / 8.6 / 9 | 26 / 8.2 / 8.5 |

(medians; ranges in the `summary.md` files). No effect: the probe, the only interactive thread, always
preempts a victim; the timer only matters when there is a wait. The differences (a few µs) are at
the level of virtualization noise (one isolated value at 130 µs on debian-sid-c4 t500, 0 hogs).

### Hogs throughput (S2) and cost

| target | eevdf | p08v | p08v-t250 | p08v-t500 |
|---|---|---|---|---|
| arch-c4 | 13,263 | 13,253 | 13,258 | 13,257 |
| arch-c8 | 24,417 | 24,637 | 23,973 [22,802..24,918] | 24,152 |
| debian-sid-c4 | 13,123 | 13,113 | 13,102 | 13,115 |
| debian-sid-c8 | 23,951 | 24,378 | 24,367 | 24,234 |

No measurable difference at 4 vCPUs (< 0.1 %). At 8 vCPUs, arch-c8 t250 has a median −2.7 % but
overlapping ranges (EEVDF varies from 23,842 to 26,725 on the same target): not interpretable
in a VM. Mechanism cost (cumulative counters over a full configuration, ~40 s: S1 ×3 + S2):
1,100–1,330 firings and 300–600 kicks, i.e. ~30 firings/s; `lat_timer_err = 0`
everywhere; `tick_bound` decreases (e.g. debian-sid-c4 1,177 → 470) because the timer serves LAT before the tick.
The invariant `slice_ns_le_run_ns` (informational, expected under the adaptive policy, see counters.rs)
is the only one reported, with and without the timer.

### Kernel compatibility

`vm/results/20261114T080048Z-lat-timer-compat/`: 3 repetitions, `eevdf` / `p08v` / `p08v-t250`,
4 vCPUs. The 3 kernels load the object (verifier OK, CO-RE from 7.2), run and detach
cleanly (`disabled`) across the 9 starts; the timer arms and fires (`fire = arm`, `err = 0`).

| target | kernel | HZ | hogs | S2 p99 eevdf | S2 p99 p08v | S2 p99 p08v-t250 |
|---|---|---|---|---|---|---|
| fedora-previous-c4 | 6.19.10 | 1000 | stress-ng | 2,291 [2,237..2,337] | 591 [576..597] | **264** [263..264] |
| gentoo-c4 | 6.18.62 | 300 | synth | 3,113 [3,064..3,138] | 1,992 [1,969..2,064] | **263** [263..263] |
| nixos-c4 | 6.12.63 | 1000 | synth | 2,170 [2,162..2,212] | 14,191 [12,869..14,293] | 15,339 [15,333..15,957] |

Gentoo (HZ=300) confirms the independence from HZ. **NixOS 6.12**: the S2 regression already
seen in the matrix (~14 ms) is **not** fixed by the timer (although it fires and kicks
~520 times): these 14 ms waits are therefore not (only) waits in LAT that a kick can bound;
the cause is outside the scope of this work (6.12 diagnosis carried out separately). S1 unchanged
everywhere; hogs throughput identical to within < 0.2 %.

## Limits

- **VM only**: vCPUs scheduled by the host, two VMs in parallel. The S2 differences are
  nonetheless far above noise (disjoint ranges, ×2 to ×10).
- **Partial mode only** tested. In switch-all, the callback (softirq) can be deferred to
  `ksoftirqd`, which is then scheduled by Aegis itself: not tested.
- Only targets CPUs whose task is `cpu_bound` or `mixed`: while the
  classifier is learning (`unknown` tasks), or if the CPUs run fair tasks (partial mode), nothing
  is kicked and E (tick) remains the bound.
- **Risk of a preemption storm under heavy IPC** (hackbench): if LAT is never empty,
  the timer re-arms continuously, i.e. up to `nr_waiters` kicks every N µs (4,000 cycles/s at
  250 µs). Phase 09 showed that hackbench is sensitive to preemptions (`--victim-local-guard`,
  21 s → 109 s). Not measured: this is the first thing to check on the host (R5).
- `cls` is read without a lock (like `try_claim`): a kick can hit a CPU that has just switched
  tasks; cost: one interrupted slice, never correctness.
- The bound obtained is N + softirq latency + kick latency (irq_work, IPI), not exactly N
  (~+20 µs observed in VM).

## Recommended host A/B (main agent)

1. Add to `benchmarks/scripts/phase06.sh` and `phase09.sh` a configuration
   `p08vt` = `p08v` + `--lat-timer-us 250` (same `sudo -n "$A" start ...` line as `p08v`,
   identical stop; check that the sudoers rule covers the extra option).
2. Latency campaign: `benchmarks/scripts/phase06.sh --scheds eevdf,p08v,p08vt` (S2 interactive +
   hogs and wakeup-probe), ≥ 3 repetitions, rotated order. Expected at HZ=1000: S2 p99 from ~0.6 ms to
   ~0.27 ms; S1 unchanged.
3. Application campaign: `benchmarks/scripts/phase09.sh --scheds eevdf,p08v,p08vt --only R5,R1,R7 --reps 3`.
   **Blocking criterion: R5 (hackbench)** — duration and `lat_timer_kick`/`preempt_wake` counters
   from `stats.json`; if the R5 duration degrades clearly, try `--lat-timer-us 500` or limit
   to one kick per firing before any adoption.
4. If both campaigns are favorable: consider `--lat-timer-us 250` in the recommended
   P08v configuration (ADR 0010 r2), always possible to disable.

## Acceptance checklist

- [x] Opt-in option, default 0 = unchanged behavior (counters at 0 without the option, in VM).
- [x] Verifier 7.2 (Arch 7.2.11, Debian 7.2.15), 6.19.10, 6.18.62, 6.12.63: load and timer OK.
- [ ] NixOS 6.12 S2 regression: not fixed by the timer (separate problem).
- [x] A single pending timer; re-arming only while LAT is waiting and a CPU was kicked.
- [x] Counters + invariant; `make test` 39/39, clippy `-D warnings`.
- [x] VM: HZ=250 and HZ=1000, 4 and 8 vCPUs, 5 repetitions, median [min..max].
- [ ] A/B on the host (main agent), including hackbench (R5).
