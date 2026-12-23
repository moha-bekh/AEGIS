# ADR 0036 — Gated latency cap and exact nice weights, by default

- Status: accepted (2026-11-23), under the user's mandate: "ok go" for the F4c fix and nice 19,
  then "tu peux avancer en autonomie pour tout faire".

## Context
Two default-Aegis fairness failures remained after FAIR-05 (`docs/fair/FAIR-06-latgate.md`):

1. **Latency-class hogs.** Tasks running 90–95% of the time with frequent short sleeps keep the
   latency class and starve CPU hogs.
   - Share error: 79% in F4, 51–73% in F4c (EEVDF 7.9%).
   - The fix, `--lat-cpu-cap 800`, cost the mixed-tenant server when always on (V5 p99.9 15 → 37 ms
     over 5 rounds).
2. **Rounded nice weights.** sched_ext's rounded `p->scx.weight` gives nice 19 1% instead of 1.46%.
   - Share error: 27.8% in F2b and 42.5% in F2c (EEVDF 10.7% and 6.8%).

## Decision
Under `--profile p10`:
- **Latency cap.** `--lat-cpu-cap` defaults to 800 and `--lat-cap-gate-pm` to 250. The cap applies
  only while latency-class tasks above it use more than 25% of the machine for two 500 ms windows
  in a row.
  - `--lat-cpu-cap 0` turns the cap off.
  - `--lat-cap-gate-pm 0` makes it always on.
  - Explicit values override the defaults.
- **Nice weights.** `--exact-nice` is on: vtime is charged with the kernel's
  `sched_prio_to_weight`, read from `static_prio`. `--no-exact-nice` restores `p->scx.weight`.

## Evidence
**Gated cap**, share error:

| scenario | before | after |
|---|---|---|
| F4 | 79% | 20% |
| F4c | 73% | 6.3% |

- It is better than the always-on cap on F4c (16.6%).
- The cap never fired in any quick, phase06, phase09, SERVER-02 or gaming03 row.
- SERVER-02 V5 and M2 at 5 rounds: noise, confirmed by an A/A control.

**Exact nice**, share error:

| scenario | before | after |
|---|---|---|
| F2b | 27.8% | 1.5% |
| F2c | 42.5% | 4.1% |

- It is better than EEVDF on both rows.
- It is identical at nice 0, so no regression row can move.

**Full ladder, both options:**
- phase06 `20261123T065327Z`, phase09 R1–R9 `070233Z`, SERVER-02 `072140Z`, gaming03 `073030Z`:
  within noise.
- Gate A at 0, 12 and 48 hogs with the new default: 0 failures (`081929Z`, `082010Z`, `082050Z`).

## Consequences
- **Costs.** The latency cap acts only on machine-wide monopolies by latency-class hogs. The
  accounting adds one more per-CPU add in `ops.stopping`.
- **Niced background work.** nice 15–19 tasks get the share the fair class gives them: about 46%
  more for nice 19, compared with before.
- **Open.** F2d (whole machine, nice 0/5/19) stays bimodal: a second, placement-related cause.

## Addendum (same day): hysteresis
The full fairness matrix with the new default showed F4c flapping: 20% and 38% in two rounds, with
the gate on for 8–22 of ~48 windows. Two fixes:
- the gate now turns off only after 6 cool windows;
- while it is on, the per-task threshold is 600‰.

With both (`20261123T085412Z-fair01`), F4 is at 11.4% (EEVDF 11.6%) and F4c at 22% [19..31]. The
residual goes the other way: capped tasks get 34–41% of a CPU against 50%. Gate A: 0 failures.

The ladder rows are unaffected, because the gate never turned on there.
