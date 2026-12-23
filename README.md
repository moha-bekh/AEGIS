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

> Research project, not a production-ready replacement. Most fine-grained measurements come
> from one machine (Ryzen 9 3900X, 24 threads, Linux 7.3.5); four more physical machines
> (AMD EPYC 8124P, Intel i7-13700 and i7-12700, Steam Deck) repeat the headline measures. No user
> study was done. Code and analyses were produced with the help of AI coding agents; every
> measurement was made on real hardware or in the virtual machines described in the paper.

**Paper**: *AEGIS: An Empirical Study of Adaptive, Workload-Aware CPU Scheduling on Linux*
(Mohamed Bekheira, 42 Paris, ORCID [0009-0002-4006-0270](https://orcid.org/0009-0002-4006-0270)): [PDF](docs/paper/paper-v1.pdf) · [HTML](docs/paper/paper-v1.html)
· French: [PDF](docs/paper/paper-v1-fr.pdf) · HAL: <https://hal.science/hal-05921149> (under moderation);
code at tag `paper-v1`, with `paper-v1-rc1` for the runs that predate it.
**Raw measurements**: Zenodo, <https://doi.org/10.5281/zenodo.25564604> (the
`benchmarks/results/` and `vm/results/` folders cited by the paper are in that archive, not in
this repository).
**Site**: <https://aegis.devutils-org.com> · **Summary**: <https://devutils-org.com/tools/aegis/>

## Results

Aegis against EEVDF on the main machine, final code, partial mode, 3 rounds, medians,
measured on 2026-12-23 (`20261223T091824Z-phase06`, `20261223T093201Z-phase09`; the
whole-machine run, `20261223T100036Z-phase06` and `20261223T101413Z-phase09`, gives the same picture).

| situation | metric | EEVDF | Aegis | difference |
|---|---|---:|---:|---:|
| compiling the kernel while using the machine | interactive latency p99 | 4,091 µs | 41.6 µs | ÷98 |
| … and the compilation itself | duration | 30.0 s | 29.1 s | −3% |
| 8 interactive threads + 24 CPU-bound tasks | interactive latency p99 | 1,242 µs | 9.4 µs | ÷132 |
| saturated machine (48 CPU-bound tasks, 24 CPUs) | worst wakeup latency, p99.9 | 2,011 µs | 15.0 µs | ÷134 |
| loaded desktop (compilation + encoding) | interactive latency p99 | 4,429 µs | 39.2 µs | ÷113 |
| … and the encoding | duration | 15.8 s | 9.8 s | ÷1.6 |
| SQLite database during CPU-bound work | transactions/s | 497 | 802 | +61% |
| message passing (hackbench) | probe p99.9 | 10,030 µs | 25.8 µs | ÷389 |
| pure computation (Blender, x264, xz) | duration | 10.6 / 19.9 / 21.9 s | 10.6 / 19.7 / 22.2 s | tie |
| saturated request/response server | requests/s | 158,518 | 154,502 | −2.5% |
| saturated service chain | requests/s | 82,612 | 79,449 | −3.8% |

In the whole-machine ranking (12 measures, ratio to EEVDF, geometric mean) Aegis scores 2.23,
ahead of EEVDF (1.00) and 7 published sched_ext schedulers (flash 1.05, bpfland 0.95; lavd, p2dq,
rusty, cosmos and rustland below 1). Servers, LLM inference, games and the other machines are
in the paper (§5).

**What Aegis does not do better**:
- **Saturated client/server throughput**: 2.5 to 4% below EEVDF. Most of it is the cost of the
  sched_ext mechanism: `scx_null` and `scx_nullsel`, which make no decision of their own, already
  lose 3 to 4%; the same policy built into the kernel loses 0.6 to 1.4% (virtual machine; paper §6).
- **Saturated ping-pong**: 86 to 93% fewer round trips than EEVDF when 4N threads only wake each other.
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
   task. They agree with the ground truth on 95% of classes (paper §3.2).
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

Loaded without error on every tested distribution kernel that has sched_ext (6.12 to 7.3, x86-64 and arm64); see [`docs/vm-matrix.md`](docs/vm-matrix.md).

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
used and a generated `report.md`; the paper's campaigns are in the Zenodo archive. The steps to reproduce the headline results are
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
