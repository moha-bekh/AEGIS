# ADR 0020 — `--queued-wakeup` integrated into the P10 profile

- Status: accepted by the user (2026-11-16, Phase 28).

## Context
Under sched_ext, `ttwu_queue_cond()` (core.c) refuses the wakeup queue (*wakelist*) as long as
the scheduler does not set `SCX_OPS_ALLOW_QUEUED_WAKEUP`: the waker CPU then performs
the activation of the wakee itself (`ttwu_do_activate`, `enqueue_task_scx`). Profile and
observer of Phase 28: +2.6 µs per request on the rpc server side, the main cause of the rpc
gap to EEVDF. The flag lets the kernel skip `ops.select_cpu()` for a queued
wakeup; Aegis already handles `enqueue()` without a prior `select_cpu()` (p2dq, lavd, cake set it).

## Decision
`--profile p10` (default) sets `SCX_OPS_ALLOW_QUEUED_WAKEUP` (value read from the kernel BTF).
`--queued-wakeup` remains available for the other profiles.

## Evidence (`docs/phase-28.md`, `docs/phase-28-kernel.md`)
- Quick screenings `20261116T060613Z-quick`, `20261116T064817Z-quick`: Q5 rpc +7 %, Q6 +5 %.
- Confirmation campaign, 3 rounds, 0 ejections: `20261116T073527Z-phase06` (S1–S6),
  `20261116T075551Z-phase09` (R1–R9). R8 145,792 → 156,022 req/s (EEVDF 159,524), p99.9
  287 → 268 µs; R9 77,563 → 81,166 req/s (EEVDF 83,261), p99.9 310 → 267 µs; R5 probe p99
  3,337 → 480 µs; S1–S6 and R1–R4, R6, R7 within the noise band.
- VM (`vm/results/20261116T083318Z-kfair-qw`): rpc −6 → −3 %, hackbench +22 → +12 % versus EEVDF.
- Gate A: 0 failures at 0/12/48 hogs with the option; then on the promoted binary.

## Consequences
- Remaining gap to EEVDF: rpc −2 to −2.5 % (specific to the sched_ext path, see kernel version),
  hackbench +11 % (policy: short slice of the LAT queue).
- Not measured with the option: switch-all mode (to be done with the user present).
- Campaign scripts: `aegis-x` = `--queued-wakeup` is now identical to the default.
