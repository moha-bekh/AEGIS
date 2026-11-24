# Phase 02.0 — Labeled synthetic workloads and procfs sampler

This document covers the unprivileged subset of Phase 02.0 (see `docs/phase-02-plan.md`
§4 and §6): workloads whose scheduling behavior is **known by construction**
(ground truth) and a `/proc` sampler that serves as a cross-reference for the upcoming BPF
collection. Nothing here requires root or modifies the system.

Binaries (crate `aegis-workloads`, `workloads/`):

- `synth-load`: six labeled workloads, JSON output `aegis.synth/v1`;
- `procstat-sampler`: samples `schedstat` and `status` of each thread of a PID, JSONL output
  `aegis.procstat/v1`.

Build (always through the lock, see AGENTS.md):

```sh
DEVLOCK_AGENT=<name> scripts/devlock.sh build -- cargo build --release -p aegis-workloads
```

## 1. Design

- **Common start**: all threads wait for an instant `start_ns` (CLOCK_MONOTONIC, ≈ 50 ms
  after launch) and stop at `end_ns = start_ns + duration`.
- **Work in thread CPU time**: a "200 µs" burst consumes 200 µs of
  `CLOCK_THREAD_CPUTIME_ID`, whether it is preempted or not. The amount of work is therefore
  independent of the scheduler; only the wall-clock time changes.
- **Work unit**: 1024 iterations of a fixed integer mix (`work_unit`), ≈ 2.2 µs on this
  Ryzen 9 3900X (demo: ≈ 450,000 units/s per thread at CPU share 0.98). `work_units` measures throughput; comparable between runs on the same machine,
  not between machines.
- **Determinism**: xoshiro256** PRNG seeded by SplitMix64, implemented locally (no
  dependency). Each thread `i` has its own stream `Rng::for_thread(seed, i)`. With the same seed, the
  sequence of drawn durations (periods, sleeps, bursts) is identical; the actual interleaving
  depends on the scheduler. A known-answer test pins the SplitMix64 sequence.
- **Timer slack** forced to 1 ns (like `wakeup-probe`): the measured wakeup latency reflects
  scheduling, not timer coalescing.
- **Thread names**: `synth-<kind>-<i>` (`cpu`, `int`, `slp`, `io`, `mix`, `pp`) and
  `synth-io-feed`, visible in `comm` on the `/proc` and BPF side.
- The scheduling policy is inherited (launching under `chrt -e 0` for SCHED_EXT: **reserved for
  the user**, not done here).

## 2. `synth-load`

```
synth-load <KIND> [options]      (or --kind KIND)
kinds: cpu-burn | interactive | sleepy | io-pipe | mixed | pingpong
  --threads N          worker threads (default 1; pingpong: 2, must be even), ≤ 1024
  --duration D         duration, 0 < D ≤ 600 s (default 10s)
  --seed S             u64 seed (default 1)
  --label NAME         free-form label copied into the JSON
  --work-min/--work-max D           CPU time per burst (default 50us..500us; pingpong 0..0), ≤ 1s
  --period-min/--period-max D       interactive/mixed: wakeup interval (default 1ms..16ms)
  --sleep-min/--sleep-max D         sleepy: sleep (default 50ms..200ms, min ≥ 50ms enforced)
  --rate HZ                         io-pipe: messages/s sent to each worker (default 200)
  --cpu-phase D --interactive-phase D   mixed: phase durations (default 2s / 2s)
  --first-phase cpu|interactive          mixed: initial phase (default cpu)
Durations: suffixes ns/us/ms/s (bare number = seconds). Exit code 2 on invalid argument.
```

| Kind | Behavior | Expected signature |
|---|---|---|
| `cpu-burn` | continuous work loop until `end_ns` | CPU share ≈ 1, almost no voluntary switches, involuntary switches (preemptions) |
| `interactive` | wakeup at an absolute deadline, uniform period [1, 16] ms, then burst [50, 500] µs; if the next deadline has already passed: `overruns++` and the schedule restarts | low CPU share, ≈ 1 voluntary switch per wakeup, wakeup latency = key metric |
| `sleepy` | uniform sleep [50, 200] ms then a short burst | blocked time dominates (state S), very few slices |
| `io-pipe` | each worker blocks on `read()` of a pipe; a `feeder` thread writes an 8-byte timestamp every 1/rate s (atomic write); one burst per message | blocking in state **S** (pipe, not D), ≈ rate voluntary switches/s; `wake_latency` = send→receive delay |
| `mixed` | alternates cpu-burn / interactive according to a fixed plan (`PhasePlan`) aligned on `start_ns` | **profile change** at the plan's instants; actual instants recorded per thread |
| `pingpong` | (ping, pong) pairs exchanging 1 byte over two pipes; optional burst (`--work-*`, default 0) | very frequent cross wakeups, ≈ 1 voluntary switch per round trip |

Disk variant `O_DIRECT` (state D) from §4 of the plan: **not implemented** (pipe only, state S).

### JSON output (`aegis.synth/v1`, one line on stdout)

Header fields: `schema`, `kind`, `label`, `pid`, `seed`, `policy`, `clock` (`CLOCK_MONOTONIC`),
`timer_slack_ns`, `default_timer_slack_ns`, `start_ns`, `end_ns`, `finished_ns`,
`params` (parameters relevant to the kind, durations in ns), `phase_plan` (mixed: list
`{phase,start_ns,end_ns}` in absolute ns; otherwise `null`), `threads`, `totals`
(`work_units`, `work_units_per_s`, `cpu_ns`, `roundtrips`, `messages`).

Per thread: `index`, `role` (`worker`, `feeder`, `ping`, `pong`), `tid`, `start_ns`, `end_ns`,
`cpu_ns` (thread CPU time at the end), `work_units`, `bursts`, `overruns`, `roundtrips`,
`messages`, `wake_latency` (summary `count/min/mean/p50/p90/p95/p99/p999/max` in ns or `null`),
`phase_changes` (mixed: `{t_ns, phase}` = instant at which the thread actually changed phase).

The main thread (`synth-load`) does not appear in `threads`; it only launches and
waits.

## 3. `procstat-sampler`

```
procstat-sampler --pid PID [--interval 100ms] [--duration D] [--output FILE]
  --interval D   period, 1ms..60s (bare number = milliseconds; default 100ms)
  --duration D   stop after D (default: when the process ends; ≤ 24h)
  --output FILE  JSONL destination (default stdout)
```

Read-only, unprivileged. On each tick: lists `/proc/<pid>/task`, reads for each thread
`schedstat` (`cpu_ns` = sum_exec_runtime, `rq_wait_ns` = run_delay, `timeslices` = pcount) and
`status` (`Name`, `State`, `voluntary_ctxt_switches`, `nonvoluntary_ctxt_switches`). A thread
that disappears between the listing and the read is ignored without error.

JSONL lines:

- header `{"schema":"aegis.procstat/v1","pid",…,"interval_ns","clock","start_ns"}`;
- sample `{"t_ns","tasks":[{tid,comm,state,cpu_ns,rq_wait_ns,timeslices,vol_cs,invol_cs}],"appeared":[tid…],"gone":[tid…]}`;
- end `{"event":"end","t_ns","reason":"pid_exited"|"duration","samples"}`.

The process is considered finished when `/proc/<pid>` no longer exists or only zombies
remain. On exit, an `aegis.procstat-summary/v1` summary is written to **stderr**: per tid,
last observed absolute values, first→last sample deltas and `cpu_share`.

Limits: resolution = interval; the counters of a thread that exits are only known
up to its last sample (e.g. `interactive`: 352 voluntary switches seen versus
354 declared bursts); the sampler wakes up itself (`interval` wakeups/s) and
perturbs the machine very slightly.

Typical usage:

```sh
B=target/release
$B/synth-load mixed --threads 2 --duration 10s --seed 7 > run.json &
$B/procstat-sampler --pid $! --interval 50ms --output run.jsonl 2> run.summary.json
wait
```

## 4. Test plan

- Unit tests (`cargo test -p aegis-workloads`): PRNG determinism (same seed → same
  sequence, different seeds/threads → different sequences, SplitMix64 known answer), bounds of
  `range_inclusive`; argument parsing (positional kind or `--kind`, per-kind defaults,
  16 rejected cases: threads 0/5000, duration 0/601 s, unknown option, missing value, odd
  pingpong, sleepy < 50 ms, min > max, zero period, rate 0, zero phase, invalid first phase,
  contradictory kinds); `PhasePlan` (`phase_at` at the bounds, truncated plan, tiling without gap or
  overlap, interactive start); `work_cpu_ns` consumes at least the requested CPU time;
  parsing of `schedstat`/`status`, reading its own thread; sampler arguments;
  JSON escaping.
- Short demonstration (§5).

## 5. Results

### Tests

`cargo fmt --check` clean, `cargo clippy -p aegis-workloads --all-targets -- -D warnings` with no
warning, `cargo test -p aegis-workloads`: 19 library tests + 1 test of the
`procstat-sampler` binary, all passed (0 failures).

### Demonstration (2026-11-13T13:27:15Z)

Conditions: kernel 7.2.11-arch1-1, rustc 1.99.1, sched_ext **disabled** (fair class / EEVDF),
no campaign running (devlock lock), 1-min loadavg 0.66 → 0.68. Run through
`devlock.sh build`, hence **at nice 19**: this is not a reference measurement, just a
check that the signatures separate. Each kind: `--threads 2 --duration 3s --seed 1`
(mixed: `--cpu-phase 1s --interactive-phase 1s`), sampler at 100 ms (31 samples
per run, end `pid_exited`). Values per worker thread = last procfs sample (absolute
since thread creation); latency = `synth-load` JSON. CPU share = `cpu_ns` / (end − start)
of the thread.

| Kind | Thread | CPU share | rq wait (ms) | Slices | vol_cs | invol_cs | Wakeup latency p50 / p99 (µs) | Throughput |
|---|---|---|---|---|---|---|---|---|
| cpu-burn | cpu-0 | 0.981 | 0.35 | 31 | 2 | 28 | — | 902,931 units/s (total) |
| cpu-burn | cpu-1 | 0.981 | 0.14 | 25 | 1 | 23 | — | |
| interactive | int-0 | 0.034 | 0.02 | 355 | 352 | 3 | 16.8 / 27.2 | 354 bursts |
| interactive | int-1 | 0.033 | 0.01 | 351 | 350 | 1 | 5.1 / 17.5 | 355 bursts |
| sleepy | slp-0 | 0.002 | 0.01 | 26 | 25 | 1 | 144.5 / 374.1 | 24 bursts |
| sleepy | slp-1 | 0.002 | 0.01 | 25 | 24 | 1 | 318.2 / 483.5 | 21 bursts |
| io-pipe | io-0 | 0.055 | 0.05 | 601 | 590 | 10 | 6.9 / 31.5 (send→receive) | 599 msgs |
| io-pipe | io-1 | 0.055 | 0.08 | 608 | 592 | 16 | 5.3 / 27.5 | 599 msgs |
| io-pipe | feeder | 0.002 | 0.00 | 592 | 592 | 0 | — | 1198 writes |
| mixed | mix-0 | 0.659 | 0.13 | 134 | 116 | 17 | 5.2 / 17.5 | 609,544 units/s (total) |
| mixed | mix-1 | 0.658 | 1.22 | 240 | 121 | 118 | 5.2 / 7.8 | |
| pingpong | pp-0 (ping) | 0.417 | 16.20 | 417,486 | 417,437 | 51 | — | 424,411 round trips |
| pingpong | pp-1 (pong) | 0.427 | 17.71 | 417,466 | 417,422 | 46 | — | |

`mixed` plan: cpu-burn [0, 1 s), interactive [1, 2 s), cpu-burn [2, 3 s). Actual changes
recorded (ms after `start_ns`): thread 0: 0.019 / 1000.000 / 2000.006; thread 1:
0.018 / 1000.000 / 2000.020. CPU share of mix-0 per 100 ms window (procfs): 1.00 up to
1.0 s, 0.52 on the transition window, 0.02–0.04 from 1.2 to 2.0 s (9 to 13 voluntary switches
per window), 0.51 then 1.00 from 2.2 to 3.0 s: the profile change is visible in procfs at the
sampling resolution.

Reading:

- The signatures separate clearly on just these two axes: cpu-burn (share ≈ 1, switches
  almost all involuntary), interactive/io-pipe (share 3–6%, one voluntary switch per
  wakeup/message), sleepy (share 0.2%, ≈ 8 wakeups/s), pingpong (≈ 140,000 voluntary switches/s,
  non-negligible runqueue wait: 16–18 ms cumulated over 3 s). mixed alternates between the
  cpu-burn and interactive signatures at the plan's instants.
- The wakeup latency of `sleepy` (p50 145–318 µs) is much higher than that
  of `interactive` (5–17 µs). Hypothesis **not verified**: exit from deep C-states after long
  sleeps; to be confirmed (n = 21–24 samples only).
- Not measured: behavior under contention, under SCHED_EXT/Aegis, at nice 0, repeatability
  (a single run per kind), migrations (not in these procfs files), state D.

Raw logs of the demonstration: produced outside the repository (agent scratchpad: `*.json`,
`*.jsonl`, `*.summary.json`, `env.txt`); to be archived under `benchmarks/results/` if they are to
be kept.

## 6. Acceptance checklist (subset 02.0)

- [x] six labeled workloads with seed and bounded parameters (duration ≤ 600 s, threads ≤ 1024)
- [x] JSON ground truth: kind, params, seed, tid per thread, actual phase-change instants
- [x] work counters (measurable throughput)
- [x] `procstat-sampler` JSONL, appearing/disappearing threads handled
- [x] unit tests (PRNG, arguments, phase plan), fmt + clippy with no warning
- [x] short demonstration: distinct signatures (one run, nice 19, EEVDF)
- [ ] `O_DIRECT` variant (state D) — not done
- [ ] repeated campaign / under contention / under Aegis — out of scope (privileges, campaigns)


## Addition 2026-11-13: `io-disk` (real state D)

`synth-load io-disk [--file PATH] [--file-size BYTES]`: random 4 KiB reads with
`O_DIRECT` in a data file (default `~/.cache/aegis/io-disk.dat`, 256 MiB, filled
once with incompressible pseudo-random data — btrfs `compress=zstd` stores them
uncompressed, so the reads reach the NVMe), followed by a short CPU work
(default 5–20 µs). `wake_latency` = duration of each `pread` (I/O latency).
Measured (2 threads, 5 s, EEVDF, NVMe WD SN850X): I/O p50 ≈ 54 µs; observer: 33% CPU,
66% blocked, of which **99% in state D** (`S:D = 1:99`), ~14,600 reads/s/thread; separated
from `io-pipe` (state S) on 8/10 metrics. Do not place the file on tmpfs (`O_DIRECT` refused).
