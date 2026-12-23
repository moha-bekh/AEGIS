# Paper v1 — limitations (R11) and threats to validity (R12), draft

> Numbers are today's (site, Nov 23) until the `paper-v1` campaigns replace them.

## Limitations of Aegis
- **Saturated client/server throughput: −3 to −4%** against EEVDF (R8 −2.9%, R9 −3.6%,
  Nov 23; SERVER-07 V1 −3.8% whole machine). A sched_ext scheduler that decides nothing already
  loses 3–4% (Phase 42, `scx_null`), and the same policy written in the kernel is at −0.6 to
  −1.4% (KERN-01, VM): the cost is the sched_ext wakeup path, not the policy. Paper 2 treats it.
- **Lock-holder inversion** (SERVER-02 L1): background threads holding a lock shared with the
  latency path are demoted with it; the default falls from 96% to 11% of requests within the SLO.
  `--server` limits it (61%); a lock-aware fix (`--cp-loan`, ADR 0034) is open.
- **Energy on a lightly loaded server**: +9% per request; `--sync-affine` (Phase 33) narrows it
  but costs under load, so it stays opt-in. Idle power is level with EEVDF since ADR 0027.
- **Median latency**: +0.5 to 3 µs when nothing contends (the sched_ext path; Phase 29).
- **Saturated ping-pong in a VM**: −8 to −11% (wakeups that change CPU each time); `--sync-local`
  (Phase 38, opt-in) brings it to −3 to −4%.
- **Short-lived CPU-heavy tasks** complete a little slower beside interactive work (KERN-01 W9:
  −8% in the kernel version); the latency gain is bought partly from them, by design.
- **Partial mode semantics**: in the main campaigns only the measured tasks run on sched_ext;
  whole-machine results (ranking, SERVER-07, fair01) confirm the direction.

## Threats to validity
- **One main machine** (Ryzen 9 3900X, 24 threads, 4 CCX): mitigated by R1 (bare-metal Intel,
  ARM, a hybrid Intel desktop) and the 15-distribution VM matrix (loading and S2).
- **Synthetic interactive load**: the interactive threads and the probe are models; real
  interactive cases are the games (0 A.D. headless render, Cyberpunk 2077 built-in benchmark,
  Witcher 3 on a Steam Deck), the busy desktop scenario and the inference server. No human
  perception study.
- **Baseline fairness**: scx schedulers at default settings plus their loader's documented modes
  (R4); EEVDF tuned by hand four ways (nice 19, SCHED_BATCH, `eevdf-tune`, idle cgroup); CFS only
  in a VM (two kernels cannot coexist).
- **Statistics**: rotated rounds and medians; 10 rounds with bootstrap CIs for the headline results
  (R2); p99.9 rests on ~10 samples per second of probe, so its noise is reported.
- **Development bias**: Aegis was tuned on these benchmarks. Countermeasures: every default change
  required no regression on the full campaign (ADR process), held-out workloads added late
  (SERVER-07, inference, Cyberpunk, Steam Deck, streaming) were not used for tuning before their
  first measurement, and negative results are reported.
- **Kernel versions**: campaigns span 7.2.11 and 7.3.5; `paper-v1` reruns the headline set on 7.3.5
  only (R3).
