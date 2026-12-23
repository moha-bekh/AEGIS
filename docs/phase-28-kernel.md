# Phase 28 — Aegis on a level playing field: the policy without sched_ext (patched kernel, VM)

> 2026-11-16. Sub-agent `kport`. User authorization (verbatim): "I authorize you to patch and
> build a kernel in a worktree and to test it in a VM, not on the host" (« je t'autorise à
> patcher et compiler un noyau dans un worktree et à le tester en VM, pas sur l'hôte »).
> **All measurements in this document come from a QEMU/KVM VM**; nothing was loaded or
> installed on the host, no `sudo`.

## 1. Question

Do Aegis's remaining gaps against EEVDF (rpc client/server −8%, rpc chain −6%, hackbench
+10% duration, probe median +12 to 16%) come from the sched_ext/BPF **mechanism**
(≈ 2.2 µs of BPF per wakeup, `docs/phase-07.md`) or from the **policy**? And do its gains (probe
tail under saturation: p99.9 2,735 µs under EEVDF, ~57 µs under Aegis, R1 of Phase 21)
survive inside the kernel? Method: port the core of the `p10` profile into `kernel/sched/fair.c`,
behind `SCHED_FEAT`s, and compare **in the same VM, with the same kernel binary**:
EEVDF (all features off), Aegis in the kernel, Aegis via sched_ext.

## 2. The patch

- Base: Linux v7.2.11 (`a2de78ee`, the host's version), git worktree
  `~/dev/AEGIS-kernel`, branch `aegis-fair` (the `third_party/linux` repository is not
  modified). Patch exported with `git format-patch` into `~/dev/AEGIS-kernel-out/`.
- Files: `kernel/sched/fair.c` (classifier and policy), `features.h` (9 `SCHED_FEAT`s),
  `include/linux/sched.h` (`struct sched_aegis` in `task_struct`, ~120 bytes), `core.c`
  (reset at fork, 1 line), `sched.h` / `debug.c` (debugfs tunables and counters,
  `aegis.*` fields in `/proc/<pid>/sched`).
- **All features are off by default**: the kernel is then identical to EEVDF (the only path
  changes when everything is off are static-key tests). Live toggle:
  `echo AEGIS_X > /sys/kernel/debug/sched/features` (or `NO_AEGIS_X`).
- Tunables (`/sys/kernel/debug/sched/`): `aegis_lat_slice_ns` (100,000), `aegis_lat_timer_ns`
  (250,000, as in `p10`), `aegis_head_pm` (30, as `clamp_head_pm` in `p10`), `aegis_sync_ns`
  (50,000, as `--sync-learn-us`). Counters: `aegis_stats` (`windows`, `preempt`, `victim`,
  `tick`, `timer_arm`, `timer_end`, `head`, `sync_strip`, `sync_keep`, `ineligible` = preemption
  wanted but wakee not eligible, `lat_wait` = latency-class wakeup without preemption).
- Size: 6 files, +635 / −7 lines (of which ~560 in `fair.c`); commit `ac97484c`;
  `checkpatch`: 0 code warnings (remaining: message line length, no `Signed-off-by`, left to
  the author).
- The kernel version natively benefits from the ttwu *wakelist* (remote wakeup queued on the
  target CPU and processed by IPI), which sched_ext refuses by default (§4.4).

### 2.1 Mechanism-by-mechanism mapping

Principle: sched_ext imposes its own queues (DSQs) and its own fairness; in the kernel, we keep
the per-CPU queues and **EEVDF's fairness (lag, eligibility)**, and express the Aegis policy
through EEVDF's levers: request size (virtual deadline), wakeup preemption, placement.

| `p10` mechanism (BPF) | kernel equivalent | `SCHED_FEAT` |
|---|---|---|
| r3 classifier (`taskwin.bpf.h`, ADR 0009): 100 ms windows, duration-weighted EWMA, log-scale burst, rules, hysteresis, 3 observation windows, 200 ms confirmation | port **identical in integer arithmetic** (`aegis_classify`, same thresholds and constants). Events: wakeup = `enqueue_task_fair(ENQUEUE_WAKEUP/DELAYED)`, entry = `set_next_task_fair`, exit = `put_prev_task_fair` (blocked if dequeued or `sched_delayed`, S/D state read from `__state`), CPU time taken from `se.sum_exec_runtime` as in BPF. Difference: the window also rolls **at the tick** (in BPF only at the task's own events: a hog alone on its CPU stayed `unknown`). All tasks are classified (not only `SCHED_EXT`) | `AEGIS_CLASSIFY` (prerequisite of the others) |
| B — LAT queues (latency + `unknown`) served before BATCH, `lat_burst` = 4 anti-starvation | tasks of the "LAT queue" (latency and `unknown` classes) request a **short slice** (`aegis_lat_slice_ns`, 100 µs): earlier virtual deadline, hence picked first among eligible tasks; `PREEMPT_SHORT` and `RUN_TO_PARITY` (protection reduced to the smallest queued slice) do the rest. The `lat_burst` anti-starvation is **replaced by EEVDF eligibility** (a task that has received more than its share waits) | `AEGIS_LAT_SLICE` |
| Bounded queue head (`clamp_head_pm` = 30): a light sleeper (CPU share ≤ 3%) enters at the head | at wakeup (including requeue of a `sched_delayed` task), a light sleeper **forgets its negative lag** (placed at V) and its deadline is pulled to just before the earliest one in the queue. The load that jumps the queue stays bounded by the low CPU share of these tasks, as in BPF | `AEGIS_HEAD` |
| A — wakeup preemption of a `cpu_bound` task by a latency-class task (`SCX_ENQ_PREEMPT`) | in `wakeup_preempt_fair`: if the wakee is latency class and the current task `cpu_bound`, slice protection cancelled, wakee set as *next buddy*, `resched`. **Only if the wakee is eligible** (otherwise the pick would not choose it: preempting would be a wasted context switch). Also when a `resched` is **already pending** on that CPU (`aegis_preempt_pending`): EEVDF then exits `wakeup_preempt_fair` early and the following pick could give the CPU back to the still-protected hog (first VM try: probe p99.9 316 µs under 2N, against 13.9 µs once fixed, `vm/results/20261116T061624Z-kfair-smoke` then `20261116T062621Z-kfair-smoke`, one round each) | `AEGIS_PREEMPT` |
| A — victim search (`find_victim`, `victim_order` = prev, `reserved` reservation) | in `select_task_rq_fair`, after `select_idle_sibling`: if no idle CPU was found, the latency-class task goes to a CPU running a `cpu_bound` task (target, previous CPU, then all allowed CPUs starting from the target; in BPF the scan starts from CPU 0). Per-CPU reservation (`cmpxchg`), released at task switch, like `cpu_ctx.reserved`. A sync wakeup kept on the waker's CPU stays there (in BPF, `select_cpu` inserts it directly) | `AEGIS_VICTIM` |
| E — tick bound: if LAT is waiting and the current task is not latency class, slice set to 0 | at the tick: if EEVDF's pick **without slice protection** would be a LAT-queue task, the protection of the current (non-latency) task is cancelled and `resched`. LAT is local to the CPU (no global queue) | `AEGIS_TICK` |
| E' — 250 µs LAT timer (global `bpf_timer`, `SCX_KICK_PREEMPT` to `cpu_bound`/`mixed` CPUs) | one `hrtimer` **per CPU**, armed when a LAT-queue wakeup did not preempt a `cpu_bound`/`mixed` current task; on expiry, same test as E on that CPU. Difference: in BPF, the LAT queue is global and the timer commandeers any compute CPU; here it acts only on the CPU where the task waits (EEVDF's *newidle* balancing remains the only way to move it) | `AEGIS_LAT_TIMER` |
| Sync guard (ADR 0015) + sync learning (ADR 0019) | in `select_task_rq_fair`, `WF_SYNC` is trusted (for `wake_affine`) only if the waker is latency class, or, after 4 samples, if its learned score (1/8 EWMA of "blocked within 50 µs after its sync wakeup") ≥ 768/1024. Resolution in `put_prev_task_fair` as in `stopping()`. NB: in EEVDF, `WF_SYNC` stacks the wakee on the waker's CPU only if no idle CPU exists in the LLC; the expected effect is weaker than in BPF | `AEGIS_SYNC` |
| `kthread_boost` (ADR 0017) | a kernel thread bound to one CPU preempts at wakeup (if eligible). In partial mode it was moot; here all tasks are affected | `AEGIS_KTHREAD` |

**Not ported, because native in EEVDF** (to keep in mind for interpretation):
- `fair_keep` (ADR 0018): EEVDF natively respects `nice` weights;
- `victim_local` and `victim_drain` (ADR 0016): a preempted task stays in its CPU's queue
  (no shared DSQ to drain, hence no "watchdog"-type starvation);
- `prev_idle` (ADR 0016): `select_idle_sibling` already takes the idle previous CPU (if it shares
  the target's cache) before looking for a free core;
- D (SMT placement, waking an idle CPU): `select_idle_core` / `has_idle_cores` and
  load balancing do it natively; the VM has no SMT (`threads=1`);
- `fast_select`: `SIS_UTIL` already bounds the idle-CPU scan under saturation;
- C (per-class slices): off in `p10`;
- the 6.12 workaround: moot.

**Deliberately not ported**: the global LAT queue (structurally incompatible with per-CPU
queues without active migration), the `lat_burst` anti-starvation (replaced by eligibility),
Aegis's own vtime (replaced by EEVDF's). None of the disabled options of `p10`.

## 3. Method (VM)

- Kernel: `x86_64_defconfig` + `kernel/configs/kvm_guest.config` + `vm/kfair/kfair.config`
  (scheduling options copied from the host: `PREEMPT=y` + `PREEMPT_DYNAMIC`, HZ = 1000,
  `NO_HZ_FULL`, `SCHED_HRTICK` (hence `HRTICK` active as on the host), `SCHED_CORE`,
  `SCHED_CACHE`, `SCHED_AUTOGROUP`, `FAIR_GROUP_SCHED`, `CFS_BANDWIDTH`, `UCLAMP`, `NUMA`, THP
  `always`; sched_ext + BTF). BTF: `pahole` v1.32 built from source in
  `~/dev/AEGIS-tools` (no `pacman`). Script: `vm/kfair/build-kernel.sh`.
- VM: `vm/kfair/run-vm.sh`; `qemu -enable-kvm -cpu host -smp 16,sockets=2,cores=8,threads=1
  -m 8G` (two LLCs of 8 vCPUs, no SMT), host root over 9p **read-only**
  (`rootfstype=9p`, `multidevs=remap`), tmpfs for `/tmp`, `/run`, `/var`, writable 9p share
  for results, `init=vm/kfair/guest-init.sh` (root in the guest, shutdown via
  `sysrq-o`). Binaries (aegis-sched, wakeup-probe, synth-load) copied before boot into
  `~/dev/AEGIS-kbuild/guest-bin/<id>/` (sha256 in `campaign.json`).
- Configurations, **same kernel, same boot**: `eevdf` (all `AEGIS_*` off), `kaegis`
  (all on), `scx` (all off, `aegis-sched start` = `p10` in partial mode, workloads under
  `chrt -e 0`). Order rotated by one position per round, 3 rounds. Ablation: `kaegis` against
  `abl-X` (all on except `AEGIS_X`).
- Workloads (N = 16 vCPUs): W1 probe (1 ms period + 1 ms jitter, 10 s) under 2N `stress-ng` hogs;
  W2 probe under N/2 hogs; W3 `perf bench sched messaging -g 16 -l 5000` + probe; W4
  `synth-load rpc --clients 16 --servers 3 --req-us 20` (scaled from 24/4 on 24 CPUs); W5 rpc
  chain `--clients 16 --servers 3 --backends 2 --req-us 10 --backend-us 10 --think-us 200`;
  W6 throughput of N hogs alone; W7 `nice` compliance (nice 0 against nice 19 pinned on one CPU,
  expected nice 0 share: 1024/1039 = 98.6%).
- Contract: `vm/results/<UTC>-kfair-<mode>/` contains `campaign.json` (commit, sha256 of the
  patch, of the `.config` and of the bzImage, qemu version, binaries), `plan.sh`, `kernel.patch`,
  `kernel.config`, `runs.jsonl`, `raw/` (raw outputs, `features` and `aegis_stats` counters
  before/after each run, classes seen by the classifier, aegis-sched logs and `stats.json`),
  `guest.log`, `console.log`, `summary.md` (`vm/kfair/summary.py`, median [min..max]).

## 4. Results

All campaigns: kernel `aegis-fair` `ac97484c` (patch sha256 `f9b0940c…`, identical to the
exported file), same bzImage (`dbedf65c…`), VM 16 vCPUs / 2 sockets / 8 GiB, 0 sched_ext
ejections (`SCX_EXIT_UNREG` at each stop), no kernel warning in `dmesg.txt`.
Project noise rule (`docs/synthesis.md` §3.4): a difference is retained only if it exceeds
max(10%, relative spread of the rounds).

### 4.1 Main campaign — `vm/results/20261116T063536Z-kfair-main/`

3 rounds, rotated order (eevdf, kaegis, scx / kaegis, scx, eevdf / scx, eevdf, kaegis), 63 runs,
all `rc = 0`. Median [min..max] (n), Δ = difference of the median from `eevdf`:

| metric | eevdf | kaegis | scx |
|---|---|---|---|
| W1 probe, 2N hogs: p50 (µs) | 3.33 [3.23..3.33] (3) | 3.42 [3.35..4.04] (3) (+3%) | 3.98 [3.92..5.24] (3) (+19%) |
| W1 probe, 2N hogs: p99 (µs) | 10.2 [10.1..10.7] (3) | 8.96 [8.35..9.36] (3) (-12%) | 9.98 [9.68..10.3] (3) (-2%) |
| W1 probe, 2N hogs: p99.9 (µs) | 2,006 [1,953..2,158] (3) | 14.2 [12.7..19.4] (3) (-99%) | 15.7 [13.7..16.1] (3) (-99%) |
| W1 throughput of the 2N hogs (bogo/s) | 24,700 [24,565..24,792] (3) | 24,767 [24,702..24,822] (3) (+0%) | 24,720 [24,681..24,743] (3) (+0%) |
| W2 probe, N/2 hogs: p50 (µs) | 9.67 [8.92..10.1] (3) | 8.66 [8.18..8.77] (3) (-10%) | 9.80 [8.95..9.91] (3) (+1%) |
| W2 probe, N/2 hogs: p99 (µs) | 25.1 [20.5..25.8] (3) | 26.9 [17.6..27.3] (3) (+7%) | 27.7 [26.8..28.8] (3) (+11%) |
| W2 probe, N/2 hogs: p99.9 (µs) | 31.2 [30.9..79.4] (3) | 41.0 [30.0..54.4] (3) (+31%) | 45.3 [34.8..80.2] (3) (+45%) |
| W2 throughput of the N/2 hogs (bogo/s) | 13,941 [13,937..13,956] (3) | 13,970 [13,951..13,974] (3) (+0%) | 13,958 [13,957..13,965] (3) (+0%) |
| W3 hackbench: duration (s) | 3.12 [3.12..3.17] (3) | 3.64 [3.61..3.68] (3) (+17%) | 3.76 [3.75..3.86] (3) (+21%) |
| W3 hackbench: probe p50 (µs) | 7.46 [7.08..7.48] (3) | 7.25 [7.11..7.33] (3) (-3%) | 8.04 [8.02..8.07] (3) (+8%) |
| W3 hackbench: probe p99.9 (µs) | 2,746 [2,491..2,986] (3) | 1,049 [266..1,085] (3) (-62%) | 3,960 [3,144..5,201] (3) (+44%) |
| W4 rpc: requests/s (/s) | 118,332 [118,014..118,475] (3) | 117,537 [117,072..117,627] (3) (-1%) | 110,863 [110,843..110,910] (3) (-6%) |
| W4 rpc: latency p50 (µs) | 118 [110..121] (3) | 122 [114..123] (3) (+4%) | 125 [122..129] (3) (+6%) |
| W4 rpc: latency p99 (µs) | 257 [256..257] (3) | 258 [258..267] (3) (+1%) | 282 [274..284] (3) (+10%) |
| W4 rpc: latency p99.9 (µs) | 269 [268..271] (3) | 267 [266..274] (3) (-1%) | 295 [294..295] (3) (+9%) |
| W5 rpc chain: requests/s (/s) | 57,288 [57,260..57,322] (3) | 56,886 [56,872..56,972] (3) (-1%) | 53,709 [53,643..53,755] (3) (-6%) |
| W5 rpc chain: latency p50 (µs) | 64.9 [64.8..65.0] (3) | 66.5 [66.4..66.6] (3) (+2%) | 79.6 [79.6..79.6] (3) (+23%) |
| W5 rpc chain: latency p99 (µs) | 182 [181..182] (3) | 186 [185..187] (3) (+2%) | 232 [229..234] (3) (+28%) |
| W5 rpc chain: latency p99.9 (µs) | 232 [231..234] (3) | 236 [235..241] (3) (+2%) | 411 [389..421] (3) (+77%) |
| W6 throughput, N hogs alone (bogo/s) | 24,488 [24,207..24,791] (3) | 24,568 [24,159..24,806] (3) (+0%) | 24,675 [24,507..24,739] (3) (+1%) |
| W7 nice 0 against nice 19: nice 0 share (expected 98.6) (%) | 94.1 [94.0..95.1] (3) | 94.4 [94.4..95.1] (3) (+0%) | 97.4 [97.3..97.4] (3) (+4%) |

Reading (VM, 3 rounds):
- **The headline gain survives in the kernel.** Probe under 2N hogs: p99.9 2,006 µs (EEVDF) →
  14.2 µs (Aegis in the kernel) ≈ 15.7 µs (Aegis via sched_ext), hog throughput unchanged. The VM
  reproduces the host's EEVDF pathology (p99.9 ~2 ms) and the effect of Aegis.
- **The cost on the probe median comes from the mechanism.** W1 p50: +3% in the kernel (within
  noise), +19% via sched_ext (beyond the 10% band, disjoint ranges).
- **The rpc regressions come from the sched_ext mechanism, not from the policy.** W4 rpc: −1%
  (kernel) against −6% (sched_ext); W5 rpc chain: −1% against −6%, and p99.9 +2% against
  +77%, p50 +2% against +23%. The ranges do not overlap. With the same classifier
  and the same preemption rules, the kernel version is on par with EEVDF.
- **Hackbench: the cost comes mostly from the policy.** W3 duration +17% (kernel) against +21%
  (sched_ext): most of the overhead remains without sched_ext. The ablation (§4.2) attributes it to
  `AEGIS_LAT_SLICE` (short slices for hackbench tasks classified latency or `unknown`).
  In exchange, the probe under hackbench gains in the kernel (p99.9 −62%, wide range
  266..1,085 µs) whereas it loses via sched_ext (+44%).
- W2 (N/2 hogs, free CPUs): everything within noise (p99.9 between 30 and 80 µs depending on the round).
- W6 throughput and W7 `nice`: the kernel version keeps EEVDF's behavior (94.1% against 94.4%
  for nice 0; the theoretical value of 98.6% is reached by no configuration in
  this VM, sched_ext comes closest with 97.4%).

Kernel counters (delta per workload, round 1; `summary.json` → `kstats`): W1 7,142
forced preemptions, 2,442 slice ends at the tick, 12 by the timer, 5 refusals for
non-eligibility; W3 61 k preemptions, 38 k placements on a victim, 13 k refusals for
non-eligibility, 1.8 M latency-class wakeups without preemption; W4/W5 2.3 to 2.7 M sync
hints ignored, 161 k kept (W5, learned). Classes seen by the classifier (`raw/*-W1.classes.txt`):
probe measurement thread `interactive` (e_cpu 2–3 ‰, ~665 wakeups/s), hogs `cpu_bound`
(e_cpu 999 ‰).

### 4.2 Ablation — `vm/results/20261116T065229Z-kfair-ablation/`

2 rounds, `kaegis` against `abl-X` (all on except `AEGIS_X`), W1–W5. Medians (2 rounds,
[min..max] in `summary.md`) of the metrics that move:

| config | W1 p99.9 (µs) | W1 p99 (µs) | W3 duration (s) | W3 probe p99.9 (µs) |
|---|---|---|---|---|
| kaegis (all) | 16.6 | 9.3 | 3.64 | 268 |
| without LAT_SLICE | 17.0 | 9.5 | **3.22** | **2,706** |
| without PREEMPT | **504** | **208** | 3.74 | 537 |
| without VICTIM | 13.6 | 7.9 | 3.83 | 126 |
| without TICK | 14.8 | 9.0 | 3.73 | 391 |
| without LAT_TIMER | 41.3 [15.2..67.4] | 10.5 | 3.66 | 646 |
| without HEAD | 15.0 | 8.8 | 3.68 | **1,257** |
| without SYNC | 14.0 | 8.5 | 3.66 | 548 |
| without KTHREAD | 15.5 | 8.8 | 3.61 | 1,038 [479..1,597] |

- `AEGIS_PREEMPT` carries the gain under saturation (without it: p99.9 504 µs, p99 208 µs).
- `AEGIS_LAT_SLICE` is both the cause of the hackbench overhead (without it: 3.22 s, at the level
  of EEVDF's 3.12 s) and of the probe's protection under hackbench (without it: 2,706 µs, EEVDF
  level). It is a trade-off of the policy, not of the mechanism. On the host, the main agent
  attributes EEVDF's advantage under hackbench to *wake-affine* locality (less contention on
  the receiving socket's wait-queue lock, fewer remote slab frees); in
  the kernel, the features that touch this placement (`AEGIS_SYNC`, `AEGIS_VICTIM`) do not change
  the duration beyond noise (3.66 and 3.83 s against 3.64 s): it is the short slice (more
  context switches between hackbench tasks) that costs here.
- `AEGIS_HEAD` matters for the probe under hackbench (1,257 µs without it); `AEGIS_LAT_TIMER` for
  the tail under saturation (one round out of two at 67 µs without it).
- `AEGIS_VICTIM`, `AEGIS_TICK`, `AEGIS_SYNC`, `AEGIS_KTHREAD`: no effect beyond noise on
  these workloads (W3 probe p99.9 very scattered from one round to the next). W4/W5: no feature
  moves throughput by more than 0.3%.

### 4.3 Mechanism control — `vm/results/20261116T072538Z-kfair-mech/`

3 rounds, rotated order, 48 runs all `rc = 0`. `scxsimple` = `aegis-sched start --policy simple`
(the Phase 01 policy: one vtime DSQ, default placement on an idle CPU, no
wakeup preemption): it keeps only the **mechanism** of sched_ext (ext class, DSQ, BPF).

| metric | eevdf | scxsimple | scx | kaegis |
|---|---|---|---|---|
| W1 probe, 2N hogs: p50 (µs) | 4.00 [3.10..4.44] | 1,152 [1,040..1,155] | 5.22 [3.85..5.34] (+30%) | 3.53 [3.35..3.60] (−12%) |
| W1 probe, 2N hogs: p99.9 (µs) | 1,889 [1,820..2,556] | 10,837 [9,749..15,615] | 16.0 [13.0..16.7] | 15.8 [12.8..68.8] |
| W3 hackbench: duration (s) | 3.10 [3.03..3.14] | 7.11 [7.10..7.22] | 3.76 (+21%) | 3.65 (+18%) |
| W3 hackbench: probe p99.9 (µs) | 2,801 [2,776..4,097] | 3,507 | 4,555 [2,906..5,724] | 502 [461..1,384] |
| W4 rpc: requests/s | 117,937 [117,915..118,173] | 111,792 (−5%) | 110,694 (−6%) | 117,127 (−1%) |
| W4 rpc: p99.9 (µs) | 272 [264..663] | 21,015 | 293 | 269 |
| W5 rpc chain: requests/s | 57,244 [57,196..57,348] | 54,263 (−5%) | 53,858 (−6%) | 56,853 (−1%) |
| W5 rpc chain: p50 / p99.9 (µs) | 65.1 / 234 | 75.6 / 305 | 79.2 / 355 | 66.9 / 238 |

(Full table, with min..max for each cell: the folder's `summary.md`.)

Reading:
- **rpc**: `scxsimple` loses almost as much as Aegis via sched_ext (W4 −5% against −6%, W5 −5%
  against −6%), whereas Aegis in the kernel is at −1%. The rpc throughput deficit goes with
  running under sched_ext, whatever the BPF policy. (The `scxsimple` tail in W4,
  p99.9 21 ms, is this policy's 20 ms slice without preemption, not the mechanism.)
- The main campaign is reproduced (W1 p99.9: kaegis 15.8, scx 16.0, EEVDF 1,889 µs;
  W3 duration +18% and +21%; W4/W5 −1% and −6%).
- **W1 p50**: +30% via sched_ext, −12% in the kernel (disjoint ranges): the probe's median
  overhead is on the sched_ext side.

### 4.4 sched_ext with `--queued-wakeup` (4th configuration)

Requested by the main agent: under sched_ext, the kernel refuses the ttwu *wakelist*
(`ttwu_queue_cond()` → `scx_allow_ttwu_queue()`) unless the scheduler sets
`SCX_OPS_ALLOW_QUEUED_WAKEUP`; the fair class has it natively. Configuration `scxqw` =
`aegis-sched start --queued-wakeup` (`qw` mode of `run-vm.sh`).

`vm/results/20261116T083318Z-kfair-qw/`: 3 rounds, rotated order, 84 runs all `rc = 0`, 0
ejections (`SCX_EXIT_UNREG` at each stop), no warning in `dmesg.txt`.

| metric | eevdf | kaegis | scx | scxqw |
|---|---|---|---|---|
| W1 probe 2N: p99.9 (µs) | 2,252 | 14.2 | 13.4 | 13.8 |
| W1 probe 2N: p50 (µs) | 4.28 | 4.54 (+6%) | 4.99 (+17%) | 4.82 (+13%) |
| W3 hackbench (s) | 3.09 | 3.61 (+17%) | 3.76 (+22%) | **3.47 (+12%)** |
| W4 rpc (req/s) | 118,162 | 117,519 (−1%) | 111,407 (−6%) | **115,017 (−3%)** |
| W4 rpc p99.9 (µs) | 265 | 268 | 290 | 279 |
| W5 rpc chain (req/s) | 57,272 | 56,889 (−1%) | 53,952 (−6%) | 54,571 (−5%) |
| W5 p50 / p99.9 (µs) | 64.9 / 234 | 66.5 / 239 | 78.8 / 327 | 76.0 / 296 |

Reading: in the VM, `--queued-wakeup` recovers about half of the rpc gap attributable to
sched_ext (W4 −6 → −3%), little on the chain (−6 → −5%), and brings hackbench from +22 to +12%
(below the kernel version). On the host (24 CPUs, SMT), the same flag recovers more (R8 −9 → −2%,
R9 −7 → −2.5%, `docs/phase-28.md`): in the VM, the *wakelist* IPI is an exit to
the hypervisor, more expensive than natively. The rest of the gap (rpc chain above all: p50 +17% against
+2% in the kernel) remains specific to the sched_ext path.

## 5. Limitations

- **VM only, never the host.** 16 vCPUs shared with the host (24 CPUs), no SMT in
  the guest (`threads=1`: vCPUs are arbitrary host threads), `kvm-clock` clock, no
  frequency governor in the guest. Absolute values are not the host's (e.g.
  hackbench 3.1 s for `-g 16 -l 5000`); only **comparisons in the same VM, same kernel,
  same boot** are interpreted. The host may have run other workloads during the runs
  (VM runs go through `devlock build`, which waits for measurement campaigns to finish, but
  the main agent sometimes compiles).
- **Root over 9p**: binaries and libraries are read via virtio-9p (`cache=loose`); only
  workloads without disk I/O are measured (no kernel build, no SQLite or
  disk reads, no energy).
- **Rounds**: 3 (main), 2 (ablation); the 10 s probe gives ~6,600 samples, i.e. ~7
  beyond p99.9: a ranking value, not a precise one. W3 (probe under hackbench) and W2 p99.9 are
  very scattered from one round to the next.
- **The port is not a copy**: fairness remains EEVDF's (lag, eligibility), the LAT queue
  is local to each CPU, `lat_burst` does not exist. "Aegis in the kernel" is therefore the
  Aegis policy expressed within EEVDF; the gaps between `kaegis` and `scx` mix the cost of the
  sched_ext/BPF mechanism and these structural differences (the `scxsimple` control of §4.3
  partly isolates the mechanism).
- **Partial mode** for `scx` (as on the host); `kaegis` applies to all tasks of
  the guest (including kernel threads, few here).
- **Not tested**: S6 (cache walk), real applications R1–R7, energy, nested cgroups
  (everything runs in the guest's root group), `SCHED_BATCH`/`SCHED_IDLE`, hotplug, kernel without
  `HRTICK`, other values of `aegis_lat_slice_ns`.
- Two initial "smoke" campaigns are **invalid** and kept for the record:
  `20261116T055912Z-kfair-smoke` and `20261116T060256Z-kfair-smoke` (`stress-ng` refused to
  start, current directory not writable: no hog was running). `20261116T060450Z`,
  `…061341Z`, `…061624Z` predate the `aegis_preempt_pending` fix (different kernel,
  `campaign.json` says so); `…062621Z` is the first try of the final kernel (before the purely
  cosmetic amend of the commit: same code). For these last three, the kernel tree was
  modified and uncommitted (`dirty_files` = 1): `kernel.patch` and `patch_sha256` there describe only
  the committed part (fixed afterwards in `run-vm.sh`: diff of the working tree).

## 6. Installation on the host (documented, **not done**)

Nothing was installed. If the user wanted to test on the host (their decision to make:
reboot, kernel, boot configuration, all forbidden without explicit consent):

1. Build a full kernel from the host's configuration rather than from the
   VM configuration: `zcat /proc/config.gz > $KOBJ/.config`, `make olddefconfig`, suffix
   `CONFIG_LOCALVERSION="-aegis"`, then `make -j24 bzImage modules` (BTF with the `pahole` from
   `~/dev/AEGIS-tools`).
2. Install **alongside** the Arch kernel (without touching `linux` or its initramfs):
   `make modules_install` (→ `/lib/modules/7.2.11-aegis`), copy the bzImage to
   `/boot/vmlinuz-linux-aegis`, generate `/boot/initramfs-linux-aegis.img` with a dedicated
   `mkinitcpio` preset.
3. Add a **separate boot entry** (systemd-boot: `/boot/loader/entries/aegis.conf`,
   or GRUB: `grub-mkconfig`) and **keep the Arch entry as default**; boot once only
   into the new entry (`systemctl reboot --boot-loader-entry=aegis.conf`, or
   `grub-reboot`), so that a failure falls back to the Arch kernel at the next reboot.
4. Risk specific to this host: remote access via Tailscale SSH over Wi-Fi only
   (`AGENTS.md`); a kernel that does not boot or lacks the Wi-Fi driver cuts access. Do it
   only with the user present. All `AEGIS_*` features are off at boot:
   the kernel behaves like EEVDF as long as nothing is written to `features`.

## 7. Checklist

- [x] Design note and mechanism mapping (§2).
- [x] Patch in a separate worktree, built, exported (`~/dev/AEGIS-kernel-out/`).
- [x] BTF (pahole built from source): three-way comparison (EEVDF, kernel, sched_ext).
- [x] Main campaign 3 rounds, rotated order; ablation 2 rounds.
- [x] `scxsimple` mechanism control (§4.3), 3 rounds.
- [x] 4th configuration `scxqw` (`--queued-wakeup`, §4.4).
- [ ] Host: not tested (outside authorization).
