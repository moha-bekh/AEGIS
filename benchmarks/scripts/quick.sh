#!/usr/bin/env bash
# Aegis — level-1 screening (~12–15 min): candidates vs current default, paired and alternated.
#
#   benchmarks/scripts/quick.sh --cand "--prev-idle" [--cand "--llc-batch" ...] [--base ""]
#                               [--reps 2] [--only Q1,..] [--media] [--server] [--no-game]
#   benchmarks/scripts/quick.sh --ref-eevdf [--reps 2] [--server]   # refresh the EEVDF reference cache
#
# All configurations run under the same binary (target/release/aegis-sched start, partial mode);
# --base adds flags to A (default: none = binary default), each --cand adds flags to one candidate
# (B with one candidate, B1..Bk with several: one campaign screens k options against one shared
# A, instead of k campaigns). Round r runs the list A,B1..Bk rotated by r-1 (A,B then B,A with
# one candidate), so drift cancels in the paired comparison. Short scenarios:
#   Q1 2N stress-ng hogs + probe 8 s              -> probe p50/p99/p99.9, hog bogo/s
#   Q2 N hogs + 8 interactive threads 8 s         -> interactive p99
#   Q3 make -j2N kernel/ (objects removed before) + probe -> build s, probe p99.9
#   Q4 perf bench sched messaging -g 24 -l 5000 + probe   -> s, probe p99
#   Q5 synth-load rpc 24 clients / 4 servers 8 s  -> req/s, p99, p99.9
#   Q6 synth-load rpc chain 24/4/2 8 s            -> req/s, p99, p99.9
#   Q7 (--media) synth-load media + 2N hogs 10 s   -> audio xruns, frame p99
#   Q8 0 A.D. replay, first 2000 turns, + 2N hogs (~20 s; the 2000-turn time keeps the ranking
#      of the 6000-turn GAMING-03 replay, 36/36 runs)  -> total s, turns > 50 ms
#   Q9 SERVER-02 V4: chain api:4:10,work:8:40,db:2:20:lock open loop at 80% of capacity + N hogs
#      8 s -> e2e p99/p99.9, req/s
#   Q10 (--server) SERVER-02 M2: API tenant (weight 100) + N hogs batch tenant (weight 400) in
#      user scopes, API at 50% of capacity 8 s -> API p99, batch CPU share
# Capacity (Q9, Q10): one 8 s closed-loop run of the chain with 48 clients under EEVDF at start.
# Probe 8 s at 1 kHz: ~8 000 samples, so p99.9 rests on ~8 samples (a screening value only).
# The EEVDF column comes from benchmarks/reference/eevdf-quick.json when it matches the running
# kernel and governor and is less than 24 h old; otherwise it is left empty.
set -uo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
A="$ROOT/target/release/aegis-sched"; PROBE="$ROOT/target/release/wakeup-probe"; SYN="$ROOT/target/release/synth-load"
APPS="$HOME/.cache/aegis/apps"; KSRC="$APPS/linux-7.2.11"; KOBJ="$HOME/.cache/aegis/kbuild"
REF="$ROOT/benchmarks/reference/eevdf-quick.json"
REPLAY="$ROOT/benchmarks/data/0ad/mainland-4petra-2000.txt"; SHIM="$ROOT/target/gameshim.so"
CHAIN3="api:4:10,work:8:40,db:2:20:lock"
REPS=2; BASE=""; CANDS=(); ONLY="Q1,Q2,Q3,Q4,Q5,Q6,Q8,Q9"; REFMODE=0; MEDIA=0; SERVER=0; NOGAME=0
while [[ $# -gt 0 ]]; do
  case "$1" in
    --reps) REPS="$2"; shift 2 ;; --base) BASE="$2"; shift 2 ;; --cand) CANDS+=("$2"); shift 2 ;;
    --only) ONLY="$2"; shift 2 ;; --ref-eevdf) REFMODE=1; shift ;; --media) MEDIA=1; shift ;;
    --server) SERVER=1; shift ;; --no-game) NOGAME=1; shift ;;
    -h|--help) sed -n '2,31p' "$0"; exit 0 ;; *) echo "unknown argument $1" >&2; exit 2 ;;
  esac
done
((MEDIA)) && ONLY="$ONLY,Q7"
((SERVER)) && ONLY="$ONLY,Q10"
((NOGAME)) && ONLY=$(tr , '\n' <<<"$ONLY" | grep -vx Q8 | paste -sd,)
N=$(nproc)
((REFMODE)) || ((${#CANDS[@]})) || [[ -n "$BASE" ]] || { echo "need --cand FLAGS (or --ref-eevdf)" >&2; exit 2; }
((${#CANDS[@]} <= 8)) || { echo "at most 8 candidates" >&2; exit 2; }
for b in "$A" "$PROBE" "$SYN" "$KSRC/Makefile"; do [[ -e "$b" ]] || { echo "missing $b" >&2; exit 1; }; done
[[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { echo "sched_ext not disabled" >&2; exit 1; }
sudo -n "$A" --version >/dev/null || { echo "sudo -n aegis-sched not allowed" >&2; exit 1; }
IFS=, read -ra RL <<<"$ONLY"
read -ra BASEA <<<"$BASE"
CFGS=(A); declare -A CFLAGS=([A]="")
if ((${#CANDS[@]} == 1)); then CFGS+=(B); CFLAGS[B]="${CANDS[0]}"
else for i in "${!CANDS[@]}"; do CFGS+=("B$((i + 1))"); CFLAGS[B$((i + 1))]="${CANDS[i]}"; done; fi
if [[ " ${RL[*]} " == *" Q8 "* ]]; then
  for t in pyrogenesis; do command -v "$t" >/dev/null || { echo "missing $t (or --no-game)" >&2; exit 1; }; done
  [[ -r "$REPLAY" ]] || { echo "missing $REPLAY" >&2; exit 1; }
  cc -O2 -Wall -shared -fPIC -o "$SHIM" "$ROOT/benchmarks/tools/gameshim.c" -ldl || exit 1
fi

KIND=$( ((REFMODE)) && echo quick-ref || echo quick )
OUT="$ROOT/benchmarks/results/$(date -u +%Y%m%dT%H%M%SZ)-$KIND"; mkdir -p "$OUT/raw"
echo "results -> $OUT"
"$ROOT/scripts/preflight.sh" --quiet --json "$OUT/machine.json" >/dev/null 2>&1 || true
jq -n --arg c "$(git -C "$ROOT" rev-parse HEAD)" --arg d "$(git -C "$ROOT" status --porcelain | wc -l)" \
   --arg base "$BASE" --arg cand "${CANDS[*]:-}" --argjson cands "$(printf '%s\n' "${CANDS[@]}" | jq -R . | jq -s 'map(select(.!=""))')" --arg cfgs "${CFGS[*]}" --arg only "$ONLY" --argjson reps "$REPS" --argjson n "$N" \
   --arg kernel "$(uname -r)" --arg gov "$(cat /sys/devices/system/cpu/cpufreq/policy0/scaling_governor)" \
   --argjson ref "$REFMODE" \
   '{schema:"aegis.quick/v1", commit:$c, dirty_files:($d|tonumber), base:$base, cand:$cand, cands:$cands, cfgs:($cfgs|split(" ")), ref_eevdf:($ref==1),
     scenarios:($only|split(",")), reps:$reps, nproc:$n, kernel:$kernel, governor:$gov,
     order:"A,B1..Bk rotated by round-1", probe:{period:"1ms", jitter:"1ms", duration:"8s"}}' >"$OUT/campaign.json"

SPID=""
start_cfg() { # $1 A|B|eevdf $2 tag
  local extra=()
  [[ "$1" == eevdf ]] && return 0
  local ca; read -ra ca <<<"${CFLAGS[$1]}"; extra=("${BASEA[@]}" "${ca[@]}")
  sudo -n "$A" start "${extra[@]}" --duration 900 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$!
  for _ in $(seq 100); do [[ "$(cat /sys/kernel/sched_ext/state)" == enabled ]] && return 0; sleep 0.1; done
  echo "config $1 did not enable (see $OUT/raw/$2.loader.log)" >&2; return 1
}
stop_cfg() {
  [[ "$1" == eevdf ]] || sudo -n "$A" stop >/dev/null 2>&1
  [[ -n "$SPID" ]] && wait "$SPID" 2>/dev/null; SPID=""
  for _ in $(seq 50); do [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] && return 0; sleep 0.1; done
  sudo -n "$ROOT/scripts/recover.sh" --apply >/dev/null 2>&1
}
cleanup() {
  pkill -x pyrogenesis 2>/dev/null; systemctl --user stop 'qk-*.scope' >/dev/null 2>&1
  [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { sudo -n "$A" stop >/dev/null 2>&1; sleep 1; sudo -n "$ROOT/scripts/recover.sh" --apply >/dev/null 2>&1; }
}
trap cleanup EXIT
trap 'echo interrupted; exit 130' INT TERM
now() { date +%s.%N; }
el() { echo "$(now) - $1" | bc; }
probe() { ( sleep 1; "${PFX[@]}" "$PROBE" --duration 8s --period 1ms --jitter 1ms --seed "$rep" --label "$2" >"$1.probe.json" 2>/dev/null ) & PPID_=$!; }
record() { jq -nc --arg cfg "$1" --argjson rep "$2" --arg sc "$3" --arg base "$4" --argjson apps "$5" \
    '{cfg:$cfg, rep:$rep, scenario:$sc, base:$base, apps:$apps}' >>"$OUT/runs.jsonl"; }

run_scenarios() { # $1 cfg $2 tag
  local s="$1" tag="$2" r base t0 a rc
  for r in "${RL[@]}"; do
    base="$OUT/raw/$tag-$r"
    case $r in
      Q1) "${PFX[@]}" stress-ng --cpu "$((2 * N))" --timeout 10s --metrics --yaml "$base.stress.yaml" -q >/dev/null 2>&1 & HP=$!
          probe "$base" "$tag-$r"; wait $PPID_; wait $HP; rc=$?
          record "$s" "$rep" Q1 "$base" "{\"rc\":$rc}" ;;
      Q2) "${PFX[@]}" stress-ng --cpu "$N" --timeout 10s --metrics --yaml "$base.stress.yaml" -q >/dev/null 2>&1 & HP=$!
          sleep 1; "${PFX[@]}" "$SYN" interactive --threads 8 --duration 8s --seed "$rep" --label "$tag-$r" >"$base.synth.json" 2>/dev/null; rc=$?; wait $HP
          record "$s" "$rep" Q2 "$base" "{\"rc\":$rc}" ;;
      Q3) rm -rf "$KOBJ/kernel"; sync; t0=$(now)
          "${PFX[@]}" make -s -C "$KSRC" O="$KOBJ" -j"$((2 * N))" kernel/ >"$base.make.log" 2>&1 & AP=$!
          probe "$base" "$tag-$r"; wait $AP; rc=$?; a=$(el "$t0"); wait $PPID_
          record "$s" "$rep" Q3 "$base" "{\"kbuild_s\":$a,\"rc\":$rc}" ;;
      Q4) "${PFX[@]}" perf bench sched messaging -g 24 -l 5000 >"$base.perf.txt" 2>&1 & AP=$!
          probe "$base" "$tag-$r"; wait $AP; rc=$?; wait $PPID_
          a=$(awk '/Total time:/{print $3}' "$base.perf.txt")
          record "$s" "$rep" Q4 "$base" "{\"messaging_s\":${a:-0},\"rc\":$rc}" ;;
      Q5) "${PFX[@]}" "$SYN" rpc --clients 24 --servers 4 --req-us 20 --duration 8s --seed "$rep" --label "$tag-$r" >"$base.rpc.json" 2>/dev/null; rc=$?
          record "$s" "$rep" Q5 "$base" "{\"rc\":$rc}" ;;
      Q6) "${PFX[@]}" "$SYN" rpc --clients 24 --servers 4 --backends 2 --req-us 10 --backend-us 10 --think-us 200 --duration 8s --seed "$rep" --label "$tag-$r" >"$base.rpc.json" 2>/dev/null; rc=$?
          record "$s" "$rep" Q6 "$base" "{\"rc\":$rc}" ;;
      Q7) "${PFX[@]}" stress-ng --cpu "$((2 * N))" --timeout 12s -q >/dev/null 2>&1 & HP=$!
          sleep 1; "${PFX[@]}" "$SYN" media --audio 2 --render 1 --duration 10s --seed "$rep" --label "$tag-$r" >"$base.media.json" 2>/dev/null; rc=$?; wait $HP
          record "$s" "$rep" Q7 "$base" "{\"rc\":$rc}" ;;
      Q8) "${PFX[@]}" stress-ng --cpu "$((2 * N))" --timeout 120s --metrics --yaml "$base.stress.yaml" -q >/dev/null 2>&1 & HP=$!
          sleep 1; ( cd "$OUT/raw" && AEGIS_TURNLOG="$base.turns" LD_PRELOAD="$SHIM" timeout 120 "${PFX[@]}" pyrogenesis -replay="$REPLAY" >"$base.replay.log" 2>&1 ); rc=$?
          kill -INT $HP 2>/dev/null; wait $HP
          record "$s" "$rep" Q8 "$base" "{\"rc\":$rc}" ;;
      Q9) "${PFX[@]}" stress-ng --cpu "$N" --timeout 10s --metrics --yaml "$base.stress.yaml" -q >/dev/null 2>&1 & HP=$!
          sleep 1; "${PFX[@]}" "$SYN" svc --duration 8s --slo-us 1000 --stages "$CHAIN3" --clients 48 --rate $((CAP * 4 / 5)) --timeout-ms 200 --seed "$rep" --label "$tag-$r" >"$base.svc.json" 2>/dev/null; rc=$?; wait $HP
          record "$s" "$rep" Q9 "$base" "{\"rc\":$rc}" ;;
      Q10) systemd-run --user --scope --quiet --collect --unit "qk-batch-$$-$r$rep$s" -p CPUWeight=400 -- "${PFX[@]}" stress-ng --cpu "$N" --timeout 10s -q >/dev/null 2>&1 & HP=$!
          sleep 1; local u0 u1 cg; cg=$(systemctl --user show -p ControlGroup --value "qk-batch-$$-$r$rep$s.scope" 2>/dev/null)
          u0=$(awk '$1=="usage_usec"{print $2}' "/sys/fs/cgroup$cg/cpu.stat" 2>/dev/null)
          systemd-run --user --scope --quiet --collect --unit "qk-api-$$-$r$rep$s" -p CPUWeight=100 -- "${PFX[@]}" "$SYN" svc --duration 8s --slo-us 1000 --stages "$CHAIN3" --clients 48 --rate $((CAP / 2)) --timeout-ms 200 --seed "$rep" --label "$tag-$r" >"$base.svc.json" 2>/dev/null; rc=$?
          u1=$(awk '$1=="usage_usec"{print $2}' "/sys/fs/cgroup$cg/cpu.stat" 2>/dev/null); wait $HP
          a=$( [[ -n "$u0" && -n "$u1" ]] && echo "scale=2; 100 * ($u1 - $u0) / 1000000 / 8 / $N" | bc || echo null)
          record "$s" "$rep" Q10 "$base" "{\"batch_cpu_pct\":$a,\"rc\":$rc}" ;;
    esac
    sleep 1
  done
}

CAP=0
if [[ " ${RL[*]} " == *" Q9 "* || " ${RL[*]} " == *" Q10 "* ]]; then
  "$SYN" svc --duration 8s --stages "$CHAIN3" --clients 48 --label calib >"$OUT/raw/calibration.svc.json" 2>/dev/null
  CAP=$(jq -r '.totals.requests_per_s|floor' "$OUT/raw/calibration.svc.json" 2>/dev/null)
  [[ "$CAP" =~ ^[0-9]+$ ]] && ((CAP > 1000)) || { echo "bad capacity $CAP" >&2; exit 1; }
  echo "capacity: $CAP req/s"; jq --argjson c "$CAP" '. + {capacity_rps:$c}' "$OUT/campaign.json" >"$OUT/c.tmp" && mv "$OUT/c.tmp" "$OUT/campaign.json"
fi
for rep in $(seq 1 "$REPS"); do
  if ((REFMODE)); then ORDER=(eevdf)
  else k=$(( (rep - 1) % ${#CFGS[@]} )); ORDER=("${CFGS[@]:k}" "${CFGS[@]:0:k}")
  fi
  for s in "${ORDER[@]}"; do
    tag="r$rep-$s"; echo "== round $rep: $s"
    start_cfg "$s" "$tag" || { stop_cfg "$s"; exit 1; }
    PFX=(); [[ "$s" != eevdf ]] && PFX=(chrt -e 0)
    run_scenarios "$s" "$tag"
    [[ "$s" != eevdf ]] && cp /run/aegis-sched/stats.json "$OUT/raw/$tag.aegis-stats.before-stop.json" 2>/dev/null
    stop_cfg "$s"
    [[ "$s" != eevdf ]] && cp /run/aegis-sched/stats.json "$OUT/raw/$tag.aegis-stats.json" 2>/dev/null
    [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { echo "sched_ext not disabled after $s" >&2; exit 1; }
  done
done
bad=0
for f in "$OUT"/raw/*.aegis-stats.json; do
  [[ -e "$f" ]] || continue
  k=$(jq -r '.exit.kind_name // "none"' "$f"); [[ "$k" == SCX_EXIT_UNREG* ]] || { echo "$(basename "$f"): $k" >>"$OUT/ejections.txt"; bad=$((bad+1)); }
done
python3 "$ROOT/benchmarks/scripts/quick-report.py" "$OUT" >/dev/null 2>&1 || echo "report failed" >&2
if ((REFMODE)); then mkdir -p "$(dirname "$REF")"; cp "$OUT/summary.json" "$REF" && echo "reference updated: $REF"; fi
echo "done: $OUT (abnormal stops: $bad)"
