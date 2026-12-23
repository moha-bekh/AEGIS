#!/usr/bin/env bash
# Fetch and build pinned upstream sources into third_party/ (git-ignored).
# Unprivileged: no sudo, nothing installed system-wide, nothing loaded.
#
#   linux : sparse checkout (tools/, include/, kernel/sched, kernel/bpf, ...)
#           -> builds tools/sched_ext samples + a local bpftool/libbpf
#   scx   : builds scx_rustland and scx_lavd (reference schedulers, --partial capable)
#
# Usage: scripts/fetch-third-party.sh [--no-build]
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TP="$ROOT/third_party"; mkdir -p "$TP"
BUILD=1; [[ "${1:-}" == --no-build ]] && BUILD=0

pin() { awk -v n="$1" '$1==n{print $'"$2"'}' "$ROOT/scripts/third-party.lock"; }

fetch() { # name dir [sparse paths...]
  local name="$1" dir="$TP/$2"; shift 2
  local url tag commit; url=$(pin "$name" 2) tag=$(pin "$name" 3) commit=$(pin "$name" 4)
  if [[ ! -d "$dir/.git" ]]; then
    echo "== cloning $name $tag"
    if [[ $# -gt 0 ]]; then
      git clone -q --depth 1 --branch "$tag" --filter=blob:none --sparse "$url" "$dir"
      git -C "$dir" sparse-checkout set "$@"
    else
      git clone -q --depth 1 --branch "$tag" "$url" "$dir"
    fi
  fi
  local head; head=$(git -C "$dir" rev-parse HEAD)
  if [[ "$head" != "$commit" ]]; then
    echo "ERROR: $name HEAD $head != pinned $commit" >&2; exit 1
  fi
  echo "== $name @ $tag ($commit) OK"
}

fetch linux linux tools include scripts arch/x86/include arch/x86/tools kernel/sched kernel/bpf Documentation/scheduler
fetch scx scx

if [[ $BUILD -eq 1 ]]; then
  echo "== building kernel tools/sched_ext samples (vmlinux.h from /sys/kernel/btf/vmlinux)"
  make -C "$TP/linux/tools/sched_ext" -j"$(nproc)" >"$TP/linux-sched_ext-build.log" 2>&1 \
    || { tail -30 "$TP/linux-sched_ext-build.log"; exit 1; }
  ls "$TP/linux/tools/sched_ext/build/bin"
  echo "== building scx_rustland, scx_lavd"
  (cd "$TP/scx" && cargo build --release --locked -p scx_rustland -p scx_lavd) >"$TP/scx-build.log" 2>&1 \
    || { tail -30 "$TP/scx-build.log"; exit 1; }
  "$TP/scx/target/release/scx_rustland" --version; "$TP/scx/target/release/scx_lavd" --version
fi
