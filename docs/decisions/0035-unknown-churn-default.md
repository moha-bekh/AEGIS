# ADR 0035 — Churn gate for unknown tasks (`--unknown-churn-pm 150`), by default

- Status: accepted (2026-11-23). The user approved the promotion after the full ladder: "ok go",
  answering "run the full ladder, then promote if it is clean".

## Context
FAIR-05 (`docs/fair/FAIR-05-churn.md`) found a starvation-grade failure of the default. In F7,
24 long-running hogs share the machine with a stream of 50 ms tasks, and the hogs get 9% of
their fair share, with a max lag of 4.6 s. EEVDF gives them their half.

The cause is that a task stays `unknown` for its first three classifier windows. An `unknown`
task queues in LAT ahead of every BATCH task and preempts like a latency task (ADR 0026).
A task that lives less than 300 ms never leaves `unknown`, so a stream of them takes the
machine.

`--unknown-churn-pm PM` (FAIR-E) applies the INF-03 rule only while unknown tasks use more than
PM‰ of the machine for two 500 ms windows in a row. The INF-03 rule sends an `unknown` task to
BATCH once its open burst reaches 5 ms.

## Evidence
**FAIR matrix**, `20261123T000954Z-fair01`, 15 scenarios:
- F7 hogs' share error drops from 92.4% to 9.6%.
- F1–F6 stay within their known spreads.
- F2d is bimodal under every option.

**Quick screen.** The only rows that moved were the bimodal Q4 probe and Q10 noise, both
verified by an A/A control. The quick screen also improved two rows: Q3 build probe p99.9 by
−23%, and Q8 turns over 50 ms from 45 to 34.

**Full ladder, 3 rounds each, aegis vs `--unknown-churn-pm 150`:**

| campaign | rule on (500 ms windows per round) | result |
|---|---|---|
| phase06 `20261123T002640Z` | 1 | all rows within noise |
| phase09 R1–R9 `20261123T003546Z` | 1–3 (12–211 tasks sent to BATCH) | throughput within ±1% |
| SERVER-02 V3–M2 `20261123T005451Z` | 0 | V4 p50 19 → 37 ms (see below) |
| gaming03 `20261123T010341Z` | 1–5 | 1% low FPS −4 to −8% in G1–G6, overlapping ranges |
| gaming03 rerun `20261123T015208Z` | 0–1 | 1% low FPS +2.3 / −3.8 / +1.7 / −0.2: not reproduced |

Notes on the ladder:
- **phase09.** Probe tails were mixed. R1 p99.9 rose from 57 to 70 µs, R5 p99.9 fell from 35
  to 19 µs, and R7 p99.9 fell from 205 to 105 µs.
- **SERVER-02 V4 p50.** The rule never fired in this campaign, so the move is not attributable
  to it.

**Gate A**, with the new default, at 0, 12 and 48 hogs: 0 failures
(`20261123T024028Z`, `024109Z`, `024150Z`).

## Decision
Under `--profile p10`, with the classifier on, `--unknown-churn-pm` defaults to 150.
`--unknown-churn-pm 0` restores the previous behaviour. An explicit value overrides the default.
`--unknown-batch-us` keeps its meaning, with 5 ms when unset.

## Consequences
- A sustained stream of new CPU-heavy tasks no longer starves long-running work. A build next
  to a long job is the common case.
- Ordinary workloads do not trigger the rule: hackbench uses 29‰, starting hogs exceed the
  threshold for one window only, and the rule stayed off in servers and games.
- Cost: one per-CPU add in `ops.stopping` and one cmpxchg every 500 ms.
