# ADR 0021 — No dedicated core and no ML engine; lightweight "massive background" lead

- Status: accepted (2026-11-16, EXP-00); lightweight lead carried out by EXP-01 (ADR 0022).

## Context
User's brief: reserve a physical core for a predictive engine in user space
that advises the BPF. Full study: `docs/exp-00.md`.

## Decision
1. No reserved core: it costs 7–10 % on compute workloads (`20261116T152004Z-phase09`)
   and brings nothing that sharing does not already offer (lightweight engine, under EEVDF in partial mode).
2. No ML engine: class changes are too rare to be a target (≤ 0.04 %
   of windows outside hackbench), and even perfect labels speed up no throughput
   workload (`20261116T145818Z-phase09`).
3. Lead kept: an automatic "massive background work" tag computed by the loader
   (statistical rule, no model), published through `role_map`. Ceiling: probe under hackbench
   ÷60, loaded-desktop interactive −19 %.

## Consequences
- `p10` unchanged.
- Oracle files kept to measure the future automatic rule:
  `scheduler/roles/exp00-oracle-{a,b}.roles`.
