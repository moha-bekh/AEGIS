# ADR 0025 — Packing of wakeups at low load by default (`--pack`, a quarter of the CPUs)

- Status: accepted (2026-11-18), standing mandate from the user.

## Context
At low load, Aegis consumed more than EEVDF: +13 % energy per request on the light rpc
(`docs/phase-32.md`). The attribution (Phase 32 E1, `20261117T223154Z-phase32-energy`) rules out the
250 µs timer (armed 2 times per variant). The cause is wakeup placement: a task
restarts on its previous CPU if it is idle, hence on scattered cores that must be woken
by an interrupt (IRQ +65 %).

## Decision
Under `--profile p10`, without an explicit `--pack`, the loader enables `--pack` with a quarter of the CPUs
(6 on the 3900X), on machines with at least 8 CPUs. While fewer than N CPUs are busy, a
wakeup takes an idle CPU from the set (the previous CPU if it is part of it, otherwise the first
in the order whole cores, LLC by LLC). Beyond that, the normal search resumes, so nothing
changes under saturation. `--pack 0` disables packing, and an explicit `--pack N` keeps
its value.

## Measurements
- Energy (`20261117T234201Z-phase32-energy`, 3 rounds):

  | | EEVDF | default without pack | pack 6 | pack 12 |
  |---|---|---|---|---|
  | light rpc: power | 39.8 W | 43.2 W | 39.8 W | 39.8 W |
  | light rpc: energy per request | 980 µJ | 1,111 µJ | 1,031 µJ | 1,011 µJ |
  | interactive: power | 33.4 W | 34.7 W | 33.7 W | 34.2 W |
  | interactive: wakeup p99 | 17.9 µs | 18.4 µs | 12.3 µs | 12.7 µs |

- `--pack 12` rejected: R2, the x264 encoding, goes from 19.5 to 20.6 s (+6 %, ranges that do not
  overlap, `20261117T231743Z-phase09`). Packing stayed active up to
  half of the machine.
- Promotion campaign, 3 rounds, partial mode, EEVDF / default / default + `--pack 6`
  (`20261117T235850Z-phase06`, `20261118T001221Z-phase09`, 0 ejections): everything within noise.
  R5 hackbench 18.1 versus 18.6 s, R7 probe p99.9 102 versus 208 µs (wide ranges), R7
  encoding 13.5 versus 12.7 s (default range from 8.6 to 13.1).
- Gate A with `--pack=6`: 0 failures at 0, 12 and 48 hogs (`20261117T235635Z`, `235715Z`, `235756Z`).

## Consequences
- The nice conformance test in VM is not required: `--pack` chooses the CPU, not the service
  order.
- Machines with fewer than 8 CPUs, hence the 4-vCPU VMs of the matrix, keep the old
  behavior.
- Switch-all mode: to be measured for the ranking.

## Addendum (November 18, morning): R9 regression, synchronous wakeups excluded
The promotion campaign had not run R8 and R9, which `phase09.sh` excludes by default: a procedure
error. The full campaign of the default (`20261118T052522Z-phase09`) showed a decline on
the rpc chain R9: 81,055 → 77,393 requests/s, p99 214 → 240 µs. The search for the culprit
(`20261118T055314Z`, `061817Z`-phase09) attributes it to packing: with `--pack 0`, R9 returns
to 81,054 requests/s and 213 µs, while `--no-wake-llc`, `--no-auto-bg` and `--no-vclock-fresh`
change nothing.

Fix: `--pack-skip-sync` (a synchronous wakeup, that is, a request/response chain,
keeps the normal placement), implied by p10 when `--pack` is not given.
- Comparison (`20261118T062513Z`-phase09, energy `063912Z`-phase32-energy, 3 rounds):
  R9 80,363 requests/s (pack 77,505, without pack 81,098), energy per request of the light rpc
  1,071 µJ (pack 1,037, without pack 1,120), interactive wakeup p99 8.2 µs (without pack 18.5).
- Gate A: 0 failures at 0, 12 and 48 hogs (`20261118T064948Z`, `065028Z`, `065109Z`).
- Promotion, 3 rounds, **R1 to R9** (`20261118T065157Z-phase06` with S6,
  `20261118T070726Z-phase09`, 0 ejections): R9 80,382 versus 77,471 requests/s, p99 217 versus
  239 µs, p99.9 268 versus 294 µs (EEVDF 267). The rest is within noise; the S6 cache
  walk is at 39.2 versus 34.7 µs (overlapping ranges), to be watched.
- Procedure rule added: every promotion campaign passes `--only R1,…,R9`.
