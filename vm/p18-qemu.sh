#!/usr/bin/env bash
# QEMU wrapper for the Phase 18 VM runs (DISTROPROOF_QEMU=vm/p18-qemu.sh). Like vm/p12-qemu.sh,
# but the number of LLCs comes from the target name: "<distro>-c<N>-l<S>" (distroproof passes
# "-name distroproof-<target>") rewrites "-smp N" into S sockets (QEMU x86 shares L3 per socket).
# Without "-l<S>" the command line is unchanged (one LLC).
set -euo pipefail
llcs=1; prev=""
for x in "$@"; do
  if [[ "$prev" == -name && "$x" =~ -l([0-9]+)$ ]]; then llcs=${BASH_REMATCH[1]}; fi
  prev=$x
done
args=(); prev=""
for x in "$@"; do
  if [[ "$prev" == -smp && "$x" =~ ^[0-9]+$ ]] && ((llcs > 1 && x % llcs == 0)); then
    x="$x,sockets=$llcs,cores=$((x / llcs)),threads=1"
  fi
  args+=("$x"); prev=$x
done
exec "${P18_QEMU_REAL:-qemu-system-x86_64}" "${args[@]}"
