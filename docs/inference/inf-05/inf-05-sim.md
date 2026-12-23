# INF-05 — first simulation study (placeholder calibration)

> 2026-11-20. Status: **simulation only, PLACEHOLDER calibration: trends only, not
> measurements.** No GPU was used. The step costs in `calibration/placeholder-*.json` are
> hand-picked (see their `note`); only the 0.5B KV capacity (569,344 tokens, 64-token
> blocks) comes from a real server log (Aegis INF-03). Every number below may change once
> the cost model is calibrated (`docs/calibration.md`).

## Setup
- Simulator: `aegis_infer/sim` (vLLM 0.34 V1 step structure: running first, 2048-token
  budget, chunked prefill, `max_num_seqs=256`, KV blocks with full-input reservation,
  recompute preemption, waiting admission only on steps without preemption).
- Workloads (`aegis_infer/workloads.py`, SLOs fixed before the runs):
  - `bench`: Poisson, 512/128 tokens fixed, one class (TTFT 250 ms, TPOT 25 ms).
  - `mixed`: 70% chat (256/128 +-50%, priority 0, TTFT 300 ms, TPOT 50 ms), 30% batch
    (2048/256 +-50%, priority 1, TTFT 5 s, TPOT 100 ms).
- Policies: `fcfs`, `priority` (vLLM's two), `edf` (TTFT deadline, late demotion),
  `edf-nodemote` (ablation), `sjf-aging` (predicted length, lognormal sigma 0.5, aging
  2000 tokens/s); `+thr256` = `long_prefill_token_threshold=256` (a stock vLLM flag).
- 5 seeds x 600 requests per point; capacity = largest offered rate with seed-mean SLO
  attainment (both TTFT and TPOT met, DistServe goodput) >= 90%, interpolated.
- Command: `scripts/study.py --out results/20261120-study-placeholder --seeds 5 --n 600 --jobs 8`
  (through devlock; 25 s wall). Raw runs: `results/20261120-study-placeholder/results.json`;
  seed means: `curves.csv`; all tables: `tables.md`.

Sanity check (not a validation, the placeholder was tuned to it): the `bench` workload at
10 req/s on the 0.5B placeholder gives TTFT p50 36.9 ms and TPOT p50 4.77 ms (INF-01 measured
35.6 and 4.64 ms).

## Capacity at 90% attainment (req/s; in brackets vs fcfs)

| policy | bench-0.5b | mixed-0.5b | mixed-3b (60k KV) | mixed-3b-kv20k |
|---|---|---|---|---|
| fcfs | 41.9 | 32.1 | 2.61 | 2.08 |
| fcfs+thr256 | — | 32.4 [+1%] | 3.21 [+23%] | 2.06 [-1%] |
| priority | 41.9 [+0%] | 45.1 [+41%] | 2.61 [+0%] | 2.24 [+7%] |
| priority+thr256 | — | 41.5 [+29%] | 3.21 [+23%] | 2.07 [-1%] |
| **edf** | 42.0 [+0%] | 45.5 [+42%] | 2.60 [+0%] | 2.27 [+9%] |
| edf+thr256 | — | 41.6 [+30%] | 3.21 [+23%] | 2.10 [+1%] |
| edf-nodemote | — | 45.0 [+40%] | 2.61 [+0%] | 2.16 [+4%] |
| sjf-aging | 41.9 [+0%] | 34.9 [+9%] | 2.60 [+0%] | 2.06 [-1%] |

## Reading (placeholder, trends only)
1. **The candidate does not beat the best stock configuration by the 10% GO margin.**
   EDF's gain over the best stock vLLM configuration of the same regime is +1% (mixed-0.5b,
   vs `priority`), 0% (mixed-3b, vs `priority+thr256`), +1% (kv20k, vs `priority`). The
   large gains over FCFS (+42% on mixed-0.5b) come from *class awareness*, which vLLM's
   `priority` policy already provides. On this evidence H5, as posed against
   "FCFS/priority", is not supported: the margin is below the threshold.
2. **The best stock configuration depends on the regime.** `long_prefill_token_threshold=256`
   is the main lever when the GPU step is long (3B: +23%), slightly harmful when steps are
   short (0.5B: priority 45.1 -> 41.5), and neutral to harmful under KV pressure (kv20k).
   Choosing the threshold per regime (or adaptively) is a lever as large as the queue order,
   and it needs no code. This is the most useful thing to check on the GPU.
3. **Late demotion matters past the knee, not at the 90% target.** Under KV pressure at 3-4.5 req/s
   (1.4-2.2x capacity), EDF keeps 0.53-0.76 attainment where `edf-nodemote` falls to 0.09-0.43
   and FCFS to 0.07-0.47 (`tables.md`, kv20k). This is overload behaviour (a goodput-under-overload
   argument), not capacity; its price is the batch class: max batch queue wait up to ~130 s
   at 4 req/s under EDF vs ~57 s under `priority`.
4. **Single class, fixed lengths (`bench`): all policies are equal** (41.9-42.0 req/s), as
   expected: with one SLO and equal lengths there is nothing to reorder.
5. **SJF-aging with a noisy predictor does not help** here (at best +9% on mixed-0.5b, below
   `priority`); with prompt length dominating the predicted work it behaves like
   "short prompts first", which the class order already gives.

## What would change the conclusion
- A calibrated cost model: the relative cost of prefill vs decode decides how much
  head-of-line blocking a long prompt causes, hence both the class-order gain and the
  threshold effect.
- Tighter chat TPOT SLOs or burstier arrivals (gamma / BurstGPT): not simulated yet.
- Real effects the simulator omits: async scheduling overlap, CUDA-graph batch padding,
  front-end queuing, CPU contention (axis A, deliberately excluded).

## Next
1. Main agent: calibrate on the GPU (`docs/calibration.md`), re-run this study with the
   measured files (`--calib`), and follow `docs/real-gpu-check.md` only if a candidate beats
   the best stock configuration by > 10% there.
2. If (1) confirms these trends: report H5 as not supported for queue-order policies on one
   GPU, and retarget INF-05 to a regime-aware prefill-chunk policy (threshold from step
   cost and queue state) and to overload behaviour (late demotion / admission), each with
   its own refutation criterion written before the run.

## Acceptance checklist
- [x] simulator with token budget, chunked prefill, KV capacity and recompute preemption
- [x] FCFS, priority and two candidates; ablations (`+thr256`, `edf-nodemote`)
- [x] invariant tests (conservation, budget, KV capacity, FCFS order, determinism) pass
- [x] study with placeholder calibration, raw outputs kept
- [x] vLLM 0.34 `scheduler_cls` prototype tested on CPU against the real scheduler loop
- [ ] calibration on the GPU (not done: main agent)
- [ ] real-GPU comparison (not done: main agent)

## Addendum (2026-11-20): indicative re-run with the first real 3B trace

The first GPU calibration (`results/cal-3b`) was refused by the fit guard; the diagnosis is
in `docs/calibration.md`. Its two-stage coefficients (decode-only p90 error 0.091, passes;
prefill-only 0.160, fails; mixed steps not checkable) are kept in
`results/cal-3b/provisional-rejected-fit.json` (labelled placeholder) and used here **for
direction only**. The real costs are very different from the placeholder: a 2048-token prefill
costs ~640 ms (placeholder ~320 ms), the KV cache holds 32,768 tokens (placeholder 60,000), and
capacity falls to ~1 req/s, so the rate grid was lowered to 0.2-1.6 req/s.
Output: `results/20261120-study-3b-provisional/` (run from a dirty tree, before the commit
that added `--rates`).

| policy | mixed-3b capacity (req/s) | mixed-3b-kv20k |
|---|---|---|
| fcfs | 0.87 | 0.86 |
| priority | 0.87 [+0%] | 0.86 [+0%] |
| fcfs+thr256 | 1.10 [+27%] | 1.03 [+20%] |
| priority+thr256 | 1.10 [+27%] | 1.01 [+18%] |
| edf | 0.87 [+0%] | 0.86 [+1%] |
| edf+thr256 | 1.10 [+27%] | 1.02 [+18%] |
| sjf-aging | 0.87 [+0%] | 0.85 [-1%] |

Same reading as with the placeholder: the prefill-chunk cap is the lever (+18-27%); the
queue order adds nothing at the 90% target (edf+thr256 vs priority+thr256: 0% and +1%).
Under KV pressure past the knee, the cap hurts (kv20k at 1.4 req/s: fcfs 0.75, fcfs+thr256 0.71,
priority+thr256 0.46). **Indicative NO-GO for the real EDF comparison**, to be confirmed
once a calibration passes the guard.

## Aegis-lessons transfers (2026-11-20, provisional calibrations)

Policies derived from Aegis's results (`docs/aegis-lessons.md`): `stepcap` (chunk cap from
a step-time target = 0.25 x tightest TTFT SLO, relaxed at KV >= 80%), `stepcap15` (0.15),
`stepcap-slack` (also bounded by TPOT slack), `loadcap` (thr256 only while >= 2 decode and
KV < 80%), `priority-burst+thr256` (LAT_BURST = 4 anti-starvation). Stock references:
`priority`, `priority+thr256`, `priority+thr256+ada` (vLLM's
`long_prefill_token_threshold_adaptive`), plus `fcfs` and `edf+thr256`. The engine model
now drops the cap when at most one request is running or waiting, as vLLM 0.34 does.
5 seeds (101-105, not the seeds used to pick the parameters) x 600 requests. Capacity at
90% attainment, req/s, [vs best stock configuration of the same column]:

| policy | mixed-0.5b (placeholder) | mixed-3b, cand. | mixed-3b-kv20k, cand. | mixed-3b, v1 prov. | mixed-3b-kv20k, v1 prov. |
|---|---|---|---|---|---|
| fcfs | 31.9 | 0.60 | 0.60 | 0.82 | 0.81 |
| priority | **44.6** | 0.60 | 0.60 | 0.82 | 0.82 |
| priority+thr256 | 42.0 | **0.63** | **0.62** | **1.01** | **0.93** |
| priority+thr256+ada | 42.5 | 0.62 | 0.61 | 0.91 | 0.86 |
| edf+thr256 | 42.2 [-5%] | 0.63 [0%] | 0.62 [0%] | 1.01 [0%] | 0.93 [0%] |
| priority-burst+thr256 | 36.0 [-19%] | 0.63 [0%] | 0.62 [0%] | 1.01 [0%] | 0.93 [0%] |
| loadcap | 41.7 [-7%] | 0.62 [-2%] | 0.61 [-2%] | 0.96 [-5%] | 0.92 [-1%] |
| **stepcap** | 44.6 [0%] | 0.62 [-2%] | 0.62 [-1%] | 0.94 [-7%] | 0.92 [-1%] |
| stepcap15 | 44.1 [-1%] | 0.50 [-20%] | 0.50 [-19%] | 1.01 [0%] | 0.98 [+5%] |
| stepcap-slack | 40.1 [-10%] | 0.61 [-3%] | 0.61 [-2%] | 0.94 [-7%] | 0.92 [-1%] |

"cand." = `results/cal-3b-v2-refit/candidate-rejected.json` (fails the per-step guard on
prefill-only steps, p90 0.165); "v1 prov." = `results/cal-3b/provisional-rejected-fit.json`.
Outputs: `results/20261120-study-lessons-candidate/`, `results/20261120-study-lessons-provisional/`.

Reading:
1. **No transfer beats the best stock configuration by 10% in any regime: NO-GO** for a
   real-GPU comparison of these candidates (criterion: > 10% capacity in one regime, no
   regime worse beyond noise).
2. `stepcap` reaches the goal of being *one* configuration close to the best everywhere:
   equal to `priority` on 0.5B (where `thr256` loses 6%), within 1-2% of `priority+thr256` on
   the candidate 3B fit, -7% on the v1 fit. It removes a per-model choice, not a capacity gap.
3. The step-time target is sensitive to the per-step overheads: with the v2 refit a mixed
   step pays ~11 ms on top of the decode part, so a tight target (`stepcap15`, 45 ms) cuts
   chunks to ~70 tokens and loses 20%; on the v1 fit the same setting was the best. This is
   the Aegis lesson on slices: shorter is not better once per-unit overhead dominates
   (phase-10, ADR 0013).
4. `priority-burst` costs 19% on 0.5B (forcing batch admissions in front of chats) and nothing
   on 3B; `stepcap-slack` loses up to 10% (the CoDel-like signal saturates in overload):
   both are kept as ablations only, as Aegis kept LAS and CoDel.

## Measured calibration (cal-3b-v3) and the measured study, 2026-11-20

`scripts/real-gpu-check.sh calibrate --model Qwen/Qwen2.5-3B-Instruct --out results/cal-3b-v3`
(heat-soak warm-up + drift probes): **accepted**. 26,793 steps; p90 relative error decode-only 0.117,
prefill-only 0.119 (n=128 validatable), mixed 0.096; drift probe flat (313–320 ms over the run, the
heat soak removed the v2 drift). Frontend TTFT check 93.5 measured vs 98.5 ms simulated. (The wrapper
returned rc=1 with no error in its log; `calibration.json` is written with status "measured".)

Study: `scripts/study.py --out results/20261120-study-measured-3b --exps mixed-3b,mixed-3b-kv20k
--seeds 5 --seed-base 100 --n 600 --jobs 8 --policies fcfs,priority,priority+thr256,priority+thr256+ada,
edf+thr256,priority-burst+thr256,loadcap,stepcap,stepcap15,stepcap-slack
--calib placeholder-qwen3b.json=results/cal-3b-v3/calibration.json --rates mixed-3b=0.2..1.6 (step 0.2)
--rates mixed-3b-kv20k=0.2..1.6`.

| policy | mixed-3b capacity (req/s) | kv20k |
|---|---|---|
| fcfs / priority | 0.59 | 0.59 |
| priority+thr256 (best stock before) | 0.59 | 0.59 |
| edf+thr256 | 0.59 | 0.59 |
| loadcap | 0.60 (+2%) | 0.60 (+2%) |
| stepcap | 0.58 (−1%) | 0.59 |
| stepcap15 | 0.47 (−20%) | 0.47 (−20%) |

**Verdict: NO-GO, now on a measured cost model.** Capacity is set by the GPU; policies only move which
class waits (above capacity, thr256 variants starve batch requests: max queue wait 70–200 s at
1.2–1.6 req/s vs 10–35 s for fcfs). The +18–27% of `thr256` seen with the rejected fits disappears
with the measured costs. No `compare` run on the GPU (rule: only if a candidate beats the best stock
configuration by more than 10%).
