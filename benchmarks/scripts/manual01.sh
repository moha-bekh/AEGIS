#!/usr/bin/env bash
# Aegis — MANUAL-01: guided campaign with the operator at the machine (docs/manual-01.md).
# Real use (desktop, a real game, e.g. a Steam title) under background load, blind: the operator
# does not know which scheduler runs (configurations are shown as X, Y, Z; the mapping is sealed
# in the results and revealed by the report). Objective data: a wakeup probe in every step, the
# game's frame times through MangoHud, the background work done; subjective data: a 1-5 rating
# and a comment typed after each step.
#
#   benchmarks/scripts/manual01.sh [--scheds eevdf,aegis,aegis-gfx] [--reps 2] [--step-s 90]
#        [--only D1,D2,G1,G2,G3,G4] [--partial] [--dry-run]
#
# Run it in a terminal ON THE MACHINE (it asks questions). Default mode is switch-all (the
# whole machine under the tested scheduler, as a real desktop would be): the operator must be
# at the keyboard and kernel.sysrq must allow SysRq-S (Alt+SysRq+S returns the machine to the
# Linux scheduler at any time). --partial instead runs only the background load and processes
# started from this terminal on sched_ext (the game must then be started with `chrt -e 0`).
#
# Scenarios (each runs once per configuration and repetition, configurations in a shuffled
# order the operator does not see):
#   D1 desktop: browse / scroll / play a video, beside a kernel build -j N
#   D2 desktop: type, switch windows, open apps, beside 2N CPU hogs
#   G1 game alone (reference)
#   G2 game beside a kernel build -j N
#   G3 game beside 2N CPU hogs
#   G4 game beside a local AI inference server (vLLM 0.5B, 10 req/s, same GPU) + N hogs
# Configurations: eevdf (no scheduler), aegis (default), aegis-gpu (--gpu-fg), aegis-gfx
# (--gpu-fg-gfx, DECK-01: GPU holders that map a graphics API), scx-lavd.
set -uo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
source "$ROOT/benchmarks/scripts/lib/scx.sh"
A="$ROOT/target/release/aegis-sched"; PROBE="$ROOT/target/release/wakeup-probe"
LAB="${AEGIS_INF_LAB:-$HOME/.cache/aegis/inference}"
KSRC="$HOME/.cache/aegis/apps/linux-7.2.11"; KOBJ="$HOME/.cache/aegis/kbuild"
MH="$HOME/.cache/aegis/manual/mangohud"; N=$(nproc)
SCHEDS="eevdf,aegis,aegis-gpu"; REPS=2; STEP=90; ONLY="D1,D2,G1,G2,G3,G4"; DRY=0; SWITCH_ALL=1
while [[ $# -gt 0 ]]; do
  case "$1" in
    --scheds) SCHEDS="$2"; shift 2 ;; --reps) REPS="$2"; shift 2 ;; --step-s) STEP="$2"; shift 2 ;;
    --only) ONLY="$2"; shift 2 ;; --partial) SWITCH_ALL=0; shift ;; --dry-run) DRY=1; shift ;;
    -h|--help) sed -n '2,27p' "$0"; exit 0 ;; *) echo "unknown argument $1" >&2; exit 2 ;;
  esac
done
IFS=, read -ra CL <<<"$SCHEDS"; IFS=, read -ra SL <<<"$ONLY"
for c in "${CL[@]}"; do [[ "$c" =~ ^(eevdf|aegis|aegis-gpu|aegis-gfx|scx-lavd)$ ]] || { echo "unknown configuration $c" >&2; exit 2; }; done
for s in "${SL[@]}"; do [[ "$s" =~ ^(D1|D2|G1|G2|G3|G4)$ ]] || { echo "unknown scenario $s" >&2; exit 2; }; done
((${#CL[@]} <= 4)) || { echo "at most 4 configurations (X Y Z W)" >&2; exit 2; }
scx_mode_init
for c in "${CL[@]}"; do [[ "$c" == scx-* ]] && scx_check "$c"; done
LABELS=(X Y Z W)
NSTEP=$(( ${#SL[@]} * ${#CL[@]} * REPS ))
echo "MANUAL-01: ${#SL[@]} scenarios x ${#CL[@]} configurations x $REPS repetitions = $NSTEP steps of ${STEP}s (~$(( NSTEP * (STEP + 40) / 60 )) min with switches and ratings); mode $( ((SWITCH_ALL)) && echo switch-all || echo partial)."
if ((DRY)); then echo "dry run OK: scheds=${CL[*]} scenarios=${SL[*]}"; exit 0; fi
[[ -t 0 ]] || { echo "run this in a terminal on the machine (it asks questions)" >&2; exit 1; }
[[ -x "$A" && -x "$PROBE" ]] || { echo "build first: make build" >&2; exit 1; }
[[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { echo "sched_ext not disabled" >&2; exit 1; }
[[ " ${SL[*]} " =~ (D1|G2) && ! -e "$KOBJ/.config" ]] && { echo "kernel build tree missing ($KOBJ): phase09.sh --prepare" >&2; exit 1; }
[[ " ${SL[*]} " == *" G4 "* && ! -x "$LAB/venv/bin/vllm" ]] && { echo "G4 needs the inference lab ($LAB)" >&2; exit 1; }

OUT="$ROOT/benchmarks/results/$(date -u +%Y%m%dT%H%M%SZ)-manual01"; mkdir -p "$OUT/raw" "$MH"
BG=""; LPID=""; CUR=""; VPID=""; CPID=""
stop_bg() { [[ -n "$BG" ]] || return 0; kill "$BG" 2>/dev/null; pkill -P "$BG" 2>/dev/null; wait "$BG" 2>/dev/null
  pkill -f "make -s -C $KSRC" 2>/dev/null; pkill -x stress-ng 2>/dev/null; BG=""; }
stop_sched() { [[ -n "$CUR" && "$CUR" != eevdf ]] || { CUR=""; return 0; }
  if [[ "$CUR" == scx-* ]]; then scx_stop "$CUR"; else sudo -n "$A" stop >/dev/null 2>&1; fi
  wait "$LPID" 2>/dev/null; LPID=""; CUR=""
  for _ in $(seq 50); do [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] && return 0; sleep 0.1; done; return 1; }
cleanup() { stop_bg; stop_sched; [[ -n "$CPID" ]] && kill "$CPID" 2>/dev/null; [[ -n "$VPID" ]] && kill -INT "$VPID" 2>/dev/null; wait 2>/dev/null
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
start_bg() { # $1 scenario $2 tag
  case "$1" in
    D1|G2) : >"$OUT/raw/$2.kbuild.counts"; touch "$OUT/raw/$2.kbuild.t0"
       ( while :; do find "$KOBJ/kernel" "$KOBJ/mm" "$KOBJ/fs" -name '*.o' -newer "$OUT/raw/$2.kbuild.t0" 2>/dev/null | wc -l >>"$OUT/raw/$2.kbuild.counts"
           rm -rf "$KOBJ/kernel" "$KOBJ/mm" "$KOBJ/fs"
           "${PFX[@]}" make -s -C "$KSRC" O="$KOBJ" -j"$N" kernel/ mm/ fs/ >>"$OUT/raw/$2.kbuild.log" 2>&1 || true; done ) & BG=$! ;;
    D2|G3) "${PFX[@]}" stress-ng --cpu $((2 * N)) --timeout 900s --metrics-brief --log-file "$OUT/raw/$2.hogs.log" >/dev/null 2>&1 & BG=$! ;;
    G4) "${PFX[@]}" stress-ng --cpu "$N" --timeout 900s --metrics-brief --log-file "$OUT/raw/$2.hogs.log" >/dev/null 2>&1 & BG=$!
        ( "${PFX[@]}" "$LAB/venv/bin/vllm" bench serve --backend vllm --model Qwen/Qwen2.5-0.5B-Instruct --base-url http://127.0.0.1:8011 \
            --dataset-name random --random-input-len 512 --random-output-len 128 --num-prompts $((STEP * 10)) --request-rate 10 \
            --seed 1 --percentile-metrics ttft,tpot,itl --save-result --result-dir "$OUT/raw" --result-filename "$2.vllm.json" >"$OUT/raw/$2.vllm.log" 2>&1 ) & CPID=$! ;;
  esac
}
kbuild_work() { # $1 tag: objects compiled during the step
  local n; n=$(find "$KOBJ/kernel" "$KOBJ/mm" "$KOBJ/fs" -name '*.o' -newer "$OUT/raw/$1.kbuild.t0" 2>/dev/null | wc -l)
  awk -v n="$n" '{s+=$1} END{print s+n}' "$OUT/raw/$1.kbuild.counts"
}
ask() { local a; read -r -p "$1" a </dev/tty; printf '%s' "$a"; }
rate() { local r; while :; do r=$(ask "  Note de fluidité 1 (injouable) à 5 (parfait), Entrée = passer : "); [[ -z "$r" || "$r" =~ ^[1-5]$ ]] && break; done; printf '%s' "$r"; }

declare -A HINT=(
  [D1]="BUREAU — navigue (Firefox), fais défiler des pages longues, lance une vidéo (YouTube 1080p), change d'onglet. Une compilation du noyau tourne en fond."
  [D2]="BUREAU — tape du texte, change de fenêtre (Alt+Tab), ouvre et ferme des applications, déplace des fenêtres. ${N}x2 tâches de calcul tournent en fond."
  [G1]="JEU SEUL — joue normalement dans une scène chargée (toujours la même si possible)."
  [G2]="JEU + COMPILATION du noyau en fond — joue dans la même scène."
  [G3]="JEU + $((2 * N)) TÂCHES DE CALCUL en fond — joue dans la même scène."
  [G4]="JEU + SERVEUR D'IA local (vLLM, même GPU, 10 requêtes/s) + $N tâches de calcul — joue dans la même scène."
)

# Sealed blind mapping: label -> configuration (shuffled once per campaign).
mapfile -t SH < <(printf '%s\n' "${CL[@]}" | shuf)
declare -A CFG_OF; for i in "${!SH[@]}"; do CFG_OF[${LABELS[$i]}]="${SH[$i]}"; done
{ for i in "${!SH[@]}"; do echo "${LABELS[$i]} ${SH[$i]}"; done; } >"$OUT/sealed-mapping.txt"; chmod 600 "$OUT/sealed-mapping.txt"
LBL=("${LABELS[@]:0:${#CL[@]}}")
jq -n --arg c "$(git -C "$ROOT" rev-parse HEAD)" --arg scheds "$SCHEDS" --arg only "$ONLY" --argjson reps "$REPS" --argjson step "$STEP" \
   --argjson sa "$SWITCH_ALL" --arg kernel "$(uname -r)" --arg gpu "$(nvidia-smi --query-gpu=name,driver_version --format=csv,noheader 2>/dev/null)" \
   '{schema:"aegis.manual/v1", phase:"MANUAL-01", commit:$c, scheds:($scheds|split(",")), scenarios:($only|split(",")), reps:$reps,
     step_s:$step, switch_all:($sa==1), kernel:$kernel, gpu:$gpu, blind:"labels X..W, mapping in sealed-mapping.txt",
     mangohud_folder:"'"$MH"'"}' >"$OUT/campaign.json"

cat <<EOF

=== MANUAL-01 — préparation ===
1. Pour le jeu, active la journalisation MangoHud. Steam : clic droit sur le jeu > Propriétés >
   Options de lancement :
     MANGOHUD_CONFIG=output_folder=$MH,autostart_log=1,log_interval=0 mangohud %command%
   Jeu natif : même préfixe devant la commande. (Rien d'autre à faire : le script découpe le
   journal par étape à partir de l'heure.)
2. Choisis une scène chargée et reproductible (une ville, un combat, une zone ouverte) et reviens-y
   à chaque étape. Ne change pas les réglages graphiques pendant la campagne.
3. Sécurité : Alt+SysRq+S rend la machine au scheduler Linux à tout moment (mode $( ((SWITCH_ALL)) && echo switch-all || echo partial)).
4. Les configurations s'affichent X, Y, Z… sans dire laquelle est laquelle. Note ce que tu ressens.
EOF
ask "Entrée pour commencer (Ctrl+C pour arrêter à tout moment)… " >/dev/null; echo
if [[ " ${SL[*]} " == *" G4 "* ]]; then
  echo "== démarrage du serveur d'IA local (vLLM 0.5B) pour G4…"
  ( export HF_HOME="$LAB/hf" HF_HUB_OFFLINE=1 VLLM_NO_USAGE_STATS=1 DO_NOT_TRACK=1
    exec "${PFX[@]}" "$LAB/venv/bin/vllm" serve Qwen/Qwen2.5-0.5B-Instruct --dtype half --gpu-memory-utilization 0.30 \
      --max-model-len 4096 --disable-prefix-caching --host 127.0.0.1 --port 8011 ) >"$OUT/raw/vllm-server.log" 2>&1 & VPID=$!
  for _ in $(seq 180); do curl -sf 127.0.0.1:8011/health >/dev/null && break; sleep 2; done
  curl -sf 127.0.0.1:8011/health >/dev/null || echo "  (serveur d'IA indisponible : G4 tournera sans requêtes, noté dans le journal)"
fi

k=0
for s in "${SL[@]}"; do
  echo; echo "################ Scénario $s ################"; echo "${HINT[$s]}"
  [[ "$s" == G* ]] && ask "Lance le jeu (ou garde-le ouvert) et place-toi dans la scène, puis Entrée… " >/dev/null
  [[ "$s" == D* ]] && ask "Prépare le bureau (ferme le jeu si besoin), puis Entrée… " >/dev/null
  for rep in $(seq 1 "$REPS"); do
    mapfile -t ORD < <(printf '%s\n' "${LBL[@]}" | shuf)
    for L in "${ORD[@]}"; do
      k=$((k + 1)); c="${CFG_OF[$L]}"; tag="$s-r$rep-$L"
      echo; echo "--- étape $k/$NSTEP : scénario $s, configuration $L (répétition $rep) ---"
      start_sched "$c" "$tag" || { stop_sched; exit 1; }
      start_bg "$s" "$tag"; sleep 3
      t0=$(date +%s.%N)
      echo "  >>> ${HINT[$s]}"
      echo "  >>> Mesure pendant ${STEP}s : utilise la machine normalement…"
      "${PFX[@]}" "$PROBE" --period 1ms --duration "${STEP}s" --jitter 200us --label "$tag" >"$OUT/raw/$tag.probe.json" 2>/dev/null &
      PP=$!
      for ((i = STEP; i > 0; i -= 10)); do printf '\r  reste %3ds ' "$i"; sleep $((i < 10 ? i : 10)); done; printf '\r  terminé.        \n'
      wait $PP
      t1=$(date +%s.%N)
      st=$(cat /sys/kernel/sched_ext/state)
      work=null; [[ "$s" == D1 || "$s" == G2 ]] && work=$(kbuild_work "$tag")
      [[ -n "$CPID" ]] && { kill "$CPID" 2>/dev/null; wait "$CPID" 2>/dev/null; CPID=""; }
      stop_bg
      [[ "$c" == aegis* ]] && cp /run/aegis-sched/stats.json "$OUT/raw/$tag.aegis-stats.json" 2>/dev/null
      stop_sched || { echo "sched_ext ne s'arrête pas" >&2; exit 1; }
      r=$(rate); cm=$(ask "  Commentaire (saccades, latence, rien à signaler…) : ")
      jq -nc --arg s "$s" --argjson rep "$rep" --arg L "$L" --arg t0 "$t0" --arg t1 "$t1" --arg st "$st" --arg r "$r" --arg cm "$cm" --argjson work "$work" \
        '{scenario:$s, rep:$rep, label:$L, t0:($t0|tonumber), t1:($t1|tonumber), sched_ext:$st, rating:(if $r=="" then null else ($r|tonumber) end), comment:$cm, kbuild_objects:$work}' >>"$OUT/steps.jsonl"
      sleep 2
    done
  done
done
echo; echo "Campagne terminée. Rapport :"
python3 "$ROOT/benchmarks/scripts/manual01-report.py" "$OUT" | tee "$OUT/report.md"
echo "résultats : $OUT"
