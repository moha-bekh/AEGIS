# INF-05 real-GPU check: commands for the main agent

> Status: **not run**. Nothing in this project has touched the GPU. The sub-agent wrote
> and dry-ran these commands only (`tests/test_scripts.py` checks the dry-run output).

## Rules
- EEVDF only: no `sched_ext` scheduler loaded (the script refuses otherwise). Axis B is
  never mixed with an Aegis change.
- Same lab as INF-01/INF-03: vLLM 0.34.0, Qwen2.5 fp16, `--gpu-memory-utilization 0.80`,
  `--max-model-len 4096`, prefix caching off. Run under the Aegis campaign lock like
  `inf03.sh`; the GPU must be otherwise idle (no game test, no other server).
- Staged ladder: calibrate -> re-run the simulation with the measured calibration ->
  reproducer -> screening (3 rotated rounds) -> confirmation only if the screening passes.

## 0. Prerequisites (CPU, once)
```
cd ~/dev/aegis-infer
make test     # through devlock: the plugin must pass against the lab's vLLM 0.34.0
```

## 1. Calibrate (per model) — `docs/calibration.md`
```
scripts/real-gpu-check.sh calibrate --model Qwen/Qwen2.5-3B-Instruct --out results/cal-3b-v2
scripts/real-gpu-check.sh calibrate --model Qwen/Qwen2.5-3B-Instruct --kv-blocks <N> --out results/cal-3b-kv
```
For the KV-pressure regime choose `<N>` = 20000 / block size. The first 3B run logged
`GPU KV cache size: 32,768 tokens` in 512 blocks (64 tokens per block), so `<N>` = 312.
The first calibration attempt was refused by the fit guard; see `docs/calibration.md`
(diagnosis) and rerun with the updated script into `results/cal-3b-v2`.

## 2. Re-run the simulation with the measured calibration
```
.venv/bin/python scripts/study.py --out results/<ts>-study-3b-measured --exps mixed-3b,mixed-3b-kv20k \
    --calib placeholder-qwen3b.json=results/cal-3b-v2/calibration.json
```
(`mixed-3b-kv20k` overrides the KV capacity to 20000 tokens itself.) Pick the comparison
rates from its `tables.md`: about 0.8x, 1.0x and 1.2x the simulated FCFS capacity. If no
candidate beats the best *stock* configuration (`priority+thr256`) by > 10% of capacity in
this measured-calibration simulation, stop here: H5 is refuted in simulation (NO-GO), no GPU
comparison is needed.

## 3. Reproducer (about 10-15 min, not measured)
```
scripts/real-gpu-check.sh compare --model Qwen/Qwen2.5-3B-Instruct --kv-blocks <N> \
    --configs fcfs,priority+thr256,edf+thr256 --rates <r_knee> --rounds 1 --n 300 \
    --out results/<ts>-real-repro
```

## 4. Screening (3 rotated rounds, 6 configurations)
```
scripts/real-gpu-check.sh compare --model Qwen/Qwen2.5-3B-Instruct --kv-blocks <N> \
    --rates <r1>,<r2>,<r3> --rounds 3 --n 300 --out results/<ts>-real-screen
.venv/bin/python scripts/real_report.py results/<ts>-real-screen --calib results/cal-3b-kv/calibration.json
```
Configurations (one server start per round and configuration, order rotated per round):

| config | `vllm serve` flags (besides the common ones) | client |
|---|---|---|
| `fcfs` | none (vLLM default) | no priority |
| `passthrough` | `--scheduler-cls aegis_infer.vllm_plugin.edf.PassthroughAsyncScheduler` (control: custom class, no change) | no priority |
| `priority` | `--scheduling-policy priority` | `--send-priority` |
| `priority+thr256` | `--scheduling-policy priority --long-prefill-token-threshold 256` (best stock config in the simulation) | `--send-priority` |
| `edf` | `--scheduling-policy priority --scheduler-cls aegis_infer.vllm_plugin.edf.EdfSloAsyncScheduler`, env `AEGIS_INFER_TTFT_SLO_MS=0:300,1:5000` | `--send-priority` |
| `edf+thr256` | `edf` + `--long-prefill-token-threshold 256` | `--send-priority` |
| `stepcap` | `--scheduling-policy priority --scheduler-cls aegis_infer.vllm_plugin.stepcap.StepCapAsyncScheduler`, env `AEGIS_INFER_COST=<accepted calibration.json>` (placeholders refused), `AEGIS_INFER_TTFT_SLO_MS=0:300,1:5000` (script option `--cost`) | `--send-priority` |

All servers get `PYTHONPATH=~/dev/aegis-infer`. Every configuration of a round replays the
same request list (`--seed <round>`), after a discarded 20-request warm-up.
Exact form of one server and one client command (what the script runs):
```
PYTHONPATH=~/dev/aegis-infer AEGIS_INFER_TTFT_SLO_MS=0:300,1:5000 HF_HOME=~/.cache/aegis/inference/hf HF_HUB_OFFLINE=1 \
  ~/.cache/aegis/inference/venv/bin/vllm serve Qwen/Qwen2.5-3B-Instruct --dtype half \
  --gpu-memory-utilization 0.80 --max-model-len 4096 --disable-prefix-caching \
  --host 127.0.0.1 --port 8021 [--num-gpu-blocks-override <N>] \
  --scheduling-policy priority --long-prefill-token-threshold 256 \
  --scheduler-cls aegis_infer.vllm_plugin.edf.EdfSloAsyncScheduler

PYTHONPATH=~/dev/aegis-infer ~/.cache/aegis/inference/venv/bin/python -m aegis_infer.loadgen \
  --url http://127.0.0.1:8021 --model Qwen/Qwen2.5-3B-Instruct \
  --workload mixed --rate <r> --n 300 --seed <round> --send-priority --out <file>.json
```
Check in each EDF server log: the line `aegis-infer EDF scheduler active, TTFT SLO table (s):
{0: 0.3, 1: 5.0}` and vLLM's warning about a custom scheduler class.

## 5. Decision (feasibility.md section 5, H5)
- Noise: `passthrough` vs `fcfs` gives the run-to-run spread of attainment at each rate;
  threshold = max(10%, 2 x that spread) on goodput capacity / attainment.
- GO if the measured-calibration simulation shows > 10% goodput gain of `edf+thr256` over
  the best stock configuration **and** the real screening agrees in sign at the knee rates
  (`real_report.py` prints the sign check). Compare against `priority+thr256`, not only
  `fcfs`: the threshold is a stock vLLM flag.
- NO-GO if the gain is below threshold, or if simulation and real runs disagree in sign.
- Also report the batch class (its attainment and max wait): a chat gain bought by
  starving the batch class is not a goodput gain at fixed SLO.

Status 2026-11-20: no calibration has passed the guard yet and the provisional
simulations give NO-GO for every candidate including `stepcap` (`docs/inf-05-sim.md`);
`stepcap` is wired in only so that a passing calibration can be checked quickly.

## Estimated cost (not measured)
Server start ~30-60 s; one 300-request run at 2-4 req/s ~ 80-150 s. Screening = 3 rounds x
6 configs x (start + warm-up + 3 rates) ~ 2 h. The reproducer is ~15 min.
