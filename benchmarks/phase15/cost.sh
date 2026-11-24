#!/usr/bin/env bash
# Phase 15: static BPF instruction counts of the learned tree vs tw_classify (nothing is loaded).
#   DEVLOCK_AGENT=x scripts/devlock.sh build -- benchmarks/phase15/cost.sh OUTDIR
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
OUT="${1:?outdir}"; mkdir -p "$OUT"
VML="$(ls -t "$ROOT"/target/release/build/aegis-sched-*/out/include/vmlinux.h 2>/dev/null | head -1 || true)"
[[ -n "$VML" ]] || VML="$(ls -t ~/dev/AEGIS/target/release/build/aegis-sched-*/out/include/vmlinux.h | head -1)"
LBH="$(ls -td "$ROOT"/target/release/build/libbpf-sys-*/out/include 2>/dev/null | head -1 || true)"
[[ -n "$LBH" ]] || LBH="$(ls -td ~/dev/AEGIS/target/release/build/libbpf-sys-*/out/include | head -1)"
B="$ROOT/scheduler/bpf"
SYS=(); while read -r l; do SYS+=("-idirafter$l"); done < <(clang -v -E - </dev/null 2>&1 | sed -n '/<...> search starts here:/,/End of search list./p' | grep '^ ' | sed 's/^ *//')
clang -g -O2 -target bpf -mcpu=v3 -mlittle-endian -Wall -Werror -Wno-compare-distinct-pointer-types \
  -Wno-microsoft-anon-tag -fms-extensions -I"$B/include" -I"$B/include/bpf-compat" -I"$B" \
  -I"$(dirname "$VML")" -I"$LBH" "${SYS[@]}" -c "$ROOT/analysis/tools/lt_cost.bpf.c" -o "$OUT/lt_cost.bpf.o"
llvm-objdump -d --no-show-raw-insn "$OUT/lt_cost.bpf.o" >"$OUT/lt_cost.objdump.txt"
{ echo "clang: $(clang --version | head -1)"; echo "vmlinux.h: $VML"; echo "libbpf headers: $LBH"
  echo "header: $(sed -n 3p "$B/learned_tree.h")"
  awk '/^[0-9a-f]+ <[a-z_]+>:/{f=$2; next} /^ *[0-9]+:/{n[f]++} END{for (k in n) print "insns", k, n[k]}' "$OUT/lt_cost.objdump.txt" | sort
} | tee "$OUT/cost.txt"
