# sched_ext notes — mechanisms used by Aegis

References checked in the **Linux v7.2.11** sources (`third_party/linux`):
`Documentation/scheduler/sched-ext.rst`, `kernel/sched/ext/{ext.c,internal.h,types.h}`,
`tools/sched_ext/scx_simple.bpf.c`. Anything not checked in these sources is marked *(to be checked)*.

## 1. What sched_ext is

Linux schedules tasks through a stack of **scheduling classes**, consulted in
decreasing priority: `stop` > `deadline` > `rt` > `fair` (EEVDF since 6.6) > **`ext`** > `idle`.

`sched_ext` (`CONFIG_SCHED_CLASS_EXT`, upstream since 6.12) adds the `ext` class, whose
behavior is **delegated to a BPF program** loaded at runtime. Important consequences:

- RT/deadline tasks are **never** handled by sched_ext → they keep priority
  (in line with the roadmap: real-time is not touched).
- The BPF program is checked by the **verifier** before loading (no unbounded loop,
  no invalid memory access): a policy bug cannot corrupt the kernel, but
  can **starve** tasks — hence the watchdog (§5).
- No reboot is needed: loading/unloading the scheduler is reversible.

## 2. How the BPF scheduler attaches: struct_ops

The scheduler is an instance of `struct sched_ext_ops` (`kernel/sched/ext/internal.h:288`)
filled with pointers to BPF functions (the **BPF struct_ops** mechanism). The userspace
*loader* (C or Rust, via libbpf) loads the BPF object and then creates a **link** (`bpf_link`) that
registers these ops with the kernel.

**As long as this link exists, the scheduler is active.** When the loader process exits
(normally, Ctrl-C, or `kill -9`), the link descriptor is closed → the kernel unregisters
the ops and puts all tasks back into the `fair` class. This is the basis of `scripts/recover.sh`.

Note on 7.2: there is also `struct sched_ext_ops_cid` (internal.h:888), a variant where CPUs
are designated by "cid"s with dedicated kfuncs, and support for **sub-schedulers**
(`sub_attach`/`sub_detach`). Aegis uses the classic `sched_ext_ops` form (the one of
`scx_simple`): better documented, and compatible with 6.12+ kernels through the `compat` macros.

## 3. Callbacks useful in Phase 01

| Callback | When | Role in `scx_simple` |
|---|---|---|
| `select_cpu(p, prev_cpu, wake_flags)` | task wakeup | picks a CPU; if a CPU is idle, direct insertion into its local queue |
| `enqueue(p, enq_flags)` | the task becomes runnable | inserts it into a shared queue (FIFO or ordered by vtime) |
| `dispatch(cpu, prev)` | a CPU has nothing left in its local queue | moves a task from the shared queue to the CPU's local queue |
| `running(p)` / `stopping(p, runnable)` | start / end of execution on a CPU | accounting of consumed time (vtime) |
| `enable(p)` | the task enters sched_ext | initializes its vtime |
| `init()` / `exit(ei)` | load / unload | creates the DSQ; records the exit reason |

Other callbacks relevant later: `runnable`/`quiescent` (sleep/wakeup transitions →
wakeup latency measurement, Phase 02), `tick` (preemption), `init_task`/`exit_task` (allocation
and **cleanup** of per-task state — a roadmap constraint), `set_cpumask` (affinity).

## 4. Dispatch queues (DSQ)

A **DSQ** is a queue of tasks. There are three kinds:

- `SCX_DSQ_LOCAL`: one local queue **per CPU**; the CPU only runs what is in it.
- `SCX_DSQ_GLOBAL`: a global queue provided by the kernel.
- Custom DSQs, created by `scx_bpf_create_dsq(id, node)`; FIFO or sorted by vtime.

Kfuncs used by `scx_simple` v7.2.11 (current names — the old `scx_bpf_dispatch*` were
renamed): `scx_bpf_select_cpu_dfl`, `scx_bpf_dsq_insert`, `scx_bpf_dsq_insert_vtime`,
`scx_bpf_dsq_move_to_local`, `scx_bpf_task_set_dsq_vtime`, `scx_bpf_create_dsq`.

The **time slice** (`SCX_SLICE_DFL` = 20 ms, `include/linux/sched/ext.h:30`) is passed at each insertion: this is the
"configurable time slice" parameter of Phase 01.

## 5. Built-in safety and recovery

1. **Loader exit** → clean disable (§2).
2. **Watchdog**: if a runnable task is not scheduled within the configured timeout
   (max `SCX_WATCHDOG_MAX_TIMEOUT = 30 * HZ` = 30 s, `types.h:20`), the kernel ejects the
   BPF scheduler and falls back to `fair`.
3. **BPF error** (`scx_bpf_error`, invalid ops) → automatic ejection, reason in
   `exit_info` and in the kernel logs.
4. **SysRq-S**: "Disable sched_ext and revert all tasks to CFS" (`ext.c:8487`).
   - From the keyboard, requires the `SYSRQ_ENABLE_RTNICE` bit (= 256) in `kernel.sysrq`.
     **On this host `kernel.sysrq=16` → disabled from the keyboard.**
   - Via `echo S > /proc/sysrq-trigger` as root: **works whatever the mask**.
   - `SysRq-D` triggers a debug dump (`sched_ext_dump`).

The roadmap reminds that none of these guarantees covers *all* kernel bugs: an
independent recovery path is kept (local console, second session).

## 6. Full vs partial switch

- **Without** `SCX_OPS_SWITCH_PARTIAL`: at load time, **all** `SCHED_NORMAL`/
  `SCHED_BATCH`/`SCHED_IDLE` tasks move under sched_ext (including sshd/tailscaled, the shell…).
- **With** `SCX_OPS_SWITCH_PARTIAL` (`internal.h:133`, `ext.c:7560`): only tasks whose
  policy is **`SCHED_EXT` (= 7)** are handled; the rest of the system stays in `fair`.

Putting a task in `SCHED_EXT` is **unprivileged** (`chrt -e 0 <cmd>`, util-linux ≥ 2.41);
checked on the host. With no BPF scheduler loaded, a `SCHED_EXT` task is run by `fair`.

Phase 00 finding: **the official `scx_simple` does not set `SCX_OPS_SWITCH_PARTIAL`** (it
switches the whole system). `scx_rustland` and `scx_lavd` v1.1.4 have a `--partial` option.

## 7. Compilation: BTF, CO-RE, vmlinux.h

- The kernel exports its types in **`/sys/kernel/btf/vmlinux`** (BTF, `CONFIG_DEBUG_INFO_BTF`).
- `bpftool btf dump file /sys/kernel/btf/vmlinux format c > vmlinux.h` generates a header with
  **all** structures of the running kernel → no need for the `linux-headers` package.
- **CO-RE** (Compile Once, Run Everywhere): clang records field accesses; libbpf
  relocates them at load time according to the real kernel's BTF.
- clang `-target bpf` compiles the `.bpf.c`; `bpftool gen skeleton` produces a `.skel.h` that the
  loader includes.

## 8. Available observability

- `/sys/kernel/sched_ext/state` (`disabled`/`enabling`/`enabled`/`disabling`), `root/ops`,
  `enable_seq`, `switch_all`, `nr_rejected`, and `/sys/kernel/sched_ext/<name>/events`.
- `/proc/<pid>/sched`: field `ext.enabled` / `policy`; `/proc/<pid>/stat` field 41 = policy.
- Tracepoint `sched_ext_dump`; `bpftrace`/`perf` on `sched:sched_wakeup`/`sched_switch`
  (require root here: `perf_event_paranoid=2`).

## 9. Permissions

`kernel.unprivileged_bpf_disabled=2`: no unprivileged BPF. According to `kernel/bpf/syscall.c`
(v7.2.11), creating the struct_ops map requires `CAP_BPF` (l.1507) and loading a
`BPF_PROG_TYPE_STRUCT_OPS` program requires `CAP_PERFMON` (l.2898, l.3062). In practice the loader will be launched
via `sudo` — only after explicit approval (Gate A). Running with fine-grained capabilities
(`setcap cap_bpf,cap_perfmon+ep`) is possible but modifies the system: not adopted for now.
