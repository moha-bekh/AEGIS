# Phase 12 — Locality v2: BATCH only and BATCH per LLC

> 2026-11-14. Sub-agent `p12agent`, worktree `AEGIS-p12`, branch `p12-locality`. Two opt-in
> options, disabled by default. **No measurement on the host**: the numbers below come from
> VMs; the host A/B is proposed at the end for the main agent.

## Context

`--local-dispatch` (Codex, `docs/migrations.md`) divides hog migrations on the host by 11, but
doubles the probe median under hackbench (17 → 34 µs) and raises the probe p99.9 under compilation
from 54 to 125 µs: the local preference also applies to `LAT`, so a local task jumps ahead of the
latency head. Phase 12 (roadmap §3b) tests two fixes.

## Variant A — `--local-dispatch-batch`

Same bounded preference as `--local-dispatch` (at most 32 entries scanned, return to order after
16 consecutive local picks or if the head has waited 250 ms, fallback on transfer failure), but
**applied to `BATCH` only**: `dispatch_from()` calls `dispatch_locality()` only if
`local_dispatch || (local_dispatch_batch && dsq != LAT_DSQ)`. `LAT` is still served strictly in
key order. `queue_enter_ns` is recorded as soon as either option is active. Requires the adaptive
policy and classification (like `--local-dispatch`).

## Variant B — `--llc-batch`

- **Queues**: one `BATCH` DSQ per LLC, ids `16 + i`, `i` = dense LLC index (`llc_idx[]`,
  `nr_llcs`: rodata written by the loader from `/sys/devices/system/cpu/cpuN/cache/index3/id`,
  `sysfs::dense_llc_index`; unknown LLC → index 0; refused beyond `AEGIS_MAX_LLCS` = 32). Created
  in `ops.init` (sleepable) by `scx_bpf_create_dsq(id, NUMA_NO_NODE)`. `LAT` stays a global DSQ;
  the global `BATCH` still exists but is no longer fed.
- **Insertion**: the `BATCH` task goes into the DSQ of the LLC of `scx_bpf_task_cpu(p)` (the rq
  where it is enqueued, normally its previous CPU). If that CPU is not in its affinity (race with
  `set_cpus_allowed`), the LLC of the first allowed CPU (`bpf_cpumask_first`). Kicking an idle CPU
  first tries that CPU (`scx_bpf_test_and_clear_cpu_idle`), then the usual choice
  (`kick_idle_for`, fully idle core first).
- **Service** (`dispatch_batch`):
  1. *"aged" steal*: if the head of another LLC has a key older than the local head by more than
     two default slices (2 × 20 ms of weighted vtime), take the oldest of those heads. The vtime
     is global (same `vtime_now` clocks and credit bounds for all LLCs), hence comparable: an
     overloaded LLC advances more slowly and gets help as soon as it is two slices behind; a task
     stuck on an LLC (for example by the fair class in partial mode) keeps a frozen key and is
     stolen well before the 5 s watchdog;
  2. otherwise the DSQ of its own LLC (with the local preference if `--local-dispatch[-batch]`);
  3. own DSQ empty: the most loaded other LLC (`scx_bpf_dsq_nr_queued`, in the manner of the
     forced steal of `scx_lavd`, `balance.bpf.c:force_to_steal_task`), then any other (work
     conservation).
  Loops bounded by `nr_llcs` ≤ 32. The `LAT_BURST` anti-starvation rule uses the length of the
  `BATCH` DSQ of the CPU's LLC.
- **Affinity**: steals go through `scx_bpf_dsq_move_to_local()`, whose implementation skips tasks
  that cannot run on this CPU (`consume_dispatch_q` → `task_can_run_on_remote_rq`).
- **Comparison**: `scx_bpfland` uses one DSQ per NUMA node and one per CPU, and serves the head
  with the smallest deadline of the two, with no steal between nodes (`main.bpf.c:272`,
  `:975-993`, creation `:1343-1361`). `scx_lavd` has one DSQ per compute domain, classifies
  domains as stealers/stolen according to load and steals probabilistically, then by force if the
  local queue is empty (`balance.bpf.c:472-655`). B takes the forced-steal idea for work
  conservation, but replaces load balancing with an age criterion on the global vtime, which is
  simpler and directly bounds the unfairness between LLCs.

### Kernel references (checked in the sources, not from memory)

| API | 7.2.11 (`kernel/sched/ext/`) | 6.12.63 (`kernel/sched/ext.c`) |
|---|---|---|
| `scx_bpf_create_dsq` (sleepable, `node` = -1 accepted) | `ext.c:9465`, flags `:9514` | `:6584`, `scx_kfunc_ids_unlocked` |
| `consume_dispatch_q` (skips disallowed tasks) | `ext.c:2552-2595` | `:2488-2520` |
| `scx_bpf_dsq_move_to_local` (dispatch) | `ext.c:9211`/`:9254`, `:9398-9399` | `scx_bpf_consume` `:6364` (compat) |
| `scx_bpf_dsq_peek` (RCU, not sleepable) | `ext.c:9845`, flags `:10691` | absent: iterator fallback `__COMPAT_scx_bpf_dsq_peek` (`bpf_iter_scx_dsq_new` `:6733`) |
| `scx_bpf_dsq_move` (variant A, iterator) | `ext.c:9321` | `scx_bpf_dispatch_from_dsq` `:6456` (compat) |
| `scx_bpf_test_and_clear_cpu_idle` | `idle.c:1267`, flags `:1480` | `:7154` |

## Static validation

- `make test`: 40 passed, 0 failed (before and after merging `main`/Phase 11);
  `cargo clippy -p aegis-sched --release --all-targets -- -D warnings` and `cargo fmt --check`
  clean. CLI tests added (`tests/cli.rs`): options disabled by default, A and B alone and
  combined, refusal with `--no-classify`, `--policy simple`, `--no-dsqs`. Unit tests
  `sysfs::dense_llc`, `sysfs::llc_groups_from_shared_list`.
- Dry run on the host (nothing loaded): `--llc-batch` → `nr_llcs = 4` (the 4 CCXs of the 3900X).
- `struct cpu_ctx` is not modified (64 bytes, Phase 11): B adds no per-CPU state.
- The verifier accepts the object on 7.2.11 (Arch), 6.19.10 (Fedora) and 6.12.63 (NixOS): all
  loads of the matrix below succeed.

### Fix found in VM: LLC identifier

First attempt (`vm/results/20261114T160733Z-p12-smoke/`): in the QEMU 11 guests (`-cpu host`,
AMD), `cache/index3/id` holds a **different id per vCPU**, while `shared_cpu_list` correctly shows
two L3s of 4 CPUs (`lscpu`: "8 instances"). B therefore created one DSQ per CPU (`nr_llcs = 8` on
8 vCPUs). The loader now derives the LLC group from the smallest CPU of `shared_cpu_list`
(`sysfs::llc_groups`); on the host, both sources agree (4 groups). `llc_id[]` (used by
`--victim-order locality`) is not modified: it suffers from the same defect in VMs, with no effect
on the host. Incidental observation, a single repetition: with one DSQ per CPU, S1 migrations
dropped to ~1/s, but on Arch 8 the S1 probe p99 rose to 39 µs and the H median to 16.7 µs (P10:
7.6 and 8.7 µs) — lead not pursued.

## VM matrix

### Protocol

- Harness `vm/p12-run.sh` (under `devlock build`), guest `vm/p12-guest.sh`, summary
  `vm/p12-summary.py` (fails on any ejection, missing stats, final state ≠ `disabled`). Static
  binaries `vm/build-portable.sh` built from the branch merged with Phase 11 (commit `72b9dd0`).
  Interleaved configurations, 3 repetitions, 6 s scenarios.
- **Several LLCs in the guests**: `vm/p12-qemu.sh` (via `DISTROPROOF_QEMU`) rewrites distroproof's
  `-smp N` into `-smp N,sockets=S,cores=N/S,threads=1`; QEMU shares the L3 per socket. 4 vCPUs →
  2 LLCs of 2 CPUs; 8 vCPUs → 2 LLCs of 4; 16 vCPUs → 4 LLCs of 4 (checked in `facts.env`:
  `shared_cpu_list`, and `nr_llcs` from the guest dry run). No SMT in the guests.
- Scenarios: **S1** 2N hogs + 1 ms probe (hog migrations, probe p99, throughput); **S2** N hogs +
  8 interactive tasks; **S6** same with a 2 MiB walk after each burst; **H** (hackbench analog,
  `perf` absent from the guests): `synth-load pingpong` 8N threads (4N pairs, bursts 5–50 µs) +
  1 ms probe — probe p50/p99, round trips/s, migrations of the pingpong threads.
- Configurations: `eevdf`; `p10` (default `--profile p10`); `p10m` (+`--local-dispatch`);
  `p10a` (+`--local-dispatch-batch`); `p10b` (+`--llc-batch`).

Raw outputs: `vm/results/20261114T162402Z-p12-arch-c8/`, `…T163240Z-p12-arch-c16/`,
`…T164126Z-p12-compat/` (Fedora + NixOS, two simultaneous VMs), each with `summary.md`,
`summary.json`, `campaign.env`, `worktree.diff`, `binaries.sha256`.

**All Aegis loads (192) end in `SCX_EXIT_UNREG`, code 0, final state `disabled`; no ejection.**
EEVDF H migrations excluded on Arch 16 and Fedora: some pingpong threads exited before the final
snapshot (the measuring shell, fair class, competes with 8N threads); the other EEVDF values
remain valid.

### Results (median [min..max], 3 rounds)

**S1 hog migrations (/s)**

| target (LLC) | EEVDF | P10 | P10m | **P10a** | **P10b** |
|---|---:|---:|---:|---:|---:|
| Arch 8 (2×4) | 0.0 [0.0..1.2] | 355 [326..371] | 16.7 [15.6..17.3] | 23.6 [22.9..23.7] | 269 [249..282] |
| Arch 16 (4×4) | 2.5 [0.9..6.6] | 760 [760..765] | 41.0 [39.6..41.3] | 51.0 [49.6..51.7] | 352 [344..504] |
| Fedora 4 (2×2) | 0.0 | 176 [168..178] | 7.9 [7.8..8.7] | 11.3 [10.3..11.5] | 27.9 [26.6..32.2] |
| NixOS 4 (2×2) | 0.0 [0.0..0.9] | 168 [165..170] | 7.8 [7.4..8.6] | 11.6 [10.2..11.7] | 27.1 [24.8..31.4] |

**Scenario H (hackbench analog): probe p50 / p99 (µs), round trips (k/s)**

| target | EEVDF | P10 | P10m | **P10a** | **P10b** |
|---|---|---|---|---|---|
| Arch 8 | 4.4 / 119 / 128 | 8.5 / 22.1 / 113 | **18.4 / 58.5** / 112 | 8.5 / 21.6 / 113 | 8.5 / 21.3 / 113 |
| Arch 16 | 5.6 / 116 / 252 | 9.7 / 20.6 / 208 | **56.7 / 161 / 108** | 9.7 / 21.3 / 207 | 9.8 / 21.3 / 208 |
| Fedora 4 | 10.5 / 29.1 / 64 | 9.7 / 31.0 / 58 | **16.7 / 54.8** / 59 | 9.5 / 30.5 / 58 | 9.1 / 29.4 / 59 |
| NixOS 4 | 5.4 / 117 / 64 | 9.4 / 29.5 / 59 | **16.7 / 54.3** / 59 | 9.7 / 30.7 / 58 | 9.2 / 29.5 / 59 |

**Interactive tasks and cache**

| target | metric | EEVDF | P10 | P10m | P10a | P10b |
|---|---|---:|---:|---:|---:|---:|
| Arch 8 | S2 p99 µs | 1,896 | 268.5 | 268.2 | 267.7 | 268.0 |
| Arch 8 | S6 walk µs | 28.8 [26.0..31.3] | 30.9 [30.1..31.1] | 28.4 [25.2..33.1] | 36.5 [33.7..37.0] | 35.5 [29.3..37.4] |
| Arch 16 | S2 p99 µs | 1,092 | 270.7 | 271.0 | 271.6 | 271.4 |
| Arch 16 | S6 walk µs | 28.6 [26.0..31.8] | 29.8 [28.9..34.3] | 29.3 [27.0..33.7] | 34.9 [34.1..35.7] | 33.1 [31.0..33.8] |
| Fedora 4 | S6 walk µs | 33.2 [29.8..38.6] | 38.9 [38.1..41.8] | 37.9 [37.3..39.2] | 37.5 [36.8..37.5] | 39.0 [37.9..43.1] |
| NixOS 4 | S6 walk µs | 33.6 [30.7..40.1] | 38.0 [37.4..40.7] | 34.7 [33.2..40.3] | 37.9 [36.7..38.1] | 39.8 [38.0..43.1] |

S1 probe p99: 6–9 µs for all Aegis configurations on all targets (overlapping ranges); S6
interactive p99 ≈ 262–272 µs everywhere; S1/S2 hog throughputs identical to within a tenth
(3.6 / 6.8 / 1.8 M units/s). Full detail in the `summary.md` files.

**B counters** (share of BATCH picks coming from another LLC, loader lifetime): 3–12% median;
"aged" steals: **0** on all targets (the age rule never fired: loads balanced across LLCs).
A's local picks: 68–80% of BATCH picks.

### Reading

- **A fixes the defect of `--local-dispatch`**: the cost under H disappears (probe p50/p99 and
  round trips at P10 level on all 4 targets; P10m doubles the median everywhere, and on Arch 16
  multiplies it by 6 and **halves the pingpong throughput**). A keeps most of the migration gain:
  S1 ÷ 15 (Arch 8 and 16, Fedora, NixOS), versus ÷ 18–22 for P10m. A does not reduce migrations
  of the pingpong threads (they are in LAT, which A does not touch), P10m does (÷ 20) — that is
  precisely what P10m cost.
- **B only removes migrations between LLCs**: with 4-CPU LLCs, S1 ÷ 1.3 (Arch 8) and ÷ 2.2
  (Arch 16) only; with 2-CPU LLCs, ÷ 6. The remaining migrations are internal to the LLC (the
  LLC's DSQ is served in order by all its CPUs). B is neutral on H, S2, S6 p99 and throughput. On
  the host (4 CCXs of 6 logical CPUs) we therefore mainly expect the disappearance of inter-CCX
  migrations, which are costly (cold L3), not a massive drop in the total count.
- **S6 walk**: in the matrix, on Arch 8 and 16, A and B give a slower 2 MiB walk than P10
  (≈ +15%, disjoint ranges for A); this is reproduced neither on Fedora/NixOS 4 vCPU, nor in the
  A+B campaign below (Arch 16: A 31.1 µs versus P10 33.8 µs). Probably VM noise; the S6 walk in
  VMs has already shown large variations without changing a decision (Phase 11, false sharing of
  `cpu_ctx`). To be checked on the host with LLC misses (omn).
- **A+B combined** (`--llc-batch --local-dispatch-batch`, config `p10ab`), complementary campaign
  on Arch 16 (4 LLCs), 3 rounds, `vm/results/20261114T172503Z-p12-arch-c16-ab/` (36 loads, all
  `SCX_EXIT_UNREG`/0): S1 migrations P10 731 [708..749], A 49.2 [44.9..49.6], **A+B 27.1
  [18.3..33.4]** (÷ 27); H probe p50/p99 9.8/21.4 µs and 207 k round trips/s, identical to P10
  (10.0/21.0; 207); S2/S6 p99 ≈ 271 µs; identical throughputs. A+B is the combination that saves
  the most migrations with no latency cost measured in VMs.
- Roadmap exit criterion (migrations ≤ 2 × EEVDF on S1): **not reached in VMs** by any variant
  (EEVDF ≈ 0–3/s in VMs, ≈ 116/s on the host). A reaches the P10m level without its latency
  cost; the decisive comparison is the A/B on the host.

## Limits

- VMs only: synthetic topology (QEMU sockets, no SMT, LLCs of 2 or 4 vCPUs versus 6 logical CPUs
  per CCX on the host), vCPUs shared with the host, `perf` unavailable (H replaces hackbench,
  R1/R7 not measured). LLC misses and IPC are not measured.
- Migrations counted by `se.nr_migrations`: intra- and inter-LLC mixed; the inter-LLC share is not
  isolated (only B's `llc_steal` counter approaches it, and it is accumulated over all scenarios
  of a round).
- B's "aged" steal rule was never exercised (0 triggers): its effect on a load unbalanced across
  LLCs (affinities, partial mode with heavy fair tasks on one CCX) is not tested. Work
  conservation (steal when the own DSQ is empty) is (3–12% of picks).
- A's bounds (16 picks, 250 ms, 32 entries) are those of `--local-dispatch` and apply to
  `dispatch` calls (see `docs/migrations.md`).

## Proposed A/B on the host — to be run by the main agent

After merging `p12-locality` into the measurement tree and rebuilding (`p10a` = P10 +
`--local-dispatch-batch`, `p10b` = P10 + `--llc-batch`; configurations added to `phase06.sh`,
`phase09.sh`, `phase10-omn.sh`, stops/stats following the `p10*` patterns; `gate-a.sh` accepts
both options):

```sh
DEVLOCK_AGENT=principal scripts/devlock.sh build -- make build
DEVLOCK_AGENT=principal scripts/devlock.sh build -- make test
for f in --local-dispatch-batch --llc-batch; do for h in 0 12 48; do
  sudo scripts/gate-a.sh --scheduler aegis --aegis-arg --profile=p10 --aegis-arg "$f" --ext-hogs "$h"
done; done
DEVLOCK_AGENT=principal scripts/devlock.sh bench -- benchmarks/scripts/phase10-omn.sh --reps 3 --scheds eevdf,p10,p10m,p10a,p10b,p10ab --only S1,S2,S6,R1,R5,R7
DEVLOCK_AGENT=principal scripts/devlock.sh bench -- benchmarks/scripts/phase06.sh --reps 3 --scheds eevdf,p10,p10m,p10a,p10b,p10ab --s6
DEVLOCK_AGENT=principal scripts/devlock.sh bench -- benchmarks/scripts/phase09.sh --reps 3 --scheds eevdf,p10,p10m,p10a,p10b,p10ab --only R1,R5,R7
```

What to look at: S1/R1 migrations (omn), S6/R1 LLC misses, S6 walk, R5 probe p50/p99 and R1 p99.9
(the cost of P10m), throughputs; reject any ejected configuration. **Not run by this agent.**

## Acceptance checklist

- [x] A and B implemented as opt-in (rodata, `config.rs`/`loader.rs`/`main.rs`), default unchanged.
- [x] sched_ext APIs checked in 7.2.11 and 6.12.63 (table above); load accepted on 7.2.11,
  6.19.10 and 6.12.63.
- [x] `make test` (40/40), clippy `-D warnings`, fmt; CLI and unit tests added.
- [x] VM matrix 4 targets × 5 configurations × 4 scenarios × 3 rounds, multi-LLC, no ejection.
- [x] A: migration gain kept (÷ 15) without P10m's latency cost under H.
- [x] B: correct and neutral; benefit limited to inter-LLC migrations (measured, explained).
- [x] A+B combined: S1 ÷ 27 on Arch 16 with no measured cost (complementary campaign).
- [ ] Exit criterion (migrations ≤ 2 × EEVDF, no regression): to be decided on the host.
- [ ] A/B on the host (commands above) — main agent.

## A/B on the host (main agent, 2026-11-14)

Gate A of `--local-dispatch-batch`, `--llc-batch` and `--tick-local` (0/12/48 hogs): 0 failures.
Campaigns, 3 rounds, no ejection: `20261114T211757Z-phase09` (R1, R5, R7, R8, R9),
`20261114T214523Z-phase06`, `20261114T221053Z-phase10-omn` (S1, S6, R1). Configurations: P10,
p10a (A), p10ab (A + B), p13t (`--tick-local`, Phase 13b).

| metric (median) | EEVDF | P10 | p10a | p10ab | p13t |
|---|---|---|---|---|---|
| S1: hog migrations/s (omn) | 111 | 1,479 | 1,491 | **597** | 573 |
| R1: migrations/s (omn) | 214 | 2,021 | 2,007 | **1,169** | 1,180 |
| S6 walk (phase06 / omn, µs) | 33 / 37 | 40 / 43 | 38 / 50 | 57 / 53 | 43 / 45 |
| R1 probe p99.9 (µs) | 2,692 | **57** | 124 | 65 | 60 |
| R5 hackbench (s) | **19.0** | 21.1 | 20.5 | 20.3 | 21.1 |
| R5 probe p99 / p99.9 (ms) | 2.83 / 6.85 | 3.15 / 12.3 | 4.25 / 11.4 | 4.04 / 11.0 | 3.72 / 12.2 |
| synthetic S1–S6 (latencies, throughputs, fairness) | — | — | ≈ P10 | ≈ P10 | ≈ P10 |

- **On the host, A alone does not reduce migrations** (unlike in VMs, ÷15): hog migrations do not
  mainly go through the choice within `BATCH` on this machine. **A + B** divides them by 2.5 (S1)
  and 1.7 (R1), far from the criterion (≤ 2× EEVDF). No measurable cache gain (S6 walk rather
  slower, LLC/instr unchanged), hackbench −4% but probe p99 degraded.
- **Verdict: no variant becomes the default.** Options kept. Phase 12 exit criterion not reached;
  the dominant cause of migrations on the host remains to be attributed (Codex's
  `--migration-stats`, to be run on the host).
