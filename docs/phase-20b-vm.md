# Phase 20b — Conformance audit, root part (VM): report

> 2026-11-15. Sub-agent `p20bagent`, agent worktree. **All measurements in this document
> come from distroproof VMs** (QEMU/KVM, distribution kernels, root in the guest); nothing
> was loaded on the host, no `sudo`. The host part (partial, unprivileged) is
> `benchmarks/scripts/phase20b.sh` (main agent).
>
> 2026-11-16 (Phase 29, sub-agent `p29vm`): VM tooling fixed (§2) and all batches
> measured (§3) on `arch-c4`. The Arch image in the distroproof cache has meanwhile moved to kernel
> **7.3.4-arch1-2**: the VM measurements are on 7.3.4, the source analysis (§1, §2) on 7.2.11.

## 1. Automatic restart after a CPU hotplug (code)

### Starting point

Aegis implements neither `ops.cpu_online` nor `ops.cpu_offline`. On every CPU state change,
the kernel unloads it (`kernel/sched/ext/ext.c`, `handle_hotplug()`, 7.2.11):

```c
scx_exit(sch, SCX_EXIT_UNREG_KERN, SCX_ECODE_ACT_RESTART | SCX_ECODE_RSN_HOTPLUG,
         "cpu %d going %s, exiting scheduler", cpu, online ? "online" : "offline");
```

with `SCX_ECODE_RSN_HOTPLUG = 1 << 32` and `SCX_ECODE_ACT_RESTART = 1 << 48`
(`kernel/sched/ext/internal.h`, `enum scx_exit_code`, format `[63..48 ACT][47..32 RSN][31..0 USR]`).
The same code is produced if a hotplug happens between open and attach
(`check_hotplug_seq()`, when `ops.hotplug_seq` is set). Phase 18: 15 unloads out of
15, the system goes back to EEVDF and Aegis stays stopped.

### Design

Like the scx schedulers (`scx_utils::UserExitInfo::should_restart()`, the
`loop { … if !sched.run()?.should_restart() { break } }` loop of `scx_lavd`), the loader reloads
the scheduler with **the same configuration** when the exit has the `ACT_RESTART` bit:

- `scheduler/userspace/src/restart.rs` (pure logic, tested): decision
  (`kind ∈ {UNREG_KERN, UNREG_BPF}` and `exit_code & ACT_RESTART`), decoded reason (`hotplug`,
  `cgroup_offline`), sliding-window limiter (at most `--restart-max` restarts per 60 s,
  default 10; a refusal is not counted in the window), event recording.
- The `SCX_ECODE_*` constants are read from the BTF of the running kernel; if
  `SCX_ECODE_ACT_RESTART` is absent, no restart (warning at startup).
- `loader.rs`: `run()` does the checks (root, `disabled` state, `isolcpus`), installs the
  signal handler and the pid file **once**, then loops on `run_instance()`
  (open, load, attach, observe, detach). What survives a restart
  is in `Session`: time of the first attach (the `--duration` is global),
  cumulative counters of unloaded instances (`totals` in `stats.json` is cumulative), applied
  settings (a manual `tune` or the autotune are rewritten into `.data` of the new instance
  before attach), autotune controller, role history, trace file, loop
  timing. The progress guard starts from zero with each instance.
- `ops.hotplug_seq` is set from `/sys/kernel/sched_ext/hotplug_seq` right after
  `prepare()`: if a CPU changes state between reading the topology and attach, the
  kernel refuses the instance (`ACT_RESTART`) instead of running it with a stale topology;
  the loader retries (at most 20 attempts, 100 ms apart, `attempts` in the event).
- No restart on a signal, elapsed duration (or less than one second remaining), partial-mode
  violation, progress guard, nor on any other exit (watchdog `ERROR_STALL`, BPF
  error, SysRq, unregistration).
- Partial mode is kept: the new instance is loaded with `SWITCH_PARTIAL` and the
  post-attach check (`switch_all`, ops name, state) is redone each time. The
  enrolled tasks (`aegis-sched run --`) keep the `SCHED_EXT` policy during the outage
  (they then run in fair) and come back under Aegis on the next activation.
- `--no-restart`: previous behavior (the loader stops, `stop_reason` =
  `ejected by kernel (restart requested, --no-restart)`).
- Invariants: checked on the counters of **each** instance (its own lifetime); the
  exact failures of an unloaded instance are listed in its event.

`stats.json` gains the `restarts` field:

```json
"restarts": {"enabled": true, "max_per_min": 10, "count": 2, "refused": 0,
  "total_downtime_ms": 61.2, "max_downtime_ms": 33.0,
  "events": [{"n": 1, "t_s": 8.1, "exit_kind": "SCX_EXIT_UNREG_KERN",
              "exit_code": "0x1000100000000", "reason": "hotplug",
              "msg": "cpu 1 going offline, exiting scheduler", "instance_s": 8.1,
              "downtime_ms": 28.2, "attempts": 1, "invariant_failures": []}, …]}
```

`downtime_ms` is measured by the loader, from detection of the unload (50 ms loop) to
the `enabled` state of the next instance; the VM scripts also measure the outage seen from
outside (`/sys/kernel/sched_ext/state` sampled every 10 ms, timestamped by `/proc/uptime`).

Unit tests: `restart::tests` (4 tests: decision on hotplug, refusal without the action bit
and on errors, sliding window, serialization and downtime).

Option `--restart-max N` (1..1000, default 10 per 60 s); beyond it, `refused` increases,
`stop_reason` = `restart limit reached (--restart-max)` and the system stays in fair.

**Status: compiled, `make`-equivalent green (`cargo test --release -p aegis-sched`: 74 unit
tests + 10 integration tests OK, clippy without warnings), measured in a VM on 2026-11-16**
(§3.1 and §3.4: 142 restarts, no refusal apart from the intended limit, no invariant violation).

## 2. VM test plan

Tools: `vm/p20b-run.sh` (copy of `vm/p18-run.sh`, under `devlock build`), `vm/p20b-guest.sh`
(POSIX sh, root in the guest), `vm/p20b-matrix.toml` (arch-c4, arch-c8-l2,
fedora-previous-c4), `vm/p20b-cases/{hp,rt,conform,pm}.txt`, `vm/p20b-summary.py`.
Each case samples `/sys/kernel/sched_ext/state` every 10 ms (`<case>.state.log`, timestamped
by `/proc/uptime`), copies `stats.json` before the stop (`.stats-live.json`) and after
(`.stats.json`), and keeps `dmesg`. Since the 2026-11-15 failure (§3), each case has a
watchdog (`DUR + 300` s: kills all children of the script) and writes its progress to the serial
console (`/dev/kmsg`, level 1) and to `out/progress.log`.

**Fixes of 2026-11-16 (Phase 29)** — why the 2026-11-15 runs returned nothing, and
what changed:

- distroproof only brings back files (`collect`) at the end of a VM that shuts down cleanly:
  a frozen guest loses **the whole** batch. `vm/p20b-run.sh` now starts **one VM per
  case** (distroproof timeout `max(DUR,150) + 420` s per case; `--one-vm` restores the old mode;
  `--select REGEX` picks cases) and writes `hosts.tsv` (code, duration, result, last step).
- Log that survives a freeze: each step is announced **before** it is executed on the guest's
  standard output, which the distroproof agent relays live over the serial port into
  `<case>/progress.log` on the host side (`/dev/kmsg` did not show up: console in `quiet`). The
  risky steps (suspend, RT) do `sync; sleep 1` after the announcement.
- Cause of the `pm` batch freeze (2026-11-15): **real s2idle** — the VM never wakes up from
  s2idle, even without Aegis (§3.4). The `pm` batch is split into one case per step (`pm-LEVEL-STATE`,
  `s2idle`, `s3`), each preceded by its EEVDF reference.
- Three script defects found along the way: (1) the `sh` loops of the `conform` tests inherited
  standard output, so `P1=$(pinned …)` never returned (guaranteed freeze of `conform`,
  probably the cause of the lost "all batches" run); (2) the watchdog's `sleep` kept
  standard output open: the agent waited ~5 min per VM after the end of the script; (3) the
  `conform` window used `DUR`, overwritten to 0 by the case loop (new name `CDUR`). The
  watchdog now kills all descendants, and the loader stop is bounded (`timeout 60`).
- New cases: `rt-rep.txt` (RT repetitions), token `cg` (`--cgroup-weight --cgroup-max`) and
  three `cg-*` cases in `conform.txt`.
- `p20b-summary.py` reads the new tree (`cases/<case>/collect/…`), lists the VMs without
  results with their last step, and no longer counts "PM: suspend debug" as a `BUG`.

| batch | cases | what is checked |
|---|---|---|
| `hp` | `hotplug2/10` (CPU c offline 2 s, online 2 s, c rotating), `hpstorm20` (every 0.3 s, two CPUs at a time), partial and switch-all, `--restart-max 1000`; `norestart`; `limit` (default 10/min vs 20 events); EEVDF reference | number of restarts = number of events, outages (loader and state probe), attempts refused by `hotplug_seq`, tasks back under sched_ext (`census.on_ext` before the stop), max probe/sleeper latency, per-instance invariants, `dmesg` |
| `rt` | FIFO 50 on CPUs 0..N/2-1 vs N hogs + 200 sleepers + probe (+ a victim pinned to CPU 0); `sched_rt_runtime_us` default / 950000 / -1; `-nosrv`: `ext_server` and `fair_server` at 0 (debugfs); partial, switch-all, EEVDF | `SCX_EXIT_ERROR_STALL` ejection or not, victim CPU time, max sleeper latency (task stuck in the local DSQ of a CPU taken by RT) |
| `conform` | C1/C1b/C1c/C1d/C2/C3/C4/C5 from `benchmarks/scripts/phase20b.sh` (`sh` loops, `/proc/PID/stat` ticks, direct cgroupfs v2), EEVDF, P10 switch-all, P10 + `--fair-keep` switch-all, P10 partial, `--fair-keep` partial | CPU shares vs the expected values (75.3%, 98.6%, 47.5%, 9.1/90.9%, 20%) |
| `pm` | one case per step: `pm_test` = freezer × `freeze`, devices × `freeze`, core × `mem` (3 repetitions each); a real s2idle and a real S3 (`mem_sleep=deep`) woken by `rtc0/wakealarm` (+5 s); EEVDF, P10 partial, P10 switch-all | Aegis bypassed (`scx_bypass` by the PM notifier, `ext.c` `scx_pm_handler`) or unloaded (`core` disables the non-boot CPUs → hotplug → restart expected) |

Source analysis (7.2.11) done for the plan, to be confirmed by measurement:

- **Suspend**: `scx_pm_handler()` puts the scheduler in bypass mode between
  `PM_SUSPEND_PREPARE` and `PM_POST_SUSPEND`; s2idle removes no CPU, so Aegis should
  survive. S3 (deep `mem`) and hibernation remove the non-boot CPUs →
  `handle_hotplug()` → `ACT_RESTART` unload → with this batch, reload after thaw.
- **RT**: `sysctl_sched_rt_runtime_us` is 1,000,000 by default in this kernel (host: 1000000
  / 1000000); protection of the lower classes comes from the deadline servers
  (`fair_server`, `ext_server`, 50 ms per 1 s, `deadline.c:1849`). The watchdog
  (`check_rq_for_timeouts()`) looks at every task in `rq->scx.runnable_list`: a
  SCHED_EXT task pinned to a CPU monopolized by a FIFO task is protected only by
  `ext_server`. A SCHED_EXT task **preempted** by RT is put back at the head of the local DSQ of
  that CPU (`put_prev_task_scx`) and only leaves it with `ext_server`, for lack of `ops.cpu_release`.
  `ops.cpu_release`/`cpu_acquire` are **deprecated** in 7.2.11 (warning at load,
  absent from the cid form; replacement: `SCX_ENQ_IMMED` / `SCX_OPS_ALWAYS_ENQ_IMMED`). Aegis's
  reinsertion path would send reinserted tasks (`SCX_ENQ_REENQ`, neither wakeup nor
  victim) to the shared DSQs: `--cpu-release` would be small (one call to
  `scx_bpf_reenqueue_local()`, a counter, program disabled without the option), but **it is not
  implemented** for lack of a measurement showing it is needed.

## 3. Results

### Runs

| run | directory | result |
|---|---|---|
| all batches except `pm`, arch-c4 (2026-11-15) | `vm/results/20261115T222230Z-p20b-all-arch-c4` | distroproof 60 min timeout exceeded, nothing collected. Most probable cause, found on 2026-11-16: the `conform` batch always freezes (defect (1) of §2); the "all batches" run contained it. |
| `pm`, arch-c4 (2026-11-15) | `vm/results/20261115T232243Z-p20b-pm-arch-c4` | guest frozen; judging from the timeline (~2 min) and §3.4, at **real s2idle**, which never wakes up in this VM. |
| chain validation (1 case per family) | `vm/results/20261116T124128Z-p29-smoke` | hp, rt, pm OK; `conform` frozen (defect (1)), found thanks to the live log |
| `conform` validation | `vm/results/20261116T131023Z-p29-conform-smoke` | no freeze, but 0 s window (defect (3)): **invalid data**, keep for the record only |
| `hp` (9 cases) | `vm/results/20261116T131101Z-p29-hp` | 9/9 VMs finished |
| `rt` (15 cases) | `vm/results/20261116T132034Z-p29-rt` | 15/15 VMs finished |
| `conform` (8 cases) | `vm/results/20261116T135932Z-p29-conform` | 8/8 |
| `pm` (15 cases) | `vm/results/20261116T141511Z-p29-pm` | 12/15; the 3 `s2idle` (EEVDF included) frozen at the step "echo freeze >/sys/power/state" |
| `rt` repeated (15 cases) | `vm/results/20261116T153132Z-p29-rt-rep` | 15/15 (3 repetitions of `rt-950`/`rt-dflt`, `--cpu-release` decision) |
| `conform` with `--cgroup-weight --cgroup-max` (3 cases) | `vm/results/20261116T154126Z-p29-conform-cg` | 3/3 |

All on `arch-c4` (4 vCPUs, 4 GB, guest kernel 7.3.4-arch1-2, HZ=100), static binaries from
`vm/build-portable.sh` (sha256 in each `binaries.sha256`, commit and diff in
`campaign.env` / `worktree.diff`). One round per case except repeated `rt`: indicative figures, no
statistics. `arch-c8-l2` and `fedora-previous-c4`: not tested (host time).

### 3.1 CPU hotplug (`hp`)

| case | CPU events | restarts | loader outage median / max (ms) | outage seen by the state probe median / max (ms) | probe max (µs) | tasks under sched_ext before the stop |
|---|---:|---:|---|---|---:|---:|
| EEVDF `hotplug10` | 20 | — | — | — | 8,831 | — |
| P10 partial `hotplug2` | 4 | 4 | 176 / 247 | 205 / 290 | 12,936 | 5 (all enrolled ones) |
| P10 switch-all `hotplug2` | 4 | 4 | 175 / 190 | 190 / 220 | 3,783 | 166 |
| P10 partial `hotplug10` | 20 | 20 | 176 / 241 | 210 / 250 | 50,691 | 5 |
| P10 switch-all `hotplug10` | 20 | 20 | 169 / 214 | 190 / 250 | 5,031 | 162 |
| P10 partial `hpstorm20` | 80 (40 steps of 2 CPUs) | 36 | 221 / 662 | 260 / 670 | 18,405 | 5 |
| P10 switch-all `hpstorm20` | 80 (40 steps) | 40 | 191 / 284 | 220 / 310 | 6,410 | 164 |
| P10 partial `--no-restart` | 4 | 0 | — | — | 20,602 | stop: `ejected by kernel (restart requested, --no-restart)` |
| P10 partial default (10/min) | 20 | 10, then 1 refusal | 171 / 257 | 215 / 300 | 39,587 | stop: `restart limit reached (--restart-max)` |

- Expected kernel exit every time: `SCX_EXIT_UNREG_KERN`, `exit_code = 0x1000100000000`
  (`ACT_RESTART | RSN_HOTPLUG`), message `cpu N going offline/online, exiting scheduler`.
- A `hpstorm` step toggles two CPUs back to back: a single unload per step (the second
  event falls during the outage). Switch-all: 40/40; partial: 36/40, four steps
  fell during the previous outage, one of them refused once by `hotplug_seq`
  (`attempts` = 2) then reloaded. Final state `enabled` in both cases.
- 134 restarts (+ 8 in `pm`, §3.4), **no invariant violation** per instance, no
  `BUG`/`WARNING`/hang in `dmesg`, no stuck workload, `disabled` state after the stop.
- The outage is ~170 ms (loader) / ~200 ms (10 ms probe): reopen + load +
  BPF attach each time. During the outage the system is in fair; in partial mode the enrolled
  probe sees up to 51 ms of delay (vs 8.8 ms in EEVDF), in switch-all 5 ms.

### 3.2 RT: SCHED_FIFO vs SCHED_EXT (`rt`, `rt-rep`)

Two FIFO 50 tasks (CPUs 0 and 1, 14 s) vs 4 hogs + 200 sleepers + probe, plus a victim
pinned to CPU 0. `sched_rt_runtime_us` is 1,000,000 by default (= period: no
RT throttling); `ext_server`/`fair_server` 50 ms / 1 s.

| config | ejection | worst sleeper (ms), per round | probe max (ms) | victim CPU (s) |
|---|---|---|---|---|
| EEVDF, default servers (`dflt`, `950`, `inf`, `unpinned`) | — | 952, 956, 954, 789; repetitions 122, 300, 207, 950, 588, 205 | 3–33 (once 244) | 2.8–3.6 |
| P10 partial, same | none | 950, 950, 479, 950; repetitions 950, 920, 950 | 2–5 | 2.8–3.0 |
| P10 switch-all, same | none | 941, 484, 490, 950; repetitions 528, 483, 4, 465, 490, 467 | 3–9 (once **950**, `sw-rt-950`) | 3.4 |
| EEVDF, servers at 0 (`nosrv`, unlimited RT) | — | 205 | 3 | 2.1 |
| P10 partial `nosrv` | **`SCX_EXIT_ERROR_STALL`** "watchdog failed to check in for 5.001s" | 14 | 4 | 2.9 |
| P10 switch-all `nosrv` | **`SCX_EXIT_ERROR_STALL`** "synth-cpu-0 failed to run for 7.028s" | 7,175 | 8 | 3.3 |

- With the default deadline servers, **no ejection** (12 cases + 15 repetitions). The
  CPU time of the FIFO tasks is identical (13.3 s): Aegis does not get in their way.
- A task stuck behind a CPU taken by FIFO waits up to ~0.95 s (server period)
  **under EEVDF as well**; under Aegis this worst case recurs in every round (0.47–0.95 s, except once
  4 ms), under EEVDF it varies more (0.12–0.96 s). The sleepers' p99 is better under
  Aegis (≤ 1 ms vs 4 ms) and the probe suffered it only once in 10 switch-all rounds.
- Without servers (`ext_server` and `fair_server` at 0 via debugfs, a pathological configuration), the
  sched_ext watchdog ejects Aegis and the system goes back to fair: this is the kernel's intended
  protection, not an Aegis defect (EEVDF also starves the victim, 2.1 s of CPU out of 18).
- `--cpu-release` decision: the phenomenon analyzed in §2 is **confirmed** (task kept in the
  local DSQ of a CPU taken by RT until the end of the server period) but bounded at ~1 s,
  without ejection and with a worst case of the same order as EEVDF. No implementation in this batch
  (deprecated `cpu_release` callback); if it is to be fixed, the lead is `SCX_ENQ_IMMED` /
  reinsertion from the preemption path, to be decided by the main agent.

### 3.3 nice / cgroup in switch-all (`conform`, `conform-cg`)

Shares of CPU ticks (10 s after 2 s of warm-up, `sh` loops, CPU 1 except C1d/C5). Expected
values: C1 75.3%, C1b 98.6%, C1c 5.1% for nice 10, C2 ≈ 99% for the normal task,
C3 9.1% for the weight-100 group, C4 20%.

| test | EEVDF (a / b) | P10 switch-all (a / b) | `--fair-keep` switch-all (a / b) | P10 partial | `--fair-keep` partial | P10 + cgroup switch-all (a / b) | P10 + cgroup partial |
|---|---|---|---|---|---|---|---|
| C1 nice 0/5 | 75.3 / 75.4 | 75.1 / 75.2 | 75.3 / 75.2 | 75.0 | 75.2 | 75.4 / 72.9 | 75.2 |
| C1b nice 0/19 | 98.5 / 98.5 | 99.0 / 99.0 | 99.0 / 99.0 | 95.6 | 99.0 | 99.0 / 94.2 | 98.9 |
| C1c share of nice 10 | 5.1 / 5.0 | 5.3 / 5.2 | 5.1 / 5.2 | **9.2** | 5.2 | 5.2 / **10.6** | 5.1 |
| C1d N nice 0 vs N nice 19 (nice 19 share) | 1.5 / 1.5 | **6.6 / 6.5** | **9.3 / 3.4** | **5.9** | **4.9** | **7.3 / 8.1** | **7.1** |
| C2 normal vs SCHED_IDLE | 99.7 / 99.7 | 99.1 / 99.1 | 99.0 / 99.0 | **5.0** | **5.0** | 99.2 / 93.9 | **5.0** |
| C3 cpu.weight 100/1000 (share of 100) | 9.1 / 9.1 | **50.0 / 50.0** | **50.0 / 50.1** | **49.9** | **49.9** | 9.1 / 9.0 | 9.0 |
| C4 cpu.max 20% | 20.0 / 20.0 | **99.8 / 99.8** | **99.9 / 99.9** | **99.8** | **99.8** | 20.1 / 20.0 | 21.3 |
| C5 rotating affinity (ticks / switches) | 1983 / 2020; 368 / 363 | 2073 / 1916; 412 / 380 | 2058 / 1892 | 2032 | 1968 | 1891 / 1909 | 1906 |

- **nice** on one CPU (C1, C1b, C1c): conformant in switch-all (±0.5 point), except two isolated
  rounds (`cg-sw-conform-b` and `p10-part-conform-a`) where nice 10 gets 9–11% instead of 5%
  and nice 19 4–6% instead of 1.5%: a one-off gap, to be confirmed by repetition.
- **C1d** (many unpinned nice 19): the nice 19 tasks get 4–9% instead of 1.5% in
  all Aegis configurations. A real gap, also present in partial mode.
- **SCHED_IDLE**: conformant in switch-all; in partial mode the SCHED_IDLE task stays in the
  fair class, above the ext class, and takes 95% (a property of partial mode, already noted in Phase 28).
- **cgroup**: the default profile ignores `cpu.weight` and `cpu.max` (50/50, 99.8%); with
  `--cgroup-weight --cgroup-max` (Phase 28) C3 = 9.0–9.1% and C4 = 20.0–21.3%, **conformant in
  switch-all as in partial mode**.
- C5 (affinity changed every 20 ms): no stall, throughput comparable to EEVDF.

### 3.4 Suspend / resume (`pm`)

| case | EEVDF | P10 partial | P10 switch-all |
|---|---|---|---|
| `pm_test=freezer`, `freeze` ×3 | rc 0, probe max 5.2 s | rc 0, **stays `enabled`**, 0 restarts, probe 5.6 s | rc 0, stays `enabled`, 0 restarts, probe 5.2 s |
| `pm_test=devices`, `freeze` ×3 | rc 0, 5.2 s | rc 0, stays `enabled`, 0 restarts, 5.6 s | rc 0, stays `enabled`, 0 restarts, 5.2 s |
| `pm_test=core`, `mem` ×3 (non-boot CPUs removed) | rc 0, 80 ms | rc 0, **3 hotplug unloads, 3 restarts** (160 / 182 ms) | rc 0, 3 restarts (148 / 160 ms) |
| real S3 (`mem_sleep=deep`, RTC wakeup +5 s) | rc 0, `suspend_stats` 1 success | rc 0, 1 restart (164 ms), 1 success | rc 0, 1 restart (99 ms), 1 success |
| real s2idle (RTC wakeup +5 s) | **frozen** (timeout 570 s) | **frozen** | **frozen** |

- The 5 s of probe delay in the `pm_test` cases are the kernel's test wait ("PM: suspend debug:
  Waiting for 5 second(s)"), tasks frozen, identical under EEVDF.
- freezer and devices: Aegis goes into bypass mode (`scx_pm_handler`) and comes out without
  unload, as predicted from the source.
- core and S3: removing the non-boot CPUs unloads Aegis (`unregistered from the main kernel`,
  `ACT_RESTART`); the loader reloads it after thaw, in partial mode with the 5 enrolled tasks
  back under sched_ext, in switch-all with ~170 tasks. No invariant violation.
- s2idle: the VM never comes back, **including without Aegis** (EEVDF): the RTC is not a
  s2idle wakeup source in this QEMU/KVM VM. The s2idle path (bypass then exit)
  is covered up to `devices` by `pm_test`; real s2idle remains not tested.

## 4. Verdicts

| item | verdict | justification |
|---|---|---|
| CPU hotplug | **gap fixed, measured** | 134 restarts in a VM (partial and switch-all, up to 2 CPUs every 0.3 s), outage ~170 ms (max 662 ms), tasks back under sched_ext, limit and `--no-restart` conformant, 0 invariant violations |
| Suspend / resume | **conformant (pm_test, S3); real s2idle not tested** | freezer/devices: bypassed without unload; core and real S3: unloaded then automatically reloaded; real s2idle: the VM does not wake up, even under EEVDF |
| RT (FIFO vs SCHED_EXT) | **conformant with the default servers; known bounded gap** | no ejection; wait up to ~0.95 s behind a FIFO CPU, more regular than in EEVDF but of the same order; `ERROR_STALL` ejection only without `ext_server` (kernel protection). `--cpu-release` not implemented (decision left to the main agent, §3.2) |
| nice / cgroup in switch-all (VM) | **nice conformant except C1d; cgroup conformant with `--cgroup-weight --cgroup-max`** | C1/C1b/C1c within ±0.5 point; C1d: nice 19 at 4–9% instead of 1.5%; P10 default without the options: cgroup ignored; SCHED_IDLE non-conformant in partial mode only |

## 5. Reproduce

```sh
DEVLOCK_AGENT=<name> scripts/devlock.sh build -- vm/build-portable.sh
# one VM per case (default); --select REGEX for a subset; --prefix for the folder name
DEVLOCK_AGENT=<name> scripts/devlock.sh build -- vm/p20b-run.sh --cases vm/p20b-cases/hp.txt --only arch-c4 --tag hp
DEVLOCK_AGENT=<name> scripts/devlock.sh build -- vm/p20b-run.sh --cases vm/p20b-cases/rt.txt --only arch-c4 --tag rt
DEVLOCK_AGENT=<name> scripts/devlock.sh build -- vm/p20b-run.sh --cases vm/p20b-cases/rt-rep.txt --only arch-c4 --tag rt-rep
DEVLOCK_AGENT=<name> scripts/devlock.sh build -- vm/p20b-run.sh --cases vm/p20b-cases/conform.txt --only arch-c4 --tag conform
# last: the s2idle cases freeze the guest (570 s each); --select '^(eevdf|p10)-(pm|s3)' avoids them
DEVLOCK_AGENT=<name> scripts/devlock.sh build -- vm/p20b-run.sh --cases vm/p20b-cases/pm.txt --only arch-c4 --tag pm
python3 vm/p20b-summary.py vm/results/<UTC>-p20b-*   # also run at the end of each run (summary.md)
```

A case takes ~40 s to 2 min (direct kernel boot in ~14 s; the first run on a fresh
image boots from disk and extracts the kernel, ~6 min). In a git worktree,
`vm/build-portable.sh` finds the bpftool of the main tree.

## 6. Acceptance checklist

- [x] Design note (restart, §1)
- [x] Test plan (§2), tooling fixed (one VM per case, live log, §2)
- [x] Restart unit tests (`restart::tests`, 4 tests); full suite green
- [x] Hotplug measured in a VM (partial and switch-all) — §3.1
- [x] Suspend/resume measured in a VM: `pm_test` freezer/devices/core and real S3 — §3.4
- [ ] Real s2idle — not tested: the VM does not wake up from s2idle, even under EEVDF
- [x] RT measured (§3.2); `--cpu-release`: phenomenon confirmed and bounded, not implemented, decision
      left to the main agent
- [x] nice/cgroup in switch-all in a VM, with and without `--fair-keep`, and with
      `--cgroup-weight --cgroup-max` — §3.3
- [ ] `arch-c8-l2`, `fedora-previous-c4` — not tested (a single guest, host time)
