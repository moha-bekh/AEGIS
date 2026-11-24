#!/usr/bin/env bash
# Aegis — Phase 16: application/user context (roles). Media loops under background load.
#
#   benchmarks/scripts/phase16.sh [--reps 3] [--scheds eevdf,p10,p16m,p16] [--only M0,M1,M2]
#
# synth-load media: 2 audio threads (5.333 ms period, 1 ms work, deadline 1 period = xrun) and
# 1 render thread (60 Hz, 6 ms mean work), 20 s, all SCHED_EXT under Aegis (chrt -e 0).
#   M0 media alone (idle reference)
#   M1 media + kernel build make -j2N kernel/ mm/ fs/ (objects removed before)  -> build s
#   M2 media + 2N stress-ng CPU hogs (25 s)                                     -> bogo ops/s
# Schedulers: eevdf; p10 = binary default (P10 + sync guard, ADR 0015);
#   p16m = p10 + --roles phase16-media.roles (audio/render -> latency class only);
#   p16  = p10 + --roles phase16.roles (also make/cc1/as/ld/stress-ng -> bg = cpu_bound).
# Package energy (RAPL, sudoers 52-aegis-rapl) is recorded for every run (Phase 17 baseline).
set -uo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
A="$ROOT/target/release/aegis-sched"; SYN="$ROOT/target/release/synth-load"
APPS="$HOME/.cache/aegis/apps"; KSRC="$APPS/linux-7.2.11"; KOBJ="$HOME/.cache/aegis/kbuild"
RAPL=/sys/class/powercap/intel-rapl:0
REPS=3; SCHEDS="eevdf,p10,p16m,p16"; ONLY="M0,M1,M2"
while [[ $# -gt 0 ]]; do
  case "$1" in
    --reps) REPS="$2"; shift 2 ;; --scheds) SCHEDS="$2"; shift 2 ;; --only) ONLY="$2"; shift 2 ;;
    -h|--help) sed -n '2,20p' "$0"; exit 0 ;; *) echo "unknown argument $1" >&2; exit 2 ;;
  esac
done
N=$(nproc)
for b in "$A" "$SYN" "$KSRC/Makefile"; do [[ -e "$b" ]] || { echo "missing $b" >&2; exit 1; }; done
[[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { echo "sched_ext not disabled" >&2; exit 1; }
IFS=, read -ra SL <<<"$SCHEDS"; IFS=, read -ra RL <<<"$ONLY"
for s in "${SL[@]}"; do case "$s" in eevdf|p10|p16m|p16|aegis-x) ;; *) echo "unknown scheduler $s" >&2; exit 2 ;; esac; done
sudo -n "$A" --version >/dev/null || { echo "sudo -n aegis-sched not allowed" >&2; exit 1; }
energy() { sudo -n /usr/bin/cat "$RAPL/energy_uj" 2>/dev/null || echo 0; }
EMAX=$(cat "$RAPL/max_energy_range_uj" 2>/dev/null || echo 0)
joules() { # $1 start $2 end (uj), wrap-safe
  local d=$(( $2 - $1 )); (( d < 0 )) && d=$(( d + EMAX )); echo "scale=3; $d / 1000000" | bc; }

OUT="$ROOT/benchmarks/results/$(date -u +%Y%m%dT%H%M%SZ)-phase16"; mkdir -p "$OUT/raw"
echo "results -> $OUT"
"$ROOT/scripts/preflight.sh" --quiet --json "$OUT/machine.json" >/dev/null 2>&1 || true
cp "$ROOT"/scheduler/roles/phase16*.roles "$OUT/"
jq -n --arg c "$(git -C "$ROOT" rev-parse HEAD)" --arg d "$(git -C "$ROOT" status --porcelain | wc -l)" \
   --arg scheds "$SCHEDS" --arg only "$ONLY" --argjson reps "$REPS" --argjson n "$N" \
   '{schema:"aegis.phase16/v1", commit:$c, dirty_files:($d|tonumber), schedulers:($scheds|split(",")),
     scenarios:($only|split(",")), reps:$reps, nproc:$n,
     media:{audio:2, audio_period_ns:5333333, audio_work_ns:1000000, render:1, render_work_ns:6000000, duration:"20s"},
     energy:"RAPL package energy_uj, whole machine", order:"scheduler order rotated by one position each round"}' >"$OUT/campaign.json"

SPID=""
start_sched() { # $1 sched $2 tag
  local extra=()
  case "$1" in
    eevdf) return 0 ;;
    p10) ;;
    p16m) extra=(--roles "$ROOT/scheduler/roles/phase16-media.roles") ;;
    p16) extra=(--roles "$ROOT/scheduler/roles/phase16.roles") ;;
    aegis-x) read -ra extra <<<"${AEGIS_X:-}" ;;
  esac
  sudo -n "$A" start "${extra[@]}" --duration 1800 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$!
  for _ in $(seq 100); do [[ "$(cat /sys/kernel/sched_ext/state)" == enabled ]] && return 0; sleep 0.1; done
  echo "scheduler $1 did not enable" >&2; return 1
}
stop_sched() {
  [[ "$1" == eevdf ]] || sudo -n "$A" stop >/dev/null 2>&1
  [[ -n "$SPID" ]] && wait "$SPID" 2>/dev/null; SPID=""
  for _ in $(seq 50); do [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] && return 0; sleep 0.1; done
  sudo -n "$ROOT/scripts/recover.sh" --apply >/dev/null 2>&1
}
cleanup() { [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { sudo -n "$A" stop >/dev/null 2>&1; sleep 1; sudo -n "$ROOT/scripts/recover.sh" --apply >/dev/null 2>&1; }; }
trap cleanup EXIT
trap 'echo interrupted; exit 130' INT TERM
now() { date +%s.%N; }
el() { echo "$(now) - $1" | bc; }
media() { # $1 base $2 label; background after 3 s, sets MP
  ( sleep 3; "${PFX[@]}" "$SYN" media --audio 2 --render 1 --duration 20s --seed "$rep" --label "$2" >"$1.media.json" 2>"$1.media.err" ) &
  MP=$!
}
kclean() { rm -rf "$KOBJ/kernel" "$KOBJ/mm" "$KOBJ/fs"; sync; }
record() { # $1 sched $2 rep $3 scenario $4 base $5 apps-json
  jq -nc --arg sched "$1" --argjson rep "$2" --arg sc "$3" --arg base "$4" --argjson apps "$5" \
    '{sched:$sched, rep:$rep, scenario:$sc, base:$base, apps:$apps}' >>"$OUT/runs.jsonl"
}

for rep in $(seq 1 "$REPS"); do
  k=$(( (rep - 1) % ${#SL[@]} )); ORDER=("${SL[@]:k}" "${SL[@]:0:k}")
  for s in "${ORDER[@]}"; do
    tag="r$rep-$s"; echo "== round $rep: $s"
    start_sched "$s" "$tag" || { stop_sched "$s"; exit 1; }
    PFX=(); [[ "$s" != eevdf ]] && PFX=(chrt -e 0)
    for r in "${RL[@]}"; do
      base="$OUT/raw/$tag-$r"; e0=$(energy); t0=$(now)
      case $r in
        M0) media "$base" "$tag-$r"; wait $MP; rc=$?
            record "$s" "$rep" M0 "$base" "{\"rc\":$rc,\"wall_s\":$(el "$t0"),\"energy_j\":$(joules "$e0" "$(energy)")}" ;;
        M1) kclean; e0=$(energy); t0=$(now)
            "${PFX[@]}" make -s -C "$KSRC" O="$KOBJ" -j"$((2 * N))" kernel/ mm/ fs/ >"$base.make.log" 2>&1 & AP=$!
            media "$base" "$tag-$r"; wait $AP; rc=$?; a=$(el "$t0"); e1=$(energy); wait $MP
            record "$s" "$rep" M1 "$base" "{\"kbuild_s\":$a,\"rc\":$rc,\"energy_j\":$(joules "$e0" "$e1")}" ;;
        M2) "${PFX[@]}" stress-ng --cpu "$((2 * N))" --timeout 25s --metrics --yaml "$base.stress.yaml" -q >/dev/null 2>&1 & HP=$!
            media "$base" "$tag-$r"; wait $MP; wait $HP; rc=$?
            bogo=$(awk '/bogo-ops-per-second-real-time/{print $2; exit}' "$base.stress.yaml" 2>/dev/null)
            record "$s" "$rep" M2 "$base" "{\"rc\":$rc,\"hogs_bogo_s\":${bogo:-0},\"wall_s\":$(el "$t0"),\"energy_j\":$(joules "$e0" "$(energy)")}" ;;
      esac
      sleep 2
    done
    [[ "$s" != eevdf ]] && cp /run/aegis-sched/stats.json "$OUT/raw/$tag.aegis-stats.before-stop.json" 2>/dev/null
    stop_sched "$s"
    [[ "$s" != eevdf ]] && cp /run/aegis-sched/stats.json "$OUT/raw/$tag.aegis-stats.json" 2>/dev/null
    [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { echo "sched_ext not disabled after $s" >&2; exit 1; }
  done
done
bad=0
for f in "$OUT"/raw/*.aegis-stats.json; do
  [[ -e "$f" ]] || continue
  k=$(jq -r '.exit.kind_name // "none"' "$f"); [[ "$k" == SCX_EXIT_UNREG* ]] || { echo "$(basename "$f"): $k" >>"$OUT/ejections.txt"; bad=$((bad+1)); }
done
echo "done: $OUT (abnormal stops: $bad)"
