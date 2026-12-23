# INF-00: inference engines, request scheduling and CPU-side facts (state of the art)

Research date: 2026-11-20. Read-only web research; nothing was built, run or measured.
Tags: **[established]** = shipped and documented (docs, release notes or current source);
**[research]** = paper or prototype; **[unverified]** = secondary source, from memory, or inferred, so check it before relying on it.
"Derived" marks back-of-envelope arithmetic done in this note.

Versions read:
- vLLM docs "latest" (developer preview, footer dated Oct–Nov 2026; versioned docs go up to v0.26.0) and `main` source of `vllm/v1/engine/core.py` and `vllm/v1/core/sched/scheduler.py` (fetched 2026-11-20).
- SGLang docs at docs.sglang.io (latest) and `main` `python/sglang/srt/managers/scheduler.py`.
- llama.cpp `master`: `tools/server/README.md`, `ggml/src/ggml-cpu/ggml-cpu.c`, `ggml/CMakeLists.txt`.
- NVIDIA Dynamo docs v1.2–v1.4 / latest.
- Papers: arXiv versions as listed.

---

## 0. Vocabulary and metrics (used throughout)

- **Prefill**: one forward pass over the prompt tokens. Compute-bound. It produces the KV cache and the first token, so it dominates **TTFT**.
- **Decode**: one forward pass per generated token for each running sequence. On small batches it is memory-bandwidth bound (it reads all weights plus the KV cache). It dominates **TPOT/ITL**.
- **TTFT** (time to first token): time from request submission to the first non-empty token. [established] https://docs.nvidia.com/nim/benchmarking/llm/latest/metrics.html
- **TPOT** (time per output token), per request: `(E2E latency − TTFT) / (output_tokens − 1)`. AIPerf (NVIDIA) computes it this way and excludes TTFT; the NVIDIA page treats ITL and TPOT as the same quantity. [established] (same URL)
  - In `vllm bench serve`, TPOT is the per-request value above, averaged over requests.
  - **ITL** in vLLM is the distribution of every gap between streamed chunks, pooled across all requests. Its p99 is therefore sensitive to individual stalls, such as one slow engine step. [unverified: from memory of `vllm/benchmarks/serve.py`; the CLI doc lists the metrics but does not define them, https://docs.vllm.ai/en/latest/cli/bench/serve/]
- **E2EL**: end-to-end latency, i.e. TTFT plus generation time. [established]
- **Goodput (DistServe, OSDI'24)**: the maximum request rate per GPU at which the SLO attainment target holds, e.g. ≥90 % of requests meet both the TTFT and the TPOT SLO. The abstract says: "maximum rate that can be served within both TTFT and TPOT constraints on each GPU"; DistServe claims "7.4x more requests or 12.6x tighter SLO". [research] https://arxiv.org/abs/2401.09670
  - **vLLM's `--goodput ttft:X tpot:Y e2el:Z`** is a different, per-run definition: requests per second whose metrics all meet the given SLOs (ms). It is not the "max rate at X % attainment" search. [established] https://docs.vllm.ai/en/latest/cli/bench/serve/
- **Continuous (iteration-level) batching**: the batch is re-formed at every model step, so requests join and leave between steps. Introduced by Orca (OSDI'22). [research → now established everywhere] https://www.usenix.org/conference/osdi22/presentation/yu

---

## 1. vLLM (V1 engine)

Primary sources:
- V1 alpha blog, 2025-01-27: https://vllm.ai/blog/2025-01-27-v1-alpha-release
- Architecture overview: https://docs.vllm.ai/en/latest/design/arch_overview.html
- Optimization guide: https://docs.vllm.ai/en/latest/configuration/optimization.html
- SchedulerConfig API: https://docs.vllm.ai/en/latest/api/vllm/config/scheduler/
- Source: https://github.com/vllm-project/vllm/blob/main/vllm/v1/engine/core.py and `vllm/v1/core/sched/scheduler.py`
- PagedAttention paper (SOSP'23): https://arxiv.org/abs/2309.06180

### 1.1 Process and thread layout

**Processes.** The count is `A + DP + N (+1 if DP>1)`: A API servers, DP engine cores, N GPU workers, plus a DP coordinator. [established] (arch_overview)
- **API server process.** Runs HTTP (OpenAI API, uvicorn/asyncio), tokenization, multimodal loading and output streaming.
  - Media loading uses a thread pool, `VLLM_MEDIA_LOADING_THREAD_COUNT` (default 8).
  - Scale it out with `--api-server-count`.
  - In V1, detokenization also runs in the front end, in the `OutputProcessor` of `AsyncLLM`. [established for tokenization and streaming per arch_overview; detokenizer placement unverified, from source memory]
- **EngineCore process**, one per DP rank. Process title `EngineCore` or `EngineCore_DP{rank}`. It runs the scheduler and the KV cache manager, and it drives the workers. [established] (core.py)
- **GPU worker processes**, one per GPU.
  - With world_size == 1, `distributed_executor_backend` defaults to `"uni"`, so the worker runs inside the EngineCore process.
  - With world_size > 1 it defaults to `"mp"`. [established] https://docs.vllm.ai/en/latest/api/vllm/config/parallel/
  - **On our single 2080 Ti this means two main processes: API server and EngineCore+worker.**
- **IPC.** ZMQ between API servers and engine cores, in a many-to-many topology. Multi-GPU workers receive per-step "incremental updates" over a shared-memory broadcast queue. [established] (blog, arch_overview)

**Threads inside EngineCoreProc** (core.py, main, 2026-11) [established]:
- `input_thread` (`process_input_sockets`, daemon). Decodes ZMQ frames into `input_queue`. ABORTs go to both `aborts_queue` and `input_queue`.
- `output_thread` (`process_output_sockets`, daemon). Serializes `output_queue` and sends it over ZMQ. The code comment says these IO threads "overlap ZMQ socket IO with GPU since they release the GIL."
- The main thread runs `run_busy_loop()`: `_process_input_queue()`, then `_process_engine_step()`, which calls `step_fn` and puts results on `output_queue`.
  - When there is no work, it **blocks** on `input_queue.get` rather than spinning.
  - While a step is in flight, `_wait_for_output` polls the input queue for up to `_INPUT_SPIN_DURATION_S = 1.0` s.
- The threads have no explicit names: all of them show the process comm. The 2026 co-location paper refers to the thread as `VLLM::EngineCore` (§9).
- The startup heap is frozen (`freeze_gc_heap()`) to reduce Python GC pauses.
- No CPU affinity is set by default. With `--numa-bind`, affinity is logged and workers are bound to their GPU's NUMA node.

**Other threads in the same processes** [unverified, general PyTorch/CUDA/HF knowledge]:
- PyTorch intra-op OpenMP pool and inter-op pool.
- CUDA driver threads (event handler, etc.).
- The HF `tokenizers` Rust rayon pool, which by default uses one thread per core in the API server. The 2603.22774 paper flags this: "tokenizer spawns more threads than the remaining cores".
- At startup, torch.compile/Triton compile workers. These have no steady-state cost.

**Official CPU sizing guidance** [established] (optimization guide):
- Minimum `2 + N` physical cores, i.e. `2×(2+N)` vCPUs with SMT.
- The guide says: "fewer cores than processes causes contention … The engine core busy loop is especially sensitive." Under-provisioning hurts input processing, scheduling latency and output processing, and "if GPU utilization is low, CPU contention may be the cause."

### 1.2 Why V1: CPU overhead was the motivation

- V0 rebuilt model inputs and metadata every step. V1 keeps a **persistent batch**: it caches input tensors, applies diffs, and uses NumPy instead of Python loops. [established] (blog)
- Quote from the blog: "For Llama-8B on H100, execution time on the GPU is as low as ~5ms". Scheduling, input preparation, detokenization and streaming become a large share of that, which is why the scheduler and executor were moved into an isolated busy loop. [established]
- The v0.6.0 perf post (Sept 2024) said only **38 %** of time was spent in GPU execution for Llama-8B on H100. It introduced multi-step scheduling and asynchronous output processing. [established] https://vllm.ai/blog/perf-update
- V1 claimed up to 1.7× throughput over V0. [established/claim] (blog)

### 1.3 Admission and batch construction

- The unified scheduler has no prefill/decode phase distinction. Each step's decision is a map `{request_id: num_tokens}`. One token budget covers chunked prefill, prefix caching and speculative decoding. [established] (blog)
- `schedule()` order [established] (scheduler.py main):
  1. RUNNING requests first: decodes and in-progress chunked prefills.
  2. WAITING requests, **only if nothing was preempted this step**.
  - Budgets: `token_budget = max_num_scheduled_tokens` (= `max_num_batched_tokens`) and an encoder compute budget. Draft tokens are subtracted for spec decoding.
- Defaults (SchedulerConfig) [established]:
  - `max_num_batched_tokens=2048` and `max_num_seqs=128`. These are the class defaults; the usage-context defaults for `vllm serve` on large GPUs can be higher [unverified].
  - `enable_chunked_prefill=True`, `long_prefill_token_threshold=0` (no cap), `policy='fcfs'` | `'priority'`, `async_scheduling=None` (auto), `stream_interval=1`, `scheduler_cls` pluggable (default `vllm.v1.core.sched.scheduler.Scheduler`).
- Tuning guidance [established] (optimization guide):
  - Smaller `max_num_batched_tokens` (e.g. 2048) means better ITL; larger means better TTFT.
  - Use more than 8192 for throughput on small models.
  - Decodes are batched first and prefills fill the remaining budget. This is Sarathi-style stall-free batching.
- **Admission control.** There is no SLO-aware admission. Requests queue until KV blocks and budget allow. `max_num_seqs` caps concurrency. [established by absence in docs; unverified that no SLO-admission plugin exists]
- The **pluggable `scheduler_cls`** is the hook for request-scheduling research in vLLM. [established]

### 1.4 KV cache management

- **PagedAttention.** The KV cache is stored in fixed-size blocks, with a block table per request, so near-zero fragmentation. [research→established] https://arxiv.org/abs/2309.06180
- **Prefix caching** [established] (blog): on by default in V1.
  - Hash-based: block hash = f(parent hash, tokens, extra keys such as image hashes and LoRA).
  - LRU eviction through a constant-time free-block queue: a doubly linked list in `vllm/v1/core/block_pool.py` / `kv_cache_utils.py` [file names unverified].
  - Claim: "<1% decrease in throughput even when the cache hit rate is 0%".
- **KV connectors** (`--kv-transfer-config`) [established] (scheduler.py):
  - The scheduler calls `connector.get_num_new_matched_tokens()`. Async loads put a request in `WAITING_FOR_REMOTE_KVS`, capped by `max_async_kv_loads_per_step` and `max_num_inflight_kv_loads`.
  - This interface carries P/D disaggregation (NIXL connector) and offload (LMCache, native CPU offload). Exact offload flag names vary by version [unverified].

### 1.5 Preemption and priority

- **Default preemption mode in V1 is RECOMPUTE.** Blocks are freed, `num_computed_tokens=0`, and the request is prepended to the waiting queue. Swap-to-CPU is not the default. [established] (optimization guide, scheduler.py `_preempt_request`)
- Victim selection [established] (scheduler.py):
  - Under `policy=priority`, the running request with the largest `(priority, arrival_time)`, i.e. the lowest priority, latest arrival.
  - Otherwise `self.running[-1]`, the most recently added request.
- Priority scheduling: `--scheduling-policy priority`, with a per-request `priority` field (lower value = more urgent). Ties are broken by arrival time. [established] (SchedulerConfig)
  - No fairness (VTC-style) or anti-starvation aging is documented. [unverified by absence]
- Preemptions are counted in Prometheus metrics. Docs advise raising `gpu_memory_utilization` or lowering `max_num_seqs` / `max_num_batched_tokens` to avoid them. [established]

### 1.6 Feeding the GPU

- **Piecewise CUDA graphs and torch.compile** [established] (blog).
  - Attention stays outside the graph; the other pieces are captured for a set of batch sizes.
  - Decode batches are padded up to the nearest captured size.
  - Full CUDA graphs exist for some attention backends [unverified for Turing backends].
- **Async scheduling** [established, secondary source]:
  - Introduced as `--async-scheduling` (opt-in, v0.11 era).
  - Release notes say it is **on by default since v0.14.0**, disabled with `--no-async-scheduling`. It excluded PP, the CPU backend and non-MTP/EAGLE spec decoding at first.
  - Since v0.19.0 it is "zero-bubble" with spec decoding.
  - Source: https://newreleases.io/project/github/vllm-project/vllm/release/v0.14.0 (mirror of the GitHub release notes; confirm on GitHub).
- Mechanism:
  - The engine core keeps a batch queue (`max_concurrent_batches`, `step_with_batch_queue`) and schedules step N+1 while step N runs on the GPU.
  - Sampled token ids stay on the GPU for the next step's input. D2H copies go on a separate stream.
  - A "deferred step" exists when sampling must wait for prior outputs. [established] (core.py)
- **Sync points per step (synchronous mode)** [established/derived from the step structure]:
  1. schedule (Python, CPU)
  2. prepare inputs (NumPy, pinned H2D copies)
  3. launch graph or kernels
  4. sample
  5. **D2H copy of sampled ids (blocking)**
  6. `update_from_output`, i.e. stop checks and freeing blocks
  7. push to output thread → ZMQ → API server detokenizes and streams
  - In async mode, steps 1–2 for step N+1 overlap with the GPU part of step N. The D2H of step N is still awaited before its outputs are emitted.

### 1.7 Known limitations

- Hardware: CUDA wheels need compute capability ≥ 7.5 ("T4, RTX20xx, …"). Default wheels are CUDA 12.9; 12.8 and 13.2 are also published. [established] https://docs.vllm.ai/en/latest/getting_started/installation/gpu/
  - The V1 alpha initially supported only Ampere+ [established] (blog). Turing is supported now through non-FA backends (see §11).
- With `--api-server-count` > 1, the IPC cache is disabled. [established]

---

## 2. SGLang

Primary sources:
- SGLang paper (RadixAttention; NeurIPS'24): https://arxiv.org/abs/2312.07104
- v0.4 blog (zero-overhead scheduler), 2024-12-04: https://lmsys.org/blog/2024-12-04-sglang-v0-4/
- Server args: https://docs.sglang.io/advanced_features/server_arguments.html
- Source: https://github.com/sgl-project/sglang/blob/main/python/sglang/srt/managers/scheduler.py

### 2.1 Processes and threads

Processes [established in source layout (`srt/entrypoints/engine.py`, `managers/tokenizer_manager.py`, `scheduler.py`, `detokenizer_manager.py`); details unverified]:
- **Main process**: HTTP server (FastAPI/uvicorn) plus `TokenizerManager` (asyncio). `--tokenizer-worker-num` (default 1) adds tokenizer workers. [established, server args]
- **Scheduler process**, one per TP rank. It owns the batch policy, the radix cache and the `TpModelWorker`, and runs the model in-process.
- **DetokenizerManager process.**
- ZMQ IPC between all three.

Scheduler behaviour:
- **Idle**: the scheduler "spins on_idle without sleeping" unless `--sleep-on-idle` is set. That flag is documented as "Reduces CPU usage while SGLang is idle". So **an idle SGLang scheduler busy-polls a core by default**. [established] (scheduler.py comment `LOAD_STALL_REFRESH_S`, server args)
- **GC**: `GCFreezer` and `freeze_gc` are used. Helpers `set_gpu_proc_affinity` and `numa_bind_to_node` exist (call sites not verified). [established for existence]

### 2.2 Overlap ("zero-overhead") scheduler

- Enabled by default since v0.4 and turned off with `--disable-overlap-schedule`. The v0.4 blog called the flag `--disable-overlap`. [established] (blog, server args)
- What runs one batch ahead on the CPU while the GPU computes: batch scheduling, memory allocation and prefix matching (radix ops). Dependencies are resolved through "future tokens". The idea is credited to NanoFlow. [established]
- Claims [established/claim]:
  - Nsight showed no GPU idle across 5 decode batches with the Triton backend.
  - 1.1× over v0.3, with the largest gains on small models and large TP.
- Current code (main, 2026-11) [established]:
  - `event_loop_overlap` keeps a `result_queue` and launches batch N before processing batch N−1's results (`pop_and_process`).
  - A `future_map` relays decode input ids between batches.
  - Overlap is skipped when `grammar_needs_sync()` or `SGLANG_DISABLE_OVERLAP_AFTER_PREFILL` applies.
  - `event_loop_normal` is the serial version.
- NanoFlow (OSDI'25) does intra-device overlap of compute, memory and network ops via nano-batches. [research] https://arxiv.org/abs/2408.12757

### 2.3 Batching, admission, policies

- `--schedule-policy` (default `fcfs`). Options: `lpm` (longest prefix match), `random`, `fcfs`, `dfs-weight`, `lof` (longest output first), `priority`, `routing-key`, `uniboost`. [established] (server args)
  - LPM is cache-aware: it reorders the waiting queue to maximize radix hits.
  - The paper notes that cache-aware ordering can starve requests. Implementations fall back to FCFS when the queue is long because prefix matching is expensive. [research for the starvation point; fallback threshold unverified]
- `--chunked-prefill-size` (None = auto, −1 disables), `--max-prefill-tokens 16384`, `--enable-mixed-chunk` (mixes decode with a prefill chunk in one batch), and `prefill_decode_interval` (defer prefill to protect decode when the running batch is large). [established]
- `--schedule-conservativeness 1.0` scales the estimated future token usage (`new_token_ratio`) used for admission. When decode runs out of KV, the scheduler **retracts** decode requests back to the queue (recompute). [established for the flag; retract mechanism established in code: `retract_all`, retract tests]

### 2.4 KV cache: RadixAttention, eviction, HiCache

- **RadixAttention**: a radix tree over token sequences mapping to KV pages, with automatic prefix sharing across requests. [research→established] https://arxiv.org/abs/2312.07104
- `--radix-eviction-policy` (default `lru`): `lru`, `lfu`, `slru`, `priority`, `tlru`, `joint_lru`, `state_cost`. [established]
- `--enable-hierarchical-cache` (`--enable-hicache`): spill radix nodes to host RAM and optionally to storage backends. [established flag; backend list unverified]
- Cache-aware router `sglang-router` (Rust) for DP: an approximate radix tree per worker. Claims up to 1.9× throughput and 3.8× hit rate. [established] (v0.4 blog)
- P/D disaggregation via `--disaggregation-mode prefill|decode`, with Mooncake/NIXL transfer backends. [established flag; backends unverified]

### 2.5 Priority and preemption

- `--enable-priority-scheduling` (default off). With it, a higher priority integer is scheduled first.
- `--priority-scheduling-preemption-threshold 10`: the minimum priority gap needed to preempt running requests.
- `--disable-priority-preemption`.
- [established] (server args)

---

## 3. NVIDIA Dynamo

Source: https://docs.nvidia.com/dynamo/latest/design-docs/overall-architecture (and v1.2.1 and v1.3.0 variants; docs.dynamo.nvidia.com v1.4.0). [established]

- Dynamo is a **datacenter orchestration layer above an engine**. Backends are vLLM, SGLang and TensorRT-LLM. Its components are written in Rust and Python. [established; Rust core unverified in this read]
- **Frontend + Router.** The OpenAI-compatible frontend forwards to a router that "selects workers based on load and KV overlap" (KV-aware routing). In v1.2.x, routing could live in a Gateway API Endpoint Picker. [established]
- **Disaggregated flow:**
  1. The router picks a prefill worker.
  2. Prefill returns KV transfer metadata.
  3. The router picks a decode worker.
  4. Decode pulls the KV via **NIXL** (GPU-direct transfer library) and streams tokens back. [established]
- **Planner**: a metrics-driven loop that computes prefill/decode replica scaling targets. Strategies are throughput-based or load-based. [established]
- **KVBM** (KV Block Manager): block reuse, eviction and offload/recall across tiers (GPU HBM → host DRAM → SSD/remote). [established]
- **Relevance to us**: little on one GPU. Dynamo's value is in multi-node routing, disaggregation and scaling. The request-scheduling ideas (KV-aware routing, planner) can be studied in simulation. [derived]

---

## 4. llama.cpp (llama-server) — GPU and CPU

Sources:
- https://github.com/ggml-org/llama.cpp/blob/master/tools/server/README.md
- https://github.com/ggml-org/llama.cpp/blob/master/ggml/src/ggml-cpu/ggml-cpu.c
- https://github.com/ggml-org/llama.cpp/blob/master/ggml/CMakeLists.txt
- Threadpool PR #8672 "Threadpool: take 2" and follow-ups #9461, #9598, #11736.

### 4.1 Server request scheduling

- **Slots**: `-np/--parallel N` server slots (default −1 = auto). Each slot holds one request. [established]
  - **Continuous batching** `-cb` is on by default. One main loop (`update_slots`) builds a single `llama_batch` from the decode tokens of all active slots plus prompt chunks. [established flag; loop structure unverified]
- **Batch sizes**: `-b` logical batch (default 2048), `-ub` physical micro-batch (default 512). Prompt processing is chunked by these. [established]
- **KV**:
  - `-kvu/--kv-unified`: one KV buffer shared by all sequences (default on when slots=auto).
  - `--cache-reuse N`: KV shifting to reuse chunks.
  - `-sps`: slot prompt similarity for reusing a slot's cached prefix.
  - `-cram/--cache-ram` (default 8192 MiB): host RAM prompt cache.
  - [established]
- **No priority or preemption** in the server: tasks are queued FIFO to free slots. [unverified by absence]
- HTTP threads: `--threads-http N`. [established]
- Ollama wraps llama.cpp (plus its own newer engine). It adds `OLLAMA_NUM_PARALLEL`, `OLLAMA_MAX_QUEUE` and `OLLAMA_MAX_LOADED_MODELS`; a request queue sits in front of per-model runners. [unverified, from memory of Ollama FAQ]

### 4.2 CPU threading model (what we can test on CPU)

**Build mode matters.** `option(GGML_OPENMP "ggml: use OpenMP" ON)`: OpenMP is on by default. [established] (ggml/CMakeLists.txt)
- **OpenMP path** [established] (ggml-cpu.c):
  - `#pragma omp parallel num_threads(n_threads)`; each OMP thread runs `ggml_graph_compute_thread`.
  - The barrier is `#pragma omp barrier`, so the wait behaviour is **libgomp's**: spin for `GOMP_SPINCOUNT` iterations, then futex.
  - Per libgomp docs, the default spin count is 300 000 when `OMP_WAIT_POLICY` is unset, 30 billion with ACTIVE, and 0 with PASSIVE. It is reduced (to 1000) when there are more threads than available CPUs. [unverified, from memory of https://gcc.gnu.org/onlinedocs/libgomp/GOMP_005fSPINCOUNT.html]
  - Whether `--poll` and `--cpu-mask` take effect in an OpenMP build was not verified. **For controlled experiments, build with `-DGGML_OPENMP=OFF`** so the ggml threadpool and its knobs apply.
- **ggml threadpool path** (`GGML_OPENMP=OFF`) [established] (ggml-cpu.c):
  - Thread 0 is the calling thread, and it does real work. Workers 1..n−1 run `ggml_graph_compute_secondary_thread`.
  - A graph is kicked off by `ggml_graph_compute_kickoff`: mutex, bump `n_graph` (thread count packed in the low bits), then `cond_broadcast`.
  - **Waiting for work**:
    - First `ggml_graph_compute_poll_for_work` spins `n_rounds = 1024*128*poll` iterations of `ggml_thread_cpu_relax()` (`_mm_pause` on x86).
    - `--poll` defaults to **50**, so ~6.5 M pause iterations, and the range is 0–100.
    - Then the thread falls back to `pthread_cond_wait`. Only the first `n_threads` workers take a graph.
  - **`ggml_barrier`** is a pure spin on atomics:
    - Each thread `fetch_add`s `n_barrier`; the last arrival bumps `n_barrier_passed`.
    - The others spin on `n_barrier_passed` with `_mm_pause`. There is **no `sched_yield` and no sleep** (#8672 removed `sched_yield`).
    - The counters sit on separate cache lines (#9598).
  - **A barrier follows every executed graph node** (`if (node_n + 1 < n_nodes) ggml_barrier(...)`).
  - **Work split**: heavy ops (MUL_MAT, ROPE, …) use all threads.
    - The matmul is chunked (16, or 64 for vectors) and threads claim chunks from a shared atomic `current_chunk`. This is dynamic load balancing, but it is **not** work stealing.
    - With NUMA active, or fewer than `4×nth` chunks, it falls back to one chunk per thread, i.e. a static split.
- **Consequence for preemption** [derived; not measured]:
  - Every node ends in a full spin barrier. If one of the N compute threads is preempted for a scheduler slice, the other N−1 spin (burning their CPUs) until it is rescheduled.
  - The step time then becomes roughly the work time plus the longest preemption across all threads, for every node.
  - Dynamic chunking softens straggling inside a matmul, since the other threads take the remaining chunks. It cannot help if the preempted thread already holds a chunk, and it cannot help at the barrier itself.
  - Spinning waiters also look like CPU hogs to the OS scheduler, which can deprioritize them relative to sleepers.
  - With OpenMP and oversubscription, libgomp's reduced spin count turns waits into futex sleeps, which means wakeup latency.
- **Knobs** [established] (server README; same flags in llama-cli and llama-bench):
  - `-t/--threads` (generation) and `-tb/--threads-batch` (prompt processing).
  - `-C/--cpu-mask`, `-Cr/--cpu-range`, `--cpu-strict 0|1`, and the batch variants `-Cb`, `--poll-batch`.
  - `--poll 0..100` (default 50).
  - `--prio -1..3`.
  - `--numa distribute|isolate|numactl`.
- **`--prio` mapping on Linux** [established] (ggml-cpu.c `ggml_thread_apply_priority`):
  - LOW → `SCHED_BATCH`; NORMAL → inherited.
  - **MEDIUM/HIGH/REALTIME → `SCHED_FIFO` priorities 40/80/90.**
  - Important for sched_ext: FIFO threads belong to the RT class, which is above SCHED_EXT. A sched_ext scheduler never schedules them, and they can starve ext tasks. Use `--prio 0` for sched_ext experiments.
- **Affinity**: `pthread_setaffinity_np` per worker from the mask. [established]
- **NUMA** [established]: `ggml_numa_init` warns if `numa_balancing` is on.
  - DISTRIBUTE: thread i → node i % n_nodes. ISOLATE: the current node. NUMACTL: the inherited cpuset.
  - The 3900X is one NUMA node by default (2 CCDs, 4 CCX). `--numa` is therefore mostly irrelevant, while **CCX/L3 placement** matters. [derived]
- Known bugs: hangs in `ggml_barrier` with heterogeneous backends (#17515) and a race fix (#11736). [established, issue tracker]
- **Rule of thumb** in the community: threads = physical cores. SMT siblings and oversubscription hurt because of the spin barriers. [unverified, community practice]

### 4.3 llama.cpp on GPU

- With `-ngl all`, CPU compute threads are mostly idle during decode. The main thread enqueues CUDA kernels.
- `GGML_CUDA_GRAPHS` CMake default reads OFF in `ggml/CMakeLists.txt`. The CUDA backend may set its own default; graphs were enabled for batch-size-1 decode in 2024. [unverified]
- **Flash attention on Turing**: llama.cpp has MMA-PTX FlashAttention kernels for compute capability ≥ 7.5 ("new MMA" is defined from the Turing threshold), plus Turing-specific tiling (#13435). Volta uses WMMA; Pascal uses the vec kernel. So `-fa on` works on the 2080 Ti. [established, source via mirrors] https://github.com/ggml-org/llama.cpp/pull/13435, #11583

---

## 5. TensorRT-LLM, TGI, Ollama

- **TensorRT-LLM** [unverified details, from memory of NVIDIA docs]:
  - In-flight batching (= continuous).
  - `CapacitySchedulerPolicy`: `GUARANTEED_NO_EVICT` (default; admit only if the KV for the full output is guaranteed), `MAX_UTILIZATION` (admit aggressively, pause/evict), `STATIC_BATCH`.
  - Paged KV with block reuse and host offload, and priority-based KV eviction.
  - The PyTorch backend (default since 1.0) has an overlap scheduler.
  - The 2603.22774 paper inspected the TRT-LLM v1.3.0 control path (§9).
  - **Turing support in current TRT-LLM releases is doubtful (Ampere+ in recent support matrices)** [unverified]. Treat it as not usable on the 2080 Ti.
- **TGI** (Hugging Face) [unverified]: Rust router with continuous batching and a token budget (`--max-batch-total-tokens`, `--waiting-served-ratio`). HF reportedly moved TGI to maintenance mode in late 2025 and recommends vLLM/SGLang.
- **Ollama**: see §4.1. It is single-node, with FIFO queues per model.

---

## 5b. ZML (zml/zml) and ZML LLMD


**What was read:**
- https://zml.ai/llmd/ and secondary press.
- **I did not fetch a newer upstream, and I built nothing.**

### Open-source ZML framework [established, local source read]

- Built with Zig + MLIR + Bazel. Models are written in Zig, lowered to StableHLO and compiled by **XLA through PJRT plugins**: CPU, CUDA, ROCm, TPU, Neuron, Metal.
- Attention backends: `stablehlo` (portable), CuTe flash attention (CUDA **cc ≥ 8.0**), NKI and Metal (`examples/llm/README.md`, `zml/attention/attention.zig`). On the 2080 Ti only `stablehlo` attention applies.
- **`//examples/llm` is a single-sequence generator, not a server** (`examples/llm/models/llama/{inference,session}.zig`):
  - Two AOT-compiled executables: `prefill` with a static shape `[seqlen]` (default 2048, zero-padded) and `decode` with shape `[1]`.
  - A **contiguous static KV cache** `[layer, k=seqlen, h, hd]`: no paging, no batching, no prefix cache, no preemption.
  - Top-k sampling (`--topk`, default 4) and the RNG run **inside the compiled graph**.
- The decode loop (`runDecode`) is fully serial on one host thread:
  1. EOS check
  2. incremental detokenize and `stdout.flush()`
  3. `inference.run(decode)`
  4. **`current_token_buffer.getValue(u32)`: a blocking D2H copy every token**
  - So each token's host work (detokenize, write, launch) sits on the critical path between GPU steps, with no overlap. This is the "synchronous engine loop" baseline that vLLM V1 async scheduling and the SGLang overlap scheduler remove.
- The repo also contains **paged-attention kernels**: `zml/kernels/paged_attention/{stablehlo,cute/sm10x,cute/sm120,mosaic_tpu/ragged_attention}`. These are presumably used by LLMD [inference, unverified]. There is no CuTe paged kernel for sm75.
- CPU threading for the XLA CPU PJRT backend comes from XLA's runtime: an Eigen / `tsl::thread::ThreadPool` intra-op pool, roughly one thread per core, with spin-then-block waits. [unverified for the exact sizing and spin policy; check XLA `cpu_client` options and `XLA_FLAGS` such as `--xla_cpu_multi_thread_eigen`]
  - ZML itself only appends `--xla_gpu_cuda_data_dir` to `XLA_FLAGS` on CUDA (`platforms/cuda/cuda.zig`).

### ZML LLMD (the inference server) [established existence; internals unknown]

- Released 2026-07-08 as an **alpha / "technical preview, not intended for production"**. It is **free but closed source**, distributed as Docker images, e.g. `zmlai/llmd:cuda` (1.7 GB), and via Homebrew for Metal. https://zml.ai/llmd/, https://hub.docker.com/r/zmlai/llmd
- Advertised features:
  - OpenAI-compatible API
  - continuous batching
  - paged attention
  - prefix caching
  - tensor-parallel sharding
  - tool calling
  - Prometheus `/metrics`
  - DFlash speculative decoding for Gemma 4, with a claimed "10x" and no methodology
  - Models load directly from `hf://`, `s3://` or `gs://`.
  - Source: https://zml.ai/llmd/ [established as vendor claims]
- **Not documented**: scheduler design, batch/KV flags, process/thread layout, and supported GPU generations. **Turing support is unknown**; the CuTe kernels need sm80+, so on the 2080 Ti it would depend on the stablehlo paged path [unverified].
- Because it is closed source, LLMD can be studied as a **black box for axis A**: thread layout via `/proc/<pid>/task/*/comm`, and runqueue waits per thread under contention. It is not usable for axis B request-scheduling research, because its scheduler cannot be modified.

---

## 6. Research systems on request scheduling

| System | Venue / ID | Key idea | Tag |
|---|---|---|---|
| Orca | OSDI'22, https://www.usenix.org/conference/osdi22/presentation/yu | Iteration-level scheduling, selective batching | [research→established] |
| vLLM / PagedAttention | SOSP'23, https://arxiv.org/abs/2309.06180 | Paged KV, block sharing, preemption by recompute or swap | [research→established] |
| SGLang | NeurIPS'24, https://arxiv.org/abs/2312.07104 | RadixAttention, cache-aware (LPM) scheduling | [research→established] |
| Sarathi-Serve | OSDI'24, https://arxiv.org/abs/2403.02310 | Chunked prefill plus **stall-free batching**: decodes are never paused for prefills. Mistral-7B/A100: 2.6× capacity under tail-latency SLO; Falcon-180B up to 5.6× | [research; adopted in vLLM/SGLang] |
| DistServe | OSDI'24, https://arxiv.org/abs/2401.09670 | Prefill/decode **disaggregation** on separate GPUs, per-phase parallelism, goodput metric; 7.4× rate / 12.6× tighter SLO | [research; adopted by Dynamo, SGLang, vLLM connectors] |
| Splitwise | ISCA'24, https://arxiv.org/abs/2311.18677 | Phase splitting across heterogeneous machines | [research] |
| TetriInfer | https://arxiv.org/abs/2401.11181 | Disaggregation plus length-prediction-based scheduling | [research] |
| Llumnix | OSDI'24, https://arxiv.org/abs/2406.03243 | **Live migration** of requests (and KV) across instances for load balancing, de-fragmentation and priority | [research] |
| Mooncake | FAST'25, https://arxiv.org/abs/2407.00079 | KVCache-centric disaggregated architecture (Kimi). Prediction-based **early rejection** under overload; transfer engine reused by SGLang/vLLM | [research; components established] |
| FastServe | https://arxiv.org/abs/2305.05920 | Preemptive **skip-join MLFQ** at token granularity to cut head-of-line blocking | [research] |
| VTC (fair serving) | OSDI'24, https://arxiv.org/abs/2401.00588 | Virtual Token Counter: per-client fairness over weighted prefill/decode tokens | [research] |
| Andes | https://arxiv.org/abs/2404.16283 | QoE-aware token-level preemptive scheduling | [research] |
| Learning-to-rank scheduling | NeurIPS'24, https://arxiv.org/abs/2408.15792 | Approximate SJF using a learned output-length ranker | [research] |
| NanoFlow | OSDI'25, https://arxiv.org/abs/2408.12757 | Intra-device op overlap; inspired SGLang's overlap scheduler | [research] |
| Vidur | MLSys'24, https://arxiv.org/abs/2405.05465 | **Simulator** for LLM serving: profiles operators once and simulates schedulers and configs | [research; open source microsoft/vidur] |
| Blink | https://arxiv.org/abs/2604.07609 | "CPU-free" serving: control plane moved to GPU plus SmartNIC; reports TTFT inflation 0.92–1.14× under CPU contention vs isolation | [research] |

Recurring themes:
1. Chunked prefill plus decode-first ordering is the industry default for TPOT protection.
2. Disaggregation trades interconnect bandwidth for phase isolation.
3. Output length is unknown, so SJF-like policies need predictors.
4. KV memory is the admission resource, and preemption by recompute is the default safety valve.
5. Fairness and SLO-aware admission are mostly still research, outside mainline engines. [derived]

---

## 7. Preemption, priority and fairness: comparison

| Engine | Default policy | Priority | Preemption | Fairness |
|---|---|---|---|---|
| vLLM V1 | FCFS | `--scheduling-policy priority` (lower = sooner) | Recompute; victim = lowest priority / last added | None built in |
| SGLang | FCFS (LPM optional) | `--enable-priority-scheduling`, threshold 10 | Retract (recompute) on KV pressure; priority preemption | None built in; LPM can starve |
| TRT-LLM | GUARANTEED_NO_EVICT | Request priority (KV eviction priority) | Pause/evict under MAX_UTILIZATION | [unverified] |
| llama.cpp | FIFO to slots | None | None (context shift only) | None |
| Research | — | — | Llumnix migration; FastServe MLFQ; Andes | VTC |

---

## 8. CPU threads on the critical path: summary per engine (single GPU)

| Engine | Process/thread | Role per step | Wait style |
|---|---|---|---|
| vLLM | EngineCore main thread (busy loop) | schedule → prepare inputs → launch → sample → D2H → update | Blocks on queue when idle; tight loop when busy |
| vLLM | EngineCore input/output threads | ZMQ recv/send, msgspec (de)serialization | Blocking IO (GIL released) |
| vLLM | API server asyncio thread | HTTP, tokenization, detokenization, SSE | asyncio |
| vLLM | HF tokenizer rayon pool | Batch tokenization (long prompts) | Spin/park pool [unverified] |
| SGLang | Scheduler process (per TP rank) | Schedule, radix ops, launch, overlap loop | **Spins when idle** unless `--sleep-on-idle` |
| SGLang | TokenizerManager (main process) | HTTP + tokenize | asyncio |
| SGLang | DetokenizerManager process | Detokenize, stream | ZMQ blocking |
| llama.cpp (GPU) | Main thread (`update_slots`) | Batch build, kernel launch, sampling | — |
| llama.cpp (CPU) | N compute threads | Graph nodes with a barrier after each | **Spin barrier**; poll 50 then condvar |

---

## 9. Published work: OS CPU scheduler and CPU contention vs LLM serving

1. **Chung, Jia, Jezghani, Kim, "Characterizing CPU-Induced Slowdowns in Multi-GPU LLM Inference"** — arXiv 2603.22774 v3 (2026-08-27), accepted IISWC 2026. [research] https://arxiv.org/abs/2603.22774
   - Setup: vLLM v0.21.0 (V1) on 8× H100/H200/RTX Pro 6000, SMT off, TP=4/8. CPU was limited by affinity to #GPUs+1 … 8×#GPUs cores.
   - Findings: **giving enough CPU cut long-context TTFT 1.47–7.11×** (v1 reported 1.36–5.40×). At #GPUs+2 cores, TTFT was still 2.63× (geomean) above the CPU-abundant setup.
   - Mechanisms:
     - HF tokenizer threads compete with engine processes; tokenization can be ~80 % of TTFT for long sequences.
     - Late kernel launches on one rank make the others busy-wait at NCCL collectives (collective time 3.47×).
     - **The shm-broadcast engine→worker queue busy-waits without yielding.** Under CPU scarcity this delays readers and stalls the writer. Worker-side dequeue was 91–96 % of p99 per-step CPU time (mean per-step CPU time 2–16 ms → 46–73 ms).
     - CUDA graphs still need a CPU launch every decode step.
   - Not covered: TPOT, and OS scheduler policy (CFS/EEVDF are not analysed).
2. **Cheng et al., "Measurement-Driven Diagnosis and Mitigation of Host-CPU Co-location Interference in Single-GPU LLM Serving on a Multi-GPU Server" (CoTail)** — arXiv 2609.05425 (2026-05-26). [research] https://arxiv.org/abs/2609.05425
   - **This is the closest analogue to our axis A.**
   - Setup: vLLM 0.13.0 (and SGLang 0.5.10.post1) on an RTX 4090, EPYC 7T83, Linux 5.15 (CFS). Model DeepSeek-R1-Distill-Qwen-7B, plus held-out Llama-3.1-8B and Mistral-7B. Co-tenants included nginx and ffmpeg.
   - Unprotected nginx co-location: **throughput −78.8 %, TTFT +429.5 %, TPOT +362.4 %**.
   - The slowdown comes from CPU-side stages *before GPU submission*, not from GPU kernel time. `batch.construct` dominates the high-degradation cases.
   - Protections compared:
     - nice −15
     - cgroup cpu.weight 5000 vs 50
     - **rt: only the `VLLM::EngineCore` / `sglang::EngineCore` thread promoted to SCHED_FIFO 50**
     - NUMA split
     - rt+numa
   - Under nginx, **rt alone brought TPOT to +2.3 % and throughput to −6.8 %**. The NUMA split alone still gave TPOT +262.5 %.
   - Their selector (CoTail) meets the SLO in 12/12 feasible held-out cases, vs 10/12 for always-rt.
   - **Takeaway: protecting one thread (the engine-core loop) recovers almost everything. This is a direct target for a sched_ext policy.**
3. **Gthulhu / eunomia, "When Does CPU Scheduling Help AI Inference?"** — blog, 2026-10-17. [research/blog, vendor-authored] https://eunomia.dev/blog/2026/10/17/gthulhu-vllm-cpu-pressure/
   - Setup: sched_ext (Gthulhu, derived from `scx_bpfland`) vs EEVDF. vLLM, Qwen2.5-0.5B on DGX Spark/GB10, under `stress-ng --cpu 16`.
   - Decode went from ~6.6 tok/s (EEVDF) to ~17.5–21 tok/s, and TTFT from 336 ms to 126–169 ms.
   - A decode-favouring policy **traded TTFT for TPOT**. The authors also state that sched_ext helps only host-side work.
   - Two-node TP=2: static pinning recovered contention losses (17.5 → 22.3 tok/s). Without contention it gave no gain.
   - Large variance; numbers are not reproducible from the post.
4. **vLLM docs**: "The engine core busy loop is especially sensitive" to CPU contention, with a minimum of 2+N physical cores. [established] (§1.1)
5. **vLLM V1 and v0.6 posts, SGLang v0.4**: CPU overhead is the primary motivation for the redesigns, through 38 % GPU time, persistent batch and overlap scheduling. [established] (§1.2, §2.2)
6. **Megakernel / persistent-kernel line**: removes per-kernel launch overhead entirely, e.g. Hazy Research "No Bubbles" Llama-1B megakernel (May 2025) and Mirage MPK. [unverified IDs/URLs; https://hazyresearch.stanford.edu/blog/2025-05-27-no-bubbles]
7. **gpu_ext** (arXiv 2512.12615): eBPF policies for the GPU driver and device side, as the GPU counterpart of sched_ext. [research] https://arxiv.org/abs/2512.12615
8. **SchedCP** (arXiv 2509.01245): LLM agents generating sched_ext policies, i.e. AI *for* the scheduler, not the inverse. [research] https://arxiv.org/abs/2509.01245

Gaps found: no paper evaluates **EEVDF vs a sched_ext policy on a single-GPU engine with a controlled co-runner, reporting TTFT and TPOT separately with per-thread wakeup latency**. None studies llama.cpp's spin barriers under preemption, or CCX/L3 placement on chiplet CPUs. [derived; based on searches on 2026-11-20, not exhaustive]

---

## 10. Benchmark tooling

- **`vllm bench serve`** [established] https://docs.vllm.ai/en/latest/cli/bench/serve/
  - Datasets: `--dataset-name` `sharegpt|burstgpt|random|random-mm|random-rerank|hf|custom|custom_audio|custom_image|prefix_repetition|spec_bench|speed_bench|timed_trace` (default `random`).
  - Arrivals: `--request-rate` (default inf; otherwise Poisson/gamma) and `--burstiness` (1 = Poisson, <1 = burstier). Concurrency: `--max-concurrency`.
  - SLOs and reporting: `--goodput ttft:… tpot:… e2el:…`, `--percentile-metrics ttft,tpot,itl,e2el,…`, `--metric-percentiles 50,90,99`.
  - **`timed_trace` and `burstgpt` allow trace replay.**
  - Also available: `vllm bench latency` and `vllm bench throughput` (offline).
- **SGLang `python -m sglang.bench_serving`** [established, v0.4 blog uses it]:
  - Datasets: `random`, `sharegpt`, `generated-shared-prefix`.
  - Arrival control: `--request-rate`, `--max-concurrency`.
  - Also `bench_one_batch` and `bench_offline_throughput`. [unverified exact flags]
- **NVIDIA AIPerf** (successor of genai-perf, per NIM docs) [established for AIPerf; genai-perf deprecation unverified]. https://docs.nvidia.com/nim/benchmarking/llm/latest/metrics.html
- **`llama-bench`** [established, same flags as §4.2]:
  - Shapes: `-p` prompt tokens, `-n` generated tokens, `-pg` combined.
  - CPU knobs: `-t` thread list, `-C` mask, `--poll`, `--prio`.
  - Run control: `-r` repetitions, `-o json|csv|md`.
  - Reports tok/s with std-dev per configuration. Ideal for CPU-only A/B tests of kernel schedulers.
  - llama-server has `/metrics` (Prometheus) and `/slots`.
- **Datasets**:
  - **ShareGPT** (`ShareGPT_V3_unfiltered_cleaned_split.json`, HF `anon8231489123/ShareGPT_Vicuna_unfiltered`), the de facto default in vLLM and SGLang papers.
  - **BurstGPT** (Azure-derived arrival traces); Azure LLM inference traces 2023/2024 (Splitwise).
  - LMSYS-Chat-1M; arXiv-summarization and LongBench for long prefill; `generated-shared-prefix` / `prefix_repetition` for prefix caching.
  - [established for ShareGPT/BurstGPT usage; trace URLs unverified]

---

## 11. What runs on our RTX 2080 Ti (sm_75, 11 GB, fp16 only)

Hardware constraints [established]:
- No bf16 and no FP8 tensor cores.
- Shared memory per block is 64 KB max on Turing. Some Triton attention kernels for head_dim 512 (Gemma 4) fail: "98304 > 65536". https://discuss.vllm.ai/t/title-outofresources-shared-memory-98304-65536-on-turing-sm75-global-attention-layers-with-head-dim-512/2990
- No `cp.async`, so the Marlin kernels are unavailable.
- Memory bandwidth ~616 GB/s, on PCIe 3.0 x16 (~12–13 GB/s effective); these are spec values. [established for the hardware; bandwidth figures from spec, unverified here]

### Engine status

**vLLM**: supported, with compute capability ≥ 7.5 explicitly listing RTX20xx. [established] https://docs.vllm.ai/en/latest/getting_started/installation/gpu/
- **FLASH_ATTN (FA2) needs ≥ 8.0**, so it is unavailable. Usable backends:
  - **TRITON_ATTN** ("Any", fp16/bf16/fp32)
  - FLEX_ATTENTION ("Any")
  - FLASHINFER_TS ("Any")
  - FlashInfer native requires 8.x–9.x.
  - [established] https://docs.vllm.ai/en/latest/design/attention_backends/
- No Turing priority list is documented. Expect TRITON_ATTN, or force `--attention-backend TRITON_ATTN` (or `VLLM_ATTENTION_BACKEND=TRITON_ATTN` on older versions).
- **Dtype**: bf16 checkpoints must run as `--dtype half`. vLLM auto-downcasts on cc < 8.0 with a warning. [unverified behaviour]
- **Quantization on Turing**: AWQ and GPTQ are supported; Marlin, FP8 W8A8 and FP8 KV compute are not. [established for docs v0.12–0.16] https://docs.vllm.ai/en/v0.16.0/features/quantization/ (GGUF and bitsandbytes probably work, unverified)

**SGLang**: there is no official Turing statement.
- The docs list Triton as a generic CUDA backend and FlashInfer for SM90/100/103 only. A community "2080Ti LLM Toolbox" reports smoke-only runs.
- Plan on `--attention-backend triton --dtype half --disable-cuda-graph` (only if needed), and check that the `sgl-kernel` wheel includes sm_75.
- [unverified] https://docs.sglang.io/advanced_features/attention_backend.html, https://github.com/weicj/2080Ti-LLM-Toolbox

**llama.cpp**: fully supported. CUDA build with `-DCMAKE_CUDA_ARCHITECTURES=75`; MMA FlashAttention on Turing. GGUF quants (Q4_K_M, Q8_0) avoid the fp16/bf16 issue. [established] (§4.3)

**TensorRT-LLM**: assume unsupported on Turing. [unverified]

**Driver**: driver 615.x with CUDA toolkit at /opt/cuda. PyTorch cu12.9/cu13 wheels still ship sm_75. CUDA 13 dropped Maxwell, Pascal and Volta but kept Turing. [unverified: verify with `python -c "import torch;print(torch.cuda.get_arch_list())"`]

### Suggested models with memory estimates (derived)

Formulas:
- KV bytes/token = 2 × layers × kv_heads × head_dim × 2 B (fp16).
- Budget ≈ 11 GB × 0.90 (`gpu_memory_utilization`) ≈ 9.9 GB, minus weights, minus ~0.8–1.5 GB for activations, CUDA graphs and the allocator (rough).

| Model | Weights | KV/token | KV room → tokens | Use |
|---|---|---|---|---|
| **Qwen2.5-0.5B-Instruct** (24 L, 2 KV heads, hd 64) | ~1.0 GB fp16 | 12 KiB | ~7.5 GB → ~650k tokens (capped by `max_num_seqs`) | **CPU-bound regime**: GPU step ~1–2 ms, so CPU overhead dominates, as in vLLM's motivation. Best for showing kernel-scheduler effects on TPOT. Same model as the Gthulhu study |
| **Qwen2.5-1.5B-Instruct** (28 L, 2 KV, hd 128) | ~3.1 GB fp16 | 28 KiB | ~5.5 GB → ~200k tokens | Many concurrent requests: preemption-free batching studies |
| **Llama-3.2-3B-Instruct** (28 L, 8 KV, hd 128) | ~6.4 GB fp16 | 112 KiB | ~2.3 GB → ~20k tokens | Realistic mid-size; KV pressure makes preemption and priority experiments possible at modest concurrency (e.g. 20 × 1k) |
| **Llama-3.1-8B-Instruct AWQ-INT4** (32 L, 8 KV, hd 128) or **Qwen2.5-7B-Instruct-AWQ** (28 L, 4 KV, 56 KiB/token) | ~5.5–5.7 GB | 128 KiB (Llama) / 56 KiB (Qwen) | ~2.7 GB → ~21k tokens (Llama) / ~50k (Qwen) | "Real" 7–8B model; GPU-bound decode |

Notes:
- Decode lower bound ≈ weight bytes / bandwidth. That is ~10 ms per step for Llama-3.2-3B fp16 (6.4 GB / 616 GB/s), ~1.6 ms for the 0.5B model, and ~9 ms for 8B-AWQ. [derived]
- A CPU stall of a few ms in the engine loop is therefore **~20–100 % of a decode step on the small models**, and ~10–30 % on the larger ones.
- Qwen2.5 checkpoints are bf16. fp16 overflow or NaN has been reported for some Qwen sizes, so validate outputs. [unverified]
- Avoid Gemma (head_dim 256/512 Triton shared-memory limits).
- For llama.cpp CPU-only tests: Llama-3.2-3B Q4_K_M (~2.0 GB) or Qwen2.5-1.5B Q4_K_M (~1 GB).
  - Decode on a 3900X with dual-channel DDR4 (~40–50 GB/s) is about 15–25 tok/s for 3B. [derived, unverified]

---

## 12. Implications for a CPU scheduler (axis A)

**Latency-critical threads, in priority order (single GPU):**
1. **vLLM `EngineCore` main thread / SGLang Scheduler process main thread.**
   - It is a serial chain per step: schedule → prepare → launch → sync → update. Any runqueue delay adds directly to the step time, so to **TPOT/ITL for every running request**, and also delays the first token of new ones.
   - Evidence:
     - vLLM docs ("especially sensitive").
     - CoTail: SCHED_FIFO on this one thread took TPOT from +362 % to +2.3 % under nginx co-location.
     - Gthulhu: sched_ext recovered 2.6–3× decode tok/s under stress-ng.
   - Its pattern is CPU-busy bursts with short GPU waits; in synchronous mode it may sleep in `cudaStreamSynchronize` or a D2H wait [unverified spin vs yield mode]. A bpfland-style "frequent waker" heuristic may misclassify it during long busy phases.
2. **EngineCore IO threads (ZMQ in/out)** and the **SGLang DetokenizerManager**: short wake-ups per step.
   - A delay on the output thread delays streaming, so ITL as seen by the client, but not the GPU step.
   - A delay on the input thread delays admission, so TTFT.
3. **API server / TokenizerManager asyncio thread and tokenizer pool**: tokenization and detokenization.
   - Contention here mainly hurts **TTFT**; tokenization is up to ~80 % of TTFT for long contexts in 2603.22774.
   - It hurts ITL only when detokenization or SSE backs up.
   - The HF tokenizers pool can itself oversubscribe cores, so it is a *source* of interference as well as a victim. Set `TOKENIZERS_PARALLELISM` or cap threads.
4. **Multi-GPU only**: workers busy-waiting on the shm broadcast queue and NCCL. **Not applicable to our single GPU** (UniProcExecutor), but relevant to the literature.
5. **llama.cpp CPU compute threads**: gang-like.
   - A spin barrier after every node means **preempting any one thread stalls all of them**. They need co-scheduling (gang/coscheduling semantics) and must not be time-sliced against each other or against SMT siblings.
   - Prefer one thread per physical core within as few CCX as possible, to keep barrier cache-line ping-pong inside one L3.
   - Pure spinners look like CPU hogs to EEVDF and vruntime-based policies.
   - `--prio ≥1` switches to SCHED_FIFO and escapes sched_ext entirely; avoid it in our experiments.
6. **ZML `examples/llm` (GPU)**: one serial host thread per token: detokenize → launch → blocking D2H.
   - Every CPU delay adds directly to TPOT, with no overlap to absorb it. This makes it the cleanest "no-overlap" contrast to vLLM async scheduling.
   - On CPU, the XLA intra-op pool behaves as another gang-like workload. [derived]

**TTFT vs TPOT under CPU contention (plausible, to be measured):**
- **TPOT/ITL** is hurt by delays to the engine-loop thread. The effect is largest when the GPU step is short (small models, small batches), because CPU time per step is a large fraction. Async scheduling (vLLM ≥ 0.14 default) and SGLang overlap hide CPU work only if the CPU work for step N+1 finishes within GPU step N. Under contention it does not finish in time, so overlap collapses back to serial.
- **TTFT** is hurt by tokenizer/API-server delays, input-thread delays, and prefill-chunk scheduling delays. Under prefix-cache hits the GPU prefill is small, so CPU becomes dominant for TTFT (2603.22774's agentic case).
- **Tails**: p99 ITL captures single preemptions of the loop thread, so it is the most sensitive metric for scheduler A/B tests. Report p50/p99 ITL and TPOT, TTFT p50/p99, and goodput at fixed SLOs.
- **Trade-off**: favouring the decode loop over the tokenizer or front end can raise TTFT. Gthulhu policy C showed this. A policy needs a declared SLO target.
- **Topology (3900X)** [derived]:
  - Keep the engine-loop thread, its IO threads and the NVIDIA IRQ/driver threads on one CCX, so they share L3 and Python object caches.
  - Keep co-runners on other CCXs.
  - Avoid the SMT sibling of the loop thread.
  - CCX migrations of a Python-heavy loop thread cost L3 refills of a ~16 MB working set (interpreter plus metadata).
- **Measurable in our sched_ext context**: per-thread runqueue wait (`sched_wakeup` → `sched_switch`) for the EngineCore TID, correlated with per-step time from vLLM step logs and ITL spikes. Here comm-based thread identification is fragile because threads are unnamed, so use TIDs or process titles.

---

## 13. Implications for request-scheduling research on our hardware (axis B)

**Needs the real GPU (feasible on the 2080 Ti):**
- End-to-end validation of a custom vLLM `scheduler_cls` or SGLang policy on 0.5B–3B fp16 or 7–8B AWQ models:
  - priority / SLO-aware admission
  - decode-protecting prefill chunking (`max_num_batched_tokens`, `long_prefill_token_threshold`)
  - preemption victim choice
  - prefix-aware ordering (LPM vs FCFS)
- KV pressure is easy to create with Llama-3.2-3B (~20k tokens of KV), so preemption, recompute cost and fairness effects show up at low concurrency. That is good for scheduling experiments.
- Interaction of axis A and axis B: async/overlap scheduling vs CPU contention, and whether a request policy with more CPU work per step (e.g. LPM radix matching, predictors) loses its benefit when the engine thread is contended.
- llama.cpp server slot scheduling (FIFO), as a simple baseline.
- ZML open source offers no request scheduler to modify: it is single-sequence. Adding a minimal continuous-batching loop on top of its paged-attention kernels would be a large project. LLMD is closed. ZML is therefore useful for axis A, not for axis B. [derived]

**Can be simulated (no GPU, or GPU only for one-time profiling):**
- **Vidur** (https://arxiv.org/abs/2405.05465, microsoft/vidur): profile operator costs once on the 2080 Ti or use bundled profiles, then simulate FCFS/SJF/MLFQ/VTC/priority, chunk sizes and preemption at scale, with goodput curves.
- Disaggregation (DistServe/Splitwise/Mooncake), multi-instance routing (Dynamo KV-aware router, SGLang router) and Llumnix-style migration. All of these need multiple GPUs, so **simulation only**. With one PCIe 3.0 GPU, real P/D KV transfer cannot be studied meaningfully.
- Length-prediction-based SJF (learning-to-rank), FastServe MLFQ and Andes QoE scheduling: the policy logic can be prototyped in a simulator and then ported to `scheduler_cls`.
- CPU-only llama.cpp: real execution, slow but valid for CPU-side scheduling studies (axis A on CPU). It is not representative of GPU engines' request scheduling.

**Not feasible / out of scope here:**
- FP8/bf16 studies, FlashAttention-2/3/FlashInfer-native kernels, MLA/DeepSeek-class models, TRT-LLM, multi-GPU TP/NCCL busy-wait effects (2603.22774's main mechanism) and NIXL transfer.

**Method suggestion (consistent with the staged ladder):**
1. Reproducer: vLLM + Qwen2.5-0.5B, `vllm bench serve --dataset-name random --request-rate X`, with and without a `stress-ng` or hackbench co-runner, EEVDF only. Record ITL p99 and TPOT.
2. Repeat with Llama-3.2-3B to see the GPU-bound regime.
3. Only then compare sched_ext policies.
4. For axis B, start with Vidur plus a custom `scheduler_cls` prototype on the real GPU.

---

## Sources (primary, as read on 2026-11-20)

- vLLM V1 blog: https://vllm.ai/blog/2025-01-27-v1-alpha-release
- vLLM v0.6.0 perf blog: https://vllm.ai/blog/perf-update
- vLLM architecture: https://docs.vllm.ai/en/latest/design/arch_overview.html
- vLLM optimization: https://docs.vllm.ai/en/latest/configuration/optimization.html
- vLLM SchedulerConfig: https://docs.vllm.ai/en/latest/api/vllm/config/scheduler/
- vLLM ParallelConfig: https://docs.vllm.ai/en/latest/api/vllm/config/parallel/
- vLLM attention backends: https://docs.vllm.ai/en/latest/design/attention_backends/
- vLLM GPU install: https://docs.vllm.ai/en/latest/getting_started/installation/gpu/
- vLLM bench serve: https://docs.vllm.ai/en/latest/cli/bench/serve/
- vLLM source: https://github.com/vllm-project/vllm/blob/main/vllm/v1/engine/core.py, https://github.com/vllm-project/vllm/blob/main/vllm/v1/core/sched/scheduler.py
- vLLM v0.14.0 release notes (mirror): https://newreleases.io/project/github/vllm-project/vllm/release/v0.14.0
- vLLM Turing smem issue: https://discuss.vllm.ai/t/title-outofresources-shared-memory-98304-65536-on-turing-sm75-global-attention-layers-with-head-dim-512/2990
- SGLang v0.4 blog: https://lmsys.org/blog/2024-12-04-sglang-v0-4/
- SGLang server args: https://docs.sglang.io/advanced_features/server_arguments.html
- SGLang attention backends: https://docs.sglang.io/advanced_features/attention_backend.html
- SGLang scheduler source: https://github.com/sgl-project/sglang/blob/main/python/sglang/srt/managers/scheduler.py
- Dynamo architecture: https://docs.nvidia.com/dynamo/latest/design-docs/overall-architecture
- llama.cpp server README: https://github.com/ggml-org/llama.cpp/blob/master/tools/server/README.md
- ggml-cpu.c: https://github.com/ggml-org/llama.cpp/blob/master/ggml/src/ggml-cpu/ggml-cpu.c
- ggml CMakeLists: https://github.com/ggml-org/llama.cpp/blob/master/ggml/CMakeLists.txt
- llama.cpp PRs: #8672, #9461, #9598, #11736, #13435, #11583 (github.com/ggml-org/llama.cpp/pull/N)
- NVIDIA metrics (AIPerf): https://docs.nvidia.com/nim/benchmarking/llm/latest/metrics.html
- Papers: 2603.22774, 2609.05425, 2604.07609, 2401.09670, 2403.02310, 2309.06180, 2312.07104, 2311.18677, 2401.11181, 2406.03243, 2407.00079, 2305.05920, 2401.00588, 2404.16283, 2408.15792, 2408.12757, 2405.05465, 2512.12615, 2509.01245 (all at https://arxiv.org/abs/ID); Orca OSDI'22.
- Gthulhu blog: https://eunomia.dev/blog/2026/10/17/gthulhu-vllm-cpu-pressure/
