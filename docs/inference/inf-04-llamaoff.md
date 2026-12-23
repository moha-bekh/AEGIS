# INF-04 (llama.cpp) — partial GPU offload, CPU threads on the critical path

> 2026-11-22. Status: **measured** (screening, 3 rounds per configuration). No Aegis change.
> Source: Sugiura et al., arXiv 2611.01393 (`docs/research/literature-aegis.md`).

## Setup
`benchmarks/inference/llamaoff.sh` and `llamaoff-report.py`. The model is Qwen2.5-3B-Instruct
Q4_K_M, which would fit in VRAM, so `-ngl 18` forces half of its 36 layers onto the CPU. 12 CPU
threads run those layers, synchronised by llama.cpp barriers; every token waits for them. The
bench is `llama-bench -p 0 -n 128` (decode only), with flash attention. Everything runs under
`chrt -e 0` in partial mode:
- `eevdf`: no scheduler loaded;
- `aegis`: defaults;
- `aegis-gpu`: `--gpu-fg` (ADR 0033).

The load is `stress-ng --cpu 48`. Beside it, a wakeup probe (1 ms period) runs in back-to-back
windows and stands for the desktop.

**Counting rule.** The hogs stop at a timeout (900 s or 240 s). A repetition that outlives them
measures an idle machine, so the report only counts the repetitions that ended under load. The
first campaign's report averaged all repetitions and showed "+6191%" for Aegis; that figure was
wrong and the report was fixed.

## Results
Campaigns:
- `20261122T095031Z` (`--poll 50`, the default; 3 repetitions; 20 s probe windows);
- `20261122T113158Z` (`aegis-gpu`, 10 repetitions, 5 s probe windows, for the probe);
- `20261122T113424Z` (`--poll 0`: threads sleep at barriers; 240 s hogs).

Medians of 3 rounds.

| measure | EEVDF | Aegis | Aegis `--gpu-fg` |
|---|---|---|---|
| decode tok/s, alone | 42.2 | 42.1 | 42.2 |
| decode tok/s, 48 hogs, poll 50 | 0.38 | **< 0.15** (no 128-token run finished in 897 s) | **34.4** (−18% vs alone) |
| decode tok/s, 48 hogs, poll 0 | < 0.55 (none finished in 240 s) | < 0.54 (same) | 36.3 |
| hogs bogo ops/s | 26.3k | 26.3k | 17.3k–21.1k (−20 to −34%) |
| probe p99.9 beside the hogs | 2.7 ms | 16–17 µs | 119–123 µs |

The −34% hogs figure comes from the 10-repetition run, where llama.cpp kept its threads busy for
the whole step; the 3-repetition runs show −20%.

## Reading
- **A new Aegis weakness, worse than EEVDF.** Without `--gpu-fg`, a lockstep group of CPU threads
  next to 48 hogs makes almost no progress: under 0.15 tok/s against 0.38 for EEVDF. EEVDF is
  useless here too (×110 slower than alone).
- **It is not the spin.** My first guess was that threads spinning at barriers burned their 20 ms
  batch slices. `--poll 0`, where they sleep instead, rescues neither EEVDF nor Aegis. The
  barrier needs all 12 threads to run in the same short window, and neither scheduler grants
  that to a group sharing the CPU with 48 hogs. This is a co-scheduling (gang) problem.
- **`--gpu-fg` fixes it.** It treats the GPU-holding process as foreground, so its 12 threads
  preempt the hogs. Decode reaches 82–86% of the alone figure.
  - The cost is −20 to −34% of the hogs' throughput, and a desktop p99.9 that is ×7 above
    default Aegis (~120 µs), though still ×22 below EEVDF.
  - The case ADR 0033 feared, a CPU-heavy GPU holder, costs the desktop much less than the
    app gains.
- **Consequence.** For local LLMs with partial offload next to a CPU load, `--gpu-fg` (now
  `--gpu-fg-compute`, below) is the setting to use. Whether it should become a default is a question for ADR 0033 and the
  game-side results (MANUAL-01, GAME-CP), not for this screening alone.

## `--gpu-fg-compute` (2026-11-22)
`--gpu-fg-compute` gives the fg role only to GPU device holders that map a compute runtime;
llama-bench maps `libcuda.so.620.73.04` and holds `/dev/nvidia0`, `/dev/nvidiactl`, `/dev/nvidia-uvm`.
`20261122T125927Z-llamaoff` (3 rounds, 5 s probe windows):

| measure | `--gpu-fg` | `--gpu-fg-compute` |
|---|---|---|
| decode tok/s, alone | 42.1 | 42.2 |
| decode tok/s, 48 hogs | 34.0 [33.4..34.3] | 33.7 [33.6..34.6] |
| probe p99.9 beside the hogs | 119 µs | 120 µs |
| hogs bogo ops/s | 21.3k | 20.8k |

On ADR 0033's worst case (`phase06 --gpu-hogs`, hogs holding `/dev/nvidiactl`) it changes nothing,
where `--gpu-fg` broke every latency row. For local LLMs with partial offload, use `--gpu-fg-compute`.

## Not tested
- A real model above VRAM (7B/14B);
- `-t` values other than 12;
- the hogs at nice 19;
- `--roles` on llama.cpp;
- switch-all.
