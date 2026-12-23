# SERVER-02 — Service benchmarks and baselines

> Part IV (`docs/server-roadmap.md`, ADR 0028). 2026-11-19. Tools: `synth-load svc`,
> `benchmarks/scripts/server02.sh`, `server02-report.py`. No Aegis change in this phase.

## Design note
Scenarios (all with per-request stage timestamps in the messages, `docs/server-roadmap.md`):
- **V1** unix-socket chain `api:4:20,db:2:30`, 24 clients, closed loop; **V2** the same over TCP
  loopback.
- **V3** blocking chain `api:4:10 → work:8:40 → db:2:20:lock` (the db stage holds one mutex
  during its work), open loop (Poisson) at 50% of the capacity measured under EEVDF at the
  start (closed loop, 48 clients), 200 ms timeout, 1 ms SLO.
- **V4** V3 at 80% capacity plus N = 24 CPU hogs (`stress-ng`) in a batch tenant; **V5** 50%
  plus 2N hogs; **M1** 50% plus N hogs, API and batch tenants at `CPUWeight` 100/100; **M2**
  the same at 100/400.
- Tenants run in transient user scopes (`systemd-run --user --scope`), `CPUWeight=` set for
  every configuration except `eevdf`; per-tenant CPU from the scopes' `cpu.stat`.
- Configurations: `eevdf` (no cgroup weights), `eevdf-cg` (weights), `aegis` (default, partial
  mode, every tenant task in `SCHED_EXT`), `aegis-srv` (`--cgroup-weight --cgroup-max`),
  switch-all: `eevdf-cg`, `aegis`, `scx-layered` (one Open layer per tenant cgroup, same
  weights).
- H-B0 (`docs/server-00.md` §6): a separate round with bpftrace (`sched_wakeup` →
  `sched_switch` of the `svc-*` threads), run-queue wait per request and stage.

## Results

### Partial mode (`20261119T134959Z-server02`, 3 rounds of 15 s, capacity 37,717 req/s)
Medians; full tables in the result folder's `report.md`.

| scenario | measure | EEVDF | EEVDF + cgroups | Aegis | Aegis `--cgroup-*` |
|---|---|---:|---:|---:|---:|
| V1 unix, closed | requests/s | 56,243 | 56,329 | 54,221 (−3.6%) | 53,999 |
| V2 TCP, closed | requests/s | 49,574 | 49,364 | 46,731 (−5.7%) | 46,285 |
| V3 50%, no hogs | p99 / p99.9 (µs) | 622 / 1,012 | 633 / 1,039 | 709 / 1,410 | 725 / 1,342 |
| V4 80% + N hogs | served req/s, dropped | 13,185, 55.7% | 13,301, 55.4% | 27,389, 8.4% | 26,415, 11.3% |
| V5 50% + 2N hogs | p50, within SLO | 200 ms, 0.03% | 194 ms, 0.12% | 269 µs, 95.1% | 297 µs, 93.6% |
| M1 50% + N, 100/100 | p50, within SLO | 199 ms, 0.06% | 200 ms, 0.10% | 266 µs, 95.6% | 297 µs, 92.8% |
| M2 50% + N, 100/400 | p50, within SLO | 201 ms, 0.08% | 201 ms, 0.02% | 266 µs, 95.2% | 296 µs, 93.4% |
| V5 | batch throughput (bogo/s) | 29,671 | 29,122 | 27,182 (−8.4%) | 26,952 |

Findings:
1. **With background CPU work, EEVDF (with or without cgroup weights) cannot serve the
   chain**: every hop waits for the hogs' slices (hop into `api` p99 8–10 ms), the open-loop
   arrivals pile up at the client, and 35–56% of the requests time out. Aegis serves all of
   them at 50% load (V5, M1, M2: 0 dropped, 95% within 1 ms) and 92% at 80% (V4), for 8–12%
   less batch throughput. The batch tenant gets 80–85% of the machine under Aegis against
   92–93% under EEVDF.
2. **cgroup weights do not protect latency.** `CPUWeight` was in effect (checked: the scope's
   `cpu.weight`, `cpu` controller enabled in `app.slice`); at 100/100 the API tenant is far
   below its share and still waits, so weights change nothing (M1); at 100/400 (M2) nothing
   either. They help a little at 2N hogs (V5: 14,358 against 11,502 req/s served).
3. **Without contention Aegis is behind**: V1/V2 throughput −3.6% / −5.7% (the R8/R9
   mechanism cost, `docs/phase-42-kernel.md`); V3 tails +14% (p99) and +39% (p99.9), p50 +6%.
4. **`--cgroup-weight --cgroup-max` adds nothing here** and is slightly worse than the
   default everywhere (V4 −3.6% served, tails higher).

### H-B0 (`20261119T141319Z-server02`, one bpftrace round per configuration)
Run-queue wait per request, all stages, and its share of the mean service latency (first
stage's receipt to its reply):

| scenario | EEVDF | EEVDF + cgroups | Aegis | Aegis `--cgroup-*` | verdict |
|---|---:|---:|---:|---:|---|
| V1 | 7.6 µs (1.8%) | 8.4 µs (1.9%) | 7.4 µs (1.6%) | 7.8 µs (1.7%) | refuted |
| V2 | 4.8 µs (0.9%) | 4.8 µs (0.9%) | 18.7 µs (3.5%) | 17.0 µs (3.2%) | refuted |
| V3 | 17.4 µs (8.8%) | 17.6 µs (9.0%) | 17.4 µs (8.3%) | 17.6 µs (8.2%) | holds |
| V4 | 284 µs (7.0%) | 226 µs (6.6%) | 47.5 µs (2.5%) | 51.1 µs (2.7%) | holds (EEVDF) |
| V5 | 295 µs (6.9%) | 206 µs (6.2%) | 52.2 µs (12.2%) | 56.9 µs (13.7%) | holds |
| M1 | 312 µs (7.6%) | 292 µs (7.4%) | 52.2 µs (13.2%) | 55.7 µs (13.0%) | holds |
| M2 | 344 µs (7.7%) | 325 µs (8.4%) | 53.0 µs (12.5%) | 56.0 µs (13.6%) | holds |

**H-B0 holds under contention and is refuted without it.** Under EEVDF the stages wait
200–350 µs per request; Aegis already cuts that by 5–6× (to ~50 µs, mostly `work` and the
client stage) without knowing the chain. What a critical-path policy could still remove on top
of Aegis is that ~50 µs per request, about 12–14% of its service latency. In V3 (no hogs) all
schedulers wait the same 17 µs: idle-exit and wakeup latency, not a queue.

A reporting fix during the analysis: the first version compared the wait with the mean
end-to-end latency, which includes the client-side queue (up to the 200 ms timeout when the
service is overloaded) and made every overloaded scenario look like a refutation; the report
now uses the service latency.

### H-B1 — can the scheduler infer what a blocked stage waits for?
`benchmarks/scripts/serverhb1.sh` (bpftrace, user consent 2026-11-19): every `sched_waking`
(waker → wakee) and every block of the `svc-*` threads, plus `synth-load svc --trace-every 1`
(the V3 chain at 50% load, 4 s, with 0 and 48 hogs) on the same clock. `serverhb1-report.py`
scores, at every block of an `api` or `work` thread, the prediction "it waits for its usual
waker" against the ground truth (forward → reply interval and the downstream thread that
served the request). `20261119T161757Z-serverhb1`, 190k–415k blocks per capture:

| capture | blocks inside a real wait | `mode16` precision / recall | `mode16+r` precision / recall |
|---|---:|---:|---:|
| EEVDF, no hogs | 73% | 73.0% / 100% | **95.9% / 95.9%** |
| EEVDF, 48 hogs | 70% | 61.0% / 87.4% | 65.3% / 53.7% |
| Aegis, no hogs | 74% | 73.8% / 100% | **95.8% / 96.4%** |
| Aegis, 48 hogs | 76% | 75.9% / 100% | **94.6% / 96.6%** |

`mode16`: the most frequent of the thread's last 16 wakers; `mode16+r`: the same, only when
that waker is not blocked itself (the roadmap's "blocked A, usual waker B runnable"). The last
waker alone is right about half of the time.

**H-B1 holds on Aegis (≥ 94.6% precision, ≥ 96% recall) with and without contention.** Under
an overloaded EEVDF it does not (65%), which does not matter for a policy that would run in
Aegis. Limits: one topology (each stage thread forwards to a fixed downstream thread); thread
pools that hand requests to any free worker, and the lock wait of the last stage, are not
scored. The first capture (`20261119T161546Z`) used `sched_wakeup`, which fires on the target
CPU for queued wakeups and names whatever runs there: 25–54% precision under Aegis; kept, not
used.

### Switch-all, with `scx_layered`
Everything on sched_ext (`--switch-all`, Aegis `--switch-all --attended-host`). `scx_layered`
1.1.4, one Open layer per tenant cgroup (`CgroupRegex` on the scope name), the API layer with
`preempt: true` (its documented setting for a latency-sensitive layer), restarted per scenario.
`20261119T150701Z-server02`, 3 rounds; 0 abnormal exits.

| scenario | measure | EEVDF + cgroups | Aegis | `scx_layered` (preempt) |
|---|---|---:|---:|---:|
| V1 unix | requests/s | 56,521 | 53,662 | 53,049 |
| V2 TCP | requests/s, p99.9 | 49,288, 1,072 µs | 46,117, 3,448 µs | 47,758, 962 µs |
| V3 50% | p99 / p99.9 (µs) | 633 / 1,042 | 681 / 1,101 | 688 / 1,130 |
| V4 80% + N | dropped, within SLO, p50 | 54.6%, 0.03%, 202 ms | 6.5%, 5.6%, 5.7 ms | **0.0%, 44.3%, 1.1 ms** |
| V5 50% + 2N | p50 / p99, within SLO | 194 / 207 ms, 0.24% | 247 / 1,246 µs, 97.8% | **216 / 1,063 µs, 98.8%** |
| M1 100/100 | p50 / p99 / p99.9, SLO | 199 / 208 / 209 ms, 0.18% | 245 / 1,234 / **2,164** µs, 97.9% | 214 / **1,038** / 2,848 µs, **98.9%** |
| M2 100/400 | p50 / p99, SLO | 201 / 209 ms, 0.01% | 246 / 1,250 µs, 97.9% | 214 / 1,032 µs, 98.9% |
| M1 | batch throughput (bogo/s) | 29,384 | 27,446 | 26,878 |

- **`scx_layered`, told which cgroup is the latency tenant and allowed to preempt for it, beats
  Aegis under contention**: at 80% load it serves every request (Aegis drops 6.5%) with 8×
  more within the SLO; at 50% its p99 is 15–17% lower (1.04 against 1.24 ms). Aegis keeps a
  better p99.9 in M1 and 2% more batch throughput. Aegis gets there without any configuration.
- The same `scx_layered` layers **without** `preempt` (`20261119T152507Z-server02`) collapse
  like EEVDF: 254–274 req/s served at 50% (M1, M2), 16 at 2N hogs.
- Without contention the three are close; `scx_layered` has the best V2 tail.

Two invalid runs, kept but not used: `20261119T143031Z` and `20261119T144947Z` (and the
diagnostic `150409Z`). In `scx_layered` 1.1.4 the `CgroupContains` matcher placed no task in
its layer (`--stats`: `tasks=0` in both tenant layers, everything in the catch-all layer); a
minimal test (one `stress-ng` in a `srv02-api-*.scope`) reproduced it, and `CgroupRegex`
placed it. The API tenant then starved (0.2% of the machine, 99% of the requests dropped).

### Literature follow-up (2026-11-22): tuned EEVDF baseline and lock-holder inversion
Sources and verdicts: [`research/literature-aegis.md`](research/literature-aegis.md). Partial
mode, 3 rounds of 15 s, `aegis-x` = `--server`.

**Tuned EEVDF** (`20261122T093253Z-server02`). The 2026 cgroup study (arXiv 2611.23655) notes that
a batch tenant is best demoted with group-level idle, not per task: `SCHED_IDLE` on the hogs only
orders them inside their own cgroup, and the sibling API cgroup still faces the batch cgroup's
full weight. So the batch scope gets `CPUWeight=idle` (`cpu.idle=1`; config `eevdf-cgidle`, which
also runs the hogs under `SCHED_IDLE`). An earlier campaign (`20261122T091738Z`, task-level
`SCHED_IDLE` only, config `eevdf-idle`) is kept but is not a valid baseline for that reason.

| scenario | measure | EEVDF + cgroups | EEVDF + idle batch cgroup | Aegis | Aegis `--server` |
|---|---|---|---|---|---|
| M1 | end-to-end p99 | 209 ms | 205 ms | 2.1 ms | 1.3 ms |
| M1 | dropped | 37.9% | 9.1% | 0% | 0% |
| M1 | within 1 ms SLO | 0.01% | 0.9% | 96% | 98.3% |
| V5 | end-to-end p99 / dropped | 210 ms / 39.8% | 203 ms / 2.6% | 2.3 ms / 0% | 1.15 ms / 0% |
| M2 | end-to-end p99 | 219 ms | 205 ms | 4.2 ms | 1.24 ms |
| V4 | requests/s | 12.0k | 17.4k | 27.5k | 30.2k |

The idle batch cgroup is the best EEVDF setup (it drops far fewer requests), but it does not
bring the tail under 200 ms; Aegis's lead holds. Batch throughput, Aegis vs the idle batch
cgroup: −3 to −4% (default), −2 to −3% (`--server`); vs plain weights −8 to −13%.

**Lock-holder inversion** (UFS, arXiv 2605.02377; `20261122T093253Z` for L1 and
`20261122T112424Z` for L1 + L2). L1 = M1 plus `--bg-lock 4:2000:100`: 4 background threads in
the API process, each loop 2 ms of CPU then 100 µs of CPU *inside* the db stage's mutex, at
nice 19 (`SCHED_IDLE` in the EEVDF idle configuration). L2 is the control: the same threads and
CPU, but a 1 µs hold, so the CPU demand stays and the inversion goes. Run `112424Z`:

| measure | scenario | EEVDF + cgroups | EEVDF + idle batch cgroup | Aegis | Aegis `--server` |
|---|---|---|---|---|---|
| within 1 ms SLO | L2 | 0.01% | 0.26% | 66% | 80% |
| within 1 ms SLO | L1 | 0.01% | 0.03% | **11%** | 61% |
| dropped | L2 / L1 | 35% / 39% | 11% / 30% | 0.5% / **10.8%** | 0.3% / 0.8% |
| db lock wait p99.9 | L2 | 1.2 ms | 2.8 ms | 3.0 ms | 1.8 ms |
| db lock wait p99.9 | L1 | 2.8 ms | 5.8 ms | **19.8 ms** | 3.4 ms |
| bg hold wall p99 / max | L1 | 4.9 / 46 ms | 0.28 / 7.5 ms | 0.17 / **21 ms** | 0.11 / 4.3 ms |

(For reference, M1 without background threads: Aegis SLO 96%, db lock wait p99.9 47 µs.)
- The extra CPU alone (L2) costs Aegis 30 points of SLO; the inversion (L1 vs L2) costs 55 more
  and multiplies the db lock tail by 6.6. EEVDF moves much less, because its service is already
  past the 200 ms timeout.
- Mechanism (supported by the numbers, not traced): a nice-19 holder is a BATCH task. Preempted
  inside its critical section, it waits behind the hogs for a batch slice (20 ms). The holder's
  21 ms maximum hold wall equals that slice, and every db request waits behind it. `--server`
  (`--wake-llc-mode 9`) keeps the tail at 3.4 ms but still loses 19 SLO points.
- `SCHED_IDLE` holders under EEVDF make it worse (db lock p99 1.3 ms vs 0.1 ms): demoting
  background threads that share a lock with the latency path is itself an inversion.
- sched_ext cannot see who owns a userspace mutex. The fix therefore uses a proxy, the waker
  relation: `--cp-loan` (ADR 0034, opt-in). See below.

**Fix: `--cp-loan`** (2026-11-22, ADR 0034).
- Diagnosis: bpftrace on the `svc-bg` threads, plus a temporary per-path counter of off-CPU waits
  over 10 ms. Preemptions longer than 5 ms happened 147 times in 12 s (40 of them by a hog), and
  the waits over 10 ms took the BATCH path (147 of 156). A preempted or expired nice-19 holder
  re-enters BATCH behind every hog (vtime), and `dispatch_locality` can still pass it.
- Rule: a task that woke a latency-class task within the last second re-enters BATCH at the head,
  with a 1 ms slice, when preempted or expired. At most once per 20 ms it also preempts a
  `cpu_bound` task. `dispatch_locality` takes such a head first. Hogs never wake anyone.
- Rejected on the way (one round each): a move at the dispatch() after the latency task's block
  (rarely reached); a 1 ms extension at expiry (no effect); a BPF-timer move with preemption
  (L1 SLO 25% → 3%); the head insertion without the preemption (50 ms window: no effect; 1 s window: L1 SLO 35%, db lock
  p99.9 5 ms, one round).

`20261122T124202Z-server02` (3 rounds, Aegis vs `--cp-loan`):

| scenario | within 1 ms SLO | dropped | db lock wait p99.9 | batch throughput |
|---|---|---|---|---|
| L1 | 22.9% → 34.5% [16.5..52.2] | 8.2% → 7.7% | 10.6 → **1.1 ms** | −11.6% |
| L2 | 65.9% → 68.0% | 0.2% → 0.2% | 2.65 ms → **71 µs** | −8.4% |
| V4 | 0.3% → **60%** | 8.4% → **0.01%** | — | −9.5% |
| V5 / M1 / M2 | 95% → 98% | 0 | — | −5 to −10% |

- The lock tail is fixed. L1's SLO gain is variable: one round reached 93.7% in screening, the
  next three rounds 16–52%.
- The batch tenant pays 5–12%. The API tenant's background and stage threads take the head of BATCH
  ahead of the hogs.
- Screening `20261122T125240Z-quick` (2 rounds):
  - 0 A.D. replay beside 2N hogs **−50%** (18.4 → 9.2 s, turns over 50 ms 42 → 8): the game's
    workers wake its main thread;
  - Q9 p99 −39%;
  - but Q1 probe p99 +16% (9.7 → 11.2 µs) and Q2 interactive p99 +13%;
  - everything else within noise.
- Gate A: 0 failures at 0, 12 and 48 hogs.
- **Revised the same day (ADR 0034):** the first version also stamped tasks that an interrupt
  had merely landed on (FAIR-01 F3: hogs beside a probe got 6,800 loans). With the stamp limited
  to same-process wakers, the server gains above are gone (`20261122T135415Z`: L1 SLO 5.4%, db lock
  p99.9 20.7 ms, V4 0.3%). The game gain stays (0 A.D. −27%). **The L1 inversion is open.**
  Further filters and their diagnostics (`wg_in_irq` sees 5 of 8,868 timer wakeups; every
  cross-process waker is `cpu_bound`, hogs and busy server threads alike) are in ADR 0034: a fix
  needs the lock state (futex / owner), not the waker proxy.
- **Follow-up: real lock ownership, `--futex-boost`** (2026-11-22/23, ADR 0034, opt-in).
  - With the lock stage on a glibc mutex (`--lock-impl pthread`), an fentry program on
    `futex_wait()` names the holder of every contended wait.
  - The holder is **running in 96%** of those waits (41,400 of 43,000 per round), and in a shared
    run queue only 20 times.
  - Pulling it, re-queuing it or protecting it from preemption does not move L1 (4 rounds per
    variant). Preempting the CPU that holds it in its local queue costs SLO 26 → 5%.
  - Default Aegis itself ranges from 15% to 48% SLO on L1 between campaigns of the same hour,
    wider than any effect measured on L1 so far.
  - L1 is limited by the lock (100 µs holds on every db request's path), not by holder
    preemption: **closed as not a scheduling defect**. `--futex-boost` stays as an opt-in
    instrument.

## Consequences for the roadmap
- Axis B (critical path): both conditions hold on Aegis: stages queue under contention (H-B0,
  ~50 µs per request left on top of Aegis) and the waits-for relation is inferred at 95%
  precision (H-B1). SERVER-04 is GO in shadow mode first; the gain it can reach is bounded by
  that ~50 µs per request (12–14% of the service latency under contention).
- Axis C (isolation): EEVDF + cgroups is not a latency reference for mixed tenants; Aegis
  already gives the latency tenant its service, and `scx_layered` shows that knowing which
  cgroup is the latency tenant buys more at high load (V4: 0% against 6.5% dropped; p99 −15%).
  That is the case for SERVER-05: per-workload identity (SERVER-01) used to protect a latency
  tenant, measured against `scx_layered` with `preempt`, and the batch share (−8 to −12%
  throughput) measured with it.
- Uncontended service tails (V3 p99.9 +39%) and throughput (V1/V2) are the cases where EEVDF
  serves better.

## Acceptance checklist
- [x] Scenarios with ground truth, open and closed loop, tenants with weights.
- [x] Baselines EEVDF and EEVDF + cgroups (weights verified in effect); Aegis; `aegis-srv`.
- [x] H-B0 measured, verdict per scenario.
- [x] `scx_layered` (switch-all; matcher bug found and worked around).
- [x] H-B1 analysis (one topology).
- [ ] Fan-out and thread-pool scenarios; real servers.
