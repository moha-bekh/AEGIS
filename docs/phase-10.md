# Phase 10 — P10: LAT timer, bounded queue head, 6.12 fix: report

> 2026-11-14. Parallel work: main agent (hackbench), two sub-agents in VMs (high-resolution
> timer: `docs/lat-timer.md`; NixOS 6.12 regression: `docs/nixos-6.12.md`).
> Validation on the host: Gate A (0/12/48 hogs, 0 failures, `20261114T0842*`/`0843*`), synthetic
> campaign `20261114T084401Z-phase06` (96 runs) and real applications
> `20261114T090425Z-phase09` (63 runs), 3 rounds, rotated order, no ejection (all exits
> `SCX_EXIT_UNREG`).

## P10

`--policy adaptive --no-class-slices --fast-select --victim-local --lat-timer-us 250 --clamp-head-pm 30`
= P08v +:
- **LAT timer** (`--lat-timer-us 250`, sub-agent): a single `bpf_timer`; as long as `LAT` has
  waiting tasks, it preempts (`SCX_KICK_PREEMPT`) a CPU running a CPU-bound task.
  The wait no longer depends on `CONFIG_HZ` (bound E = one tick).
- **bounded queue head** (`--clamp-head-pm 30`): a task that has slept and whose CPU share
  (classifier `e_cpu`) is ≤ 3% is inserted at the level of the queue head instead of behind
  the whole queue. Diagnosis by walking the DSQ: the probe arrived at the head 90% of the time and
  behind ≥ 400 tasks 9% of the time, because `vtime_now` (a max) jumps. **Without a bound, this
  rule starved hackbench until ejection by the sched_ext watchdog** (`SCX_EXIT_ERROR_STALL`,
  a task not run for 6.8 s; the system went back to EEVDF on its own): the bound limits the
  load that jumps the queue to the tasks' own (low) consumption.
- **6.12 workaround** (sub-agent, active only on the affected kernels): on 6.12–6.18.18
  and 6.19.0–6.19.8, `SCX_ENQ_PREEMPT` (bit 32) is truncated to `int` during a remote insertion
  (kernel bug fixed upstream by 57ccf5ccdc56); Aegis follows the insertion with a
  `SCX_KICK_PREEMPT`. In a VM, NixOS 6.12: interactive p99 15 ms → 0.6 ms.

## Results on the host (median [min..max], 3 rounds)

| measure | EEVDF | P04 | P08v | **P10** |
|---|---|---|---|---|
| probe p50, 2N | **4.98** | 6.56 | 5.37 | 5.35 µs |
| probe p99 / p99.9, 2N | 6.99 / 2,072 | 9.28 / 16.9 | 7.38 / 10.7 | **7.0 / 9.9** µs |
| interactive p99, + N | 1,138 | 441 | 435 | **266** µs [265.6..266.0] |
| bursts p99, + N | 1,121 | 464 | 446 | **266** µs |
| warm cache p99, + N | 1,099 | 431 | 427 | **266** µs |
| disk reads /s; I/O p99 | 40,306; 1,347 | 51,395; 90 | 52,399; **89** | **53,026**; 97 µs |
| Jain fairness, 2N | 0.993 | 1.000 | 0.991 | 0.987 |
| hogs throughput | — | — | — | all within noise |
| R1 build | 29.1 s | — | 29.9 | **27.6 s** |
| R1 interactive p99 | 3,941 | — | 247 | **175** µs |
| R5 hackbench | **19.1 s** | (205) | 20.7 | 21.1 s |
| R5 probe p99 / p99.9 | 2,814 / **8,385** | — | 14,827 / 16,947 | **2,619** / 11,993 µs |
| R7 desktop: interactive p99 | 4,118 | — | 302 | **189** µs |
| R7 desktop: encoding | 16.2 s | — | **11.3** | 12.4 s |
| R6 SQLite tx/s | 616 | — | 838 | 836 |

Reading:
- The timer brings all interactive tails down to **≈ 266 µs** (250 µs + ~16 µs), with almost
  zero spread from one round to the next; no throughput loss.
- **hackbench**: the probe matches EEVDF at p99 (2.6 versus 2.8 ms) instead of 14.8 ms; the p99.9
  remains higher (12 versus 8.4 ms); hackbench +10% duration.
- Small costs: fairness 0.987 (EEVDF 0.993), I/O p99 97 µs instead of 89, desktop probe p99.9
  139 µs instead of 62 (still 20× better than EEVDF).
- R1 build −5% relative to EEVDF (within the 10% noise band, but 3/3 rounds
  faster).

## Conclusion

**P10 is the best measured configuration.** It keeps all of Aegis's tail gains, divides
P08v's interactive tails by a further 1.6, catches up with EEVDF on the only case where Aegis was
behind (probe under hackbench, p99) and no longer depends on HZ. (The binary's default
became P10 on 2026-11-14, ADR 0013; then ADR 0015 and 0016.)

## Remaining
- hackbench: probe p99.9 (12 versus 8.4 ms) and duration +10%.
- Independent verification campaign with omniscient (`omn`), in preparation.
