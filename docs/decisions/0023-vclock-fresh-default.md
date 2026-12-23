# ADR 0023 — `--vclock-fresh` by default

- Status: accepted (2026-11-16), standing mandate from the user ("implement everything that
  could improve the scheduler […] go without hesitation"; original: « implémente tout ce qui
  pourrait améliorer le scheduler […] go sans hésitation »).

## Context
With many unpinned nice 19 tasks facing nice 0 tasks (C1d), the default gave them
6 to 9 % of the CPU instead of ~1.5 %. Cause (`docs/phase-30.md` §1): the global clock
`vtime_now` also advanced when a task resumed after a preemption, with a `dsq_vtime`
already charged with its interrupted slice; the requeued nice 0 tasks were then
clamped upward.

## Measurements
- C1d host (partial mode, `20261116T191600Z-phase30-c1d/a`, `b`): default 6.1–7.5 %, `--vclock-fresh` 1.65–1.75 %, EEVDF 1.7–4.0 %.
- C1d VM (kernel 7.3.4): switch-all 8.7 → 4.9 / 2.8 %, partial 1.0 %; EEVDF 1.5 %.
- 3-round campaign, `aegis-x` = p10 + `--vclock-fresh` (the new default) versus the default:
  `20261116T175804Z-phase06`, `20261116T181829Z-phase09` (R1–R9). All rows within
  noise (S1 p50 +2 to +4 %, below the ±10 % band), 0 ejections.
- Gate A of the new default: 0 failures at 0, 12, 48 hogs (`20261116T191426Z`, `191456Z`,
  `191527Z`).
- C1d host on the promoted binary (2 rounds): default 1.76 / 1.66 %, `--no-vclock-fresh`
  6.19 / 7.02 %, EEVDF 2.32 / 1.44 % (`20261116T191600Z-phase30-c1d/promo`).

## Decision
`--vclock-fresh` is implied by `--profile p10`; `--no-vclock-fresh` removes it.

## Consequences
- One more byte per task (`tw_state.vt_resume`), one more task storage access in
  `running`; `struct cpu_ctx` unchanged (64 bytes).
- Residual gap in switch-all (×2 to ×3 of the target): open lead.
