#!/usr/bin/env bash
# Aegis Phase 34 — where do interactive-task migrations come from? (cache warmth, S6 load)
#
#   scripts/devlock.sh bench -- benchmarks/scripts/phase34-migtrace.sh [--scheds eevdf,aegis] [--dur 20] [--hogs 24]
#
# S6 of phase06 (synth-load interactive --threads 8 --touch-kb 2048 + N stress-ng hogs, same
# policy as the measured tasks) while bpftrace counts sched_migrate_task of synth-load threads by
# (orig_cpu, dest_cpu, kernel stack) and the number of switches-in of the same threads.
# Partial mode only; aegis = the binary default. Results: benchmarks/results/<UTC>-phase34-migtrace/.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
SCHEDS="eevdf,aegis"; DUR=20; N=$(nproc)
while (($#)); do
  case $1 in
    --scheds) SCHEDS=$2; shift 2 ;; --dur) DUR=$2; shift 2 ;; --hogs) N=$2; shift 2 ;;
    *) echo "unknown arg $1" >&2; exit 2 ;;
  esac
done
A="$ROOT/target/release/aegis-sched"; SYN="$ROOT/target/release/synth-load"
OUT="$ROOT/benchmarks/results/$(date -u +%Y%m%dT%H%M%SZ)-phase34-migtrace"; mkdir -p "$OUT/raw"
[[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { echo "sched_ext busy" >&2; exit 1; }
for c in /sys/devices/system/cpu/cpu[0-9]*; do echo "${c##*cpu} $(cat "$c/cache/index3/id")"; done | sort -n >"$OUT/llc.txt"
git -C "$ROOT" rev-parse HEAD >"$OUT/commit.txt"
BT='
tracepoint:sched:sched_migrate_task /strncmp(str(args.comm), "synth-int", 9) == 0/ { @mig[args.orig_cpu, args.dest_cpu, kstack(8)] = count(); }
tracepoint:sched:sched_switch /strncmp(args.next_comm, "synth-int", 9) == 0/ { @in = count(); }
interval:s:'"$((DUR + 2))"' { exit(); }'
trap 'sudo -n "$A" stop >/dev/null 2>&1 || true' EXIT
IFS=, read -ra SL <<<"$SCHEDS"
for s in "${SL[@]}"; do
  echo "== $s"; PFX=()
  if [[ $s == aegis ]]; then
    sudo -n "$A" start --duration 300 >"$OUT/raw/$s.loader.log" 2>&1 &
    for _ in $(seq 100); do [[ "$(cat /sys/kernel/sched_ext/state)" == enabled ]] && break; sleep 0.1; done
    PFX=(chrt -e 0)
  fi
  sudo -n /usr/bin/bpftrace -e "$BT" >"$OUT/raw/$s.bt.txt" 2>"$OUT/raw/$s.bt.err" &
  BPID=$!; sleep 2
  "${PFX[@]}" stress-ng --cpu "$N" --timeout "$((DUR + 2))s" -q >/dev/null 2>&1 &
  HPID=$!; sleep 1
  "${PFX[@]}" "$SYN" interactive --threads 8 --touch-kb 2048 --duration "${DUR}s" --seed 1 --label "mig-$s" >"$OUT/raw/$s.synth.json" 2>/dev/null
  wait "$HPID" || true; wait "$BPID" || true
  if [[ $s == aegis ]]; then
    cp /run/aegis-sched/stats.json "$OUT/raw/$s.stats.json" 2>/dev/null || true
    sudo -n "$A" stop >/dev/null 2>&1 || true
    for _ in $(seq 100); do [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] && break; sleep 0.1; done
  fi
done
[[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { echo "!! not disabled" >&2; exit 1; }
echo "done: $OUT"
