# Phase 13 — Wakeup graph (who wakes whom): research step

> 2026-11-14. Sub-agent `p13agent`, worktree `AEGIS-p13`, branch `p13-wakegraph`. **No policy
> change**: offline measurements under EEVDF (nothing loaded, no sudo), a new client/server
> workload, and a design note for a policy to implement after the Phase 11 cleanup.

## Summary

- **Wakeup relations are stable and highly predictable where they are simple**: pingpong,
  client/server (`rpc`), client → server → backend chain, pipe feeding (`io-pipe`): 90–100% of a
  task's wakeups come from its main partner, predicted out of sample, and a table of **4 slots per
  task** captures 98–100% of them online.
- **hackbench has no partner, it has groups**: each wakee has 14–21 distinct wakers, the main
  partner explains only 7% (hb4) of wakeups out of sample, and a K=4 table captures only 34–37% of
  them. On the other hand, the **groups of 40** (20 senders + 20 receivers) are clear-cut (99.9% of
  wakeups stay within the group) and a **filtered** label propagation finds them exactly (4 × 40,
  100% purity).
- **The `WF_SYNC` bit often lies**: it is set by sockets and pipes, but the waker goes to sleep
  right after (< 50 µs) in only 6–15% of hackbench wakeups and **0%** of `rpc` server → client
  wakeups (a saturated server that keeps going). It is true for pingpong, io-pipe and the
  `rpcchain` chain (99–100%). A co-location policy based on `SCX_WAKE_SYNC` alone would stack
  hackbench and `rpc` on the waker's CPU.
- **Under EEVDF, co-location of synchronous pairs already exists** (pingpong: 0% of wakeups to
  another LLC). Inter-LLC wakeups of a stable partner remain frequent elsewhere (`rpc`: 75–83%,
  `rpcchain`: 31%, hb4: 55–65%) but **cost no wakeup latency** (omn median `wake_ns` 1.2 µs in all
  cases): the possible gain is cache, not wait time.
- **Kernel compilation**: short-lived processes (1,886 tids in 10 s), unpredictable partner (4%
  out of sample), 57% of wakeups already on the same CPU (fork / `wait4`): nothing to gain.

Recommendation (detailed at the end of the document): **GO** for a filtered group label, used
first to **not preempt a task of the same group as the waker** (hackbench, the cause of the
Phase 09 storm); **conditional GO** for LLC co-location of a stable partner that has been
**measured** to go to sleep after the wakeup ("learned sync" bit); **NO-GO** for group vtime and
for any decision based on raw `SCX_WAKE_SYNC`.

## 1. Measuring the wakeup graph (offline, EEVDF)

### Method

- Script `benchmarks/scripts/wakegraph.sh`, analysis `benchmarks/scripts/wakegraph-report.py`
  (exact definitions at the top of the file). Campaign
  `benchmarks/results/20261114T155933Z-p13-wakegraph/` (`report.md`, `summary.json`,
  `campaign.json`, `runs.jsonl`, `topology.txt`); 2 repetitions, 9 workloads, all rc = 0,
  `sched_ext` `disabled` throughout the campaign (launched via `devlock.sh build`, it waited for
  the end of the main agent's campaigns).
- Each workload is launched **by omn** (`omn trace sched.wakeup,sched.slices -m trace -e raw`,
  process tree followed from `sched_process_fork`):
  - `sched.wakeup` = `raw_tp sched_waking`, **in the waker's context**: waker tid/comm, CPU where
    the wakeup is issued, interrupt context, wakee tid/comm;
  - `sched.slices` = one slice per pass on a CPU (CPU, duration, state at exit, `wake_ns`).
  Placement (waker's CPU vs CPU of the wakee's next slice), "sync" (the waker leaves the CPU to
  sleep < 50 µs after the wakeup) and wakeup latency follow from this.
- Each workload also runs **without omn** (same command) to measure the observer effect.
- Machine: Ryzen 9 3900X, 24 CPUs, **4 LLCs** (CCXs of 3 cores / 6 CPUs), kernel 7.2.11, EEVDF.
- Workloads (N = 24): `hb24` = `perf bench sched messaging -g 24 -l 1500` (sockets, R5 shape),
  `hb24p` (same with `-p`, pipes), `hb4` (`-g 4 -l 6000`), `pp` = `synth-load pingpong --threads 8`
  (5–20 µs of work), `iopipe` = `synth-load io-pipe --threads 8 --rate 1000`, `inter` =
  `synth-load interactive --threads 8` (timer wakeups: **negative control**), `rpc` =
  `synth-load rpc --clients 24 --servers 4 --req-us 20`, `rpcchain` =
  `synth-load rpc --clients 24 --servers 4 --backends 2 --req-us 10 --backend-us 10 --think-us 200`,
  `kbuild` = `make -j24 kernel/` (private objects `~/.cache/aegis/kbuild-p13`, deleted before each run).

### Integrity and limits of the measurement

| workload | wakeups seen / lost (rep 1) | observer effect (metric without omn → with) |
|---|---|---|
| hb24 | 56,682 / **861,701** (94% lost) | 2.00 → 2.13 s (+6%) |
| hb24p | 23,828 / **1,261,849** (98%) | 0.84 → 0.95 s (+12%) |
| hb4 | 270,458 / 258,070 (49%) | 1.46 → 1.58 s (+8%) |
| pp | 608,650 / 0 | 110 → 101 k round trips/s (−8%) |
| iopipe | 27,085 / 0 | identical (imposed rate) |
| inter | 2,846 / 0 | identical |
| rpc | 788,481 / 139,858 (15%) | 160 → 154 k req/s (−4%), p99 257 → 268 µs |
| rpcchain | 889,237 / 419,400 (32%) | 83.4 → 76.4 k req/s (−8%), p99 212 → 271 µs |
| kbuild | 9,458 / 0 | 10.8 → 11.2 s |

- The `sched.wakeup` ring (256 KiB, drained every 10 ms) caps at about **470 k wakeups/s**
  (documented by omn, `examples/sched-wakeup-loss.yml`). hackbench with 24 groups emits ~460 k
  wakeups/s **in bursts**: 94–98% losses. The `hb24`/`hb24p` numbers below are therefore valid
  only for the coarse structure; **hb4** (49% losses, spread out) and the known structure of
  hackbench (each sender writes to each of the 20 receivers of its group) carry the conclusions on
  hackbench. No sampling kernel filter in omn (the grammar has no modulo).
- Losses bias absolute counters and temporal metrics (table, Jaccard), not the identity of the
  observed pairs.
- `WF_SYNC` is not visible from `sched_waking`: the "sync" column is a **behavioral proxy** (does
  the waker sleep right after?), which is in fact what the flag claims to announce.

### Results per workload (rep 1 / rep 2 when they differ; `report.md` has everything)

**Graph volume and shape**

| workload | wakeups/s (seen) | internal task→task | distinct edges | active edges / 100 ms | new edges/s (after 10%) | distinct wakers per wakee (med / max) |
|---|---|---|---|---|---|---|
| hb4 | 165 k (≈ 330 k real) | 99.9% | 3,366 | 2,339 | 181 | 21 / 21 |
| hb24 | (losses) | 100% | 13,623 | 2,284 | 6,387 | 14 / 21 |
| pp | 199 k | 99.6% | 17 | 8 | 2 | 2 / 3 |
| iopipe | 8.9 k | 88.6% (11% irq: feeder timer) | 22 | 8 | 2 | 2 / 5 |
| inter | 0.9 k | 0.6% (99% timers) | 13 | 7 | 3 | – |
| rpc | 258 k | 99.8% | 119 | 27 | 12 | 4 / 14 |
| rpcchain | 290 k | 81.8% (17.5% irq: "think" timers) | 102 | 56 | 0–4 | 2 / 12 |
| kbuild | 0.9 k | 40% | 2,095 | 31 | 158 | 2 / 100 |

**Partner predictability** (coverage = share of a wakee's wakeups issued by its k most frequent
wakers; out of sample = top-k learned on the 1st half, counted on the 2nd; table = online
simulation of a bounded table per wakee, +1 per wakeup, ÷2 every 100 ms, replacement of the
smallest slot)

| workload | top1 / top4 (in sample) | top1 / top4 (out of sample) | table K=1 / 2 / 4 / 8 | K=4: waker = max slot | Jaccard 100 ms | top1 stable from one window to the next |
|---|---|---|---|---|---|---|
| hb4 | 7% / 25% | 4–5% / 17–20% | 20 / 25 / 34–37 / 53–55% | 7–8% | 0.90 | 6–8% |
| hb24 (losses) | 24–36% / 58–75% | 1–3% / 11–16% | 40 / 48–53 / 57–58 / 62–64% | 31–40% | 0.15–0.31 | 4–17% |
| pp | 100% | 100% | 100% for all K | 100% | 0.99 | 100% |
| iopipe | 99.9% | 100% | 99.9% | 99.9% | 0.99 | 100% |
| inter (control) | – (17 internal wakeups) | – | 6–18% | – | – | – |
| rpc | 100% | 100% | 100% | 100% | 0.98 | 100% |
| rpcchain | 92% / 98% | 92% / 98% | 90 / 97 / 98 / 100% | 92% | 1.00 | 100% |
| kbuild | 35% / 75% | 3–4% / 4% | 25 / 28 / 31 / 35% | 18% | 0.09 | 3–21% |

Reading: in hackbench, the **set** of a task's wakers is stable (Jaccard 0.90 on hb4: always the
20 senders of its group) but **the** partner changes with every message (top1 stable 6–8%): a
pair table is useless, a notion of group is not. On the waker side (table indexed by the waker),
`rpc` drops to 79% and `iopipe` to 0%: the relations are "one server → many clients", so the
table must be indexed by the **wakee**.

**Groups, synchrony, placement under EEVDF**

| workload | groups (edges ≥ 1% and ≥ 3) | wakeups within group | "sync" (waker sleeps < 50 µs) | waker continues > 1 ms | placement same CPU / SMT / same LLC / other LLC | waker LLC = wakee's previous LLC |
|---|---|---|---|---|---|---|
| hb4 | 4 × 40 | 99.9% | 10% | 18–19% | 14–19 / 5–6 / 18–21 / **54–63%** | 32–39% |
| hb24 (losses) | 24 × ~32 (rep 2) | 76–99% | 11–15% | 34–46% | 22–31 / 15–20 / 20–35 / 23–34% | 60–76% |
| hb24p (losses) | 24–26 | 86–91% | 6–8% | 5–9% | 20–22 / 16–24 / 20–21 / 35–42% | 42–65% |
| pp | 4 × 2 | 100% | **100%** | 0% | 13–16 / 38–40 / 46–47 / **0%** | 99.9% |
| iopipe | 1 × 9 | 100% | 99.9% | 0% | 0 / 3–8 / 24–31 / 61–73% | 27–39% |
| rpc | 2–4 | 100% | **0%** | 92–95% | 0 / 5–8 / 12–17 / **75–83%** | 17–25% |
| rpcchain | 2 × 15 | 100% | 98.9% | 0% | 1.5 / 11 / 56 / 31% | 68% |
| kbuild | 22–25 (small) | 27–28% | 3.8% | 13% | **57%** / 1–2 / 12 / 28–30% | 54–56% |

**Wakeup latency by placement** (omn `wake_ns`, median): 1.0–1.6 µs for pp, `rpc`, `rpcchain`,
iopipe **whatever the placement**, including to another LLC (`rpc`: 1.1 µs inter-LLC versus
1.2 µs same LLC); the **same CPU** is the worst case (pp 1.8–2.0 µs, `rpcchain` 15 µs: the wakee
waits for the waker to release the CPU). Under hackbench (saturated machine), tails are 3–4 ms
(hb4) and 11–28 ms (hb24) everywhere, unrelated to placement.

**Groups detectable online?** Simulation of what BPF can do in `ops.runnable` (writing only into
the wakee):

| workload | naive min-label propagation | **filtered** propagation (adopts the waker's label only if it is the max slot of a decaying K=4 table with ≥ 2 wakeups) |
|---|---|---|
| hb4 | 1 label for 161 tasks (25% purity) | **5 labels: 4 × 40 + the parent, 100% purity, 100% of wakeups intra-label** |
| hb24 (losses) | 1 for 961 | 98–280 labels, the largest 682–691 (data too sparse) |
| pp | 1–4 | 4 × 2 + parent (rep 1); rep 2: a stray stable edge merges 3 pairs |
| rpc / rpcchain | 1–2 | 4–5 (one per server) / 2 × 15–16 (one per backend), purity 76–100% |
| iopipe | – | 7–10 (the feeder, created after the workers, has a larger tid: the "min" rule does not propagate in the feeder → workers direction) |
| kbuild | 1,854 | 1,886 (short-lived tasks) |

Naive propagation always fails: the parent (smallest tid) wakes each child once at startup (and
at exit), and the minimal label is never undone. The "stable partner" filter is enough on
hb4/rpc/rpcchain. Two defects remain to handle in the policy: merges that are never undone (plan
an expiry, e.g. reset to its own tid after 1 s without confirmation) and the asymmetry of the min
rule (also write into the waker, see the note).

## 2. Client/server workload `synth-load rpc`

`workloads/src/rpc.rs`, wired into `synth-load` (`synth-load rpc --help`). All threads in one
process, connected by pairs of Unix `SOCK_STREAM` sockets (hence `WF_SYNC` wakeups via
`sock_def_readable`, like hackbench):

- `--clients C` closed-loop clients: 24-byte request (client, sequence, timestamp), wait for the
  reply, round-trip latency recorded, then uniform random think time in `[0, 2T]`
  (`--think-us T`, 0 by default);
- `--servers S` servers (client i → server i % S) multiplexing their clients with `poll(2)`,
  `--req-us X` µs of CPU (thread CPU time) per request;
- `--backends B` (optional, ≤ S): server j forwards each request to backend j % B and waits for
  its reply (`--backend-us`) before answering: client → server → backend chain.
- Thread names `rpc-cli-*`, `rpc-srv-*`, `rpc-be-*` and tids in the JSON: ground truth for the
  wakeup graph.
- JSON output `aegis.synth/v1`, `kind: "rpc"`: latency percentiles (p50…p99.9, max), throughput
  (req/s), min/max requests per client (fairness), `mismatches` (replies that do not match the
  request: must be 0, exit code 1 otherwise).
- Unit tests (`cargo test -p aegis-workloads`, 24 tests, all green): argument parsing and
  refusals, message format, topology, and a real 200 ms run (4 clients, 2 servers, 1 backend)
  that checks that each request goes through a server and the backend, 0 mismatches.
  `cargo clippy -D warnings` clean.

Measurements under EEVDF (without omn, 3 s, 2 repetitions): `rpc` 24/4, 20 µs → **159–160 k
req/s, p99 257–259 µs** (the 4 servers are saturated: bound 200 k req/s); `rpcchain` 24/4/2,
10+10 µs, 200 µs think time → **83.4–83.5 k req/s, p99 207–212 µs**.



## Design note: "wakeup partners" policy (not implemented)

### What kernel 7.2.11 provides at wakeup time (checked in the sources)

References: `~/.cache/aegis/apps/linux-7.2.11` (same version as the host).

| question | answer | reference |
|---|---|---|
| In `ops.select_cpu`, is `current` the waker? | **Yes.** `try_to_wake_up()` calls `select_task_rq()` in the caller's context; the kernel itself relies on it: `scx_select_cpu_dfl()` takes `smp_processor_id()` and `current` as the waker's CPU/task on `SCX_WAKE_SYNC`. | `kernel/sched/core.c:4417`, `kernel/sched/ext/ext.c:3510`, `kernel/sched/ext/idle.c:525-560` |
| `wake_flags` / `SCX_WAKE_SYNC` | Only in `select_cpu` (`SCX_WAKE_SYNC = WF_SYNC`, "waker goes to sleep after wakeup"). `enqueue`/`runnable` receive `enq_flags`, without the sync bit. | `ext/internal.h:1242-1244`, `sched.h:2495`, `ext.c:3510` |
| Who sets `WF_SYNC`? | Pipes (`pipe_write`/`pipe_read`) and sockets via `sock_def_readable` → `wake_up_interruptible_sync_poll`; hence hackbench (Unix sockets or `-p` pipes), our `pingpong`, `io-pipe` and `rpc`. A timer, a futex, `wait4` do not set it. | `fs/pipe.c:493,666,693`, `net/core/sock.c:3665`, `net/unix/af_unix.c:1790,2293` |
| In `ops.runnable` (and `ops.enqueue`) of a wakeup, is `current` the waker? | **Yes as long as Aegis does not set `SCX_OPS_ALLOW_QUEUED_WAKEUP`**: without this flag, `ttwu_queue_cond()` refuses the remote wakeup queue for an SCX task, and activation (hence `enqueue_task_scx` → `ops.runnable`) happens synchronously in `try_to_wake_up`, in the waker's context. With the flag, activation would go by IPI to the target CPU and `current` there would be anyone. | `core.c:4029-4035,4091`, `ext.c:5301-5319`, `ext.c:2088`; `aegis.bpf.c` `.flags = SCX_OPS_SWITCH_PARTIAL` |
| Cases where `select_cpu` is **not** called | Task bound to a single CPU (`nr_cpus_allowed == 1`), `WF_EXEC`, and wakeup of a task still on its queue (`ttwu_runnable`, neither `select_cpu` nor `runnable`). `sched_waking` (what omn measures) is emitted before this last test: omn also counts these "free" wakeups. | `core.c:3636`, `ext.c:3496`, `core.c:4322,4347` |
| Wakeup from an interrupt | `current` is the interrupted task, unrelated to the wakeup (omn measured it: "finding 48", `omniscient/src/bpf/wakeup.rs` header). The context must be tested (`bpf_in_interrupt()`, `third_party/scx/scheds/include/bpf_experimental.h:657`) and these wakeups ignored, as well as `current->pid == 0` (idle). | — |
| Concurrency | `select_cpu` holds `p->pi_lock` but not the waker's rq lock; the state of **p** is serialized (pi_lock), not the waker's. The table therefore lives in the storage of the **wakee** (p). The waker runs `try_to_wake_up` with interrupts disabled (`raw_spinlock_irqsave`): its own callbacks cannot run at the same time on its CPU, so a single-word write into its storage (timestamp, label) is acceptable if readers tolerate a stale value; nothing more. | `core.c:4316` (`scoped_guard(raw_spinlock_irqsave, &p->pi_lock)`) |

Prior art in `third_party/scx`: `scx_lavd` reads `bpf_get_current_task_btf()` in `ops.runnable`
for wakeup frequency and criticality propagation (`scx_lavd/src/bpf/main.bpf.c:1603-1690`,
filters ksoftirqd and `real_parent`), `scx_cosmos` / `scx_bpfland` do "wake-affine" by shared
`mm` and drop `SCX_WAKE_SYNC` as an option (`scx_cosmos/src/bpf/main.bpf.c:1304-1345`,
`scx_bpfland/src/bpf/main.bpf.c:563`).

### Proposed structure

Bounded per-task table in the existing storage (`tw_state`, `taskwin.bpf.h`), in the wakee's
storage:

```c
struct wg_partners {          /* 28 bytes */
	__u32 tid[WG_K];          /* WG_K = 4: wakers seen (kernel pid = tid) */
	__u16 score[WG_K];        /* +256 per wakeup, halved per elapsed 100 ms period */
	__u32 epoch;              /* period (now >> 27 ≈ 134 ms) of the last decay */
};
```

- **Recording** in `ops.runnable` (called for all wakeups, bound tasks included, and already
  instrumented): if `SCX_ENQ_WAKEUP`, no interrupt, `current` ≠ idle and ≠ p: lazy decay
  (`score >>= min(epoch_now - epoch, 15)`), linear search for `current->pid` in 4 slots, `+256`
  (saturated) or replacement of the slot with the smallest score.
- **Reading** in `ops.select_cpu` (placement decision) and in the preemption path of
  `ops.enqueue`: "is the waker p's main partner?" = its slot has the max score.
- **Sampling**: if the measured cost exceeds the budget, record only one wakeup out of N (per-task
  counter, no `bpf_get_prandom_u32` in the hot path); reading stays systematic (one comparison
  over 4 slots).
- **Estimated cost** (to be measured with `bpf_stats`, allowed for the main agent):
  `bpf_get_current_task_btf` (inline, ~1 ns) + context test (per-CPU read of `preempt_count`,
  ~2 ns) + p's storage is already fetched by `tw_on_wakeup` + 4 comparisons and one write into an
  already hot cache line: **≈ 20–40 ns, 80–160 cycles at 4 GHz**, i.e. 1–2% of the current
  ~2.2 µs of the wakeup path. The cost risk lies elsewhere: any **decision** that adds a CPU
  search (masks, `scx_bpf_pick_idle_cpu` within an LLC) costs 100–750 ns (Phase 07 measurement).

### Candidate policies and recommendation

| # | idea | what the data says | expected effect | risk | verdict |
|---|---|---|---|---|---|
| A | **Filtered group label** (wakee's K=4 table + adoption of a stable partner's label), used to **not preempt a task of the same group as the waker** (nor the victim of an intra-group wakeup) | hackbench groups found exactly (hb4: 4 × 40, 100% intra); the Phase 09 storm (8.7 M preemptions for 9.6 M wakeups) is precisely receiver → sender of the same group | hackbench: duration ≈ EEVDF without depending on `--victim-local`; frees preemption for what is outside the group (probe) → lead for the probe p99.9 12 ms vs 8 ms | a false group (merge) removes legitimate preemptions; mitigation: label expiry, cap the estimated size, act only if the waker is itself in LAT/BATCH | **GO** (option off by default) |
| B | **LLC co-location of a stable partner**, only if the waker is **measured** as going to sleep after its wakeups (per-task "learned sync" EWMA) | real sync: pp, iopipe, rpcchain 99–100%; false for hackbench (6–15%) and `rpc` (0%); EEVDF already keeps pp on the LLC (0% inter-LLC); `rpcchain` 31% inter-LLC; identical latency whatever the LLC | cache gain only (fewer LLC misses, fewer migrations: overlaps Phase 12), no wakeup latency gain; to be measured with omn `cpu.cache_misses` | stacking on a busy CPU (same CPU = worst latency: 15 µs vs 1.2 µs in `rpcchain`); searching for an idle CPU in the waker's LLC costs 100–750 ns | **Conditional GO**, after Phase 12 (same placement mechanism), never towards the waker's own CPU |
| C | Co-location on raw `SCX_WAKE_SYNC` | the bit is false for hackbench and `rpc` | – | stacking → Phase 09-style storm | **NO-GO** (already done, with safeguards, by `scx_select_cpu_dfl`, `idle.c:525-560`, which Aegis calls) |
| D | Group vtime (the group shares a budget) | clear-cut groups only on hackbench / rpc; kbuild without structure | unknown; affects fairness | complexity, fairness, interactions with the classes | **NO-GO** for now (to reconsider in Phase 18, hierarchy) |
| E | Pair table to "not preempt **the** partner" | predictable for pp/rpc (100%), useless for hackbench (top1 stable 6–8%) | – | – | absorbed by A (the group contains the pair) |
| F | Nothing for kbuild / short-lived workloads | 1,886 tids in 10 s, 4% predictable, 57% already same CPU | none | table cost for nothing | do nothing; do not allocate a table before N wakeups |

### Suggested implementation details for A (then B)

1. `tw_state` += `struct wg_partners` (28 B) + `__u32 group` + `__u16 sync_ewma` (‰) +
   `__u64 last_wake_issued_ns`.
2. `ops.runnable(p, SCX_ENQ_WAKEUP)`: `w = bpf_get_current_task_btf()`; ignore if
   `bpf_in_interrupt()`, `w->pid == 0`, `w == p`, or `w` outside SCHED_EXT (no storage); update
   **p**'s table; if `w` is the max slot with score ≥ 512 and `group(w) < group(p)` →
   `group(p) = group(w)`; if `group(p) < group(w)` → write `group(w)` (single-word write into the
   waker's storage: it runs `try_to_wake_up` with interrupts disabled, none of its own callbacks
   can run at the same time; reads elsewhere tolerate a stale value). Also write
   `w->last_wake_issued_ns = now`.
3. `ops.stopping(p, runnable=false)` (p goes to sleep): `sync_ewma(p)` ← 1 if
   `now - last_wake_issued_ns(p) < 50 µs`, 0 otherwise (EWMA α = 1/8) — this is the "sync" metric
   of this document, computed by the policy itself.
4. Wakeup preemption (`enqueue`, `kick`/victim path): do not choose as victim a task `v` with
   `group(v) == group(p)` when the current waker is of the same group; count these refusals
   (`AEGIS_CNT_WG_NOPREEMPT`).
5. Expiry: `group` reset to its own tid if the table has not been confirmed for 1 s (lazy decay:
   epoch test at each runnable).
6. Cost to report: `bpf_stats` of `aegis_runnable` and `aegis_enqueue` before/after (budget from
   the Part II header: no cost added to the hot path without a measured tail/throughput gain).

### Measurement plan (after implementation, main agent, partial mode)

```sh
# 0. build + tests
DEVLOCK_AGENT=main scripts/devlock.sh build -- make build test
# 1. cost per wakeup (bpf_stats allowed by 50-aegis)
sudo sysctl kernel.bpf_stats_enabled=1   # then =0 at the end
scripts/devlock.sh bench -- scripts/gate-a.sh            # with and without --wake-group
# 2. hackbench + probe (Phase 13 exit criterion: duration and probe p99.9 ≤ EEVDF)
scripts/devlock.sh bench -- benchmarks/scripts/phase09.sh --reps 3 --scheds eevdf,p10,p13a --only R5
# 3. no regression of latencies under load
scripts/devlock.sh bench -- benchmarks/scripts/phase06.sh --reps 3 --scheds eevdf,p10,p13a
# 4. client/server and pairs under each scheduler (throughput, p99), tree in SCHED_EXT
chrt -e 0 target/release/synth-load rpc --clients 24 --servers 4 --req-us 20 --duration 10s
chrt -e 0 target/release/synth-load rpc --clients 24 --servers 4 --backends 2 --req-us 10 --backend-us 10 --think-us 200 --duration 10s
chrt -e 0 target/release/synth-load pingpong --threads 8 --work-min 5us --work-max 20us --duration 10s
# 5. independent cross-check (omn): the same wake-graph campaign, with the tree under Aegis,
#    to compare placement / inter-LLC / wake_ns with EEVDF (to add: --sched to wakegraph.sh)
DEVLOCK_AGENT=main scripts/devlock.sh build -- benchmarks/scripts/wakegraph.sh --reps 2
```

`p13a` = P10 profile + `--wake-group` (proposed name). For B, add `cpu.cache_misses` /
`sched.migrations` (omn) on `rpcchain` and pp, and the S6 cache walk.

## Test plan (this step)

- [x] `synth-load rpc`: unit tests (5 new) + real runs without mismatches.
- [x] EEVDF wake-graph campaign, 9 workloads × 2 repetitions, raw data kept
  (`raw/*.omn.d/{wake,slices}.csv.gz`, `meta.json`, `analysis.json`; files > 1 MB are listed in
  the folder's `.gitignore` and stay on the machine).
- [x] Kernel references checked in `linux-7.2.11` (table above).
- [ ] Policy: **not implemented** (waits for Phase 11; `aegis.bpf.c` untouched).
- [ ] Loss-free hackbench measurement: impossible with omn at 24 groups (capped ring); a
  measurement on the Aegis side (counters in the policy) will replace it.

## Acceptance checklist (research step)

- [x] wakeup graph numbers per workload (volume, edges, coverage, persistence, groups, sync,
  inter-LLC placement under EEVDF), explicit measurement limits
- [x] client/server workload with latency and throughput in JSON, tested
- [x] design note with kernel references, estimated cost, policies, risks, measurement plan
- [x] GO / NO-GO recommendation per idea
- [ ] Phase 13 exit criterion (hackbench ≤ EEVDF): depends on the implementation of A


## Implementation and A/B on the host (main agent, 2026-11-14)

`--wake-group` (option, disabled by default; campaign config `p13a` = P10 + `--wake-group`):
table of 4 wakers per task in `tw_state` (decay per ~134 ms epoch), adoption of the smallest
group id when the waker is the main partner (≥ 2 recent wakeups), in both directions; expiry
after ~1 s without confirmation; wakeups from an interrupt ignored (per-CPU `__preempt_count`,
kernel 7.2; no filter if the symbol does not exist). Use: `try_claim` refuses as victim a CPU
whose task is in the wakee's group (`cpu_ctx.grp`, the structure stays at 64 bytes,
`_Static_assert`).

Validation: Gate A (0/12/48 hogs, 0 failures, `20261114T1650*`/`1651*`); no ejection (12 stops
`SCX_EXIT_UNREG`). Data: `*-p13-pairs/` (BPF cost, rpc, pingpong, short hackbench; 3 rotated
rounds), `20261114T165750Z-phase09` (R1, R5, R7), `20261114T170939Z-phase06`.

**The mechanism works**: ~1,300 group adoptions and 1.0–2.0 M refused preemptions per run of the
`p13-pairs` series (out of 1.4–1.8 M wakeups).

**Cost** (`bpf_stats`, mean per call, 3 rounds): `runnable` 101–113 → 174–182 ns (+~75 ns),
`enqueue` 503–545 → 586–651 ns (+~80 ns); i.e. ~150 ns per wakeup (research-step estimate:
20–40 ns; ~7% of the wakeup's BPF budget).

| metric, median [min..max] | EEVDF | P10 | P10 + wake-group |
|---|---|---|---|
| R5 hackbench (s) | **19.3** | 21.2 | 21.1 |
| R5 probe p50 / p99.9 (µs) | 10.6 / **7,849** | 17.2 / 12,109 | **15.3 / 10,739** [10,450..11,322] |
| short hackbench -l 6000 (s) | **7.78** | 8.72 | 8.47 |
| R1 probe p99.9 (µs) | 2,766 | **51** | 67 |
| R7 encoding (s) | 16.1 | 12.1 | **10.6** |
| R7 interactive p99 (µs) | 3,881 | 205 | **169** |
| synthetic S1–S6 (latencies, throughputs, fairness) | — | — | identical to P10 within noise |
| rpc 24 clients / 4 servers: req/s; p999 (µs) | **159,300; 271** | 144,100; **21,090** | 143,700; 21,090 |
| rpc chain (backends): req/s; p99 (µs) | **82,870; 213** | 67,280; 335 | 66,750; 339 |
| pingpong (round trips/s) | **531,400** | 495,100 | 464,800 [456,100..488,500] |

**Verdict.** Real but limited gain on the target: probe under hackbench −11% (p50 and p99.9,
disjoint ranges), desktop encoding −12%, short hackbench −3%; no synthetic regression; cost
~150 ns/wakeup; pingpong maybe slightly worse (overlapping ranges). **Phase 13 exit criterion not
reached** (hackbench at the EEVDF level). Option kept, not default.

**Finding**: the client/server workload `synth-load rpc` reveals an Aegis weakness absent from the
previous campaigns: −10% throughput, and a **p999 of 21 ms versus 0.27 ms under EEVDF** (P10 as
well as P13a, 3/3 rounds). The chain with backends loses 19% throughput. Priority lead: the
saturated servers are probably classified `cpu_bound` then preempted by each woken client (same
pattern as hackbench), or wait behind the `BATCH` queue; to be diagnosed with the counters and
`--trace` (Phase 13 bis), and to be added to the standard campaigns.

## Phase 13b — `--tick-local` (wait in the local queue), A/B on the host

Diagnosis (R8, P10): 2.33 M wakeups out of 2.33 M are direct insertions on an idle CPU
(`select_cpu`); ~0.06% of client wakeups wait ≥ 4 ms, the worst ~21 ms = a 20 ms slice of a
`cpu_bound` server started on that CPU before the client. `--tick-local`: at the tick, a
non-interactive slice is also ended when the **local** queue has waiting tasks.

| R8 client/server (median) | EEVDF | P10 | P10 + `--tick-local` |
|---|---|---|---|
| requests/s | **159,238** | 145,454 | 143,701 |
| p99 (µs) | 258 | **241** | 1,110 |
| p99.9 (µs) | **281** | 21,090 | 1,214 |

The diagnosis is confirmed (p99.9 ÷17) but the tick bound (1 ms) degrades p99: too coarse a fix.
R9 (rpc chain, −19% throughput, p99 +63%) is changed by neither option: another cause, to be
diagnosed. Next: watch the local queues with the 250 µs timer (`--local-timer`).

## Phases 13c / 13d — local timer and local yield (short A/Bs on the host)

Data: `20261114T223232Z-phase09` (13c) and `20261114T233743Z-phase09` (13d), R1, R5, R8, R9,
3 rounds, Gate A of each option (0/12/48 hogs): 0 failures.

| R8 client/server (median) | EEVDF | P10 | `--tick-local` | **`--local-timer`** | `--local-yield` |
|---|---|---|---|---|---|
| requests/s | **159,400** | 145,000 | 143,700 | 139,700 | 145,300 |
| p99 (µs) | 259 | **243** | 1,110 | 469 | 241 |
| p99.9 (µs) | **282** | 21,090 | 1,214 | **500** | 21,088 |

- **13c `--local-timer`** (the 250 µs LAT timer also watches the local queues of CPUs running a
  CPU-bound task): p99.9 ÷42, but p99 ×1.9 and throughput −4%. Option kept.
- **13d `--local-yield`** (a non-interactive task that starts while the local queue has waiters
  yields immediately): **no effect alone** (the hypothesis "two wakeups pick the same idle CPU" is
  therefore false; the exact cause of the 21 ms remains to be established), and a **livelock**
  when combined with the local timer: in round 1, 842 million yields in 1,800 s, the R1
  compilation took 1,748 s instead of 28 — two CPU-bound tasks in a local queue keep yielding the
  CPU to each other. **The sched_ext watchdog did not detect it** (the tasks do run, briefly); the
  scheduler stopped at its maximum lifetime (1,800 s), cleanly. **Option removed** (revert
  `e63f60e`). Lesson: a "yield if someone is waiting" mechanism must check the class of the
  waiter, and the bounded-lifetime safeguard (Phase 01) is what gave the machine back.
- R9 (rpc chain, −18% throughput): unchanged by all options.

## Phase 13e — `--sync-guard`: root cause of the 21 ms R8 p99.9

**Diagnosis** (taskwin traces from the Phase 15 capture, `p10-R8-r1`): all rpc clients have a
`wake_lat.max` of **20.99 ms** (EEVDF: 0.3 to 2 ms). The 4 servers never sleep (15 s bursts:
`poll` always finds work); they are `cpu_bound` tasks with a 20 ms slice. The server replies
through a Unix socket, so the wakeup is **sync**. In `scx_select_cpu_dfl()`
(`kernel/sched/ext/idle.c:525-559`), a sync wakeup returns **the waker's CPU** as "idle" as soon as
its local queue is empty and a CPU is free elsewhere. The kfunc then returns `is_idle = true`
(`idle.c:1026`). Aegis inserts the client directly into that CPU's local queue, where it waits
for the end of the server's slice (20 ms + 1 tick). That is why `--tick-local` (1.2 ms) and
`--local-timer` (500 µs) only mitigated the symptom.

**Fix** (`--sync-guard`, option, cost: one task-storage read per sync wakeup):
`aegis_select_cpu` clears `SCX_WAKE_SYNC` when the waker is not an Aegis latency-class task. This
covers `cpu_bound` wakers and fair tasks in partial mode. `select_cpu_dfl` then looks for a truly
idle CPU. Counter `sync_guard`.

**Host A/B** (`20261115T084359Z-phase09`, 3 rounds, R1/R5/R8/R9; Gate A 0/48 hogs: 0 failures;
9 instances, no ejection):

| metric | EEVDF | P10 | P10 + sync guard | + local timer |
|---|---|---|---|---|
| R8 p99.9 (µs) | 388 | 21,091 | **285** | 285 |
| R8 p99 (µs) | 259 | 242 | 282 | 282 |
| R8 req/s | 159,010 | 145,252 | 144,650 | 144,688 |
| R9 req/s | 83,420 | 68,285 | 68,335 | 68,133 |
| R5 hackbench (s) | 19.1 | 21.3 | 21.0 | 21.2 |
| R5 probe p99 (µs) | 2,913 | 3,250 | 2,791 | 3,937 |
| R1 compilation (s) | 28.7 | 27.1 | 27.9 | 27.6 |
| R1 probe p99.9 (µs) | 2,739 | 54 | 54 | 81 |

R8 p99.9 **÷74**, now better than EEVDF. The rest is unchanged within the noise band. The local
timer adds nothing on top anymore. Still open: the rpc throughput gap (−9% R8, −18% R9,
unchanged, hence another cause) and R8 p99 +16% versus P10. Promotion to default: full campaign
S1–S6 + R1–R9 (`p10` versus `p13s`) before deciding.

## Phase 13f — `--prev-idle`: migrations of rpc chains

**Diagnosis** (taskwin traces, Phase 15 capture, `p10-R9-r1`): under P10, 53% of R9 client
wakeups change CPU (EEVDF: 12%), 87% for the backends (EEVDF: 7%), queue wait 7–11 µs versus
1.4 µs. `scx_select_cpu_dfl()` prefers any fully idle core (LLC, node, then anywhere) to an idle
`prev_cpu` whose SMT sibling is busy (`ext/idle.c:560-625`).

**Option** `--prev-idle`: `aegis_select_cpu` first claims `prev_cpu` if it is idle
(`scx_bpf_test_and_clear_cpu_idle`), otherwise the default search. Counter `prev_idle`.

**Host A/B** (`20261115T115053Z-phase09`, 3 rounds; Gate A 0/48 hogs: 0 failures; no ejection):

| metric | EEVDF | P10 (sync guard) | P10 + prev-idle |
|---|---|---|---|
| R9 req/s | 83,764 | 68,248 | **75,429** (+10.5%) |
| R9 p99 (µs) | 200 | 327 | 271 |
| R9 p99.9 (µs) | 263 | 397 | 338 |
| R8 req/s | 159,757 | 145,498 | 146,623 |
| R8 p99.9 (µs) | 282 | 285 | 285 |
| R5 hackbench (s) | 19.2 | 21.2 | 21.4 |
| R1 compilation (s) | 28.8 | 27.5 | 28.4 |
| R1 probe p99.9 (µs) | 2,749 | 55 | 79 (within the spread) |

The R9 throughput gap with EEVDF goes from −18% to −10%. Stays an option: promotion after a full
campaign (S1–S6 + R1–R9), after the `--victim-local` fix of Phase 18.
