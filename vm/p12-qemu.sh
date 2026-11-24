#!/usr/bin/env bash
# QEMU wrapper for the Phase 12 VM matrix (DISTROPROOF_QEMU=vm/p12-qemu.sh): rewrites distroproof's
# "-smp N" into several sockets so that the guest sees several L3 caches (QEMU x86 shares L3 per
# die, one die per socket). P12_LLCS = number of sockets; "auto" (default): 2 up to 8 vCPUs,
# N/4 above. P12_LLCS=1 keeps distroproof's command line unchanged.
set -euo pipefail
want="${P12_LLCS:-auto}"
args=(); prev=""
for x in "$@"; do
  if [[ "$prev" == -smp && "$x" =~ ^[0-9]+$ ]]; then
    n=$x; s=$want
    [[ "$s" == auto ]] && { if ((n <= 8)); then s=2; else s=$((n / 4)); fi; }
    if ((s > 1 && n % s == 0)); then x="$n,sockets=$s,cores=$((n / s)),threads=1"; fi
  fi
  args+=("$x"); prev=$x
done
exec "${P12_QEMU_REAL:-qemu-system-x86_64}" "${args[@]}"
