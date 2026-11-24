#!/usr/bin/env bash
# Aegis — Phase 28 step 0: where do the remaining gaps vs EEVDF come from (BPF cost or policy)?
#
#   benchmarks/scripts/phase28-cost.sh [--cfgs eevdf,aegis,simple,aegis-x] [--x "FLAGS"] [--reps 3]
#                                      [--only Q0,Q1,Q4,Q5,Q6]
#
# Configurations: eevdf (fair class), aegis (binary default), simple (--policy simple: one shared
# vtime DSQ), floor (--policy simple --no-classify: no per-task classifier either), aegis-x
# (default + --x FLAGS). --no-bpf-stats: true throughputs, no cost attribution.
# Each (configuration, scenario) gets its own scheduler start/stop, so the per-program BPF cost
# (prog_stats.json, kernel.bpf_stats_enabled=1 for the whole run) is attributed to one scenario.
#   Q0 N/2 stress-ng hogs + probe 8 s   -> probe p50/p99 with idle CPUs left (median gap)
#   Q1 2N hogs + probe 8 s              -> probe p50/p99/p99.9
#   Q4 perf bench sched messaging -g 24 -l 5000 + probe
#   Q5 synth-load rpc 24/4 8 s, Q6 rpc chain 24/4/2 8 s (same parameters as quick.sh)
# bpf_stats adds two clock reads per BPF program run: absolute throughputs are slightly biased
# against the sched_ext configurations; the attribution (ns per wakeup) is what this measures.
set -uo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
A="$ROOT/target/release/aegis-sched"; PROBE="$ROOT/target/release/wakeup-probe"; SYN="$ROOT/target/release/synth-load"
CFGS="eevdf,aegis,simple"; XF=""; REPS=3; ONLY="Q0,Q1,Q4,Q5,Q6"; BS=1
while [[ $# -gt 0 ]]; do
  case "$1" in
    --cfgs) CFGS="$2"; shift 2 ;; --x) XF="$2"; shift 2 ;; --reps) REPS="$2"; shift 2 ;;
    --only) ONLY="$2"; shift 2 ;; --no-bpf-stats) BS=0; shift ;;
    -h|--help) sed -n '2,17p' "$0"; exit 0 ;; *) echo "unknown argument $1" >&2; exit 2 ;;
  esac
done
N=$(nproc)
for b in "$A" "$PROBE" "$SYN"; do [[ -x "$b" ]] || { echo "missing $b" >&2; exit 1; }; done
[[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { echo "sched_ext not disabled" >&2; exit 1; }
IFS=, read -ra CL <<<"$CFGS"; IFS=, read -ra RL <<<"$ONLY"; read -ra XA <<<"$XF"
OUT="$ROOT/benchmarks/results/$(date -u +%Y%m%dT%H%M%SZ)-phase28-cost"; mkdir -p "$OUT/raw"
echo "results -> $OUT"
jq -n --arg c "$(git -C "$ROOT" rev-parse HEAD)" --arg cf "$CFGS" --arg x "$XF" --arg only "$ONLY" \
   --argjson reps "$REPS" --argjson bs "$BS" --argjson n "$N" --arg k "$(uname -r)" \
   --arg gov "$(cat /sys/devices/system/cpu/cpufreq/policy0/scaling_governor)" \
   '{schema:"aegis.phase28-cost/v1", commit:$c, cfgs:($cf|split(",")), x_flags:$x, scenarios:($only|split(",")),
     reps:$reps, nproc:$n, kernel:$k, governor:$gov, bpf_stats:($bs==1),
     order:"configurations rotated by round"}' >"$OUT/campaign.json"

SPID=""
start_cfg() { # $1 cfg $2 tag
  local extra=()
  case "$1" in eevdf) return 0 ;; aegis) ;; simple) extra=(--policy simple) ;; aegis-x) extra=("${XA[@]}") ;; floor) extra=(--policy simple --no-classify) ;;
    *) echo "unknown cfg $1" >&2; return 1 ;; esac
  sudo -n "$A" start "${extra[@]}" --duration 300 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$!
  for _ in $(seq 100); do [[ "$(cat /sys/kernel/sched_ext/state)" == enabled ]] && return 0; sleep 0.1; done
  echo "config $1 did not enable (see $OUT/raw/$2.loader.log)" >&2; return 1
}
stop_cfg() {
  [[ "$1" == eevdf ]] && return 0
  sudo -n "$A" stop >/dev/null 2>&1; [[ -n "$SPID" ]] && wait "$SPID" 2>/dev/null; SPID=""
  for _ in $(seq 50); do [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] && return 0; sleep 0.1; done
  sudo -n "$ROOT/scripts/recover.sh" --apply >/dev/null 2>&1
}
cleanup() {
  [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { sudo -n "$A" stop >/dev/null 2>&1; sleep 1; sudo -n "$ROOT/scripts/recover.sh" --apply >/dev/null 2>&1; }
  sudo -n /usr/bin/sysctl kernel.bpf_stats_enabled=0 >/dev/null 2>&1
}
trap cleanup EXIT
trap 'echo interrupted; exit 130' INT TERM
((BS == 0)) || sudo -n /usr/bin/sysctl kernel.bpf_stats_enabled=1 >/dev/null || { echo "cannot enable bpf_stats" >&2; exit 1; }
probe() { ( sleep 1; "${PFX[@]}" "$PROBE" --duration 8s --period 1ms --jitter 1ms --seed "$rep" --label "$2" >"$1.probe.json" 2>/dev/null ) & PPID_=$!; }
record() { jq -nc --arg cfg "$1" --argjson rep "$2" --arg sc "$3" --arg base "$4" --argjson apps "$5" \
    '{cfg:$cfg, rep:$rep, scenario:$sc, base:$base, apps:$apps}' >>"$OUT/runs.jsonl"; }

for rep in $(seq 1 "$REPS"); do
  k=$(( (rep - 1) % ${#CL[@]} )); ORDER=("${CL[@]:k}" "${CL[@]:0:k}")
  for s in "${ORDER[@]}"; do
    PFX=(); [[ "$s" != eevdf ]] && PFX=(chrt -e 0)
    for r in "${RL[@]}"; do
      tag="r$rep-$s-$r"; base="$OUT/raw/$tag"; echo "== round $rep: $s $r"
      start_cfg "$s" "$tag" || { stop_cfg "$s"; exit 1; }
      case $r in
        Q0) "${PFX[@]}" stress-ng --cpu "$((N / 2))" --timeout 10s -q >/dev/null 2>&1 & HP=$!
            probe "$base" "$tag"; wait $PPID_; wait $HP; record "$s" "$rep" Q0 "$base" '{}' ;;
        Q1) "${PFX[@]}" stress-ng --cpu "$((2 * N))" --timeout 10s --metrics --yaml "$base.stress.yaml" -q >/dev/null 2>&1 & HP=$!
            probe "$base" "$tag"; wait $PPID_; wait $HP; record "$s" "$rep" Q1 "$base" '{}' ;;
        Q4) "${PFX[@]}" perf bench sched messaging -g 24 -l 5000 >"$base.perf.txt" 2>&1 & AP=$!
            probe "$base" "$tag"; wait $AP; wait $PPID_
            a=$(awk '/Total time:/{print $3}' "$base.perf.txt"); record "$s" "$rep" Q4 "$base" "{\"messaging_s\":${a:-0}}" ;;
        Q5) "${PFX[@]}" "$SYN" rpc --clients 24 --servers 4 --req-us 20 --duration 8s --seed "$rep" --label "$tag" >"$base.rpc.json" 2>/dev/null
            record "$s" "$rep" Q5 "$base" '{}' ;;
        Q6) "${PFX[@]}" "$SYN" rpc --clients 24 --servers 4 --backends 2 --req-us 10 --backend-us 10 --think-us 200 --duration 8s --seed "$rep" --label "$tag" >"$base.rpc.json" 2>/dev/null
            record "$s" "$rep" Q6 "$base" '{}' ;;
      esac
      stop_cfg "$s"
      if [[ "$s" != eevdf ]]; then
        cp /run/aegis-sched/stats.json "$base.aegis-stats.json" 2>/dev/null
        cp /run/aegis-sched/prog_stats.json "$base.prog_stats.json" 2>/dev/null
        kd=$(jq -r '.exit.kind_name // "none"' "$base.aegis-stats.json" 2>/dev/null)
        [[ "$kd" == SCX_EXIT_UNREG* ]] || echo "$tag: $kd" >>"$OUT/ejections.txt"
      fi
      [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { echo "sched_ext not disabled after $tag" >&2; exit 1; }
      sleep 1
    done
  done
done
python3 "$ROOT/benchmarks/scripts/phase28-cost-report.py" "$OUT" >/dev/null 2>&1 || echo "report failed" >&2
echo "done: $OUT"
