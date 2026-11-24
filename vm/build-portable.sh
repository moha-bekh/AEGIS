#!/usr/bin/env bash
# Portable (fully static) binaries for the distroproof VM matrix (docs/vm-matrix.md).
#
#   DEVLOCK_AGENT=<name> scripts/devlock.sh build -- vm/build-portable.sh
#
# Output: vm/build/bin/{aegis-sched,wakeup-probe,synth-load,scale-load} — static, no shared library, so
# they run on every guest (older glibc, musl on Alpine, NixOS without FHS paths).
#
# Why static glibc and not musl: libbpf-sys' vendored libelf is elfutils, whose configure
# requires argp_parse, fts_close and _obstack_free (elfutils/configure.ac:639-662); musl has
# none of them, so a musl build with vendored libelf fails. glibc has all three, and a
# static glibc binary needs no glibc at run time (aegis-sched and the workloads use no NSS
# or dlopen). libbpf, libelf and zlib come from libbpf-sys' vendored sources
# (feature libbpf-rs/vendored), compiled for this build only.
#
# The host build (target/release, dynamic, default features) is untouched: separate
# CARGO_TARGET_DIR, explicit --target (so RUSTFLAGS do not reach build scripts).
# The BPF object is still compiled against the build host's kernel BTF (vmlinux.h, CO-RE).
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"; cd "$ROOT"
export CARGO_TARGET_DIR="$ROOT/vm/build/target"
export RUSTFLAGS="-C target-feature=+crt-static"
T=x86_64-unknown-linux-gnu
if [[ -z "${AEGIS_BPFTOOL:-}" ]] && ! command -v bpftool >/dev/null; then
  for d in "$ROOT" "$(git rev-parse --path-format=absolute --git-common-dir)/.."; do
    b="$d/third_party/linux/tools/sched_ext/build/sbin/bpftool"
    [[ -x "$b" ]] && { export AEGIS_BPFTOOL="$b"; break; }
  done
fi
cargo build --release --target "$T" -p aegis-sched --features libbpf-rs/vendored
cargo build --release --target "$T" -p aegis-workloads --bin wakeup-probe --bin synth-load --bin scale-load
mkdir -p vm/build/bin
for b in aegis-sched scx-textbook wakeup-probe synth-load scale-load; do
  install -m 0755 "$CARGO_TARGET_DIR/$T/release/$b" vm/build/bin/
  strip --strip-debug "vm/build/bin/$b"   # smaller VM payload; symbols stay in vm/build/target
  if file "vm/build/bin/$b" | grep -q 'dynamically linked'; then
    echo "$b is dynamically linked: static build failed" >&2; exit 1
  fi
done
file vm/build/bin/*
