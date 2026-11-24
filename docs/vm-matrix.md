# VM matrix (track B): Aegis on other distribution kernels

Status: matrix run on 2026-11-14 (15 targets); results below, one repetition per point.

## Purpose

The development host offers only one kernel (7.2.11-arch1-1), 24 threads, and forbids
switch-all mode (remote access through Tailscale SSH over Wi-Fi, ADR 0003). The VM matrix tests Aegis where
the host cannot go:

- **distribution kernels** (6.12 to 7.2): is sched_ext present or not, does the BPF object
  compiled on 7.2 (CO-RE) load, and if not, the exact error;
- **switch-all mode** (all fair tasks go through Aegis), in a disposable VM;
- **the number of CPUs**: 2, 4, 8, 16 vCPUs.

Tool: [distroproof](../../distroproof) (QEMU/KVM VMs booted from the official cloud image of
each distribution, **with the distribution's kernel**), as root in the guest.

## Method

### Portable binaries (`vm/build-portable.sh`)

The guests have an older glibc than the Arch host (and Alpine uses musl): the binaries
are linked **statically** (`static-pie`, no shared library) in a separate target directory
(`vm/build/target`); the host build (`target/release`, dynamic, default features)
is not modified.

- **musl ruled out**: the `vendored` feature of libbpf-sys builds libelf from elfutils, whose
  `configure` requires `argp_parse`, `fts_close` and `_obstack_free` (elfutils/configure.ac:639-662),
  which musl lacks. The musl build with vendored libelf therefore fails at configuration.
- **chosen: static glibc** (`-C target-feature=+crt-static`, explicit `x86_64-unknown-linux-gnu`
  target so that RUSTFLAGS do not reach the build scripts), with
  `--features libbpf-rs/vendored` (libbpf, libelf, zlib built from the libbpf-sys
  sources). aegis-sched and the workloads use neither NSS nor dlopen: the static binary does not
  depend on any glibc at run time. It also runs on Alpine (musl) and NixOS (no FHS).
- The BPF object is still compiled against the host kernel's BTF (vmlinux.h 7.2): on other
  kernels, libbpf's CO-RE relocation applies — precisely what the matrix tests.

### Switch-all mode reserved for VMs (`aegis-sched start --switch-all`)

`--switch-all` clears `SCX_OPS_SWITCH_PARTIAL` (`1LLU << 3`,
`third_party/linux/kernel/sched/ext/internal.h:133`) from `ops.flags`; nothing else changes.
Partial remains the default. The guard (`scheduler/userspace/src/vmguard.rs`) is called in
`loader::prepare`, before any flag computation, hence also for `start --dry-run`; it requires
**all** the conditions:

1. `AEGIS_ALLOW_SWITCH_ALL=vm` in the environment (explicit consent);
2. the `hypervisor` CPU flag in `/proc/cpuinfo` (never present on bare metal);
3. DMI `sys_vendor` = `QEMU`, or `systemd-detect-virt --vm --quiet` succeeds.

On the host (MSI, no `hypervisor` flag, `systemd-detect-virt` = `none`), the refusal is
tested: unit tests `vmguard::tests` (including the exact host configuration) and the integration
test `switch_all_is_refused_on_this_host` (without variable, with `=vm`, with `=1`).
After attach, the existing check now compares `/sys/kernel/sched_ext/switch_all`
(`scx_switching_all`, ext.c:5039-5044) with the requested mode, and the "violations" census
(non-SCHED_EXT threads on sched_ext) is applied only in partial mode, where it makes sense.
`vm/guest-run.sh` also refuses to run without the `hypervisor` flag.

### Scenarios (`vm/guest-run.sh`, POSIX sh)

In each VM, as root:

1. facts: `uname -r`, `/sys/kernel/sched_ext`, `CONFIG_SCHED_CLASS_EXT` (via `/proc/config.gz`
   or `/boot/config-*`), BTF, `aegis-sched check --json`; distroproof attaches an envprobe report;
2. for each configuration — `eevdf` (no BPF scheduler), `p04` (`--policy adaptive`),
   `p08v` (`--policy adaptive --no-class-slices --fast-select --victim-local`), the latter
   two in **partial** then in **switch-all**:
   - S1: `wakeup-probe --period 1ms --jitter 1ms` with 0, N, 2N CPU hogs (N = vCPUs);
   - S2: `synth-load interactive --threads 8` + N hogs;
   - hogs: `stress-ng --cpu` if `vm/guest-setup.sh` could install it, otherwise
     `synth-load cpu-burn` (tool recorded per target);
   - in partial mode, measurements and hogs are SCHED_EXT via `aegis-sched run --` (equivalent of
     `chrt -e 0`, missing from busybox and old util-linux); in switch-all, everything runs in
     SCHED_OTHER (everything is on sched_ext anyway);
3. each configuration ends with `aegis-sched stop` (escalation SIGINT then SIGKILL of the
   loader if needed) and the `state = disabled` check; otherwise the target stops.

Duration: 6 s per measurement (`--dur`). Variants: 4 vCPUs for all distributions,
2/8/16 vCPUs for arch and debian-sid; 2 GiB of memory. Passes: ≤ 4 vCPUs in groups of 4 VMs at a time,
8 vCPUs in pairs, 16 vCPUs alone (≤ 16 simultaneous vCPUs on the host's 24 threads).

### Limits

- **Times measured in VMs are noisier than on bare metal**: the vCPUs are themselves
  threads scheduled by the host (EEVDF), several VMs run in parallel and share the
  L3 caches, and timers go through virtualization. The latencies here serve to compare
  schedulers **within the same target**, not to replace the host campaigns.
- A single repetition per point (no dispersion interval): differences of less than a
  factor of ~2 cannot be interpreted.
- Hog throughput is comparable only between schedulers of the same target (the hog tool and
  the stress-ng version vary by distribution).

## Reproduce

```console
cd ~/dev/AEGIS        # or the worktree
DEVLOCK_AGENT=<name> scripts/devlock.sh build -- vm/build-portable.sh
DEVLOCK_AGENT=<name> scripts/devlock.sh build -- vm/run-matrix.sh            # the whole matrix
DEVLOCK_AGENT=<name> scripts/devlock.sh build -- vm/run-matrix.sh --only arch-c4 --dur 6
python3 vm/summarize.py vm/results/<UTC> > vm/results/<UTC>/summary.md
```

No sudo on the host, no BPF loaded on the host. Raw outputs: `vm/results/<UTC>/`
(distroproof reports `matrix-*.json`, logs `progress-*.log`, guest outputs
`collect/<target>/out/{facts.env,status.tsv,check.json,raw/}`), summary `summary.{md,json}`.

## Results

Main campaign: `vm/results/20261113T235107Z/` (15 targets, 6 s per measurement, 18 min,
base commit `85166ce` + changes from this branch). Preliminary run: `vm/results/20261113T234632Z/`
(arch-c4, 5 s). Hog tool control: `vm/results/20261114T002724Z/` (arch-c4 and
fedora-previous-c4 with `synth-load cpu-burn` forced). A single repetition per point.

### What the matrix establishes

1. **Loading**: Aegis (BPF object compiled on 7.2.11, CO-RE) loads, runs and detaches
   cleanly (`SCX_EXIT_UNREG`, state `disabled`) on **all kernels that have sched_ext**:
   Arch 7.2.11, Debian sid 7.2.15, Fedora 45 7.2.11, Fedora 44 6.19.10, Gentoo 6.18.62,
   NixOS 6.12.63 — in partial **and in switch-all**, with P04 and P08v, from 2 to 16 vCPUs.
   No ejection by the kernel (watchdog or BPF error), no BPF verification failure.
2. **Kernels without sched_ext** (Aegis cannot load; expected result, not a defect
   of Aegis): Debian 13 **6.12.116+deb13** (`CONFIG_SCHED_CLASS_EXT` not enabled by Debian even
   though the 6.12 kernel allows it), Alpine **6.18.35-virt** (not enabled in the `virt` flavor),
   Ubuntu 24.04 **6.8.0** (predates sched_ext: the option does not exist in its config, hence
   `unknown`; consistent negative control). Exact error recorded in the guest: `kernel has no
   /sys/kernel/sched_ext`, and `aegis-sched check` fails on `sched_ext.sysfs` and
   `btf.switch_partial` (`BTF enum type scx_ops_flags not found`).
3. **Switch-all ≈ partial**: on each target, latencies and throughputs in switch-all are of the same
   order as in partial (all the guest's tasks, distroproof agent included, go through
   Aegis without ejection for ~30 s per configuration).

### Observations (to be confirmed, one repetition)

- **S2 (interactive + N hogs) depends on CONFIG_HZ.** On kernels with HZ=1000 (Arch, Fedora 44/45),
  Aegis brings the wakeup p99 from ~1.0–2.2 ms (EEVDF) down to ~0.55–0.8 ms, from 2 to 16 vCPUs, as on
  the host. On Debian sid (**HZ=250**), Aegis gives ~2.6 ms, no better than EEVDF (1.5–2.6 ms) and worse
  at 2 and 4 vCPUs; on Gentoo (**HZ=300**) ~2.0 ms against 3.0 ms. Consistent with the "one tick" LAT
  wait bound (ADR 0010 r1, mechanism E): one tick is 4 ms at HZ=250.
- **NixOS 6.12.63 (HZ=1000): clear regression in S2** — p99 ~14–15 ms under Aegis (all 4
  configurations, all threads between 10.9 and 18.1 ms) against 2.2 ms under EEVDF, while S1
  is normal there. It is not the hog tool (NixOS uses `synth-load cpu-burn`, for lack of
  stress-ng): the control with `synth-load` forced on Arch and Fedora 44 gives 0.56–0.66 ms again.
  **Cause identified since (`docs/nixos-6.12.md`)**: a 6.12 kernel bug (truncation of
  `SCX_ENQ_PREEMPT` during a remote insertion, fixed upstream by 57ccf5ccdc56 in 7.0,
  6.19.9 and 6.18.19); workaround in Aegis (`remote_preempt_flag_lost()` + `SCX_KICK_PREEMPT`).
- **S1 (wakeup-probe)**: p99 from 6 to ~65 µs in the vast majority of cases, with no systematic difference between
  schedulers; idle latency (0 hogs) is often **higher** than under load (wakeup of a
  vCPU halted by the host). The isolated values of 85 to 181 µs (mostly debian-sid-c16) also appear
  under EEVDF: virtualization noise.
- **Hog throughput**: differences from a few % to ~15% in both directions, with no trend per
  scheduler; cannot be interpreted with one repetition in a VM.

Hog tool control (S2, p50 / p99 µs, `synth-load cpu-burn` forced):

| target | eevdf | p04-partial | p08v-partial | p04-switchall | p08v-switchall |
|---|---|---|---|---|---|
| arch-c4 | 10 / 1,753 | 5 / 617 | 4 / 582 | 4 / 660 | 4 / 655 |
| fedora-previous-c4 | 4 / 2,181 | 4 / 613 | 4 / 579 | 4 / 591 | 4 / 560 |

### Full tables (main campaign)
#### Targets

| target | kernel | vCPU | sched_ext | CONFIG_SCHED_CLASS_EXT | BTF | hogs | P04 partial | P08v partial | P04 switch-all | P08v switch-all | final state |
|---|---|---|---|---|---|---|---|---|---|---|---|
| alpine-c4 | 6.18.35-0-virt | 4 | no | n | yes | stress-ng | **no** | **no** | **no** | **no** | absent |
| arch-c2 | 7.2.11-arch1-1 | 2 | yes | y | yes | stress-ng | yes | yes | yes | yes | disabled |
| arch-c4 | 7.2.11-arch1-1 | 4 | yes | y | yes | stress-ng | yes | yes | yes | yes | disabled |
| arch-c8 | 7.2.11-arch1-1 | 8 | yes | y | yes | stress-ng | yes | yes | yes | yes | disabled |
| arch-c16 | 7.2.11-arch1-1 | 16 | yes | y | yes | stress-ng | yes | yes | yes | yes | disabled |
| debian-13-c4 | 6.12.116+deb13-amd64 | 4 | no | n | yes | stress-ng | **no** | **no** | **no** | **no** | absent |
| debian-sid-c2 | 7.2.15+deb14-amd64 | 2 | yes | y | yes | stress-ng | yes | yes | yes | yes | disabled |
| debian-sid-c4 | 7.2.15+deb14-amd64 | 4 | yes | y | yes | stress-ng | yes | yes | yes | yes | disabled |
| debian-sid-c8 | 7.2.15+deb14-amd64 | 8 | yes | y | yes | stress-ng | yes | yes | yes | yes | disabled |
| debian-sid-c16 | 7.2.15+deb14-amd64 | 16 | yes | y | yes | stress-ng | yes | yes | yes | yes | disabled |
| fedora-latest-c4 | 7.2.11-300.fc45.x86_64 | 4 | yes | y | yes | stress-ng | yes | yes | yes | yes | disabled |
| fedora-previous-c4 | 6.19.10-300.fc44.x86_64 | 4 | yes | y | yes | stress-ng | yes | yes | yes | yes | disabled |
| gentoo-c4 | 6.18.62 | 4 | yes | y | yes | synth | yes | yes | yes | yes | disabled |
| nixos-c4 | 6.12.63 | 4 | yes | y | yes | synth | yes | yes | yes | yes | disabled |
| ubuntu-24.04-c4 | 6.8.0-147-generic | 4 | no | unknown | yes | stress-ng | **no** | **no** | **no** | **no** | absent |

#### Failures and ejections (exact messages)

- **alpine-c4 / p04-partial**: `kernel has no /sys/kernel/sched_ext (CONFIG_SCHED_CLASS_EXT=n)`
- **alpine-c4 / p08v-partial**: `kernel has no /sys/kernel/sched_ext (CONFIG_SCHED_CLASS_EXT=n)`
- **alpine-c4 / p04-switchall**: `kernel has no /sys/kernel/sched_ext (CONFIG_SCHED_CLASS_EXT=n)`
- **alpine-c4 / p08v-switchall**: `kernel has no /sys/kernel/sched_ext (CONFIG_SCHED_CLASS_EXT=n)`
- **debian-13-c4 / p04-partial**: `kernel has no /sys/kernel/sched_ext (CONFIG_SCHED_CLASS_EXT=n)`
- **debian-13-c4 / p08v-partial**: `kernel has no /sys/kernel/sched_ext (CONFIG_SCHED_CLASS_EXT=n)`
- **debian-13-c4 / p04-switchall**: `kernel has no /sys/kernel/sched_ext (CONFIG_SCHED_CLASS_EXT=n)`
- **debian-13-c4 / p08v-switchall**: `kernel has no /sys/kernel/sched_ext (CONFIG_SCHED_CLASS_EXT=n)`
- **ubuntu-24.04-c4 / p04-partial**: `kernel has no /sys/kernel/sched_ext (CONFIG_SCHED_CLASS_EXT=unknown)`
- **ubuntu-24.04-c4 / p08v-partial**: `kernel has no /sys/kernel/sched_ext (CONFIG_SCHED_CLASS_EXT=unknown)`
- **ubuntu-24.04-c4 / p04-switchall**: `kernel has no /sys/kernel/sched_ext (CONFIG_SCHED_CLASS_EXT=unknown)`
- **ubuntu-24.04-c4 / p08v-switchall**: `kernel has no /sys/kernel/sched_ext (CONFIG_SCHED_CLASS_EXT=unknown)`

#### wakeup-probe latency (S1, period 1 ms, jitter 1 ms) — p99 in µs

0, N, 2N = number of CPU hogs (N = vCPUs). `-`: no measurement (scheduler not loaded).

| target | eevdf 0 / N / 2N | p04-partial 0 / N / 2N | p08v-partial 0 / N / 2N | p04-switchall 0 / N / 2N | p08v-switchall 0 / N / 2N |
|---|---|---|---|---|---|
| alpine-c4 | 22 / 8 / 9 | - / - / - | - / - / - | - / - / - | - / - / - |
| arch-c2 | 27 / 28 / 11 | 52 / 16 / 13 | 29 / 9 / 10 | 22 / 8 / 9 | 23 / 7 / 10 |
| arch-c4 | 26 / 10 / 12 | 43 / 11 / 11 | 29 / 8 / 11 | 26 / 12 / 11 | 24 / 9 / 58 |
| arch-c8 | 26 / 10 / 9 | 28 / 10 / 12 | 18 / 10 / 11 | 29 / 9 / 12 | 20 / 8 / 10 |
| arch-c16 | 33 / 10 / 37 | 31 / 8 / 9 | 28 / 8 / 8 | 31 / 67 / 12 | 28 / 9 / 11 |
| debian-13-c4 | 30 / 10 / 9 | - / - / - | - / - / - | - / - / - | - / - / - |
| debian-sid-c2 | 30 / 8 / 65 | 29 / 10 / 8 | 28 / 8 / 7 | 29 / 8 / 10 | 33 / 7 / 7 |
| debian-sid-c4 | 27 / 11 / 181 | 31 / 13 / 12 | 27 / 10 / 10 | 31 / 11 / 11 | 25 / 12 / 10 |
| debian-sid-c8 | 26 / 10 / 11 | 27 / 9 / 7 | 30 / 10 / 8 | 28 / 8 / 9 | 33 / 7 / 6 |
| debian-sid-c16 | 35 / 179 / 10 | 136 / 7 / 7 | 32 / 87 / 8 | 130 / 85 / 9 | 130 / 8 / 8 |
| fedora-latest-c4 | 64 / 27 / 14 | 26 / 9 / 13 | 31 / 12 / 11 | 23 / 11 / 11 | 23 / 10 / 10 |
| fedora-previous-c4 | 32 / 9 / 11 | 30 / 12 / 12 | 24 / 10 / 10 | 30 / 9 / 48 | 29 / 11 / 11 |
| gentoo-c4 | 25 / 6 / 11 | 64 / 23 / 14 | 27 / 13 / 12 | 34 / 13 / 13 | 30 / 7 / 9 |
| nixos-c4 | 28 / 8 / 10 | 20 / 9 / 10 | 33 / 11 / 10 | 33 / 8 / 10 | 33 / 8 / 7 |
| ubuntu-24.04-c4 | 23 / 36 / 27 | - / - / - | - / - / - | - / - / - | - / - / - |

#### wakeup-probe latency (S1) — p50 in µs

| target | eevdf 0 / N / 2N | p04-partial 0 / N / 2N | p08v-partial 0 / N / 2N | p04-switchall 0 / N / 2N | p08v-switchall 0 / N / 2N |
|---|---|---|---|---|---|
| alpine-c4 | 11 / 3 / 4 | - / - / - | - / - / - | - / - / - | - / - / - |
| arch-c2 | 12 / 4 / 3 | 23 / 7 / 6 | 10 / 4 / 4 | 10 / 4 / 4 | 11 / 4 / 4 |
| arch-c4 | 11 / 4 / 4 | 22 / 6 / 5 | 12 / 4 / 4 | 12 / 5 / 5 | 12 / 4 / 5 |
| arch-c8 | 8 / 4 / 4 | 9 / 6 / 6 | 9 / 5 / 5 | 8 / 4 / 5 | 9 / 4 / 4 |
| arch-c16 | 26 / 5 / 4 | 9 / 4 / 5 | 8 / 4 / 4 | 11 / 5 / 6 | 8 / 6 / 4 |
| debian-13-c4 | 15 / 3 / 4 | - / - / - | - / - / - | - / - / - | - / - / - |
| debian-sid-c2 | 11 / 4 / 4 | 9 / 5 / 4 | 11 / 4 / 4 | 12 / 4 / 5 | 26 / 4 / 4 |
| debian-sid-c4 | 11 / 4 / 4 | 12 / 4 / 6 | 10 / 5 / 4 | 12 / 4 / 4 | 10 / 5 / 4 |
| debian-sid-c8 | 9 / 4 / 5 | 8 / 5 / 4 | 13 / 5 / 5 | 9 / 4 / 5 | 25 / 4 / 4 |
| debian-sid-c16 | 25 / 5 / 5 | 127 / 4 / 4 | 25 / 4 / 5 | 26 / 5 / 4 | 26 / 4 / 5 |
| fedora-latest-c4 | 10 / 4 / 4 | 12 / 5 / 5 | 13 / 5 / 6 | 12 / 5 / 6 | 12 / 5 / 5 |
| fedora-previous-c4 | 13 / 3 / 4 | 14 / 5 / 5 | 13 / 5 / 5 | 12 / 5 / 5 | 12 / 4 / 5 |
| gentoo-c4 | 11 / 4 / 3 | 38 / 12 / 8 | 12 / 5 / 5 | 13 / 4 / 5 | 11 / 3 / 3 |
| nixos-c4 | 14 / 4 / 4 | 10 / 5 / 5 | 13 / 4 / 4 | 15 / 4 / 4 | 10 / 3 / 4 |
| ubuntu-24.04-c4 | 12 / 4 / 12 | - / - / - | - / - / - | - / - / - | - / - / - |

#### S2: 8 interactive threads + N hogs — wakeup latency p50 / p99 (µs, median of threads)

| target | eevdf | p04-partial | p08v-partial | p04-switchall | p08v-switchall |
|---|---|---|---|---|---|
| alpine-c4 | 5 / 2,168 | - | - | - | - |
| arch-c2 | 25 / 1,519 | 6 / 621 | 5 / 815 | 5 / 672 | 5 / 809 |
| arch-c4 | 14 / 1,809 | 7 / 646 | 6 / 620 | 6 / 594 | 5 / 643 |
| arch-c8 | 5 / 1,672 | 7 / 623 | 6 / 590 | 5 / 599 | 6 / 643 |
| arch-c16 | 5 / 999 | 6 / 570 | 5 / 567 | 7 / 578 | 5 / 580 |
| debian-13-c4 | 5 / 3,787 | - | - | - | - |
| debian-sid-c2 | 4 / 1,482 | 5 / 2,607 | 4 / 3,220 | 5 / 2,657 | 4 / 3,053 |
| debian-sid-c4 | 7 / 1,954 | 6 / 2,570 | 6 / 2,626 | 6 / 2,593 | 5 / 2,592 |
| debian-sid-c8 | 5 / 2,479 | 7 / 2,688 | 7 / 2,689 | 6 / 2,622 | 5 / 2,693 |
| debian-sid-c16 | 6 / 2,569 | 6 / 2,692 | 5 / 2,685 | 5 / 2,565 | 5 / 2,726 |
| fedora-latest-c4 | 5 / 1,842 | 6 / 611 | 6 / 598 | 5 / 632 | 5 / 581 |
| fedora-previous-c4 | 6 / 2,156 | 5 / 554 | 6 / 645 | 5 / 607 | 6 / 589 |
| gentoo-c4 | 5 / 3,040 | 7 / 2,027 | 4 / 2,049 | 5 / 1,993 | 4 / 1,981 |
| nixos-c4 | 5 / 2,249 | 5 / 15,435 | 4 / 13,975 | 5 / 14,655 | 4 / 14,595 |
| ubuntu-24.04-c4 | 8 / 2,864 | - | - | - | - |

#### Hog throughput (S1 with 2N hogs; S2 with N hogs)

Unit: bogo-ops/s (stress-ng) or work units/s (synth-load cpu-burn), according to the "hogs" column of the targets table: comparable between schedulers of the same target, not between targets.

| target | eevdf 2N / S2 | p04-partial 2N / S2 | p08v-partial 2N / S2 | p04-switchall 2N / S2 | p08v-switchall 2N / S2 |
|---|---|---|---|---|---|
| alpine-c4 | 6,750 / 5,828 | - / - | - / - | - / - | - / - |
| arch-c2 | 6,948 / 6,130 | 6,914 / 6,215 | 6,938 / 6,258 | 6,955 / 6,253 | 6,960 / 6,260 |
| arch-c4 | 13,839 / 12,972 | 13,842 / 12,953 | 13,502 / 12,718 | 12,175 / 11,706 | 12,938 / 12,228 |
| arch-c8 | 27,768 / 24,923 | 25,605 / 23,992 | 26,079 / 24,335 | 24,762 / 24,427 | 24,674 / 23,511 |
| arch-c16 | 49,437 / 45,987 | 49,504 / 48,806 | 49,406 / 48,963 | 49,426 / 48,966 | 49,493 / 48,922 |
| debian-13-c4 | 6,100 / 6,036 | - / - | - / - | - / - | - / - |
| debian-sid-c2 | 6,862 / 6,190 | 6,868 / 6,192 | 6,892 / 6,206 | 6,870 / 6,186 | 6,890 / 6,214 |
| debian-sid-c4 | 13,679 / 12,812 | 11,305 / 11,915 | 12,911 / 12,354 | 13,474 / 11,919 | 13,730 / 12,390 |
| debian-sid-c8 | 23,730 / 24,505 | 24,820 / 23,898 | 24,592 / 25,109 | 23,371 / 24,342 | 27,424 / 26,875 |
| debian-sid-c16 | 49,113 / 48,392 | 49,163 / 48,545 | 49,146 / 48,456 | 49,165 / 48,535 | 49,103 / 48,507 |
| fedora-latest-c4 | 13,803 / 13,190 | 13,609 / 13,112 | 13,289 / 12,779 | 11,720 / 12,821 | 13,865 / 12,586 |
| fedora-previous-c4 | 13,989 / 12,006 | 13,873 / 13,202 | 13,196 / 13,128 | 13,730 / 13,140 | 13,895 / 12,688 |
| gentoo-c4 | 1,783,020 / 1,678,446 | 1,736,924 / 1,662,117 | 1,785,653 / 1,699,096 | 1,783,052 / 1,700,009 | 1,791,321 / 1,701,679 |
| nixos-c4 | 1,742,472 / 1,699,480 | 1,710,253 / 1,677,242 | 1,775,482 / 1,699,599 | 1,771,517 / 1,690,069 | 1,782,570 / 1,703,974 |
| ubuntu-24.04-c4 | 6,592 / 6,344 | - / - | - / - | - / - | - / - |


## Battle-test bundle (2026-11-23)
`vm/make-bundle.sh` packs the static binaries (`vm/build-portable.sh`), `guest-setup.sh`,
`guest-run.sh` and `vm/bundle/battle.sh` into `vm/build/aegis-battle-<commit>.tar.gz`. It is meant
for machines outside this host: the Intel KVM VM at 42, UTM ARM, and later cloud bare metal.

How to run it on the target machine:

    tar xzf aegis-battle-<commit>.tar.gz && cd aegis-battle-<commit> && sudo sh ./battle.sh

What it runs, as root, in about 6 minutes at 4 CPUs:
- the facts, then EEVDF, Aegis (default) and Aegis p04;
- partial and switch-all in a VM, partial only on bare metal (no `hypervisor` flag);
- at the end, `aegis-battle-<host>-<UTC>.tar.gz` with `out/`.

`guest-run.sh` now tests the current default (`aegis`) and `p04` instead of `p04` and `p08v`.
On bare metal it runs partial mode only, where it used to refuse. Validated in a
`fedora-latest` VM, 4 vCPUs: all 4 configurations `ok`, state `disabled`.

### First external run: Intel i7-12700 KVM VM at 42 (2026-11-23)
`vm/results/42-intel-20261123T091531Z`, `092713Z`, `093123Z`: three passes of the bundle on Arch
7.2.14 with 10 vCPUs (`python3 vm/battle-summary.py vm/results/42-intel-*`).
- **Portability: pass.** All 4 Aegis configurations load, run and stop in each pass, in partial
  and switch-all. 0 ejections; the end state is `disabled`.
- **Interactive latency under N hogs (S2, p99).** Aegis gives 348 / 237 / 115 µs, against
  2,291 / 3,930 / 2,292 µs for EEVDF: 7–20× better in each pass. This is the one stable signal.
- **Probe tails and hog throughput cannot be read on this VM.**
  - EEVDF's idle p99 moves from 196 to 1,682 µs between passes, and its p99 at N hogs from 16 to
    2,393 µs.
  - Aegis's p99 at 2N goes 6,238 → 32 → 680 µs.
  - Hog throughput varies 15–18.7 k bogo/s under every configuration.
  - The host steals time from the vCPUs. Performance numbers wait for bare metal.

### ARM: Apple M1, Lima VM (vz), Fedora 45 aarch64 (2026-11-23)
**Build.** `vm/arm64/guest-build.sh` builds natively on arm64, from a checkout; it does not
cross-compile. Two fixes were needed:
- the vendored libbpf, libelf and zlib are built with gcc;
- `__u128`/`__s128` come from a forced-include typedef. The `linux/types.h` bundled with libbpf
  shadows the system one, and arm64's `asm/ptrace.h` / `asm/sigcontext.h` need the type.
  elfutils builds with `-Werror=shadow`, so a `-D` macro breaks it.

The BPF object is compiled against the guest's arm64 BTF.

**Run.** `vm/results/m1-lima-20261123T095927Z`, one pass, 4 vCPUs:
- all configurations `ok`, state `disabled`;
- partial mode only. On arm64 `/proc/cpuinfo` has no flags line, so no `hypervisor` flag, and the
  script took the VM for bare metal. Since then `guest-run.sh` and `vmguard.rs` also accept
  `systemd-detect-virt --vm` on aarch64.

| config | probe p99 at N / 2N hogs | S2 interactive p99 | hogs bogo/s |
|---|---|---|---|
| EEVDF | 1,069 / 1,366 µs | 2,433 µs | 1,311 |
| Aegis default | **78 / 62 µs** | **181 µs** | 1,408 |
| p04 | 48 / 35 µs | 669 µs | 1,396 |

One pass in a VM: indicative only. The direction matches the x86 host.

### Full x86 matrix on the current default (2026-11-23)
`vm/results/20261123T094510Z`: 15 targets. Reruns of the failing ones: the next three
`vm/results/` directories.

**First pass.** The default refused to load on three kernels that have sched_ext: Fedora 44
(6.19), Gentoo (6.18) and NixOS (6.12). p04 refused too. All three loaded on 2026-11-14. Three
regressions since then, now fixed:
1. **`SCX_ENQ_IMMED`** (kernel 7.2+). The strict enum check refused it, though the flag is only
   ORed in under `--enq-immed`. With the option off, a missing enumerator now resolves to 0
   (`loader.rs`).
2. **`SCX_OPS_ALLOW_QUEUED_WAKEUP`** (6.13+), implied by p10. It is an optimisation, so on 6.12
   the loader warns and runs without it.
3. **`--exact-nice`.** The 6.19 and 6.12 verifiers lost the `[0, 40)` bound of the weight-table
   index after clang reused the unchecked register: "R1 unbounded memory access". The table now
   has 64 entries, indexed with `& 63` behind an empty asm barrier that clang cannot fold.

**Result after the fixes.** Aegis default and p04 load, run and stop, in partial and switch-all,
from 2 to 16 vCPUs, on every kernel with sched_ext:
- Arch 7.3.4;
- Debian sid 7.3.5;
- Fedora 45 7.2.11 and Fedora 44 6.19.10;
- Gentoo 6.18.64;
- NixOS 6.12.63.

Kernels without sched_ext are recorded with the exact reason: Debian 13 6.12 and Alpine 6.18
(`CONFIG_SCHED_CLASS_EXT=n`), and Ubuntu 24.04 6.8 (older than sched_ext).

**Second M1 pass, with switch-all** (`vm/results/m1-lima-20261123T102632Z`): the arm64 VM detection
fix lets the run cover switch-all too. All configurations `ok`, state `disabled`.

| config | probe p99 at N / 2N | S2 interactive p99 | hogs bogo/s |
|---|---|---|---|
| EEVDF | 28 / 59 µs | 2,297 µs | 1,532 |
| Aegis partial | 33 / 29 µs | **30 µs** | 1,489 |
| Aegis switch-all | 24 / 29 µs | **37 µs** | 1,426 |
| p04 partial | 37 / 29 µs | 492 µs | 1,414 |

- S2 is 60–75× lower under Aegis. The probe tails are close in this pass; EEVDF was ~1 ms in the
  first one, so VM noise again.
- Hog throughput is 3–7% lower.
