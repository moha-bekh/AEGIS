# Phase 42 (kernel, VM only) — Where the sched_ext mechanism spends the rpc gap

Question (from Phase 41): on saturated request/response workloads Aegis loses ~5% of throughput
to EEVDF (host R8 −5.4%, R9 −5.0%), and cutting BPF time does not move it. Which part of the
**sched_ext mechanism** costs it, and can a kernel-side change recover it?

Everything here ran in a QEMU/KVM guest (16 vCPUs, 2 sockets × 8 cores, no SMT, 8 GB) booted on
a kernel built from a separate worktree. Nothing was installed on the host, no sudo was used, no
scheduler was loaded on the host.

## 1. Design note

- **Kernel branch** `scx-rpc-cost` from `v7.2.11` in the worktree `~/dev/AEGIS-kernel-scx` (removed 2026-12-05; the branch stays in `third_party/linux`),
  objects in `~/dev/AEGIS-kbuild-scx` (the vanilla build is kept as
  `bzImage.vanilla-v7.2.11` there). Commits:
  1. `e9ed85a6a` — `/sys/kernel/debug/sched/ext_fast_path`, a runtime bitmask (0 = upstream
     behaviour), and **per-hook cost accounting** (bit 31): `local_clock()` before/after
     `try_to_wake_up()`, `->select_task_rq()`, `enqueue_task()`, `dequeue_task()`,
     `sched_ttwu_pending()` and `pick_next_task()` (keyed by prev/next class), per class (fair /
     ext), summed per CPU, read from `/sys/kernel/debug/sched/ext_cost`.
  2. `d2061cf50`, `3c2b11424` — two new **controls** in `tools/sched_ext`:
     - `scx_null`: a sched_ext scheduler with *no scheduling callback* (only `ops.exit`): the
       kernel's built-in defaults everywhere (`scx_select_cpu_dfl()`, global DSQ). No BPF program
       runs on any scheduling event. `-p` partial, `-q` `SCX_OPS_ALLOW_QUEUED_WAKEUP`.
     - `scx_nullsel`: `scx_null` + one `ops.select_cpu()` that calls `scx_bpf_select_cpu_dfl()`
       with `SCX_WAKE_SYNC` stripped and inserts into the local DSQ when an idle CPU was claimed.
       Needed because the built-in default puts a sync wakee on the waker's CPU behind a waker
       that keeps running (a request/response server): `scx_null` shows the same 21 ms p99.9 as
       `scxsimple` (§3.2), which is a placement effect, not the mechanism.
  3. `33cb5ee55` — **prototype fix, bit 0 (`SCX_FP_PICK`)**: ext pick fast path in
     `__pick_next_task()` (below) + finer probes of the slow path.
  4. `eb1fd218a` — **prototype fix, bit 1 (`SCX_FP_IDLE`)**: `update_builtin_idle()` writes the
     shared idle cpumasks only when the bit actually changes.
- **Why a runtime knob**: A/B inside one boot, same bzImage, rotated order, so the patched and
  unpatched paths share every other condition. With the knob at 0 the code is the upstream code
  (plus one predictable `READ_ONCE` branch per pick).
- **Why `scxsimple` was not enough**: Phase 28's `scxsimple` (`aegis-sched --policy simple`) loads
  the full `aegis.bpf.c` object; its callbacks still run the shared prologue (task storage
  lookups, counters, `stopping`/`running`/`runnable` bookkeeping: `bpf_task_storage_get`,
  `aegis_stopping` are among the top extra symbols in its profile, §3.1), and it keeps the
  built-in sync-wake placement. It is not a "mechanism only" control; `scx_null`/`scx_nullsel` are.

## 2. Tooling (sub worktree `~/dev/AEGIS-sub`, branch `scx-rpc-cost`)

- `vm/kfair/run-vm.sh`: env `BINDIR`, `OUTROOT`, `CFGS_OVERRIDE`, `PERF_EV`, `COST`, `KNOB`,
  option `--threads`; modes `prof` (each W4/W5 run twice more: `perf stat -a` tracepoint counts,
  then `perf record -a -g` with per-role reports from the thread ids), `cost` (per-hook cost
  accounting on), `ab` (patched vs unpatched configurations); copies the `tools/sched_ext`
  loaders of the kernel branch into the guest snapshot.
- `vm/kfair/guest-init.sh`: configurations `scxnull`, `scxnullqw`, `scxsel` (= `scx_nullsel -p
  -q`), `scxselnq`, `scxup` (stock `scx_simple`, switch-all), `scxsimpleall`, `scxall`, and the
  suffix `_k` / `_k<N>` (knob value N); tolerates a kernel without the Phase 28 `AEGIS_*`
  features.
- `vm/kfair/summary.py`: thread CPU time per request by role (`rpc_server_cpu_us`, ...).
- Patch of the whole branch against v7.2.11: `vm/kfair/scx-rpc-cost.patch`.

Workloads (unchanged, `guest-init.sh`): **W4** rpc, 16 closed-loop clients, 3 servers, 20 µs of
server CPU per request, unix sockets; **W5** rpc chain, 16 clients, 3 servers, 2 backends, 10 + 10 µs,
200 µs think time. `scx` = default Aegis (p10, includes `--queued-wakeup`, ADR 0020).

## 3. Measurements

All result folders are under `~/dev/AEGIS/vm/results/`. Every run `rc = 0`; no
sched_ext error in `dmesg.txt` (each scheduler exits with "unregistered from user space").

### 3.1 Where the time goes: profiles (vanilla v7.2.11)

`20261119T082508Z-kfair-prof` (guest PMU `cycles`; eevdf, scxsimple, scx, scxsimpleall) and
`20261119T085624Z-kfair-prof` (`cpu-clock`), 1 round each.

- **W4 servers are saturated in every configuration**: requests × server CPU per request = 3 CPUs
  (97–100% busy). Throughput is therefore 1 / (server time per request): the gap is exactly the
  growth of server thread CPU per request (25.3 → 26.5–27.0 µs).
- **Event counts per request are identical** (perf stat, W4): 4.0 context switches, 2.0 wakeups,
  2.0 IPIs, 4.1 idle transitions, in every configuration. sched_ext does not do *more* scheduling
  events; each event costs more.
- `scxsimpleall` (switch-all) ≈ `scxsimple` (partial): W4 110,976 vs 110,877 req/s, W5 54,623 vs
  54,154. The partial-mode-only costs (the fair class walked before ext on every pick, with its
  newidle balance attempt) are not the main item.
- Client thread CPU per request: 3.1 µs (eevdf), 4.3–4.5 (scx), 8.3–8.4 (scxsimple). With
  `cpu-clock` most of the difference sits in the IRQ-off scheduling path (`finish_task_switch`:
  0.9 / 2.0 / 4.4 µs per request).

### 3.2 Per-hook costs and the mechanism-only controls

Cost accounting on (`ext_fast_path` bit 31), 1 round per configuration. The two `local_clock()`
reads per probe perturb throughput (−1 to −3%) and add a fixed overhead to each hook, the same
for both classes at the hook level.

`20261119T094623Z-kfair-cost` (eevdf, scxsimple, scx) and `20261119T100446Z-kfair-cost`
(eevdf, scxnull, scxnullqw, scxup, scx). W4, ns per operation (each hook runs ~2× per request):

| hook | eevdf | scx_null (no BPF) | scx_null + qw | scx (Aegis) |
|---|---:|---:|---:|---:|
| select_task_rq | 111–127 | 139 | 151 | 366 |
| enqueue (waker side unless qw) | 225–227 | 1,060 | 268 | 508 |
| dequeue | 232–237 | 50 | 55 | 416 |
| sched_ttwu_pending (wakee CPU, qw) | 495–505 | — | 535 | 738 |
| pick, task → idle (block) | 88–90 | 295 | 345 | 441 |
| pick, idle → task (wake) | 129–133 | 357 | 294 | 391 |

Reading:
- With **no BPF at all** and the wakelist allowed, the ext class costs about what fair costs on
  select/enqueue/ttwu_pending, is *cheaper* on dequeue (−177 ns: no EEVDF/PELT bookkeeping), and is
  **2.3–3.8× more expensive on the pick path** (+255 ns going idle, +165 ns waking). Net, roughly
  +0.3 µs per request on the server side, i.e. ~1.2% of a 25.5 µs request.
- Without `SCX_OPS_ALLOW_QUEUED_WAKEUP` the waker pays the remote enqueue + IPI
  (1,060 ns against 225): the Phase 28 `--queued-wakeup` result, now measured per hook.
- Aegis' callbacks add on top: select +215 ns (its `select_cpu`), enqueue/ttwu_pending +240
  (`runnable`), dequeue +360 (`stopping`/`quiescent`), picks +100 each (`dispatch`, `running`,
  `stopping`). That is the policy share.
- Throughput of `scx_null` is not a clean mechanism number: with the built-in sync placement it
  stacks clients on the servers' CPUs (p99.9 = 21 ms, like `scxsimple`), hence `scx_nullsel`.
  (In `100446Z` the last configuration, `scx`, collapsed to 8k req/s with 88 µs per wakeup; it
  is the only such run in the phase, its loader log shows no error, and the other `scx` runs
  in `094623Z`, `105133Z` and the A/B are normal: treated as an outlier, likely host
  interference.)

Finer pick probes, `20261119T105133Z-kfair-cost` (eevdf, scxsel, scxsel_k1/_k2/_k3, scx, scx_k3):
on the slow path, `prev_balance()` 25 ns, the stop/dl/rt/fair `->pick_task()` before ext 192 ns,
`pick_task_scx()` 101 ns (186 with Aegis), idle 38 ns, `put_prev_set_next_task()` 145 ns
(225 with Aegis), against 41 + 85 ns for the fair fast path. **Caveat found afterwards**: the
slow path carries ~8 more clock reads than the fast path in this build, so these sub-costs and
the "saving" of bit 0 measured with probes on (pick 602 → 321 ns going idle, 545 → 293 ns
waking) are inflated by probe overhead. The A/B without probes (§3.3) is the valid measure.

### 3.3 Hypothesis, patch and A/B

**Hypothesis.** The visible mechanism cost is the pick path: with sched_ext enabled,
`__pick_next_task()` never takes a class fast path, so every switch walks `prev_balance()` and
the stop, dl, rt and fair `->pick_task()` (in partial mode fair's runs `sched_balance_newidle()`
on every ext pick, because the cfs rq is empty) before reaching ext; and the busy transition
rewrites the shared idle cpumask atomically even though the select_cpu claim already cleared the
bit.

**Patch** (`ext_fast_path` = 3, `vm/kfair/scx-rpc-cost.patch`, commits `33cb5ee55`, `eb1fd218a`):
- bit 0: if every task queued on the rq is ext (`rq->nr_running == rq->scx.nr_running`) and prev
  is ext or idle, call the ext `->pick_task()` directly, then (partial mode, nothing from ext)
  `pick_task_fair()` for a newidle pull, then idle — the same shape as the existing fair fast
  path. `RETRY_TASK` falls back to the full walk.
- bit 1: `update_builtin_idle()` skips the cpumask write when the bit (or the SMT siblings' bits)
  would not change.

**A/B** `20261119T105455Z-kfair-ab`: 5 rounds, rotated order, 50 runs all `rc = 0`, cost
accounting off. `scxsel` = `scx_nullsel -p -q` (mechanism + one trivial BPF callback);
`_k3` = same boot, knob = 3.

| | eevdf | scxsel | scxsel_k3 | scx (Aegis) | scx_k3 |
|---|---:|---:|---:|---:|---:|
| W4 req/s | 119,377 [118,933..119,532] | 115,136 [114,608..115,252] (−3.6%) | 114,931 [114,420..115,462] (−3.7%) | 113,629 [113,469..115,117] (−4.8%) | 114,000 [113,342..114,596] (−4.5%) |
| W4 server CPU / req (µs) | 25.1 | 26.1 | 26.1 | 26.4 | 26.3 |
| W5 req/s | 57,081 [57,010..57,129] | 55,266 [55,212..55,471] (−3.2%) | 55,589 [55,317..55,658] (−2.6%) | 54,648 [54,518..54,711] (−4.3%) | 54,716 [54,674..54,821] (−4.1%) |
| W5 p50 (µs) | 65.0 | 71.3 | 70.6 | 75.4 | 75.1 |

Paired per round (same round, same boot): W4 `scxsel_k3` vs `scxsel` −0.28, +0.19, −0.35,
+0.70, −0.16% (mean +0.02%); `scx_k3` vs `scx` +0.22, +0.44, −0.45, +0.43, −0.25% (+0.08%).
W5 `scxsel_k3` vs `scxsel` +0.37, +0.09, +0.64, +0.67, +0.21% (mean **+0.40%**, 5/5 positive);
`scx_k3` vs `scx` +0.33, +0.32, +0.02, +0.29, +0.13% (mean **+0.22%**, 5/5 positive).

### 3.4 What is left

`20261119T110457Z-kfair-prof` (cycles, eevdf / scxsel / scxsel_k3, W4): with `scx_nullsel` the
server still spends +1.0 µs of thread CPU per request (25.5 → 26.3–26.5 µs), which is the whole
−3.6%. The scheduler hooks measured in §3.2 explain about a third of it (≈ +0.3 µs on the server
side). The guest PMU does not see the rest as extra kernel cycles: the server's non-work share
of samples is *smaller* under sched_ext (14% against 22%) and `x2apic_send_IPI` is smaller
(0.9 against 2.1 µs-equivalent), while the burn loop share grows. In a KVM guest the PMU does not
count time spent in VM exits, but the thread clock does; the remaining cost therefore most likely
lies in hypervisor-side time (IPI delivery to halted vCPUs, timer reprogramming: `hrtimer_start`
0.26 against 0.17 per request, local timer interrupts 0.11 against 0.08 per request), which
the guest cannot attribute. Attributing it needs host-side tracing (`perf kvm stat`, root:
outside this phase's authorization) or a bare-metal kernel (not authorized).

## 4. Conclusion

1. **Most of the VM rpc gap is mechanism, not Aegis policy, but it is not one hot spot.** A
   scheduler that makes no decision of its own (`scx_nullsel`, one trivial callback, queued
   wakeups on) loses −3.6% (W4) and −3.1% (W5) to EEVDF; Aegis adds about one more point (−4.8%,
   −4.3%). Phase 28's `scxsimple` was not a mechanism-only control (full Aegis BPF object +
   built-in sync placement).
2. **Measured per hook, the ext class is not uniformly slower**: select/enqueue/wakelist ≈ fair,
   dequeue cheaper, the **pick path 2–4× fair** (class walk, `put_prev`/`set_next` with idle-mask
   updates). Together ≈ +0.3 µs per request on the server, about a third of the gap.
3. **The prototype (ext pick fast path + idle-mask write-on-change) is a small, consistent gain on
   the latency-bound chain and nothing on the saturated server**: W5 +0.40% (`scxsel`) and +0.22%
   (Aegis), 5/5 rounds positive; W4 +0.02% / +0.08% (noise). Most of the pick-path saving seen
   with probes on was probe overhead. **Negative result for the 5% target.**
4. The remaining ~2 points are outside the scheduling-class hooks and invisible to the guest
   PMU (likely hypervisor time around IPIs and timers). The VM cannot resolve them; this also
   means the VM is a weak proxy for the host gap (the host has no VM exits, has SMT, and its
   `--queued-wakeup` gain was twice the VM's, Phase 28 §4.4).

Not recommended for the host as is: the gain (≤ 0.4%) does not justify a custom kernel. If the
work continues, the next step is a host measurement that the guest cannot provide: a bare-metal
`scx_nullsel` vs EEVDF run of R8/R9 (needs loading a BPF scheduler on the host: authorization
required) to learn whether the host gap is also mechanism-dominated, then host `perf` of the
server threads under both.

## 4b. Host check (2026-11-19, after the user's authorization)

`scx_nullsel` built for the host BTF (`scripts/build-scx-ref.sh`, unpatched 7.2.11 kernel),
loaded in partial mode with queued wakeups (`-p -q`, as Aegis, ADR 0020; sudoers
`54-aegis-nullsel`), as `scx-nullsel` in `phase09.sh`. `20261119T113734Z-phase09`, R8 and R9,
5 rounds, rotated order, 15 runs per workload all rc=0, 5 normal unloads.

| requests/s, median [min..max] | EEVDF | Aegis (default) | `scx-nullsel` |
|---|---:|---:|---:|
| R8 client/server | 163,414 [162,809..164,492] | 154,817 (−5.3%) | 158,533 (−3.0%) [151,848..159,095] |
| R9 rpc chain | 82,778 [82,643..83,151] | 79,176 (−4.4%) | 79,554 (−3.9%) [79,233..80,338] |

Paired by round (Aegis against `scx-nullsel`): R8 −2.2, −2.4, −1.7, −2.7% and +2.0% (round 1,
where `scx-nullsel` itself was at −6.9%); R9 −0.3, −1.0, −0.3, −1.1, −1.4%.

**Corrected attribution.**
- **R9**: the sched_ext mechanism accounts for about 4 of the 4.4 points; Aegis' policy adds
  about 0.8 point (same sign in every round).
- **R8**: the mechanism accounts for about 3 of the 5.3 points; **Aegis' policy costs about 2
  points** (4 rounds of 5). The earlier statement "the R8/R9 gap is the sched_ext mechanism, not
  Aegis code" (Phases 28, 41) was too strong for R8: those phases cut BPF *time*, which does not
  test the *decisions*. The R8 share is a policy lead (placement or preemption of the 24
  client/server pairs), to be investigated.
- p99: R8 267 / 267 µs, R9 241 / 234 µs (Aegis / `scx-nullsel`; EEVDF 261, 226).

## 4c. The Aegis share, investigated (host, 2026-11-19)

**More rounds.** `scx-nullsel` against EEVDF on R8 over 16 rounds in four campaigns
(`113734Z`, `115218Z`, the screen after it, `121951Z`): −2.3 to −6.9%, median about −3.5%; it
is bimodal (about −3% or about −6.5%, a placement effect: in its bad rounds two servers share a
core, 27.2 against 25.1 µs of server CPU per request). Aegis is stable (−4.7 to −6.0%). Paired
by round, Aegis against `scx-nullsel`: R8 −0.8 to −2.7% (one round +2.0%), R9 −0.3 to −2.0%.
**Revised attribution: the mechanism costs 3 to 4 points on both, Aegis' own code 1 to 2.**
The first estimate (§4b, "about 2 points on R8, under 1 on R9") rested on `scx-nullsel`'s good
rounds on R8 and its bad ones on R9.

**Where it goes.** The 4 servers run 99.7% of the time: they are the bottleneck, and the server
CPU time per request is the figure (20 µs of work): EEVDF 24.3 µs, `scx-nullsel` 24.9 to 26.0,
Aegis 25.6 to 25.8. A server rarely blocks, so what runs in its context per request is mainly
`select_cpu()` for its client's wakeup.
- **Found and fixed**: since ADR 0029, `sync_affine_pick()` read the idle cpumask and its
  weight on every sync wakeup, at any load, and `pack_pick()` did the same: `select_cpu` 574 →
  496 ns per wakeup without the rule, and −0.7% requests/s on Q5 (`phase28-cost`, 3 rounds,
  non-overlapping). The busy-CPU count is now read once per `select_cpu()` call (the
  no-idle-CPU test already read the mask) and the load test runs before the waker lookup:
  495 ns with or without the rule, Q5 154,270 against 154,714 req/s (`--no-sync-affine`).
  Validation: Gate A 0 failures (`20261119T120746Z`, `120817Z`, `120848Z`), phase06
  `120929Z` and phase09 `121951Z` with the same verdicts as before (2 MiB walk 65 µs, inside
  the 45–70 µs range of earlier campaigns; R3 p99.9 tail as before), E2 1,225 µJ against EEVDF
  1,210 (`124817Z-phase32-energy`).
- **Refuted**: SMT placement (Aegis with `scx-nullsel`'s placement, `--sync-strip
  --no-prev-idle`: 152k against 155.5k req/s, worse; `--no-prev-idle` alone −1.7%); packing
  (`--pack 0`: no change); the LAT queue path (1% of wakeups); one storage lookup and the 13
  atomic counters of `select_cpu` (made plain under IRQs off: 494 against 495 ns, reverted).
- **Kernel profile** (`omn cpu.profile`, 997 Hz, kernel frames named after the user gave `omn`
  `cap_syslog`; 2 runs a side, `omn diff`): the difference is not in scheduler code. Under Aegis
  the threads spend +36% in `sendto` (`unix_stream_sendmsg` 18.4% → 25.3% of the samples,
  23.9 standard errors), all of it in buffer allocation: `sock_alloc_send_pskb` ×1.50,
  `kmalloc_reserve` ×1.71, memcg charging (`obj_cgroup_charge_pages` ×2.35,
  `__memcg_slab_post_alloc_hook` ×1.36), `memset_orig` ×1.81. These caches are per CPU and
  the line state depends on where the sender and the receiver of each message run.
- **Migrations** (`omn cpu.migrations`, 8 s): EEVDF 140k, Aegis 29k, `scx-nullsel` 856k;
  context switches about equal (2.5–2.6M). Fewer migrations is not what helps: `scx-nullsel`
  migrates 30 times more than Aegis and is faster.
- **Refuted, LLC co-location of client and server** (`--sync-affine-busy`, `133657Z-phase09`,
  3 rounds): always (24) −21% on R8 and R9 (every client piles into its server's CCX); 12: R8
  −0.6%, R9 +0.6% against the default. In that campaign Aegis was within 0.7 point of
  `scx-nullsel` on R8 and level on R9.
- **Closed**: what is left of Aegis' own share (0 to 1.5 points depending on the campaign,
  within the campaign-to-campaign spread of `scx-nullsel` itself) is in the kernel's socket
  buffer and memcg paths, through placement, not in a decision found so far.

## 5. Limitations

- One VM topology (16 vCPUs, 2 sockets, no SMT): bit 1's SMT branch is untested (`--threads 2`
  is available in `run-vm.sh`, not run); 1 round for profiles and cost runs, 5 rounds for the A/B.
- Cost probes perturb what they measure (§3.2 caveat); only hook-level comparisons between
  classes with the same probe count are used for conclusions.
- `perf` in the guest cannot see VM-exit time; §3.4's attribution is an inference.
- Not tested: host, R8/R9 themselves, switch-all with the patch, other BPF schedulers, other
  workloads (the fast path changes every ext pick: hackbench, latency probes and fairness were
  not re-run with the knob on).

## 6. Result folders

| folder | content |
|---|---|
| `20261119T082508Z-kfair-prof` | vanilla v7.2.11; eevdf, scxsimple, scx, scxsimpleall; perf stat + perf record (cycles) |
| `20261119T085624Z-kfair-prof` | vanilla; eevdf, scxsimple, scx; perf record (cpu-clock) |
| `20261119T094623Z-kfair-cost` | `e9ed85a6a`; cost accounting; eevdf, scxsimple, scx |
| `20261119T100446Z-kfair-cost` | `d2061cf50` (same bzImage); eevdf, scxnull, scxnullqw, scxup, scx (scx run is an outlier, §3.2) |
| `20261119T105133Z-kfair-cost` | `3c2b11424`; finer probes; eevdf, scxsel, scxsel_k1/_k2/_k3, scx, scx_k3 |
| `20261119T105455Z-kfair-ab` | `3c2b11424`; **A/B, 5 rounds**, probes off |
| `20261119T110457Z-kfair-prof` | `3c2b11424`; perf (cycles) eevdf, scxsel, scxsel_k3, W4 (the configuration list was given twice: the second set overwrote the first, 3 profiles kept) |

## Acceptance checklist

- [x] Gap reproduced in the VM with the existing tooling (W4 −4 to −6%, W5 −3 to −5%).
- [x] Profiled: event counts, guest perf (cycles and cpu-clock), per-hook cost accounting in the kernel.
- [x] Mechanism-only controls built (`scx_null`, `scx_nullsel`) and measured.
- [x] Hypothesis, patch in a kernel worktree branch from v7.2.11, built, exported
      (`vm/kfair/scx-rpc-cost.patch`).
- [x] A/B in the VM against unpatched sched_ext (same boot, runtime knob), with a minimal BPF
      scheduler and with default Aegis, 5 rounds, rotated order.
- [x] Negative/partial result reported with raw folders.
- [x] Host: `scx_nullsel` against EEVDF and Aegis on R8/R9 (§4b); the kernel patch itself is not tested on the host (no kernel install).
- [ ] SMT topology, non-rpc workloads with the knob on: not tested.
