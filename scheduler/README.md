# scheduler/ — Aegis sched_ext scheduler

- `bpf/aegis.bpf.c` — the BPF policy (derived from Linux v7.2.11 `scx_simple`, partial mode only).
- `bpf/intf.h` — counters and slice bounds shared with userspace (single source of truth).
- `bpf/include/` — sched_ext headers vendored verbatim from v7.2.11 (see `PROVENANCE.md`).
- `userspace/` — `aegis-sched` crate: build script, loader, CLI.

Build: `cargo build --release -p aegis-sched` (needs clang, llvm-readelf, bpftool — local build from
`scripts/fetch-third-party.sh` is found automatically — and `/sys/kernel/btf/vmlinux`).

```sh
target/release/aegis-sched check                 # unprivileged; nothing loaded
target/release/aegis-sched start --dry-run       # unprivileged; prints what would be loaded
sudo target/release/aegis-sched start --duration 30 --slice-us 5000   # requires Gate A approval
target/release/aegis-sched run -- ./target/release/wakeup-probe --duration 10s
target/release/aegis-sched status
sudo target/release/aegis-sched stop
```

Design, mechanisms and test status: `docs/phase-01.md`. Decisions: ADR 0002, 0003, 0005, 0006.
