# What Aegis's 42 phases predict for request scheduling

> 2026-11-20. Read-only review of the Aegis repository (ADRs 0009-0033, phases 07-27,
> GAMING-03, SERVER-00..06, INF-03). The first INF-05 policies came from the inference
> literature only; this note maps Aegis's CPU-scheduler results onto the engine and states
> what each predicts, then which transfers were implemented (`sim/policies.py`:
> `stepcap`, `loadcap`, `priority-burst`). Paths below are relative to the Aegis repo.

## Correspondence

| CPU scheduler (Aegis) | LLM engine (one step = one batch) |
|---|---|
| task, wakeup | request, arrival |
| `interactive` / LAT class | short chat request; a decoding request (one token per step) |
| `cpu_bound` / BATCH | long-prompt prefill (one chunk can occupy a whole step) |
| slice length | prefill chunk size (`long_prefill_token_threshold`) = how long a step runs |
| wakeup preemption | none: a step cannot be interrupted; the chunk cap is the only bound |
| run-queue wait | queue wait before admission; TTFT |
| class `unknown` (first 300 ms) | a new request: its output length is unknown |
| watchdog stall / starvation | a low-priority request never admitted, or preempted again and again |

## Lessons and predictions

| Aegis concept | what Aegis found (numbers, reference) | engine analog | prediction |
|---|---|---|---|
| **Slice bounds latency only without preemption** | Under saturation `scx_simple` had no wakeup preemption: a woken task waited up to a slice, median ~100x EEVDF (ADR 0010, context 1). Once wakeup preemption (A), the LAT timer and the queue-head clamp existed, per-class slices were **useless**: ablation "no effect" (phase-07, ADR 0012) and removed from P10 (ADR 0013); `--no-class-slices` ≈ default on the server screen (server-03 B6). | A step is never preempted, so the engine is in `scx_simple`'s situation: a chat arriving during a 2048-token chunk waits for it (~640 ms on the 3B trace). | The chunk cap is the latency lever *here* (unlike in Aegis). It should be sized from a latency target, not a fixed token count. In simulation `thr256` gains +18-27% on 3B with the v1 provisional fit but only +3-5% with the v2 candidate fit (inf-05-sim.md). |
| **Latency bound independent of the platform** | LAT timer: the wait no longer depends on `CONFIG_HZ` (phase-10, ADR 0013): interactive p99 266 µs on every topology. | Fixed `thr256` is a token count; its time cost depends on the model (0.5B: 2048 tokens ≈ 45 ms; 3B: ≈ 640 ms). | A cap expressed as **step time** (from the calibrated cost model) adapts to the model by itself: no cap on 0.5B, tight on 3B. → `stepcap`: equal to the best stock config on 0.5B, -1 to -7% of it on 3B; never > 10% better (NO-GO). |
| **Bounded advantage** | Queue head for light tasks, unbounded, starved hackbench until watchdog ejection; bounded at 3% CPU share it gave P10 (phase-10, ADR 0013). Preempt-mixed bounded by the task's own CPU share ≤ 50% (ADR 0030): G6 stutters 58.9% → 0.32%, R1-R9 within noise. | Priority/EDF give the chat class absolute precedence; a cap can starve a long prefill if it is too small. | Every advantage needs a floor for the other side: `stepcap` never goes below a 64-token chunk; batch admissions need an anti-starvation rule. |
| **Anti-starvation by alternation** | `LAT_BURST = 4`: after 4 LAT picks while BATCH waits, serve BATCH (ADR 0010 B). Victim drain gated at 100 ms (ADR 0016): stricter gates cost hackbench 4-10x. | vLLM `priority` has no aging; first study: batch max queue wait up to ~130 s under EDF, ~57 s under `priority` past the knee. | A LAT_BURST-style rule bounds batch wait at a small chat cost. → `priority-burst`. |
| **Load-dependent rules beat fixed ones, but only when gated tightly** | `--pack` acts only while fewer than N CPUs are busy, so nothing changes under saturation (ADR 0025; the larger set, pack 12, was rejected: x264 +6%); `--wake-llc` sync-only mode 1 beat the load-check mode 2, which lost half the gain (ADR 0024); victim drain: 10 ms gate +18% probe p99, 100 ms gate neutral (ADR 0016). | `thr256` helps 3B, costs 0.5B (~8% capacity), hurts under KV pressure past the knee. | Gate the cap on the condition that makes it useful (someone to protect, KV not full). → `loadcap` (decoders ≥ 2, KV < 80%) and the KV relax in `stepcap`. |
| **Online autotuning finds a flat optimum** | Phase 14 (hill, bandit, ctx controllers): "no policy beats the best fixed configuration; the space is flat around P10". | Tuning `thr` online per workload. | Prefer a rule derived from a model (cost model + SLO) over a tuner; expect small gains around the best fixed setting. |
| **Prediction / ML: negative** | Burst predictor used on the hot path: no gain, bursts x2, removed (ADR 0011, 0014). No ML engine: class changes too rare, perfect labels speed up nothing (ADR 0021). | Output-length prediction for SJF. | SJF on predicted output length brings nothing over class order. Confirmed: `sjf-aging` ≤ `priority` in every regime (inf-05-sim.md). |
| **LAS fails when the attained service is zero for everyone** | LAS in LAT: hackbench probe p99 **+716%**: all wakeups have zero service received, LAS degenerates into FIFO (phase-22). | New requests all have 0 tokens generated; "least attained service" cannot separate them. | Size-based order must use what is known at arrival (prompt length, class), not attained service; FastServe-style MLFQ on attained tokens is not promising for fresh arrivals. Not implemented. |
| **The `unknown` trap** | A new task is `unknown` for 300 ms and queues in LAT; a `make -j48` keeps creating such tasks, so most of the build ran ahead of the trapped vLLM engine thread (inf-03): TPOT 49.6 ms vs 4.68 with `--gpu-fg`. Generic fixes cost other rows (Q10 API p99 +285%). | A request of unknown output length is admitted as "short" by default; a long generation then holds a decode slot and KV for its whole life. | Do not let "unknown = favoured" be the default for long-lived work; use declared bounds (`max_tokens`, class). Our policies only use known quantities (class, prompt length, max_tokens). |
| **CoDel / sojourn signal: rarely triggers** | CoDel on LAT and Shenango-style reallocation: null, the standing-backlog signal almost never fired at the window scale (phase-23, phase-26). | Act on measured TPOT slack instead of a fixed cap. | A slack-driven cap is sound but its gain will be small, and in overload (slack exhausted everywhere) it degenerates into the tightest cap and costs throughput. Confirmed: `stepcap-slack` < `stepcap` on 0.5B overload. |
| **Victim choice matters as much as who preempts** | G4 replay: the lag-preemption victim kept on its CPU with a fresh slice blocked the main thread; returning it to vtime order fixed it, 21.5 → 17.0 s (ADR 0032). | Recompute preemption victim (vLLM: lowest priority, latest arrival). | Under KV pressure the victim rule (and how long a prefill holds KV) dominates; caps that lengthen prefills raise KV holding time. → caps relaxed at KV ≥ 80%. |
| **Isolation by weights hurt latency tenants** | `--cgroup-share`: Q10 API tenant p99 +642%; `--cgroup-weight` +14% (server-05, server-03). | Per-class token shares (VTC-style fairness). | Proportional shares are not a latency tool; keep class priority + bounded starvation rather than weighted fairness. Not implemented. |
| **Simplest version wins** | QoS classes: "no gain over its components" (phase-27); many options removed with "no effect" (ADR 0014). | Combining several rules. | Keep one rule per mechanism; promote only what beats the best stock configuration. |

## Transfers implemented (simulation)

- `stepcap` (`sim/policies.py: StepCap`, vLLM: `vllm_plugin/stepcap.py`): vLLM `priority`
  order plus a per-step chunk cap so that the predicted step time stays within
  `alpha` × the tightest TTFT SLO (alpha = 0.25 → 75 ms for the 300 ms chat SLO), dropped
  when KV usage ≥ 80%, floored at 64 tokens. `stepcap15`: alpha = 0.15 (sensitivity);
  `stepcap-slack`: also capped by the decoders' TPOT slack (CoDel-like ablation).
- `loadcap`: `priority` + `thr256` only while ≥ 2 requests decode and KV < 80%.
- `priority-burst`: `priority` + LAT_BURST = 4 anti-starvation for the batch class.

Results and verdict: `docs/inf-05-sim.md`, section "Aegis-lessons transfers".
