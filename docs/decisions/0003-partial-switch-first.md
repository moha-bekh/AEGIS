# ADR 0003 — Partial switch mandatory for the first loads

- Status: accepted

## Context
Without `SCX_OPS_SWITCH_PARTIAL`, all normal tasks come under the BPF scheduler, including
`tailscaled`, which **itself serves the SSH session** (Tailscale SSH), `wpa_supplicant`/NetworkManager
(Wi-Fi link) and the recovery shell. A faulty scheduler could cut remote access
until the watchdog steps in (≤ 30 s), or even longer in case of a kernel bug.

The official `scx_simple` does **not** set this flag.

## Decision
- All loads up to Gate B use the partial switch: only tasks
  explicitly placed in `SCHED_EXT` (`chrt -e 0 …`) are affected.
- The first "stock" load test (Gate A) uses `scx_rustland --partial` or
  `scx_lavd --partial` (v1.1.4), not stock `scx_simple`.
- Switch-all mode is considered only from Phase 04 on, with a local console available.

## Consequences
Measurements in partial mode do not reflect a system entirely scheduled by Aegis: the
SCHED_EXT task competes with `fair` tasks of higher class priority. The
benchmarks will have to place *all* the test load (probe + hogs) in `SCHED_EXT`.
