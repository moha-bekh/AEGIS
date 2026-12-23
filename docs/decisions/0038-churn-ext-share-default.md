# ADR 0038 — Churn gate measured over the scheduler's own run time, by default

- Status: accepted (2026-12-04), under the user's mandate: "go pour la correction et les 4
  sessions en autonomie", after the full ladder.

## Context
The Kyber case study (campaign 09, K4) found one case where Aegis lost to EEVDF: a remote-desktop
session beside a kernel build confined to 16 of the 24 CPUs. The p99 was 190–202 ms against
119–142 ms, made of stalls: 127–139 gaps over 50 ms per session against 1.

The diagnosis (per-thread classes and run-queue waits, KYBER-01):
- Each new `cc1` spends its first ~300 ms `unknown`, and an `unknown` task queues in LAT ahead of
  mixed work. Kyber's encoding threads are `mixed`. They waited 34–40 ms at a time during the
  build, against 0.2 ms on a saturated host.
- The FAIR-E gate (ADR 0035) exists for exactly this. It sends long `unknown` bursts to BATCH once
  unknown tasks use more than 150‰ of the machine. Here it never turned on: the share was
  computed against the **whole machine** (24 CPUs), and a build confined to 16 CPUs stays near
  140‰. A build in a container, a cpuset or on a shared host escapes the rule the same way.

## Decision
Under `--profile p10`, `--churn-ext-share` is on:
- **Base.** The unknown share is taken over the run time of all tasks Aegis ran in the 500 ms
  window, not over the machine's capacity.
- **Threshold.** `--unknown-churn-pm` defaults to **40** with this base.
- **Hysteresis.** Once on, the rule stays on until the share has been under the gate for four
  windows (2 s). A build's share swings around the threshold between jobs.

Overrides:
- `--no-churn-ext-share` restores the machine base, and then the default is 150 (ADR 0035).
- `--unknown-churn-pm 0` turns the gate off. An explicit value overrides the default.

The `--victim-young` experiment from the same investigation (preempting CPUs that run `unknown`
tasks) did not help and was removed.

## Evidence
**Kyber, FX1** (`kyber-devutils-research/campaign/09-aegis/logs/FX1-20261203T230640Z`): EEVDF,
Aegis and Aegis with the fix interleaved, 2 rounds. p99 capture → display (ms):

| case | EEVDF | Aegis + fix |
|---|---|---|
| build, 1080p, 16 threads | 122 | 64 |
| build, 8 threads | 119 | 70 |
| build, separate cgroups | 142 | 63 |
| saturated, 1440p | 188 | 198 |
| build, 1440p | 207 | 227 |
| saturated, 4 sessions | 250 | 412 |

- Stalls during the build: 5 per session, against 1 under EEVDF and 127 under Aegis.
- Build time 18.3 s against 18.1 s.
- No change on the cases Aegis already won (saturated, bursts, idle, 4 threads).
- The 4-session case has another cause; see `docs/kyber/KYBER-02.md`.

**Quick screen** `20261204T042120Z-quick`, three candidates against the default, 2 rounds:
- Q1 probe p99.9 −26% (better) for pm 40 and 80.
- Every other row is within noise, apart from Q10, which is noisy by design.
- The rule was on for 23–25 s per round, against 0 for the default.

**Full ladder**, 3 rounds, aegis against aegis + `--churn-ext-share --unknown-churn-pm 40`:

| campaign | result |
|---|---|
| FAIR matrix `20261204T044143Z-fair01` | all 15 scenarios within their spread; F7 8.3 → 8.1% |
| phase06 `20261204T050107Z` | within noise under load; idle probe p50 bimodal (see below) |
| phase09 R1–R9 `20261204T051013Z` | throughput within ±2%; R1 probe p99.9 61 → 52 µs; R7 encode 10.6 → 7.6 s |
| SERVER-02 `20261204T052901Z` | M1 p99 1.7 → 2.25 ms, not reproduced at 5 rounds (below) |
| gaming03 `20261204T054053Z` | G4 replay max turn 342 → 144 ms, turns > 50 ms 18 → 12; frame p99 +4–6% in G4/G6, 1% low within noise |

Notes on the ladder:
- **SERVER-02 at 5 rounds** (`20261204T062729Z`): M1 p99 1.8 → 1.4 ms and V5 1.6 → 1.5 ms. The
  A/A control (`20261204T063627Z`, same binary on both sides) moves M1 p99.9 from 15.8 to 22.8 ms.
- **Idle probe.** The phase06 idle probe p50 sits at either ~20 or ~121 µs from one run to the
  next. The recheck `20261204T064525Z-phase06` put the default at 121 µs in 3 of 3 rounds and the
  fix at 20–121 µs, so the row follows the machine's state, not the option. Under load the recheck
  matches the first run (2N probe p99.9 18.5 → 11.7 µs).

**Gate A** with the new default (`churn_ext_share: true`, `unknown_churn_pm: 40` in the loader's
config) at 0, 12 and 48 hogs: 0 failures (`20261204T065457Z`, `065538Z`, `065619Z`).

## Consequences
- A build, or any stream of short-lived CPU-heavy jobs, now triggers the rule even when it is
  confined to part of the machine.
- **Lightly loaded machines.** On a lightly loaded machine, the share is taken over a small total,
  so the rule turns on more easily (hackbench start, hog start-up). The rule only sends `unknown`
  tasks with an open burst of 5 ms or more to BATCH, and BATCH work still takes idle CPUs at once.
- **Cost.** One more per-CPU add in `ops.stopping`.
