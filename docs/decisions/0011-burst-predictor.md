# ADR 0011 — Burst predictor (Phase 05)

- Status: accepted (2026-11-13, start of Phase 05)

## Decision
- **Predictor**: per task, EWMA of the length of completed bursts,
  `pred ← pred + (b − pred)·α/1000` (integer arithmetic, same `tw_ewma` function as the
  classifier), initialized at the first burst. Three instances evaluated in parallel:
  α = 250, 500 and 1000 per mille ("last value", naive reference).
- **Leak-free evaluation**: at each completed burst `b`, the error is that of the prediction
  computed **before** observing `b`; then update. Exported per window (`aegis.taskwin/v2`,
  object `pred`): number of bursts scored, sum of bursts, sum of absolute errors (MAE) and
  sum of relative errors in per mille capped at 10× (MAPE; MAPE is not very meaningful for
  very short bursts, hence the cap and the MAE published alongside).
- **Use by the policy** (`aegis-sched start --predict`, disabled by default, A/B):
  1. *preemption barrier*: a latency-sensitive task whose predicted next burst
     (α 500) exceeds 2 ms does not preempt (prevents a misclassified task or one changing
     phase from interrupting compute tasks for a long run);
  2. *predicted slice*: slice = clamp(4 × predicted burst, 0.5 ms, class slice).
- Updated as events occur (no costly inference in the hot path); bounded state
  (3 × u64 per task).

## Consequences
If the prediction brings nothing measurable, the mode stays optional and experimental (roadmap).
