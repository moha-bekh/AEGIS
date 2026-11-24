# ADR 0006 — Strict resolution of sched_ext constants

- Status: accepted (Phase 01)

## Context
The sched_ext headers make BPF read kernel constants through `__SCX_*` rodata variables
filled by the loader from the BTF. Upstream loaders write 0 if the lookup fails.
On 7.2.11, 7 of the 44 constants listed by the kernel's own header are missing from the BTF
(renamed or changed enum type). A value of 0 for `SCX_OPS_SWITCH_PARTIAL` would mean
"switch the whole system"; for `SCX_DSQ_LOCAL`, an insertion into the wrong queue.

## Decision
- `SCX_OPS_SWITCH_PARTIAL`: fixed at compile time **and** rechecked against the running BTF
  (equality required) **and** checked after attach (`switch_all == 0`).
- `__SCX_*` constants: `build.rs` deduces from the relocations of `aegis.bpf.o` the ones actually
  used → error if missing. The others, if missing: 0 + explicit report
  (`aegis-sched check` WARN, field `scx_enums_unresolved_unused` of the report).

## Consequences
Adding a use of a new constant in the BPF automatically makes it strict.
If a future kernel removes a used constant, the scheduler refuses to start with an
explicit message instead of misbehaving.
