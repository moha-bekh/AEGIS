#!/usr/bin/env bash
# Phase 39: L3 contention between cache-heavy tasks (docs/phase-39.md).
#   benchmarks/scripts/phase39-cache.sh [--reps 3] [--scheds eevdf,aegis,cs,cst] [--dur 6]
# Workload benchmarks/phase39/walk.c (pointer chase, 12 MiB fits one 16 MiB L3 alone, not two).
# Schedulers: eevdf; aegis (default); cs = aegis --cache-spread; cst = cs + --cache-spread-threads;
# csq = cs + --cache-queue (Phase 40: saturated, queue heavy tasks on a less loaded LLC).
# (Campaign 20261119T030400Z ran with queueing in cs and "csn" = cs + the former --no-cache-queue.)
# Aegis runs in partial mode: every workload is started through `aegis-sched run --`.
# Output: benchmarks/results/<UTC>-phase39-cache/{campaign.json,raw/,summary.tsv,report.md}
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
A="$ROOT/target/release/aegis-sched"
SL="$ROOT/target/release/synth-load"
REPS=3 SCHEDS=eevdf,aegis,cs,cst DUR=6
while [[ $# -gt 0 ]]; do
  case "$1" in
    --reps) REPS="$2"; shift 2 ;; --scheds) SCHEDS="$2"; shift 2 ;; --dur) DUR="$2"; shift 2 ;;
    *) echo "unknown argument $1" >&2; exit 2 ;;
  esac
done
[[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { echo "sched_ext not disabled" >&2; exit 1; }
OUT="$ROOT/benchmarks/results/$(date -u +%Y%m%dT%H%M%SZ)-phase39-cache"
mkdir -p "$OUT/raw"
W="$OUT/walk"
cc -O2 -pthread -o "$W" "$ROOT/benchmarks/phase39/walk.c"
jq -n --arg c "$(git -C "$ROOT" rev-parse --short HEAD)" --arg d "$(git -C "$ROOT" status --porcelain | wc -l)" \
  --arg s "$SCHEDS" --argjson r "$REPS" --argjson dur "$DUR" --arg k "$(uname -r)" \
  --arg gov "$(cat /sys/devices/system/cpu/cpu0/cpufreq/scaling_governor 2>/dev/null)" \
  '{schema:"aegis.phase39/v1", commit:$c, dirty_files:($d|tonumber), schedulers:($s|split(",")), reps:$r,
    duration_s:$dur, kernel:$k, governor:$gov, order:"scheduler order rotated each round"}' >"$OUT/campaign.json"

SPID=""
start_cfg() {
  local x=()
  case "$1" in eevdf) return 0 ;; aegis) ;; cs) x=(--cache-spread) ;; cst) x=(--cache-spread --cache-spread-threads) ;; csq) x=(--cache-spread --cache-queue) ;;
    *) echo "unknown scheduler $1" >&2; exit 2 ;; esac
  sudo -n "$A" start "${x[@]}" --duration 900 >"$OUT/raw/$1-$2.loader.log" 2>&1 & SPID=$!
  for _ in $(seq 100); do [[ "$(cat /sys/kernel/sched_ext/state)" == enabled ]] && return 0; sleep 0.1; done
  echo "$1 did not enable" >&2; return 1
}
stop_cfg() {
  [[ "$1" == eevdf ]] || sudo -n "$A" stop >/dev/null 2>&1
  [[ -n "$SPID" ]] && wait "$SPID" 2>/dev/null; SPID=""
  for _ in $(seq 50); do [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] && return 0; sleep 0.1; done
  sudo -n "$ROOT/scripts/recover.sh" --apply >/dev/null 2>&1
}
trap 'stop_cfg x >/dev/null 2>&1 || true' EXIT

ccx_of() { echo $(( ($1 % 12) / 3 )); }   # 3900X: CCX = (cpu mod 12) / 3
# scen NAME MIB NPROC HOGS [THREADS MODE]: per-thread Mloads/s mean, and mean distinct CCXs used
scen() {
  local name=$1 mib=$2 np=$3 h=$4 nt=${5:-1} mode=${6:-shared} pids=() hp=""
  local f="$OUT/raw/$S-r$R-$name.txt"
  : >"$f"
  if [[ $h -gt 0 ]]; then $RUN "$SL" cpu-burn --threads "$h" --duration "$((DUR + 3))s" >/dev/null 2>&1 & hp=$!; sleep 0.5; fi
  for _ in $(seq "$np"); do $RUN "$W" "$mib" "$DUR" "$nt" "$mode" >>"$f" & pids+=($!); done
  sleep 1; local tot=0 n=0
  for _ in $(seq $(( (DUR - 2) * 4 ))); do
    local s=""
    for p in "${pids[@]}"; do
      for t in /proc/"$p"/task/*/stat; do [[ $t == /proc/$p/task/$p/stat ]] && continue; c=$(awk '{print $39}' "$t" 2>/dev/null) && s+="$(ccx_of "$c") "; done
    done
    tot=$((tot + $(echo "$s" | tr ' ' '\n' | sort -u | grep -c . || true))); n=$((n + 1)); sleep 0.25
  done
  wait "${pids[@]}"; [[ -n $hp ]] && wait "$hp"
  awk -v s="$S" -v r="$R" -v sc="$name" -v t="$tot" -v n="$n" '{x+=$1;c++} END{printf "%s\t%s\t%s\t%.2f\t%.2f\n", s, r, sc, x/c, t/n}' "$f" >>"$OUT/summary.tsv"
}

printf "sched\trep\tscenario\tmloads_per_thread\tccx_used\n" >"$OUT/summary.tsv"
IFS=, read -ra LIST <<<"$SCHEDS"
for R in $(seq "$REPS"); do
  k=$(( (R - 1) % ${#LIST[@]} )); ORDER=("${LIST[@]:k}" "${LIST[@]:0:k}")
  for S in "${ORDER[@]}"; do
    start_cfg "$S" "r$R"
    RUN=""; [[ $S != eevdf ]] && RUN="$A run --"
    scen 2x12 12 2 0; scen 3x12 12 3 0; scen 4x12 12 4 0
    scen 4x12+8hogs 12 4 8; scen 4x8+16hogs 8 4 16; scen 4x12+24hogs 12 4 24
    scen 1p4t-shared 12 1 0 4 shared; scen 1p4t-private 12 1 0 4 private
    stop_cfg "$S"
    echo "round $R $S done"
  done
done
python3 -B - "$OUT" <<'EOF'
import csv, statistics, sys, collections
out = sys.argv[1]
rows = list(csv.DictReader(open(f"{out}/summary.tsv"), delimiter="\t"))
v = collections.defaultdict(list); u = collections.defaultdict(list)
for r in rows:
    v[(r["scenario"], r["sched"])].append(float(r["mloads_per_thread"]))
    u[(r["scenario"], r["sched"])].append(float(r["ccx_used"]))
scheds = list(dict.fromkeys(r["sched"] for r in rows)); scens = list(dict.fromkeys(r["scenario"] for r in rows))
L = [f"# Phase 39 — L3 contention: `{out.rsplit('/',1)[-1]}`", "",
     "Per-thread throughput of the 12 MiB (or 8 MiB) pointer chase, million loads/s, median [min..max] over rounds; "
     "in parentheses, the median number of distinct CCXs used by the walkers (sampled 4x/s).", "",
     "| scenario | " + " | ".join(scheds) + " |", "|---|" + "---:|" * len(scheds)]
for sc in scens:
    cells = []
    for s in scheds:
        x = v.get((sc, s), [])
        cells.append(f"{statistics.median(x):.1f} [{min(x):.1f}..{max(x):.1f}] ({statistics.median(u[(sc, s)]):.2f})" if x else "-")
    L.append(f"| {sc} | " + " | ".join(cells) + " |")
open(f"{out}/report.md", "w").write("\n".join(L) + "\n")
print("\n".join(L))
EOF
echo "results: $OUT"
