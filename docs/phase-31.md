# Phase 31 — hackbench: follow the CCX of the waking task (`--wake-llc`)

> 2026-11-17. Standing user mandate. Starting default: `p10` + ADR 0015–0023.
> Target: the largest remaining loss against EEVDF, hackbench duration (+7 to +14%).

## 1. Diagnosis
Reproducer (`benchmarks/results/20261117T110900Z-quick/repro/hb.sh`, partial mode,
`perf bench sched messaging -g 24 -l 15000` alone, `/proc/stat` and `/proc/interrupts` counters):

| variant | duration (s) | context switches | CAL IPIs | RES IPIs |
|---|---|---|---|---|
| EEVDF | 19.0–19.3 | 9.9–10.1 M | 0.8–1.2 M | ~1 M |
| default | 21.9–23.0 | 8.0–8.8 M | 5.8–6.2 M | 0.02–0.1 M |
| `--no-auto-bg` / `--no-preempt` / `--slice-us 5000` | 21.0–21.9 | | | |

The "call function" IPIs (CAL) come from queued wakeup (`--queued-wakeup`, default): the kernel
goes through the remote wakeup list as soon as the target CPU does not share the L3 with the
waker (`ttwu_queue_cond`, `kernel/sched/core.c`). Default counters: 7.6 M of the 7.8 M wakeups
go to the global BATCH queue; under saturation, `select_cpu` (`--fast-select`) keeps
`prev_cpu`, i.e. the CCX where the task last ran, whatever its
peer's CCX. Sender/receiver pairs therefore exchange across the 4 CCXs of the 3900X.

## 2. Levers
- `--llc-batch --local-dispatch-batch` (Phase 12, never measured together on the host): per-CCX
  BATCH queues (`llc_own` 99.99%), local pick (`local_pick` 89%). hackbench 20.5–20.7 s,
  CAL still 5.0–5.6 M.
- **`--wake-llc`** (new, `aegis_select_cpu`): under saturation, if the waking CPU is
  in a different CCX than `prev_cpu` and the waking task is ours, the woken task goes
  to the waking CPU (equivalent of EEVDF's `wake_affine`). Counter `wake_llc`. Requires
  `--llc-batch`: alone, it piles tasks onto the waking CPU (42 s, 29 M context
  switches).

| hackbench alone, 2 rounds (`repro/hb4`) | duration (s) | context switches | CAL IPIs |
|---|---|---|---|
| EEVDF | 19.05 / 19.21 | 10.1 / 9.9 M | 0.87 / 1.20 M |
| default | 22.95 / 22.74 | 8.8 / 8.4 M | 6.2 / 6.0 M |
| `--wake-llc` alone | 42.3 / 42.1 | 29.6 / 29.3 M | 0.50 / 0.51 M |
| `--llc-batch --local-dispatch-batch` | 20.74 / 20.45 | 8.3 / 7.3 M | 5.6 / 5.0 M |
| all three | **18.60 / 18.63** | 2.4 / 2.8 M | 0.06 / 0.08 M |

## 3. Quick screening (level 1, 3 paired rounds, 0 ejections)
- `--llc-batch --local-dispatch-batch` (`20261117T105546Z-quick`): Q4 hackbench −4%, the rest
  neutral (Q1 p99.9 +31% on ~8 samples).
- all three (`20261117T110900Z-quick`): **Q4 hackbench −11%** (6.25 s against 7.04, EEVDF
  6.48), everything else neutral (Q1 p99.9 −14%, indicative).

Gate A of the three options: 0 failures at 0, 12, 48 hogs (`20261117T110237Z` for `--wake-llc` alone,
`110759Z`, `110830Z`).

## 4. Confirmation campaigns (partial mode, 3 rounds, EEVDF / default / batch)
**First version** (wakeups of every type, `20261117T111649Z-phase06`, `113010Z-phase09`):
R5 hackbench 21.4 → 18.7 s, but **R7 encoding 12.7 → 22.2 s**. Isolated (`115852Z-phase09`):
it is `--wake-llc` (per-LLC queues alone: 12.6 s; with it: 23.8 s). ffmpeg's main thread
wakes its 56 threads via futex and pulls them all into its CCX, already taken by the compilation.

**Rules compared** (`wake_llc_mode`, R5 + R7, `120321Z` 2 rounds, `120928Z` 3 rounds):

| rule | R5 hackbench (s) | R7 encoding (s) |
|---|---|---|
| default | 21.3 | 12.9 |
| all wakeups | 18.7 | 22.2–23.8 |
| target CCX queue not longer (mode 2) | 19.8–20.0 | 12.9–14.3 |
| **sync wakeups only (mode 1)** | **18.4** | **12.6** |

Socket or pipe wakeups (hackbench) carry `SCX_WAKE_SYNC`, those of a pool via futex
do not: mode 1 keeps the gain and leaves pools in place.

**Version kept** (mode 1, `20261117T121931Z-phase06`, `20261117T123252Z-phase09`, Gate A 0
failures at 0/12/48 hogs `121759Z`, `121829Z`, `121900Z`, 12 `SCX_EXIT_UNREG` stops, final state
`disabled`):

| metric | EEVDF | default | batch |
|---|---|---|---|
| R5 hackbench (s) | 19.2 | 21.1 | **18.4** |
| R5 probe p99 / p99.9 (µs) | 2,834 / 7,717 | 23.3 / 37.9 | **11.4 / 19.8** |
| R1 compilation (s) / probe p99.9 (µs) | 29.0 / 2,723 | 27.8 / 63.6 | 27.8 / 79.7 |
| R3 xz (s) | 22.3 | 22.2 | 21.5 |
| R6 SQLite (tx/s) | 602 | 830 | 831 |
| R7 encoding (s) / interactive p99 (µs) | 15.9 / 3,927 | 13.3 / 184 | 13.9 / 181 |
| R8 / R9 (req/s) | 159,610 / 83,557 | 156,264 / 81,411 | 155,952 / 81,087 |
| S1 probe p50 2N (µs) | | +11% against EEVDF | +10% |

S1–S5: all rows of the batch within the default's noise. R1 probe p99.9 +25% (overlapping
ranges, seen twice): to be watched.

## 5. Promotion (ADR 0024)
`--profile p10` implies `--llc-batch`, `--local-dispatch-batch` and `--wake-llc` (mode 1);
`--no-wake-llc` removes the batch. Implied only with classifier and DSQs; beyond
`AEGIS_MAX_LLCS` LLCs, dropped with a warning instead of a refusal. Gate A of the new
default: 0 failures at 0/12/48 hogs (`20261117T130327Z`, `130358Z`, `130429Z`).

## Checklist
- [x] Cause traced (cross-CCX wakeups, wakeup-list IPIs)
- [x] Option, `--llc-batch` safeguard, Gate A 0/12/48
- [x] Quick screening
- [x] 3-round campaign S1–S6, R1–R9 (S6 not produced by the campaign, for all columns)
- [x] Promotion, ADR 0024, Gate A of the new default
- [x] Switch-all mode (ranking)

## 6. Switch-all mode (ranking)
`20261117T140553Z-phase06`, `20261117T141914Z-phase09`, 3 rounds, EEVDF / new default /
`--no-wake-llc` (old default), 12 `SCX_EXIT_UNREG` stops, final state `disabled`:
R5 hackbench **18.5 s** (EEVDF 19.2, old 20.4), probe p99 / p99.9 10.8 / 18.7 µs (old
15.8 / 26.0); the rest within the old default's noise (R7 encoding 12.2 against 11.1 s, EEVDF
16.4; R6 700 against 712 tx/s, overlapping ranges). Ranking score (reference
page): 2.07 → 2.09.

## 7. Probe median: where the gap with EEVDF goes
Q1 (2N hogs): probe p50 ~5.5 µs against ~4.96 for EEVDF. Measurements (`20261117T150807Z-quick`,
`151002Z-quick`, `bpftrace` scripts in `benchmarks/results/20261117T151002Z-quick/repro/`):
- Probe `sched_wakeup` → `sched_switch` delay (bpftrace, 2N hogs): EEVDF 1–2 µs for
  91% of wakeups, Aegis 2–4 µs for 98%. The segment covers `stopping` and `enqueue` of the
  preempted hog (already put back at the head of its local DSQ, `victim_local`) and `running` of the probe.
- BPF counters off (`--no-counters`, experiment): p50 −2%, within noise (5 paired
  rounds); non-atomic additions: +2%. The counters are not the cause.
- System `perf` profile: the wakeup path is invisible under 48 hogs (< 0.05%).

Reading: the remaining gap (~0.5 µs, 10%) comes from the sched_ext path itself (going through the
BPF callbacks, requeueing the preempted task) more than from an identifiable part of Aegis. Aegis
already has the best median of the sched_ext schedulers measured (Phase 20). Lead closed; the
experiment options were not kept.

## 8. nice regression of the batch, fixed (November 17 afternoon)
VM compliance test (`vm/results/20261117T151802Z-p31-run`, rebuilt portable binary):
C1d (4 nice 0 against 4 nice 19, unpinned) in switch-all mode, nice 19 share **19 to 27%**
with the new default, against 2.6–3.8% with `--no-wake-llc` (target ~1.5%). The §4 campaigns
did not measure nice. Host (`benchmarks/results/20261117T153802Z-gate-a-aegis/c1d-hb/`,
Phase 30 C1d reproducer, partial mode):

| variant | nice 19 share |
|---|---|
| default (batch) | 9.4 / 7.9% |
| `--no-wake-llc` | 2.2 / 1.4% |
| `--llc-batch` alone | 1.8 / 1.2% |
| `--local-dispatch-batch` alone | **23.3 / 24.9%** |

**Cause**: `dispatch_locality()` preferred a task that had run on this CPU without looking at
its vtime (up to 16 picks in a row, or as long as the head waits less than 250 ms): a nice 19
hog went ahead of the nice 0 heads. **Fix** (`edfc026d`): a local candidate must
stay within one default slice of the head's vtime (BATCH is sorted by vtime, the
scan stops at the first one beyond).

After the fix: host C1d 1.7 / 1.2%; VM (`vm/results/20261117T154246Z-p31b-run`) partial
mode 1.1%, switch-all mode 5.2 / 2.7% (`--no-wake-llc`: 4.8 / 2.6%, the known residue from
Phase 30); hackbench alone 18.4 / 18.2 s (EEVDF 19.4). Gate A 0 failures at 0/12/48 hogs
(`20261117T153802Z`, `155442Z`, `155513Z`).

3-round campaigns after the fix, 18 `SCX_EXIT_UNREG` stops, final state `disabled`:
- partial mode, EEVDF / default / `--no-wake-llc` (`20261117T155543Z-phase06`,
  `160904Z-phase09`): R5 hackbench 19.3 / **18.1** / 21.5 s, probe p99.9 5,868 / 26.6 /
  35.6 µs; S1–S5, R1–R4, R6, R8, R9 within noise; R7 probe p99.9 229 against 84 µs (disjoint
  ranges this time, default values between 90 and 230 µs depending on the campaign: to be watched).
- switch-all mode, EEVDF / default (`20261117T163701Z-phase06`, `164555Z-phase09`): hackbench
  19.2 / 18.7 s; ranking score 2.07 (2.09 before the fix, difference within campaign
  noise).

`--vclock-queued` (option, `f301e603`): no effect on the C1d residue in switch-all mode
(`20261117T151802Z-p31-run`), remains an option.

## 9. `nice` gap in switch-all mode closed (November 17 evening)
C1d residue known since Phase 30: in the VM, switch-all mode, nice 19 at 2.7–5.2% (partial mode
~1%). Leads ruled out, each measured in the VM (`vm/results/*-p31c`, `p31d`, `p31e`):
- charging (`charge_used`): a pass whose slice grows mid-way (re-grant) was charged
  nothing; fixed, but never observed (`acct_regrant` 0). The 1,800 remaining holes
  (`acct_mismatch`, run record of another task) affect no task of weight < 100;
- `--vclock-queued` (option): no effect;
- `--no-kthread-boost` (new option): C1d **18%**, the lead was the opposite.

**Cause**: `victim_local`. A cpu_bound task preempted by a latency-class wakeup
returns to its CPU with a fresh slice, outside vtime order. In switch-all mode, system tasks
(kthreads, daemons) preempt often (3,000 preemptions per case, 9,000 without kthread
boost, 0 in partial mode): a preempted nice 19 hog got back 20 free ms.
**Fix** (`de9e07a4`): the victim keeps its CPU only if its vtime is within one
slice of the BATCH head; otherwise it goes back through the queue (counter `victim_behind`, ~4% of
victims).

| C1d, VM switch-all mode (`vm/results/20261117T204813Z-p31f-run`) | nice 19 |
|---|---|
| EEVDF | 1.5% |
| before | 2.7–5.2% |
| **after** | **1.2 / 1.3%** |
| without kthread boost, before → after | 18% → 4.4–5.3% |

Gate A 0 failures at 0/12/48 hogs (`20261117T204635Z`, `204705Z`, `204736Z`). Host C1d (partial
mode) 1.66 / 1.63%. 3-round campaigns, EEVDF / default, 12 `SCX_EXIT_UNREG` stops, final
state `disabled`:
- partial mode (`20261117T205715Z-phase06`, `210609Z-phase09`): hackbench 19.3 / 18.5 s;
  R7 probe p99.9 126 µs; S1 probe p50 N / 2N 5.64 / 5.72 µs (against 5.42 / 5.50 in the previous
  campaign, +4%, within the ±10% band); the rest within noise;
- switch-all mode (`20261117T212447Z-phase06`, `213341Z-phase09`): hackbench 19.3 / 18.6 s,
  SQLite 611 / 715 tx/s; ranking score 2.06.
