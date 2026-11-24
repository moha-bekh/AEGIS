# ADR 0034 — `--cp-loan`: recent wakers of latency work keep the head of BATCH (opt-in)

- Status: **accepted, opt-in; does not fix the lock inversion** (2026-11-22, revised the same day). Evidence: `docs/server-02.md` (literature follow-up),
  `docs/research/literature-aegis.md`.

## Context
SERVER-02 L1 (UFS, arXiv 2605.02377): background threads of the latency process, at nice 19,
take the db stage's mutex. Under Aegis a holder that loses the CPU inside the critical section
waits behind every hog, because its vtime is nice-19 weighted and BATCH slices are 20 ms. The db lock tail
reaches 10–20 ms (×6.6 against the L2 control) and the SLO falls from 96% to 11–23%.
sched_ext cannot see mutex ownership.

## Decision
`--cp-loan`: a task that woke a latency-class task within the last 1 s (`cp_wl_ns`; an unlock with
waiters is a futex wake) re-enters BATCH, when preempted or expired:
- at the head of its BATCH queue (vtime of the head), with a 1 ms slice;
- taken first by `dispatch_locality`;
- at most once per 20 ms, preempting a `cpu_bound` task instead (`find_victim`).
Wakeup enqueues are unchanged. Counters: `cp_loan`, `cp_loan_kick`.

## Evidence
- `20261122T124202Z-server02` (3 rounds): db lock p99.9 10.6 → 1.1 ms (L1), 2.65 ms → 71 µs (L2);
  V4 SLO 0.3% → 60% and dropped 8.4% → 0.01%; M1/M2/V5 SLO 95 → 98%. Batch tenant −5 to −12%.
- `20261122T125240Z-quick`: 0 A.D. replay −50%, Q9 p99 −39%; Q1 probe p99 +16%, Q2 interactive p99 +13%.
- Gate A 0 failures at 0/12/48 hogs (`20261122T123935Z`, `124006Z`, `124036Z`).

## Why not default (yet)
- The batch cost (−5 to −12%) and the Q1/Q2 microsecond tails are not explained yet.
- Its weighted share is unbounded in theory: a pool of BATCH threads that each wake a latency task can
  keep the head. FAIR-01 measures it (aegis-x).
- The game gain asks for a game-ladder check (GAMING-03 full replay, MANUAL-01/GAME-CP) before any promotion.

## Revision (same day): same-process wakers only
FAIR-01 (`docs/fair/FAIR-01-baseline.md`, F3) showed the first version stamping CPU hogs beside a
1 kHz probe: 6,800 loans in 10 s, and the hogs' 1 s window error rose from 5% to 54%. The
probe's wakeups were charged to the hog they interrupted. The stamp now requires
`waker->tgid == wakee->tgid`. Confirmation:
- F3: 0 loans, fairness equal to plain Aegis.
- Gate A: 0 failures at 0/12/48 hogs (`20261122T135228Z`, `135258Z`, `135329Z`).
- `20261122T135415Z-server02` (3 rounds): the server gains are **gone**:
  - V4 SLO 0.9% → 0.3%;
  - L1 SLO 18.4% → 5.4% [3.7..6.7], db lock p99.9 13.6 → 20.7 ms;
  - M1 and L2 within noise.
  The earlier gains came from cross-process stamps, the same mechanism that misfired in F3.
- `20261122T140129Z-quick` (3 rounds, Q1/Q2/Q8/Q9):
  - 0 A.D. replay −27% (18.5 → 13.6 s, turns over 50 ms 39 → 7, 3/3 rounds);
  - Q1 probe p99 −18% (the earlier +16% is gone);
  - Q2 +10% with mixed signs;
  - Q9 unchanged.
Result: `--cp-loan` is now a game-side option (a game's workers wake its main thread). The
SERVER-02 L1 lock-holder inversion stayed **open** (closed by the `--futex-boost` follow-up below): what fixes it needs to tell a waker in process
context from an interrupted task, or real lock ownership.

## Lock inversion: what the waker proxy cannot do (same day, diagnostics)
Temporary counters, F3 (48 hogs + 1 kHz probe):
- of 8,868 wakeups, `wg_in_irq()` flagged only **5**;
- 8,558 were cross-process wakeups of the probe charged to a `cpu_bound` waker, the hog that was
  running.
So the Phase 13 interrupt filter misses the timer wakeups on this kernel (7.3.5, PREEMPT_DYNAMIC).
This also pollutes every waker table built on it (`--wake-group`, `--cp-shadow`, `--groups` waker
edges; all opt-in). The default fan-out counter of ADR 0032 (`fan_on_wakeup`) uses the same filter
but also requires the waker to be in the wakee's process, which limits it to a timer firing over
a sibling thread. The cause is not found yet: the kernel time sources are not in the
local tree.

The two filters tried:
- **Same-process stamps:** correct, but L1 gets worse (`20261122T151442Z` and `135415Z`: SLO
  6% vs 14–18%). The holders, which are CPU loops themselves, get more CPU without the scheduler
  knowing whether they hold the lock at that moment.
- **Cross-process only from non-`cpu_bound` wakers:** no stamp at all in L1/V4. Every cross-process
  waker there is `cpu_bound` too (70,527 of 70,527), so a busy server thread and a hog hit by an
  interrupt are indistinguishable by class.

A fix therefore needs the lock state itself. One lead (not started): a tracing program on
`futex(FUTEX_WAIT)` from latency tasks, reading the glibc `pthread_mutex_t.__owner` field
(user memory, offset 8) to name the holder. Rust's std mutex has no owner field, so the lead
does not cover the synth-load benchmark as written.

## Follow-up: `--futex-boost`, the lock state itself (2026-11-22/23, opt-in, no gain)
The lead above, implemented. synth-load `svc --lock-impl pthread` (server02.sh `--lock-impl
pthread`) puts the lock stage and the `--bg-lock` holders on a glibc `pthread_mutex_t`.
`aegis-sched --futex-boost`:
- an fentry program on `futex_wait()` sees a non-`cpu_bound` task about to wait with val 2
  (glibc `lll_lock_wait`: "locked, waiters"). It reads the holder's tid at the lock word + 8
  (`__owner`, x86-64 glibc) and keeps it only if it names a live thread of the waiter's
  process on sched_ext;
- `futex_wake()` by the holder (the contended unlock) ends the boost; the boost also lapses
  after 5 ms;
- actions, as bits of `--futex-boost-mode`:
  - 1: pull a holder that waits in a shared DSQ (claim a `cpu_bound` CPU, kick it, its
    `dispatch()` moves the holder);
  - 2: preempt the CPU whose local DSQ holds it;
  - 4: re-queue a holder that is preempted or expires at the BATCH head (the `--cp-loan` rule);
  - 8: a running holder with waiters is not chosen as a preemption victim.

Where the holder is when a waiter goes to sleep, L1 (`20261122T230700Z`, per 15 s round):
| holder | count |
|---|---|
| named | 43,000 |
| running | 41,400 (96%) |
| in no DSQ (asleep or in transit) | 1,250 |
| in a CPU's local DSQ | 300 |
| in a shared DSQ | 20 |

The 20 ms inversion the waker proxy aimed at (a holder parked behind the hogs) is rare in this
lock's life.

L1, 4 rounds each, within the 1 ms SLO (default Aegis → option), same campaign each time:
| mode | campaign | SLO | db lock wait p99.9 |
|---|---|---|---|
| 7 (1+2+4) | `20261122T230921Z` | 24.6 → 10.6% | 13.3 → 20.9 ms |
| 0 (observe) | `231255Z` | 15.5 → 15.2% | 13.0 → 14.0 ms |
| 1 | `231544Z` | 20.6 → 17.5% | 10.9 → 12.3 ms |
| 2 | `231825Z` | **25.7 → 5.3%** | 5.7 → 20.1 ms |
| 4 | `232106Z` | 19.3 → 14.7% | 13.7 → 13.3 ms |
| 8 | `232800Z` | 48.0 → 40.6% | 5.5 → 4.8 ms |
| 13 (1+4+8) | `233041Z` | 41.8 → 44.2% | 4.5 → 4.0 ms |

- Bit 2 is harmful: it preempts the CPU that runs the latency task which displaced the holder.
  It is left out of the default mode (13).
- Bits 1, 4 and 8 are neutral. Bit 8 skips a victim only 40–85 times per round: a holder with
  waiters is almost never what a wakeup would preempt.
- **Default Aegis on the same L1 varies from 15% to 48% between campaigns of the same hour.** So the
  earlier 3-round L1 comparisons (`--cp-loan`: 22.9 → 34.5%, same-process stamps: 6% vs 14–18%)
  were inside the campaign-to-campaign spread.
- Gate A: 0 failures with modes 7 and 15 at 0 and 48 hogs (`20261122T230153Z`, `230234Z`, `232713Z`).

Conclusion: holder preemption is not what limits L1's SLO here. The holder runs when the waiters
block, and the hold wall p99 stays at the 100 µs hold (118–133 µs). What is left is the lock
itself: 100 µs holds by 4 threads every ~2 ms, on the path of every db request. Each contended
unlock also costs a waiter wakeup while the lock sits free, and scheduling cannot remove
that serialisation.

`--futex-boost` stays opt-in as an instrument: its counters locate a lock's holder at every
contended wait, at no measurable cost in mode 0. **The L1 lock inversion is closed as "not a
scheduling defect"** on this workload. A lock whose holders are really descheduled for long
(the 20 ms case of `20261122T093253Z`) would show up as `fx_local`/`fx_queued` counts, which is
the case the pull and requeue bits are for.
