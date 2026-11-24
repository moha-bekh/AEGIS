# Aegis — a Linux scheduler that no longer makes interactive tasks wait

When a computer is computing at full load, the window you are using stutters. Aegis is an
experimental CPU scheduler for Linux, written in eBPF and loaded by
[`sched_ext`](https://docs.kernel.org/scheduler/sched-ext.html). It observes how each task
behaves, classifies it (interactive, CPU-bound, I/O) and serves first what must respond
quickly. The rest is not slowed down for all that.

- **Policy**: C/eBPF, in the kernel (`scheduler/bpf/aegis.bpf.c`).
- **Loader, tools and analysis**: Rust (`aegis-sched`, `aegis-analyze`, workloads and probes).
- **No kernel patch**: Aegis is loaded and unloaded at runtime. If it stalls or crashes, the kernel
  ejects it and falls back on its own to EEVDF, the default Linux scheduler.

> Research project, not a production-ready replacement. The fine-grained measurements come
> from a single machine (Ryzen 9 3900X, 24 threads, kernel 7.2.11); no real graphical session
> has been measured. Code and analyses were produced with the help of an AI assistant (Claude); all
> measurements were made on the machine, and the raw data are in the repository.

## Results

Default Aegis against EEVDF, same machine, 3 rounds, medians, measured on 2026-11-19 after the
BIOS overclocking was set back to Auto (`benchmarks/results/20261119T021959Z-phase06`,
`20261119T023528Z-phase09`, energy `20261119T031544Z-phase32-energy`, idle power after ADR 0027 `20261119T063132Z-phase32-energy`, small-server energy after ADR 0029 `20261119T111218Z-phase32-energy`, game frames after ADR 0030 `20261119T174722Z-gaming01`; see
[`docs/remeasure-2026-11-19.md`](docs/remeasure-2026-11-19.md)).

| situation | metric | EEVDF | Aegis | difference |
|---|---|---:|---:|---:|
| compiling the kernel while using the machine | interactive latency p99 | 3,932 µs | 40.6 µs | ÷97 |
| … and the compilation itself | duration | 29.8 s | 28.2 s | −5.4% |
| 8 interactive threads + 24 CPU-bound tasks | interactive latency p99 | 1,388 µs | 9.8 µs | ÷142 |
| saturated machine (48 CPU-bound tasks, 24 CPUs) | worst wakeup latency, p99.9 | 2,592 µs | 12.4 µs | ÷209 |
| loaded desktop (compilation + encoding) | interactive latency p99 | 4,036 µs | 40.8 µs | ÷99 |
| SQLite database during CPU-bound work | transactions/s | 583 | 810 | +39% |
| message passing (hackbench) | duration | 19.6 s | 18.5 s | −5.6% |
| pure computation (Blender, x264, xz) | duration | 10.9 / 20.0 / 22.4 s | 10.9 / 20.3 / 22.3 s | tie |
| saturated request/response server | requests/s | 162,795 | 154,035 | −5.4% |
| saturated service chain | requests/s | 83,325 | 79,136 | −5.0% |
| small server almost idle | energy per request | 1,212 µJ | 1,206 µJ | tie (+8.9% before ADR 0029) |
| idle machine, Aegis loaded | package power | 18.7 W | 18.1 W | tie (+2.8 W before ADR 0027) |
| game frame pipeline + 48 CPU-bound tasks (synthetic) | stutters / frame time p99 | 23.9% / 17.1 ms | 0.32% / 8.4 ms | ÷75 / ÷2 (ADR 0030) |

Against other schedulers, Aegis ranks first out of 9 in the overall ranking (12 metrics,
switch-all mode) ahead of EEVDF and 7 published sched_ext schedulers: `flash`, `bpfland`, `cosmos`, `lavd`, `p2dq`,
`rusty` and `rustland`. Its score is 2.20 (EEVDF = 1, flash 1.06; remeasured on 2026-11-19, see
[`docs/remeasure-2026-11-19.md`](docs/remeasure-2026-11-19.md); first ranking: [`docs/phase-20.md`](docs/phase-20.md)). Against textbook
policies (FIFO, round-robin, MLFQ, lottery, stride, O(1), CFS, BFS, SJF), the O(1) model did
better on interactive latency p99 (20.8 µs) until ADR 0026 (9.1 µs); see
[`docs/phase-35.md`](docs/phase-35.md) and [`docs/phase-37.md`](docs/phase-37.md).

**What Aegis does not do better**:
- **Saturated client/server throughput**: about 5% below EEVDF (2 to 4% before the BIOS change).
  Most of it is the cost of the sched_ext mechanism: on this machine a sched_ext scheduler
  that makes no decision of its own (`scx_nullsel`) already loses 3.0% (client/server) and 3.9%
  (service chain), up to 6.9% in some rounds; Aegis' own code adds 1 to 2 points on both
  ([`docs/phase-42-kernel.md`](docs/phase-42-kernel.md) §4b–4c; the same policy written
  directly in the kernel is on par: [`docs/phase-28-kernel.md`](docs/phase-28-kernel.md)).
- **Median**: +0.5 to 3 µs when all is well, the cost of going through eBPF.

Presentation page with charts: [`docs/site/reference-page.html`](docs/site/reference-page.html).
Detailed synthesis: [`docs/synthesis.md`](docs/synthesis.md).

## How it works

```text
     task wakeup
            │
   ┌────────▼─────────┐  idle CPU?    ┌──────────────────────────────┐
   │ select_cpu       ├──────yes─────▶│ CPU's local DSQ, immediately │
   └────────┬─────────┘               └──────────────────────────────┘
            │ no (machine busy)
   ┌────────▼──────────┐ latency class  ┌────────────────────────────────────────────┐
   │ enqueue           ├───────────────▶│ preempts a CPU running CPU-bound work;     │
   │ (class known      │                │ the preempted task keeps its CPU and cache │
   │  to the           │                └────────────────────────────────────────────┘
   │  classifier)      │ otherwise      ┌────────────────────────────────────────────┐
   │                   ├───────────────▶│ LAT queue (≤ 250 µs, BPF timer) or         │
   └───────────────────┘                │ BATCH queue per L3 cache (fair vtime)      │
                                        └────────────────────────────────────────────┘
```

1. **Observe**: for each task, eBPF counters measure the length of CPU bursts, the
   wakeup frequency and the I/O wait. The cost is not measurable.
2. **Classify**: integer rules, without machine learning (ADR 0009), sort each
   task. They give 93 to 99% correct classes against the ground truth.
3. **Act**: an interactive task that wakes up goes ahead of CPU-bound work and can preempt it.
   Its wait is bounded by a 250 µs timer. CPU-bound work keeps long slices and its
   cache.

Details, path by path, with the default options and their decisions:
[`docs/architecture.md`](docs/architecture.md).

## Try it

**Prerequisites**:
- a kernel ≥ 6.12 built with `CONFIG_SCHED_CLASS_EXT=y` and BTF (`/sys/kernel/btf/vmlinux`);
- `clang`, `bpftool` and `libbpf`;
- Rust (version pinned in `rust-toolchain.toml`).

Loaded without error in a virtual machine on Arch 7.2.11, Debian sid 7.2.15, Fedora 45 (7.2.11), Fedora 44 (6.19), Gentoo 6.18 and NixOS 6.12; see [`docs/vm-matrix.md`](docs/vm-matrix.md).

```sh
make preflight        # host qualification, read-only (PASS/WARN/FAIL)
make third-party      # pinned sources: kernel v7.2.11 (tools/sched_ext), scx v1.1.4
make build            # Rust workspace and BPF objects
make test             # static checks, unit tests, smoke tests (no root)
target/release/aegis-sched check     # opens and configures the BPF without loading anything
```

Load Aegis (root). By default, the mode is **partial**: only tasks switched to
`SCHED_EXT` are affected; everything else stays under EEVDF.

```sh
sudo target/release/aegis-sched start --duration 600 &   # always time-bounded
target/release/aegis-sched run -- make -j24              # this command and its children run under Aegis
target/release/aegis-sched status                        # state, census, live counters
sudo target/release/aegis-sched stop                     # detaches and waits for the "disabled" state
```

`aegis-sched start --help` lists all options. Each experimental option is documented
by the phase that introduced it. Settings that can be changed at runtime go through `aegis-sched tune`.

**If something goes wrong**: `sudo scripts/recover.sh --apply` hands control back to EEVDF, and
`cat /sys/kernel/sched_ext/state` must print `disabled`. Switch-all mode (`--switch-all`,
the whole machine) is accepted only in a virtual machine, or on a physical machine with an
operator present and SysRq-S active (`--attended-host`). The full procedure is in
[`docs/environment.md`](docs/environment.md#recovery-procedure).

## Measure

| tool | role |
|---|---|
| `wakeup-probe` | unprivileged periodic probe: wakeup delay p50 to p99.9 (ADR 0004) |
| `synth-load` | labeled workloads: `cpu-burn`, `interactive`, `pingpong`, bursts, I/O, cache |
| `benchmarks/scripts/phase06.sh` | synthetic campaign S1 to S6, scheduler order rotated each round |
| `benchmarks/scripts/phase09.sh` | real applications R1 to R9: compilation, x264, xz, Blender, hackbench, SQLite, desktop, client/server |
| `scripts/gate-a.sh` | safety check before any promotion (0, 12 and 48 CPU-bound tasks) |
| `vm/` | matrix of distributions and topologies in disposable virtual machines |
| `scx-textbook` | the 9 textbook policies, on sched_ext (Phase 35) |

Each campaign writes to `benchmarks/results/<UTC>-<name>/` its raw data, the versions
used and a generated `report.md`. The steps to reproduce the headline results are
in [`docs/reproduce.md`](docs/reproduce.md).

## Layout

```text
scheduler/bpf/          eBPF policy: aegis.bpf.c, classifier taskwin.bpf.h, textbook.bpf.c
scheduler/userspace/    aegis-sched crate: loader, CLI, counters, auto-tuning; scx-textbook binary
analysis/               aegis-analyze: signatures, cross-validation, offline classifier and predictor
workloads/              workloads and probes (wakeup-probe, synth-load, scale-load, procstat-sampler)
benchmarks/             campaign scripts, configurations, raw results and reports
vm/                     virtual machine test bench (distributions, topologies, patched kernel)
scripts/                preflight, recover, gate-a, devlock, source fetching
tests/                  test entry point (tests/run.sh, make test)
docs/                   documentation, decisions (ADR), phase reports, presentation page
third_party/            pinned upstream sources (not versioned)
```

## Documentation

Start with [`docs/README.md`](docs/README.md): it is the documentation index, with
reading paths depending on what you are looking for, the list of decisions and a one-line summary per
phase.

## License

[MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option, for original code,
documentation and assets. Exceptions ([`LICENSE`](LICENSE)): the scheduling policy
`scheduler/bpf/aegis.bpf.c` derives from `scx_simple`, the GPL-2.0 example of the Linux kernel,
and is GPL-2.0-only ([text](LICENSES/GPL-2.0-only.txt)), as are the kernel patches under `vm/`;
the other eBPF and C sources are MIT or GPL-2.0. The programs loaded into the kernel declare a
GPL-compatible license, which the sched_ext functions require. Third-party material keeps its
own terms.
