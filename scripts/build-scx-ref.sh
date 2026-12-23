#!/usr/bin/env bash
# Build the mechanism-only sched_ext controls scx_null and scx_nullsel (docs/phase-42-kernel.md)
# for the running host kernel. Sources: tools/sched_ext of the kernel branch scx-rpc-cost
# (vm/kfair/scx-rpc-cost.patch, applied to v7.2.11), worktree $KSRC. The tools need no kernel
# patch: they use the host BTF. Output: target/scx-ref-build/build/bin/.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
KSRC=${KSRC:-$ROOT/../AEGIS-kernel-scx}
[[ -f "$KSRC/tools/sched_ext/scx_nullsel.bpf.c" ]] || { echo "no scx_nullsel in $KSRC; recreate the worktree: git -C third_party/linux worktree add $KSRC scx-rpc-cost" >&2; exit 1; }
O="$ROOT/target/scx-ref-build"; mkdir -p "$O"
make -C "$KSRC/tools/sched_ext" O="$O" VMLINUX_BTF=/sys/kernel/btf/vmlinux scx_null scx_nullsel -j"$(nproc)"
ls -l "$O/build/bin/scx_null" "$O/build/bin/scx_nullsel"
