# SERVER-04 — Critical-path scheduling

> 2026-11-20. Plan: `docs/server-roadmap.md` §SERVER-04. GO from SERVER-02: H-B0 (stages queue
> under contention, ~50 µs per request left on Aegis) and H-B1 (waits-for inferred at ≥ 94.6%
> precision offline) both hold on Aegis.

## Step 1 — shadow mode (`--cp-shadow`, decides nothing)
At every block of a sched_ext task, its usual waker (top of the 4-slot decaying waker table of
Phase 13, at least 2 recent wakeups) is predicted to be what it waits for, unless that waker is
blocked itself (H-B1 `mode16+r`). Counters:
- precision = `cp_hit / (cp_hit + cp_miss)`: the next wakeup of the blocked task comes from the
  predicted holder;
- `cp_holder_running` / `cp_holder_waiting`: where the holder was at the block;
- `cp_wait_ns / cp_waited`: the holder's wait from the block to its next switch-in, the most a
  priority loan could remove; `cp_wait_long`: those over 50 µs.

Hypotheses written before the run:
- H-4a: online precision ≥ 90% on the V3–M2 chain (the offline 95% holds in BPF with a 4-slot
  table instead of 16 wakers). Refuted below 80%.
- H-4b: under contention (V4, V5, M2) the holder is waiting in a run queue at ≥ 20% of the
  predicted blocks and waits ≥ 20 µs on average then. Refuted otherwise: a loan would have
  nothing to remove and step 2 is dropped.
- Cost: the shadow mode alone is within noise on the quick screening (Q1–Q10).

## Step 2 — bounded loan (only if H-4a and H-4b hold)
Roadmap rules: depth ≤ 2, budget ≤ one LAT slice, expiry at the holder's next block, no re-loan
inside a cycle, counted per group. Refuted if end-to-end p99 is not better beyond noise, or any
other tenant's p99 is worse.

## Step 1 results
Gate A with `--cp-shadow`: 0 failures at 0, 12, 48 hogs (`20261120T003146Z`, `003217Z`,
`003248Z`). Cost on the quick screening (`20261120T003326Z-quick`, B5): within noise except Q1
probe p99.9 (22 → 32 µs, both rounds) and Q3 probe p99.9 (+13%); Q8 and Q9 unchanged.

Per scenario, one round each (`20261120T005808Z`, `005858Z`, `005952Z-quick`):

| scenario | predictions | precision | holder running / waiting | waiting in a built-in DSQ | holder's mean wait | waits > 50 µs |
|---|---:|---:|---:|---:|---:|---:|
| Q6 rpc chain, no hogs | 1.48 M | 53% | 70% / 30% | 90% | 8 µs | 4.2% |
| Q9 chain 80% + N hogs | 2.17 M | **88%** | 59% / 41% | 94% | **4 µs** | 2.6% |
| Q10 tenants 100/400 | 1.91 M | 82% | 59% / 41% | 93% | 6 µs | 3.5% |

- H-4a: 88% and 82% under contention, between the refutation bound (80%) and the target (90%):
  holds weakly. Without contention (Q6, 4 RPC servers shared by 24 clients) the usual waker
  is often not the one: 53%.
- **H-4b refuted**: the holder is waiting at 41% of the blocks, but it is already in a CPU's
  local DSQ (94%) and starts within 4 µs on average. A loan has nothing left to remove: the
  ~50 µs of run-queue wait per request measured in SERVER-02 (H-B0) is not a holder waiting
  after its client blocked; the decomposition screening of SERVER-03 shows where it is (the
  stages piled on one CCX by `--wake-llc`).

**Decision: step 2 (the loan) is dropped.** `--cp-shadow` stays as an opt-in diagnostic.
