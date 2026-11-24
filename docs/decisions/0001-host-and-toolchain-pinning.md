# ADR 0001 — Target host and version pinning

- Status: accepted (Phase 00, 2026-11-13)

## Context
The sched_ext API changes fast (kfunc renames, `sched_ext_ops_cid` variant, sub-schedulers in
7.x). The roadmap requires inspecting the headers/examples *of the target kernel* rather than assuming.

## Decision
- Host: `test-host`, Ryzen 9 3900X, bare metal, Arch Linux, kernel **7.2.11-arch1-1** (package
  `linux 7.2.11.arch1-1`). No kernel update during a measurement campaign; since Arch is
  rolling, any `pacman -Syu` touching `linux` must be recorded in `docs/experiments.md`.
- Reference sources pinned in `scripts/third-party.lock`, fetched into `third_party/`
  (ignored by git) by `scripts/fetch-third-party.sh`, which checks the exact commit:
  - `linux` stable **v7.2.11** (`a2de78ee…`) — same version as the running kernel;
  - `scx` **v1.1.4** (`e7b3a219…`).
- Rust toolchain pinned by `rust-toolchain.toml` (1.99.1).
- `bpftool` and `libbpf` used for the kernel examples: the ones built from the
  v7.2.11 tree (no system package required).

## Consequences
- Reproducible without `sudo` or system installation.
- If the kernel is updated, the lock must be updated and the setup re-qualified (preflight reports it:
  check `src.kernel`).
