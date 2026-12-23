#!/usr/bin/env bash
# Aegis — Phase 32 E3: frequency per class (--cpuperf) under schedutil, against EPP.
#
#   benchmarks/scripts/phase32-cpuperf.sh [--reps 3]
#
# 1. amd-pstate active (EPP, the host default): EEVDF and the Aegis default (reference).
# 2. amd-pstate passive + schedutil (sudoers 54-aegis-pstate): EEVDF, Aegis --cpuperf off
#    (target never set), util, class.
# Both through benchmarks/scripts/phase32-energy.sh (E0, E1, E2). The mode is put back to
# active on every exit path (trap), and checked at the end.
set -uo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
PS=/usr/local/sbin/aegis-pstate; REPS=3
while [[ $# -gt 0 ]]; do
  case "$1" in --reps) REPS="$2"; shift 2 ;; *) echo "unknown argument $1" >&2; exit 2 ;; esac
done
restore() { sudo -n "$PS" active >/dev/null 2>&1; "$PS" status; }
trap restore EXIT
trap 'echo interrupted; exit 130' INT TERM
V=$(mktemp -d)
printf 'eevdf\np10\n' >"$V/active.txt"
printf 'eevdf\np10\ncpu-util  --cpuperf util\ncpu-class --cpuperf class\n' >"$V/passive.txt"
sudo -n "$PS" active >/dev/null || { echo "cannot set active (sudoers 54-aegis-pstate)" >&2; exit 1; }
echo "== EPP (active)"; "$PS" status
"$ROOT/benchmarks/scripts/phase32-energy.sh" --reps "$REPS" --variants "$V/active.txt" || exit 1
sudo -n "$PS" passive >/dev/null || { echo "cannot set passive" >&2; exit 1; }
echo "== schedutil (passive)"; "$PS" status
[[ "$(cat /sys/devices/system/cpu/cpufreq/policy0/scaling_governor)" == schedutil ]] || { echo "governor is not schedutil" >&2; exit 1; }
"$ROOT/benchmarks/scripts/phase32-energy.sh" --reps "$REPS" --variants "$V/passive.txt" || exit 1
rm -rf "$V"
