#!/usr/bin/env bash
# Aegis — Phase 15: capture the learning dataset (aegis.taskwin/v2 traces) on real and synthetic
# workloads. MAIN AGENT ONLY (sudo: aegis-sched start/stop in partial mode, and `observe` for
# EEVDF, which is NOT in the 50-aegis sudoers list: ask the user before using --conds with eevdf).
#
#   benchmarks/scripts/phase15-capture.sh [--reps 2] [--conds p10,p10np,eevdf] [--only S1,...,R9]
#
# Conditions (one scheduler start per scenario, so that each trace file holds one scenario):
#   p10    aegis-sched start (P10 defaults, ADR 0013) --trace FILE: decisions active (outcomes of
#          LAT windows are censored by the preemption they received)
#   p10np  same + --no-preempt: same classifier and DSQs, no wakeup preemption: the outcome of
#          every window is what a non-LAT decision gives (counterfactual for missed preemptions)
#   eevdf  stock fair class, `aegis-sched observe -- CMD` (tp_btf observer, same classifier)
# Scenarios (N = nproc; hogs = stress-ng --cpu; all tasks inherit the measured policy):
#   S1 wakeup-probe + 2N hogs        S2 8 interactive + N hogs     S3 8 bursty (5 % 10 ms) + N hogs
#   S5 4 io-disk + N hogs            S6 8 interactive touching 2 MiB + N hogs
#   R1 kernel build -j2N (25 s cap) + 8 interactive + probe        R5 hackbench (perf messaging)
#   R8 synth-load rpc 24/4           R9 rpc chain 24/4/2, think 200 us
# Output: benchmarks/results/<UTC>-phase15-capture/{campaign.json,runs.jsonl,raw/*.taskwin.jsonl,...}
# Then (unprivileged): ls .../raw/*.taskwin.jsonl > list; aegis-analyze learn --taskwin-list list
# Every trace ends with {"type":"end","lost":N}: lost > 0 must be reported (the replay of the
# affected tasks is then partial).
set -uo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
A="$ROOT/target/release/aegis-sched"; PROBE="$ROOT/target/release/wakeup-probe"; SYN="$ROOT/target/release/synth-load"
APPS="$HOME/.cache/aegis/apps"; KSRC="$APPS/linux-7.2.11"; KOBJ="$HOME/.cache/aegis/kbuild"
N=$(nproc); H=$((N / 2))

# ---- inner mode: run one scenario in the foreground (policy inherited from the caller)
if [[ "${1:-}" == --run-scenario ]]; then
  sc="$2"; rep="$3"; base="$4"; D=15
  hogs() { stress-ng --cpu "$1" --timeout "$((D + 3))s" --metrics --yaml "$base.stress.yaml" -q >/dev/null 2>&1 & HP=$!; sleep 1; }
  case "$sc" in
    S1) hogs $((2 * N)); "$PROBE" --duration ${D}s --period 1ms --jitter 1ms --seed "$rep" --label "$sc" >"$base.probe.json" 2>/dev/null; wait "$HP" ;;
    S2) hogs "$N"; "$SYN" interactive --threads 8 --duration ${D}s --seed "$rep" --label "$sc" >"$base.synth.json" 2>/dev/null; wait "$HP" ;;
    S3) hogs "$N"; "$SYN" interactive --threads 8 --long-pm 50 --long-work 10ms --duration ${D}s --seed "$rep" --label "$sc" >"$base.synth.json" 2>/dev/null; wait "$HP" ;;
    S5) hogs "$N"; "$SYN" io-disk --threads 4 --duration ${D}s --seed "$rep" --label "$sc" >"$base.synth.json" 2>/dev/null; wait "$HP" ;;
    S6) hogs "$N"; "$SYN" interactive --threads 8 --touch-kb 2048 --duration ${D}s --seed "$rep" --label "$sc" >"$base.synth.json" 2>/dev/null; wait "$HP" ;;
    R1) rm -rf "$KOBJ/kernel" "$KOBJ/mm" "$KOBJ/fs"
        timeout 25 make -s -C "$KSRC" O="$KOBJ" -j"$((2 * N))" kernel/ mm/ fs/ >"$base.make.log" 2>&1 & KP=$!
        sleep 2
        "$SYN" interactive --threads 8 --duration ${D}s --seed "$rep" --label "$sc" >"$base.synth.json" 2>/dev/null & IP=$!
        "$PROBE" --duration ${D}s --period 1ms --jitter 1ms --seed "$rep" --label "$sc" >"$base.probe.json" 2>/dev/null
        wait "$IP"; wait "$KP" ;;
    R5) ( sleep 2; "$PROBE" --duration ${D}s --period 1ms --jitter 1ms --seed "$rep" --label "$sc" >"$base.probe.json" 2>/dev/null ) & PP=$!
        perf bench sched messaging -g 24 -l 15000 >"$base.perf.txt" 2>&1; wait "$PP" ;;
    R8) "$SYN" rpc --clients 24 --servers 4 --req-us 20 --duration ${D}s --seed "$rep" --label "$sc" >"$base.rpc.json" 2>/dev/null ;;
    R9) "$SYN" rpc --clients 24 --servers 4 --backends 2 --req-us 10 --backend-us 10 --think-us 200 --duration ${D}s --seed "$rep" --label "$sc" >"$base.rpc.json" 2>/dev/null ;;
    *) echo "unknown scenario $sc" >&2; exit 2 ;;
  esac
  exit 0
fi

REPS=2; CONDS="p10,p10np,eevdf"; ONLY="S1,S2,S3,S5,S6,R1,R5,R8,R9"
while [[ $# -gt 0 ]]; do
  case "$1" in
    --reps) REPS="$2"; shift 2 ;; --conds) CONDS="$2"; shift 2 ;; --only) ONLY="$2"; shift 2 ;;
    -h|--help) sed -n '2,27p' "$0"; exit 0 ;; *) echo "unknown argument $1" >&2; exit 2 ;;
  esac
done
for b in "$A" "$PROBE" "$SYN"; do [[ -x "$b" ]] || { echo "missing $b: run make build" >&2; exit 1; }; done
[[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { echo "sched_ext not disabled" >&2; exit 1; }
sudo -n "$A" --version >/dev/null || { echo "sudo -n aegis-sched not allowed" >&2; exit 1; }
[[ ",$ONLY," == *,R1,* && ! -d "$KSRC" ]] && { echo "missing $KSRC (phase09.sh --prepare)" >&2; exit 1; }
IFS=, read -ra CL <<<"$CONDS"; IFS=, read -ra SCL <<<"$ONLY"

OUT="$ROOT/benchmarks/results/$(date -u +%Y%m%dT%H%M%SZ)-phase15-capture"; mkdir -p "$OUT/raw"
echo "results -> $OUT"
"$ROOT/scripts/preflight.sh" --quiet --json "$OUT/machine.json" >/dev/null 2>&1 || true
jq -n --arg c "$(git -C "$ROOT" rev-parse HEAD)" --arg d "$(git -C "$ROOT" status --porcelain | wc -l)" \
   --arg conds "$CONDS" --arg only "$ONLY" --argjson reps "$REPS" --argjson n "$N" \
   '{schema:"aegis.phase15-capture/v1", commit:$c, dirty_files:($d|tonumber), conds:($conds|split(",")),
     scenarios:($only|split(",")), reps:$reps, nproc:$n, window_ms:100, scenario_s:15,
     order:"condition order rotated each round"}' >"$OUT/campaign.json"

SPID=""
cleanup() { [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { sudo -n "$A" stop >/dev/null 2>&1; sleep 1; sudo -n "$ROOT/scripts/recover.sh" --apply >/dev/null 2>&1; }; }
trap cleanup EXIT
trap 'echo interrupted; exit 130' INT TERM
start_aegis() { # $1 trace file $2 log, rest: extra flags
  local tr="$1" log="$2"; shift 2
  sudo -n "$A" start --trace "$tr" --duration 300 "$@" >"$log" 2>&1 & SPID=$!
  for _ in $(seq 100); do [[ "$(cat /sys/kernel/sched_ext/state)" == enabled ]] && return 0; sleep 0.1; done
  echo "aegis did not enable" >&2; return 1
}
stop_aegis() {
  sudo -n "$A" stop >/dev/null 2>&1; [[ -n "$SPID" ]] && wait "$SPID" 2>/dev/null; SPID=""
  for _ in $(seq 50); do [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] && return 0; sleep 0.1; done
  sudo -n "$ROOT/scripts/recover.sh" --apply >/dev/null 2>&1
}

for rep in $(seq 1 "$REPS"); do
  k=$(( (rep - 1) % ${#CL[@]} )); ORDER=("${CL[@]:k}" "${CL[@]:0:k}")
  for c in "${ORDER[@]}"; do
    for sc in "${SCL[@]}"; do
      base="$OUT/raw/$c-$sc-r$rep"; echo "== round $rep: $c $sc"
      case "$c" in
        p10|p10np)
          extra=(); [[ "$c" == p10np ]] && extra=(--no-preempt)
          start_aegis "$base.taskwin.jsonl" "$base.loader.log" "${extra[@]}" || { stop_aegis; exit 1; }
          chrt -e 0 "$0" --run-scenario "$sc" "$rep" "$base"
          cp /run/aegis-sched/stats.json "$base.aegis-stats.json" 2>/dev/null
          stop_aegis
          [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { echo "!! not disabled after $c $sc" >&2; exit 1; } ;;
        eevdf)
          sudo -n "$A" observe --duration 120 -o "$base.taskwin.jsonl" -- "$0" --run-scenario "$sc" "$rep" "$base" \
            >"$base.observe.log" 2>&1 || echo "!! observe failed ($c $sc), see $base.observe.log" >&2 ;;
        *) echo "unknown condition $c" >&2; exit 2 ;;
      esac
      lost=$(tail -1 "$base.taskwin.jsonl" 2>/dev/null | jq -r 'select(.type=="end")|.lost' 2>/dev/null)
      jq -nc --arg c "$c" --arg sc "$sc" --argjson rep "$rep" --arg base "$base" --arg lost "${lost:-?}" \
        '{cond:$c, scenario:$sc, rep:$rep, base:$base, lost:$lost}' >>"$OUT/runs.jsonl"
      [[ "${lost:-?}" == 0 ]] || echo "!! $c $sc: lost=${lost:-?} records" >&2
    done
  done
done
echo "done: $OUT"
