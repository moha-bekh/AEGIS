# KERN-02 — Variant A: Aegis as its own scheduling class (plan step 9), design note

> 2026-11-23. Plan step 9 ("A: Aegis as a full fair-class replacement, Project C-style, in a VM").
> User: "ok go tous faire". Status: A3 measured and shipped in `linux-aegis` aegis2 (2026-12-04); A2 built and measured, stopped by its go criterion. Nothing on the host.

## Where step 8 left it
KERN-01 put the Aegis policy inside the fair class as 14 `SCHED_FEAT`s (patches 0001–0005). In the
VM it keeps the latency gains of the sched_ext version, handles short-lived tasks better
(p99 ÷19 against ÷2.8), and costs 0.6–1.4% of client/server throughput against 4% for sched_ext.
Hackbench is at +3%. So variant B already reaches step 9's stated goal ("minimal overhead without
sched_ext"). Step 9 is only worth its cost if it answers a question B cannot.

## The options
| option | what it is | size | what it would tell us |
|---|---|---|---|
| A1 Project C-style | replace `core.c`'s run queues and `fair.c` with Aegis's own design (BMQ/PDS replace the whole core) | 10k+ lines, weeks; a rebase per kernel release | whether Aegis's per-class queues beat EEVDF's tree at the core level |
| A2 native class | a new `sched_class` between `rt` and `fair` for `SCHED_NORMAL` tasks, written like Aegis's sched_ext design: a per-CPU latency FIFO, per-LLC shared queues for the rest, Aegis's victim choice and slices; `fair` keeps `SCHED_BATCH`/`IDLE` and cgroup groups | 2–4k lines, several days to a first VM run | the cost of Aegis's queue design without BPF or sched_ext glue: if A2 ≈ sched_ext, the 4% are the design; if A2 ≈ B, they were the sched_ext path |
| A3 pick replacement | inside `fair.c`, `AEGIS_PICK`: latency-class entities kept in the tree for `avg_vruntime` but picked from a FIFO list first, with a starvation bound; EEVDF picks the rest | ~300 lines, a day | whether ordering latency tasks FIFO (sched_ext Aegis) instead of by deadline (B) changes the tails; B's `AEGIS_HEAD` already approximates it |

Phase 28 and Phase 42 already showed that most of the sched_ext throughput gap is the
sched_ext wakeup path, not the Aegis policy, so A2's main question is largely answered.

## Proposal
1. **A3 first** (a day, VM): the only open policy question B leaves is FIFO versus deadline
   ordering of latency tasks. Same harness (`vm/kfair`, mode `b8`), configurations `kaegis` and
   `kaegis+pick`.
2. **A2 only if A3 shows a gain B cannot reach**, with a go/no-go after the first VM campaign:
   go if it beats B on at least one of W1 p99.9 / W9 p99 / hackbench without losing on rpc.
3. **A1 is not planned**: a core rewrite per kernel release is a maintenance burden with no
   measured gain to justify it.

Step 10 (`linux-aegis`, `packaging/linux-aegis`) does not wait for step 9: it ships variant B.

## A3 results (`vm/results/20261204T121418Z-kfair-b8`)
- **Patch.** `AEGIS_PICK`, patch 0007 (`vm/kfair/patches/aegis-fair-7.3/`, kernel commit
  `ff98b19cc`, about 80 lines).
  - Waiting latency-class tasks join a per-rq FIFO at wakeup, migration or preemption, and are
    picked from it first, ignoring EEVDF eligibility.
  - After 8 FIFO picks in a row with other tasks waiting, one EEVDF pick.
  - Off by default, even with `SCHED_AEGIS_DEFAULT`.
- **Campaign.** VM b8 (16 vCPUs, 2 sockets), 3 rounds, `eevdf`, `kaegis` (variant B: all other
  `AEGIS_*` on) and `kpick` (B + `AEGIS_PICK`). No kernel warning in `dmesg` or on the console.
  A 1-round smoke (`20261204T121248Z-kfair-b8`) came first.

| median of 3 | EEVDF | B (`kaegis`) | B + FIFO (`kpick`) |
|---|---|---|---|
| W9 interactive + short tasks: p99 (µs) | 2,442 | 199 | **106** |
| W9 short tasks completed | 1,568 | 1,568 | **1,696** |
| W3 hackbench: probe p99.9 (µs) | 3,646 | 85 | **46** |
| W3 hackbench: duration (s) | 3.19 | 3.31 | 3.32 |
| W2 probe, N/2 hogs: p99 (µs) | 28.3 | 30.6 | **17.9** |
| W1 probe, 2N hogs: p99.9 (µs) | 2,346 | 15.3 | 15.4 |
| W8 interactive + N hogs: p99 (µs) | 1,108 | 9.9 | 9.6 |
| W4 rpc: requests/s | 118,908 | 116,738 | 116,429 |
| W5 rpc chain: requests/s | 57,415 | 56,964 | 56,947 |

- **Where FIFO wins.** Ordering latency tasks FIFO, as the sched_ext version does, halves the two
  tails that B handled worst (W9 p99, hackbench probe). It also removes B's cost on short tasks:
  1,696 completions, EEVDF's best round. That cost was the deadline order, not the policy as a
  whole, contrary to what KERN-01 concluded.
- **Where it changes nothing.** W1, W8 and the hogs' throughput are equal; rpc is within 0.3%.
- **Caveat.** VM, 3 rounds; the W9 and hackbench gains are well outside the round spread
  (106–107 against 183–208 µs; 37–74 against 38–93 µs for hackbench, which overlaps).
- **Decision.** It meets the go rule (beats B on W9 p99 without losing on rpc), so A2 gets its
  first VM campaign. `AEGIS_PICK` is a candidate for `linux-aegis` after a bare-metal check.

## A2 design (2026-12-04, before code)
**Shape.** A new class `aegis_sched_class` placed between `rt` and `fair` in the linker's class
order (`include/asm-generic/vmlinux.lds.h`).
- **Selection.** `__setscheduler_class()` returns it for `SCHED_NORMAL` tasks when
  `CONFIG_SCHED_CLASS_AEGIS=y` and the boot parameter `aegis=1` is set. `SCHED_BATCH`, `SCHED_IDLE`
  and `SCHED_EXT` stay where they are, so `fair` keeps batch and idle work, and the classes
  `fair` serves below Aegis still run whenever Aegis has nothing runnable.
- **Queues.** These mirror the sched_ext version:
  - **Per CPU:** a latency FIFO for the latency classes and *unknown* tasks.
  - **Per LLC:** a shared queue ordered by weighted virtual time, for *mixed* and *cpu_bound*
    tasks; *cpu_bound* tasks get the long slice, as in Aegis's BATCH DSQ.
  - **Why not leave *cpu_bound* tasks in `fair`.** A class below Aegis only runs when Aegis has
    nothing runnable. With mixed work always queued, the hogs would starve: every class above
    `fair` already needs `fair_server` to avoid that. All `SCHED_NORMAL` tasks therefore stay in
    the Aegis class.
- **Policy.** It reuses the classifier, slices, victim choice and gates of KERN-01 (`aegis_cls()`,
  `aegis_lat()`, the gate windows), unchanged.
- **Placement.** `select_task_rq`: the previous CPU if idle, else an idle CPU of the LLC
  (`select_idle_sibling`), else the previous CPU. Balancing: an idle CPU pulls from its LLC
  queue first, then from the busiest CPU of another LLC (`newidle_balance`-like hook in
  `balance`/`pick_task`).
- **Out of scope for the first VM campaign:**
  - cgroup weights and bandwidth: Aegis tasks are accounted in the root task group;
  - NUMA balancing, core scheduling, uclamp, `SCHED_DEADLINE` server interaction beyond what
    `rt` already has.

  The VM b8 workloads do not use them.
- **Go criterion for the first campaign.** Same harness, `eevdf`, `kpick`, `a2`. A2 must beat
  `kpick` on one of W1 p99.9, W9 p99 or hackbench without losing more than 1% on rpc, or it
  stops there: that answers whether a separate class buys anything over the in-fair version.
- **Size.** Estimated 1,500–2,500 lines: class callbacks (about 25), queues, placement and
  pulls, PELT hooks for `cpufreq`, and the selection and boot switch.

## A2 results (`vm/results/20261204T135038Z-kfair-b8`, against `kpick` rerun right after: `20261204T135538Z-kfair-b8`)
- **Code.** Branch `aegis-class-7.3` of `third_party/linux` (worktree `AEGIS-kernel-a2`, removed 2026-12-05), commit `9528f58be`:
  897 lines, mostly the new `kernel/sched/aegis.c` (772 lines), `#include`d from `fair.c` so that
  it reuses the KERN-01 classifier, gates and victim choice.
  - The class is selected by `CONFIG_SCHED_CLASS_AEGIS=y` and the boot parameter `aegis=1`.
  - Per-CPU latency FIFO (classified latency tasks before *unknown*), per-CPU vruntime tree for
    mixed and cpu_bound tasks, idle pulls and a 4 ms busy pull.
  - Not done: PELT and cpufreq, cgroups, NUMA, a DL server against RT starvation.
- **Harness.** `run-vm.sh` takes `KAPPEND` (extra kernel arguments); `guest-init.sh` maps
  `a2` like `kaegis`.
- **Campaign.** VM b8, 3 rounds each; no kernel warning.

| median [min..max] of 3 | B + FIFO (`kpick`) | A2 |
|---|---|---|
| W1 probe, 2N hogs: p99.9 (µs) | 14.7 [13.7..15.1] | **12.1** [12.1..14.1] |
| W2 probe, N/2 hogs: p99.9 (µs) | 37.0 | 32.1 |
| W8 interactive + N hogs: p99 (µs) | 9.9 | 8.8 |
| W3 hackbench: probe p99.9 (µs) / duration (s) | 41.5 / 3.23 | 41.3 / 3.27 |
| W9 interactive + short tasks: p99 (µs) | **106** [106..112] | 358 [278..501] |
| W4 rpc: requests/s | 117,011 | 116,934 |
| W5 rpc chain: requests/s | **56,974** [56,857..56,996] | 55,761 [55,695..55,879] (−2.1%) |
| W5 rpc chain: p99.9 (µs) | 233 | 377 |

- **Decision: stop.**
  - A2 beats `kpick` on W1 p99.9 (−18%, ranges barely overlap).
  - It loses 2.1% on the rpc chain, beyond the 1% allowance, and its W9 tail is 3.4× worse.
- **What it answers.** A separate class buys at most a few µs on the probe tails. The in-fair
  version with FIFO picks (B + A3, `linux-aegis` aegis2) keeps the throughput and the short-task
  tail. So the sched_ext version's remaining cost on throughput is the sched_ext path (Phases 28
  and 42), not the fair class around the policy.
- **Kept.** The branch `aegis-class-7.3` stays in `third_party/linux` for reference, unmerged and unpackaged.

## Bare-metal check of `linux-aegis` aegis2 (2026-12-04, Ryzen 9 3900X)
The user booted `7.3.5-aegis` once (`bootctl set-oneshot`). Boot clean: nvidia 620.73.04
loaded, Tailscale up, no failed unit, `CONFIG_SCHED_AEGIS_DEFAULT=y` (feature states not read:
debugfs needs root, outside the sudoers list).

- `quick.sh --ref-eevdf` on the aegis2 kernel (`20261204T205959Z-quick-ref`): the fair class
  with every `AEGIS_*` feature, 2 rounds.
- `quick.sh --cand ""` (`20261204T210345Z-quick`): Aegis (sched_ext, partial) on the same
  kernel, A/A, 2 paired rounds; no abnormal stop, state back to `disabled`.
- Then a reboot into the stock kernel and `quick.sh --ref-eevdf` the same evening
  (`20261204T212955Z-quick-ref`, 7.3.5-arch1-1, `powersave`; it is the new cached reference).

| quick metric (median of 2) | EEVDF stock | fair + AEGIS_* (aegis2) | Aegis sched_ext on aegis2 |
|---|---|---|---|
| Q1 2N hogs: probe p50 / p99 / p99.9 (µs) | 5.2 / 8.9 / 2,712 | 5.9 / 35.5 / **115** | 6.8 / 11.2 / 27.8 |
| Q1 hog throughput (bogo/s) | 63,395 | 61,567 (−2.9%) | 62,015 |
| Q2 interactive p99 (µs) | 1,633 | **15.7** | 11.3 |
| Q3 build (s) / probe p99 / p99.9 (µs) | 12.1 / 151 / 2,603 | 12.5 (+3.8%) / 75.8 / **284** | 11.6 / – / 52.7 |
| Q4 hackbench (s) / probe p50 / p99 (µs) | 6.28 / 13.0 / 4,096 | 7.04 (+12%) / 27.4 / 2,469 | 6.48 / – / 39.8 |
| Q5 rpc: req/s / p99.9 (µs) | 158,094 / 348 | 153,828 (−2.7%) / 337 | 153,776 / 407 |
| Q6 rpc chain: req/s | 81,993 | 80,839 (−1.4%) | 78,873 |
| Q8 0 A.D. replay (s) / turns > 50 ms | 16.7 / 5 | 19.2 (+16%) / 5.5 | 18.4 / 6 |
| Q9 service chain: req/s | 14,826 | 13,322 (−10%) | 27,168 |

- **Fair + `AEGIS_*` on bare metal, same-day reference.** The tails fall by one to two orders
  of magnitude, as in the VM: probe p99.9 under hogs −96%, interactive p99 −99%, build probe
  p99.9 −89%, hackbench probe p99 −40%. The costs are confirmed: game replay +16%, hackbench
  +12%, service chain −10% req/s, throughput −1.4% to −2.9%, build +3.8%, and the probe p99
  under 2N hogs ×4 (the p50 +14%). The VM did not show the replay and hackbench costs.
- **So aegis2 is not a general-purpose default yet**: it trades throughput for tails, close to
  what the sched_ext version does, but without its Q9 gain (13,322 vs 27,168 req/s).
- **Aegis sched_ext on aegis2** runs normally; against this morning's stock-kernel run
  (`20261204T073738Z-quick`, A) the gaps are within the A/A spread (Q3 p99.9 +82% between
  identical configs).
- **Next:** find which feature costs the replay and hackbench time (features off one by one).
  On bare metal that needs writes to `/sys/kernel/debug/sched/features` (root, not in the
  sudoers list) or a boot parameter per feature; in the VM, check first whether a W-scenario
  close to Q4/Q8 shows the cost at all.

## Where aegis2's costs come from (VM, 2026-12-04/05)
The bare-metal costs (replay, hackbench, service chain) were searched in the VM b8 harness.
- **Harness.**
  - New workloads: W10 is the bare-metal Q8 (0 A.D. non-visual replay, 2000 turns, beside 2N
    hogs; run as uid 1000 because pyrogenesis refuses root). W11 is Q9 (3-stage service chain,
    open loop at 80% of the plain-EEVDF capacity calibrated once per boot, beside N hogs).
  - New configurations: `pabl-X[+Y]` is aegis2 (`kpick`) without `AEGIS_X` (and `AEGIS_Y`);
    `kpick-lsN` is aegis2 with `aegis_lat_slice_ns` = N µs (default 100).
- **The VM shows the costs** (smoke `20261204T213646Z`): hackbench +8%, replay +6%, chain −32%.

**One feature off at a time** (`20261204T213946Z-kfair-pabl`, 16 configurations × 3 rounds,
W3, W10, W11). Only three features moved anything:
- Without `LAT_SLICE`, the chain recovers part of its loss: 16,050 vs 14,220 req/s.
- Without `PICK` (`kaegis`), the chain is at 16,920.
- Without `HEAD`, the replay looked like EEVDF's, but the confirmation below did not repeat it.
- `AUTOBG` must stay: without it, hackbench is slower and its probe tail is EEVDF's.

**Confirmation on every workload** (`20261204T222056Z-kfair-pabl`, 3 rounds, medians):

| | EEVDF | aegis2 | no HEAD | no LAT_SLICE | no HEAD, no LAT_SLICE |
|---|---|---|---|---|---|
| W11 chain (req/s) | 18,100 | 14,200 | 14,160 | **16,880** | 16,460 |
| W3 hackbench (s) | 3.15 | 3.32 | 3.28 | 3.20 | 3.13 |
| W10 replay (s) | 14.6 | 15.8 | 15.7 | 15.1 | 17.0 |
| W1 probe p99.9 (µs) | 1,818 | 50 | 15 | 15 | 22 |
| W9 interactive + short tasks p99 (µs) | 2,826 | **107** | 107 | 1,354 | 1,562 |
| W3 hackbench probe p99.9 (µs) | 2,783 | 71 | 86 | 68 | 1,942 |

- **`LAT_SLICE` (100 µs slices for latency tasks) holds the trade-off.** It costs the chain and
  hackbench, and it is what protects interactive tasks against a stream of short tasks (W9).

**Latency slice sweep** (`20261204T225237Z-kfair-pabl`, 3 rounds, medians):

| | EEVDF | 100 µs (aegis2) | 250 µs | 500 µs | 1,000 µs | LAT_SLICE off |
|---|---|---|---|---|---|---|
| W11 chain (req/s) | 18,430 | 14,120 | 17,410 | 18,790 | **21,960** | 16,430 |
| W9 interactive + short tasks p99 (µs) | 2,669 | **106** | 228 | 482 | 514 | 1,361 |
| W3 hackbench (s) | 3.11 | 3.28 | 3.25 | 3.19 | 3.20 | 3.23 |
| W1 probe p99.9 (µs) | 2,024 | 15.6 | 15.2 | 18.7 | 17.8 | 18.0 |
| W8 interactive + N hogs p99 (µs) | 1,147 | 9.8 | 9.9 | 10.3 | 10.4 | 10.0 |
| W10 replay (s) | 15.0 | 17.0 | 16.8 | 14.7 | 16.9 | 18.0 |
| W5 rpc chain (req/s) | 57,090 | 56,660 | 56,670 | 56,660 | 56,680 | 56,680 |

- **1,000 µs is the best trade-off measured.** The chain goes from −23% to **+19%** against
  EEVDF. Hackbench goes from +5% to +3%. W1 and W8 keep their tails. W9 is 5× worse than at
  100 µs but still 5× better than EEVDF.
- **The replay stays unexplained.** Its spread (14.5 to 18.9 s within one configuration) is
  larger than every gap, so the VM cannot rank it. Only bare metal can.
- **Candidate for `linux-aegis` aegis3:** default `aegis_lat_slice_ns` = 1,000,000. The
  bare-metal quick screen against stock EEVDF decides; that needs the user at the machine.

## Bare-metal check of `linux-aegis` aegis3 (2026-12-05, Ryzen 9 3900X)

aegis3 = aegis2 + patch 0009 (`aegis_lat_slice_ns` defaults to 1,000,000 under
`CONFIG_SCHED_AEGIS_DEFAULT`; value checked in the built source, the debugfs read needs root).
Boots clean (7.3.5-aegis, nvidia 620.73.04, Tailscale up), governor `powersave`.

- `quick.sh --ref-eevdf` on aegis3 (`20261205T053525Z-quick-ref`, saved as
  `aegis3-fair-quick.json`; the cached stock reference was restored afterwards).
- `quick.sh --cand ""` (`20261205T054614Z-quick`): Aegis sched_ext (partial) on aegis3.
- Stock column: `20261204T212955Z-quick-ref` (7.3.5-arch1-1, same governor, 8 h earlier).
  aegis2 columns: `20261204T205959Z-quick-ref` and `20261204T210345Z-quick`.

Medians of 2 rounds, one run each:

| metric | stock EEVDF | fair aegis2 | **fair aegis3** | Aegis ext on aegis2 | Aegis ext on aegis3 |
|---|---|---|---|---|---|
| Q8 replay (s) | 16.65 | 19.25 | **16.82** | 18.42 | 18.33 |
| Q4 hackbench (s) | 6.28 | 7.04 | **6.23** | 6.49 | 6.38 |
| Q9 service chain (req/s) | 14,830 | 13,320 | **21,030** | 27,170 | 27,760 |
| Q3 kbuild (s) | 12.09 | 12.54 | **12.14** | 11.63 | 11.76 |
| Q1 probe p99.9 (µs) | 2,712 | 115 | **13.2** | 27.8 | 17.8 |
| Q2 interactive p99 (µs) | 1,633 | 15.7 | **9.5** | 11.3 | 9.9 |
| Q3 probe p99.9 (µs) | 2,603 | 284 | **319** | 52.7 | 53.5 |
| Q4 probe p99 (µs) | 4,096 | 2,469 | **122** | 39.8 | 122.9 |
| Q5 rpc (req/s) | 158,100 | 153,800 | **154,800** | 153,800 | 154,400 |
| Q6 rpc (req/s) | 81,990 | 80,840 | **81,460** | 78,870 | 79,310 |
| Q9 hogs (bogo ops/s) | 59,070 | 57,830 | **56,550** | 52,530 | 52,930 |

- **The 1 ms slice removes aegis2's costs on bare metal, as the VM predicted.** Replay +1%
  (was +16%), hackbench −1% (was +12%), service chain **+42%** (was −10%), kbuild level.
- **Tails are kept or better.** Q1 p99.9 13 µs vs 2,712; Q2 9.5 vs 1,633; Q4 probe p99 122
  vs 4,096. Q3 p99.9 stays near aegis2 (319 vs 284 µs), 8× better than stock.
- **Throughput:** rpc −1 to −2%, Q9 hogs −4% (the chain takes their CPU).
- **Aegis sched_ext on aegis3** matches aegis2 within run noise (sched_ext replaces the fair
  class for its tasks, so the slice does not reach it).
- **Limits:** one 2-round screen; see the repeat below.

**Repeat of the fair-class screen on aegis3** (`20261205T055405Z-quick-ref`, right after):
service chain 21,020 req/s (+42% again), hackbench 6.29 s (level), kbuild 11.84 s, Q1 p99.9
12.3 µs, Q2 9.0 µs, Q3 p99.9 110 µs, Q4 probe p99 122 µs, rpc −1%. The replay moved: per round
(seconds, from the `.turns` files)

| kernel | round values | median |
|---|---|---|
| stock EEVDF (`20261204T212955Z`) | 16.75, 16.55 | 16.65 |
| fair aegis2 (`20261204T205959Z`) | 20.57, 17.93 | 19.25 |
| fair aegis3 (both runs) | 18.37, 15.27, 19.70, 18.41 | 18.39 |

- **Confirmed:** the chain gain (+42% twice), hackbench and kbuild level, tails kept.
- **Not settled: the replay.** aegis3 is about +10% against stock by median, but its rounds
  spread from 15.3 to 19.7 s while the two stock rounds sit within 0.2 s. A fair comparison
  needs more stock rounds the same day (reboot to stock, then `quick.sh --ref-eevdf` twice) or a
  dedicated replay-only A/B with ≥5 rounds per kernel.

**Replay-only A/B, 7 rounds per kernel, same day** (`quick.sh --ref-eevdf --only Q8 --reps 7`;
aegis3 `20261205T085514Z-quick-ref`, stock 7.3.5-arch1-1 `20261205T092057Z-quick-ref` after a
reboot; cached reference restored after each):

| kernel | rounds (s) | median | mean ± sd | hitches >50 ms per round |
|---|---|---|---|---|
| stock EEVDF | 16.84, 16.17, 16.75, 15.46, 15.73, 16.50, 16.12 | 16.17 | 16.22 ± 0.51 | 4–6 |
| fair aegis3 | 17.93, 18.76, 16.56, 17.03, 17.18, 13.60, 16.14 | 17.03 | 16.74 ± 1.63 | 2–6 |

- **No significant replay cost.** aegis3 is +3% by mean (+5% by median), permutation test
  p = 0.46. aegis2's +16% does not come back.
- **aegis3's replay is less steady** (sd 3× stock), with fewer hitches (median 3 vs 5 per round).
- **Verdict:** aegis3 replaces aegis2 as the `linux-aegis` build: chain +42%, hackbench and
  kbuild level, replay within noise, probe and interactive tails 10–200× lower than stock.

## Acceptance checklist
- [x] design note (this file)
- [x] A3 patch behind `AEGIS_PICK` (off by default), VM b8 campaign
- [x] go/no-go for A2 from that campaign: go
- [x] A2 first VM campaign: stop (rpc chain −2.1%, W9 p99 ×3.4)
- [x] bare-metal boot of aegis2 and quick screen against a same-day stock reference
- [x] VM search for aegis2's costs: `LAT_SLICE` length; 1 ms candidate for aegis3
- [x] bare-metal quick screen of aegis3 (1 ms slice): aegis2 costs gone, tails kept
- [x] repeat of the aegis3 screen: chain +42% and hackbench confirmed
- [x] replay on aegis3 vs stock, 7 rounds each, same day: +3%, p = 0.46 (no significant cost)
