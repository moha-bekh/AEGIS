# Experiment log

One entry per campaign. Never rewrite a past entry; add dated corrections.

## 2026-11-13 — Phase 00, fair baseline (EEVDF)

- Results: `benchmarks/results/20261113T083246Z-baseline-fair/`
- Scheduler: stock fair (sched_ext `disabled`, `enable_seq=0`), kernel 7.2.11-arch1-1.
- Command: `benchmarks/scripts/baseline.sh --duration 20 --reps 3 --tag baseline-fair`
- Conditions: `powersave` / EPP `balance_performance` / boost on (unchanged), SSH session
  active, tmux + Claude Code in the background.
- Project commit: not versioned at the time of the run (`build.json: uncommitted`).
- Summary and interpretation: `docs/environment.md` §Baseline.
- Anomalies: idle latency higher than latency under load, bimodal between runs
  (unexplained, see environment.md).

## 2026-11-13 — Phase 01, unprivileged reference (A/A test)

- Results: `benchmarks/results/20261113T090815Z-phase01-fair-other/`,
  `benchmarks/results/20261113T091244Z-phase01-fair-ext/`
- Command: `benchmarks/scripts/phase01.sh reference` (matrix `benchmarks/configs/phase01.conf`)
- No BPF scheduler loaded (`enable_seq=0`). `fair-ext`: probe **and** hogs in `SCHED_EXT`,
  run by the fair class for lack of a scheduler.
- Result: `fair-other` ≈ `fair-ext` ≈ Phase 00 baseline (p99.9 at N: 832 / 796 / 948 µs;
  at 2N: 2324 / 2510 / 2404 µs; throughput within ±0.3 %). The SCHED_EXT→fair fallback has no measurable effect.
- Methodological consequence: the inter-campaign noise of the p99.9 (~±10–15 % at N and 2N, much more
  at N/2) is the minimum detectable effect with 3 repetitions; increase REPS for the aegis
  comparisons if the effect is small.
- Project commit at the time of the run: uncommitted (`build.json: dirty_files>0`).

### Correction 2026-11-13 (Phase 01 audit)

The "~±10–15 %" estimate above only accounted for the gap between campaigns. The noise
band of `phase01.sh verdict` (max of the gap between campaigns and of the spread between
repetitions) gives ≈ 20 % on the p99.9 at N, ≈ 15 % at 2N, and > 100 % at idle and at N/2.

## 2026-11-13 — Gate A: first real loads (run by the user)

Kernel log of the boot: three loads, all `(partial)` and `unregistered from user space`:
1. 10:49:40–10:50:12 — `scx_rustland` 1.1.4, launched outside the evidence scripts (explains
   `enable_seq=1` before Gate A).
2. 10:58:02–10:58:33 — `sudo scripts/gate-a.sh` → `20261113T095801Z-gate-a-rustland/`:
   20 checks PASS, **1 FAIL due to the script** (`scx.expected_ops`: rustland appends its version to
   the ops name, `rustland_1.1.4_x86_64_unknown_linux_gnu`; check fixed to a prefix match). Stopped by
   `timeout`'s SIGINT (rc 124), disabled 4 ms after the loader exited.
3. 10:58:40–10:59:10 — `sudo scripts/gate-a.sh --scheduler aegis` →
   `20261113T095840Z-gate-a-aegis/`: **0 FAIL**. BPF verifier: 13 programs accepted.
   Activation in 110 ms, `switch_all=0`, 2 SCHED_EXT threads (the probe) alone on sched_ext,
   `init_task=1186 > enable=2`, all invariants (exact and approximate) held, exit
   `SCX_EXIT_UNREG`, disabled 5 ms after the end, no critical kernel message.

Observations:
- The `scx_enable_helper` kthread was present during the Aegis test and the
  `scx.no_loader` precondition passed: the audit fix (B1) is validated in real conditions.
- `SCX_EV_BYPASS_ACTIVATE=1`, `BYPASS_DURATION≈23 ms`: bypass during the activation itself
  (`ext.c:7451…7589`); events identical at the start and end of the probe → no bypass
  during the measurement.
- **Limited coverage**: `direct_local = select_cpu = 20201`, `enqueue = 0`, `dispatch_hit = 0`
  → every wakeup found an idle CPU; shared DSQ, vtime, preemption, slice expiry and
  ENQ_LAST **not exercised**. Hence the `--ext-hogs` contention test.
- Idle probe: Aegis p50/p99/p99.9 = 15.3 / 15.7 / 17.2 µs; rustland 16.5 / 119.1 / 119.4 µs.
  A single idle run, a regime known to be bimodal (noise band > 100 %): **no
  conclusion**; to be redone in ABA.
- `run_ns`/`running` ≈ 2.3 µs per pass; `oncpu_ns − run_ns` ≈ 11 % (IRQ + callback cost).
- LAN fallback access not active during these tests (`sshd` inactive, `kernel.sysrq=16`).

## 2026-11-13 — Gate A under contention, rustland revalidated, first ABA (run by the user)

Commit tested: `4ca4912` (`SCX_OPS_ENQ_LAST` version). Timeline (local time):
1. 11:04:32 — `gate-a.sh --scheduler aegis --ext-hogs 48` → `20261113T100432Z-gate-a-aegis-hogs48/`:
   0 FAIL. `enqueue=36171`, `dispatch_hit=36137`, `stop_slice_expired=22790`, invariants held,
   `run_ns = 456 s` = **95 %** of 24 CPUs × 20 s. Probe p50/p99 = 0.78 / 5.8 ms (no wakeup
   preemption: the probe waits for a slice to expire somewhere, `scx_simple` behavior).
2. 11:05:02 — same with `--ext-hogs 12` → `20261113T100502Z-gate-a-aegis-hogs12/`: 0 FAIL shown,
   **but a false success**: `run_ns = 16 s` = **6.7 %** of 12 hogs × 20 s. The check only
   verified `enqueue_last > 0`.
3. 11:06:02 — `gate-a.sh` (rustland, name check fixed) → `20261113T100602Z-gate-a-rustland/`:
   0 FAIL, idle probe p50/p99/p99.9 = 16.4 / 17.0 / 19.7 µs.
4. 11:08–11:21 — `phase01-aba.sh --slice-us 20000 --scenario all` →
   `aba-20261113T102147Z-all-slice20000us.txt` (A = `…100809Z-…-eevdf`, X = `…101239Z-…-aegis-slice20000us`,
   B = `…101717Z-…-eevdf`). ABA mechanics, stop and invariants: OK (`SCX_EXIT_UNREG`, 11/11
   invariants). Aegis results **invalid as a policy measurement** (bug below):

| load | EEVDF p50 / p99.9 / bogo·s⁻¹ | Aegis p50 / p99.9 / bogo·s⁻¹ | Aegis system util. |
|---|---|---|---|
| 12 | 4.5 µs / 14 µs / 21,161 | 15.5 µs / 20.4 ms / **622** | **0.02** |
| 24 | 4.6 µs / 829 µs / 32,760 | **20.5 ms** / 30.6 ms / **6,640** | **0.21** |
| 48 | 4.9 µs / 2.3 ms / 32,891 | 390 µs / 7.3 ms / 32,788 | 1.00 |

**Bug (regression introduced by the audit's D1 fix)**: with `SCX_OPS_ENQ_LAST`, a
lone task whose slice expires is reinserted into the local DSQ from `put_prev_task_scx()`
while the CPU is already going idle; nothing wakes it → the task sleeps, runnable, on an
idle CPU. Signature: 2 % system utilization with 12 hogs; at 24 hogs the probe, placed by
`select_cpu` on an "idle" CPU, gets behind the stuck hog and waits for its full slice
(p50 = 20.5 ms ≈ slice). At 48 hogs the shared DSQ is never empty, `ENQ_LAST` never happens:
throughput identical to EEVDF. Details and fix: ADR 0007 (revision).

**Fixes** (commit after `4ca4912`): `SCX_OPS_ENQ_LAST` removed; slice re-granted to
`prev` in `dispatch` (counter `keep_prev`, exact invariant `keep_prev <= dispatch_miss`);
throughput check `aegis.hogs_cpu_share` (≥ 0.8, applied retroactively: hogs48 = 0.950 PASS,
hogs12 = 0.067 **FAIL**); `stress.yaml` now written (the evidence folder belongs to
root during the test, the file was not created). **Not tested for real**: Gate A contention and
ABA to be redone.

Independent of the bug: at 48 hogs, probe p50 = 390 µs vs 4.9 µs under EEVDF. Expected for this
policy (no wakeup preemption, the probe waits for the end of a 20 ms slice on one of the
24 CPUs, ≈ 20/24/2 ms on average): this is a limit of `scx_simple`, not a defect, to be handled in
the policy phases.

## 2026-11-13 (12:53) — Re-test after the `keep_prev` fix (commit `96419ca`, run by the user)

1. `gate-a.sh --scheduler aegis --ext-hogs 12` → `20261113T115335Z-gate-a-aegis-hogs12/`:
   **scheduling fixed** — stress-ng: 239.5 s CPU out of 12 × 20 s = **99.8 %**, 19,775 bogo/s
   (EEVDF: 21,135); probe p50/p99/p99.9 = 3.6 / 15.9 / 17.0 µs, 1 missed period;
   `keep_prev = 11,398` ≈ 12 hogs × 20 s / 20 ms. **1 FAIL `aegis.hogs_cpu_share` = 0.018: a
   measurement bug**, not a scheduling one: when `dispatch` re-grants the slice, the task does not go
   through `stopping`/`running` again, and the consumed slice was not counted (`run_ns` = 4.2 s instead
   of ~240 s; `acct_mismatch = 527` when the re-granted slice exceeded the one from `running`).
2. `--ext-hogs 48` → `20261113T115406Z-gate-a-aegis-hogs48/`: 0 FAIL, CPU share 0.951, stress-ng
   0.993; `run_ns`/rusage = 0.958. Probe p50 = 611 µs (no wakeup preemption, expected).
3. ABA → **aborted before the Aegis measurement**: `phase01-aba.sh` only waited for
   `/run/aegis-sched/stats.json` to exist, but the file from the previous session (`running=false`) was
   still there; `phase01.sh aegis` read it and refused. Aegis stopped cleanly; only campaign A
   (`20261113T115436Z-phase01-all-eevdf`) was produced. The message also cited the old
   folder `…101239Z…` ("most recent" selection without a date check).

Observation: 4 of the 12 hogs run at ~1,390–1,437 bogo/s versus ~1,765 for the others, at
99.8 % CPU each → two pairs share an SMT core while whole cores are free
(`scx_bpf_select_cpu_dfl` at fork, then no migration: `keep_prev` keeps the task). Hence the
−6 % throughput vs EEVDF. A policy limit (cf. `is_smt_contended()` in `scx_bpfland`), not a bug.

**Fixes** (next commit): accounting at the `keep_prev` checkpoint (`charge_used()`
shared with `stopping`, vtime charged too); Gate A: CPU share measured by stress-ng's
rusage (independent of BPF), plus the check `aegis.run_ns_matches_rusage` (0.9..1.1); ABA:
waits for a fresh `stats.json` (`running=true` and a live `aegis-sched` pid) and checks that the
Aegis results folder is newer than the launch. **Not tested for real.**

## 2026-11-13 (13:45) — Commit `65db0b9`: Gate A under contention validated, first valid ABA (run by the user)

Machine rebooted in the meantime (`enable_seq` 0 → 1).

1. `--ext-hogs 12` → `20261113T124541Z-gate-a-aegis-hogs12/`: **0 FAIL**. CPU share (stress-ng
   rusage) 0.998; `run_ns`/rusage 0.957; `keep_prev = 11,407`; `acct_mismatch = 0`; probe
   p50/p99/p99.9 = 6.3 / 8.2 / 21.6 µs, 0 missed periods.
2. `--ext-hogs 48` → `20261113T124611Z-gate-a-aegis-hogs48/`: **0 FAIL**. CPU share 0.993;
   `run_ns`/rusage 0.960; `dispatch_hit = 35,354`, `stop_slice_expired = 22,789`.
   (`run_ns`/rusage ≈ 0.96 in both cases: `run_ns` excludes IRQ time, the rusage does not.)
3. ABA slice 20 ms, scenario `all` → `aba-20261113T130012Z-all-slice20000us.txt`
   (A = `…124642Z…-eevdf`, X = `…125113Z…-aegis-slice20000us`, B = `…125543Z…-eevdf`);
   12/12 invariants, `acct_mismatch = 0`, exit `SCX_EXIT_UNREG`.

| load | throughput (bogo/s) EEVDF → Aegis | probe p50 EEVDF → Aegis | p99.9 EEVDF → Aegis | verdict |
|---|---|---|---|---|
| 0 | — | 9.4 → 15.4 µs | 15.6 → 118 µs | see below |
| 12 | 21,148 → 21,015 (−1 %) | 4.6 → 4.4 µs | 13.7 → 15.4 µs | **all within noise** |
| 24 | 32,636 → 32,841 | 4.7 µs → **572 µs** | 1.0 → 12.6 ms | higher latency, equal throughput |
| 48 | 32,896 → 32,875 | 5 µs → **339 µs** | 2.5 → 8.9 ms | higher latency, equal throughput |

Interpretation:
- **Load 12 (free CPUs)**: Aegis ≡ EEVDF in throughput and latency. The `ENQ_LAST` bug is
  eliminated, and the SMT loss seen in Gate A (−6 %) does not reproduce here (−1 %, within noise).
- **Loads 24/48 (≥ 1 task per CPU)**: identical throughput, wakeup latency 100× higher.
  Direct consequence of the `scx_simple` policy: no wakeup preemption, the probe waits for
  the end of a 20 ms slice on one of the 24 CPUs (≈ 20 ms / 24 / 2 ≈ 0.4 ms on average, consistent
  with the measured p50s). EEVDF, by contrast, preempts at wakeup (lag/deadline). **Testable prediction**: the
  latency under load should decrease with the slice (ABA 5 ms and 1 ms).
- **Load 0: "higher" verdict not retained.** The ABA only sees the 6 EEVDF repetitions of this
  session (all ≈ 15 µs) versus 2 Aegis repetitions at 117 µs. But the idle p99 is bimodal
  (≈ 15 µs or ≈ 117 µs, exit from a deep C-state), under EEVDF as under Aegis: across all
  campaigns of the day, EEVDF gave ≈ 117 µs in **10 repetitions out of 21** (including 3/3 in
  `20261113T115436Z-phase01-all-eevdf`). The idle regime measures `cpuidle`, not the scheduler;
  the noise band of a single ABA cannot capture it.

Status: **Gate A passed** (idle, contention N/2 and 2N, throughput and accounting checked).
Remaining: ABA 5 ms and 1 ms, `ccx0` scenario, stop paths (procedure step 5).

## 2026-11-13 (14:05) — ABA slice 5 ms; ABA 1 ms aborted (run by the user)

**ABA 5 ms** → `aba-…-all-slice5000us.txt` (A = `…130509Z…-eevdf`, X = `…130940Z…-aegis-slice5000us`,
B = `…131409Z…-eevdf`); 12/12 invariants, `acct_mismatch = 0`, `SCX_EXIT_UNREG`.

| load | metric | EEVDF | Aegis 20 ms | Aegis 5 ms |
|---|---|---|---|---|
| 12 | throughput | 21,143 | 21,015 (−1 %) | 19,843 (**−6 %**, within the 10 % band) |
| 24 | p50 / p99 / p99.9 | 4.7 / 6.4 / 828 µs | 572 / 4,788 / 12,571 µs | 556 / 1,077 / 1,557 µs |
| 48 | p50 / p99 / p99.9 | 5 / 6.6 / 2,306 µs | 339 / 7,336 / 8,875 µs | 363 / 1,294 / **1,300 µs** |
| 24, 48 | throughput | | equal | equal |

- **The tails follow the slice** (p99 ÷ 4 to 6, p99.9 ÷ 7 to 8 going from 20 to 5 ms). At
  2N, the p99.9 of Aegis 5 ms is **lower** than EEVDF's (1.3 vs 2.3 ms: verdict `lower`).
- **The median does not follow the slice, and this is not a scheduling result.** Per
  repetition at 5 ms: p50 ≈ p90 within 2 µs, and p99 = p50 + 1,000 µs (e.g. 555.8 / 557 / 558.9 µs;
  77 / 78 / 1,077 µs; 811 / 813 / 1,811 µs). The latency is **almost constant for 20 s** then
  jumps by exactly one tick. Explanation: sched_ext has no hrtick, slice expiry
  is only noticed at the tick (HZ = 1000), and the probe has a 1 ms period = the tick period;
  the phase between the probe's timer and the tick is therefore fixed during a run and drawn at random
  from one run to the next. Aegis's p50 under load measures this phase. (Under EEVDF, wakeup
  preemption is immediate: no phase locking.)
  → **Method bias to fix before drawing conclusions on the p50s**: a probe with a period that is not a multiple
  of the tick or with random jitter (seed recorded). The tails (p99.9/max), bounded by
  phase + slice, remain interpretable.
- Load 12: −6 % throughput, same SMT signature as in Gate A (depends on the initial placement at
  fork, hence −1 % at 20 ms and −6 % here); probe p99 15.7 vs 6.2 µs (the probe is placed on an
  idle CPU → exit from a shallow C-state ≈ 15 µs).

**ABA 1 ms: aborted by the agent** (not by Aegis). `baseline.sh` ran `cargo build -p
aegis-workloads` at the start of each campaign; the sub-agent (Phase 02.0) had half-written
files in the main tree → build failure → campaign X stopped, Aegis stopped
cleanly. Only A (`…131839Z…-eevdf`) exists. Fixes: `baseline.sh` no longer builds
(pre-built binary required); the sub-agent works in a separate worktree (`AGENTS.md`).

## 2026-11-13 (14:45) — ABA slice 1 ms (user); accounting redone and validated (agent, sudo allowed)

**ABA 1 ms** → `aba-…-all-slice1000us.txt` (A = `…132735Z…-eevdf`, X = `…133206Z…-aegis-slice1000us`,
B = `…133636Z…-eevdf`); 12/12 invariants, `SCX_EXIT_UNREG`.
- Loads 24/48: latency **constant during each run** (p50 ≈ p99.9: 982/986/990 µs;
  597/601/603 µs; 10/14/22 µs; 171/182/186 µs…), a value drawn at random between 0 and 1 ms from one
  run to the next. With a one-tick slice, **only** the probe/tick phase offset remains:
  direct confirmation of the bias described at 5 ms. Aegis p99.9 < EEVDF (603 vs 830 µs; 193 vs 2,361 µs),
  equal throughput.
- Load 12: throughput −9 % (19,330 vs 21,146; edge of the 10 % band); probe p50 15.6 vs 4.7 µs.

**Accounting gap discovered**: `run_ns/oncpu_ns` = 0.955 (20 ms), 0.834 (5 ms),
0.502 (1 ms), i.e. ≈ S/(S + 1 tick). Cause: `run_ns` came from the slice delta; but
`update_curr_scx()` subtracts `min(slice, delta)` (`ext.c:1359`) and expiry is only noticed
at the tick: after a re-grant, the next tick arrives slightly before the end of the slice,
which only expires at the following tick → **effective slice ≈ requested + 1 tick** (1 ms → ~2 ms), and the
overrun did not appear in `run_ns` (nor in the charged vtime).
Fix: `run_ns` (and the vtime) from `p->se.sum_exec_runtime` (updated by
`update_curr_common()` before each callback used); new counter `slice_ns` (slice
consumed) and invariant `slice_ns_le_run_ns`. Gate A tolerance tightened to 0.95..1.05.

Validation (run by the agent): `20261113T134717Z-gate-a-aegis-hogs12` and
`20261113T134747Z-gate-a-aegis-hogs48`: **0 FAIL**, `run_ns`/stress-ng rusage = **1.000** and
1.000 (versus 0.957/0.960 before); `slice_ns/run_ns` = 0.956 and 0.961 at 20 ms (≈ 20/21).
The `run_ns` values of the earlier 20/5/1 ms ABAs are therefore underestimated (throughputs and latencies, measured
outside BPF, are not affected).

## 2026-11-13 (15:00–15:45) — ABA series with a 1 ms jitter probe (run by the agent)

Commit `29a6dab` (`run_ns` = `sum_exec_runtime`, probe `--jitter 1ms --seed <rep>`). Log:
`aba-jitter-series-20261113T135010Z.log`; verdicts `aba-…-all-slice{1000,5000,20000}us.txt`.
All exits `SCX_EXIT_UNREG`, final state `disabled`. The jitter removes the phase locking
**and** the idle bimodality: noise bands ≈ 10 % almost everywhere (versus 100–600 % before).

| load | metric | EEVDF | Aegis 1 ms | Aegis 5 ms | Aegis 20 ms |
|---|---|---|---|---|---|
| 0 | p50 / p99.9 µs | 118.8 / 130 | 118.9 / 125 | 118.9 / 129 | 118.9 / 125 — **identical** |
| 12 | p50 µs | 6.2 | 16.3 | 16.6 | 5.7 |
| 12 | throughput | 21,150 | 19,691 (−7 %) | 19,637 (−7 %) | 21,126 (0 %) |
| 24 | p50 / p99 / p99.9 µs | 4.8 / 6.8 / 923 | 464 / 998 / 1,008 | 513 / 1,447 / 1,951 | 763 / 6,840 / 9,545 |
| 48 | p50 / p99 / p99.9 µs | 5 / 7.6 / 2,580 | 496 / 998 / **1,015** | 526 / 1,695 / **1,980** | 791 / 7,217 / 9,966 |
| 24, 48 | throughput | | equal | equal | equal |

Interpretation:
- **At idle**, the latency (≈ 119 µs, exit from a deep C-state, the jitter lengthening the idle
  periods) is identical under both schedulers: Aegis's cost is invisible there.
- **Under saturation, floor ≈ one tick.** Without wakeup preemption, the probe waits for the
  next slice expiry; it is only noticed at the tick, and the ticks of all
  CPUs are aligned (`skew_tick` not enabled). At 1 ms, a slice expires at each tick → wait
  uniform over [0, 1 ms] (p50 ≈ 0.5 ms, p99 ≈ 1 ms, exactly as measured). At 5 ms, ~5 CPUs expire
  per tick: p50 unchanged, slightly longer tail. At 20 ms (≈ 21 ticks for 24 CPUs), some
  ticks have no expiry: p50 0.76 ms, tail of 7–10 ms. **Shortening the slice below
  ~5 ms no longer improves the median**; only a wakeup preemption mechanism (e.g.
  `scx_bpf_kick_cpu(…, SCX_KICK_PREEMPT)`) can go below the tick — a policy question
  for Phase 04.
- **Tails at 2N**: Aegis 1 ms / 5 ms p99.9 **lower** than EEVDF (1.0 and 2.0 ms vs 2.6 ms);
  EEVDF keeps a median ~100× better thanks to wakeup preemption.
- **Load 12, short slices**: −7 % throughput and probe at 16 µs instead of 6 µs, reproduced
  in two series (without jitter: −9 %/−6 %/−1 % at 1/5/20 ms; with: −7 %/−7 %/0 %). An effect
  that depends on the slice, hence probably real; unverified hypotheses: redistribution of the
  hogs (SMT pairs) when passing through the shared DSQ, cost of slice ends. To be instrumented
  (migrations, Phase 02).

## 2026-11-13 (15:32) — Stop paths (procedure step 5, run by the agent)

`20261113T143158Z-stop-paths/` (`summary.txt`, `5a.log`, `5b.log`, `5c.log`):

| test | method | return to `disabled` | loader | kernel reason |
|---|---|---|---|---|
| 5a | `aegis-sched stop` (SIGINT) | 113 ms | rc 0 | `unregistered from user space` (`SCX_EXIT_UNREG`) |
| 5b | `pkill -KILL -x aegis-sched` | 131 ms | rc 137 (killed) | `unregistered from user space`: the kernel closing the struct_ops link is enough |
| 5c | SysRq-S (`/proc/sysrq-trigger`) | 115 ms | rc 0, decoded `SCX_EXIT_SYSRQ` (kind 67) | `disabled by sysrq-S` |

After 5b, `aegis-sched status` does report the statistics as stale (`STALE: loader gone`).
All three paths bring the system back to EEVDF without intervention or reboot.

## 2026-11-13 (15:35–16:20) — `ccx0` ABA series with jitter (run by the agent)

6 CPUs of one CCX (`0-2,12-14`), loads 0/3/6/12; `aba-jitter-series-ccx0-20261113T143221Z.log`.
All exits `SCX_EXIT_UNREG`, final state `disabled`.

| load | EEVDF p50 / p99 / p99.9 µs | Aegis 1 ms | Aegis 5 ms | Aegis 20 ms | throughput |
|---|---|---|---|---|---|
| 0 | 119 / 123 / 130 | identical | identical | identical | — |
| 3 (N/2) | 5 / 6.7 / 10 | 16 / 17 / 20 | 5.3 / 16 / 16 | 4.6 / 6.1 / 10.5 | −9 % at 1 ms, 0 % otherwise |
| 6 (N) | 4.8 / 6.5 / 840 | 474 / 1,000 / 1,807 | 903 / 3,862 / 3,997 | 2,169 / 16,454 / 18,077 | equal |
| 12 (2N) | 4.9 / 6.6 / 1,646 | 523 / 1,630 / 1,959 | 870 / 3,433 / 3,945 | 1,269 / 18,693 / 18,974 | equal |

Consistent with the "wait for the next slice expiry, noticed at the tick" model:
with 6 CPUs instead of 24, there are 4× fewer expiries per tick, so the latency follows the
slice sooner (p50 0.47 → 0.9 → 1.3–2.2 ms; ≈ (slice + 1 tick) / (2 × CPUs) above the
half-tick floor). Unlike the `all` scenario, the tail at 2N is **worse**
than EEVDF even at 1 ms (1.96 vs 1.65 ms). The throughput drop at N/2 with a 1 ms slice (−9 %)
reproduces; it no longer appears at 5 ms here.

## 2026-11-13 (16:20) — Phase 02: first use of the observer, diagnosis of the −7 % at N/2 (agent)

Observer `aegis-sched observe` (commit `5327dab`) validated against the ground truth of
`synth-load`: per-thread CPU time identical **to the millisecond** for cpu-burn, interactive and
pingpong (the first version, based on timestamps, lost 3 to 10 % at 130,000 switches/s →
`se.sum_exec_runtime`, same lesson as R3). Burst count ±1 %, 0 loss, fork followed.
Evidence: `*-phase02-observer-first/`. Note: the BPF wakeup latency (`sched_wakeup` → CPU,
≈ 3–6 µs) excludes timer expiry and C-state exit, unlike `wakeup-probe`.

**Diagnosis** (`20261113T152436Z-phase02-nhalf-diag/`): 12 `stress-ng` hogs under EEVDF then under Aegis 1 ms, 2 reps.
- Throughput: EEVDF 21,101 / 21,158; Aegis 1 ms 18,894 / 19,473 bogo/s (−8 to −10 %, reproduced).
- CPU time per hog (observer): **14.95 s under EEVDF, 14.96 s under Aegis** → the loss is
  not missing CPU time but a less efficient CPU.
- Placement (CPU of each hog sampled at 10 Hz): hogs sharing an SMT core with another
  hog while whole cores are free: **EEVDF 0.00 / 0.00; Aegis 1 ms 2.97 / 2.31;
  Aegis 20 ms 0.28** (one 20 ms run invalid: Aegis had not started, file marked). Three
  "doubled" hogs out of 12 at ~80 % SMT efficiency ≈ −10 %: consistent with the throughput.
- Mechanism (deduced from the code, to be confirmed by instrumentation): a hog that leaves the CPU with its slice
  exhausted while another task is waiting (e.g. after preemption by a fair kthread) goes
  through the shared DSQ and is picked up by **the next CPU that dispatches**, i.e. an already
  busy CPU; nothing places it on a free core (`select_cpu` is only called at wakeup, the hogs never
  sleep; no idle CPU kick). The shorter the slice, the more frequent these rotations,
  the more the placement drifts toward SMT pairs. EEVDF corrects this through its idle balancing.
- Lead (policy, Phase 04): in `enqueue`, pick an idle CPU — preferably a fully
  free core (`scx_bpf_pick_idle_cpu(…, SCX_PICK_IDLE_CORE)`) — and wake it up (kick).

## 2026-11-13 (16:30) — Phase 02.4: fork/exit robustness and observer cost (agent)

**Robustness** (`*-phase02-fork-robustness/`): 10,000 short-lived processes (`/usr/bin/true` in
a loop) under observation. First pass: **defect found** — the set of watched tgids
(4,096 entries) filled up without ever emptying; only 4,096 children followed, without
warning. Fix (`d2faa32`): tgid removed when the group dies (`group_dead` of
`sched_process_exit`), capacity 65,536, counter `watch_full` + warning. Re-test:
**10,002 / 10,002** exits followed, `watch_full = 0`, 0 loss, the set empties (`watch_done = 10,002`);
the task storage is deleted at each exit (no orphan entry possible).

**Cost** (`*-phase02-observer-cost/`), `pingpong --threads 4`, 5 s, ABA (3 reps per condition):

| condition | round trips (5 s) |
|---|---|
| A without observer | 1,362,696 / 1,359,297 / 1,356,784 |
| X with observer | 1,239,438 / 1,240,264 / 1,245,988 |
| B without observer | 1,345,461 / 1,358,168 / 1,368,752 |

→ **−8.6 %** (A/B drift < 1 %) on this worst case (~470,000 switches/s on 4 threads).
`kernel.bpf_stats_enabled=1` (set back to 0 afterwards): `sched_switch` **128 ns**/call
(4.76 M calls), `sched_wakeup` 126 ns; on `interactive`: 165 / 286 ns (cold caches,
13,676 calls). The `sched_switch` program runs for **all** switches of the system
(the filter is in the program): global cost ≈ 130 ns × switch rate. For an interactive
or CPU load, this is negligible; for extreme ping-pong, ~9 %. To be applied identically
to both schedulers in comparisons (ADR 0008).

## 2026-11-13 (16:45) — Phase 02: real signatures, cross-validation, separation, change points (agent)

`20261113T153721Z-phase02-signatures-eevdf/`: the 6 `synth-load` loads (2 threads, 5 s; `mixed` in 1 s phases) under EEVDF,
BPF observer and `procstat-sampler` (100 ms) in parallel; 0 loss. Analysis by
`aegis-analyze` (written by the sub-agent, integrated). Observer fixed before the measurement:
share of the in-progress run attributed to the closing window, burst closed at exit
(findings of the sub-agent; `cpu-burn`: burst of 1,995 ms = ground truth).

**BPF vs /proc cross-validation**: `cpu_ns` −0.3 to −0.7 %, switches, voluntary and
involuntary preemptions −0.1 to −1.4 % on all loads. **`rq_wait`: agrees for
waits after preemption (cpu-burn −3 %) but not for waits after wakeup** (BPF 4 to
100× larger). Cause found in the kernel: after a wakeup that triggers a
reschedule, `wakeup_preempt` asks to skip the next clock update
(`rq_clock_skip_update`, `core.c:2311`; `RQCF_ACT_SKIP`, `core.c:878`); `schedstat`
(`sched_info_arrive`, `rq_clock` clock) then measures the wait with a clock frozen at
activation, ≈ 0. **It is `schedstat` that underestimates**; BPF (`bpf_ktime_get_ns`) measures
real time. `rq_wait` after wakeup is therefore not verifiable through /proc.

**Signatures** (`signatures.json`): cpu-burn 98.5 % CPU, ~0 wakeups/s; interactive 3.3 %,
~118 wakeups/s, burst p50 ≈ 280 µs; io-pipe 5.6 %, ~198/s, same burst; sleepy 0.2 %, ~8/s;
pingpong ~124,500 wakeups/s, burst 3 µs, 13–14 % of the time waiting; mixed 60 %, bimodal.
No load in D state (`O_DIRECT` variant not implemented: `S:D = 100:0` everywhere).

**Separation** (`separation.json`, disjoint [p10, p90] ranges): all pairs separated on
2 to 7 metrics, except `mixed` vs `cpu-burn`/`interactive` (expected: bimodal windows).
`interactive` vs `io-pipe` differ only by wakeup frequency (same work per
burst, by construction).

**Change points** (`changepoints.json`, Page-Hinkley) on `mixed`: **4/4 changes detected per
thread and per series, 0 false positives**, delay 134–293 ms (100 ms windows).
- Added `io-disk` (`O_DIRECT` 4 KiB reads, NVMe): 33 % CPU, 66 % blocked, **99 % in D state**,
  I/O p50 54 µs; separated from all other loads (5 to 8 metrics, including `d_share_of_blocked`).
  The observer now passes the user's `HOME`/`USER` to the launched command (under sudo,
  `HOME=/root` prevented the creation of the data file).

## 2026-11-13 (17:00) — Phase 02: signatures under Aegis, `oncpu_ns` (agent)

`*-phase02-signatures-aegis/`: the 7 loads in `SCHED_EXT` under Aegis (20 ms slice), same
observer; 0 loss, exit `SCX_EXIT_UNREG`. Signatures preserved; `pingpong` 142,800 vs
124,500 wakeups/s under EEVDF; `interactive` wakeup latency p50 9–10 vs 2–2.5 µs.
Informational invariant `run_ns_le_oncpu_ns` not held (run 26.08 s, oncpu 24.81 s): the observer's total
`cpu_ns` for the `SCHED_EXT` tasks (26.0818 s) confirms `run_ns` (26.0810 s,
gap 0.003 %); it is `oncpu_ns` that underestimates (`stopping()` called at the dequeue of tasks that
go to sleep, `ext.c:2214`, ~0.8 µs × 1.6 M pingpong passes). Invariant comment and
counter description fixed. Report: `docs/phase-02.md`.

## 2026-11-13 (17:30) — Phase 03: classifier in Aegis, compared with the observer (agent)

Classifier ADR 0009 r1 implemented in `taskwin.bpf.h`, fed either by the tracepoints
(observer), or by Aegis's callbacks (`runnable` with `SCX_ENQ_WAKEUP`, `running`,
`stopping` with `p->__state` for S/D, `exit_task`); `aegis-sched start --trace FILE` writes the
decision trace (`--no-classify`: Phase 01 behavior). Revision r1 of the ADR after a first
trial on `mixed`, **before** any evaluation (burst smoothed in log; "sleep" hold and entry
conditioned on wakeup frequency).
`20261113T155624Z-phase03-aegis-vs-observer/`: `mixed` (2 threads, 1 s phases, SCHED_EXT) under Aegis with `--trace` **and**
observer simultaneously. Decisions **identical** (same classes, same rules, same instants to within a ms)
on 88/88 windows; `cpu_ns` 0.8 % cumulative gap, counters different in 2 windows out of
88 (attribution of an event at the boundary). Sequence: cpu_bound (192 ms) → interactive →
cpu_bound → mixed (~200 ms of transition) → interactive… Aegis's invariants held.

## 2026-11-13 (17:50) — Phase 03: contention, classifier revision r2 (agent)

`20261113T155641Z-phase03-dataset-aegis-contention/` (r1, Aegis + 24 `SCHED_EXT` hogs, in-scheduler trace): interactive, sleepy,
io-pipe correctly classified; **io-disk classified `interactive`**: it spent 97 % of its time
queued (no wakeup preemption), blocked share 3–6 % instead of 67 %. The hogs themselves:
`cpu_bound` 93–95 % of the time. → **ADR 0009 r2**: CPU/blocked shares computed over the task's own time
(`cpu + blocked`, excluding queue wait); a window with no own time = no information.
New r2 datasets (share of time in each class, worker threads, 2–3 repetitions):

| load | EEVDF | EEVDF + 24 hogs | Aegis + 24 hogs |
|---|---|---|---|
| cpu-burn | cpu_bound 94 %, mixed 4 % (startup), unknown 1 % | — | — |
| interactive | interactive 96 % | 96 % | 96 % |
| sleepy | sleepy_or_io_like 96 % | 96 % | 96 % |
| io-pipe | interactive 96 % (expected, ADR) | 96 % | 96 % |
| io-disk | sleepy_or_io_like 96 % | 96 % | **96 %** (r1: 0 %) |
| pingpong | interactive 96 % | — | — |

The remainder is the minimum observation period (`unknown`, 300 ms). Datasets: `20261113T155955Z-phase03r2-eevdf/`,
`20261113T160255Z-phase03r2-eevdf-contention/`, `20261113T160255Z-phase03r2-aegis-contention/`. Full evaluation (matrices, delays, oscillations):
`docs/phase-03-eval.md` (sub-agent).
- Classifier cost in Aegis (`*-phase03-classify-cost/`, pingpong 4 threads `SCHED_EXT`, ABA
  `--no-classify` / classifier / `--no-classify`, 3 reps): means 1.375 M / 1.445 M / 1.490 M
  round trips in 5 s, within-condition spread 8–15 % → **cost not detectable above
  noise** on this worst case (for reference, the tracepoint observer cost −8.6 % under EEVDF).

## 2026-11-13 (18:20) — Phase 03: revision r3 and validation (agent)

Sub-agent evaluation (`docs/phase-03-eval.md`, r2) → r3 (confirmation in time, in-progress burst
counted, α 500; ADR 0009). Replay of r3 on the r2 datasets: EEVDF 88.4 → 93.6 %; EEVDF + hogs
94.1 → 96.6 %; Aegis + hogs 95.0 → 96.9 %. BPF r3 recorded: `20261113T161417Z-phase03r3-eevdf/`,
`20261113T161417Z-phase03r3-aegis-contention/`; BPF ↔ Rust equivalence **0 differences / 12,955 windows**; BPF classes:
EEVDF 93.2 % (4 phases of 500 ms missed out of 72, delay 326 ms, 0 spurious change), Aegis + 24
hogs 99.8 % (hogs included, 0 transients, delay 250 ms). Aegis's trace now has an end
line with the loss counter (0). Report: `docs/phase-03.md`.

## 2026-11-13 (19:00) — Phase 04: ABA of the adaptive policy (agent)

`aba-phase04-series-20261113T173545Z.log`; ABA EEVDF / Aegis `--policy adaptive` (reference
slice 20 ms; `cpu_bound` 20 ms, latency classes 3 ms) / EEVDF, jitter probe, 3 reps.

| scenario | load | metric | EEVDF | Aegis adaptive | verdict |
|---|---|---|---|---|---|
| all | 12 (N/2) | throughput | 21,145 | 21,128 | within noise (Phase 01: −7 %) |
| all | 24 (N) | p50 / p99 / p99.9 µs | 4.8 / 6.7 / 931 | 6.4 / 8.8 / **12** | median +31 % (1.6 µs), **p99.9 −99 %** |
| all | 48 (2N) | p50 / p99 / p99.9 µs | 5.0 / 7.5 / 2,378 | 7.0 / 9.9 / **13.9** | median +40 % (2 µs), **p99.9 −99 %** |
| all | 24, 48 | throughput | | | within noise |
| ccx0 | 6 (N) | p50 / p99.9 µs | 4.8 / 833 | 5.8 / 13.6 | median +22 %; p99.9 −98 % (abnormal noise band: one outlier rep.) |
| ccx0 | 12 (2N) | p50 / p99.9 µs | 4.9 / 1,707 | 6.3 / **9.1** | **p99.9 −99 %** |

At idle: identical. **The latency tail under saturation is ~100× better than EEVDF**, the
median ~1.5–2 µs higher (cost of the sched_ext path + remote preemption), throughput equal,
and the Phase 01 throughput loss at N/2 has disappeared (SMT placement).

**Independent code review (sub-agent, read-only)**: 1 bug (the SMT path could leave
an *exiting* or *migration-disabled* task on an idle CPU: `do_enqueue_task` bypasses
`ops.enqueue` for them, so no kick — same family as R1), 1 functional defect (CPU class
not refreshed on `keep_prev`: a lone hog could never become a victim), 2 risks
(reservation that could leak, free core tested outside the affinity), 4 remarks. All fixed; Gate A
passed again (`…180335Z…-hogs12`, `…180406Z…-hogs48`: 0 FAIL, `run_ns`/rusage 1.000).

## 2026-11-13 (19:40) — Phase 06, first campaign and mechanism E (agent)

`20261113T180543Z-phase06/` (commit `762a26b`, 5 schedulers × 3 rounds × S1/S2/S3/S5, 105 runs, 0 incidents):
report `report.md`. Main finding: with 8 interactive tasks + 24 hogs (S2), Aegis P04 has
a p50 of 7 µs but a **p99 of 4.1 ms versus 1.3 ms for EEVDF**. Diagnosis (trace + counters,
dedicated run): 9,232 / 9,413 wakeups preempt; the other 189 (114 during the classifier's minimum
observation, ~75 without a free victim) waited in `LAT` for a `cpu_bound` slice to expire
(≤ 20 ms). **ADR 0010 r1, mechanism E**: `ops.tick` ends the slice of a task that is not
latency-sensitive when `LAT` is waiting (`ext.c:3704-3709`). Re-measurement (2 reps): per-thread p99
290–580 µs (before: 2,000–5,900 µs; EEVDF 1,322 µs), ~3,270 slices ended by the tick (mechanism E) in 10 s,
hogs CPU time unchanged. Phase 06 campaign rerun on the new code.

## 2026-11-13 (20:30) — Phases 05/06: final campaign, ablation, verification, predictor, power (agent)

- Final comparative campaign `20261113T183136Z-phase06` (commit `f4cca6f`, mechanism E included) and
  ablation `20261113T185501Z-phase06`: summary in `docs/results.md`. Independent
  verification (sub-agent, clean code, without reading the report script): 7/7 groups of figures
  matching to < 1 %, full integrity; remarks integrated (lost periods added to the
  report; label of `slice_ns_le_run_ns` misleading in adaptive mode, already known).
- Predictor accuracy `20261113T191313Z-phase05-pred-eevdf/`: 3.4 M bursts, EWMA 250 best (MAE ~41 % on
  regular loads vs 52 % for the last value), no useful predictor on bursts/phases.
  A/B P04/P05: neutral, except bursts p99 ×2 (preemption barrier). Report: `docs/phase-05.md`.
- Near-idle power `20261113T191502Z-phase06-idle-power/` (turbostat, ABA): 24.05 / 24.34 / 23.89 W (EEVDF /
  Aegis / EEVDF): gap ~1 %, on the order of the drift.

## 2026-11-13 (21:30) — Phase 07 (agent)

Campaign `20261113T192403Z-phase06` (EEVDF, P04, `here`, `locality`, without C; S1–S6; 120 runs) and
`20261113T195026Z-phase07-locality/`: placement + CPU time of the walk (3 rounds), `bpf_stats` at 2N
(`prog_stats-p04-2N.json`), A/B `--fast-select` (`fast-select.txt`, 3 rounds, alternating order).
Code review (sub-agent): premise of branch 1 wrong (P04 already uses the local path),
S6 metric fragile. Results and conclusions: `docs/phase-07.md`.

## 2026-11-13 — P08 / P08v
- Gate A P08 and P08v (0/12/48 hogs): 0 failures.
- First P08 campaign interrupted at round 1 (EEVDF, no scheduler loaded): the campaign script had been modified while it was running (rule violation); partial results discarded, campaign restarted from scratch.
- Campaign `20261113T214643Z-phase06` (96 runs): P08v best configuration, see `docs/phase-08.md`.

## 2026-11-14 — Phase 09
- Real applications campaign `20261113T224844Z-phase09` (105 runs). Initial smoke test contaminated by a sub-agent compilation (load 48): discarded; `devlock.sh bench` added.
- Preemption storm under hackbench (P04 10x slower); diagnosis and option sweeps: `20261114T000000Z-phase09-hackbench-diag/`.
- The victim-local LAT guard had been enabled by default during the sweeps; made an option again (the default is again the measured P08v).
- Distroproof VM matrix (sub-agent): `docs/vm-matrix.md`.

## 2026-11-14 — Phase 10
- Unbounded clamp-head: ejection by the watchdog (SCX_EXIT_ERROR_STALL 6.8 s) during a sweep; the affected runs measured EEVDF without knowing it, detected after the fact; the sweeps now check `.exit`.
- P10 validated: Gate A + `20261114T084401Z-phase06` + `20261114T090425Z-phase09`, see `docs/phase-10.md`.

## 2026-11-14 — P10 default (ADR 0013)
- `--profile p10|p04`, default p10; campaigns pinned to `--profile p04` for P04/P08v.
- Gate A on the default (no option): 0 failures (`20261114T1009*`/`1010*`).
- Full omn campaign `20261114T101045Z-phase10-omn`: ranking confirmed; Aegis migrates 10–40x more than EEVDF.

## 2026-11-14 — Migrations A/B (Codex)
- Branch codex-migrations merged (029b0be, b751f61); preflight no longer runs sudo (reported by Codex).
- Host A/B: see `docs/migrations.md` §A/B; local-dispatch ÷11 hogs migrations but costs probe latency under hackbench; no change of default.

## 2026-11-14 — Phase 11
- Cleanup (ADR 0014), live tuning. S6 cache regression due to false sharing of `cpu_ctx` (20 B); fixed by padding to 64 B. Gate E passed (caveat: S1 p99.9 13.5 versus 10 µs).

## 2026-11-14 — Phase 13
- Research (sub-agent) merged; `--wake-group` implemented and measured: hackbench probe −11 %, cost ~150 ns/wakeup, exit criterion not met. Discovery: rpc p999 21 ms under Aegis versus 0.27 ms under EEVDF.

## 2026-11-15 — Phases 13c/13d, Phase 15
- `--local-timer`: rpc p99.9 ÷42 (p99 ×1.9). `--local-yield`: livelock (842 M yields, compilation 1,748 s), not detected by the watchdog, removed.
- Phase 15 offline (sub-agent): no learned tree beats r3 on unseen loads; NO-GO for the online A/B; tooling merged.
- User authorization: `aegis-sched observe` for captures (AGENTS.md).

## 2026-11-18 — Phase 38
- `--sync-local` (opt-in): VM saturated ping-pong gap −9.5% → −3.3% (4 vCPUs) at burst 4, probe p99 31 → 116 µs; first trial stalled without the burst bound. Host Gate A 0 failures, full campaign `20261118T192824Z-phase06` / `20261118T194353Z-phase09` within noise. Not promoted.
- BIOS overclocking set back to Auto after this campaign (reboot 23:16): absolute numbers before/after not comparable.

## 2026-11-19 — Phase 39
- `--cache-spread` (opt-in): per-task L3 traffic from a per-CPU `PERF_COUNT_HW_CACHE_MISSES` event read in BPF; heavy tasks of different processes are spread over the CCXs (wakeup, slice end, slice renewal with reservation). Reproducer `20261119T004407Z-phase39-cache`: 4 × 12 MiB walkers 37 (EEVDF) / 39 (Aegis) → 100 M loads/s each; private-data threads need `--cache-spread-threads` (61 → 91). Saturated with 24 hogs, EEVDF 83 vs Aegis 46–50 with or without the option.
- Gate A 0 failures (`20261118T235744Z…`); full campaign `20261118T235927Z-phase06` / `20261119T001456Z-phase09`: no real-app gain, small losses (R3 probe p99 20.7 → 25.3 µs, S6 p99 10.3 → 11.6 µs). Not promoted.

## 2026-11-19 — Phase 40 and full remeasurement
- `--cache-queue` (Phase 40, experimental opt-in): saturated, a heavy task is queued on the BATCH DSQ of the least loaded LLC. 24 hogs + 4 walkers: 51 → 58 M loads/s (EEVDF 85); with 8 hogs it hurts (99 → 56). Verifier `-E2BIG` with a stack count array, fixed with a per-CPU map. Gate A 0 failures (`20261119T021816Z…`).
- Full remeasurement after BIOS Auto (`docs/remeasure-2026-11-19.md`): partial `20261119T021959Z-phase06` / `20261119T023528Z-phase09`, energy `20261119T031544Z-phase32-energy` (idle +2.8 W, E2 +8.9% per request), switch-all ranking `20261119T032312Z-phase06` / `040349Z-phase09` / `052236Z-phase09`: Aegis 2.20, flash 1.06. R8/R9 gap now ~5%. README and both presentation pages refreshed; FR page source now versioned (`docs/site/reference-page-fr.html`).

## 2026-11-19 — Phase 41
- Idle +2.8 W traced to the loader's per-second `/proc` census (21 ms/pass, 2.6% of a CPU) and `ops.dispatch()` at every idle transition (1.1 µs, ~2,300/s). Fixed: partial-mode check in `ops.enable()`, census every 30 s, `nr_ext_tasks` exit. E0 18.7 W EEVDF vs 18.1 W Aegis (`20261119T063132Z-phase32-energy`).
- rpc: 99.99% of `dispatch()` calls find every DSQ empty; `fast_dispatch` exit cuts BPF 15% (Q5), throughput unchanged; `--lean-stats` experiment (not kept) also unchanged: R8/R9 gap = sched_ext mechanism (with Phase 28). E2 energy/request still +6–9%.
- Gate A first run: `dispatch_split` invariant failed (bookkeeping), fixed; then 0 failures (`20261119T075007Z…`). Full campaign `20261119T070453Z-phase06` / `20261119T072022Z-phase09` within noise vs `--no-fast-dispatch`. ADR 0027.

## 2026-11-19 — Phase 42
- E2 screening of `--sync-affine` guards: 6 busy CPUs 1,134–1,238 µJ/request, 3: 1,217, 2: 1,189 (`p10` 1,303–1,352, EEVDF 1,194–1,243; `20261119T080550Z`, `083044Z`, `094831Z`). Learned gate (waker blocks within 50 µs) never fired; hold-time smoothing lost the gain. Both dropped.
- Guard 6 full campaign (`090042Z` Gate A, `090225Z-phase06`, `091754Z-phase09`): R9 −1.25%. Guard 3: R9 neutral (`095946Z-phase09`); Gate A 0 failures (`100505Z…`), full campaign `100650Z-phase06` / `102219Z-phase09` within noise (R8 −1.0%). Promoted as default with guard = nr_cpus/8 (ADR 0029).
- New default: Gate A 0 failures (`20261119T110513Z…`); E2 1,206 µJ vs EEVDF 1,212 and `--no-sync-affine` 1,295 (`20261119T111218Z-phase32-energy`). Kernel side of R8/R9 (VM): `docs/phase-42-kernel.md`.
- Host check (`20261119T113734Z-phase09`, 5 rounds): `scx-nullsel` (no-policy sched_ext, `-p -q`) R8 −3.0%, R9 −3.9% vs EEVDF; Aegis −5.3% / −4.4%. Paired: Aegis' decisions cost ~2 points on R8 (4/5 rounds), ~0.8 on R9. Earlier "mechanism only" attribution corrected (README, pages, ADR 0028 addendum, server-00).
- R8 investigation (`phase-42-kernel.md` §4c): `scx-nullsel` bimodal over 16 rounds (median ~−3.5%); Aegis' own share 1–2 points on R8 and R9. Fixed: idle-mask weight read twice per sync wakeup since ADR 0029 (select_cpu 574 → 495 ns, Q5 +0.6%); Gate A `120746Z…` 0 failures, campaign `120929Z-phase06` / `121951Z-phase09`, E2 `124817Z` within noise. Refuted: SMT placement, `--pack 0`, plain counters + single lookup (494 vs 495 ns, reverted). Added `--no-prev-idle` (ablation).
- R8 kernel profile (`omn diff`, cap_syslog granted by the user): Aegis +36% in `sendto` (skb allocation, memcg charging ×2.35, memset ×1.81); migrations EEVDF 140k / Aegis 29k / nullsel 856k per 8 s. `--sync-affine-busy 24` −21%, 12 ±0.6% (`133657Z-phase09`). Lead closed: Aegis' share 0–1.5 points, inside nullsel's own spread.

## 2026-11-19 — SERVER-02
- Partial `20261119T134959Z-server02`, H-B0 `141319Z`, switch-all `150701Z` (scx_layered preempt) / `152507Z` (no preempt). Under N–2N hogs EEVDF ± cgroups drops 20–59% of the chain's requests; Aegis 0% at 50% load, 6.5% at 80%; scx_layered told the tenant + preempt 0% at 80%, p99 −15% vs Aegis. No contention: Aegis −3.6/−5.7% throughput, tails +8–14% p99. H-B0 holds under contention (EEVDF 200–350 µs/request, Aegis ~50). scx_layered 1.1.4 CgroupContains matched nothing (runs 143031Z, 144947Z invalid); CgroupRegex used.
- SERVER-01 `--groups`: H-A.1 ±0.06% vs cpu.stat (after tick flush; −0.9 to −3.5% for CPU-bound tasks before), H-A.2 +87/+90 ns per wakeup with batched flushes (+273/+295 with one flush per run), IRQ-waker false edges fixed; Gate A `155809Z…` 0 failures.
- H-B1 (`20261119T161757Z-serverhb1`): 'usual waker, not blocked' predicts the awaited stage at 94.6–95.9% precision, 96% recall under Aegis (0 and 48 hogs) and unloaded EEVDF; 65% under overloaded EEVDF. First capture with sched_wakeup (queued wakeups name the target CPU's task) invalid. SERVER-04 GO in shadow mode.

## 2026-11-19 — GAMING-01/02
- `synth-load game` + `gaming01.sh`. `20261119T162518Z-gaming01`: equal alone / light load; under N, 2N hogs and a kernel build Aegis is worst (G6 53 FPS, 81% stutters; EEVDF 117 / 25%, lavd 142 / 7%), best on fork-join and audio. Main thread classified MIXED: never preempts. `--preempt-mixed` (≤ 500‰ CPU share): G6 144 FPS, 0.32% stutters, frame p99 8.4 ms (`164553Z`); 300‰ no effect. Gate A 0 failures (`170046Z…`).

## 2026-11-19 — GAMING-01/02
- GAMING-01 (`20261119T162518Z-gaming01`): Aegis worst under load (G6 53 FPS, 81% stutters); game main thread classified `mixed`, never preempts.
- `--preempt-mixed` screen (`164553Z`): G6 0.32% stutters; 300‰ bound never fires. Gate A 0 failures (`170046Z…`).
- Promotion campaign `170331Z-phase06` / `171900Z-phase09` within noise of the default; `174722Z-gaming01` G3/G4/G6 stutters 0.19/0.60/0.32% (EEVDF 8.1/10.6/23.9%, `scx_lavd` 2.7/2.1/9.5%). Promoted (ADR 0030); new default Gate A 0 failures (`181059Z…`).

## 2026-11-19 — GAMING-03 (0 A.D.)
- `20261119T183935Z-gaming03`: Aegis best render under load (G6 1%-low 60 vs EEVDF 30, lavd 32); replay G6 112 s vs 86 s (EEVDF), 56 s (lavd).
- `--victim-not-waker`: replay worse (148 s), dropped. `--batch-lag-preempt`: G6 replay 109 → 99.8 s, but R5 hackbench +20%, G4 replay worse; stays opt-in (`20261119T212954Z-phase06`, `20261119T214523Z-phase09`, `20261119T221400Z-gaming03`).

## 2026-11-20 — SERVER-03/04/05 (staged ladder)
- Tooling: `quick.sh` takes up to 8 candidates per campaign, Q8 (0 A.D. 2000-turn replay + 2N hogs), Q9 (svc chain 80% + N hogs), Q10 (tenants 100/400); `gaming03.sh --short`. One idea ≈ 15 min screen instead of ~2 h.
- SERVER-03 (`20261120T000207Z`, `003326Z`, `010302Z-quick`): only `--wake-llc` off wins on service; new `--wake-llc-mode 9` (cpu_bound wakees only) keeps hackbench. Level 2 `012442Z-server02`: V4 dropped 8.41 → 0.21%, V5 p99 16.4 → 1.24 ms, M2 2.46 → 1.26 ms. Level 3 (`020742Z-phase06`, `022103Z-phase09`, `024915Z-gaming03`): phase06/09 within noise; G6 replay 24.8 → 35.5 s, G6 1%-low 64 → 62. Not promoted; server setting.
- SERVER-04 `--cp-shadow` (`005858Z-quick` …): precision 88% (Q9), holder waiting 41% but in a local DSQ 94%, mean wait 4 µs → H-4b refuted, loan dropped.
- SERVER-05 `--cgroup-share` (`015457Z-quick`): Q10 API p99 1.1 → 5.0 ms, Q9 +76% → refuted, opt-in.
- GAMING-03 follow-up, `--batch-lag-mode` (bit 2 = fan-out tasks only, bit 3 = same-LLC victim): screen `20261120T040117Z-quick` Q8 32.3 → 20.1 s, hackbench ≈ (ungated +22%), 581 preemptions instead of 1.27 M. Games `041455Z` (mode 7), `044340Z` (mode 5), `051150Z` (mode 13): G6 better, G4 replay +11–13% every round; mode 13 loses the gain. Opt-in.
- SERVER-06: `--server` = `--wake-llc-mode 9`; Gate A 0 failures (`20261120T053457Z`, `053528Z`, `053559Z`), stats.json wake_llc_mode 9 / 1 without.
- R8 gap (point 3 of the user's plan): no new lead; 15 candidates across the three SERVER-03 screens leave Q5 at 153.5k ± 0.3% (EEVDF 160.6k); Phase 42 §4c attribution stands (mechanism 3–4 points, Aegis 0–1.5 in kernel socket/memcg paths).
- G4 diagnosis (scratch reproducer, per-thread schedstat + `--trace`): mode 5's ~350 lag preemptions add ~190 main-thread waits of 16–32 ms (wait 4.8 → 7.5 s); mode 4 (no preemption) = default; bit 4 (head check, mode 21) no change. Cause: lag victim kept local by `--victim-local` with a fresh slice. Bit 5 (mode 37): G4 19.2 → 17.0 s, wait 2.4 s. Gate A 0 failures (`091657Z`…).
- Mode 37: quick `20261120T092046Z` Q8 24.0 → 18.2 s; games `094422Z` G3 −31%, G4 −11%, G6 −25%; level 3 `100654Z-phase06`, `102015Z-phase09`, `104826Z-gaming03` within noise except R3 probe p99.9 29 → 124 µs → **default (ADR 0032)**.
- INF-00 (AI inference feasibility, proposed): `docs/inference/feasibility.md`, `engines.md`, ADR 0031.
- INF-01 (lab, noise study, GO): `docs/inference/inf-01.md`, `benchmarks/inference/inf01.sh`; `20261120T123051Z-inf01` (kept: `115723Z`, prefix-cache artefact).
- INF-03 (EEVDF vs Aegis on vLLM, screening): `docs/inference/inf-03.md`, `benchmarks/inference/inf03.sh`; `20261120T124414Z-inf03`, `20261120T130952Z-inf03`.
- INF-03 extended + `--gpu-fg` (ADR 0033): `20261120T140122Z`, `142124Z`, `143916Z`, `152341Z`, `180252Z-inf03`; Gate A `173422Z`..`173524Z`; game `173605Z-gaming03`.
- INF-03 `--unknown-batch-us` (opt-in, not promoted): reproducer `out-185942`/`195812` (scratch), `20261120T194020Z-inf03`, Gate A `190536Z`..`190637Z`, quick `190718Z` and `200155Z`, game `191854Z` and `200534Z-gaming03`.
- FAIR-05 / `--unknown-churn-pm 150` → **default (ADR 0035)**: fair `20261122T234930Z`, `20261123T000954Z-fair01`; quick `20261122T235141Z`, `235952Z`, `20261123T000225Z`, `000543Z`, `000743Z` (A/A); level 3 `002640Z-phase06`, `003546Z-phase09`, `005451Z-server02`, `010341Z-gaming03` + rerun `015208Z-gaming03`; Gate A `024028Z`..`024150Z`.
- FAIR-06 gated `--lat-cpu-cap` + `--exact-nice` → **default (ADR 0036)**: fair `20261123T061756Z`, `064749Z`, `082141Z` (partial), `083438Z` (switch-all), `085412Z` (hysteresis); server `062149Z`, A/A `062738Z`, 5 rounds `063139Z`; quick `063806Z`; level 3 `065327Z-phase06`, `070233Z-phase09`, `072140Z-server02`, `073030Z-gaming03`; Gate A `061702Z`, `064709Z`, `081929Z`..`082050Z`, `085746Z`, `085827Z`.
- KYBER-01 `--churn-ext-share --unknown-churn-pm 40` → **default (ADR 0038)**: Kyber K4 `kyber-devutils-research/campaign/09-aegis/logs/K4-20261203T164627Z`, diagnostics D4–D6, F1–F7, FX1 `FX1-20261203T230640Z`; quick `20261204T042120Z`; level 3 `20261204T044143Z-fair01`, `050107Z-phase06`, `051013Z-phase09`, `052901Z-server02`, `054053Z-gaming03`; SERVER-02 5 rounds `062729Z` + A/A `063627Z`; phase06 recheck `064525Z`; Gate A `065457Z`..`065619Z`.
