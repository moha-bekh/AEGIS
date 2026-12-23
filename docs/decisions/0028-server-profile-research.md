# ADR 0028 — Service-oriented scheduling: research programme and its gates

- Status: accepted (2026-11-19). Requested by the user's brief "AEGIS — Server-Aware Scheduling
  Research" (first mission: SERVER-00 only); after reading the audit the user gave a free hand
  ("je te donne carte blanche sur les choix […] tu peux preparer tous, on lance rien vu que ya
  deja des mesures en cours, mais c a ajouter dans notre roadmap").

## Context
Aegis classifies tasks individually. The brief asks whether knowing that tasks belong to one
workload (cgroup, service) and depend on each other (client → API → worker → DB) can improve
end-to-end throughput, request tails, isolation and energy, without regressing the desktop
default. The audit (`docs/server-00.md`) finds:
- the R8/R9 client/server gap (−5%) is a sched_ext mechanism cost, not a policy gap (Phases
  28, 41): in those runs no task waits in a queue; *addendum 2026-11-19 (Phase 42 host check):
  mostly — a no-policy sched_ext scheduler loses 3 to 4% on R8 and R9; Aegis' own code adds 1
  to 2 points on both (`docs/phase-42-kernel.md` §4b–4c)*;
- cgroup weight and bandwidth support already exists (opt-in, compliant, +15% probe p50);
- twelve placement/locality phases gave no reproducible real-app throughput gain;
- the kernel exposes who woke a task, never what a blocked task waits for.

## Decision
1. The default (`p10` + ADR 0015 to 0027) is not changed by this programme. Any server
   mechanism is opt-in, and `--server` can be disabled entirely.
2. Work proceeds in gated phases (`docs/server-roadmap.md`): observation (SERVER-01) and
   benchmarks with ground truth (SERVER-02) before any policy; each policy phase starts with a
   refutable hypothesis, metrics fixed in advance and a refutation criterion.
3. Every comparison includes EEVDF **with cgroups configured** (unprivileged: `systemd-run
   --user`, the `cpu` controller is delegated), not only default EEVDF. `scx_layered` is added
   once its loading is authorised.
4. Axis verdicts: A (identity) GO in observation; B (critical path) conditional on two
   measurements (stages wait in queues under contention; waits-for inferred with ≥ 80%
   precision); C (isolation) GO; D (throughput placement) NO-GO for new mechanisms; E
   (profiles) GO as a fixed configuration assembled at the end.
5. Safety invariants: affinity and cpusets respected (Gate A), bounded and expiring boosts,
   no unbounded starvation (well under the sched_ext watchdog), group state keyed safely
   against task exit and cgroup removal, deterministic fallback to `p10`.

## Consequences
- A negative outcome is acceptable and will be documented (e.g. "workload X is better served by
  EEVDF + cgroups").
- New benchmark scenarios (multi-service, open loop, per-request stage timestamps) are a
  prerequisite and benefit the existing campaigns too.
- `scx_layered` as a reference needs a new sudoers entry: the user's decision.
