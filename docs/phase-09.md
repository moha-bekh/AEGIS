# Phase 09 — Real applications and other kernels: report

> 2026-11-14. Two parts. **A**: real applications on the host (partial mode), campaign
> `benchmarks/results/20261113T224844Z-phase09/` (EEVDF, P04, P08, P08v, scx_lavd × 3 rounds × R1–R7,
> 105 runs, rotated order, all runs rc=0). hackbench diagnosis:
> `20261114T000000Z-phase09-hackbench-diag/`. **B**: distroproof VM matrix (other kernels,
> switch-all, 2–16 vCPUs), `docs/vm-matrix.md` and `vm/results/`.

## A. Real applications (median of 3 rounds)

The application and all its children run under the scheduler (`chrt -e 0`). The probe (period
1 ms + jitter) measures wakeup latency while the application runs.

| scenario | measure | EEVDF | P04 | P08v | lavd |
|---|---|---|---|---|---|
| R1 kernel build (-j48) | duration | 29.1 s | 29.4 | 30.1 | 28.6 |
| | probe p99.9 / interactive p99 | 2,759 / 3,943 µs | 68 / 275 | 72 / 299 | 11,283 / 14,373 |
| R2 x264 encoding | duration | 19.4 s | **18.0** | 18.2 | 20.3 |
| | probe p99 / p99.9 | 508 / 1,524 µs | **27 / 300** | 34 / 338 | 250 / 825 |
| R3 xz compression | duration; probe p99 | 22.9 s; 18 µs | 22.2; 18 | 22.6; 18 | 24.3; 30 |
| R4 Blender render | duration; probe p99.9 | 10.2 s; 1,694 µs | 10.2; 377 | 10.2; **347** | 10.2; 5,420 |
| R5 hackbench | duration | **19.0 s** | **205** | 20.7 | 19.6 |
| | probe p99 | 2,822 µs | **47** | 14,866 | 19,032 |
| R6 SQLite + 24 hogs | transactions/s; p99 | 622; 6,511 µs | 838; 5,219 | **846**; 5,146 | 208; 10,016 |
| R7 desktop (build + encoding + interactive) | build; encoding | 30.2; 16.4 s | 30.5; 9.2 | 30.0; 11.3 | 30.5; 13.0 |
| | probe p99 / interactive p99 | 1,391 / 4,007 µs | 35 / **67** | **31** / 270 | 3,882 / 3,950 |

Reading:
- **Throughput of compute applications** (build, xz, Blender): identical within noise for
  all; x264 a bit faster under Aegis (−6%).
- **Latency during a real workload**: Aegis divides the tail of the probe and of interactive
  tasks by 10 to 60 under build and desktop, and by 4 to 5 under Blender.
- **SQLite under CPU load**: +36% transactions/s, p99 −21% (I/O class served first).
- **Desktop (R7)**: the encoding that shares the machine with a build finishes 31 to 44%
  faster (its threads are served on wakeup); the build does not slow down.
- **Probe median**: +2 to +5 µs for Aegis under load (as in Phase 06/08).
- **scx_lavd** (partial mode): clearly worse everywhere except hackbench.

### Defect found: preemption storm (R5, hackbench)

P04/P08 make hackbench **10× slower** (205 s versus 19 s). Counters (`hb1/`): 8.7 M
wakeup preemptions for 9.6 M wakeups (586 k wakeups without preemption): each message wakes up
the receiver, which immediately preempts the sender (classified `cpu_bound` because it no longer blocks);
messages are no longer batched, and the victim goes back through the shared queue. Ablation: without A,
3.3 s. **P08v (victim kept on its CPU) removes the storm** (20.7 s, +9% vs EEVDF).

An unresolved trade-off remains on this scenario alone (`*-sweep.sh`, 2 rounds each):
- without storm (P08v, `--deadline`, `--preempt-min-us`): throughput ≈ EEVDF (20.8–21.3 s) but **probe
  p99 12–15 ms** (EEVDF 2.8 ms): all hackbench tasks are `interactive`, nothing is
  preemptible, the probe waits its turn in `LAT` behind ~900 tasks (traced windows:
  waits of 10–16 ms);
- with preemption (P04, `--victim-local-guard` guard): probe p99 50–230 µs but throughput 5–10×
  slower.
- Tried without effect on the tail: virtual deadline (`--deadline`), mean reference clock
  (`--vtime-avg`), no queue jumping via an idle CPU (`--no-jump`). EEVDF copes because
  it also preempts between tasks of the same rank according to the deadline; this is the next direction
  (deadline-based preemption between `LAT` tasks), not implemented.
- Useful side effect: `--deadline` gives the best probe under 48 hogs (p50 5.1–5.4 µs ≈ EEVDF,
  p99 6.7–7.2 µs < EEVDF); to be confirmed in a full campaign.

All these options are disabled by default; the default remains P04, the best measured
configuration remains **P08v**.

## B. Other kernels and switch-all (distroproof VMs)

Summary (details: `docs/vm-matrix.md`):
- Aegis (BPF object compiled on 7.2.11, CO-RE, static glibc binaries) **loads, runs and
  detaches cleanly on all kernels that have sched_ext**: Arch 7.2.11, Debian sid 7.2.15,
  Fedora 45 7.2.11, Fedora 44 6.19, Gentoo 6.18, NixOS 6.12 — in partial mode and **in switch-all mode**,
  P04 and P08v, from 2 to 16 vCPUs. No ejection, no verifier failure.
- Without sched_ext (clean refusal): Debian 13 (6.12, option not enabled), Alpine virt, Ubuntu 24.04.
- `--switch-all` exists only for VMs: refused unless `AEGIS_ALLOW_SWITCH_ALL=vm` **and** the
  `hypervisor` CPU flag **and** an identified VM (QEMU DMI or `systemd-detect-virt`); tested as refused on
  the host.
- Observations (1 repetition): the interactive advantage depends on **CONFIG_HZ** (bound E = one tick:
  Debian sid HZ=250 → no better than EEVDF); **NixOS 6.12 regression** in S2 (p99 ~15 ms versus
  2.2 ms) unexplained.

## Open directions

1. Deadline-based preemption between `LAT` tasks (hackbench + probe).
2. Replace the "one tick" bound (E) with a high-resolution timer (independence from HZ).
3. Diagnose the NixOS 6.12 regression.
4. Full Phase 06 + 09 campaign with `--deadline`.
