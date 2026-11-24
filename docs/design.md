# Design — Aegis

> Phase 00 document (target architecture), kept for the record. Up-to-date description: [`architecture.md`](architecture.md).

## Target architecture

```text
          userspace (Rust)                              kernel
 ┌─────────────────────────────────┐      ┌───────────────────────────────────┐
 │ aegis CLI start/stop/status     │      │ sched_ext core (ext class)        │
 │ loader (libbpf-rs, skeleton) ───┼─link─▶ struct sched_ext_ops (BPF/C)     │
 │ profiler: reads the BPF maps    │◀maps─┤  select_cpu/enqueue/dispatch/...  │
 │ classifier / predictor (slow)   │─maps▶│  per-task state (task storage)    │
 └─────────────────────────────────┘      └───────────────────────────────────┘
```

- **Hot path** (every wakeup/dispatch): BPF only, O(1), no user-space call.
- **Slow path** (periodic, ~10–100 ms): user space reads the metrics, classifies, writes
  parameters (class/priority per task) into maps that the BPF consults.
- Safe fallback: if user space no longer updates the maps, the BPF applies a default policy
  (fair vtime) — never a blocking dependency on user space.

## Design constraints (roadmap §2.10)
BPF verifier, CPU affinity, task lifetime (cleanup in `exit_task`), concurrency
(per-CPU maps, atomic operations), no starvation (aging, bounded advantage).

## Phases
See `AEGIS_ROADMAP.md` §3; decisions in `docs/decisions/`.
