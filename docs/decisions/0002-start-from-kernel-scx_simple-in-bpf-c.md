# ADR 0002 — Starting point: scx_simple (BPF/C) + loader, Rust for the tooling

- Status: accepted (Phase 01, 2026-11-13) — loader in Rust, see ADR 0005

## Options
1. `tools/sched_ext/scx_simple` from the v7.2.11 tree (BPF/C + C/libbpf loader).
2. `scx_rustland` / `scx_rustland_core`: decisions in Rust user space, minimal BPF.
3. Write a scheduler directly in the `scx` workspace (`scx_utils` framework).

## Proposed decision
Option 1 for Phase 01: copy `scx_simple.bpf.c` (version **exactly** matching the kernel)
into `scheduler/bpf/`, add `SCX_OPS_SWITCH_PARTIAL`, counters, a configurable slice.
Loader: Rust (`libbpf-rs` + skeleton) in `scheduler/userspace/`, to share code with the
profiler and the CLI.

## Rationale
- Hot path entirely in the kernel → measurable and low cost; this is what the roadmap aims at
  for dispatch decisions.
- `scx_rustland` makes a kernel→user space round trip per decision: interesting for prototyping,
  but that cost would bias latency measurements; we keep it as a **comparison reference**
  (already built, `--partial` option).
- `scx_simple` is minimal (≈150 lines): ideal for understanding each callback.

## Open points
- Loader in C (already working) vs Rust: choose at the start of Phase 01; we can start in C
  to validate the path, then port.
