# Literature → experiments (2026-11-22)

> Status: **3 GO points tested**, the others closed as NO-GO with a reason. An external brief
> listed 2026 papers that might bear on Aegis. Each source below was checked on arXiv. A point was
> tested only when it could change a decision and could be measured with the existing benches.
> No Aegis code change.

## Sources and verdicts

| source | claim relevant to Aegis | overlap with Aegis | verdict |
|---|---|---|---|
| UFS, arXiv 2605.02377 | Background threads holding a lock shared with the latency path cause inversion under priority schedulers | Aegis demotes CPU-heavy tasks to BATCH; never tested with shared locks | **GO → tested** (SERVER-02 L1/L2) |
| CGroup / SCHED_IDLE study, arXiv 2611.23655 | Group-level idle (`cpu.idle`) is the right way to demote a batch tenant under EEVDF | Our EEVDF baseline used weights only | **GO → tested**: baseline `eevdf-cgidle` (SERVER-02) |
| Layer-wise CPU-GPU scheduling, arXiv 2611.01393 | With partial GPU offload, CPU threads sit on every token's critical path | ADR 0033: `--gpu-fg` is opt-in because CPU-heavy GPU holders were the feared case | **GO → tested** (INF-04 `llamaoff.sh`) |
| Agentic CPU-GPU, arXiv 2607.22242 | Chooses which device runs an agent's tool calls | Device placement is outside a CPU scheduler's role | NO-GO |
| MorphSched, arXiv 2611.08509 | An LLM synthesises workload-specific Rust+BPF sched_ext schedulers from EEVDF profiles | Roughly how Aegis itself is developed; nothing to implement | NO-GO (read for comparison) |
| LFOC / LFOC+, arXiv 2402.07578 / 2402.07693 | Cache-partitioning-aware fairness (L3 CAT) | The 3900X has L3 CAT (`cat_l3`, `rdt_a`), but using it means mounting and configuring resctrl, a system configuration change. Aegis's `--cache-spread` only ever helped a synthetic test | NO-GO without evidence that L3 limits a real application |
| hrtick re-pick, arXiv 2611.19893 (`SNT_REPICK`, commit c72945693b) | Fixes slice re-picking inside EEVDF | Absent from the 7.3.5 sources, so it did not bias our EEVDF baseline. Aegis's 250 µs lat timer transitions are already heavily tested (`docs/lat-timer.md`) | NO-GO |

## Results
- **Tuned EEVDF baseline** — `docs/server-02.md`, "Literature follow-up". With the idle batch
  cgroup, EEVDF drops 9% of the requests instead of 38% (M1), but its p99 stays above 200 ms.
  Aegis keeps p99 at 1–4 ms. Against this baseline, Aegis's batch cost is −2 to −4%.
- **Lock-holder inversion** — same section. This is a real Aegis weakness. Under L1, the default
  Aegis falls from 96% to 11% of requests within the SLO, and the db lock tail grows ×6.6 against
  the L2 control. `--server` limits the damage (61%). A first `--cp-loan` (ADR 0034) cut the db lock p99.9 from 10.6 to
  1.1 ms, but through cross-process stamps that also misfire beside a probe. Restricted to same-process
  wakers, it no longer helps L1: **open**. It helps games (0 A.D. −27%).
- **Partial offload (llama.cpp)** — [`inference/inf-04-llamaoff.md`](../inference/inf-04-llamaoff.md). Plain Aegis starves the 12 lockstep threads; `--gpu-fg-compute`
  (ADR 0033 addendum) fixes it (33.7 tok/s vs < 0.15) without `--gpu-fg`'s worst case.

## Method notes
- Campaign `20261122T091738Z-server02` used task-level `SCHED_IDLE` (`eevdf-idle`). It is kept,
  but it is not a valid baseline, because task policy does not cross sibling cgroups.
- The FAIR brief that arrived the same day is parked in [`../fair/BRIEF.md`](../fair/BRIEF.md).
