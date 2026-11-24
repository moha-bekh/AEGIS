# INF-03 — EEVDF vs Aegis on an inference engine (screening)

> 2026-11-20. Status: **screening done** (3 rounds per configuration); extended series and `--gpu-fg` below. Plan:
> `feasibility.md` §5; lab and noise: `inf-01.md`. No Aegis code change: Aegis defaults
> (`p10` + ADRs up to 0032), loaded in partial mode.

## Setup
`benchmarks/inference/inf03.sh`: one vLLM 0.34 server (Qwen2.5-0.5B-Instruct, fp16, RTX 2080 Ti,
prefix caching off), 200 requests of 512/128 tokens, Poisson 10 req/s (open loop), same prompts
for every configuration of a round. The server, the CPU hogs (`stress-ng --cpu N`) and the load
client all run with `chrt -e 0`: with no BPF scheduler loaded they are in the fair class, so
`eevdf` is the same processes under EEVDF. Configurations, in an order rotated per round:

| configuration | what |
|---|---|
| `eevdf` | no scheduler loaded |
| `eevdf-nice` | no scheduler loaded, hogs at nice 19 (what an administrator would do by hand) |
| `aegis` | `aegis-sched start` with the defaults |
| `aegis-roles` | same, plus `--roles`: every thread of the API server and engine core as `fg` (H1) |
| `scx-lavd` | `scx_lavd --partial` (published sched_ext reference) |

Hogs' work is recorded as stress-ng bogo ops/s (real time). Decision threshold (INF-01):
max(10%, 2 × CV), so 10% for most metrics.

## Results
Campaign `20261120T130952Z-inf03` (all five configurations). Median over 3 rounds; in brackets the
median of the paired per-round ratios vs `eevdf`.

**96 hogs (4 per CPU)**

| metric | eevdf | eevdf-nice | aegis | aegis-roles | scx-lavd |
|---|---|---|---|---|---|
| hogs bogo ops/s | 30,800 | 30,200 [×0.98] | 30,700 [×0.99] | 30,700 [×1.00] | 30,400 [×0.98] |
| TTFT p50 (ms) | 126 | 40.8 [×0.31] | **36.4 [×0.29]** | 36.0 [×0.29] | 56.5 [×0.45] |
| TTFT p99 (ms) | 216 | 92.3 [×0.46] | **83.7 [×0.43]** | 93.8 [×0.43] | 111 [×0.58] |
| TPOT p50 (ms) | 12.6 | 4.75 [×0.38] | **4.55 [×0.36]** | 4.56 [×0.36] | 4.98 [×0.38] |
| ITL p99 (ms) | 67.2 | 21.7 [×0.32] | **17.2 [×0.26]** | 17.4 [×0.27] | 26.6 [×0.41] |
| E2E p99 (ms) | 2,320 | 937 [×0.41] | **888 [×0.39]** | 905 [×0.39] | 977 [×0.42] |

**48 hogs (2 per CPU)**

| metric | eevdf | eevdf-nice | aegis | aegis-roles | scx-lavd |
|---|---|---|---|---|---|
| hogs bogo ops/s | 30,600 | 30,300 [×0.99] | 30,500 [×1.00] | 30,500 [×1.00] | 30,400 [×0.99] |
| TTFT p50 (ms) | 57.4 | 38.3 [×0.67] | **36.2 [×0.63]** | 36.4 [×0.63] | 60.2 [×0.95] |
| TPOT p50 (ms) | 5.23 | 4.76 [×0.88] | **4.60 [×0.88]** | 4.62 [×0.88] | 5.20 [×0.99] |
| ITL p99 (ms) | 33.3 | 20.7 [×0.60] | **18.6 [×0.59]** | 18.5 [×0.59] | 32.4 [×0.91] |

**Idle (no co-runner)**: TTFT p50 35.0 / 35.8 / 36.1 / 35.5 / 35.9 ms, TPOT p50 4.66 / 4.80 /
4.73 / 4.71 / 4.75 ms (all within 3%); ITL p99 21.0 / 22.4 / 23.8 [×1.13] / 22.1 / 23.4 ms.

The first campaign (`20261120T124414Z-inf03`, eevdf / aegis / aegis-roles only) agrees: under 96
hogs TTFT p50 129 → 36.2 ms, TPOT p50 13.2 → 4.59 ms, ITL p99 71.1 → 17.2 ms; idle ITL p99
20.5 → 22.8 ms [×1.04]. No run failed, no scheduler stopped abnormally in either campaign.

## Reading
- **Aegis's defaults remove the co-location cost.** Under 96 hogs the engine runs at its idle
  latency (TTFT p50 36 ms vs 35 idle, TPOT 4.55 vs 4.66 ms), ×3.5 better than EEVDF on TTFT and
  ×3.9 on ITL p99, while the hogs keep their throughput (−1%). The engine needs ~35% of one CPU
  out of 24; giving it that share promptly costs the hogs almost nothing.
- **Better than the hand-tuned EEVDF, without tuning.** Hogs at nice 19 under EEVDF recover most
  of the latency, but Aegis stays ahead on every latency metric (ITL p99 17.2 vs 21.7 ms, −21%;
  TTFT p50 36.4 vs 40.8 ms, −11%), and nobody has to know which processes to renice.
- **scx_lavd helps less**: TPOT is fixed (4.98 ms) but TTFT p50 stays at 56 ms under 96 hogs and
  does not move under 48 hogs (×0.95); ITL p50 is worse than EEVDF under 48 hogs (×1.33).
- **H1 (the engine loop thread needs a role) is not needed here**: `aegis-roles` equals `aegis`.
  The classifier already treats the engine (short GPU-bound bursts, frequent sleeps) as latency
  work and the hogs as `cpu_bound`. Roles stay useful only if a harder co-runner defeats the
  classifier.
- **Idle ITL p99 +13%** in this campaign (21.0 → 23.8 ms), +4% in the first: at the edge of the
  threshold; to be checked with more rounds before any promotion claim (all other idle metrics
  within 3%).

## Extended series: kernel build, larger models, load near capacity
Capacity first (EEVDF idle, `request-rate inf`, 512/128 tokens): 0.5B 28.5 req/s, 3B 5.0 req/s,
7B-AWQ 2.8 req/s. New scenario `kbuildN`: `kernel/ mm/ fs/` of Linux 7.2.11 rebuilt in a loop with
`make -jN` (work = objects compiled per second). eevdf / eevdf-nice / aegis, 3 rounds each.

| campaign | model, rate | scenario | TPOT p50 eevdf / nice / aegis (ms) | ITL p99 eevdf / nice / aegis (ms) |
|---|---|---|---|---|
| `20261120T140122Z-inf03` | 0.5B, 10 req/s | kbuild24 | 6.17 / 4.76 / 4.73 | 30.3 / 20.5 / 20.2 |
| | | kbuild48 | 14.2 / 4.69 / **54.4** | 65.1 / 20.6 / **197** |
| `20261120T142124Z-inf03` | 0.5B, 20 req/s | hogs96 | 29.3 / 9.49 / 9.40 | 81.8 / 39.8 / 40.0 |
| | | kbuild48 | 24.8 / 9.51 / **63.6** | 90.1 / 40.1 / **202** |
| `20261120T143916Z-inf03` | 3B, 3 req/s | hogs96 | 29.9 / 31.5 / 30.5 | 154 / 235 / 171 |
| | | kbuild48 | 31.0 / 32.3 / 38.2 | 159 / 168 / 207 |
| `20261120T152341Z-inf03` | 7B-AWQ, 1.5 req/s | hogs96 | 21.0 / 22.9 / 25.3 | 163 / 247 / 232 |
| | | kbuild48 | 21.5 / 22.8 / 37.6 | 191 / 238 / 226 |

Idle rows are within 3% everywhere; co-runner work (hogs bogo ops/s, kernel objects/s) within
±7%. Reading:
- **Pure CPU hogs remain Aegis's case** at every rate (0.5B at 20 req/s: TTFT p50 199 → 51 ms).
- **Beside a kernel build at -j48, Aegis is much worse than EEVDF** (TPOT ×3.8 at 10 req/s,
  ×2.3 at 20 req/s, ×1.7 with 7B-AWQ); at -j24 it is still better than EEVDF.
- The 3B and 7B models are GPU-bound (TPOT 21–33 ms): CPU contention moves little, and neither
  niced EEVDF nor Aegis helps; under kbuild48 Aegis costs +21% (3B) and +73% (7B) TPOT.

## Diagnosis: the engine falls into `cpu_bound` beside a compiler
Reproducer (`scratchpad`-level script, kept in the campaign notes): vLLM 0.5B at 10 req/s beside
`make -j48`, one bench per configuration, Aegis classifier trace (`--trace`) and per-thread
`/proc/*/schedstat`.
- Aegis: TTFT p50 188 ms, TPOT 53.6 ms; the engine-core main thread is `cpu_bound` in 206 of 210
  windows (rule `CPU`, then `STAY`), runs 4.9 s and waits 18.2 s in the run queue during the
  bench (EEVDF: 9.9 s run, 10.7 s wait, but in 7,833 slices instead of 2,771).
- With `--roles` marking the vLLM processes `fg`: TTFT 44 ms, TPOT 4.76 ms (idle level).
- Under 96 hogs the same thread stays `interactive` (195 of 197 windows).
The classifier is not wrong about the thread: runnable wait is already excluded from its CPU
share, and with a request backlog the engine really runs flat out (e_cpu 85–98%, few wakeups).
It is a trap: once the engine is behind, its backlog keeps it busy, it is classified `cpu_bound`,
and in BATCH each ~4 ms engine step waits behind the compiler jobs' 20 ms slices. Whether the
trap closes is chance: 4 of 9 Aegis blocks with kbuild48 in the series above fell into it (TPOT
54–71 ms), the others ran at idle level (4.6 ms); the reproducer, which starts the compiler and
the scheduler together, fell in at every try. Generic levers tried on the reproducer did not fix
it: `--batch-lag-mode 49` / `53` (lag preemption without the fan-out gate) TPOT 57.7 / 51.1 ms,
`--slice-us 5000` 29.4 ms.

## `--gpu-fg`: the GPU device says it is latency work
New `dev=PREFIX` selector in role rules (a process is matched by its open-fd targets, read by the
root loader from /proc/PID/fd on first sight and on full passes) and the flag `--gpu-fg`, which
appends `fg dev=/dev/nvidia`, `fg dev=/dev/dri/renderD`, `fg dev=/dev/kfd`, `fg dev=/dev/accel/`
(roles.rs `GPU_FG_RULES`): every thread of a process feeding an accelerator is latency class.
- Reproducer, kbuild48: TTFT p50 115 / 178 / **43** ms, TPOT 14.9 / 49.6 / **4.68** ms, ITL p99
  74 / 167 / **20** ms (EEVDF / Aegis / Aegis `--gpu-fg`); under 96 hogs `--gpu-fg` keeps 4.56 ms.
- Campaign `20261120T180252Z-inf03` (3 rounds, eevdf / aegis / aegis-gpu): kbuild48 TPOT 14.9 /
  4.63 / 4.63 ms, hogs96 12.6 / 4.55 / 4.57 ms, idle 4.63 everywhere; compiler and hogs work
  within 2%. In this campaign plain Aegis never fell into the trap (see above); `--gpu-fg` never
  falls into it in any run (4 of 4 blocks plus the reproducer).
- Gate A (`--gpu-fg`, 0 / 12 / 48 hogs): 0 failures (`20261120T173422Z`, `173453Z`, `173524Z`).
- Game (`20261120T173605Z-gaming03`, `--short`, aegis vs aegis `--gpu-fg`, 3 rounds; the game and
  gamescope hold the GPU, so all their threads become `fg`): replay G1/G3/G4/G6 6.33/9.23/17.3/
  18.1 → 6.35/9.07/17.4/18.5 s; render 1% low G1 66 → 72, G3 60 → 65, G4 53 → 49, G6 61 → 60 FPS:
  within noise, no clear gain or loss.

Decision: **opt-in** (ADR 0033). It fixes the inference trap and costs nothing measured, but in
switch-all mode every GPU-holding process on a desktop (compositor, browser GPU process, a
CPU-heavy renderer) would become latency class, which none of the campaigns above exercises.

## 5-round confirmation and the GPU energy question (`20261121T071150Z-inf03`)
eevdf / aegis / aegis-gpu, idle / hogs96 / kbuild48, 5 rounds, `--omn`. Medians (paired ratio):
- hogs96: TPOT p50 13.1 / 4.58 / 4.52 ms, TTFT p99 207 / 99 / 73 ms, hogs work within 1%.
- kbuild48: TPOT p50 15.1 / 4.57 / 4.61 ms, E2E p99 2.81 / 0.89 / 0.84 s, compile 19.9 / 20.7 /
  20.8 objects/s. **Per round, plain Aegis fell into the compile trap in 2 of 5 rounds (TPOT
  59.1 and 58.3 ms); `--gpu-fg` in none (4.5 to 4.6 ms in all 5).** The median hides it.
- idle: every row within 2%.

GPU energy per token. The earlier figure (+10 to 20% under Aegis) divided the energy of the whole
omn window, which holds the client's start-up (about 48 s under 96 hogs, GPU idle), by the
tokens. `inf03.sh --omn` now also records GPU busy and the energy counter as timelines, and the
report keeps the serving phase alone (first to last poll with the GPU busy, the first 2 s
skipped because NVML utilization averages the past second). Serving phase, mJ per output token:

| scenario | EEVDF | Aegis | Aegis `--gpu-fg` |
|---|---|---|---|
| idle | 179 | 177 | 181 |
| hogs96 | 140 | 176 | 179 |
| kbuild48 | 138 | 175 | 175 |

Reading: Aegis under load spends what every scheduler spends on an idle machine (~178 mJ). It is
EEVDF under load that spends less: its starved engine runs one step every 11 to 13 ms instead of
3.7 ms (ITL p50), so each step carries about three times as many tokens and the GPU's per-step
cost is shared across more of them. Same tokens, same 20 s, fewer and fuller steps, at three
times the latency. That is the batching trade-off, not an Aegis overhead. Cause verified
indirectly (ITL ratio = step ratio, tokens fixed); per-step batch sizes were not read from vLLM.

Decision: `--gpu-fg` stays opt-in (ADR 0033); the confirmation strengthens the case for
inference hosts (0 of 5 traps against 2 of 5), and the switch-all desktop question is unchanged.

## Root cause and a generic attempt: `--unknown-batch-us` (opt-in, not promoted)
Why a compile and not CPU hogs: a task in its first 3 classifier windows (class `unknown`) queues
in LAT, ahead of every BATCH task. A `make -j48` keeps creating short-lived compiler processes,
so a large share of the build's CPU runs as `unknown` in LAT, ahead of the trapped engine in
BATCH; long-lived hogs leave `unknown` after 300 ms. New opt-in flag `--unknown-batch-us N`
(counter `unknown_batch`): an `unknown` task queues in BATCH (as mixed) once it is CPU-heavy.
- Version 1 (CPU time in the current window ≥ 5 ms, or first CPU share > 70%): reproducer TPOT
  48.7 / 58.1 → 4.67 ms (10 ms threshold: 19.9 / 4.59); campaign `20261120T194020Z-inf03`
  kbuild48 TPOT 15.5 (EEVDF) → 4.61 ms, hogs96 4.60, idle unchanged; Gate A 0 failures
  (`190536Z`..`190637Z`); game `191854Z-gaming03` replays −2%, render within noise. But quick
  `20261120T190718Z`: **Q10 API tenant p99 6.3 → 22.0 ms (+285%, 3/3 rounds)**, a starting
  server's workers are CPU-heavy in their first windows.
- Version 2 (open burst, CPU since the last block ≥ 5 ms): reproducer 4.58 and 24.4 ms (less
  robust); quick `20261120T200155Z`: Q10 +25%, **Q4 hackbench probe p99 ×9 in 2 of 3 rounds**;
  game render `200534Z-gaming03` within noise.
- Version 3 (2026-11-21, `--unknown-churn-pm 150`, reverted): version 2's rule only while
  unknown-class tasks use more than 150‰ of the machine for two 500 ms windows in a row (counted
  at switch-out). Calibration: `make -j48` 327‰ sustained, hackbench 29‰, 24 starting hogs one
  window only. Reproducer `benchmarks/inference/trap-repro.sh` (scheduler, compiler and bench
  start together), `20261121T085105Z-trap`, 8 tries each: plain Aegis trapped 1/8 (TPOT 56 ms),
  the gate 1/8 (23 ms) although it was hot 74–80 windows and sent 6–13 k tasks to BATCH per try.
  The `unknown` tasks are only half the trap: once the engine is `cpu_bound` it shares BATCH
  with 48 compile jobs and runs near EEVDF speed. Any classifier-only fix must keep the engine
  out of `cpu_bound`, which its behaviour does not allow (it really runs flat out). No quick
  screening run. Baseline trap rate in the reproducer: 1/3 (`20261121T083921Z-trap`), 1/8.
Not promoted: both versions cost a measured row. `--gpu-fg` stays the tool for inference hosts.

## Limits (not tested yet)
- Memory-bandwidth and I/O co-runners.
- `--gpu-fg` in switch-all mode on a desktop with GPU-holding applications. Worst case measured
  in partial mode: `20261121T080533Z-phase06 --gpu-hogs` (partial, 3 rounds, every stress-ng hog holds
  /dev/nvidiactl open): with `--gpu-fg` the hogs become latency class and the interactive work
  competes with them. Against plain Aegis: probe p50 at N hogs 5.8 µs → 816 µs, p99 at 2N 9.3 µs →
  13.4 ms with 3,724 of ~6,660 periods missed; interactive p99 9.2 µs → 13.4 ms; bursts p99 9 µs →
  11 ms; disk reads/s 40,115 → 1,410 (−96%); hog throughput unchanged. Far worse than EEVDF on
  every latency row. (ADR 0033).
- llama.cpp (CPU-side token loop) and CPU inference.
- 3 rounds for the first campaigns; the 5-round confirmation covers idle / hogs96 / kbuild48 only.

## Next
1. (Version 3 above: routing `unknown` alone is not enough.) A generic fix of the `unknown`-in-LAT root cause that spares starting servers and hackbench
   (e.g. LAT for `unknown` only within a CPU budget per process, or ordering `unknown` after
   aged LAT tasks), measured against `--gpu-fg`.
2. ~~5-round confirmation~~ done (`20261121T071150Z-inf03`, above).
3. ~~`--gpu-fg` under switch-all~~: on this host nothing holds the GPU, so phase06/phase09 would
   not exercise it; the worst case was measured directly instead (`--gpu-hogs`, Limits): not
   promotable. A device rule bounded by CPU use would bring the trap back (the trapped engine is
   CPU-heavy itself); route 1 stays the way to a default.
4. Axis B: `~/dev/aegis-infer` (simulator, policies, `scheduler_cls` prototype) needs its GPU
   calibration run (its `docs/real-gpu-check.md`).
