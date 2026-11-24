# Phase 34 — Origin of migrations (cache) and topology matrix in VMs

> 2026-11-18. Current default (p10 + ADR 0015–0025), commit `f7238a23`. Partial mode on the host
> `test-host` (3900X, 4 LLCs of 6 CPUs, SMT); distroproof Arch VM (guest kernel 7.3.4).

## 1. Migration trace under S6 (host)

### Design
`benchmarks/scripts/phase34-migtrace.sh` replays S6 from phase06: `synth-load interactive
--threads 8 --touch-kb 2048` plus 24 `stress-ng` hogs, with the same policy as the measured
tasks. For 20 s, bpftrace counts:
- the `sched_migrate_task` events of the `synth-int-*` threads, by source CPU, destination CPU and
  kernel stack;
- their CPU entries (`sched_switch`).

Report: `phase34-migtrace-report.py`. Pass `20261118T123412Z-phase34-migtrace` (1 round per
scheduler: this is an attribution, not an A/B).

### Results

| scheduler | CPU entries | migrations | /1000 entries | same core (SMT) | same LLC | other LLC |
|---|---|---|---|---|---|---|
| EEVDF | 18,155 | 28 | 1.5 | 16 | 9 | 3 |
| Aegis | 18,372 | 720 | **39.2** | 7 (1%) | 481 (67%) | 232 (32%) |

Paths of Aegis's migrations:
- **63%**: `try_to_wake_up` then `dispatch_to_local_dsq` (430 to the same LLC, 27 to
  another). This is the direct insertion decided at wakeup, into a local queue other than
  `prev_cpu`'s. The previous CPU is then running a hog that cannot be claimed as a victim
  (already reserved, or of another class), and `find_victim` (order `prev`) scans the CPUs from
  0, with no LLC preference.
- **37%**: `scx_bpf_dsq_move_to_local` (205 to another LLC, 58 to the same). These are
  picks from a shared DSQ by a CPU that becomes free elsewhere.

For EEVDF, almost everything goes through periodic load balancing (`sched_balance_rq`).

### Reading
- Aegis moves 4% of interactive wakeups under S6, against 0.15% for EEVDF. A third of these
  migrations change LLC: 1.3% of CPU entries lose all their cache.
- **Measured cost: low.** In the November 18 promotion campaign, the S6 2 MiB walk
  goes from 32.8 µs (EEVDF) to 42.1 µs, on a walk that follows a wakeup latency
  p99 of 266 µs against 1,398. Omniscient (`docs/migrations.md`) already measured the same rate of
  LLC misses per instruction as EEVDF (6.50 against 6.71), and identical IPC on the
  applications.
- **Levers already measured, none promoted** (`docs/migrations.md`, Phase 12):
  - `--victim-order locality` (victim in `prev`'s LLC): neutral, but R1 interactive p50
    takes +18%;
  - `--local-dispatch`: removes the migrations, but doubles the median under hackbench;
  - `--local-dispatch-batch` and `--llc-batch`: only affect `BATCH`, whereas the tasks
    traced here are in `LAT`.
- **Conclusion**: the source of the migrations is identified, and it is the price of fast
  preemption (taking the first free or preemptible CPU rather than waiting for `prev`). The available
  cache gain is small compared with what preemption brings in latency. No new
  change is justified on this machine.

## 2. Topology matrix (VM)

### Design
`vm/p12-run.sh`, scenarios S1, S2, S6 and H (hackbench analog: 4N ping/pong pairs), 3
rounds. Configurations:
- `eevdf`;
- `p10`: `--profile p10` = the current default;
- `saff`: `p10` + `--sync-affine`.

Topologies:
- 4 vCPUs in 2 LLCs (`20261118T122322Z-p12-m2llc`);
- 8 vCPUs in 2 LLCs (same pass);
- 8 vCPUs in 1 LLC (`P12_LLCS=1`, `20261118T114629Z-p12-m1llc`).

24 loads per target, all ended with `SCX_EXIT_UNREG` (no ejection).

### Results (medians)

| target | config | S2 p99 (µs) | S6 p99 (µs) | S6 walk (µs) | H probe p99 (µs) | H round trips (k/s) | H migrations/s |
|---|---|---|---|---|---|---|---|
| 4 vCPUs, 2 LLCs | eevdf | 1,955 | 2,075 | 35.2 | 181 | **64.3** | 0.9 |
| | p10 | **267** | **267** | 39.7 | **29.7** | 59.3 (−8%) | 105,514 |
| | saff | 267 | 267 | 40.6 | 29.9 | 59.3 | 105,484 |
| 8 vCPUs, 2 LLCs | eevdf | 1,554 | 1,706 | 26.9 | 156 | **128.6** | 26 |
| | p10 | **268** | **269** | 35.9 | **21.7** | 114.5 (−11%) | 271,640 |
| | saff | 268 | 268 | 32.3 | 21.0 | 114.6 | 271,484 |
| 8 vCPUs, 1 LLC | eevdf | 1,605 | 1,617 | 28.0 | 168 | **128.9** | 1.9 |
| | p10 | **268** | **268** | 32.1 | **21.1** | 114.6 (−11%) | 271,422 |
| | saff | 268 | 268 | 30.7 | 21.2 | 114.7 | 271,621 |

S1 (probe p99 from 7 to 11 µs everywhere) and the S1 and S2 hog throughputs are identical across
configurations.

### Reading
- **The profile is the same on all three topologies**:
  - interactive latency under load divided by 6 to 7 (S2, S6);
  - probe p99 under hackbench divided by 6 to 8;
  - hog throughput identical.
- **Only consistent defect: ping-pong throughput under saturation (H), −8 to −11%.** The ping-pong
  threads (`LAT` class) migrate at almost every wakeup (105,000 to 271,000 migrations/s,
  against 1 to 26 for EEVDF), because the shared DSQ is served by the first free CPU. The
  phenomenon was already described in Phase 12 (128 → 113 k/s), and it does not show on the host:
  hackbench R5 is faster there under Aegis (18.5 s against 19.3).
- **`--sync-affine` is neutral in the VM**: its guard (fewer than `nr_cpus / 4` busy CPUs) never
  opens under these workloads, and amounts to 1 CPU on 4 vCPUs.
- The S6 walk is slightly slower under Aegis (+4 to +9 µs), as on the host.

## Acceptance checklist

- [x] Migration attribution trace (bpftrace, sudoers), script and report versioned.
- [x] VM matrix on 3 topologies (4 and 8 vCPUs, 1 and 2 LLCs), 3 rounds, no ejection.
- [x] Reading: sources identified; low cache cost; existing levers already measured.
- [ ] Open lead: saturated ping-pong in the VM (−8 to −11%), the only throughput gap off the host. A
  `BATCH`/`LAT` lever that keeps the task on `prev` when the waker goes to sleep immediately
  (`SCX_WAKE_SYNC` under saturation) would be the next trial, to be validated on R8 and R9 too.
