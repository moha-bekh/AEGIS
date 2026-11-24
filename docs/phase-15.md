# Phase 15 — Learned policy, distilled for BPF (offline step)

> 2026-11-14, sub-agent `p15agent`, branch `p15-learned`. This step is **offline**: dataset,
> training, distillation, evaluation and BPF artifact. **The scheduler's default behavior does not
> change.** `scheduler/bpf/aegis.bpf.c` is not modified (Phase 14 is working on it). Nothing was
> loaded, nothing was run with sudo.
> Raw outputs: `benchmarks/phase15/out/` (`*.txt` = console output, `*.json` = full results;
> `dataset-v0.csv` is not versioned because it exceeds 1 MB, it is regenerated with `--dump`).

## 1. Verdict

**NO-GO for an online A/B with the current data.** The tooling is ready: dataset, integer CART,
C/Rust codegen, bit-for-bit equivalence, static cost. The result is negative on the only question
that matters, generalization:

- On workloads **held out of training** (leave-one-workload-out), no tree beats the r3
  classifier. The mean error per workload is 3.1% for r3. It is **24.4%** for the free tree,
  **15.9%** for the tree restricted to bursts and wakeups, and **8.6%** for the arbitration tree,
  the best of the three.
- The only reproducible gain concerns `mixed`, that is, **phase changes**. The raw window values
  (`x_cpu`, `x_lburst`) react one window earlier than the EWMA with hysteresis. On `mixed` held
  out of training, the free tree reduces missed preemptions from 507 to 218, but harmful
  preemptions go from 299 to 348. This gain exists only if a phased workload is in the training
  set. Under arbitration, when `mixed` is held out of training, the tree learns no correction.
- On `bursty` held out of training, the arbitration tree removes the LAT class after a 10 ms
  burst. It then misses 99 preemptions out of 200 positive windows, whereas the rule misses none.
  This is **exactly the Phase 05 failure**: a long burst seen in window t does not predict window
  t+1 when bursts are i.i.d.
- The r3 numbers are not themselves "out of sample". Its thresholds were hand-tuned on these same
  workloads (ADR 0009). The comparison therefore favors the rule. It mainly shows that **the
  available data does not contain the information** that would let a learned model do better:
  9 synthetic workloads with 2 threads, separable by almost any threshold.

To go further, **P10** traces on real and diverse workloads are needed first (§9, script ready
for the main agent), then rerun `learn` as is. The criterion for moving to an online A/B is given
in §10.

## 1b. v1 update (2026-11-15, real P10 traces from the host)

Capture `benchmarks/results/20261115T061925Z-phase15-capture` (`phase15-capture.sh --reps 2
--conds p10,p10np,eevdf`, tp_btf observer allowed): R1, R5, R8, R9, S1–S3, S5, S6 under P10, P10
without preemption and EEVDF. Set `benchmarks/phase15/dataset-v1.list` = v0 + 60 traces:
178 files, 39,788 tasks, 1.19 M windows (of which 828,000 for hackbench R5). The traces (1.1 GB)
stay local and are not versioned. Two R5 traces under EEVDF lost records (55,477 and 50,755,
reported by `learn`).

§10 criterion checked workload by workload by `benchmarks/phase15/go-check.py`:

| variant | workloads better | failing workloads (harmful r3 → tree) | switches r3 → tree | verdict |
|---|---|---|---|---|
| all / arbit (depth 4) | 8 | R1 8→11, R8 0→2, cpu-burn 0→1, hogs 0→56 | 38,559 → 54,105 (+40%) | NO-GO |
| burst | 8 | R1 8→113, R8, cpu-burn, hogs | 38,559 → 48,340 (+25%) | NO-GO |
| arbit-mc2 | 7 | R1 8→353, R5 24,916→30,126, R8, cpu-burn, hogs | 38,559 → 747 | NO-GO |
| burst-ml | 7 | R1 8→128, S3 misses 12→51, R8, cpu-burn, hogs | +26% | NO-GO |
| arbroot* | — | not finished (interrupted), already the weakest on v0 | — | — |

**What changes compared to v0**: with real workloads, learning converges to a **single-threshold**
tree, `x_lburst ≤ 16.5 ms → LAT` (longest burst of the raw window, without EWMA or hysteresis). In
LOWO it **halves missed preemptions** (50,758 → 25,140; missed wakeups 509,602 → 226,232, mostly
hackbench R5: 43,979 → 19,247) with slightly fewer harmful preemptions in total (25,238 → 23,857).
But it adds some where r3 makes none (hogs 0 → 56, R8 0 → 2), and without hysteresis class
switches increase by 25 to 40%.

**v1 verdict: still NO-GO for the online A/B**, but the direction is identified. The useful
information is not a learned model: it is **reactivity** (raw window rather than EWMA). Logical
next step, outside Phase 15: an r3 variant "EWMA + short-circuit if `x_lburst` exceeds the
threshold", with hysteresis kept for switches, evaluated offline by the same `go-check.py` before
any A/B.

## 2. What was built

| Item | Where |
|---|---|
| Dataset, labels, weighted CART, LOWO evaluation, codegen | `analysis/src/learn.rs` |
| Command `aegis-analyze learn` | `analysis/src/cli/learn_cmd.rs` |
| Generated BPF artifact (tree + `lt_long_pm`) | `scheduler/bpf/learned_tree.h` |
| Generated Rust mirror, compiled into `aegis-analyze` | `analysis/src/learned_tree_gen.rs` |
| C harness (compiles the BPF header as is, on the host) | `analysis/tools/lt_check.c` |
| BPF cost object (compiled, disassembled, **never loaded**) | `analysis/tools/lt_cost.bpf.c`, `benchmarks/phase15/cost.sh` |
| v0 set list, variants script | `benchmarks/phase15/dataset-v0.list`, `benchmarks/phase15/run-variants.sh` |
| Capture script for the missing traces (main agent) | `benchmarks/scripts/phase15-capture.sh` |

```sh
DEVLOCK_AGENT=<name> scripts/devlock.sh build -- cargo build --release -p aegis-analyze
aegis-analyze learn --taskwin-list benchmarks/phase15/dataset-v0.list [--depth 4] [--depths 2,3,4,5]
     [--features a,b,..] [--root rule_lat] [--min-leaf 0.01] [--miss-cost 1]
     [--pos-burst-us 2000 --neg-burst-us 4000 --late-bucket 11]
     [--emit-c scheduler/bpf/learned_tree.h --emit-rs analysis/src/learned_tree_gen.rs]
     [--check-c target/lt_check] [--dump DATASET.csv] [--json OUT]
clang -O2 -Wall -Werror -I scheduler/bpf -o target/lt_check analysis/tools/lt_check.c
```
Exit codes: 0 ok, 1 input, 2 usage, **3 equivalence failed** (Rust mirror or C header differs from
the tree).

## 3. Dataset

**v0 source**: all `aegis.taskwin/v2` traces already present on disk and versioned, i.e. 124 files
from the Phase 03 (r1, r2, r3) and Phase 05 campaigns, dated 2026-11-13. That makes **49,378
windows** from **964 tasks**. The `synth-load` threads (parent process) are excluded, as in
`classify-eval`.

| group | conditions | windows | after warm-up | POS | NEG | unlabeled | r3 LAT % |
|---|---|---|---|---|---|---|---|
| bursty | eevdf | 232 | 224 | 200 | 0 | 24 | 100 |
| cpu-burn | eevdf | 388 | 377 | 0 | 361 | 16 | 0 |
| hogs (stress-ng) | aegis+hogs | 36,039 | 35,384 | 28 | 34,656 | 700 | 0 |
| interactive | aegis+hogs, eevdf, eevdf+hogs | 2,096 | 2,024 | 1,988 | 0 | 36 | 100 |
| io-disk | same | 2,182 | 2,110 | 2,074 | 0 | 36 | 100 |
| io-pipe | same | 2,869 | 2,773 | 2,725 | 0 | 48 | 100 |
| mixed (500 ms / 1 s / 2 s) | same | 3,026 | 2,949 | 1,568 | 1,301 | 80 | 48.3 |
| pingpong | eevdf | 1,220 | 1,180 | 1,160 | 0 | 20 | 100 |
| sleepy | same | 1,326 | 1,284 | 1,246 | 0 | 38 | 100 |

Important point about the `aegis+hogs` condition: these traces come from the **Phase 03** Aegis,
with the simple vtime policy (loader log: `vtime`, no LAT DSQ, no class preemption). The class
was computed there but **did not act**. The observed latencies are therefore **uncensored**: they
show what a non-LAT decision yields for each window. No P10 trace exists on disk.

**Features**: only what the BPF has at hand when a window closes, in `tw_classify`, in ADR 0009 r3
fixed point. They are recomputed by the bit-for-bit replay (`classify::step`), so the r1 and r2
files do yield r3 values.

| # | name | definition |
|---|---|---|
| 0–4 | `e_cpu e_wake e_lburst e_blk e_dfrac` | smoothed averages **after** update by window t |
| 5–8 | `x_cpu x_wake x_lburst x_blk` | raw values of window t (local variables of `tw_classify`, `own = 0` rule included) |
| 9 | `long_pm` | ‰ of bursts of t (closed bursts + the open burst) ≥ 2,048 µs (histogram buckets ≥ 12) |
| 10–11 | `rule_lat`, `rule_cpu` | r3 decision after window t: LAT class (`interactive` or `sleepy_or_io_like`) / `cpu_bound` |

The wakeup latencies of window t are **not** features, for two reasons. They depend on the
scheduler and on the previous decision (feedback loop). And they do not transfer between EEVDF,
the Phase 03 Aegis and P10.

## 4. Labels (derived from outcomes, without leakage)

The decision taken when window t closes applies during window **t+1** of the same task. The
label therefore comes **only** from t+1, and the features only from t and before.

- **POS** ("LAT useful"): in t+1, the task wakes up at least once (each wakeup is a preemption
  opportunity) **and** its mean burst (r3 formula, open burst included) is ≤ 2,000 µs. Preempting
  for it costs the victim little and reduces its latency.
- **NEG** ("LAT harmful"): in t+1, the mean burst is ≥ 4,000 µs. A task privileged as LAT would
  keep the victim's CPU for ≥ 4 ms per wakeup, would escape the tick bound and would not be a
  victim.
- Outside these two cases, the window is not labeled: gray zone from 2 to 4 ms, no wakeup with a
  short burst, or `own = 0` (the task only waited).

Why **behavior** labels (bursts, wakeups) rather than the observed latency? In a trace where the
class acts (P10), a LAT window receives the preemption: its latency is low *because* the decision
was LAT. Labeling "no latency ⇒ no need for LAT" would therefore learn to undo the good
decisions. That label is censored. Burst length (CPU between two voluntary blocks) and the number
of wakeups, on the other hand, are properties of the task, largely independent of the scheduler.

**Validation on real outcomes**: t+1 wakeups served with a latency ≥ 1,024 µs. The `aegis+hogs`
data is not censored.

| condition \| label \| r3 decision | windows | t+1 wakeups | ≥ 1 ms | % |
|---|---|---|---|---|
| aegis+hogs \| POS \| LAT | 2,685 | 63,122 | 22,379 | 35.5 |
| aegis+hogs \| POS \| non-LAT | 102 | 1,371 | 359 | 26.2 |
| aegis+hogs \| NEG \| non-LAT | 34,909 | 184 | 81 | 44.0 |
| eevdf+hogs \| POS \| LAT | 1,012 | 247,334 | 2,790 | 1.1 |
| eevdf \| POS \| LAT | 6,757 | 16,380,730 | 9 | 0.0 |

Reading: without preemption under contention, **one wakeup in three of the POS windows exceeds
1 ms**. These windows carry 99.5% of the wakeups of this condition (64,493 out of 64,820). That
is indeed where preemption matters. NEG windows hardly wake up (184 wakeups for 34,909 windows):
giving them LAT would gain nothing. Under EEVDF, latency beyond 1 ms is almost zero, which
confirms that this data cannot serve as a latency label.

## 5. Training

- Binary CART (LAT / non-LAT), weighted Gini criterion, depth ≤ 2…5. A leaf must carry at least
  1% of the weight. Thresholds are **integers**: we test `x ≤ thr`, with thr the integer midpoint
  between two observed values, in BPF scales. Ties are broken deterministically, by feature index
  then by threshold. Subtrees whose two leaves decide the same thing are merged.
- Weights: **same total weight per workload**, otherwise the 35,000 hog windows would dominate.
  The weight of POS can then be multiplied by `--miss-cost`.
- Warm-up windows excluded: the class is `unknown` as long as `obs < 3W`, the two policies are
  then identical.
- Written in Rust in `analysis/`: `sklearn` is not installed, and the integer CART is reproduced
  identically in BPF. No pip or venv. Unit tests: single-axis split with an integer midpoint
  threshold, conjunction at depth 2, `long_pm` with open burst, group names.
- **Split**: leave-one-workload-out. The group is the workload (`mixed-500ms/1s/2s` → `mixed`,
  stress-ng → `hogs`), all conditions and all revisions combined. There is never a per-row split.
  Each window is decided by the tree trained without its workload.

## 6. Offline results (LOWO, held-out decisions)

"miss" = non-LAT decision on a POS window (missed preemption). "harmful" = LAT decision on a NEG
window. "switches" = decision changes between consecutive windows of a task. All windows after
warm-up, hogs included (48,305):

| variant | features | mean error/workload r3 → tree | miss r3/tree | harmful r3/tree | switches r3/tree |
|---|---|---|---|---|---|
| free | all 12 | 3.13 → 24.42% | 535 / 2,652 | 299 / 348 | 388 / 433 |
| bursts | `e_wake e_lburst x_wake x_lburst long_pm` | 3.13 → 15.85% | 535 / 1,536 | 299 / 351 | 388 / 515 |
| arbitration | `rule_*` + `x_*` + `long_pm` | 3.13 → 24.02% | 535 / 2,599 | 299 / 296 | 388 / 433 |
| arbitration, miss cost ×2 | same, `--miss-cost 2` | 3.13 → 12.91% | 535 / 1,353 | 299 / 296 | 388 / 412 |
| **forced root `rule_lat`** | `x_*` + `long_pm` | **3.13 → 8.63%** | 535 / 634 | 299 / 299 | 388 / 523 |

Depth changes nothing (2 = 3 = 4 = 5): the data is separable by a single threshold.

Per held-out workload (free tree, depth 4):

| workload | r3 accuracy | tree accuracy | miss r3/tree | harmful r3/tree |
|---|---|---|---|---|
| mixed | 71.9% | **80.3%** | 507 / **218** | 299 / 348 |
| pingpong | 100% | **0%** | 0 / 1,160 | 0 / 0 |
| sleepy | 100% | **0%** | 0 / 1,246 | 0 / 0 |
| the other 6 | 100% (hogs 99.9) | 100% (hogs 99.9) | = | = |

Mechanism: each LOWO tree fits in a single threshold, placed arbitrarily in the gap between the
workloads seen. Without `sleepy` (≈ 7 wakeups/s), the tree splits on a wakeup frequency or a CPU
share that `sleepy` does not satisfy. Without `pingpong` (`x_cpu` ≈ 480 ‰), the chosen `x_cpu`
threshold excludes it. The rule's thresholds, on the contrary, encode a human prior ("long sleep
= LAT", "burst ≤ 2 ms and wakeups = LAT") that covers these cases.

Arbitration tree (forced root), per held-out workload: `mixed` identical to r3 (no correction
exists anywhere except in `mixed`). `bursty` goes from 100% to **50.5%**, with 99 missed
preemptions, because of the branch "r3 says LAT but `x_lburst` > 11116 (≈ 2.7 ms) ⇒ non-LAT",
learned on `mixed`. The other workloads are identical.

Per condition (arbitration, hogs excluded): `aegis+hogs` and `eevdf+hogs` are identical to r3.
Under `eevdf`, misses go from 406 to 505 and switches from 308 to 415.

**In sample (this is NOT a result)**, the final arbitration tree trained on the whole set, hogs
excluded, gives 98.2% accuracy versus 93.6%, 62 misses versus 507 and 166 harmful versus 299. The
gap between this number and the LOWO one measures overfitting to the composition of the set.

## 7. Distilled artifact and bit-for-bit equivalence

The emitted tree is the forced-root arbitration, the least bad variant in LOWO. It is published to
validate the chain end to end, **not to be enabled**. Hash `1b5fab5cf32b4290`, depth 2,
3 comparisons:

```
rule_lat == 0 :  x_cpu    <= 630    -> LAT      else non-LAT
rule_lat == 1 :  x_lburst <= 11116  -> LAT      else non-LAT   (11116 ≈ lg(2.7 ms))
```

- `scheduler/bpf/learned_tree.h` contains `struct lt_in` (12 × `__u64`), `lt_long_pm()` (unrolled
  sum of 12 buckets, no loop) and `lt_decide()` (nested `if`s, only integer comparisons). The
  provenance is at the top (hash, set, parameters). Depth is bounded by construction, which makes
  it safe for the verifier.
- The Rust mirror `analysis/src/learned_tree_gen.rs` is compiled into the tool. `learn` compares
  it to the in-memory tree as soon as the hash matches: **0 differences over 49,378 windows**.
- The C goes through `analysis/tools/lt_check.c`, which compiles the header **unchanged** with
  clang on the host. It recomputes `long_pm` from the raw histogram and the open burst, then
  decides: **0 differences on `long_pm`, 0 decision differences over 49,378 windows**
  (`benchmarks/phase15/out/v0-artifact.txt`).
- Limit: the equivalence covers "same features ⇒ same decision". That the features are the right
  BPF values relies on `classify-replay` (BPF ↔ Rust equivalence of `e_*`, Phase 03), of which
  `x_*` are the intermediates. Execution in the real BPF is not tested, since nothing was loaded.

## 8. Hot-path cost

**Static** measurement: the object `analysis/tools/lt_cost.bpf.c` is compiled with the
scheduler's BPF flags (clang 23.1.3, `-O2 -mcpu=v3`), then disassembled
(`benchmarks/phase15/out/cost/cost.txt`, `lt_cost.objdump.txt`). Nothing is loaded.

| function | BPF instructions (static) | executed per call |
|---|---|---|
| `lt_decide` (emitted tree, 3 comparisons) | 13 | ≤ 12 (no loop; clang compiles it into nearly branchless selects) |
| `lt_long_pm` (12 unrolled buckets) | 37 | 37 |
| `tw_classify` (full r3 rule, EWMAs included) | 302 | more, with two bounded loops (`tw_lg`: up to about 24 iterations) |
| `lat_class(cls)` (test done today at each wakeup) | 8 (prologue included) | ~3 |

Tree plus `long_pm` is about 50 instructions per window close, i.e. less than 20% of
`tw_classify`, which remains necessary since the tree reads `rule_lat` and the EWMAs. The emitted
artifact does not use `long_pm`: its real overhead is 13 instructions. A depth of 5 would give at
most 5 comparisons on a path, i.e. about 15 to 20 instructions executed.

Design point: the tree is evaluated **once per window close**, in `tw_classify` (at most about 10
times per second per task, on an already slow path). It is **never evaluated per wakeup**. At
wakeup, `lat_class(cls)` would be replaced by reading a precomputed byte: the cost added per
wakeup is therefore zero, give or take one instruction. This is the cross-cutting rule
"intelligence off the hot path". The `bpf_stats` measurement remains to be done (§10).

## 9. Missing traces: capture script (MAIN AGENT)

`benchmarks/scripts/phase15-capture.sh` (sudo: `aegis-sched start/stop` in partial mode, in the
50-aegis list). It runs one scheduler start per scenario and one trace per file, over 9
scenarios: S1 (probe + 2N hogs), S2, S3, S5, S6, R1 (kbuild -j2N capped at 25 s + interactive
tasks + probe), R5 (hackbench), R8 (rpc 24/4) and R9 (rpc chain). Three conditions:

- `p10`: `--trace`, decisions act. LAT windows are censored there.
- `p10np`: P10 + `--no-preempt`. Same classifier and same DSQs, without wakeup preemption: this
  is the "non-LAT" **counterfactual** for all windows, on the same scheduler.
- `eevdf`: `aegis-sched observe -- CMD`. **`observe` is not in the 50-aegis sudoers list**: ask
  for the user's approval, or run with `--conds p10,p10np`.

```sh
# main agent, outside any measurement campaign, state disabled at start
benchmarks/scripts/phase15-capture.sh --reps 2 --conds p10,p10np          # ~10 min
# then, unprivileged:
ls benchmarks/results/*-phase15-capture/raw/*.taskwin.jsonl > /tmp/p15.list
cat benchmarks/phase15/dataset-v0.list >> /tmp/p15.list
DEVLOCK_AGENT=main scripts/devlock.sh build -- target/release/aegis-analyze learn \
    --taskwin-list /tmp/p15.list --json OUT.json        # + variants from run-variants.sh
```

Files are named `<cond>-<scenario>-r<rep>.taskwin.jsonl`. `learn` derives the condition and the
group from them: the scenario is the LOWO unit, hogs form the `hogs` group. The `end` line
carries `lost`: the script reports any loss, to be recorded, because the replay of the affected
tasks is then partial. The R1 and R5 traces will be large (many short tasks): do not version
files larger than 1 MB.

The script was **not run**: `bash -n` passes, but that is all. The sub-agent is not allowed to
load the scheduler.

## 10. Integration plan (not enabled) and A/B for the main agent

**Planned wiring** (`--learned-class`, disabled by default, one option per mechanism):

1. `struct tw_state`: reuse `pad1` (u8) as `lt_lat`. The layout stays unchanged.
2. At the end of `tw_classify`, if `learned_class` is true, fill `struct lt_in` with the
   already computed locals (`x_cpu`, `x_wake`, `x_burst` in the lg domain, `x_blk`), with
   `st->e_*`, with `lt_long_pm(&r->bursts, st->burst_acc)` and with `rule_lat` / `rule_cpu` from
   `st->cls`. Then `st->lt_lat = st->cls == UNKNOWN ? 0 : lt_decide(&in)`. Warm-up stays
   identical.
3. `aegis.bpf.c`: a helper `task_lat(p)` = `learned ? st->lt_lat : lat_class(st->cls)` replaces
   `lat_class(task_cls(p))` in `enqueue_adaptive` (wakeup preemption, LAT DSQ choice), in
   `aegis_tick` (tick bound) and in `class_slice`. Victim eligibility (`cpu_bound`) and lat-timer
   kicks (`cpu_bound`/`mixed` in `cpu_ctx->cls`) stay based on the rule, **but an `lt_lat` task is
   never a victim**: a guard is needed in `find_victim` and in the `cpu_ctx` update.
4. Trace: export `lt_lat` in `rec.pad0`. Without a layout change, this adds a `learned` field to
   `aegis.taskwin/v2` (addition documented in the schema), which allows `learn --check` against
   the real BPF, in the sense of `classify-replay`.
5. Expected cost: about 13 to 50 instructions per window close and 0 per wakeup (§8), to be
   confirmed with `bpf_stats`.

**Online A/B** (when the criterion is met, not before): P10 versus P10 + `--learned-class`,
Phase 06 contract (≥ 3 rotated rounds, noise band, raw data, no ejection).

1. `scripts/gate-a.sh` with and without hogs (12/48), for both.
2. `benchmarks/scripts/phase06.sh --reps 3 --scheds eevdf,p10,p10L --s6` (S1–S6).
3. `benchmarks/scripts/phase09.sh --reps 3 --scheds eevdf,p10,p10L --only R1,R5,R7,R8,R9`.
4. `benchmarks/scripts/phase10-omn.sh` (independent omniscient check, separate runs).
5. Cost: `sysctl kernel.bpf_stats_enabled=1` (allowed), then `run_time_ns / run_cnt` per program
   (`aegis_running`, `aegis_stopping`, `aegis_runnable`, `aegis_enqueue`), P10 versus p10L, on S2
   and R5. Reset to 0 afterwards.

**Criterion for launching this A/B** (go): on the v0 set + the capture traces, in LOWO per
scenario, a tree must make **fewer misses AND at most as many harmful decisions as r3** on the
held-out scenarios, taken one by one and not only on average. No workload may regress by more
than the noise band, and switches must not increase by more than 10%. On v0, no variant meets
this criterion.

## 11. Limits

- v0 data entirely synthetic, 2 threads per workload, Aegis predating P10. The labels are a
  behavior proxy: a short burst with a wakeup is judged "LAT useful". Their link with latency is
  validated only on uncensored Phase 03 data (§4).
- Wakeup-weighted metrics are dominated by `pingpong` (16 M wakeups). Window counts and the mean
  error per workload are preferred.
- r3 was tuned on these workloads: its "out of sample" column is optimistic.
- The tree is stateless. Its stability depends on the input EWMAs, and it switches more than r3
  (523 versus 388 in arbitration). A time-based confirmation, like r3's, would have to be added
  if a tree passed the criterion.
- The real cost per wakeup and per window is not measured (no load).

## 12. Checklist (roadmap Phase 15)

- [x] Dataset from `--trace` / observer, over all available traces.
- [x] Labels derived from outcomes and not hand-annotated (t+1), without leakage, split per
      workload (LOWO).
- [x] Integer fixed-point tree, bounded depth, verifier-safe; cost per decision estimated
      (static).
- [x] Rust mirror and C header bit-for-bit on the set (0 differences over 49,378 windows).
- [ ] Scheduling benefit measured against the rules: **not reached offline** (NO-GO), online A/B
      not launched.
- [ ] P10 traces and real applications: script ready (§9), **not run**.
