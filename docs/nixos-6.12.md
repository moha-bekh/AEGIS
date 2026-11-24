# NixOS 6.12.63: Aegis S2 regression — cause and fix

Status: cause identified (sched_ext kernel bug in ≤ 6.12.y / 6.13–6.17 / 6.18.0–6.18.18 /
6.19.0–6.19.8), Aegis workaround validated in a VM (3 repetitions per point), BPF patch ready to
apply (`vm/nixos-6.12-remote-preempt.patch`). Date: 2026-11-14.

## Symptom (reminder, docs/vm-matrix.md)

VM matrix `vm/results/20261113T235107Z/`, target `nixos-c4` (kernel 6.12.63, HZ=1000):
S2 (`synth-load interactive --threads 8` + N hogs) gives a wakeup p99 of ~14–15 ms under
Aegis (P04, P08v, partial and switch-all) versus 2.2 ms under EEVDF, while Arch 7.2 and
Fedora 6.19 give ~0.6 ms. S1 (wakeup-probe, a single thread) is normal on NixOS.

## Cause

**On 6.12.63, `SCX_ENQ_PREEMPT` is lost when Aegis inserts the woken task into the local DSQ
of a *remote* CPU** (`scx_bpf_dsq_insert(p, SCX_DSQ_LOCAL_ON | v, …, enq_flags |
SCX_ENQ_PREEMPT)` from `ops.enqueue`, with `v ≠ task_cpu(p)`).

Path in kernel 6.12.63 (`kernel/sched/ext.c`, sources checked, tarball sha256
verified against `sha256sums.asc`):

1. `direct_dispatch()` (l. 1913): the target is the local DSQ of another rq; the insertion is
   deferred (`ddsp_deferred_locals`), then `process_ddsp_deferred_locals()` (l. 2870) →
   `dispatch_to_local_dsq()` (l. 2544) → `move_remote_task_to_local_dsq()` (l. 2262).
2. That function knows that `activate_task()` truncates the flags to 32 bits, so it passes the SCX
   flags through `dst_rq->scx.extra_enq_flags` (u64, l. 2276–2284).
3. But `enqueue_task_scx(struct rq *rq, struct task_struct *p, int enq_flags)` (l. 2080) does
   `enq_flags |= rq->scx.extra_enq_flags;` (l. 2087) **into an `int`**: bit 32
   (`SCX_ENQ_PREEMPT = 1LLU << 32`, l. 714) is lost.
4. `do_enqueue_task()` → `local_norefill` → `dispatch_enqueue()` on the local DSQ without
   PREEMPT: the task is put at the **tail** of the local DSQ, `rq->curr->scx.slice` is not
   set to 0 and no `resched_curr()` is done (l. 1768–1779; the `resched_curr` of
   `dispatch_to_local_dsq` only applies if the task's class is above that of the
   current task, which is not the case between two SCX tasks).

Consequence for Aegis: the victim hog (`cpu_bound`, 20 ms slice) runs until the end
of its slice; the interactive task waits in the victim's local DSQ, **where the one-tick
bound (mechanism E) does not see it** (E only looks at the LAT DSQ). Hence waits
of up to ~20 ms (measured max 20.6–21 ms) and a p99 of ~15 ms. *Local* preemption
(victim = the task's CPU, direct insertion by `dispatch_enqueue` with the u64 flags)
works: this is the S1 case (a single thread, which always preempts its own CPU), hence
a normal S1.

Upstream fix: commit 57ccf5ccdc56 "sched_ext: Fix enqueue_task_scx() truncation of upper
enqueue flags" (Tejun Heo, 2026-03-07, `Fixes: f0e1a0643a59`, `Cc: stable # v6.12+`):
`u64 enq_flags = core_enq_flags | rq->scx.extra_enq_flags;`. Present in **7.0** (ChangeLog-7.0),
**6.19.9** and **6.18.19** (first stable ChangeLogs that contain it); **absent from 6.12.y**
up to at least 6.12.117 (patch-6.12.117 does not touch the line), and from the 6.13–6.17 branches
(closed). This explains the whole matrix: Fedora 44 (6.19.10), Gentoo (6.18.62), Arch/Fedora 45
(7.2.11), Debian sid (7.2.15) have the fix; NixOS 25.05 (6.12.63) does not. The commit
message calls the loss "informational"; it is not for a scheduler that
relies on `SCX_ENQ_PREEMPT` to preempt a remote CPU.

### Ruled-out leads (evidence)

- **BPF decisions / classifier**: Aegis's counters are nearly identical on NixOS and Arch
  (main campaign, P04 partial: `preempt_wake` 12,987 vs 13,685, `enq_lat` 1,905 vs 1,856,
  `tick_bound` 3,326 vs 2,533, `acct_mismatch` 0 on both sides). The interactive threads are
  correctly classified and Aegis does decide to preempt; it is the execution by the kernel that differs.
  No silent CO-RE relocation (the same accounting counters come out right).
- **Compatibility kfuncs** (`scx_bpf_task_set_slice`/`set_dsq_vtime` → direct write of
  `p->scx.slice`/`dsq_vtime` on 6.12, `scx_bpf_dsq_insert*` → 6.12 names): the one-tick bound,
  which relies on `scx_bpf_task_set_slice(p, 0)` in `ops.tick`, works on 6.12:
  `--no-preempt` gives a p99 of 0.98–0.99 ms on NixOS (as on Arch), see table.
- **Hog tool**: check already done (vm-matrix.md); here the hogs are `synth-load cpu-burn`
  on both targets.
- **Preemption model**: NixOS runs `PREEMPT_DYNAMIC` in *voluntary* mode (Arch: *full*),
  and `CONFIG_NO_HZ_FULL=y` (without `nohz_full=` on the command line). No effect here: the
  hogs are in user space (`need_resched` is handled on IRQ return whatever the
  mode), EEVDF is not degraded, and the fix below is enough to bring everything back to 0.6 ms without
  changing any of these settings.
- **6.12 `pick_task_scx` defect (`SCX_RQ_BAL_PENDING`, refill to `SCX_SLICE_DFL`)**:
  studied in the source; only applies if the previous task is not SCX, and does not refill
  a preempted hog. Not needed to explain the measurements (the workaround alone is enough).

## Experimental evidence

Tools (this repository): `vm/diag-nixos.sh` (guest), `vm/diag-nixos.toml`, `vm/diag-run.sh` (host,
no root, no BPF on the host), `vm/diag-analyze.py` (ftrace analysis). Targets: `nixos-c4`
(6.12.63) and `arch-c4` (7.2.11, control), 4 vCPUs, 2 GiB, hogs `synth-load cpu-burn`, 6 s per
measurement, 3 repetitions. S2, p50 / p90 / p99 in µs (median of the 8 threads), per repetition.

### 1. Ablations (`vm/results/20261114T072953Z-nixos-diag1/`, binaries from `main` 35cb14e)

| config | nixos-c4 r1 / r2 / r3 | arch-c4 r1 / r2 / r3 |
|---|---|---|
| eevdf | 4/833/2346 · 3/811/2169 · 3/800/2163 | 4/741/1839 · 3/719/1827 · 3/722/1919 |
| p04 | 4/1735/14635 · 4/2208/15507 · 4/2779/15672 | 4/7/602 · 4/7/596 · 4/8/620 |
| p04 `--no-preempt` | 339/821/986 · 347/806/987 · 351/808/983 | 351/814/990 · 340/810/984 · 350/805/981 |
| p04 `--no-tick-bound` | 4/18162/20516 · 4/18708/20529 · 4/18732/20568 | 4/7/13138 · 4/7/13629 · 4/6/13714 |
| simple 1 ms | 490/1252/1829 · 473/1229/1856 · 535/1417/1914 | 445/1114/1785 · 503/1268/1856 · 471/1232/1822 |

Reading: without preemption, NixOS = Arch (the one-tick bound holds); with preemption, only
NixOS collapses ⇒ it is the preemption path that is broken on 6.12.

### 2. ftrace during S2 (P04 partial, `trace-p04-traced.txt`)

`vm/diag-analyze.py` finds the remote preemptive insertions (the woken thread migrates
— `sched_migrate_task` — within 100 µs of its `sched_waking` to a CPU running a
hog) and measures the delay until that CPU's next `sched_switch`:

| target | binaries | remote insertions | delay p50 | p90 | max | > 1 ms |
|---|---|---|---|---|---|---|
| nixos-c4 | main (diag1) | 675 | 5,270 µs | 13,401 µs | 20,580 µs | 614 |
| arch-c4 | main (diag1) | 307 | 6 µs | 6 µs | 10 µs | 0 |
| nixos-c4 | main (base1) | 729 | 5,162 µs | 14,020 µs | 20,560 µs | 658 |
| arch-c4 | main (base1) | 289 | 6 µs | 6 µs | 11 µs | 0 |
| nixos-c4 | patch (fix1) | 295 | 8 µs | 9 µs | 20 µs | 0 |
| arch-c4 | patch (fix1) | 372 | 4 µs | 6 µs | 17 µs | 0 |

On unpatched NixOS, 12.4 % of interactive wakeups wait more than 1 ms; raw example
(tid 1418, woken at 146.686225 s, migrated to cpu3 at 146.686227 s): cpu3 keeps hog 1413
(only switches: kthreads at the tick) until 146.707005 s, i.e. 20.8 ms.

## Fix (workaround in Aegis)

`vm/nixos-6.12-remote-preempt.patch` (against `scheduler/bpf/aegis.bpf.c` of 35cb14e; file
not modified here, reserved for another agent): after a preemptive insertion to a remote CPU,
on kernels without the upstream fix, Aegis adds `scx_bpf_kick_cpu(v, SCX_KICK_PREEMPT)`.
The kick is processed as `irq_work` on the waking CPU, hence after the deferred insertion (which
happens at the `task_woken` of that same wakeup); `kick_one_cpu()` (ext.c l. 5829) sets the
current task's slice to 0 and calls `resched_curr()`. Detection uses `LINUX_KERNEL_VERSION` (libbpf
`__kconfig` extern, already declared in `scx/common.bpf.h`): kick if version < 6.18.19, or
6.19.0 ≤ version < 6.19.9; never from 7.0 on. No change on the loader side, no
new counter (intf.h not touched).

Limitation: a 6.12 distribution kernel that backported the fix is not detected; the
kick is redundant there and may, if the target is already running the woken task, end its slice
(it then goes back into LAT, served first). On Arch 7.2, the kick is disabled
(identical measurements below).

### Validation (`vm/results/20261114T080545Z-nixos-fix1/` patched binaries, `vm/results/20261114T081802Z-nixos-base1/` main binaries)

S2, p50 / p90 / p99 µs, 3 repetitions:

| config | nixos-c4 main (base1) | nixos-c4 patch (fix1) | arch-c4 main (base1) | arch-c4 patch (fix1) |
|---|---|---|---|---|
| eevdf | 3/793/2079 · 3/806/2164 · 3/822/2208 | 3/774/2232 · 3/815/2141 · 3/801/2151 | 3/758/1869 · 3/723/1779 · 4/736/1801 | 3/737/1792 · 3/749/1625 · 3/725/1742 |
| p04 partial | 4/1805/13936 · 4/2499/15447 · 4/2500/15143 | 4/9/580 · 3/9/603 · 3/8/604 | 4/8/606 · 4/8/621 · 4/6/587 | 4/6/620 · 4/7/576 · 4/7/543 |
| p08v partial | 3/2734/14681 · 3/2072/13594 · 3/2556/15208 | 3/8/625 · 3/9/604 · 3/10/594 | 4/8/573 · 4/8/626 · 4/6/618 | 4/7/568 · 4/8/595 · 4/6/633 |
| p04 switch-all | 4/2689/14248 · 4/2652/15632 · 4/2589/14802 | 3/7/610 · 3/7/594 · 3/8/596 | 4/6/599 · 4/8/596 · 4/7/656 | 4/8/600 · 4/7/647 · 4/8/619 |
| p08v switch-all | 3/2621/13382 · 4/1956/14065 · 3/1875/13973 | 3/9/594 · 3/10/647 · 3/9/620 | 4/6/605 · 3/6/583 · 4/7/622 | 3/6/626 · 3/7/569 · 3/7/621 |

Result: on NixOS 6.12.63 the patch brings the p99 from 13.4–15.6 ms down to 0.58–0.65 ms in all
four configurations (partial and switch-all, P04 and P08v), on par with Arch 7.2; the p90 goes
from ~2–2.8 ms to 7–10 µs. On Arch (kick disabled by the version check), no difference. No ejection,
state `disabled` after each configuration. Binaries: `binaries.sha256` in each directory
(patched aegis-sched 1e3920de…, main 4c37d402…).

## Reproduce

```console
cd ~/dev/AEGIS-nix          # or the main tree once the patch is applied
DEVLOCK_AGENT=<nom> scripts/devlock.sh build -- vm/build-portable.sh        # -> vm/build/bin
# ablations on the current binaries (nixos-c4 + arch-c4, ~3 min)
DEVLOCK_AGENT=<nom> scripts/devlock.sh build -- vm/diag-run.sh --tag diag
# patched / unpatched comparison (patched binaries copied into vm/build/bin-fix)
DEVLOCK_AGENT=<nom> scripts/devlock.sh build -- vm/diag-run.sh --tag fix --bin build/bin-fix \
    --cfgs "eevdf p04 p08v p04-sa p08v-sa" --traced p04
python3 -I vm/diag-analyze.py vm/results/<UTC>-nixos-fix/collect/nixos-c4/diag-out p04-traced
```

Kernel sources used: `~/.cache/aegis/apps/linux-6.12.63/` (extracted from
`linux-6.12.63.tar.xz`, sha256 9502c5ff…df7db3 verified), `~/.cache/aegis/apps/linux-7.2.11/`,
kernel.org patches/ChangeLogs in `~/.cache/aegis/apps/dl-patches/` (patch-6.13…7.1,
patch-6.18.62, patch-6.19.10, patch-6.12.117, ChangeLog-7.0, ChangeLog-6.18.19, ChangeLog-6.19.9).

## Checklist

- [x] cause identified in the 6.12.63 source and confirmed by ftrace (NixOS vs Arch)
- [x] alternative leads ruled out by measurement (ablations, counters)
- [x] upstream fix identified and fixed versions established
- [x] BPF workaround written (patch) and validated in a VM, 3 repetitions, partial and switch-all
- [ ] patch to be applied by the main agent in `scheduler/bpf/aegis.bpf.c` (+ `make test`)
- [ ] rerun the nixos-c4 row of the matrix after applying it

> Note (main agent): the raw ftrace traces `trace-*-traced.txt` are committed compressed (`.txt.zst`, `zstd -d` to read them back).
