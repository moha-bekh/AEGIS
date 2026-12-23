#!/usr/bin/env bash
# Aegis — GAME-CP: Cyberpunk 2077's built-in benchmark, one run per scheduler (docs/manual-01.md,
# "Built-in benchmark round"). The game's benchmark is a fixed camera path (~64 s) that writes
# summary.json and frames.csv (every frame time); it is objective and repeatable, so no rating.
#
#   benchmarks/scripts/cp2077-bench.sh [--scheds eevdf,aegis,aegis-gfx] [--rounds 3]
#        [--loads none,hogs] [--partial] [--dry-run]
#
# Run it in a terminal ON THE MACHINE, with the game open in its main menu (or paused). For each
# step the script loads the scheduler, starts the background load, then asks the operator to click
# Settings > Benchmark ("Lancer le benchmark"); it detects the new benchmarkResults/ directory by
# itself and moves on. Order of schedulers rotated every round.
# Loads: none (game alone), hogs (2N stress-ng CPU hogs), build (kernel build -j N).
# Configurations: eevdf (no scheduler), aegis (default), aegis-gpu (--gpu-fg), aegis-gfx
# (--gpu-fg-gfx, DECK-01), scx-lavd. Default mode switch-all (operator at the keyboard,
# kernel.sysrq=1: Alt+SysRq+S returns the machine to the Linux scheduler at any time).
set -uo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
source "$ROOT/benchmarks/scripts/lib/scx.sh"
A="$ROOT/target/release/aegis-sched"; PROBE="$ROOT/target/release/wakeup-probe"
KSRC="$HOME/.cache/aegis/apps/linux-7.2.11"; KOBJ="$HOME/.cache/aegis/kbuild"; N=$(nproc)
BR="${CP_BENCH_DIR:-$HOME/.local/share/Steam/steamapps/compatdata/1091500/pfx/drive_c/users/steamuser/Documents/CD Projekt Red/Cyberpunk 2077/benchmarkResults}"
SCHEDS="eevdf,aegis,aegis-gfx"; ROUNDS=3; LOADS="none,hogs"; DRY=0; SWITCH_ALL=1; WAIT_MAX=900
while [[ $# -gt 0 ]]; do
  case "$1" in
    --scheds) SCHEDS="$2"; shift 2 ;; --rounds) ROUNDS="$2"; shift 2 ;; --loads) LOADS="$2"; shift 2 ;;
    --partial) SWITCH_ALL=0; shift ;; --dry-run) DRY=1; shift ;;
    -h|--help) sed -n '2,17p' "$0"; exit 0 ;; *) echo "unknown argument $1" >&2; exit 2 ;;
  esac
done
IFS=, read -ra CL <<<"$SCHEDS"; IFS=, read -ra LL <<<"$LOADS"
for c in "${CL[@]}"; do [[ "$c" =~ ^(eevdf|aegis|aegis-gpu|aegis-gfx|scx-lavd)$ ]] || { echo "unknown configuration $c" >&2; exit 2; }; done
for l in "${LL[@]}"; do [[ "$l" =~ ^(none|hogs|build)$ ]] || { echo "unknown load $l" >&2; exit 2; }; done
scx_mode_init
for c in "${CL[@]}"; do [[ "$c" == scx-* ]] && scx_check "$c"; done
NSTEP=$(( ROUNDS * ${#LL[@]} * ${#CL[@]} ))
echo "GAME-CP: ${#CL[@]} configurations x ${#LL[@]} loads x $ROUNDS rounds = $NSTEP benchmark runs (~$(( NSTEP * 2 )) min); mode $( ((SWITCH_ALL)) && echo switch-all || echo partial)"
if ((DRY)); then echo "dry run OK: scheds=${CL[*]} loads=${LL[*]} results=$BR"; exit 0; fi
[[ -t 0 ]] || { echo "run this in a terminal on the machine (it asks you to start each benchmark)" >&2; exit 1; }
[[ -x "$A" && -x "$PROBE" ]] || { echo "build first: make build" >&2; exit 1; }
[[ -d "$BR" ]] || { echo "benchmark results directory not found: $BR (run the game's benchmark once, or set CP_BENCH_DIR)" >&2; exit 1; }
[[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { echo "sched_ext not disabled" >&2; exit 1; }
[[ " ${LL[*]} " == *" build "* && ! -e "$KOBJ/.config" ]] && { echo "kernel build tree missing ($KOBJ): phase09.sh --prepare" >&2; exit 1; }
pgrep -f 'Cyberpunk2077\.exe' >/dev/null || echo "note: Cyberpunk2077.exe not running yet; start the game and stay in the main menu"

OUT="$ROOT/benchmarks/results/$(date -u +%Y%m%dT%H%M%SZ)-cp2077"; mkdir -p "$OUT/raw"
BG=""; LPID=""; CUR=""; PRB=""
stop_bg() { [[ -n "$BG" ]] || return 0
  pkill -INT -P "$BG" stress-ng 2>/dev/null; kill -INT "$BG" 2>/dev/null; pkill -P "$BG" 2>/dev/null
  for _ in $(seq 50); do kill -0 "$BG" 2>/dev/null || break; sleep 0.1; done; kill "$BG" 2>/dev/null; wait "$BG" 2>/dev/null
  pkill -f "make -s -C $KSRC" 2>/dev/null; BG=""; }
stop_probe() { [[ -n "$PRB" ]] || return 0; kill "$PRB" 2>/dev/null; pkill -P "$PRB" -x wakeup-probe 2>/dev/null; wait "$PRB" 2>/dev/null; PRB=""; }
stop_sched() { [[ -n "$CUR" && "$CUR" != eevdf ]] || { CUR=""; return 0; }
  if [[ "$CUR" == scx-* ]]; then scx_stop "$CUR"; else sudo -n "$A" stop >/dev/null 2>&1; fi
  wait "$LPID" 2>/dev/null; LPID=""; CUR=""
  for _ in $(seq 50); do [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] && return 0; sleep 0.1; done; return 1; }
cleanup() { stop_gpu; stop_probe; stop_bg; stop_sched
  [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || sudo -n "$ROOT/scripts/recover.sh" --apply >/dev/null 2>&1; true; }
trap cleanup EXIT; trap 'echo; echo interrupted; exit 130' INT TERM
PFX=(); ((SWITCH_ALL)) || PFX=(chrt -e 0)

start_sched() { # $1 config $2 tag
  CUR="$1"; [[ "$1" == eevdf ]] && return 0
  local args=("${SWA[@]}"); [[ "$1" == aegis-gpu ]] && args+=(--gpu-fg); [[ "$1" == aegis-gfx ]] && args+=(--gpu-fg-gfx)
  if [[ "$1" == scx-* ]]; then scx_start "$1" "$OUT/raw/$2.loader.log" 3600; LPID=$SPID
  else sudo -n "$A" start "${args[@]}" --duration 1800 >"$OUT/raw/$2.loader.log" 2>&1 & LPID=$!; fi
  for _ in $(seq 100); do [[ "$(cat /sys/kernel/sched_ext/state)" == enabled ]] && return 0; sleep 0.1; done
  echo "scheduler did not start ($1), see $OUT/raw/$2.loader.log" >&2; return 1
}
start_bg() { # $1 load $2 tag
  case "$1" in
    hogs) "${PFX[@]}" stress-ng --cpu $((2 * N)) --timeout 1200s --metrics-brief --log-file "$OUT/raw/$2.hogs.log" >/dev/null 2>&1 & BG=$! ;;
    build) touch "$OUT/raw/$2.kbuild.t0"
       ( while :; do rm -rf "$KOBJ/kernel" "$KOBJ/mm" "$KOBJ/fs"
           "${PFX[@]}" make -s -C "$KSRC" O="$KOBJ" -j"$N" kernel/ mm/ fs/ >>"$OUT/raw/$2.kbuild.log" 2>&1 || true; done ) & BG=$! ;;
  esac
}
GPU=""
start_gpu() { # $1 tag: GPU clocks, load, power every second (explains GPU-side FPS plateaus)
  command -v nvidia-smi >/dev/null || return 0
  nvidia-smi --query-gpu=timestamp,clocks.gr,clocks.mem,utilization.gpu,power.draw,pstate,clocks_throttle_reasons.active \
    --format=csv,noheader -l 1 >"$OUT/raw/$1.gpu.csv" 2>/dev/null & GPU=$!; }
stop_gpu() { [[ -n "$GPU" ]] || return 0; kill "$GPU" 2>/dev/null; wait "$GPU" 2>/dev/null; GPU=""; }
start_probe() { # $1 tag: back-to-back 20 s probe windows until stopped (one JSON line each)
  ( while :; do t=$(date +%s.%N); r=$("${PFX[@]}" "$PROBE" --period 1ms --duration 20s --jitter 200us --label "$1" 2>/dev/null) || break
      printf '{"t0":%s,"t1":%s,"probe":%s}\n' "$t" "$(date +%s.%N)" "$r"; done ) >>"$OUT/raw/$1.probe.jsonl" & PRB=$!
}
# The game creates benchmark_<local start time>/ when the run STARTS and writes the files at the end:
# a run is complete once summary.json and frames.csv exist; its start time comes from the name.
completed() { local d; for d in "$BR"/benchmark_*/; do [[ -s "$d/summary.json" && -s "$d/frames.csv" ]] && basename "$d"; done; }
started_at() { local n=${1#benchmark_}; date -d "${n:0:10} ${n:11:2}:${n:14:2}:${n:17:2}" +%s 2>/dev/null || echo 0; }
say() { printf '\a'; command -v notify-send >/dev/null && notify-send -u critical "Aegis bench" "$1" 2>/dev/null; true; }

jq -n --arg c "$(git -C "$ROOT" rev-parse HEAD)" --arg scheds "$SCHEDS" --arg loads "$LOADS" --argjson rounds "$ROUNDS" \
   --argjson sa "$SWITCH_ALL" --arg kernel "$(uname -r)" --arg gpu "$(nvidia-smi --query-gpu=name,driver_version --format=csv,noheader 2>/dev/null)" \
   --arg br "$BR" \
   '{schema:"aegis.cp2077/v1", phase:"GAME-CP", commit:$c, scheds:($scheds|split(",")), loads:($loads|split(",")), rounds:$rounds,
     switch_all:($sa==1), kernel:$kernel, gpu:$gpu, game:"Cyberpunk 2077 built-in benchmark", results_dir:$br}' >"$OUT/campaign.json"

cat <<EOF

=== Cyberpunk 2077 : un benchmark par scheduler ===
- Laisse le jeu ouvert au menu principal (ou en pause). Ne change pas les réglages graphiques.
- À chaque étape, le terminal sonne : clique Paramètres > Benchmark (« Lancer le benchmark »).
  Quand les résultats s'affichent, ferme-les et reste au menu : le script détecte le résultat seul.
- Sécurité : Alt+SysRq+S rend la machine au scheduler Linux à tout moment.
- Résultats : $OUT
EOF
read -r -p "Entrée pour commencer (Ctrl+C pour arrêter)… " _ </dev/tty; echo
step=0
for ((r = 1; r <= ROUNDS; r++)); do
  for load in "${LL[@]}"; do
    ORD=("${CL[@]:$(( (r - 1) % ${#CL[@]} ))}" "${CL[@]:0:$(( (r - 1) % ${#CL[@]} ))}")
    for c in "${ORD[@]}"; do
      step=$((step + 1)); tag="r${r}-${load}-${c}"
      echo "== [$step/$NSTEP] round $r, load $load, $c"
      start_sched "$c" "$tag" || { echo "  skipped"; continue; }
      seen=" $(completed | tr '\n' ' ') "
      start_bg "$load" "$tag"; sleep 8
      start_probe "$tag"; start_gpu "$tag"; t0=$(date +%s.%N); tp=$(date +%s)
      say "[$step/$NSTEP] Lance le benchmark maintenant"
      echo "   >>> Lance le benchmark maintenant (Paramètres > Benchmark)"
      got=""; for ((i = 0; i < WAIT_MAX && -z "$got"; i++)); do
        for cur in $(completed); do
          [[ "$seen" == *" $cur "* ]] && continue
          seen+="$cur "
          if (( $(started_at "$cur") >= tp - 3 )); then got=$cur; break; fi
          say "Benchmark lancé trop tôt"; echo "   benchmark lancé avant le signal ($cur) : ignoré, relance-le maintenant"
        done
        [[ -z "$got" ]] && sleep 1
      done
      t1=$(date +%s.%N)
      # roles.json survives the loader's exit: keep it only for role configurations, and only if
      # written during this step (it would otherwise be the previous step's file)
      if [[ "$c" == aegis-gfx || "$c" == aegis-gpu ]] && [[ /run/aegis-sched/roles.json -nt "$OUT/raw/$tag.loader.log" ]]; then
        cp /run/aegis-sched/roles.json "$OUT/raw/$tag.roles.json" 2>/dev/null; fi
      stop_gpu
      stop_probe; stop_bg; stop_sched || { echo "sched_ext did not return to disabled" >&2; exit 1; }
      if [[ -n "$got" ]]; then sleep 1; cp -r "$BR/$got" "$OUT/raw/$tag.bench"
        fps=$(jq -r '.Data.averageFps' "$OUT/raw/$tag.bench/summary.json")
        printf '   average FPS %.1f\n' "$fps"
      else echo "   no benchmark result within ${WAIT_MAX}s: step recorded as missing"; fi
      jq -cn --arg tag "$tag" --argjson r "$r" --arg load "$load" --arg c "$c" --arg bench "${got}" --argjson t0 "$t0" --argjson t1 "$t1" \
        '{tag:$tag, round:$r, load:$load, sched:$c, bench:$bench, t0:$t0, t1:$t1}' >>"$OUT/runs.jsonl"
      sleep 3
    done
  done
done
echo; echo "Done: $OUT"
python3 "$ROOT/benchmarks/scripts/cp2077-report.py" "$OUT" | tee "$OUT/report.md"
