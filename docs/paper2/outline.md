# Paper 2 — Aegis inside the Linux scheduler: outline and readiness

> 2026-12-05. Paper 1 covers the sched_ext scheduler (`docs/paper/`). Paper 2 covers the in-kernel
> variant: the same policy written into `kernel/sched/fair.c` and shipped as the `linux-aegis`
> package. Sources: `docs/kernel/KERN-01.md`, `docs/kernel/KERN-02.md`, `docs/paper/r6-bore.md`.
> Nothing here is a new result; every number below is already in those notes.

## Working title
*Workload-aware scheduling without sched_ext: porting a BPF scheduler's policy into EEVDF.*

## The question
Paper 1 shows a workload-aware policy cuts wakeup tails 10–100× but costs 3–4% of saturated
client/server throughput through sched_ext. Three questions follow:
1. Is that cost the policy or the mechanism?
2. Does the policy survive inside EEVDF, next to its eligibility and lag rules?
3. What does it take to ship it as a kernel people install?

## Planned structure
1. **Introduction.** The sched_ext result and its cost; the claim: inside the fair class the latency
   gains stay and the cost drops to 1–2%, and one knob (the latency slice) decides most of the
   trade-off.
2. **Background.** EEVDF (eligibility, lag, `PREEMPT_SHORT`), sched_ext's wakeup path, paper 1's
   classifier and rules.
3. **Design.**
   - Variant B (KERN-01): the classifier and every default rule as `SCHED_FEAT`s in `fair.c`, off
     by default, so the kernel stays stock EEVDF until switched on (patches 0001–0005, +866 lines).
   - FIFO picks for latency tasks (`AEGIS_PICK`, A3, ~80 lines) with a starvation bound.
   - `CONFIG_SCHED_AEGIS_DEFAULT` and the 1 ms latency slice (patches 0008–0009).
   - Rejected: a separate scheduling class (A2, 772-line `aegis.c`), and a core rewrite (A1).
4. **Method.** KVM harness (16 vCPUs, same kernel binary per configuration, W1–W11, rotated order);
   then bare metal (Ryzen 9 3900X) with paper 1's quick screen against stock EEVDF measured the
   same day.
5. **Results.**
   - Mechanism vs policy: client/server −1.4% / −0.6% in the kernel against −3.7% / −4.0% through
     sched_ext (VM, KERN-01); on bare metal −1 to −2% (aegis3).
   - Short-lived tasks: interactive p99 ÷19 beside 60 ms processes (sched_ext ÷2.8); with FIFO
     picks 106 µs against 2,442 for EEVDF (KERN-02 A3).
   - FIFO vs separate class: A2 gains a few µs on probe tails, loses 2.1% on the rpc chain and 3.4×
     on short-task tails, so it was stopped by its own go criterion.
   - The latency slice: the slice sweep (100 µs → 1 ms) moves the service chain from −23% to +19%
     against EEVDF while W1/W8 tails stay (KERN-02 VM); on bare metal aegis3 gives chain +42%,
     hackbench and kernel build level, replay +3% (p = 0.46), probe p99.9 2,712 → 13 µs.
   - Against BORE (R6, VM): no single winner. BORE wins fork-heavy interactive mixes (W9 35 µs vs
     526), Aegis the oversubscribed wakeup tails (W1 p99.9 14.7 µs vs 159) and hackbench's probe.
6. **Where the remaining cost is.** CPU-bound tasks beside the chain −4 to −5%; replay variance.
7. **Limitations.** One bare-metal machine; VM magnitudes; no energy, cgroup or RT study in the
   kernel version; the patch must be rebased per kernel release.
8. **Related work.** Paper 1's §9, plus BORE, latency-nice, Project C (BMQ/PDS), CachyOS kernels.

## What is still missing (measure before writing)
| # | item | why a reviewer asks | cost |
|---|---|---|---|
| K1 | full suite on aegis3 vs stock, bare metal (phase06, phase09 R1–R9, server02, gaming03) | the quick screen is 2 rounds of 8 scenarios | a night, user reboots into aegis3 |
| K2 | BORE on bare metal, same day as aegis3 | R6 is VM only | build a BORE package, a reboot, a night |
| K3 | W9 gap with BORE: port a fork-time burst hint? | BORE's one clear win | VM, a day, then K1 again |
| K4 | second and third machines (Intel hybrid, ARM) | same as paper 1 R1 | with paper 1's R1 machines |
| K5 | energy at idle and light load | a kernel people install | phase32 on aegis3 |
| K6 | 5+ rounds and bootstrap CIs on the headline results | same as paper 1 R2 | a night |

## Order
After paper 1 is out: K1 and K2 in the same week (two reboots), then K6, K5; K3 only if K2
confirms BORE's W9 lead on bare metal; K4 with paper 1's machines.
