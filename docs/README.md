# Aegis documentation

The documentation, the code and its comments are in English. Every figure
comes from a campaign cited by its id: `benchmarks/results/<UTC>-<name>/`
for the host, `vm/results/…` for virtual machines. Raw data are kept.

## Where to start

| I want to… | read |
|---|---|
| understand the project in 5 minutes | [`../README.md`](../README.md), then the presentation page [`site/reference-page.html`](site/reference-page.html) |
| know how Aegis decides | [`architecture.md`](architecture.md) |
| see the results and their limits | [`synthesis.md`](synthesis.md) (paper draft, Nov. 15), then the recent reports below |
| the current baseline (2026-11-19, after the BIOS change) | [`remeasure-2026-11-19.md`](remeasure-2026-11-19.md) |
| reproduce the results | [`reproduce.md`](reproduce.md) |
| understand sched_ext | [`sched-ext-notes.md`](sched-ext-notes.md) |
| load Aegis safely | [`environment.md`](environment.md) (recovery), [`gate-a.md`](gate-a.md), [`first-load-procedure.md`](first-load-procedure.md) |
| propose and measure an idea | [`test-strategy.md`](test-strategy.md), then the promotion rule below |
| work on the repository with an agent | [`../AGENTS.md`](../AGENTS.md), [`../AEGIS_ROADMAP.md`](../AEGIS_ROADMAP.md) |

## Method

- **Reference machine**: Ryzen 9 3900X (12 cores, 24 threads, 4 CCXs each with its own L3),
  kernel 7.2.11-arch1-1, HZ = 1000 ([`environment.md`](environment.md)). Other kernels and
  topologies run in virtual machines ([`vm-matrix.md`](vm-matrix.md), [`phase-34.md`](phase-34.md)).
- **Baseline**: the Linux fair class, EEVDF. We do not call it "CFS": the real CFS
  (before 6.6) is compared only in VM ([`phase-35.md`](phase-35.md)).
- **Staged measurements** ([`test-strategy.md`](test-strategy.md)): 2 min reproducer, then
  `quick.sh` (10 min), confirmation (25 min), and finally a full campaign. A full campaign
  includes the synthetic workloads S1 to S6 (`phase06.sh --s6`) and the applications R1 to R9
  (`phase09.sh`), in 3 rounds, with the scheduler order rotated each round.
- **Promotion**: an option becomes default only if it passes Gate A (0, 12 and 48 CPU-bound
  tasks) and regresses **nowhere** on the full campaign. Each promotion has its ADR.
- **Negative results**: kept, documented, and the option stays in the code, disabled.

## Decisions (ADR)

In [`decisions/`](decisions/). Those that set the current default:

| ADR | decision |
|---|---|
| [0003](decisions/0003-partial-switch-first.md) | partial mode mandatory (switch-all only in VM or with an operator present) |
| [0006](decisions/0006-strict-scx-constants.md) | sched_ext constants read from BTF, no silent fallback |
| [0009](decisions/0009-rule-based-classifier.md) | integer rule-based classifier (normative specification) |
| [0010](decisions/0010-adaptive-policy.md) | adaptive policy: wakeup preemption, LAT/BATCH queues |
| [0013](decisions/0013-default-p10.md) | default profile P10: local victim, 250 µs LAT timer, queue head |
| [0014](decisions/0014-consolidation-runtime-tunables.md) | options removed, tunables adjustable at runtime |
| [0015](decisions/0015-sync-guard-default.md) to [0020](decisions/0020-queued-wakeup-default.md) | sync guard, victim drain, previous CPU, kernel threads, `fair-keep`, learned sync, queued wakeups |
| [0021](decisions/0021-exp00-dedicated-core-no-go.md) | no dedicated core and no machine-learning engine |
| [0022](decisions/0022-auto-bg-default.md) to [0025](decisions/0025-pack-default.md) | automatic massive background, vtime clock, wakeups within the CCX, packing at low load |
| [0026](decisions/0026-preempt-unknown-default.md) | wakeups of not-yet-classified tasks may preempt |
| [0027](decisions/0027-idle-cost-default.md) | near-zero idle cost (in-kernel partial-mode check, dispatch fast exits) |
| [0029](decisions/0029-sync-affine-default.md) | synchronous wakeups near the waker at low load (light-server energy) |
| [0030](decisions/0030-preempt-mixed-default.md) | light `mixed` wakeups may preempt CPU-bound tasks (game main thread) |
| [0032](decisions/0032-batch-lag-default.md) | lag preemption for fan-out tasks, victim back to the vtime order (game replay under load) |
| [0033](decisions/0033-gpu-fg.md) | `--gpu-fg` (opt-in): GPU device holders take the fg role (inference engine trapped in cpu_bound beside a compiler) |
| [0034](decisions/0034-cp-loan.md) | `--cp-loan` (opt-in): critical-path loan to same-process wakees; `--futex-boost` follow-up (lock inversion closed) |
| [0035](decisions/0035-unknown-churn-default.md) | `--unknown-churn-pm 150` by default: a stream of new CPU-heavy tasks no longer starves long-running work (FAIR-05 F7 91 → 9.5%) |
| [0036](decisions/0036-latcap-gate-exact-nice.md) | `--lat-cpu-cap 800` gated at 250‰ + `--exact-nice` by default (F4 79 → 11%, F2b 28 → 1.5%) |
| [0037](decisions/0037-slice-10ms-default.md) | 10 ms slice by default under p10 (game slow turns under load 58 → 7) |
| [0038](decisions/0038-churn-ext-share-default.md) | churn gate share over Aegis's own run time (`--churn-ext-share`, 40‰) by default: a build confined to part of the CPUs no longer stalls a video encoder (Kyber p99 190 → 64 ms) |
| [0028](decisions/0028-server-profile-research.md) | service-oriented scheduling programme (Part IV) and its gates |

ADRs 0001, 0002, 0004, 0005, 0007, 0008, 0011 and 0012 set the host, the tools, the probe, the
Rust loader, the accounting, the measurement points, the predictor (rejected) and the branches of
Phase 07.

## Phases

One phase = a design note, a test plan, results (or "not tested") and an
acceptance checklist. "Promoted" points to the ADR that made it a default. "Null" or
"negative": the option stays opt-in.

### Part I — build and validate (Phases 00 to 10)

| phase | topic | outcome |
|---|---|---|
| [00](phase-00-plan.md) | host qualification, reproducible lab | EEVDF baseline |
| [01](phase-01.md) | minimal instrumented scheduler ([audit](phase-01-audit.md), [validation](phase-01-report.md)) | first safe load |
| [02](phase-02.md) | observing task behavior ([plan](phase-02-plan.md), [workloads](phase-02-workloads.md), [analysis](phase-02-analysis.md)) | per-task signatures |
| [03](phase-03.md) | rule-based classification ([replay](phase-03-eval.md)) | promoted (ADR 0009) |
| [04](phase-04.md) | adaptive per-class policy | promoted (ADR 0010) |
| [05](phase-05.md) | predictive version ([evaluation](phase-05-predeval.md)) | negative (ADR 0011) |
| [06](results.md) | performance study against EEVDF and lavd | reference report |
| [07](phase-07.md) | three research branches | ADR 0012 |
| [08](phase-08.md) | consolidated configuration, local victim | promoted (ADR 0013) |
| [09](phase-09.md) | real applications, other kernels | R1 to R9 bench |
| [10](phase-10.md) | LAT timer, bounded queue head ([independent measurement](phase-10-omn.md), [timer](lat-timer.md), [NixOS 6.12](nixos-6.12.md)) | promoted (ADR 0013) |

### Part II — research (Phases 11 to 19)

| phase | topic | outcome |
|---|---|---|
| [11](phase-11.md) | consolidation, runtime tunables | ADR 0014 |
| [12](phase-12.md) | locality: BATCH per LLC | promoted later (ADR 0024) |
| [13](phase-13.md) | wakeup graph, sync guard, previous CPU | promoted (ADR 0015, 0016) |
| [14](phase-14.md) | online auto-tuning | negative |
| [15](phase-15.md) | learned policy, distilled for BPF | negative |
| [16](phase-16.md) | application roles (audio, rendering) | opt-in |
| [17](phase-17.md) | energy-aware placement | promoted later (ADR 0025) |
| [18](phase-18.md) | robustness, scaling (10,000 threads) | victim drain promoted (ADR 0016) |
| [19](synthesis.md) | research synthesis | paper draft |

### Part III — compare and close the gaps (Phases 20 to 41)

| phase | topic | outcome |
|---|---|---|
| [20](phase-20.md) | against published sched_ext schedulers | `--kthread-boost` promoted (ADR 0017) |
| [20b](phase-20b.md) | compliance audit ([VM](phase-20b-vm.md)) | `--fair-keep` promoted (ADR 0018) |
| [21](phase-21.md) | learned synchronous wakeup hint | promoted (ADR 0019) |
| [22](phase-22.md) | LAS in the LAT queue | null |
| [23](phase-23.md) | CoDel on the LAT queue | null |
| [24](phase-24.md) | per-LLC queues with work stealing | null |
| [25](phase-25.md) | preferred cores (CPPC) | null |
| [26](phase-26.md) | on-the-fly core reallocation | null |
| [27](phase-27.md) | QoS classes | not promoted |
| [Gate J](gate-j.md) | review of Phases 20b to 27 | decisions |
| [28](phase-28.md) | client/server gaps against EEVDF ([patched kernel](phase-28-kernel.md)) | promoted (ADR 0020) |
| [EXP-00](exp-00.md) | predictive engine on a dedicated core | negative (ADR 0021) |
| [EXP-01](exp-01.md) | automatic massive-background tag | promoted (ADR 0022) |
| [29](phase-29.md) | median cost, cgroups, migrations, switch-all ([migrations](migrations.md)) | diagnostics |
| [30](phase-30.md) | `nice 19` over-served, waiting behind an RT task | promoted (ADR 0023) |
| [31](phase-31.md) | hackbench: CCX of the waking task | promoted (ADR 0024) |
| [32](phase-32.md) | energy at low load, class export | packing promoted (ADR 0025) |
| [33](phase-33.md) | sync wakeups near the waker | not promoted |
| [34](phase-34.md) | origin of migrations, topologies in VM | diagnostics |
| [35](phase-35.md) | against textbook schedulers and the real CFS | comparison; `--victim-lat-yield` negative |
| [37](phase-37.md) | origin of the 266 µs floor | `--victim-any` negative; `--preempt-unknown` promoted (ADR 0026) |
| [38](phase-38.md) | ping-pong gap in a saturated VM | `--sync-local` opt-in (VM gain, latency cost) |
| [39](phase-39.md) | L3 contention between cache-heavy processes | `--cache-spread` opt-in (×2.6 with co-located heavy processes, no real-app gain) |
| [40](phase-40.md) | the same, on a saturated machine | `--cache-queue` experimental opt-in (saturated +7–14%, EEVDF still ahead; hurts with idle CPUs) |
| [41](phase-41.md) | remaining gaps: idle power, client/server, light-server energy | idle +2.8 W fixed (ADR 0027); R8/R9 gap shown to be the sched_ext mechanism |
| [42](phase-42.md) | light-server energy | `--sync-affine` promoted with an eighth-of-the-CPUs guard (ADR 0029): E2 back to the EEVDF level |
| [42 (kernel)](phase-42-kernel.md) | where the sched_ext mechanism spends the rpc gap (VM only) | mechanism-only controls lose 3–4%; ext pick fast path prototype recovers ≤0.4%: no custom kernel |

### Gaming

| phase | subject | outcome |
|---|---|---|
| [GAMING-00/01](gaming-roadmap.md) | synthetic frame pipeline (`synth-load game`) against EEVDF and `scx_lavd` | [results](gaming-01.md): Aegis worst under load (G6: 53 FPS, 81% stutters); cause: the main thread is MIXED and never preempts |
| [GAMING-02](gaming-01.md) | `--preempt-mixed` | 144 FPS and < 1% stutters in every loaded scenario, ahead of `scx_lavd`; phase06/phase09 within noise: **default** (ADR 0030) |
| [GAMING-03](gaming-03.md) | 0 A.D. (real engine): headless render + deterministic replay, against EEVDF and `scx_lavd` | best 1%-low FPS under load (G6: 60 vs 30); replay slower under heavy load; `--batch-lag-preempt` opt-in (hackbench +20% time) |

### Part IV — service-oriented scheduling

| phase | subject | outcome |
|---|---|---|
| [SERVER-00](server-00.md) | audit, sched_ext limits, GO/NO-GO per axis; [roadmap](server-roadmap.md) | A GO (observation), B conditional, C GO, D NO-GO (new mechanisms), E GO later |
| [SERVER-01](server-01.md) | per-cgroup observation (`--groups`, opt-in) | CPU time within 0.06% of `cpu.stat`, +87–90 ns per wakeup, Gate A 0 failures |
| [SERVER-02](server-02.md) | service benchmarks against EEVDF, EEVDF + cgroups, `scx_layered` | under contention Aegis serves the chain where EEVDF ± cgroups drops 20–59%; `scx_layered` told the tenant does better at 80%; H-B0 holds under contention (Aegis ~50 µs/request left); H-B1 holds on Aegis (95% precision) |
| [SERVER-03](server-03.md) | existing options on service scenarios; new `--wake-llc-mode` bits | `--wake-llc-mode 9`: V4 dropped 8.4% → 0.2%, V5 p99 16.4 → 1.24 ms, M2 p99 −49%; not default (G6 game replay worse) |
| [SERVER-04](server-04.md) | critical-path shadow mode (`--cp-shadow`) | precision 82–88% under contention; holder already in a local DSQ, 4 µs wait: loan dropped |
| [SERVER-05](server-05.md) | multi-CPU cgroup entitlement (`--cgroup-share`) | API tenant p99 worse than no cgroup charge: refuted, opt-in only |
| [SERVER-06](server-06.md) | `--server` profile | = `--wake-llc-mode 9` (only SERVER-03..05 winner); Gate A 0 failures |
| [SERVER-07](server-07.md) | final server evaluation, switch-all, vs EEVDF + cgroups and `scx_layered` | Aegis with no configuration: 97.5–97.7% within the 1 ms SLO under contention (EEVDF 0%, configured `scx_layered` 98.8–99.1%); gap left: saturation V4 |
| [TUNE-01](tune/TUNE-01.md) | `aegis-sched eevdf-tune`: the classifier driving stock EEVDF, no sched_ext | 99% of the gain on stable mixes, 60–76% on applications (short-lived tasks escape it); no sched_ext overhead |
| [KERN-01](kernel/KERN-01.md) | plan step 8: Aegis as an EEVDF patch, kernel 7.3.5 + ADR 0022/0026/0030/0035/0036, VM | interactive p99 ÷110, short-lived-task case ÷19 (sched_ext ÷2.8), rpc −0.6 to −1.4% (sched_ext −4%), hackbench +3% (sched_ext +41%); open: W1 p99.9 and W9 completions with AEGIS_AUTOBG |
| [KERN-02](kernel/KERN-02.md) | plan step 9: Aegis as its own class, design note (A3 pick replacement first, A2 native class on go/no-go, A1 not planned) | design only |

| phase | subject | outcome |
|---|---|---|
| [INF-00](inference/feasibility.md) | AI inference scheduling: audit, feasibility ([state of the art](inference/engines.md), ADR [0031](decisions/0031-inference-research-architecture.md)) | accepted: axis A in Aegis (engine loop misclassified `cpu_bound`), axis B separate project; INF-01 started |
| [INF-01](inference/inf-01.md) | Inference lab (vLLM 0.34 + llama.cpp, sm_75), `inf01.sh`, noise study under EEVDF | GO: TPOT p50 CV 1.8%, ITL p99 CV 4.9%; 96 CPU hogs: TTFT ×3.5, TPOT ×2.5 (prefix caching off: it biased the first run) |
| [INF-03](inference/inf-03.md) | EEVDF vs Aegis on vLLM (hogs, kernel build, 0.5B/3B/7B-AWQ; vs niced EEVDF and scx_lavd) | Aegis defaults: 96 hogs TTFT 126 → 36 ms (idle 35), hogs −1%; beside make -j48 the engine can be trapped in `cpu_bound` (TPOT ×3.8 vs EEVDF); `--gpu-fg` (ADR [0033](decisions/0033-gpu-fg.md), opt-in) fixes it |
| [MANUAL-01](manual-01.md) | Guided blind campaign with the operator: real game (Steam/Proton) and desktop under background load, MangoHud frame times + probe + ratings | ready, not run |

## Other documents

- [`experiments.md`](experiments.md): log of all campaigns, append-only.
- [`schemas/taskwin-v1.md`](schemas/taskwin-v1.md): format of the observer traces.
- [`lan-ssh-procedure.md`](lan-ssh-procedure.md): fallback access, specific to the development host.
- [`site/`](site/): source of the presentation page.
- [`design.md`](design.md): Phase 00 target architecture, superseded by [`architecture.md`](architecture.md).
