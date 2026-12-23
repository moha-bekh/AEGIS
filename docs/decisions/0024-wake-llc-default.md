# ADR 0024 — CCX-local wakeups by default (`--wake-llc`, BATCH queues per LLC)

- Status: accepted (2026-11-17), standing mandate from the user ("implement everything that
  could improve the scheduler […] go without hesitation"; original: « implémente tout ce qui
  pourrait améliorer le scheduler […] go sans hésitation »).

## Context
hackbench was the biggest remaining loss versus EEVDF (+10 to +14 %). Cause
(`docs/phase-31.md` §1): under saturation, `select_cpu` kept `prev_cpu`, often in a
different CCX from the waking task; the pairs exchanged across the 4 CCXs of the 3900X
(~6 M remote wakeup IPIs per run, ~1 M under EEVDF), and the global BATCH queue scattered
the tasks further.

## Decision
`--profile p10` implies `--llc-batch` (Phase 12 B), `--local-dispatch-batch` (Phase 12 A) and
`--wake-llc` (Phase 31) in mode 1: under saturation, a **sync** wakeup coming from another CCX goes
to the CPU of the waking task. `--no-wake-llc` removes all three (the explicit options
remain). The batch is implied only with the classifier and the DSQs, and it is dropped with a
warning (instead of a load refusal) beyond `AEGIS_MAX_LLCS` LLCs.

## Measurements
- hackbench-only reproducer: default 22.7–23.0 s, batch 18.6 s, EEVDF 19.1–19.2 s; CAL IPIs
  6 M → < 0.1 M.
- Quick screening (`20261117T110900Z-quick`): Q4 −11 %, rest neutral.
- Sync-only rule (mode 1) versus load check (mode 2) and wakeups of any type
  (`20261117T115852Z`, `120321Z`, `120928Z`-phase09): without the sync rule, the R7 encoder
  (pool woken by futex) piles up in one CCX, 12.6 → 23.8 s; mode 2 loses half of the
  hackbench gain.
- 3-round campaign, partial mode, EEVDF / default / batch (`20261117T121931Z-phase06`,
  `20261117T123252Z-phase09`, 0 ejections): R5 hackbench 21.1 → **18.4 s** (EEVDF 19.2), probe
  p99 / p99.9 23.3 / 37.9 → **11.4 / 19.8 µs**; S1–S5, R1–R4, R6–R9 within noise (R7 encoding
  13.3 / 13.9 s and R1 probe p99.9 63.6 / 79.7 µs, overlapping ranges).
- Gate A of the batch: 0 failures at 0, 12, 48 hogs (`20261117T121759Z`, `121829Z`, `121900Z`); of the
  new default: `20261117T130327Z`, `130358Z`, `130429Z`.

## Consequences
- Machine with a single LLC: `--wake-llc` does nothing, a single BATCH queue.
- Non-sync wakeups (futex, thread pools): unchanged, `prev_cpu`.
- R1 probe p99.9 slightly higher twice (+25 %, overlapping ranges): to be
  watched.
- Switch-all mode: to be measured for the ranking.

## Addendum (November 17, afternoon): nice regression fixed
The batch broke nice (C1d: nice 19 at 8–9 % on the host, 19–27 % in VM in switch-all mode) because
of the local pick of `--local-dispatch-batch`, which ignored the vtime. Fixed by bounding the
local candidate to one slice of the head's vtime (`edfc026d`, `docs/phase-31.md` §8): C1d 1.1 to
1.7 % (partial mode), hackbench gain kept (18.1 s versus 19.3 for EEVDF, campaign
`20261117T160904Z-phase09`). Lesson: a promotion that touches the service order must pass
the nice conformance test (VM `conform`) before being accepted.
