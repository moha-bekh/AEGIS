# ADR 0029 — Synchronous wakeups near the waker at low load (`--sync-affine`) by default

- Status: accepted (2026-11-19), standing mandate from the user ("implement everything that
  could improve the scheduler […] go without hesitation"; original: « implémente tout ce qui
  pourrait améliorer le scheduler […] go sans hésitation »).

## Context
After ADR 0027 the last gap a policy could close was the energy per request of a small, almost
idle server (E2): +6 to 9% against EEVDF. Phase 33's `--sync-affine` closed it but its guard (a
quarter of the CPUs busy) cost R9 about 1.3%. Phase 42 (`docs/phase-42.md`) re-measured it with
tighter guards.

## Decision
1. `--sync-affine` is on in the `p10` profile: a synchronous wakeup from one of our tasks, while
   fewer than `sync_affine_busy` CPUs are busy, goes to an idle CPU in the waker's LLC (the
   wakee's previous CPU first).
2. Default guard: an eighth of the CPUs, at least 1 (3 on the 24-CPU host).
   `--sync-affine-busy N` sets it; `--no-sync-affine` removes the rule.

## Measurements
- E2, energy per request: `p10` 1,303 to 1,352 µJ, EEVDF 1,194 to 1,243 µJ; guard 3 1,217 µJ,
  guard 2 1,189 µJ, guard 6 1,134 to 1,238 µJ (`20261119T080550Z`, `083044Z`, `094831Z`).
- Gate A of the option: 0 failures at 0/12/48 hogs (`20261119T100505Z`, `100536Z`, `100607Z`).
- Full campaign `20261119T100650Z-phase06`, `20261119T102219Z-phase09`: within noise; R8 −1.0%
  and R9 −0.3% requests/s against the default, inside the ±10% band.
- New default: Gate A 0 failures (`20261119T110513Z`, `110543Z`, `110614Z`); E2 1,206 µJ
  against EEVDF 1,212 and `--no-sync-affine` 1,295 (`20261119T111218Z-phase32-energy`).
- Dropped: learned gate (never fired in E2), hold time (lost the gain), guard 6 (R9 −1.25%).

## Consequences
- A lightly loaded request/response server costs about what it does under EEVDF.
- Saturated machines are not affected: the rule needs at least 21 of 24 CPUs idle.
- A small R8 cost (< 1%) cannot be excluded; `--no-sync-affine` is the ablation.
