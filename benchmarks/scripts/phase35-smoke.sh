#!/usr/bin/env bash
# Phase 35 host smoke test: each scx-textbook policy, partial mode, 8 s, with 24 SCHED_EXT hogs and
# the wakeup probe; checks enable, no ejection, clean disable. Run under scripts/devlock.sh bench.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/../.." && pwd); TB="$ROOT/target/release/scx-textbook"; PROBE="$ROOT/target/release/wakeup-probe"
OUT="$ROOT/benchmarks/results/$(date -u +%Y%m%dT%H%M%SZ)-phase35-smoke"; mkdir -p "$OUT"
[[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { echo "sched_ext busy" >&2; exit 1; }
trap 'sudo -n /usr/bin/pkill -INT -x scx-textbook 2>/dev/null || true' EXIT
fail=0
for pol in ${POLICIES:-fifo rr mlfq lottery stride cfs o1 bfs sjf}; do
  sudo -n "$TB" --policy "$pol" --duration 20 >"$OUT/$pol.json" 2>"$OUT/$pol.err" & L=$!
  for _ in $(seq 50); do [[ "$(cat /sys/kernel/sched_ext/state)" == enabled ]] && break; sleep 0.1; done
  st=$(cat /sys/kernel/sched_ext/state)
  chrt -e 0 stress-ng --cpu 24 --timeout 6s -q >/dev/null 2>&1 & H=$!
  chrt -e 0 "$PROBE" --duration 4s --period 1ms --jitter 1ms --label "smoke-$pol" >"$OUT/$pol.probe.json" 2>/dev/null || true
  wait $H || true
  sudo -n /usr/bin/pkill -INT -x scx-textbook || true; wait $L || true
  for _ in $(seq 50); do [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] && break; sleep 0.1; done
  stop=$(jq -r .stop "$OUT/$pol.json" 2>/dev/null || echo none); p99=$(jq -r '.latency.p99_ns' "$OUT/$pol.probe.json" 2>/dev/null || echo -)
  printf '%-8s enabled=%s stop=%s final=%s probe_p99_ns=%s\n' "$pol" "$st" "$stop" "$(cat /sys/kernel/sched_ext/state)" "$p99" | tee -a "$OUT/summary.txt"
  [[ "$st" == enabled && "$stop" == signal && "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || fail=1
done
echo "done: $OUT fail=$fail"; exit $fail
