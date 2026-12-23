# Phase 30 — Two defects fixed: nice 19 over-served, wait behind an RT task

> 2026-11-16. Standing user mandate: "implement everything that could improve the
> scheduler […] go without hesitation" (« implémente tout ce qui pourrait améliorer le
> scheduler […] go sans hésitation »). Starting default: `p10` + ADR 0015–0022.

## 1. `--vclock-fresh`: the nice gap (C1d)

### Symptom
24 nice 0 tasks against 24 nice 19 tasks, all `SCHED_EXT` and unpinned
(`scratchpad/c1d.sh`: two `stress-ng --cpu 24`, 10 s of measurement): the nice 19 tasks get
6 to 7.5% of the CPU instead of ~1.4% (weight ratio 15/1024).

### Cause
`aegis_running()` advanced the global clock (`vtime_now = max(vtime_now, dsq_vtime)`) at every
pass on a CPU, including when a task **resumes** after a preemption with slice time
remaining. Its `dsq_vtime` then already contains the ×68 charge (nice 19) of the interrupted
slice: the clock jumps forward, and requeued nice 0 tasks are clamped upward
(`vtime_now - eff_slice()`), which erases their lead. Trace: each nice 19 task
receives 20 ms every ~300 ms, uniformly across the 24.

### Fix
Field `vt_resume` (`struct tw_state`, `taskwin.bpf.h`): `aegis_stopping` sets it if the task
stays runnable with slice time left (`runnable && p->scx.slice`); `aegis_running` then skips
the clock update and resets it to 0 (counter `vclock_resume`);
`enqueue_adaptive` resets it to 0 (new enqueue = fresh pass).

### Measurements
Host reproducer (partial mode, 2 rounds, CPU share of the nice 19 tasks):

| condition | round 1 | round 2 |
|---|---|---|
| EEVDF | 2.68% / 3.97% | 1.71% / 3.41% |
| default (before) | 6.68% / 7.50% | 6.09% / 6.25% |
| `--vclock-fresh` | 1.75% | 1.65% |

(Series `benchmarks/results/20261116T191600Z-phase30-c1d/a` and `b`, script `c1d.sh` in the
same folder; EEVDF is noisy on the host.)

Gate A with `--vclock-fresh`: 0 failures at 0 and 48 hogs (`20261116T175554Z`, `175624Z`).

## 2. `--enq-immed`: the wait behind an RT task

### Symptom
Phase 20b (VM, `rt950-pin`): a `SCHED_EXT` task placed on the local DSQ of a CPU that a
FIFO task occupies waits up to ~1 s (the RT limit of 950 ms per second), even if other
CPUs are free.

### Mechanism
In kernel 7.2, `ops.cpu_release` is deprecated in favor of `SCX_ENQ_IMMED`: a task
inserted with this flag into a local DSQ is handed back to BPF (`ops.enqueue` with
`SCX_ENQ_REENQ`) if the CPU is not free for it (`kernel/sched/ext/ext.c`,
`put_prev_task_scx`, `rq_is_open`).

### Fix (opt-in)
Macro `IMMED_F` added to the direct insertion in `select_cpu`, to the preemptive LAT insertion and
to the 9 `scx_bpf_dsq_move_to_local` calls. A handed-back task (`SCX_ENQ_REENQ`) does not go back through the
victim's local DSQ; after its insertion into the shared queue, a free CPU is woken.
Counters `immed_reenq`, `immed_kick`. Gate A: 0 failures at 0 and 48 hogs (`20261116T174742Z`,
`174812Z`).

## 3. Sorting campaign (3 rounds, partial mode)
EEVDF / default / `aegis-x` = `--vclock-fresh` / `aegis-y` = `--enq-immed`.
`20261116T175804Z-phase06` (S1–S6), `20261116T181829Z-phase09` (R1–R9). 0 ejections (36
`SCX_EXIT_UNREG` exits), final state `disabled`.

| metric | EEVDF | default | `--vclock-fresh` | `--enq-immed` |
|---|---|---|---|---|
| S1 probe p50 N / 2N (µs) | 4.78 / 5.06 | 5.48 / 5.50 | 5.60 / 5.71 | 5.53 / 5.57 |
| S1 probe p99.9 2N (µs) | 2,504 | 11.1 | 12.7 | 10.2 |
| S2 interactive p99 (µs) | 1,175 | 266 | 267 | 266 |
| S4 disk reads/s | 40,590 | 52,997 | 52,591 | 53,027 |
| R1 compilation (s) / probe p99.9 (µs) | 27.8 / 2,778 | 26.4 / 55.9 | 26.6 / 66.9 | 27.3 / **293** |
| R1 interactive p99 (µs) | 3,892 | 153 | 151 | 193 |
| R5 hackbench (s) | 19.6 | 21.6 | 21.9 | 21.9 |
| R5 probe p99 / p99.9 (µs) | 2,860 / 8,228 | 21.6 / 35.5 | 23.4 / 41.7 | 23.1 / 36.0 |
| R6 SQLite (tx/s) | 606 | 831 | 825 | **743** |
| R7 interactive p99 (µs) | 4,117 | 205 | 182 | 207 |
| R8 / R9 req/s | 159,066 / 83,272 | 155,739 / 81,088 | 155,710 / 81,055 | 155,868 / 81,163 |

- `--vclock-fresh`: all rows within the default's noise (S1 p50 +2 to +4%, under the
  ±10% band). It fixes nice at no cost.
- `--enq-immed`: SQLite under 24 hogs −11% (743 against 831 tx/s, p50 latency +15%) and probe
  R1 p99.9 ×5. Resumptions handed back to BPF go back through the shared queue: a real cost outside
  the RT case. Stays opt-in.

## 4. VM tests (kernel 7.3.4, `arch-c4`)
`vm/results/20261116T185616Z-p30-p30` (cases `vm/p20b-cases/p30.txt`, binary before promotion,
explicit options `im` / `vf`). 16 cases out of 16 passed, 0 ejections, final state `disabled`
everywhere.

**nice C1d compliance** (4 nice 0 against 4 unpinned nice 19, share of the nice 19 tasks, expected
~1.5%):

| condition | C1d nice 19 |
|---|---|
| EEVDF | 1.5% |
| p10 switch-all (before) | 8.7% |
| p10 + `vf` switch-all | 4.9% / 2.8% (2 passes) |
| p10 + `vf` partial | 1.0% |

The other tests (C1, C1b, C1c, C3, C4, C5) do not move; C2 in partial mode (5%) is the known
artifact (`chrt -i` takes the task out of sched_ext, `docs/phase-20b-vm.md`). In switch-all a
gap remains (×2 to ×3 the target): other tasks of the system go through direct local insertion
and advance the clock outside vtime order. Open lead, not blocking: the fix already
divides the gap by 2 to 3.

**Wait behind a FIFO task** (`rt950-pin`: one pinned FIFO hog, RT limit 950 ms;
maximum wait of the sleepers / of the probe, ms):

| condition | pass 1 | pass 2 |
|---|---|---|
| EEVDF partial | 240 / 3.5 | **950** / 111 |
| p10 switch-all | **950** / 4.6 | **901** / 2.3 |
| p10 + `im` switch-all | **950** / 3.3 | 3.1 / 2.7 |
| p10 + `im` partial | 6.2 / **950** | 4.5 / 4.2 |
| `rtdflt-pin`, EEVDF / p10 / p10 + `im` (switch-all) | 210 / **950** / 6.7 | |

`--enq-immed` removes the ~1 s wait in 4 cases out of 6, without eliminating it. Unverified
hypothesis: a task that is not in the local DSQ at the moment the FIFO task takes the CPU
(already running, or elsewhere in the path) is not handed back. EEVDF itself hits 950 ms once in three. Given its cost outside RT (§3),
the option remains a tool for machines with real-time load.

## 5. Promotion (ADR 0023)
The sort of §3 is already a 3-round campaign of the new default (`aegis-x` = p10 +
`--vclock-fresh`) against the old one: wiring the promotion only changes the option's default
value. Gate A of the new default: 0 failures at 0, 12, 48 hogs (`20261116T191426Z`,
`191456Z`, `191527Z`). C1d on the promoted binary: default 1.76 / 1.66%, `--no-vclock-fresh`
6.19 / 7.02%, EEVDF 2.32 / 1.44% (`20261116T191600Z-phase30-c1d/promo`).

## 6. Late tag in switch-all mode (night of November 16 to 17)
Ranking campaign in switch-all mode (`20261116T215956Z-phase06`, `221008Z-phase09`, 3 rounds,
0 ejections): under hackbench, the probe gains only in median and p99 (p99.9 7,517 µs against
5,737 for EEVDF), whereas it drops to 42 µs in partial mode. Cause: in switch-all mode the
loader is a `SCHED_EXT` task; its `/proc` scan (a burst of several ms, class
`cpu_bound`) is starved by the 960 tasks (up to 870 ms per scan) and the tag arrives
~4 s after the start (15–17 tagged intervals against 19–20).

**Fix** (`loader.rs`): when `--auto-bg` publishes, the loader threads take the
`fg` role (latency class); an explicit `--roles` rule keeps priority. No effect in partial
mode (the loader stays under EEVDF there).

**Rejected variant**: estimate, on first sight of a thread, its rate since its creation
(`starttime` from `/proc/.../stat`) to tag from the first scan
(`20261116T230018Z-phase09`, `230521Z`). Better under hackbench (p99 31 µs), but it
tags the desktop encoder's pool (`vf#0:0`) for 4 intervals, which EXP-01 had rejected,
and the scan rises to 2.6 s at worst.

Measurements of the fix alone, 3 rounds (`20261116T231309Z-phase09` switch-all mode,
`20261116T231812Z-phase09` partial mode), 0 ejections, final state `disabled`; Gate A 0 failures at
0/12/48 hogs (`20261116T231137Z`, `231208Z`, `231238Z`):

| R5 probe under hackbench (µs) | p50 | p99 | p99.9 |
|---|---|---|---|
| EEVDF, switch-all mode | 14.0 | 2,821 | 7,861 |
| before, switch-all mode (`221008Z`) | 7.0 | 500 | 7,517 |
| fix, switch-all mode | 7.06 | **64.4** | **341** |
| fix, partial mode | 7.53 | 21.7 | 34.9 |

R7 (loaded desktop) unchanged in both modes. Worst-case scan in switch-all mode: 870 →
1,300 ms (it remains slow, but the tag holds 16 intervals and the probe's tail follows).
Open lead: faster detection without false positives on compute pools (§6b).

## 6b. Faster detection: a short second sample (November 17)
A group seen for the first time has no delta yet: one had to wait for the next interval
(~1 s) to judge it. **Change** (`autobg.rs`, step 2b of `scan()`): when more than
half of the members of a large group are new, the loader rereads their `schedstat` after
100 ms and scales the measurement to the interval (counter `quick_samples`). Unlike the rejected
`starttime` variant, it judges actual behavior, not startup.

**First version (same filter, 500 µs)** — switch-all mode `20261116T233016Z-phase09`
(Gate A 0 failures at 0/48 hogs, `232915Z`, `232945Z`): R5 probe p99 / p99.9 **16.4 / 28.7 µs**
(against 64.4 / 341 with only the loader protection, EEVDF 2,818 / 8,303), hackbench
20.8 s against 21.6, 18 tagged intervals against 16, only `sched-messaging` tagged. But in
partial mode (`20261117T082358Z-phase09`) one round out of three tags `vf#0:0` for 4 intervals.

**Cause** (probes `scripts/vfprobe.py`, `win.py`, without a scheduler): over 1 s, the R7
encoder's pool has mean bursts of 470–485 µs, just under the threshold; over 100 ms they
vary from 326 to 870 µs. A short window can therefore fall under 500, and a single pass is worth
1 + 3 hold intervals. hackbench: 52–62 µs over 100 ms.

**Version kept**: a group judged on the short sample must have bursts under
**half** the threshold (250 µs); the normal filter does not change (unit test
`quick_sample_uses_half_the_burst_limit`). Partial mode 3 rounds (`20261117T083712Z-phase09`,
Gate A 0 failures at 0/48 hogs `083611Z`, `083642Z`), 0 ejections, final state `disabled`; same-day
control without the change (`20261117T084641Z-phase09`, binary from `cb885001`):

| partial mode, after reboot | without (control) | with |
|---|---|---|
| R5 probe p99 / p99.9 (µs) | 22.6 / 36.0 | 21.7 / 37.3 |
| R5 hackbench (s) | 21.1 | 20.9 |
| R7 encoding (s) | 12.5 | 13.3 |
| R7 probe p99 / interactive p99 (µs) | 29.9 / 194 | 30.0 / 173 |
| tagged intervals (hackbench) | 18–19 | 19–20 |
| worst-case scan (ms) | 40 | 145 |
| tagged groups | `sched-messaging` | `sched-messaging` |

R2 (x264) and R4 (Blender): never tagged, probe unchanged. R7 encoding is slower
than yesterday for both binaries (7.7 → 12.5 s, EEVDF stable at ~16 s): machine state after
reboot, not the change (+6%, close to noise). In partial mode the gain is small (the
loader was already served by EEVDF there); it applies to switch-all mode. The worst-case scan takes
the 100 ms wait, only when a large group appears.

**Confirmation in switch-all mode** of the kept version (2 campaigns of 3 rounds,
`20261117T095439Z-phase09`, `20261117T101003Z-phase09`, column `aegis`, 0 ejections, final state
`disabled`): R5 probe p99 / p99.9 15.8 / 27.7 and 16.1 / 26.5 µs (EEVDF 2,932 / 7,983 and
2,826 / 7,009); only `sched-messaging` tagged (18–19 intervals); R2, R4, R7 unchanged.

## 6c. Slow scan in switch-all mode: `--self-boost` (option)
The hackbench discovery scan takes 0.55 to 1.18 s in switch-all mode: the loader, in the
latency class, shares the CPUs with the 960 tasks before they are tagged. **Option
`--self-boost`** (`aegis.bpf.c`, `enqueue_adaptive`): the loader threads (`loader_tgid`,
rodata) are inserted at the head of their CPU's local DSQ (counter `self_boost`). Gate A 0
failures at 0/48 hogs (preemptive `20261117T091724Z`, `091755Z`; head only `100902Z`, `100933Z`).

| switch-all mode, 3 rounds | default | + wakeup preemption | head only |
|---|---|---|---|
| campaign | `095439Z` / `101003Z` | `095439Z` | `101003Z` |
| worst-case scan (ms) | 551–1,179 | 145–146 | 124–146 |
| R5 probe p99 (µs) | 15.8 / 16.1 | 22.2 | 20.5 |
| R5 probe p99.9 (µs) | 27.7 / 26.5 | 36.2 | 35.8 |
| R5 hackbench (s) | 20.4 / 20.3 | 20.8 | 20.6 |
| R2 probe p99.9 (µs) | 453 / 343 | 363 | 473 |
| R7 probe p99.9 (µs) | 109 / 113 | 147 | 241 |

The scan drops to ~0.13 s (including the 100 ms of the quick sample), but the probe under
hackbench loses ~30% in p99 and p99.9, twice, with or without preemption: the loader served
first takes its CPU at the moment the probe wakes up. Since the tag already holds (18–19
intervals), the slow scan is the cheaper side. `--self-boost` remains an option; the
"slow scan" lead is closed.

## 7. Decisions
- `--vclock-fresh` implied by `--profile p10` (ADR 0023), removed with `--no-vclock-fresh`.
- `--enq-immed` remains an option.
- auto-bg: a second 100 ms sample for a new group, judged at half the burst threshold (§6b).
- `--self-boost` remains an option: it speeds up the scan but costs ~30% on the probe (§6c).

## Checklist
- [x] Root cause of C1d traced and fixed
- [x] Gate A of both options (0 and 48 hogs)
- [x] 3-round sorting campaign, 0 ejections
- [x] VM tests RT and nice compliance
- [x] `--vclock-fresh` promotion: Gate A 0/12/48 of the new default and C1d
