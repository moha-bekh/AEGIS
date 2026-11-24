# Paper v1 — related work (R7), draft

> 2026-11-23. Citations marked ✓ were checked against the publisher or the authors' page;
> ◐ = venue inferred, to confirm; ☐ = from memory, to verify before submission.

## Fair-share schedulers in Linux
- **EEVDF**: Stoica, Abdel-Wahab, *Earliest Eligible Virtual Deadline First: a flexible and
  accurate mechanism for proportional share resource allocation*, technical report, 1995 ☐ (report
  number to verify). Linux replaced CFS with EEVDF in 6.6 (Zijlstra); lag-based placement,
  per-task slices (`sched_attr.sched_runtime`) and delayed dequeue came after.
- **CFS and its pitfalls**: Lozi et al., *The Linux Scheduler: A Decade of Wasted Cores*,
  EuroSys 2016 ✓ — load-balancing bugs that leave cores idle; motivates measuring with independent
  tools (our omniscient checks) rather than trusting scheduler counters.
- **Out-of-tree desktop patches**: BORE (Burst-Oriented Response Enhancer, burst-time-based
  penalty on top of CFS/EEVDF) ☐ (project page), shipped by CachyOS; latency-nice proposals on
  LKML ☐. Closest to Aegis in intent (favour short bursts), but static per-task heuristics without
  classes, gates or placement policy; R6 measures BORE in the same VM harness.

## Pluggable and user-space scheduling frameworks
- **ghOSt**: Humphries et al., *ghOSt: Fast & Flexible User-Space Delegation of Linux
  Scheduling*, SOSP 2021 ✓ — policies in user space via a kernel class and message queues.
- **Syrup**: Kaffes, Humphries, Mazières, Kozyrakis, *Syrup: User-Defined Scheduling Across the
  Stack*, SOSP 2021 ✓ — matching functions in eBPF across thread and network scheduling.
- **Enoki**: Miller et al., *Enoki: High Velocity Linux Kernel Scheduler Development*, EuroSys
  2024 ✓ — Rust schedulers on ghOSt's kernel component, live upgrade, record/replay.
- **Ekiben**: *Agile Development of Linux Schedulers with Ekiben*, arXiv 2306.15076 ✓ (venue of a
  later version to check).
- **Plugsched**: Ma et al., *Efficient Scheduler Live Update for Linux Kernel with
  Modularization*, ASPLOS 2023 ◐ (DOI 10.1145/3582016.3582054).
- **Skyloft**: *A General High-Efficient Scheduling Framework in User Space*, SOSP 2024 ✓.
- **sched_ext** (Linux 6.12; Heo, Vernet et al.) ☐ for the canonical reference (kernel docs and
  LWN coverage). It is the substrate of this work; unlike ghOSt/Enoki it ships in mainline and
  falls back to the fair class on error.
- **sched_ext schedulers we compare against** (sched-ext/scx, v1.1.4): lavd (latency-criticality
  from wake/wait frequencies, built for the Steam Deck), bpfland (interactive boost by voluntary
  context switches), flash, rusty, cosmos, p2dq, rustland, layered ☐ (per-scheduler references:
  repository READMEs and talks). Aegis differs by an explicit, validated classifier (accuracy
  measured against ground truth) and by a measured, ADR-backed policy.

## Microsecond-scale data-plane schedulers
- **Shinjuku**: Kaffes et al., *Preemptive Scheduling for µsecond-scale Tail Latency*, NSDI 2019 ✓.
- **Caladan**: Fried et al., *Mitigating Interference at Microsecond Timescales*, OSDI 2020 ✓.
- **Concord** (SOSP 2023) ☐. These target dedicated-core, kernel-bypass servers; Aegis targets
  general-purpose machines with unmodified applications, where the same tension (latency-critical
  vs best-effort work) appears at millisecond scale.

## Task classification and interactivity detection
- O(1) scheduler's sleep-average interactivity estimator (Linux 2.6) and its removal for CFS ☐;
  BFS/MuQSS ☐; Windows/macOS QoS classes (developer-declared) ☐. Aegis infers classes online
  instead of trusting declarations, and gates its own mistakes at scale (churn gate, latency cap,
  automatic background).
- 2026 work we checked and either tested or set aside: `docs/research/literature-aegis.md`
  (UFS lock inversion, cgroup idle baseline, CPU–GPU layer-wise scheduling, MorphSched...).

## What to write
One paragraph per group, ending each with how Aegis differs; ≈1 page. Verify every ☐/◐ first.

Sources checked: [ACM ghOSt/Syrup](https://dl.acm.org/doi/10.1145/3477132.3483548),
[Enoki](https://dl.acm.org/doi/10.1145/3627703.3629569), [Ekiben](https://arxiv.org/abs/2306.15076),
[Plugsched DOI](https://dl.acm.org/doi/pdf/10.1145/3582016.3582054),
[Skyloft](https://madsys.cs.tsinghua.edu.cn/publication/skyloft-a-general-high-efficient-scheduling-framework-in-user-space/SOSP24-Jia.pdf),
[Wasted cores](https://dl.acm.org/doi/10.1145/2901318.2901326).
