# INF-00 — AI inference scheduling: audit and feasibility

> 2026-11-20. Status: **accepted** (ADR 0031); INF-01 started. Companion documents: [`engines.md`](engines.md) (state of the art, every claim
> tagged and sourced), ADR [0031](../decisions/0031-inference-research-architecture.md).

Two explorations run side by side and are never mixed in one experiment:
- **Axis A — Aegis, inference-friendly.** Does the Linux CPU scheduler change what an inference
  engine delivers (TTFT, TPOT, ITL, goodput), and can Aegis do better than EEVDF for it?
- **Axis B — the engine's request scheduler.** Admission, batching, prefill/decode, KV cache,
  preemption inside vLLM / SGLang / llama.cpp. Independent of `sched_ext`.

Vocabulary: TTFT = arrival → first token; TPOT = (E2E − TTFT)/(n_out − 1); ITL = every gap
between streamed tokens (more tail-sensitive than TPOT); goodput (DistServe) = the largest
request rate at which ≥ X% of requests meet both a TTFT and a TPOT SLO. `vllm bench serve
--goodput` reports a different quantity (requests/s meeting the SLO at one offered rate); we
report both, named.

---

## 1. Hardware inventory (measured 2026-11-20, read-only)

| item | value | consequence |
|---|---|---|
| CPU | Ryzen 9 3900X, 12 cores / 24 threads, 4 CCX × 3 cores, 16 MB L3 per CCX, one NUMA node | CCX placement matters, NUMA does not |
| RAM | 62 GB DDR4 | CPU-only llama.cpp 3B Q4 ≈ 15–25 tok/s decode (derived, unverified) |
| GPU | **RTX 2080 Ti (TU102), compute capability 7.5, 11 GB**, 300 W, PCIe 3.0 x16 | fp16 only (no bf16, no FP8), no FlashAttention-2, no Marlin |
| driver / toolkit | `nvidia-open` 615.78.08, CUDA 13.4 (`/opt/cuda`) | CUDA 13 dropped sm_50–sm_72, keeps sm_75 (to check: `torch.cuda.get_arch_list()`) |
| Python | 3.14 system, no torch, no vLLM, no llama.cpp | a pinned `uv` venv (Python 3.12) is needed; ~8–10 GB |
| disk | 55 GB free on `/home` | venv + 3–4 models (≤ 20 GB) fits; no large model zoo |
| GPU sharing | the same GPU renders the desktop (330 MB used) and the GAMING-03 visual test | inference and game campaigns must never overlap (`devlock` bench lock) |

What runs (details and sources: [`engines.md`](engines.md) §11):
- **vLLM**: supported for cc ≥ 7.5, `TRITON_ATTN` backend, `--dtype half`, AWQ/GPTQ yes.
- **llama.cpp**: fully supported (CUDA MMA FlashAttention on Turing, GGUF quantisations); also the
  CPU engine.
- **SGLang**: no official Turing status; `--attention-backend triton` may work. Second choice.
- TensorRT-LLM, Dynamo multi-node, disaggregated prefill/decode: out of reach (one GPU, no NVLink).

Models (fp16 KV, 90% of VRAM):

| model | weights | KV room | regime | use |
|---|---|---|---|---|
| Qwen2.5-0.5B-Instruct | 1 GB | ~650k tokens | GPU step ~1–2 ms: **CPU-bound** | axis A primary (CPU delays are a large fraction of a step) |
| Llama-3.2-3B-Instruct fp16 | 6.4 GB | ~20k tokens | GPU step ~10 ms; KV pressure at 20 × 1k | axis A secondary; axis B (preemption, priority) |
| Qwen2.5-7B-Instruct-AWQ | 5.6 GB | ~50k tokens | GPU-bound decode | "real model" check |
| Llama-3.2-3B Q4_K_M (llama.cpp CPU) | 2 GB | — | CPU compute, gang of spin-barrier threads | axis A on CPU, no GPU |

GPU experiments are **feasible** but limited to single-GPU, single-instance, small/medium models.

---

## 2. Answers to the ten INF-00 questions

### Q1 — Which Aegis components can we reuse?

| Aegis component (where) | what it gives | reuse for inference | gap |
|---|---|---|---|
| Classifier + `--trace` (ADR 0009, `taskwin/v2` JSONL) | per task per window: class, CPU, bursts, run-queue wait histogram, wakeup latency, migrations, voluntary/involuntary switches | per-thread view of the engine loop, IO, tokenizer, compute threads | windows (100 ms), not events; no request id |
| Observer `aegis-sched observe` (Phase 02, tp_btf) | the same windows **under any scheduler** (EEVDF included), loads no scheduler | EEVDF baseline with identical metrics | same |
| `--groups` (SERVER-01) | per-cgroup CPU time (±0.06% of `cpu.stat`), +87–90 ns per wakeup | engine vs co-runner CPU split, multi-tenant serving | — |
| Wake graph / `--wake-group` (Phase 13), fan-out score (GAMING-04) | who wakes whom, decaying, in BPF | engine loop ↔ IO threads ↔ tokenizer graph | not validated on Python/ZMQ |
| `--cp-shadow` (SERVER-04) | online waits-for prediction (82–88% precision under contention) and the holder's wait | H2 critical path: is the engine loop the holder others wait for? | H-4b refuted on the RPC chain (holder waits 4 µs): may repeat |
| Roles `--roles` (Phase 16) | user-space rules (comm/pid/cgroup) → latency or bg class, overriding the classifier | **the explicit-role baseline for H3** (`fg pid=<EngineCore>`) with no new code | vLLM threads are unnamed: rules by TID/process title |
| Policy mechanisms: LAT/BATCH queues, wakeup preemption, `--preempt-mixed` (ADR 0030), `--batch-lag-preempt` (GAMING-03/04), `--wake-llc-mode`, `--server` (SERVER-06) | the levers an inference policy would combine | INF-04 ablations reuse them before anything new | — |
| `synth-load` (rpc, chain, tenants; open loop at a fixed fraction of capacity) | controlled offered load, queues measured, not only throughput | the co-runner and the "service beside inference" scenario | not an inference workload |
| `gameshim.c` (LD_PRELOAD, `CLOCK_MONOTONIC` stamps from inside the app) | application timestamps on the kernel's clock | **the correlation method**: request-level stamps on the same clock as BPF `ktime_get_ns()` | Python side: `time.monotonic_ns()` is the same clock |
| Staged ladder (`quick.sh`, Gate A, devlock, ABA rotation, EEVDF cache) | 15-min screening, paired rounds, early stop | the INF-03/04 ladder | add an inference row (Q11) |
| Independent measurement (`omn`, Phase 10) | sched/PMU counters outside Aegis | cross-check of Aegis's own numbers | separate runs only |
| `server02.sh --rqwait` (bpftrace) | event-level run-queue wait per thread | fine timeline of the engine loop | needs sudo each time (authorised only for SERVER-02 / H-B1 today) |
| Prediction/ML history: Phase 05 burst predictor, Phase 14 autotune, Phase 15 learned policy, EXP-00 (ADR 0011, 0021) | all negative: rules beat models at equal information | **no ML component in INF-04** unless a rule baseline is beaten on held-out traces | — |

Not reusable as is: nothing in Aegis knows a request, a token, a GPU kernel or the KV cache.

### Q2 — Which AI workloads are relevant to Aegis?

Relevant = the host CPU is on the critical path and Aegis's decisions can change it:
1. **Single-GPU serving with a small/medium model under CPU co-location** (vLLM + 0.5B/3B, with
   a kernel build, CPU hogs or a service beside it). The CPU-bound regime: a GPU decode step is
   1–10 ms, so a run-queue delay of one 20 ms BATCH slice is 2–20 decode steps. Closest published
   analogue: CoTail (SCHED_FIFO on the one EngineCore thread: TPOT +362% → +2.3%).
2. **CPU inference (llama.cpp)**: N compute threads, a spin barrier after every graph node;
   preempting one thread stalls the others. A gang-scheduling problem, the purest CPU case.
3. **Inference beside interactive work** (desktop + local model, game + local model): the
   scenario Aegis already wins (G6, Q8), now with an inference tenant.
4. Not relevant to Aegis: large GPU-bound batches (the CPU is idle while the GPU runs),
   multi-GPU TP/NCCL (not our hardware), anything where the engine has dedicated cores.

### Q3 — How to observe the inference phases precisely?

Three layers on **one clock** (`CLOCK_MONOTONIC` = BPF `ktime_get_ns()`):
1. **Engine (application)**: vLLM's per-request state stats (arrival, queued, scheduled, first
   token, last token), per-step scheduler output (batch size, prefill/decode token counts,
   preemptions), Prometheus `/metrics` (KV usage, queue lengths), optional OpenTelemetry spans;
   llama.cpp `/metrics` and slot timings. Client side: `vllm bench serve` per-request
   TTFT/ITL/E2E. All of these are wall/monotonic stamps; we read or convert them to monotonic.
2. **Kernel**: Aegis `--trace` / `observe` windows per TID (run-queue wait, bursts, migrations),
   and, for timelines, event-level run-queue wait (bpftrace, needs authorisation).
3. **GPU**: Nsight Systems (kernel and memcpy timeline, CUDA API on the host thread, OS runtime)
   for short captures; CUPTI-free alternatives: `nvidia-smi dmon` (1 s, coarse), eBPF uprobes on
   `libcuda` (`cuLaunchKernel`, `cuStreamSynchronize`, `cuEventSynchronize`) to stamp launches and
   waits on the same clock. **Every probe gets its overhead measured** (same workload, probe on vs
   off, 3 rounds) before use.

Thread identity: vLLM threads are unnamed (all show the process comm); map TIDs once per run
from `py-spy dump` or `/proc/PID/task/*/stat` + `threading.get_native_id()` logged at start.
Reconstructing the pipeline Request → Tokenize → Queue → Prefill → Decode → Response needs
layer 1 for the boundaries and layer 2 for the CPU cause inside each boundary.

### Q4 — Which events need application instrumentation?

Not derivable from CPU traces: request id, arrival/finish, input/output token counts, queue
time inside the engine, prefill duration, per-token decode times, batch composition per step,
preemptions/recomputes, KV blocks used/evicted, prefix-cache hits, GPU step time vs CPU step
time. Plan: use what the engines expose first (vLLM request stats + step logs + metrics,
llama.cpp slot timings), add a thin per-step log hook (timestamp at step start, launch done,
sync done, outputs sent) in a patched copy only if the exposed data cannot split CPU from GPU
time. The step-level split (CPU-prepare / GPU-run / CPU-postprocess) is the key derived quantity.

### Q5 — Which bottlenecks can really depend on the CPU scheduler?

Ranked by plausibility (evidence in [`engines.md`](engines.md) §9, §12):
1. **Run-queue delay of the engine loop thread** (vLLM EngineCore main thread, SGLang
   scheduler, llama-server main loop) → every running request's TPOT/ITL. Aegis-specific risk:
   the loop is busy (and may spin in `cudaStreamSynchronize`, CUDA's default "spin when
   cores ≥ contexts"), so **Aegis would classify it `cpu_bound` and time-slice it in 20 ms
   BATCH slices against co-runners** — the GAMING-01 failure mode (game main thread) again.
2. **Async/overlap collapse**: vLLM async scheduling and SGLang's overlap prepare step N+1 during
   step N; if the CPU part is delayed past the GPU step, the pipeline becomes serial.
3. **Front end / tokenizer delay** → TTFT (tokenisation up to ~80% of TTFT for long prompts in
   arXiv 2603.22774); the HF tokenizer pool is also a *source* of oversubscription.
4. **llama.cpp CPU gang straggling**: one preempted compute thread holds a barrier; cost ≈ the
   longest preemption per graph node.
5. **Placement**: CCX migrations of the Python loop (L3 refill), SMT sibling sharing, IRQ CPU.
Not scheduler problems (must not be attributed to it): GPU-bound steps, KV exhaustion and
preemption policy, Python GC pauses, PCIe transfers, kernel launch cost itself.

### Q6 — What can we test with the current hardware?

Everything in axis A on one GPU and on CPU; axis B on one GPU and in simulation:
- vLLM (0.5B, 3B, 7B-AWQ) and llama.cpp (GPU and CPU) under EEVDF, EEVDF + pinning/cpusets
  (baseline B), Aegis default, Aegis + roles, Aegis + new rules; co-runners: kernel build,
  2N hogs, hackbench, `synth-load` services, the game.
- Request-scheduling policies through vLLM's pluggable `scheduler_cls` (priority, SLO-aware
  admission, chunked-prefill budget, victim choice) on the real GPU at modest concurrency.
- Trace-driven simulation (Vidur, or a small own simulator fed by measured step costs).

### Q7 — Which experiments need a GPU (and which need more than ours)?

- Need our GPU: any TTFT/TPOT claim about GPU engines (H1, H2, H4 on GPU), GPU idle-gap
  attribution (H4), KV-pressure and preemption experiments (H5), CPU/GPU joint signals (H6).
- Need more than ours (simulation only, no claim of validation): disaggregated prefill/decode,
  multi-instance KV-aware routing (Dynamo, SGLang router), multi-GPU TP/NCCL effects, FP8/bf16,
  FlashAttention-2/3, models > 8B.
- CPU-only benchmarks never validate a GPU optimisation (brief §9); llama.cpp CPU results are
  reported as CPU-inference results only.

### Q8 — Which hypothesis looks most promising?

**H1 + H3, specialised: "the engine loop thread is misclassified."** Under CPU contention,
EEVDF gives a busy thread fair share with short slices; Aegis's classifier puts a busy loop in
`cpu_bound` with 20 ms BATCH slices, and the decode step (1–10 ms) waits behind co-runner
slices. Predictions, each refutable in INF-03:
- P1: with 2N hogs, Aegis default has **worse ITL p99 than EEVDF** for vLLM + 0.5B (≥ 1 BATCH
  slice per tail event), while TTFT p50 is close.
- P2: the explicit role (`--roles`, `fg` on the EngineCore TID, existing Phase 16 code) recovers
  most of the gap — the CoTail result, inside `sched_ext` instead of SCHED_FIFO.
- P3: if P2 holds, an automatic signature (fan-out to the process's own threads, short GPU-wait
  sleeps or the CUDA spin pattern, periodic wakeups at the step rate) detects the loop without
  a role file, at ≥ 90% precision on held-out runs.
This reuses today's GAMING-04 lesson: a critical-path thread that looks CPU-bound needs to be
served promptly, and the side effects of preemption (victim placement) decide whether it helps
(G4: 21.5 s → 17.0 s once the lag-preemption victim returned to the vtime order).
For axis B, the most credible lead on our hardware is **SLO-aware admission/priority with a
decode-protecting prefill budget** under KV pressure (Llama-3.2-3B), compared against vLLM FCFS
and its `priority` policy, first in simulation, then through `scheduler_cls`.

### Q9 — Risks and limits

- **Partial mode**: every engine thread must be in SCHED_EXT (`aegis-sched run` / `chrt -e 0`);
  CUDA driver threads are inherited, but a thread that sets its own policy escapes (llama.cpp
  `--prio ≥ 1` = SCHED_FIFO: forbidden in our runs).
- **Noise**: GPU clocks/thermals, Python GC, JIT compile at start (warm-up and discard), HTTP
  client on the same host (pin the load generator or account for it). Measure noise first
  (INF-01), decide thresholds from it.
- **Attribution**: GPU idle gaps have many causes (sampling, launch, sync, KV, Python); attribute
  to the CPU scheduler only with run-queue wait on the loop TID inside the gap.
- **Generalisation**: one GPU, small models, one CPU topology. A 0.5B model exaggerates the CPU
  share. Every result states its regime.
- **Engine churn**: vLLM changes fast (async default, scheduler interfaces); pin versions.
- **Shared resources**: the GPU also renders the desktop and the game tests; disk is 82% full.
- **Privilege**: installing a Python venv and downloading models is not a system change, but
  GPU profilers may want `perf_event_paranoid` changes (a sysctl: ask first).
- **Scope creep**: no new scheduler before INF-03 shows a measured gap (brief §12).

### Q10 — Inside Aegis or a separate project?

- **Axis A stays in Aegis.** The levers are Aegis's (classes, roles, preemption, placement); an
  inference-friendly behaviour is a profile or a rule like `--server`, measured with the same
  ladder, and must not regress desktop/game/server rows.
- **Axis B is a separate project** (`aegis-infer`, its own repository or worktree): Python,
  engine plugins (`scheduler_cls`), a simulator. It shares only the **inference lab** (workload
  generator, metrics, correlation tools), which lives in Aegis under `benchmarks/inference/`
  so that axis A can use it.
- Joint CPU/GPU scheduling (H6) is decided after INF-03 and INF-05, in shadow mode first.

---

## 3. Measurable hypotheses (refutation written before any run)

| id | hypothesis | metric | refuted if |
|---|---|---|---|
| H1 | under CPU contention the CPU delays the GPU: EEVDF vs Aegis changes TPOT/ITL | ITL p99, TPOT p50/p99, GPU busy fraction | neither TPOT nor ITL p99 differs beyond noise between EEVDF, Aegis and "no contention" |
| H1-A | Aegis default is worse than EEVDF on ITL p99 under 2N hogs (misclassified loop) | ITL p99, loop TID run-queue wait | Aegis ITL p99 ≤ EEVDF in all rounds |
| H2 | a temporary priority for the thread on the request's critical path improves TPOT/TTFT | TPOT, TTFT, goodput | role/critical-path boost brings < noise, or another row regresses > 10% |
| H3 | the existing classes do not identify the loop; an explicit role does | class of loop TID over time; P2 | the loop is already `interactive`/`mixed` and served within 100 µs p99 |
| H4 | part of the GPU idle gaps comes from CPU delays | idle gaps with loop run-queue wait inside | < 10% of idle time overlaps loop run-queue wait |
| H5 | a request policy beats FCFS/priority on goodput at fixed SLO | DistServe goodput, starvation (max wait) | < noise in simulation, or the real-GPU check contradicts the simulation |
| H6 | combined CPU/GPU/KV signals improve decisions | — | exploratory; shadow mode only, after H1–H5 |

---

## 4. Experimental protocol

- Configurations (brief §8): **A** EEVDF; **B** EEVDF + affinity/cpuset (engine on one CCX,
  co-runners elsewhere, best manual tuning); **C** Aegis default; **D** Aegis + inference rule
  (roles first, then automatic); **E** request-scheduler change on EEVDF only (never with D in
  the same initial experiment).
- Workloads: single request; N concurrent; short/long prompts × short/long outputs; mixed
  prefill/decode; Poisson and bursty (gamma, BurstGPT trace) arrivals at **controlled offered
  rates** (fractions of measured capacity: 30%, 60%, 80%, 95%), queues measured; with and
  without co-runners (kernel build, 2N hogs, `synth-load` service, the game).
- Repetitions and noise: INF-01 measures run-to-run noise per metric (≥ 5 runs EEVDF, no
  co-runner); the decision threshold is max(10%, 2 × noise). Paired, rotated rounds (ABA), as in
  `quick.sh`; warm-up discarded; versions, seeds, model hashes, configs and raw logs kept.
- Ladder: reproducer (1 config pair, 2 min) → screening (`quick.sh`-style, 3 rounds) →
  confirmation → full campaign once per bundle; early stop on a clear regression.
- Every Aegis candidate also passes Gate A and the desktop/game/server quick screen.

---

## 5. Roadmap with GO / NO-GO

| phase | content | deliverables | GO if | NO-GO / stop if |
|---|---|---|---|---|
| **INF-00** | this audit | this note, `engines.md`, ADR 0031 | the user validates | — |
| **INF-01** lab | pinned venv (vLLM, llama.cpp CUDA+CPU builds with `GGML_OPENMP=OFF`), models, `benchmarks/inference/` load generator wrapper (vLLM bench serve + own open-loop client), metrics (TTFT, TPOT, ITL, E2E, goodput named), noise study under EEVDF, no Aegis change | `inf01.sh`, schema `aegis.inference/v1`, `docs/inference/inf-01.md` | noise ≤ 5% on TPOT p50 and ≤ 15% on ITL p99; metrics match `vllm bench serve` | the engine cannot run reliably on sm_75 (then llama.cpp only) |
| **INF-02** tracing | TID map, Aegis `--trace`/`observe` + engine stamps on one clock; step split CPU/GPU; uprobe or nsys GPU timeline; overhead of each probe | correlation tool, overhead table | clock skew < 50 µs; probe overhead < 2% on TPOT | overhead > 5% or inconsistent timelines |
| **INF-03** baseline | A, B, C on the workload matrix (0.5B, 3B; with/without co-runners) | `inf-03.md` with where Aegis helps / is neutral / hurts | a gap > threshold exists on a relevant metric (H1) | no gap: axis A closes with a negative result (allowed) |
| **INF-04** policy | D: roles first (no code), then one rule at a time (loop detection, slice, preemption, placement), ablations; Gate A; desktop/game/server screen | `inf-04.md`, opt-in flag or profile | TTFT/TPOT/goodput better than C beyond threshold, cost measured, other rows within noise | gain only on CPU-side metrics (run-queue wait) without TTFT/TPOT gain |
| **INF-05** request scheduling (parallel track, `aegis-infer`) | survey → simulator calibrated on measured step costs → candidate policy → vLLM `scheduler_cls` on the real GPU | simulator, policy, comparison vs FCFS/priority | simulated goodput gain > 10% and the real-GPU check agrees in sign | simulation and real runs disagree, or gain < noise |
| **INF-06** joint | shadow mode: the CPU policy reads engine state (queue length, step phase) and logs what it would do | shadow logs, agreement rates | shadow decisions would change ≥ 10% of decisions and predict a gain | no decision difference |
| **INF-07** validation | full campaigns, repetitions, positive and negative results | verdict: integrate into Aegis, keep separate, or stop | — | — |

INF-05 can run in parallel with INF-01–04: its simulator work is CPU-light and goes through
`devlock` (never during a measurement campaign); its real-GPU runs are campaigns like any other
and are serialised with axis A.

## 6. Development rules specific to this programme

Aegis stays stable (no default change without the promotion rule); inference work on branch
`inf/*` or a worktree; no kernel change; no ML without a statistical/rule baseline and separate
training/evaluation traces; CPU, GPU and application metrics reported separately; raw data and
configurations versioned; negative results documented; privileged steps only within the
existing authorisations (loading Aegis partial, Gate A); anything else (sysctl for profilers,
sudo bpftrace outside SERVER-02/H-B1) asked first.

## 7. What validation of INF-00 requires from the user

1. Accept the split: axis A in Aegis, axis B in a separate `aegis-infer` repository sharing
   `benchmarks/inference/`.
2. Allow INF-01 to create a user-level Python venv (uv, Python 3.12) and download ~15 GB of
   models into `~/.cache` (no system package, no sysctl).
3. Say whether GPU profiling (Nsight Systems; possibly `perf_event_paranoid`) is acceptable
   later, or whether we stay with uprobes and engine stamps.
