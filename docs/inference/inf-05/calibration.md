# Calibrating the cost model on the real GPU

> Status: **first real trace taken (Qwen2.5-3B, 2026-11-20), no calibration accepted yet.**
> The shipped files `calibration/placeholder-*.json` are hand-picked, not measured.

## First real trace: diagnosis (results/cal-3b, 14,279 steps)

The first fit (one joint linear model) was refused: decode-only p90 error 0.51, a negative
cost per decode sequence. What the trace shows:

- **The step time is real, not idle or overlap.** Each record spans schedule() end to
  update_from_output() start in synchronous mode; the gap between one step's output and the
  next schedule() is 0.15 ms p50 (0.9 ms p99). Idle periods (up to 15 s at low load) fall
  outside the measured interval. Client-side TTFT at low load agrees: ~587 ms for 1000-2000
  token prompts and ~1114 ms for 2000-3100 tokens (`lowload.json`).
- **Prefill really is slow on this setup (~0.31 ms/token at 2048):** single-request prefills
  of 128/512/1024/2048 tokens take 23/92/218/~640 ms. That is ~20 TFLOP/s for a 3B fp16 model
  (2 x 3.1e9 x 2048 FLOP in 0.64 s), plausible for Turing with fp32 accumulation and the
  TRITON_ATTN backend. The "636 ms mixed steps" are steps that contain a 1100-2100-token
  prefill chunk; they are not a measurement artefact.
- **Prefill cost depends on the context the chunk attends to.** The same 2048-token chunk
  costs ~640 ms at context 0 and ~1450 ms as the second chunk of a 3968-token prompt; 267 and
  534-token chunks at context 2048 cost 161 and 326 ms. Linear model: 0.10 ms/token +
  0.00022 ms per (token x context) unit, with the attention work n x (before + n/2).
- **Decode is well described by batch and context:** 13.0 ms + 0.14 ms/sequence + 0.48 ms per
  1000 context tokens (correlation 0.96 between context and step time at batch 4). CUDA-graph
  buckets (1, 2, 4, 8, 16, 24, 32, ...) do not show as a staircase; the odd batch sizes 3/5/6/7
  have p90 errors of 13-18% but are few and occur at high context.
- **Why the joint fit failed:** the 1,228 prefill-containing steps (up to 1.4 s) dominate the
  squared error of 12,851 decode steps (13-35 ms), so the shared coefficients were bent to
  fit prefill. Separating the two (two-stage fit) gives decode-only p90 0.091.
- **Two effects to control, not to fit:** (1) compute-bound prefill steps drift over the run
  (median signed error -6% in the first third, +10% in the last), while decode does not
  (batch-1 decode stays at 12.5-12.9 ms): likely clock/power/thermal behaviour under
  sustained compute; (2) a step starting after > 0.5 s of idle GPU is ~16% slower (clock
  ramp-up), seen in the low-load run.

Refit of the existing trace with the two-stage model (`fit2-report.json`): decode-only
p90 0.091 (passes), prefill-only p90 0.160 on 49 single-request steps (fails 0.15), mixed
steps not checkable: the v1 trace has no per-request breakdown, so 1,151 mixed steps
cannot be validated. No calibration was written. `provisional-rejected-fit.json` holds
these coefficients for an *indicative* study only (labelled placeholder).

What the rerun adds (the calibrate script is updated): tracer v2 records `prefill_reqs`,
`prefill_attn`, `kv_decode` and `idle_ms` per step (same feature function as the
simulator), so mixed steps become checkable; the grid runs twice, forward then reversed, to
separate drift from cell; three long-prompt cells (1x3968, 1x3072, 4x3968) for the
context term; a 1.5 req/s `mixed` open-loop run as realistic mixed steps; GPU telemetry
(`nvidia-smi` clocks, temperature, power, throttle reasons every 500 ms) in `gpu.csv`.

## What the simulator needs

One number per engine step, as a function of what the step contains:

    step_ms = base + b * decode_seqs + c * kv_decode
            + [if any prefill] prefill_base + a * prefill_tokens + d * prefill_attn

- `prefill_tokens`: tokens computed for requests still in prefill (chunks, recompute);
- `prefill_attn`: sum over prefill requests of n x (before + n/2) (attention work);
- `decode_seqs`: requests decoding one token; `kv_decode`: their context lengths;
- plus the KV capacity (tokens, block size) and a front-end latency added to TTFT
  (HTTP, tokenization, detokenization: not part of a step).

The form is an assumption checked by the fit: two-stage least squares (decode-only steps
first, then the prefill terms on the remainder), relative errors per regime, and no
calibration written unless every regime (decode-only, prefill-only, mixed) has at least 30
checkable steps and a p90 relative error <= 15%. Steps after > 0.5 s of GPU idle are
excluded and reported separately. If the guard refuses, the next step is a better
measurement or a table model, not a looser guard.

## Second real trace (cal-3b-v2): diagnosis

`results/cal-3b-v2` (tracer v2, 26,440 steps, GPU telemetry). The v2 fit was refused:
decode-only p90 0.113 and mixed 0.104 pass, prefill-only 0.647 fails (n = 176).

- **Prefill-only and mixed steps need separate prefill coefficients.** With one shared
  set, the 2,368 mixed steps set the prefill terms and prefill-only steps were
  overpredicted by ~20%. Fitted separately (refit in `results/cal-3b-v2-refit/`):
  - mixed: decode part + 10.9 ms + 0.197 ms/token + 0.000205 ms per attention unit;
  - prefill-only: base 13.6 - 12.6 ms + 0.211 ms/token + 0.000184 per unit, i.e. a step with
    no decodes is ~24 ms cheaper than base + the mixed terms (plausibly the decode-path
    and graph overheads that a pure prefill batch does not pay).
- **One-token prefill chunks are decodes in cost** (14 steps, ~15 ms each, predicted
  2.5 ms as prefill): `classify` now counts any one-token chunk as a decode.
- **Steps after a pause run faster.** At closed-loop cell boundaries (~100-165 ms idle)
  the first step is 15-25% faster than the same work back-to-back (75 of 170
  prefill-only steps). Telemetry: HW slowdown + HW thermal slowdown are active in 43-61%
  of busy samples throughout (power 221-237 W, 77-78 °C, sampled SM clock steady at
  1873-1890 MHz); a pause lets the throttle release. These steps are now excluded
  (`--max-idle-ms 50`, counted in the report): under load there are no such pauses.
- **Remaining failure: a slow drift of compute-bound steps.** After the fixes:
  decode-only p90 0.113, mixed 0.110, **prefill-only 0.165** (n = 95; p50 0.066). The
  prefill-only errors run from -10% (first third of the run) to +6% (last third); the same
  1-request 512-token prefill takes 103-112 ms early and 122-156 ms late. The sampled SM
  clock does not show it; temperature correlates with the residual (r = 0.37-0.45). Not
  explained by the trace; the per-step guard stays refused (no calibration written).
- **End-to-end check** of the refit against the measured `mixed-r1.5` run (same 150
  requests, FCFS): the model under-predicts the real step stream by ~7% (101.7 vs 109.3 s
  of step time), so at 1.5 req/s (above capacity) the simulation is optimistic:
  attainment 0.76 vs 0.69 measured, TPOT p50 32 vs 42 ms, TTFT p50 214 vs 245 ms, TTFT p99
  3724 vs 3699 ms.
- **Calibrate script changes for the rerun:** a ~7 min heat-soak warm-up (closed loop
  16 x 1024) dropped by the fit (`--skip-until-from warmup.json`, the client now records
  CLOCK_MONOTONIC start/end); a drift probe (one 1000-token prefill, 4 requests) every
  6 cells, reported by the fit (`probe_drift_ms`). If the probe still drifts after the
  warm-up, the remaining lever is the GPU's thermal state (fan curve, power limit), a
  system setting that needs the user's consent.

The rejected refit is kept as `results/cal-3b-v2-refit/candidate-rejected.json` (status
`placeholder-candidate`, so every study output says placeholder).

## How it is measured

`aegis_infer.vllm_plugin.steptrace.StepTraceScheduler` subclasses vLLM 0.34's synchronous
`Scheduler` and only observes: for each non-empty step it records the step's content at the
end of `schedule()` and the time when `update_from_output()` receives that step's output.
With `--no-async-scheduling` one step is schedule -> forward -> update with nothing
overlapped, so `t_out - t_sched` is the step time. The scheduling decisions are the default
scheduler's.

Load: a closed-loop grid from the client (`aegis_infer.loadgen --closed B`), so the decode
batch stays near B while prefills of length P arrive whenever a request is replaced:

| decode batch B | 1, 2, 4, 8, 16, 32, 64 |
|---|---|
| prompt P | 128, 512, 1024, 2048 (one chunk with the 2048 budget), plus 3968 (two chunks) |
| output | 64 tokens; 4 x B requests per cell |

and one low-load open-loop run (`mixed`, 0.5 req/s, 60 requests) to estimate the front-end
latency: measured TTFT p50 minus simulated TTFT p50 on the same request list.

The KV capacity is read from the server log (`GPU KV cache size: N tokens`, `M KV cache
blocks`; block size = N / M). For the KV-pressure regime use `--num-gpu-blocks-override`.

## Commands (main agent, GPU free, no sched_ext scheduler loaded)

```
cd ~/dev/aegis-infer
scripts/real-gpu-check.sh calibrate --model Qwen/Qwen2.5-0.5B-Instruct --out results/cal-0.5b
scripts/real-gpu-check.sh calibrate --model Qwen/Qwen2.5-3B-Instruct  --out results/cal-3b-v2
# repeat once each (new server start) and check the coefficients agree within 5%
cp results/cal-3b/calibration.json calibration/qwen3b.json   # etc.
```

Each calibration run writes `steps.jsonl` (raw trace), `server.log`, the client JSONs,
`gpu.csv`, `fit.txt`, `fit-report.json` and (if accepted) `calibration.json`. Duration: the
first 3B run (one pass) took ~17 min; the two-pass grid plus the extra runs should take
~40 min (estimate).

Then re-run the study with the measured files:

```
.venv/bin/python scripts/study.py --out results/<ts>-study-measured \
    --calib placeholder-qwen0.5b.json=calibration/qwen0.5b.json \
    --calib placeholder-qwen3b.json=calibration/qwen3b.json
```

## Known gaps of the calibration

- Calibrated with synchronous scheduling, while the comparison runs use vLLM's default
  async scheduling (the scheduler's CPU time overlaps the forward pass). The trace records
  `sched_ms` so the size of that difference is visible.
- CUDA-graph batch padding makes step time a staircase in the decode batch size; a linear
  term in `decode_seqs` averages it. The per-regime errors show whether this matters.
- Sampling and detokenization costs are folded into `base` and the front-end offset.
