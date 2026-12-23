# Reproducing the paper v1 results

> 2026-11-24, tag **`paper-v1-rc1`** (`d18bf41a`): the scheduler every paper number was measured
> with (default = profile p10 + ADR 0015–0027, 0029, 0030, 0032, 0035, 0036, 0037). Reference host:
> AMD Ryzen 9 3900X (12 cores / 24 threads, 4 L3 domains), 62 GiB, Arch Linux, kernel 7.3.5-arch1-1,
> `HZ = 1000`, `amd-pstate-epp` powersave / balance_performance. On another machine the absolute
> values change; the **direction** and the **order of magnitude** of the gaps are what should hold.
> Paper ↔ campaign map: [`paper/outline.md`](paper/outline.md); raw campaigns: Zenodo archive
> (DOI to come), built with `scripts/release-data.py`.

## 0. Prepare (once)

| step | command |
|---|---|
| ☐ check out the tag | `git checkout paper-v1-rc1` |
| ☐ qualify the host | `make preflight` (0 FAIL; `CONFIG_SCHED_CLASS_EXT=y`, BTF, kernel ≥ 6.12) |
| ☐ pinned sources | `make third-party` (scx v1.1.4; Linux sources for the build workloads) |
| ☐ build and test | `scripts/devlock.sh build -- make build && scripts/devlock.sh build -- make test` (0 failures) |
| ☐ tools | `stress-ng jq python3 perf ffmpeg xz blender sqlite3`; 0 A.D. and `gamescope` for the game; vLLM for inference |
| ☐ application inputs | `benchmarks/scripts/phase09.sh --prepare` |
| ☐ privileges | passwordless sudo for `target/release/aegis-sched`, `scripts/gate-a.sh`, `scripts/recover.sh --apply` and the scx binaries (rules in `AGENTS.md`) |
| ☐ whole-machine runs | `kernel.sysrq=1` (SysRq-S as an escape hatch) and an operator at the console |

Before each campaign `cat /sys/kernel/sched_ext/state` prints `disabled` and the machine is idle;
after it, still `disabled`, and `ejections.txt` lists nothing from Aegis.

## 1. Safety: Gate A (~1 min)
```sh
sudo scripts/gate-a.sh --scheduler aegis --ext-hogs 0
sudo scripts/gate-a.sh --scheduler aegis --ext-hogs 48
```
☐ `failures` = 0 in each `result.json`. Reference `20261124T062937Z-gate-a-aegis`,
`20261124T063018Z-gate-a-aegis-hogs48` (`slice_ns` = 10,000,000).

## 2. Headline results, 10 rounds (R2, partial mode, ~2 h 20)
```sh
scripts/devlock.sh bench -- benchmarks/scripts/phase06.sh --reps 10 --scheds eevdf,eevdf-tune,aegis
scripts/devlock.sh bench -- benchmarks/scripts/phase09.sh --reps 10 --scheds eevdf,eevdf-tune,aegis --only R1,R2,R3,R4,R5,R6,R7,R8,R9
python3 benchmarks/scripts/paper-ci.py benchmarks/results/<UTC>-phase06 benchmarks/results/<UTC>-phase09
```
Expected (median of 10 rounds, reference `20261124T063246Z-phase06`, `20261124T071743Z-phase09`;
ratio Aegis / EEVDF with its bootstrap 95% CI, `paper/r2-ci-provisional.md`):

| ☐ | measure | EEVDF | Aegis | Aegis / EEVDF | eevdf-tune / EEVDF |
|---|---|---:|---:|---|---|
| ☐ | probe beside 2N hogs, p99.9 (µs) | 2,054 | 17.2 | ×0.008 [0.006..0.026] | ×0.32 |
| ☐ | 8 interactive + N hogs, p99 (µs) | 1,360 | 9.9 | ×0.007 [0.007..0.008] | ×0.010 |
| ☐ | kernel build + interactive, p99 (µs) | 4,192 | 40.3 | ×0.0096 [0.0094..0.0098] | ×0.26 |
| ☐ | hackbench, probe p99.9 (µs) | 10,321 | 39.4 | ×0.004 [0.003..0.004] | ×0.34 |
| ☐ | SQLite beside 24 hogs (tx/s) | 468 | 790 | ×1.69 [1.67..1.71] | ×1.04 |
| ☐ | busy desktop, interactive p99 (µs) | 4,355 | 41.4 | ×0.0095 [0.0089..0.0098] | ×0.31 |
| ☐ | kernel build (s) | 29.1 | 28.4 | ×0.976 | ×1.01 |
| ☐ | hogs' throughput at 2N (bogo/s) | 31,442 | 31,393 | ×0.998 | ×0.999 |
| ☐ | **cost**: client/server R8 (req/s) | 158,280 | 153,407 | ×0.969 [0.968..0.971] | ×0.994 |
| ☐ | **cost**: rpc chain R9 (req/s) | 82,110 | 78,691 | ×0.958 [0.956..0.962] | ×0.986 |

Success: every latency ratio below 0.05, every throughput ratio within a few percent, the
client/server cost between −2 and −6%.

## 3. Whole machine against the 7 sched_ext schedulers (R3, ~6 h)
```sh
X=scx-flash,scx-bpfland,scx-cosmos,scx-lavd,scx-p2dq,scx-rusty,scx-rustland
scripts/devlock.sh bench -- benchmarks/scripts/phase06.sh --switch-all --reps 3 --scheds eevdf,aegis,$X
scripts/devlock.sh bench -- benchmarks/scripts/phase09.sh --switch-all --reps 3 --scheds eevdf,aegis,$X --only R1,R2,R3,R4,R5,R6,R7,R8,R9
scripts/devlock.sh bench -- benchmarks/scripts/server02.sh --switch-all --reps 3 --scheds eevdf,aegis,$X
scripts/devlock.sh bench -- benchmarks/inference/inf03.sh --switch-all --runs 3 --scheds eevdf,aegis,$X
scripts/devlock.sh bench -- benchmarks/scripts/gaming03.sh --switch-all --reps 3 --short --scheds eevdf,aegis,$X
```
Expected (night of Nov 23–24, `docs/remeasure-2026-11-23-night.md`; the tag rerun replaces it):
- ranking score Aegis ≈ 2.2, every other scheduler ≈ 1 or below;
- server V5 (50% load + 2N hogs): within 1 ms SLO ≈ 97.5% under Aegis, < 10% for every other;
- inference beside 96 hogs: time to first token p50 ≈ 36 ms (Aegis) vs ≈ 119 ms (EEVDF);
- 0 A.D. beside 24 hogs: 1% low ≈ 60 FPS (Aegis, flash, rustland) vs ≈ 33 (EEVDF).

## 4. Baseline modes and sensitivity (R4, R5)
```sh
# R4: the scx loader's documented modes (scx-NAME@MODE, benchmarks/scripts/lib/scx.sh)
X=eevdf,aegis,scx-lavd,scx-lavd@gaming,scx-bpfland,scx-bpfland@gaming,scx-bpfland@lowlatency
scripts/devlock.sh bench -- benchmarks/scripts/phase06.sh --switch-all --reps 3 --scheds $X
# R5: ±50% on the thresholds (one campaign per 7 candidates)
scripts/devlock.sh bench -- benchmarks/scripts/quick.sh --reps 3 --cand "--window-ms 50" --cand "--window-ms 150" --cand "--slice-us 5000" --cand "--slice-us 15000" ...
```
Expected: `paper/r4-r5-results.md` (modes leave lavd/bpfland latency unchanged; every threshold on a
plateau except the classifier window above 100 ms). Note that the R5 campaigns ran before ADR 0037,
with a 20 ms default slice.

## 5. Smaller machines (scaling matrix) and other machines (R1)
```sh
# the same campaign as if on 4, 6 or 8 cores (with SMT) and 8 or 32 GB, no sudo
benchmarks/scripts/confine.sh 6 8G -- benchmarks/scripts/stream00.sh --reps 3 --scheds eevdf,aegis,scx-lavd
# any other machine with sched_ext: the portable bundle
vm/make-bundle.sh && scp aegis-battle-*.tar.gz host: && ssh host 'tar xf aegis-battle-*.tar.gz && cd aegis-battle && sudo sh ./paper-r1.sh'
python3 vm/r1-summary.py aegis-r1-<host>-<UTC>.tar.gz
```

## 6. Kernel variant (paper 2 preview, VM only)
`vm/kfair/run-vm.sh --mode b8` (EEVDF / Aegis in the kernel / Aegis via sched_ext) and
`--mode ablation`; expected values in [`kernel/KERN-01.md`](kernel/KERN-01.md).
