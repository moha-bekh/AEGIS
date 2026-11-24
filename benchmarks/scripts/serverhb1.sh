#!/usr/bin/env bash
# H-B1 capture (docs/server-00.md §6): scheduler-visible wakeups and blocks of the svc-* threads
# (bpftrace, sudo; user consent 2026-11-19; sched_waking: it fires in the waker's context, as
# select_cpu() does; sched_wakeup fires on the target CPU for queued wakeups, naming whatever
# runs there: first capture 20261119T161546Z) and the per-request ground truth of synth-load svc
# (--trace-every 1), same clock (CLOCK_MONOTONIC = bpftrace nsecs). Analysis: serverhb1-report.py.
#   benchmarks/scripts/serverhb1.sh [--rate R] [--duration S] [--scheds eevdf,aegis] [--hogs 0,48]
set -uo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
A="$ROOT/target/release/aegis-sched"; SYN="$ROOT/target/release/synth-load"
RATE=18800; DUR=4; SCHEDS="eevdf,aegis"; HOGS="0,48"
CHAIN="api:4:10,work:8:40,db:2:20:lock"
while [[ $# -gt 0 ]]; do
  case "$1" in
    --rate) RATE="$2"; shift 2 ;; --duration) DUR="$2"; shift 2 ;;
    --scheds) SCHEDS="$2"; shift 2 ;; --hogs) HOGS="$2"; shift 2 ;;
    *) echo "unknown argument $1" >&2; exit 2 ;;
  esac
done
OUT="$ROOT/benchmarks/results/$(date -u +%Y%m%dT%H%M%SZ)-serverhb1"; mkdir -p "$OUT"
BT='config = { perf_rb_pages = 16384 }
tracepoint:sched:sched_waking /strncmp(args.comm, "svc-", 4) == 0/ { printf("W %llu %d %d\n", nsecs, tid, args.pid); }
tracepoint:sched:sched_switch /args.prev_state != 0 && strncmp(args.prev_comm, "svc-", 4) == 0/ { printf("B %llu %d\n", nsecs, args.prev_pid); }
interval:s:BTEND { exit(); }'
cleanup() { [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { sudo -n "$A" stop >/dev/null 2>&1; sleep 1; sudo -n "$ROOT/scripts/recover.sh" --apply >/dev/null 2>&1; }; pkill -x stress-ng 2>/dev/null; }
trap cleanup EXIT
IFS=, read -ra SL <<<"$SCHEDS"; IFS=, read -ra HL <<<"$HOGS"
for s in "${SL[@]}"; do
  PFX=()
  if [[ $s == aegis ]]; then
    sudo -n "$A" start --duration 600 >"$OUT/$s.loader.log" 2>&1 &
    for _ in $(seq 100); do [[ "$(cat /sys/kernel/sched_ext/state)" == enabled ]] && break; sleep 0.1; done
    PFX=(chrt -e 0)
  fi
  for h in "${HL[@]}"; do
    tag="$s-h$h"; bp=""
    ((h)) && { "${PFX[@]}" stress-ng --cpu "$h" --timeout $((DUR + 6))s >/dev/null 2>&1 & bp=$!; sleep 1; }
    sudo -n /usr/bin/bpftrace -e "${BT//BTEND/$((DUR + 3))}" >"$OUT/$tag.sched.txt" 2>"$OUT/$tag.bt.err" & BTP=$!
    sleep 2
    "${PFX[@]}" "$SYN" svc --stages "$CHAIN" --clients 48 --rate "$RATE" --timeout-ms 200 --slo-us 1000 \
      --duration "${DUR}s" --trace "$OUT/$tag.trace.jsonl" --trace-every 1 >"$OUT/$tag.svc.json" 2>"$OUT/$tag.svc.err"
    echo "$tag svc rc=$?"
    wait "$BTP" 2>/dev/null   # bpftrace exits on its own (interval probe)
    [[ -n "$bp" ]] && wait "$bp" 2>/dev/null
  done
  [[ $s == aegis ]] && { sudo -n "$A" stop >/dev/null 2>&1; wait; }
done
echo "$OUT"
