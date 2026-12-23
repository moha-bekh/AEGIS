# aegis-infer

Request scheduling inside an LLM serving engine: **axis B** of the Aegis AI-inference
programme (Aegis repository: `docs/inference/feasibility.md`, ADR 0031, phase INF-05).

Aegis (axis A) schedules CPU threads with `sched_ext`. This project schedules *requests*
inside the engine: which waiting request is admitted next, how much prefill each step
takes, which running request is preempted when the KV cache is full. The two axes are
**never changed together in one experiment**: every axis-B run uses the fair class (EEVDF)
with no `sched_ext` scheduler loaded, and every axis-A run uses the engine's default
request scheduler. Only the inference lab (models, venv, load generator conventions) is
shared.

Hypothesis H5 (feasibility.md section 3): *a request policy beats FCFS/priority on goodput
at fixed SLO*. Refuted if the gain is below noise in simulation, or if the real-GPU check
contradicts the simulation. GO for INF-05: simulated goodput gain > 10% and the real-GPU
check agrees in sign.

## Status

| part | state |
|---|---|
| simulator, policies, metrics | done, tested (CPU) |
| simulation study | done with a **placeholder** calibration: trends only, `docs/inf-05-sim.md` |
| vLLM `scheduler_cls` prototype (EDF on TTFT deadline) | written and tested against vLLM 0.34.0 on CPU (no server); **not tested on the GPU** |
| calibration on the real GPU | **not done**: plan and tooling in `docs/calibration.md` |
| real-GPU comparison | **not done**: commands in `docs/real-gpu-check.md` |

## Layout

```
aegis_infer/sim/         discrete-event simulator of a vLLM-V1-like continuous-batching engine
  workload.py            requests, SLO classes, Poisson / mixed generators (seeded)
  costmodel.py           per-step cost model, loaded from calibration/*.json
  engine.py              the step loop: running first, token budget, chunked prefill,
                         KV blocks with recompute preemption, waiting admission
  policies.py            fcfs, priority (vLLM's two), edf, sjf-aging (candidates)
  metrics.py             TTFT, TPOT, ITL, E2E, DistServe goodput, max queue wait
aegis_infer/workloads.py named workloads + SLOs shared by the study and the real client
aegis_infer/loadgen.py   open-loop client with per-request priority (stdlib only)
aegis_infer/vllm_plugin/
  edf.py                 EdfSloAsyncScheduler / EdfSloScheduler / PassthroughAsyncScheduler
  steptrace.py           StepTraceScheduler: per-step trace for calibration
calibration/             cost-model JSON files (placeholder-*.json are NOT measurements)
scripts/study.py         the simulation study (goodput vs load)
scripts/fit_calibration.py  fit the cost model to a step trace
scripts/real-gpu-check.sh   calibration and comparison runs on the GPU (main agent only)
scripts/real_report.py   report of a real comparison, with the simulated prediction
docs/                    inf-05-sim.md, calibration.md, real-gpu-check.md
results/                 study outputs (raw JSON, CSV, tables)
tests/                   pytest
```

## How to run

On the Aegis host every CPU-heavy command goes through the devlock
(`DEVLOCK_AGENT=<name> ~/dev/AEGIS/scripts/devlock.sh build -- <cmd>`).

```
# environment (Python 3.12, numpy, pytest) with the lab's uv
~/.cache/aegis/inference/bin/uv venv --python 3.12 .venv
~/.cache/aegis/inference/bin/uv pip install --python .venv/bin/python numpy pytest
# pytest for the lab interpreter, without touching the lab venv (packaging/pygments
# come from the lab venv)
~/.cache/aegis/inference/bin/uv pip install --python ~/.cache/aegis/inference/venv/bin/python \
    --target .pytest-lib --no-deps pytest iniconfig pluggy

make test-sim      # simulator, client, scripts (project venv)
make test-vllm     # the vLLM plugin against the lab's vLLM 0.34.0, GPU hidden
make study         # results/<timestamp>-study/{results.json,curves.csv,tables.md}
```

The simulator is deterministic for a given seed. A run of 600 requests takes well under a
second to a few seconds; the full study about a few minutes on 8 processes.
