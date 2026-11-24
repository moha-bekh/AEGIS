# Test environment — Phase 00 qualification

Recorded on **2026-11-13** by read-only inspection (`scripts/preflight.sh`, verdict:
**0 FAIL**, WARNs listed below). Replay: `scripts/preflight.sh --json machine.json`.

## Machine

| Item | Value |
|---|---|
| Host | `test-host`, **bare metal** (`systemd-detect-virt=none`) |
| Motherboard | MSI MPG X570 GAMING PRO CARBON WIFI (MS-7B93), BIOS 1.Q2 |
| CPU | AMD Ryzen 9 3900X (Zen 2), 12 cores / 24 threads, SMT on, 1 socket, 1 NUMA node |
| Caches | L2 512 KiB/core; **4 L3 domains** of 16 MiB (CCX): `0-2,12-14` `3-5,15-17` `6-8,18-20` `9-11,21-23` |
| Memory | 62 GiB, swap 4 GiB, zswap disabled |
| Frequency | `amd-pstate-epp`, governor `powersave`, EPP `balance_performance`, boost on (≤ 5.16 GHz until 2026-11-18; BIOS overclocking set to Auto since, ≤ 4.67 GHz, see `phase-38.md` §5) |
| cpuidle | `acpi_idle` / governor `menu`; states POLL, C1 (1 µs), C2 (18 µs declared) |
| Storage | NVMe, btrfs |
| Network | Wi-Fi `wlo1` (192.168.1.36/24, default route); Ethernet `enp38s0` DOWN; `tailscale0` |
| Users | a single one (`moha`), idle load ≈ 0 |

Topology note: the 4 CCXs with separate L3s make cache locality significant
(costly inter-CCX migrations) — to be exploited/measured in Phase 04/07.

## OS and kernel

| Item | Value |
|---|---|
| Distribution | Arch Linux (rolling) |
| Kernel | **7.3.5-arch1-1** `#1 SMP PREEMPT_DYNAMIC Tue, 17 Nov 2026 22:28:33 +0000` (package `linux 7.3.5.arch1-1`) since 2026-11-21; **7.2.11-arch1-1** `Fri, 16 Oct 2026` before (see "Kernel update 2026-11-21") |
| Cmdline | `root=PARTUUID=… zswap.enabled=0 rootflags=subvol=@ rw rootfstype=btrfs` (no `nohz_full`/`isolcpus`) |
| Preemption | `CONFIG_PREEMPT=y`, `PREEMPT_DYNAMIC=y`, `HZ=1000`, `NO_HZ_FULL=y` (inactive without cmdline) |
| Default scheduler | **fair = EEVDF** class; autogroup enabled |
| cgroups | v2 (`cpuset cpu io memory hugetlb pids rdma misc dmem`) |
| glibc | 2.44 |

### Kernel configuration (`/proc/config.gz`)

Required (all **=y**): `SCHED_CLASS_EXT`, `BPF`, `BPF_SYSCALL`, `BPF_JIT`, `BPF_JIT_ALWAYS_ON`,
`BPF_JIT_DEFAULT_ON`, `DEBUG_INFO_BTF`.
Recommended (all **=y**): `EXT_GROUP_SCHED`, `DEBUG_INFO_BTF_MODULES`, `SCHEDSTATS`, `SCHED_INFO`,
`BPF_EVENTS`, `KPROBES`, `FTRACE`, `PERF_EVENTS`, `TASK_DELAY_ACCT`, `SCHED_CORE`, `SCHED_MC`, `SCHED_SMT`.

### sched_ext state at the time of inspection

```
/sys/kernel/sched_ext/state       disabled
/sys/kernel/sched_ext/switch_all  0
/sys/kernel/sched_ext/enable_seq  0      # no BPF scheduler loaded since boot
/sys/kernel/sched_ext/nr_rejected 0
/sys/kernel/btf/vmlinux           present, 6,531,579 bytes
```
No `scx_*` process, no `scx_loader` service.

**sched_ext compatibility: confirmed by the configuration and by building** the official
v7.2.11 examples and scx v1.1.4 against the BTF of the running kernel. **Actual loading was
not tested** (Gate A).

### Kernel update 2026-11-21 (7.2.11 → 7.3.5)

Full `pacman -Syu` by the user (with Steam and `lib32-nvidia-utils` for MANUAL-01), then reboot.
New versions: kernel 7.3.5-arch1-1, NVIDIA open driver 620.73.04, clang 23.1.5, libbpf 1.8.0,
perf 7.3.5. Unchanged: HZ=1000, PREEMPT_DYNAMIC, `CONFIG_PREEMPT_RCU=y`, cmdline, glibc 2.44.
New in the kernel config: `CONFIG_EXT_SUB_SCHED=y` (sched_ext sub-schedulers; `kernel/sched/ext/`
is now a directory with `sub.c`).

Re-verification (2026-11-21):
- `third_party/linux` moved to v7.3.5 (`988117cc`); vendored `tools/sched_ext/include` re-copied
  (`scheduler/bpf/include/PROVENANCE.md`). Every `scx_bpf_*` kfunc Aegis calls exists in the
  running BTF. The new headers add the library's fentry program `scx_lib_init_probe`; Aegis leaves
  it unattached, which is harmless here because with `CONFIG_PREEMPT_RCU=y`
  `is_migration_disabled()` takes the same path as in 7.2.11.
- `make test` 66/66; Gate A (Aegis, partial, 20 s) 0 failures
  (`benchmarks/results/20261121T092039Z-gate-a-aegis`); `scx_lavd --partial` and
  `scx_nullsel -p` load and stop cleanly; scx_null/nullsel rebuilt against the new BTF.
- vLLM 0.34.0 / torch 2.14.0+cu130 see the GPU; fp16 matmul matches fp32.
- The compile workload stays the 7.2.11 source tree (`~/.cache/aegis/apps/linux-7.2.11`), so the
  build benchmark is the same work before and after.

**Every result dated before 2026-11-21 ~09:00 UTC was measured on 7.2.11.** Comparisons across the
update are not paired; the post-update EEVDF reference and screening are recorded here:


- EEVDF quick reference refreshed: `benchmarks/results/20261121T092330Z-quick-ref`
  (`benchmarks/reference/eevdf-quick.json`).
- A/A screening of the default (`20261121T092722Z-quick`, 2 paired rounds, `--server --media`,
  0 ejections). Aegis medians vs the last 7.2.11 screens (20261120T190718Z, 20261120T092046Z):
  Q1 probe p99 9.0 µs (8.5–9.2), Q2 interactive p99 9.7 µs (9.7–11), Q3 build 11.5 s (11.5–11.6),
  Q4 hackbench 6.39 s (6.45–6.74), Q5 153k req/s (153k), Q6 79k req/s (78–79k), Q8 0 A.D.
  18.4 s (18.1–24), Q9 27.7k req/s (27.3–27.4k): unchanged within noise. EEVDF moved slightly
  (hackbench 6.73 → 6.3 s, Q9 13.7k → 14.5k req/s, Q1 probe p99 8.7 → 23 µs). The A/A pair also
  shows the screen's tail noise: single-round swings up to ×10 on the Q4 probe p99 and ×6 on the
  Q1 p99.9, so those rows are only read after confirmation.

## Security and permissions

| Parameter | Value | Consequence |
|---|---|---|
| `kernel.unprivileged_bpf_disabled` | 2 | loading a scheduler requires root (`CAP_BPF` + `CAP_PERFMON`, see sched-ext-notes §9) |
| `kernel.perf_event_paranoid` | 2 | kernel `perf`/bpftrace only as root |
| `kernel.kptr_restrict` | 0 | — |
| lockdown | `[none]` | no restriction of BPF helpers |
| LSM | capability, landlock, lockdown, yama, bpf | — |
| `kernel.sysrq` | **16** | **keyboard SysRq-S disabled** (requires bit 256); `/proc/sysrq-trigger` (root) works |
| sudo | password required | all privileged steps are done by the user |
| unprivileged `SCHED_EXT` | OK | `chrt -e 0 cmd` tested: policy 7, run by fair as long as no scheduler is loaded |

## Toolchain

| Tool | Version | Source | Status |
|---|---|---|---|
| clang / LLVM | 23.1.3 | package `clang`/`llvm` | OK (≥ 16, BPF target checked) |
| gcc | 16.2.1 | system | OK |
| make / ninja | 4.4.1 / 1.13.2 | system | OK |
| Rust | rustc/cargo 1.99.1, rustup 1.29.1 | `~/.cargo` | OK, pinned (`rust-toolchain.toml`) |
| libbpf | 1.7.0 (system); 1.8.0 (built from the 7.2.11 tree for the examples) | | OK |
| libelf / zlib | 0.197 / 1.3.2 | system | OK |
| bpftool | **v7.8.0 built locally** (`third_party/linux/tools/sched_ext/build/sbin/bpftool`) | package `bpf` missing | OK |
| kernel headers | `linux-headers` **missing** | | not blocking (vmlinux.h generated from BTF) |
| pahole | missing | | not blocking (BTF already provided by the kernel) |
| perf | 7.2.11 | system | OK (root for the kernel) |
| bpftrace | 0.27.0 | system | OK (root) |
| stress-ng / fio | 0.22.01 / 3.42 | system | OK |
| turbostat, jq, chrt (`--ext`), taskset, numactl, systemd-run | present | | OK |
| hyperfine, schbench, trace-cmd, cyclictest, drgn, shellcheck | **missing** | | optional |

### Pinned sources (`scripts/third-party.lock`)

| Component | Revision | Result |
|---|---|---|
| Linux stable | **v7.2.11** `a2de78ee6ed8bf8cd99d177c74865a6e8c3cb6ea` (sparse) | 8 `tools/sched_ext` examples built: `scx_simple`, `scx_central`, `scx_cpu0`, `scx_flatcg`, `scx_pair`, `scx_qmap`, `scx_sdt`, `scx_userland` |
| sched-ext/scx | **v1.1.4** `e7b3a219617472cf78880ac424714e52c932db61` | `scx_rustland` 1.1.4 (rustland_core 2.4.15) and `scx_lavd` 1.1.4 built |

Revisions chosen for what follows: **`scx_simple` from the v7.2.11 tree** (identical to the running kernel,
hence same kfunc names and same `struct sched_ext_ops`) and **`scx_rustland` from scx v1.1.4**
(latest release, compatible with ≥ 6.12 through its `compat` layers).

Findings:
- Stock `scx_simple` does **not** enable `SCX_OPS_SWITCH_PARTIAL` (options: `-f` FIFO, `-v`) → it
  switches the whole system. Kernel support for the flag is present (`internal.h:133`).
- `scx_rustland` and `scx_lavd` offer `--partial`.

### Missing dependencies (exact)

None is blocking for Phase 01.

| Missing | Use | Installation (to be done by the user, if desired) |
|---|---|---|
| `bpf` (system bpftool) | convenience; replaced by the local build | `sudo pacman -S bpf` |
| `linux-headers` | modules/headers; useless for CO-RE | `sudo pacman -S linux-headers` |
| `scx-scheds` | ready-made scx binaries; replaced by the local build | not recommended (unpinned versions) |
| `schbench` | second latency instrument (Phase 06) | build from git, unprivileged — to do |
| `hyperfine`, `trace-cmd`, `shellcheck`, `drgn` | convenience / debug | `sudo pacman -S hyperfine trace-cmd shellcheck`; drgn through pip |

## Access paths and recovery

| Path | State | Note |
|---|---|---|
| Remote SSH | **Tailscale SSH** (`RunSSH: true`, served by `tailscaled`) | **no OpenSSH** (`sshd.service` disabled); depends on `tailscaled`, `wpa_supplicant`, NetworkManager — all normal user-space tasks |
| Network | Wi-Fi only | Ethernet DOWN |
| Local console | screen connected (DP), `ly` login on tty1 | independent path if someone is in front of the machine |
| tmux | server running | survives an SSH cut; does not protect against a freeze |
| Keyboard SysRq-S | **disabled** (`kernel.sysrq=16`) | see Gate A |

**Main risk**: in switch-all mode, a faulty scheduler also slows down/starves
`tailscaled` → loss of the remote session until ejection by the watchdog (≤ 30 s). Hence the
mandatory partial switch (ADR 0003) and the request for an independent path.

### Recovery procedure

In escalation order (automated by `scripts/recover.sh --apply`, standalone, POSIX sh):

1. **Stop the loader** (`Ctrl-C` / `SIGINT`) → clean unregistration, return to fair.
2. **`SIGKILL` the loader** → closing the struct_ops `bpf_link` also unregisters the scheduler.
3. **`echo S | sudo tee /proc/sysrq-trigger`** → sched_ext reset on the kernel side (independent of the loader
   and of the `kernel.sysrq` mask).
4. **Automatic**: sched_ext watchdog (runnable task not served ≤ 30 s) or BPF error →
   ejection of the scheduler by the kernel.
5. From the local console, if keyboard SysRq is allowed (`kernel.sysrq` bit 256): `Alt+SysRq+S`.
6. Last resort: reboot (since no setting is persistent, the machine returns to the baseline).

Check: `cat /sys/kernel/sched_ext/state` → `disabled`; `scripts/recover.sh` (status);
logs: `journalctl -k | grep sched_ext`.

The return to the baseline **does not depend on an agent session**: `recover.sh` uses neither the repo, nor
Rust, nor jq, and can be copied to `/usr/local/sbin` (Gate A).

## Fair (EEVDF) baseline — 2026-11-13

Results: `benchmarks/results/20261113T083246Z-baseline-fair/`. Probe `wakeup-probe` (1 thread,
period 1 ms, timer slack 1 ns, SCHED_OTHER); N hogs `stress-ng --cpu`; 3 repetitions × 20 s.
Latency in µs, median of the 3 runs (min–max across runs for p99.9).

| Hogs | p50 | p99 | p99.9 (min–max) | max (worst run) | missed periods | CPU util | stress-ng bogo-ops/s |
|---:|---:|---:|---:|---:|---:|---:|---:|
| 0 (idle) | 3.7 | 117.7 | 118.2 (117.8–130.9) | 160 | 0 | 0.4 % | — |
| 12 (N/2) | 4.6 | 6.8 | 47.1 (22.3–54.5) | 2,717 | 2 | 50 % | 21,102 |
| 24 (N) | 4.6 | 5.7 | 948 (831–965) | 3,659 | 13 | 100 % | 32,662 |
| 48 (2N) | 4.8 | 6.7 | 2,404 (2,327–2,803) | 4,205 | 82 | 100 % | 32,865 |

Reading (cautious interpretation):
- **The tail (p99.9/max) is the useful signal**: it goes from ~50 µs to ~1 ms then ~2.4 ms when
  the number of hogs reaches and then exceeds the number of CPUs, while p50/p99 stay ~5 µs. This is
  exactly the target of the Aegis hypothesis (tail latency of interactive tasks under load).
- Throughput saturates at N = 24 (SMT): 2N brings no extra bogo-ops.
- **At idle, latency is higher than under load** (p99 ≈ 118 µs) and bimodal across runs
  (p50 3.6 µs vs 15 µs). Not explained at this stage: the declared C2 exit latency (18 µs) is not
  enough; leads: actual CC6 exit of Zen 2, frequency ramp-up (`powersave`). To be studied
  with `turbostat` (root) — without changing the governor without consent.
- Measurements in `powersave`/boost on, not controlled: the spread between campaigns must be
  checked before any comparison (Phase 06).
