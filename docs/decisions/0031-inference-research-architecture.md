# ADR 0031 — AI inference scheduling: two separate axes and their gates

- Status: **accepted** (2026-11-20; user, after reading INF-00: "je te donne tous les feu verts,
  tu peux tous mettre en place pour cette compagne", covering the venv, the model downloads and
  GPU profiling). Requested by the user's brief "AEGIS Inference — Research &
  Engineering Brief" (first mission: INF-00 only, no implementation before its validation), with
  two explorations: Aegis made inference-friendly, and the engine's request scheduler in parallel.

## Context
The audit (`docs/inference/feasibility.md`, state of the art in `docs/inference/engines.md`) finds:
- the host has one RTX 2080 Ti (sm_75, 11 GB, fp16 only): single-GPU vLLM and llama.cpp run,
  SGLang is uncertain, multi-GPU and disaggregated serving do not;
- published evidence (CoTail, arXiv 2609.05425; arXiv 2603.22774) shows CPU co-location hurting
  TTFT and TPOT by several times, mostly through one engine-loop thread, and protecting that one
  thread recovering almost everything; no study compares EEVDF with a `sched_ext` policy on a
  single-GPU engine;
- Aegis has the observation (per-thread windows under any scheduler, cgroups, wake graph,
  waits-for shadow), the levers (classes, roles, preemption rules, placement) and the ladder,
  but nothing that knows a request, a token, a GPU step or the KV cache;
- Aegis's prediction/ML experiments were negative (ADR 0011, 0021).

## Decision
1. **Axis A (CPU scheduling for inference) stays in Aegis**, as opt-in rules or a profile, under
   the existing promotion rule; first hypothesis: the engine loop thread is classified
   `cpu_bound` and time-sliced against co-runners (testable with existing `--roles`).
2. **Axis B (request scheduling) is a separate project** (`aegis-infer`), engine plugins and a
   simulator; it shares only the inference lab under `benchmarks/inference/`.
3. The two are never changed together in an initial experiment; joint CPU/GPU scheduling
   starts in shadow mode, after INF-03 and INF-05.
4. Phases INF-01 to INF-07 with the GO/NO-GO criteria of `feasibility.md` §5; a lower CPU wait
   without a TTFT/TPOT/goodput gain is a NO-GO.

## Consequences
- INF-01 needs a user-level Python venv and ~15 GB of models (user's approval, feasibility §7).
- Inference and game campaigns share the GPU and are serialised by `devlock`.
- No machine-learning component unless a rule baseline is beaten on held-out traces.
