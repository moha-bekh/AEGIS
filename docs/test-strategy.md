# Staged test strategy (2026-11-15)

A full campaign (S1–S6 + R1–R9, 3 rounds, several configurations) takes ~1 h 30. It is now used
only for **bundle promotion**. Every idea first goes through the fast levels.

| level | tool | duration | role | decision |
|---|---|---|---|---|
| 0 reproducer | `gate-a.sh` (0/48 hogs) + the targeted case (e.g. `benchmarks/results/*-p18-host-stall/stall-host.sh`) | 2–3 min | safety, effect on the specific case | otherwise: fix it |
| 1 quick screening | `benchmarks/scripts/quick.sh [--server] --cand "FLAGS" [--cand …]` | ~2.3 min per configuration and round | up to 8 candidates against one shared default, Q1–Q6 desktop, Q8 game replay (2000 turns), Q9/Q10 service (`--server`), 2 rounds, order rotated | "worse" ⇒ drop; "≈" everywhere ⇒ drop unless targeted objective; "better" or "to confirm" ⇒ level 2 |
| 2 confirmation | `phase06.sh` + `phase09.sh --reps 1 --scheds p13s,<cand>` (without EEVDF) | ~25 min | all scenarios, 1 round | gain holds, no regression ⇒ bundle candidate |
| 3 promotion | full campaign, 3 rounds, EEVDF included | ~1 h 30 | **one bundle** of candidates, overnight or during the next development | promotion to default + ADR |

Rules:
- **Cached EEVDF reference**: `quick.sh --ref-eevdf` writes `benchmarks/reference/eevdf-quick.json`
  (same kernel, same governor, < 24 h, otherwise the column stays empty). EEVDF is re-measured in a
  campaign only at level 3.
- **Paired and alternated**: A and B run back to back in each round, and the order is reversed from
  one round to the next; the verdict looks at the sign of each per-round difference, not only the median.
- **Early stop**: a clear difference (> 30%, same sign in every round) at level 1 is enough to
  drop an idea; only close cases go further.
- **Parallel screening in VMs** for heavy ideas (several VMs at once, different
  configurations): noisier, enough to eliminate; the host loads only one scheduler at a time.
- **Do not wait**: during a measurement, develop the next lead in a worktree.
- Unchanged: ejections checked at every level (`stats.json .exit`), partial mode on the host,
  raw data kept, no script modified while it runs.

## 2026-11-20 additions (user: "optimise le temps au max sur toutes les prochaines mesures")
- Several candidates per level-1 campaign (`--cand` repeated): SERVER-03 screened 6 options in
  33 min instead of 6 × 10 min, sharing one A.
- Q8 (0 A.D. replay, first 2000 turns, + 2N hogs, ~20 s) and Q9/Q10 (SERVER-02 V4/M2, 8 s).
  Q8 at 2 rounds is noisy (default 22.9–30.7 s across campaigns): a game verdict needs
  `gaming03.sh --short --tests replay` with 3 rounds (~6 min) at level 2.
- `gaming03.sh --short`: replay of 2000 turns (~5× faster); 6000 turns only at level 3.
- Level 2 = one chained script (server02 `--reps 2`, gaming03 `--short`, phase06/phase09
  `--reps 1`, aegis vs aegis-x only) instead of 3-round campaigns with EEVDF.
