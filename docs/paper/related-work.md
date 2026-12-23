# Paper v1 — related work (R7), draft

> 2026-11-23. Citations marked ✓ were checked against the publisher or the authors' page;
> ◐ = venue inferred, to confirm; ☐ = from memory, to verify before submission.

## Fair-share schedulers in Linux
- **EEVDF**: Stoica, Abdel-Wahab, *Earliest Eligible Virtual Deadline First: a flexible and
  accurate mechanism for proportional share resource allocation*, TR-95-22, Department of Computer
  Science, Old Dominion University, 1995 ✓ (PDF on the first author's page). Linux replaced CFS with EEVDF in 6.6 (Zijlstra); lag-based placement,
  per-task slices (`sched_attr.sched_runtime`) and delayed dequeue came after.
- **CFS and its pitfalls**: Lozi et al., *The Linux Scheduler: A Decade of Wasted Cores*,
  EuroSys 2016 ✓ — load-balancing bugs that leave cores idle; motivates measuring with independent
  tools (our omniscient checks) rather than trusting scheduler counters.
- **Out-of-tree desktop patches**: BORE (Burst-Oriented Response Enhancer, burst-time-based
  penalty on top of CFS/EEVDF), Masahito Suzuki, github.com/firelzrd/bore-scheduler (GPL-2.0, since
  2021) ✓, shipped by CachyOS and PikaOS kernels; latency-nice proposals on
  LKML: Parth Shah's per-task `latency_nice` (2019–2020) and Vincent Guittot's "Add latency_nice
  priority" series (v1 March 2022 to v12 2023, latency used for wakeup preemption) ✓. Closest to Aegis in intent (favour short bursts), but static per-task heuristics without
  classes, gates or placement policy; R6 measures BORE in the same VM harness.

## Pluggable and user-space scheduling frameworks
- **ghOSt**: Humphries et al., *ghOSt: Fast & Flexible User-Space Delegation of Linux
  Scheduling*, SOSP 2021 ✓ — policies in user space via a kernel class and message queues.
- **Syrup**: Kaffes, Humphries, Mazières, Kozyrakis, *Syrup: User-Defined Scheduling Across the
  Stack*, SOSP 2021 ✓ — matching functions in eBPF across thread and network scheduling.
- **Enoki**: Miller et al., *Enoki: High Velocity Linux Kernel Scheduler Development*, EuroSys
  2024 ✓ — Rust schedulers on ghOSt's kernel component, live upgrade, record/replay.
- **Ekiben**: *Agile Development of Linux Schedulers with Ekiben*, arXiv 2306.15076 ✓ — the preprint
  of Enoki (same authors); cite Enoki only.
- **Plugsched**: Ma, Chen, Wu, Deng, Song, Chen, Guo, *Efficient Scheduler Live Update for Linux
  Kernel with Modularization*, ASPLOS 2023 ✓ (DOI 10.1145/3582016.3582054).
- **Skyloft**: *A General High-Efficient Scheduling Framework in User Space*, SOSP 2024 ✓.
- **sched_ext** (Linux 6.12; Heo, Vernet et al.): canonical reference = the kernel documentation,
  *Extensible Scheduler Class*, docs.kernel.org/6.12/scheduler/sched-ext.html ✓ (cite the 7.3 page
  for the version measured). It is the substrate of this work; unlike ghOSt/Enoki it ships in mainline and
  falls back to the fair class on error.
- **sched_ext schedulers we compare against** (sched-ext/scx, v1.1.4): lavd (latency-criticality
  from wake/wait frequencies, built for the Steam Deck), bpfland (interactive boost by voluntary
  context switches), flash, rusty, cosmos, p2dq, rustland, layered (per-scheduler references: the sched-ext/scx repository READMEs, github.com/sched-ext/scx,
  tag v1.1.4 ✓; lavd also has its Steam Deck talks). Aegis differs by an explicit, validated classifier (accuracy
  measured against ground truth) and by a measured, ADR-backed policy.

## Microsecond-scale data-plane schedulers
- **Shinjuku**: Kaffes et al., *Preemptive Scheduling for µsecond-scale Tail Latency*, NSDI 2019 ✓.
- **Caladan**: Fried et al., *Mitigating Interference at Microsecond Timescales*, OSDI 2020 ✓.
- **Concord**: Iyer, Unal, Kogias, Candea, *Achieving Microsecond-Scale Tail Latency Efficiently
  with Approximate Optimal Scheduling*, SOSP 2023 ✓. These target dedicated-core, kernel-bypass servers; Aegis targets
  general-purpose machines with unmodified applications, where the same tension (latency-critical
  vs best-effort work) appears at millisecond scale.

## Classic scheduling policies
- Remzi H. Arpaci-Dusseau and Andrea C. Arpaci-Dusseau, *Operating Systems: Three Easy Pieces*,
  Arpaci-Dusseau Books, version 1.10, November 2023, https://pages.cs.wisc.edu/~remzi/OSTEP/ ✓
  (chapters 7 CPU Scheduling, 8 Multi-level Feedback, 9 Lottery Scheduling, 10 Multi-CPU
  Scheduling). Source of the textbook baselines (FIFO, RR, SJF, MLFQ, lottery, stride; Phase 35).

## Task classification and interactivity detection
- O(1) scheduler's interactivity estimator (merged during Linux 2.5) and its removal for CFS in
  2.6.23 ✓ (kernelnewbies Linux_2_6_23; kernel CFS doc: "no heuristics whatsoever"; the sources say
  "interactivity estimator", not `sleep_avg`, so the paper uses that wording); BFS and its successor MuQSS, Con Kolivas (MuQSS announced on
  LKML, October 2016; per-CPU skiplists, deadline-based, one tunable) ✓; OS QoS classes declared by
  developers: Apple's user-interactive / user-initiated / utility / background classes (Energy
  Efficiency Guide, Dispatch QoS) and Windows EcoQoS (`SetThreadInformation`, Windows 10 build 21359
  onward) ✓. Aegis infers classes online
  instead of trusting declarations, and gates its own mistakes at scale (churn gate, latency cap,
  automatic background).
- 2026 work we checked and either tested or set aside: `docs/research/literature-aegis.md`
  (UFS lock inversion, cgroup idle baseline, CPU–GPU layer-wise scheduling, MorphSched...).
- arXiv shortlist, abstract pages read 2026-11-25 ✓ (all v1): 2611.19893 Kaushik (Ampere), EEVDF
  hrtick repick, cs.OS; 2611.23655 Anna Arpaci-Dusseau, cgroup + SCHED_IDLE, cs.OS; 2605.02377
  Bilodeau-Savaria, Nidzwetzki, Scherzinger, Kemme, UFS, cs.DB; 2611.08509 MorphSched, Zhang et al.
  (9 authors), cs.OS (page says submitted 27 Sep 2026 despite the 2611 id: cite without month);
  2402.07578 LFOC (ICPP 2019); 2402.07693 LFOC+ (IEEE TC 71(8), 2022).

## What to write
One paragraph per group, ending each with how Aegis differs; ≈1 page. Verify every ☐/◐ first.

Sources checked (2026-11-24 additions): [EEVDF TR](https://people.eecs.berkeley.edu/~istoica/papers/eevdf-tr-95.pdf),
[BORE](https://github.com/firelzrd/bore-scheduler), [latency_nice v2](https://lore.kernel.org/all/20220512163534.2572-2-vincent.guittot@linaro.org/T/),
[MuQSS announce](https://lkml.iu.edu/hypermail/linux/kernel/1610.3/04905.html), [Apple QoS](https://developer.apple.com/library/archive/documentation/Performance/Conceptual/EnergyGuide-iOS/PrioritizeWorkWithQoS.html),
[Windows QoS](https://learn.microsoft.com/windows/win32/procthread/quality-of-service), [sched_ext docs](https://docs.kernel.org/6.12/scheduler/sched-ext.html),
[Concord](https://dslab.epfl.ch/pubs/concord.pdf), [Plugsched](https://github.com/aliyun/plugsched).
Earlier: [ACM ghOSt/Syrup](https://dl.acm.org/doi/10.1145/3477132.3483548),
[Enoki](https://dl.acm.org/doi/10.1145/3627703.3629569), [Ekiben](https://arxiv.org/abs/2306.15076),
[Plugsched DOI](https://dl.acm.org/doi/pdf/10.1145/3582016.3582054),
[Skyloft](https://madsys.cs.tsinghua.edu.cn/publication/skyloft-a-general-high-efficient-scheduling-framework-in-user-space/SOSP24-Jia.pdf),
[Wasted cores](https://dl.acm.org/doi/10.1145/2901318.2901326).
