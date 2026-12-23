#!/usr/bin/env bash
# Aegis — run a campaign as if on a smaller machine (2026-11-24, scaling matrix for STREAM-00 and
# the headline measures). No sudo, no system setting changed:
#
#   benchmarks/scripts/confine.sh CORES MEM -- CMD [ARGS...]
#   benchmarks/scripts/confine.sh 6 8G -- benchmarks/scripts/stream00.sh --reps 3 --scheds eevdf,aegis
#
# CORES physical cores (with their SMT siblings), taken whole and in order from CPU 0, so 6 cores =
# CPUs 0-5 + 12-17 on the 3900X (two 3-core L3 domains). The command and everything it starts get
# this CPU affinity (taskset), so `nproc`, and therefore the scripts' N, follow it; the schedulers
# honour affinity. MEM caps the memory of the command's cgroup (systemd user scope, MemoryMax, swap
# off), e.g. 8G or 32G; "none" leaves it uncapped.
# What it emulates: the core count and the memory size, not a specific chip (cache sizes and clocks
# stay the 3900X's). A record of the confinement is written to $CONFINE_LOG if set.
set -euo pipefail
(( $# >= 3 )) || { echo "usage: confine.sh CORES MEM -- CMD..." >&2; exit 2; }
CORES=$1 MEM=$2; shift 2; [[ "${1:-}" == -- ]] && shift
NCPU=$(nproc --all)
list=(); got=0; seen=" "
for ((c = 0; c < NCPU && got < CORES; c++)); do
  sib=$(cat "/sys/devices/system/cpu/cpu$c/topology/thread_siblings_list")
  [[ "$seen" == *" $sib "* ]] && continue
  seen+="$sib "; list+=("$sib"); got=$((got + 1))
done
(( got == CORES )) || { echo "confine.sh: only $got cores available" >&2; exit 2; }
CPUS=$(IFS=,; echo "${list[*]}")
PROPS=(); [[ "$MEM" != none ]] && PROPS=(-p "MemoryMax=$MEM" -p MemorySwapMax=0)
[[ -n "${CONFINE_LOG:-}" ]] && printf '%s cores=%s cpus=%s mem=%s cmd=%s\n' "$(date -u +%FT%TZ)" "$CORES" "$CPUS" "$MEM" "$*" >>"$CONFINE_LOG"
exec systemd-run --user --scope --quiet "${PROPS[@]}" taskset -c "$CPUS" "$@"
