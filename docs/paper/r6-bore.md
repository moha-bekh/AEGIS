# R6 — Aegis against BORE (in-kernel, VM), 2026-11-25

Same kfair VM harness as KERN-01 (16 vCPU, 2 sockets, 8 GB, KVM, `-cpu host`), same night, 3 rounds,
order rotated, workloads W1–W9 (`vm/kfair/guest-init.sh`).

- **BORE**: BORE 7.0.0 (firelzrd/bore-scheduler, 7.3 patch, sha256 0de0f56c…) on v7.3.5, worktree
  `AEGIS-kernel-bore` (branch `bore-7.3.5` of `third_party/linux`, worktree removed 2026-12-05; `aceeecae5`), `CONFIG_SCHED_BORE=y`. `eevdf` = the same kernel with
  `sched_bore=0`; `bore` = `sched_bore=1` (recorded per run in `raw/*.bore.txt`).
  `vm/results/20261124T230432Z-kfair-bore`.
- **Aegis in the kernel** (`kaegis`, KERN-01 patches on v7.3.5) and its own EEVDF:
  `vm/results/20261124T231917Z-kfair-b8`.
- `scx` = Aegis through sched_ext (the published version), run in both campaigns.

Each ratio is against the EEVDF of its own kernel (medians, n = 3).

| measure | BORE | Aegis in kernel | Aegis (sched_ext) |
|---|---:|---:|---:|
| W8 interactive + N hogs, p99 | 8.72 µs (EEVDF 993) | 10.1 µs (EEVDF 1 191) | 11.9–12.3 µs |
| W9 interactive + short tasks (build-like), p99 | **35.3 µs** (EEVDF 2 106) | 526 µs (EEVDF 2 649) | 971–976 µs |
| W9 short tasks completed | −7% | −6% | −1 to −2% |
| W1 probe, 2N hogs, p99.9 | 159 µs (EEVDF 1 458) | **14.7 µs** (EEVDF 1 972) | 13.9–14.3 µs |
| W2 probe, N/2 hogs, p99 | +63% (31.2 vs 19.2 µs) | — | +10% |
| W3 hackbench, duration | +12% | +20% | +43% / +112% |
| W3 hackbench, probe p99.9 | **+67%** (3 443 vs 2 066 µs) | −81% (510 µs) | −98% (40 µs) |
| W4 / W5 rpc throughput | 0% / 0% | −1% / −1% | −3 to −4% |
| W1/W6/W8 hog throughput | 0% | 0% | 0 to +2% |

## Reading

- **BORE is the strongest competitor measured so far, and wins one case outright**: interactive
  threads beside a stream of short-lived tasks (W9, the kernel-build pattern), 35 µs at p99 against
  526 µs for Aegis in the kernel and ~970 µs through sched_ext. Its burst score penalises the short
  tasks as they fork, which is exactly the case Aegis's classifier sees too late (§7 of the paper).
- **Aegis wins the worst-case wakeups under oversubscription**: probe p99.9 with 2N hogs 14–15 µs
  against 159 µs for BORE; during hackbench Aegis cuts the probe's tail (−81% in kernel, −98% through
  sched_ext) where BORE makes it worse than EEVDF (+67%).
- **Typical interactive load (W8)**: both ~100× better than EEVDF, BORE slightly ahead (8.7 vs 10 µs).
- **Costs**: BORE keeps client/server throughput (0%) and costs least on hackbench (+12%); it costs
  at light load (W2 p99 +63%). Aegis in the kernel −1% on rpc, +20% on hackbench.
- No single winner: BORE is better on fork-heavy interactive mixes, Aegis on oversubscribed wakeup
  tails and message passing. A VM result (16 vCPU): directions, not bare-metal magnitudes.
