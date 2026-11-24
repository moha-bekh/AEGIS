# Phase 40 — Saturated L3 placement (`--cache-queue`, experimental, opt-in)

Phase 39 left one case where EEVDF beats Aegis clearly: 24 hogs plus 4 walkers of 12 MiB on
24 CPUs. EEVDF time-slices the walkers over all CPUs and ends up with one per CCX; Aegis keeps
them on their CPUs (long batch slices) and two of them share an L3. `--cache-spread` does not
help there: it only moves a heavy task to an **idle** CPU, and a saturated machine has none.

## 1. Design

With `--cache-spread --cache-queue`, when a heavy task goes to a per-LLC BATCH DSQ (enqueue,
`--llc-batch`, on by default), `cs_pick_llc()` picks the LLC running the fewest heavy tasks of
other processes, strictly fewer than its own LLC, and the task is queued on **that** LLC's DSQ.
It then shares CPU time with the hogs there, which do not care about the L3. Rules:

- at most one such move per `--cache-move-gap-ms` (100 ms) per task;
- the task must be allowed on every CPU (no affinity check per LLC);
- a per-LLC reservation (`cs_resv_ns`, one move gap) counts a task already sent there and not
  yet running, so two walkers ending their slices together do not pick the same LLC;
- counter `cache_spread_queue`.

**Verifier**: the per-LLC counts first lived in a stack array. The verifier tracked every count
as a distinct state across `bpf_for` iterations and refused the program ("The sequence of 8193
jumps is too complex", `-E2BIG`). They now live in a per-CPU array map (`cs_scratch_map`),
whose values the verifier does not track.

## 2. Results

Reproducer (`benchmarks/scripts/phase39-cache.sh`), million loads/s per walker, median
[min..max]. In both campaigns `cs` had queueing **on** and `csn` was the Phase 39 behaviour
(the flag was then `--no-cache-queue`; it is now the opt-in `--cache-queue`).

| scenario | EEVDF | Aegis | Phase 39 (`csn`) | with queueing (`cs`) |
|---|---:|---:|---:|---:|
| 4 × 12 MiB + 24 hogs, 2 rounds (`20261119T020913Z`) | 63.1 | 48.5 | 56.4 | 60.0 |
| 4 × 12 MiB + 24 hogs, 3 rounds (`20261119T030400Z`) | 85.0 [59.5..87.4] | 53.6 | 51.3 [50.7..52.1] | 58.3 [55.3..59.8] |
| 4 × 12 MiB + 8 hogs, 3 rounds | 37.8 | 36.8 | **98.8** [58.3..99.8] | 55.7 [37.2..97.6] |
| 4 × 12 MiB, no hogs, 3 rounds | 28.6 | 63.8 | 94.8 | 100.6 |

- Saturated, queueing gains 7 to 14% over Phase 39, but EEVDF stays far ahead (85 against 58).
  Queueing on the right LLC does not change the main cause: the walkers keep their CPUs for
  long slices, and a walker sent to a busy LLC waits for a hog's slice to end.
- With 8 hogs (idle CPUs remain), queueing **hurts**: a walker queued on a remote LLC's DSQ
  waits there even though an idle CPU exists elsewhere, since nothing kicks that LLC.

Gate A with queueing on: 0 failures at 0, 12 and 48 hogs (`20261119T021816Z-gate-a-aegis`,
`…021847Z…-hogs12`, `…021918Z…-hogs48`). Full campaign, 3 rounds, `aegis-x` = `--cache-spread`
with queueing (`20261119T021959Z-phase06`, `20261119T023528Z-phase09`): R5 hackbench 18.5 →
20.0 s, R5 probe p99 12.1 → 15.7 µs, R1 interactive p99 40.6 → 43.0 µs; the rest within noise.

## 3. Decision: opt-in, experimental

Queueing is off by default even with `--cache-spread` (`--cache-queue` enables it). The
saturated gap to EEVDF needs a different mechanism: shorter slices for heavy tasks when they
share an L3 under saturation (so they rotate, as under EEVDF), or a kick of an idle CPU in the
target LLC before queueing there. Neither is done.

## Acceptance checklist

- [x] design note, verifier fix
- [x] reproducer 2 and 3 rounds against EEVDF, default and Phase 39
- [x] Gate A 0/12/48: 0 failures; full campaign
- [x] decision: opt-in, reasons and next leads recorded
