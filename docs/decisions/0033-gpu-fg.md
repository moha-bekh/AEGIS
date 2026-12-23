# ADR 0033 — `--gpu-fg`: GPU device holders take the fg role (opt-in)

- Status: **accepted, opt-in** (2026-11-20). Evidence: `docs/inference/inf-03.md`.

## Context
Beside a kernel build (`make -j48`), a vLLM engine's loop thread can fall into `cpu_bound`: once
behind, its request backlog keeps it running flat out, the classifier (correctly, by behaviour)
calls it CPU-bound, and in BATCH each ~4 ms engine step waits behind 20 ms compiler slices.
TPOT then reaches 50–70 ms against 15 ms under EEVDF and 4.6 ms idle; whether the trap closes is
chance (4 of 9 Aegis blocks in the extended series, every fresh start of the reproducer). Generic
levers (lag preemption without the fan-out gate, 5 ms slices) did not fix it.

## Decision
Role rules gain a `dev=PREFIX` selector (open-fd targets of the process, read by the root loader
on first sight and on full passes). `--gpu-fg` appends `fg` rules for `/dev/nvidia`,
`/dev/dri/renderD`, `/dev/kfd`, `/dev/accel/`. It stays **opt-in**.

## Evidence
- Reproducer kbuild48: TPOT 49.6 → 4.68 ms (EEVDF 14.9); 96 hogs unchanged (4.56 ms).
- `20261120T180252Z-inf03`: never trapped with `--gpu-fg`; idle, hogs96, kbuild48 at idle level;
  co-runner work within 2%.
- Gate A 0 failures (0 / 12 / 48 hogs); game screen (`20261120T173605Z-gaming03`) within noise.

## Why not default
In switch-all mode every GPU-holding desktop process (compositor, browser GPU process, a
CPU-heavy renderer or training job) would become latency class; no campaign exercises that, and
the level-3 rows (phase06, phase09) hold no GPU in partial mode, so they cannot show the risk.
A generic fix of the trap in the classifier is the preferred route to a default (inf-03 Next 1).

## Confirmation (2026-11-21)
`20261121T071150Z-inf03`, 5 rounds: plain Aegis fell into the kbuild48 trap in 2 of 5 rounds
(TPOT 59 ms), `--gpu-fg` in none; idle and hogs96 within 2% of plain Aegis. The GPU energy per
token gap seen earlier was a window artefact plus EEVDF's fuller batches (inf-03.md). Status
unchanged: opt-in, recommended on inference hosts.

## Worst case measured (2026-11-21)
`20261121T080533Z-phase06 --gpu-hogs` (partial, 3 rounds, every stress-ng hog holds
/dev/nvidiactl open): with `--gpu-fg` the hogs become latency class and the interactive work
competes with them. Against plain Aegis: probe p50 at N hogs 5.8 µs → 816 µs, p99 at 2N 9.3 µs →
13.4 ms with 3,724 of ~6,660 periods missed; interactive p99 9.2 µs → 13.4 ms; bursts p99 9 µs →
11 ms; disk reads/s 40,115 → 1,410 (−96%); hog throughput unchanged. Far worse than EEVDF on
every latency row.
The risk named under "Why not default" is real and severe: `--gpu-fg` must never be a default,
and on an inference host it is only safe while the GPU-holding processes are not CPU-heavy
beyond the engine itself (no CPU-bound data loaders or renderers holding the device).

## `--gpu-fg-compute` (2026-11-22, opt-in)
Variant: `fg cmp=` rules. A device holder takes the fg role only if it also maps a GPU compute
runtime (`libcuda.so`, `libamdhip64.so`, `libOpenCL.so`, `libze_loader.so`; `roles.rs`
`CMP_LIBS`). The measured worst case no longer applies: `20261122T130239Z-phase06 --gpu-hogs`, 3 rounds,
plain Aegis vs `--gpu-fg-compute` within noise on every row (probe p99 at 2N 9.1 / 8.9 µs, against
13.4 ms with `--gpu-fg`). On llama.cpp with partial offload beside 48 hogs (`20261122T125927Z-llamaoff`)
it equals `--gpu-fg`: 33.7 vs 34.0 tok/s, against < 0.15 for plain Aegis. Still opt-in. A real
CPU-heavy CUDA process (training data loaders inside the CUDA process) would still become latency
class; no campaign has one yet.
