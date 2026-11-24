#!/bin/sh
# Aegis battle test — run on any Linux machine or VM, as root:
#
#   sudo sh ./battle.sh            # ~6 min on 4 CPUs (10 s per measurement)
#   sudo AEGIS_VM_DUR=6 sh ./battle.sh   # shorter
#
# What it does (POSIX sh, static binaries in build/bin, nothing installed except stress-ng if the
# package manager has it):
#   1. records the machine: CPU, kernel, sched_ext and BTF support, HZ, distro (out/facts.env);
#   2. measures EEVDF (no scheduler), then Aegis (default) and Aegis p04 (reference):
#      wakeup probe at idle / N / 2N CPU hogs, interactive threads + N hogs;
#      in a VM in partial AND switch-all mode, on bare metal in partial mode only;
#   3. leaves sched_ext disabled and packs out/ into aegis-battle-<host>-<UTC>.tar.gz.
# Send that archive back. A kernel without sched_ext is a valid result (recorded, not an error).
set -u
cd "$(dirname "$0")" || exit 1
[ "$(id -u)" = 0 ] || { echo "battle.sh: run as root (sudo sh ./battle.sh)" >&2; exit 1; }
echo "${AEGIS_VM_DUR:-10}" >.dur
rm -rf out
sh ./guest-setup.sh
sh ./guest-run.sh
rc=$?
H=$(hostname 2>/dev/null || echo host)
T=$(date -u +%Y%m%dT%H%M%SZ)
A="aegis-battle-$H-$T.tar.gz"
tar czf "$A" out
echo
echo "== battle.sh: guest-run rc=$rc; sched_ext state: $(cat /sys/kernel/sched_ext/state 2>/dev/null || echo absent)"
echo "== results: $(pwd)/$A"
exit $rc
