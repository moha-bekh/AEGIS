# INF-01 — Inference workload laboratory

> 2026-11-20. Status: **done, GO** (noise study below). Plan: `feasibility.md` §5. EEVDF only; Aegis is not changed or loaded.

## Lab (user-level, outside the repository)
Everything lives in `~/.cache/aegis/inference/` (override: `AEGIS_INF_LAB`); nothing system-wide
was installed or changed.

| component | version | note |
|---|---|---|
| `uv` | 0.13.9 (static binary, checksum verified) | `bin/uv` |
| Python | 3.12.16 (uv-managed) | `venv/` |
| vLLM | 0.34.0 | `TRITON_ATTN` backend picked automatically (FA2 needs cc ≥ 8.0) |
| torch | 2.14.0+cu130 | arch list includes `sm_75` |
| llama.cpp | `v1.0.0` (`b1b770d9`), CUDA (`sm_75`) and CPU builds, `GGML_OPENMP=OFF` | `llama-bench`, `llama-batched-bench`; `llama-server` not built (its web-UI asset download fails for this tag) |
| models (`hf/`, 14 GB) | Qwen2.5-0.5B-Instruct, Qwen2.5-3B-Instruct, Qwen2.5-7B-Instruct-AWQ, Qwen2.5-3B-Instruct Q4_K_M GGUF | Qwen instead of Llama 3.2 (gated); bf16 checkpoints loaded as fp16 |

Smoke tests (one run each, not measurements):
- vLLM + 0.5B, fp16: correct output; 200 requests 512/128 tokens at 10 req/s: TTFT p50 36 ms,
  TPOT p50 4.65 ms, ITL p99 22 ms; with 48 CPU hogs (EEVDF): TTFT p50 47 ms, TPOT p50 4.69 ms,
  ITL p99 23 ms.
- llama.cpp 3B Q4_K_M: GPU pp512 6,654 tok/s, tg128 182 tok/s (5.5 ms/token); CPU (12 threads)
  pp128 177 tok/s, tg32 22 tok/s.

## Bench
`benchmarks/inference/inf01.sh` (schema `aegis.inference/v1`): one vLLM server, a discarded
warm-up, then rounds in rotated scenario order; `vllm bench serve` with Poisson arrivals (open
loop) and per-request details; scenarios `idle` and `hogsN` (`stress-ng --cpu N`); a thread map
of the server's processes (`raw/threads.txt`). `inf01-report.py` gives median [min..max] and the
coefficient of variation over rounds. Metric definitions: `feasibility.md` (TTFT, TPOT, ITL,
E2E; goodput is added with explicit SLOs in INF-03).

## Noise study
Campaign `20261120T123051Z-inf01` (EEVDF, 5 rotated rounds, 0.5B model, 200 requests 512/128
tokens, Poisson 10 req/s, prefix caching off). Median [min..max] over rounds, CV over rounds:

| metric | idle | hogs48 | hogs96 |
|---|---|---|---|
| requests/s | 9.77 [9.74..9.79] CV 0.2% | 9.74 [9.73..9.77] CV 0.2% | 9.56 [9.53..9.58] CV 0.2% |
| output tokens/s | 1.25e+03 [1.25e+03..1.25e+03] CV 0.2% | 1.25e+03 [1.25e+03..1.25e+03] CV 0.2% | 1.22e+03 [1.22e+03..1.23e+03] CV 0.2% |
| TTFT p50 (ms) | 35.6 [34.7..36.6] CV 2.5% | 56.8 [55.1..63] CV 5.3% | 125 [120..134] CV 5.3% |
| TTFT p99 (ms) | 83.7 [75.7..94.4] CV 8.5% | 115 [108..141] CV 10.7% | 212 [208..249] CV 8.0% |
| TPOT p50 (ms) | 4.64 [4.63..4.83] CV 1.8% | 5.26 [5.02..5.33] CV 2.6% | 11.4 [11.1..13.6] CV 10.5% |
| TPOT p99 (ms) | 6.55 [6.33..7.34] CV 6.0% | 7.9 [7.27..8.97] CV 8.1% | 18.8 [18..19.9] CV 3.7% |
| ITL p50 (ms) | 3.77 [3.74..3.78] CV 0.5% | 4.63 [4.43..4.9] CV 3.6% | 10.5 [9.49..11.5] CV 7.6% |
| ITL p99 (ms) | 21.2 [20.1..22.9] CV 4.9% | 32.5 [31.3..37.2] CV 6.8% | 68.2 [62.4..71.9] CV 5.0% |
| E2E p50 (ms) | 629 [628..657] CV 1.9% | 729 [696..740] CV 2.4% | 1.59e+03 [1.54e+03..1.88e+03] CV 10.3% |
| E2E p99 (ms) | 888 [839..969] CV 5.8% | 1.08e+03 [983..1.21e+03] CV 7.9% | 2.5e+03 [2.41e+03..2.69e+03] CV 4.5% |

**Verdict: GO.** Noise on the reference (idle) is TPOT p50 CV 1.8% (criterion ≤ 5%) and ITL p99
CV 4.9% (≤ 15%); hogs48 is within both criteria as well. Under hogs96, TPOT p50 has one slow round
(13.6 ms, CV 10.5%), still far below the effect it measures. Decision threshold for INF-03 and
later: max(10%, 2 × CV of the metric in the same scenario).

**Finding (H1 pre-check): CPU co-runners hurt the engine strongly under EEVDF.** With 4N CPU hogs
(96), TTFT p50 rises ×3.5 (35.6 → 125 ms), TPOT p50 ×2.5 (4.64 → 11.4 ms), ITL p99 ×3.2
(21 → 68 ms); with 2N hogs the cost is ×1.1–1.6. Throughput hardly moves (−2%): the load is open
loop below capacity, so the cost shows up as latency. Per-thread CPU time (diagnosis below) shows
one busy thread, the engine-core process's main thread (~35% of a CPU at 10 req/s), as expected
from the literature (`engines.md`).

### Bench artefact found and fixed: prefix caching
The first noise campaign (`20261120T115723Z-inf01`, prefix caching on, vLLM's default) was
bimodal on idle: TTFT p50 18 ms in 3 rounds, 36 ms in 2. Every scenario of a round uses the same
seed, so the same prompts; only the first scenario of each round ran cold, the others hit the
prefix cache (server log: hit rate 39–70%). Three diagnosis series of 6 idle runs with distinct
seeds (nice 19; after 20 s of hogs; right after a bench under 96 hogs; nice 0) were all at
35–37 ms, which ruled out CPU frequency, GPU clocks (1890 MHz, P2 in every sample) and placement.
`inf01.sh` now passes `--disable-prefix-caching`; that first campaign is kept but not used.
