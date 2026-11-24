# Phase 10 — Independent measurement with omniscient (`omn`)

> 2026-11-14. Design note + test plan. Aegis results: **measured** (see below, campaign
> `20261114T101045Z-phase10-omn`). EEVDF dry run: see "Dry run".

## Goal

Give each headline result of Aegis (Phases 06, 08, 09) a **second source independent of
the scheduler**: `omn` (omniscient, `~/.local/bin/omn`, file capabilities `cap_bpf,cap_perfmon`,
unprivileged) measures from kernel tracepoints and PMU counters, without reading anything
from Aegis or from our probes.

## Method

- Each run is **launched by omn**, in two parallel sessions that each follow their whole process
  tree (eBPF program on `sched_process_fork`, inherited PMU counters):
  **A** = application tree (stress-ng hogs, make + compilers, ffmpeg, hackbench),
  **B** = measured tree (probe, interactive synth-load). Reason: `sched.slices` does not filter in
  the kernel; with a single tree, all hackbench context switches go through the ring buffer (first
  dry run: 226,016 slices lost in R5, probe included). With two trees, B lost
  no event.
- omn itself stays in the fair class; only the launched tree switches to `SCHED_EXT` (`chrt -e 0`,
  inherited) under Aegis, as in Phase 06/09. **Same omn session for all schedulers.**
- Queries (one session, one window, one launch):

| label | source | mode / emit | what it gives |
|---|---|---|---|
| `runqlat` | `sched.runqlat` | trace, `summary@comm`, `hist@comm` | queue wait (kernel `sched_info`) per task name; log2 histogram on the kernel side (percentiles = bucket bounds, exact mean); mean `wake_to_run` of the tree |
| `lat` (B only) | `sched.slices` | trace, `raw` | one slice per on-CPU pass of the probe and of the interactive threads: `wake_ns` (wakeup/preemption → on CPU, exact) and `queue_ns` |
| `migrations` | `sched.migrations` | trace, `summary@comm` | migrations per task name |
| `ctxsw`, `llc`, `ipc`, `insn` | `cpu.context_switches`, `cpu.cache_misses`, `cpu.ipc`, `cpu.instructions` | count, `summary` | per tree (A and B separate); LLC reported as misses / 1000 instructions (B in S6 = cache of the interactive threads alone) |

- Scenarios (N = nproc): S1 probe 1 ms + 2N hogs; S2 8 interactive + N hogs; S6 same with
  `--touch-kb 2048`; R1 `make -j2N kernel/ mm/ fs/` + interactive + probe; R7 `make -jN` + ffmpeg
  + interactive + probe; R5 hackbench `-g 24 -l 15000` + probe. Durations: 10 s (S*), 15 s of
  probe/interactive in R*.
- Schedulers: EEVDF, P04, P08v; 3 rounds, rotated order; start/stop identical to
  `phase09.sh`; `stats.json` copied before/after stop (field `.exit`: ejection by the
  watchdog or not).

## Running

```sh
# dry run (no scheduler, no sudo, short durations)
DEVLOCK_AGENT=<name> scripts/devlock.sh build -- benchmarks/scripts/phase10-omn.sh --dry-eevdf
# campaign (main agent)
scripts/devlock.sh bench -- benchmarks/scripts/phase10-omn.sh
benchmarks/scripts/phase10-omn-report.py benchmarks/results/<UTC>-phase10-omn
```

## Known limits

- **Observer effect**: `sched.runqlat` and `sched.slices` run an eBPF program at each
  context switch of the followed trees (and the `sched_switch` programs see all of the machine's
  context switches go by in order to decide). omn reports ~9% speedup of a contended
  workload. **No throughput comparison** from this campaign.
- **R5 (hackbench): `A.runqlat` loses waits** (kernel histogram table saturated by
  ~960 tasks × 24 CPUs × buckets: 274,813 losses in the 2,000-loop run). The "application"
  histogram of R5 is therefore incomplete; the probe (B) is not affected. The report lists it
  under "Integrity".
- The cost "in the target" is not measured (`kernel.bpf_stats_enabled=0`; setting it to 1 is
  allowed for the main agent if this figure is wanted; it must then be identical for all).
- omn stays in the fair class: in partial mode, its threads run before the `SCHED_EXT` tasks
  (under EEVDF they compete fairly). Their CPU usage is low (see the cost table)
  but the asymmetry exists.
- `runqlat`: percentiles within a factor of 2; a wait on an idle CPU counts as 0 (the kernel does not
  count the idle exit). The latency figure comparable to the probe is `lat` (`wake_ns`).
- The probe measures deadline → resumption in user space; omn `wake_ns` measures
  `sched_wakeup` → `sched_switch`: same ranking expected, different absolute values.
- Volume: omn's `results.json` compressed (gzip) after each run; B ≈ 0.2–0.6 MB for 3 s,
  so ~1–3 MB per full run, ~100 MB for the campaign (not necessarily to be versioned).
- "omn CPU / tree CPU" for B is relative to the probe's CPU (tiny): read the ms.

## Dry run (EEVDF only, 2026-11-14)

`benchmarks/results/20261114T093606Z-phase10-omn-dry/` (worktree `AEGIS-omn`), via
`devlock.sh build`, short durations (S* 3 s, probe 3 s in R*, hackbench 2,000 loops, R1/R7 complete),
1 round. 6 runs, omn A/B rc=0, applications rc=0, B without loss. Excerpts (EEVDF, 1 run each, short
run, **not a result**):

| scenario | probe/synth (Aegis tool) p99 | omn `wake` p99 (same run) |
|---|---|---|
| S1 probe + 48 hogs | 1,684 µs | 1,667 µs |
| S2 interactive + 24 hogs | 1,308 µs | 1,389 µs |
| R1 probe / interactive | 2,371 / 3,817 µs | 2,341 / 3,893 µs |
| R7 probe / interactive | 2,543 / 3,841 µs | 2,536 / 3,992 µs |

The tails agree within a few %; the medians differ by construction (probe 17–27 µs,
omn 2.6–4.4 µs: the probe includes timer expiry and the return to user space).

## Acceptance checklist

- [ ] full campaign: 3 rounds × 3 schedulers × 6 scenarios = 54 runs, omn rc=0, app rc=0
- [ ] no ejection (`.exit.kind_name == SCX_EXIT_UNREG`)
- [ ] `sched_ext` `disabled` at the end
- [ ] omn losses zero or reported in the report
- [ ] probe/synth vs omn cross-check table: same ranking of schedulers

## Run of 2026-11-14 (`20261114T093938Z-phase10-omn`) — interrupted

- Round 1 complete for EEVDF, P04, P08v, P10; round 2 interrupted during P04 (Claude Code stopped the
  command, low system memory). The P04 loader remained active after the interruption: stopped
  by hand (`aegis-sched stop`), `disabled` state checked. Partial data (29 runs): `report.md`.
- The raw archives `results.json.gz` > 1 MB (42 MB) stay on the machine, not committed
  (`.gitignore` of the directory).
- **Method observation**: under omn, the S1 probe at 2N gives p99 ≈ 600 µs for Aegis and 1.6 ms
  for EEVDF, versus ~7 µs without omn for both: the tracing (and omn's threads, in the fair class
  hence prioritized over `SCHED_EXT` in partial mode) strongly perturbs absolute latencies.
  The omn figures therefore serve for the **ordering** between schedulers, not for absolute values.
- Observed ordering (1 round): P10 has the lowest tails in S1, S2, S6, R1 and R5; P04 in
  R7; EEVDF has the lowest medians everywhere — same ranking as our own tools.

## Full run of 2026-11-14 (`20261114T101045Z-phase10-omn`)

EEVDF, P08v, P10 × S1, S2, S6, R1, R7, R5 × 3 rounds (54 runs, omn rc 0 everywhere, no ejection;
raw archives > 1 MB not committed). Wakeup latency as seen by omn (`sched.slices`, exact),
median [min..max]:

| scenario | EEVDF p99 | P08v p99 | P10 p99 |
|---|---|---|---|
| S1 probe (2N hogs) | 1,434 µs | 675 | **264** [264..264] |
| S2 interactive | 1,335 | 502 | **265** |
| S6 interactive (cache) | 1,427 | 516 | **266** |
| R1 build: probe / interactive | 2,085 / 3,961 | 346 / 324 | **248 / 197** |
| R7 desktop: probe / interactive | 1,970 / 4,054 | 350 / 335 | **244 / 215** |
| R5 hackbench: probe | **5,903** | 16,007 | 7,417 |

- **Confirmed by an independent source**: P10 has the lowest tails everywhere except
  hackbench; EEVDF has the lowest medians everywhere (≈ 2.6–4.5 µs versus 3.8–10 µs).
- **Disagreement to report**: under hackbench, our tools give P10 ≈ EEVDF at p99 (2.6 versus
  2.8 ms, without omn); under omn, EEVDF is better (5.9 versus 7.4 ms). The tracing alters this
  workload (omn reports it); cautious conclusion: P10 ≈ EEVDF within a factor of 1.3 on this case.
- **New, invisible with our tools**: Aegis **migrates much more** than EEVDF. Hogs in S1:
  1,500–1,750 migrations/s versus 98; R1 build: 2,000 (P10) and 9,500 (P08v) versus 215;
  interactive threads: ~30/s versus ~1/s. LLC misses per instruction of the measured tasks
  are a bit higher (S6: 6.4 versus 6.0; R1: 3.6 versus 3.2), application IPC is
  identical (1.29). The S6 cache traversal is the slowest under P10 (48 µs versus 42 for P08v and
  37 for EEVDF). **Next direction: reduce migrations** (the shared queue sends tasks back to
  any CPU).
