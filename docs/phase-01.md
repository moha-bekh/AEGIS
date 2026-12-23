# Phase 01 — Minimal instrumented scheduler (`aegis`)

State: **implemented, built and tested unprivileged; never loaded** (Gate A blocked).
Sources of truth cited: Linux v7.2.11 (`third_party/linux`), lines indicated.

---

## Part 1 — How Linux schedules: the mechanisms

### 1.1 Runqueues (`struct rq`)

Each CPU has **its own runqueue** (`struct rq`, `kernel/sched/sched.h`), protected by
a lock (`rq->lock`). A runqueue is not a simple queue: it is a container holding
one substructure per **scheduling class** (`rq->cfs` for fair, `rq->rt`, `rq->dl`,
`rq->scx` for sched_ext…).

When the CPU must choose the next task (`__schedule()` → `pick_next_task()`), the core
queries the classes **in priority order**, fixed by the link order
(`include/asm-generic/vmlinux.lds.h:156-161`):

```
stop  >  deadline  >  rt  >  fair (EEVDF)  >  ext (sched_ext)  >  idle
```

The first class that has a task wins. Consequences for Aegis:
- RT/deadline tasks always go ahead of us (intended);
- **in partial mode, any runnable fair task goes ahead of the `SCHED_EXT` tasks**. In 7.2,
  a *deferred deadline server* `rq->ext_server` (50 ms / 1000 ms per CPU, `deadline.c:1849-1874`)
  prevents total starvation: on a CPU saturated by fair, ext tasks get **at most ~50 ms
  per second, and only after ~950 ms of waiting** in the worst case (the server only steps in
  at the zero-laxity point). It is not a continuous 5 % share (see
  `docs/phase-01-audit.md` §A, correction of an earlier wording). Hence the rule: in our
  benchmarks, **all** of the load (probe + hogs) is in `SCHED_EXT`, and the watchdog is ≥ 2 s.

### 1.2 sched_ext DSQs (Dispatch Queues)

sched_ext imposes no data structure on the BPF program, but execution always goes through
**DSQs**:

```
                     ops.enqueue()                   ops.dispatch()
 woken task ──▶ [ shared DSQ (id 0) ] ──move_to_local──▶ [ local DSQ CPU n ] ──▶ CPU n runs
     │              (created by us)                        (one per CPU, rq->scx.local_dsq)
     └── ops.select_cpu(): idle CPU found ──insert(SCX_DSQ_LOCAL)──┘   (shortcut)
```

- **Local DSQ** (`SCX_DSQ_LOCAL`): one per CPU, in `rq->scx`. **A CPU only runs what is
  in its local DSQ.** It is the sched_ext equivalent of "the CPU's runqueue".
- **Global DSQ** (`SCX_DSQ_GLOBAL`): provided by the kernel, shared.
- **Custom DSQs**: created by `scx_bpf_create_dsq(id, node)`, ordered FIFO
  (`scx_bpf_dsq_insert`) or by *vtime* (`scx_bpf_dsq_insert_vtime`, a red-black tree sorted
  by `p->scx.dsq_vtime`, `ext.c: scx_dsq_priq_less`).

Aegis Phase 01 uses **one shared DSQ** (id 0, `SHARED_DSQ`) + the local DSQs.

### 1.3 Callbacks (`struct sched_ext_ops`) and the path of a task

The BPF scheduler is a function table (`struct sched_ext_ops`, `internal.h:288`) that the
kernel calls at key moments. Path of a `SCHED_EXT` task under Aegis:

| Moment | Aegis callback | What we do | Counter |
|---|---|---|---|
| The scheduler loads, or a task is created | `init_task` | nothing (counts) — called for **all** tasks, even fair | `init_task` |
| The task enters sched_ext (policy → `SCHED_EXT`) | `enable` | `dsq_vtime = vtime_now` (it starts "on time") | `enable` |
| The task wakes up | `select_cpu` | `scx_bpf_select_cpu_dfl()`; if idle CPU → **direct** insertion into its local DSQ | `select_cpu`, `direct_local` |
| It becomes runnable | `runnable` | counts | `runnable` |
| No idle CPU | `enqueue` | insertion into the shared DSQ, sorted by vtime (sleep credit capped at 1 slice) | `enqueue`, `enqueue_wakeup` |
| A CPU has nothing left locally | `dispatch` | `scx_bpf_dsq_move_to_local(SHARED_DSQ)`: takes the task with the smallest vtime | `dispatch`, `dispatch_hit`/`miss` |
| …shared DSQ empty and the previous task still runnable (slice exhausted, alone) | `dispatch` | re-grants **our** slice to `prev`, which keeps the CPU (otherwise the kernel refills a fixed 20 ms) | `keep_prev` |
| It gets the CPU | `running` | stores the remaining slice (per-CPU slot), advances `vtime_now` | `running` |
| It leaves the CPU | `stopping(runnable)` | `used = slice_at_running − remaining_slice` (exact); `vtime += used × 100/weight` | `stop_preempted`/`stop_blocked`, `stop_slice_expired`, `run_ns`, `oncpu_ns` |
| It goes to sleep / changes ownership | `quiescent` | tells `SCX_DEQ_SLEEP` apart from other reasons | `quiescent_sleep` / `quiescent_other` |
| It leaves sched_ext / dies | `disable` / `exit_task` | counts | `disable`, `exit_task` |
| Unload | `exit` | records the reason (UEI) | — |

`init` creates the shared DSQ; if it fails, `scx_bpf_error()` gets the scheduler ejected.

**vtime** (virtual time) is the fairness idea: each task accumulates virtual time
proportional to the CPU consumed divided by its weight (nice). The shared DSQ serves the task with the
smallest vtime: the one that has received the least. A sleeping task consumes nothing, so when it wakes up
it is behind → served quickly (good for interactive). The cap
`vtime >= vtime_now - slice` prevents a long-time sleeper from monopolizing the CPUs.

### 1.4 Preemption and the time slice

- At each insertion a **slice** is given (`slice_ns`, configurable 50 µs–100 ms, default
  20 ms). The kernel decrements it by the time actually consumed (`update_curr_scx`,
  `ext.c:1349-1365`).
- At each **tick** (HZ=1000 → every 1 ms): `task_tick_scx` (`ext.c:3691-3709`); if the
  slice is at 0 → `resched_curr(rq)`: the task is **preempted** at the next preemption
  point (kernel `PREEMPT=y` here, so quickly). It goes through `stopping(runnable=true)`
  then `enqueue` again → this is an **involuntary preemption** (`stop_slice_expired`).
- If a **higher class** (fair, RT) wants the CPU while slice remains:
  `put_prev_task_scx` (`ext.c:3124-3160`) puts the task back **at the head of the local DSQ**
  (`SCX_ENQ_HEAD`) without going through BPF again (`stop_preempted` without `slice_expired`).
- A task that **blocks** (I/O, sleep, futex) leaves through `stopping(runnable=false)`: **voluntary**
  preemption (`stop_blocked`).
- sched_ext does not use the hrtick: with HZ=1000, a slice is only enforced at the
  granularity of the tick (1 ms) or of another rescheduling point; a slice < 1 ms is therefore
  not really honored (audit §E).
- When the slice expires and no other task is waiting, the kernel would keep the task by
  refilling a **fixed 20 ms** slice (`ext.c:7054`, `2985-2991`); Aegis
  re-grants its own slice to `prev` in `dispatch` (ADR 0007 revised: the first version,
  via `SCX_OPS_ENQ_LAST`, left the task stuck on an idle CPU). Exiting tasks, tasks with migration disabled, or tasks in bypass mode still bypass the
  BPF (kernel slice, visible through the kernel events).

Expected trade-off: short slice → better latency for waiting tasks, but more
context switches (cost, caches); long slice → throughput, but tail latency.

### 1.5 Scheduler life cycle

```
 aegis-sched start
   │ open    : parses the embedded BPF object (ELF + BTF), no bpf() syscall         ← dry-run stops here
   │ prepare : strict checks (SWITCH_PARTIAL, SCX constants), rodata/ops config
   │ load    : bpf(BPF_PROG_LOAD) × 13 → the VERIFIER proves the safety of each prog  [root]
   │ attach  : bpf_link struct_ops → kernel: state disabled→enabling→enabled
   │           init_task() for each task, enable() for SCHED_EXT ones, ops.init()
   │ check   : state=enabled, ops=aegis, switch_all=0, otherwise detaches immediately
   │ loop    : counters/1 s, census, stop on duration | signal | ejection | violation
   │ detach  : drop(link) → enabled→disabling→disabled; disable()/exit_task(), ops.exit()→UEI
   ▼ report  : exit reason (kind, reason, msg), totals; final stats.json
```

Possible exits: end of duration (always bounded, ≤ 3600 s), SIGINT/SIGTERM
(`aegis-sched stop`, Ctrl-C, `timeout`), **ejection by the kernel** (watchdog 5 s by default,
`scx_bpf_error`, internal error), partial-mode violation detected by the census.
If the process dies abruptly (SIGKILL), closing the link is enough to disable.

---

## Part 2 — Implementation

### Files

| File | Role |
|---|---|
| `scheduler/bpf/aegis.bpf.c` | BPF policy (derived from `scx_simple` v7.2.11) |
| `scheduler/bpf/intf.h` | counters + slice bounds: **single source** read by `build.rs` |
| `scheduler/bpf/scx_simple.bpf.c.upstream` | original for `diff` |
| `scheduler/bpf/include/` | sched_ext headers vendored from v7.2.11 (+ `PROVENANCE.md`, sha256) |
| `scheduler/userspace/build.rs` | vmlinux.h from BTF, compiles BPF (`-Werror`), skeleton, generates counter names and constant init |
| `scheduler/userspace/src/loader.rs` | prepare (no bpf syscall) / run (load, attach, observation, detach) |
| `src/btf.rs` | **strict** reading of kernel enums (ENUM and ENUM64) |
| `src/sysfs.rs` | `/sys/kernel/sched_ext` state, per-thread census `/proc/*/task/*/sched` |
| `src/counters.rs`, `src/config.rs`, `src/runfiles.rs` | counters/rates, config validation, pidfile/stats |
| `src/main.rs` | CLI |
| `scheduler/userspace/tests/cli.rs` | binary integration tests |
| `benchmarks/scripts/phase01.sh`, `benchmarks/configs/phase01.conf` | EEVDF / fallback / aegis campaigns per affinity scenario, `compare`, ABA `verdict` |
| `benchmarks/scripts/phase01-aba.sh` | ABA orchestration (EEVDF → Aegis → EEVDF → verdict) — **never run** (uses sudo) |
| `tests/refusals.sh` | refusal matrix for dangerous configurations |
| `docs/phase-01-audit.md` | technical audit (precedence, ext_server, races, counters, limits) |
| `docs/first-load-procedure.md` | first-load procedure, exact commands |

Policy diff vs `scx_simple`: identical (shared DSQ, vtime/FIFO, local insertion if
idle CPU). Additions: `SWITCH_PARTIAL`, `timeout_ms`, configurable slice, counters, life-cycle
callbacks, defensive bound on the slice in the BPF; after the audit: `SCX_OPS_ENQ_LAST`,
exact accounting through a per-CPU record (fixes the double charging of `scx_simple`),
atomic increments, distinction between sleep and change of ownership.

### `aegis-sched` CLI

```
aegis-sched check                      # no root: checks + prepare (nothing loaded)
aegis-sched start --dry-run [opts]     # no root: shows exactly what would be loaded
sudo aegis-sched start [--slice-us 20000] [--fifo] [--duration 30] [--watchdog-ms 5000 (2000..30000)] [--interval-ms 1000] [-v]
aegis-sched status [--json]            # sysfs state, census, counters (reads /run/aegis-sched/stats.json)
sudo aegis-sched stop                  # SIGINT to the loader (pidfile checked against /proc/<pid>/comm)
aegis-sched run -- CMD ARGS            # runs CMD in SCHED_EXT (no root)
```

### Strict partial-mode check (no silent fallback)

Four independent locks:
1. **Compilation**: `.flags = SCX_OPS_SWITCH_PARTIAL` comes from the `vmlinux.h` generated from the
   kernel BTF; if the enum did not exist, the BPF would not compile.
2. **Before loading**: the value is read again from the BTF of the *running* kernel
   (`btf::enum_value`, error if absent, error if 0) and must equal the compiled value
   (exposed in rodata `compiled_switch_partial`); `ops.flags` must contain it.
3. **After attach**: `/sys/kernel/sched_ext/switch_all` must be 0, `ops=aegis`,
   `state=enabled`, otherwise immediate detach.
4. **While running**: per-thread census every second; a thread on sched_ext
   without policy 7 → stop.

### Finding: stale sched_ext constants in the kernel's own headers

The BPF reads some constants (`SCX_DSQ_LOCAL`, `SCX_ENQ_WAKEUP`…) through rodata variables
`__SCX_*` that the loader must fill from the BTF. The upstream loaders set **0 without
warning** when a value is missing (`enums.h: __ENUM_set`, `scx_utils: unwrap_or(0)`).

On 7.2.11, `tools/sched_ext/include/scx/enums.autogen.h` (shipped **with** this kernel) references
7 constants absent from the kernel BTF: `SCX_RQ_BAL_PENDING` (renamed `SCX_RQ_BAL_CB_PENDING`),
`SCX_RQ_BYPASSING` (moved to `scx_sched_pcpu_flags`), `SCX_TASK_NR_STATES`, and
`SCX_TASK_NONE/INIT/READY/ENABLED` (present but under a different enum type than the declared one).

Aegis policy (ADR 0006): `build.rs` extracts from the **relocations** of the BPF object the list of
constants actually used (today `SCX_DSQ_LOCAL`, `SCX_ENQ_WAKEUP`) → **strict** resolution
(error if absent); the others, if absent, are 0 and are **reported**
(`check`: WARN, report `scx_enums_unresolved_unused`). A test checks that no used
constant is missing.

### Counters and invariants

22 counters (list and meaning: `scheduler/bpf/intf.h`). At stop, `aegis-sched` evaluates
invariants on the **final** counters (after detach) and writes them to `stats.json`:
exact (`dispatch = hit + miss`, `slice_expired ≤ preempted`, `direct_local ≤ select_cpu`,
`run_ns ≤ duration × CPU`) and approximate (`|running − stopping| ≤ CPU`, `runnable ≥ quiescent`,
`enable = disable` after detach, `acct_mismatch = 0`, `run_ns ≤ oncpu_ns`…). The callback
paths that justify each rule are detailed in `docs/phase-01-audit.md` §D.
Proof of partial mode through the counters: `init_task` (all tasks) ≫ `enable` (only
`SCHED_EXT` tasks).

---

## Part 3 — Tests and checks (unprivileged)

| Check | Tool | Result |
|---|---|---|
| BPF compilation `-Wall -Werror` (flags from `tools/sched_ext/Makefile`) | `build.rs` / clang 23 | OK, 13 struct_ops programs |
| Unit tests (config, counters, invariants, real BTF, sysfs/census, isolcpus, pidfile) | `cargo test` | 25/25 |
| Binary integration tests (check, dry-run, refusals, status, stop, run) | `tests/cli.rs` | 7/7 |
| Lint | `cargo clippy -D warnings`, `cargo fmt --check` | OK |
| Dry-run without any `bpf()` syscall | `strace -e trace=bpf` | **0 calls** |
| Vendored headers identical to v7.2.11 | `tests/run.sh` (sha256) | OK |
| Refusal matrix for dangerous configurations | `tests/refusals.sh` | 23/23 |
| `aegis-sched run` does set policy 7 | test | OK |

**Not verifiable unprivileged** (to be done at the first load): the **BPF verifier**
(`BPF_PROG_LOAD` requires `CAP_BPF`+`CAP_PERFMON`), the attach, the real behavior of the
counters, reading the UEI after detach, `stop` on a real loader.

## Part 4 — Benchmarks

Matrix (`benchmarks/configs/phase01.conf`): loads 0/12/24/48 hogs × 3 repetitions × 20 s,
1 ms probe; probe **and** hogs in the same policy.

| Configuration | Status |
|---|---|
| `fair-other` (stock, SCHED_OTHER) | measured — `20261113T090815Z-phase01-fair-other` |
| `fair-ext` (SCHED_EXT without a scheduler → fair fallback) | measured — `20261113T091244Z-phase01-fair-ext` (A/A test) |
| `aegis` slices 20 ms / 5 ms / 1 ms | **not measured** — requires Gate A; `phase01.sh plan` gives the commands |

Reference results (median of 3 runs, µs; `phase01.sh compare`):

| Hogs | fair-other p50 / p99 / p99.9 | fair-ext p50 / p99 / p99.9 | Phase 00 p99.9 | bogo-ops/s (other / ext) |
|---:|---|---|---:|---|
| 0 | 3.6 / 117.7 / 118 | 3.7 / 38.7 / 118 | 118 | — |
| 12 | 4.8 / 6.8 / 26 | 4.6 / 6.7 / 46 | 47 | 21,148 / 21,153 |
| 24 | 4.6 / 6.6 / 832 | 4.5 / 5.8 / 796 | 948 | 32,724 / 32,708 |
| 48 | 4.9 / 7.6 / 2,324 | 4.9 / 6.4 / 2,510 | 2,404 | 32,793 / 32,845 |

Reading: the three campaigns are equivalent; the noise (band from `phase01.sh verdict`) on the p99.9 is ≈ 20 %
at N and ≈ 15 % at 2N and bounds the detectable effect. Idle remains bimodal and unexplained (Phase 00).

## Part 5 — Acceptance checklist (roadmap Phase 01)

- [x] Start from the `scx_simple` matching the kernel (v7.2.11, diff available).
- [x] `SCX_OPS_SWITCH_PARTIAL` enforced + strict check (4 locks).
- [x] Event counters, configurable slice, configurable watchdog.
- [x] CLI start/stop/status/check/run.
- [x] Unit, integration and static tests; scripted reproducible benchmarks.
- [x] The verifier accepts the 13 programs → **first load**. ✅ 2026-11-13, see `docs/phase-01-report.md`
- [x] A real task is scheduled by Aegis, consistent counters → **first load**. ✅ 2026-11-13, see `docs/phase-01-report.md`
- [x] Stop/fallback working (stop, duration, SIGKILL, recover.sh) → **first load**. ✅ 2026-11-13, see `docs/phase-01-report.md`
- [x] `aegis` measurements vs reference → after Gate A. ✅ 2026-11-13, see `docs/phase-01-report.md`
