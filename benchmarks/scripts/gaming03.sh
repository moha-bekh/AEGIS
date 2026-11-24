#!/usr/bin/env bash
# Aegis — GAMING-03: a real game engine (0 A.D., pyrogenesis 0.28) beside background work
# (docs/gaming-roadmap.md, docs/gaming-03.md).
#
#   benchmarks/scripts/gaming03.sh [--reps 3] [--scheds eevdf,aegis,aegis-x,scx-lavd]
#                                  [--only G1,G3,G4,G6] [--tests replay,visual]
#                                  [--visual-s 45] [--short] [--switch-all] [--dry-run]
#
# Tests, both headless (nothing is shown on the physical display):
#   replay  the first 6000 turns of a recorded 4-AI game (benchmarks/data/0ad/), replayed as
#           fast as possible: simulation + AI (SpiderMonkey) + pathfinder threads. Total time and
#           the time of each turn (a long turn is a simulation hitch in play).
#   visual  a live 4-AI game, observer, rendered with OpenGL on the GPU inside a headless
#           gamescope, FPS cap 144, game speed 2: frame times of the presented frames.
# --short replays the first 2000 turns only (~5x faster; the ranking of configurations matched
# the 6000-turn replay in all 36 runs of 20261119T221400Z-gaming03): use it below level 3.
# Timestamps come from benchmarks/tools/gameshim.c (LD_PRELOAD, inside the game's threads).
# Scenarios (N = nproc): G1 alone, G3 + N CPU hogs, G4 + kernel build -j N (restarted in a
# loop), G6 + 2N CPU hogs. Configurations: eevdf, aegis (default), aegis-x ($AEGIS_X),
# scx-NAME. In partial mode the game (and gamescope) and the background run in SCHED_EXT.
set -uo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
A="$ROOT/target/release/aegis-sched"; SHIM="$ROOT/target/gameshim.so"
REPLAY="$ROOT/benchmarks/data/0ad/mainland-4petra-6000.txt"
source "$ROOT/benchmarks/scripts/lib/scx.sh"
APPS="$HOME/.cache/aegis/apps"; KSRC="$APPS/linux-7.2.11"; KOBJ="$HOME/.cache/aegis/kbuild"
REPS=3; SCHEDS="eevdf,aegis,aegis-x,scx-lavd"; ONLY="G1,G3,G4,G6"; TESTS="replay,visual"; VIS=45; DRY=0
while [[ $# -gt 0 ]]; do
  case "$1" in
    --reps) REPS="$2"; shift 2 ;; --scheds) SCHEDS="$2"; shift 2 ;; --only) ONLY="$2"; shift 2 ;;
    --tests) TESTS="$2"; shift 2 ;; --visual-s) VIS="$2"; shift 2 ;;
    --short) REPLAY="$ROOT/benchmarks/data/0ad/mainland-4petra-2000.txt"; shift ;;
    --switch-all) SWITCH_ALL=1; shift ;; --dry-run) DRY=1; shift ;;
    -h|--help) sed -n '2,22p' "$0"; exit 0 ;; *) echo "unknown argument $1" >&2; exit 2 ;;
  esac
done
N=$(nproc)
[[ "$VIS" =~ ^[0-9]+$ ]] && ((VIS >= 25 && VIS <= 300)) || { echo "--visual-s 25..300" >&2; exit 2; }
for t in pyrogenesis gamescope stress-ng jq; do command -v "$t" >/dev/null || { echo "missing tool $t" >&2; exit 1; }; done
[[ -r "$REPLAY" ]] || { echo "missing $REPLAY" >&2; exit 1; }
cc -O2 -Wall -shared -fPIC -o "$SHIM" "$ROOT/benchmarks/tools/gameshim.c" -ldl || exit 1
scx_mode_init
IFS=, read -ra SL <<<"$SCHEDS"; IFS=, read -ra RL <<<"$ONLY"; IFS=, read -ra TL <<<"$TESTS"
for s in "${SL[@]}"; do
  case "$s" in eevdf|aegis|aegis-x) ;; scx-*) scx_check "$s" ;; *) echo "unknown scheduler $s" >&2; exit 2 ;; esac
done
for r in "${RL[@]}"; do [[ "$r" =~ ^G[1346]$ ]] || { echo "unknown scenario $r" >&2; exit 2; }; done
for t in "${TL[@]}"; do [[ "$t" == replay || "$t" == visual ]] || { echo "unknown test $t" >&2; exit 2; }; done
[[ " ${RL[*]} " == *" G4 "* ]] && [[ ! -e "$KSRC/Makefile" ]] && { echo "G4 needs $KSRC (phase09.sh --prepare)" >&2; exit 1; }
if ((DRY)); then echo "dry run OK: scheds=${SL[*]} scenarios=${RL[*]} tests=${TL[*]} reps=$REPS visual=${VIS}s switch_all=$SWITCH_ALL"; exit 0; fi
[[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { echo "sched_ext not disabled" >&2; exit 1; }

OUT="$ROOT/benchmarks/results/$(date -u +%Y%m%dT%H%M%SZ)-gaming03"; mkdir -p "$OUT/raw"
SPID=""; BGPID=""
start_sched() { # $1 sched $2 tag
  case "$1" in
    eevdf) return 0 ;;
    aegis) sudo -n "$A" start "${SWA[@]}" --duration 3600 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    aegis-x) read -ra XA <<<"${AEGIS_X:-}"; sudo -n "$A" start "${SWA[@]}" "${XA[@]}" --duration 3600 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    scx-*) scx_start "$1" "$OUT/raw/$2.loader.log" 3600 ;;
  esac
  for _ in $(seq 100); do [[ "$(cat /sys/kernel/sched_ext/state)" == enabled ]] && return 0; sleep 0.1; done
  echo "scheduler $1 did not enable" >&2; return 1
}
stop_sched() {
  case "$1" in eevdf) ;; aegis|aegis-x) sudo -n "$A" stop >/dev/null 2>&1 ;; scx-*) scx_stop "$1" ;; esac
  [[ -n "$SPID" ]] && wait "$SPID" 2>/dev/null; SPID=""
  for _ in $(seq 50); do [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] && return 0; sleep 0.1; done
  sudo -n "$ROOT/scripts/recover.sh" --apply >/dev/null 2>&1
}
bg_start() { # $1 scenario $2 base
  BGPID=""
  case "$1" in
    G3|G6) local h=$N; [[ $1 == G6 ]] && h=$((2 * N))
      "${PFX[@]}" stress-ng --cpu "$h" --timeout 900s --metrics-brief --yaml "$2.stress.yaml" >/dev/null 2>&1 & BGPID=$! ;;
    G4) ( while :; do rm -rf "$KOBJ/kernel" "$KOBJ/mm" "$KOBJ/fs"
            "${PFX[@]}" make -s -C "$KSRC" O="$KOBJ" -j"$N" kernel/ mm/ fs/ >>"$2.make.log" 2>&1 || true; done ) & BGPID=$! ;;
  esac
  [[ -n "$BGPID" ]] && sleep 2
}
bg_stop() { # $1 scenario
  [[ -z "$BGPID" ]] && return 0
  case "$1" in
    G3|G6) kill -INT "$BGPID" 2>/dev/null; wait "$BGPID" 2>/dev/null ;;
    G4) kill "$BGPID" 2>/dev/null; wait "$BGPID" 2>/dev/null; pkill -f "make -s -C $KSRC" 2>/dev/null; sleep 1 ;;
  esac
  BGPID=""
}
cleanup() {
  [[ -n "$BGPID" ]] && kill "$BGPID" 2>/dev/null
  pkill -x stress-ng 2>/dev/null; pkill -f "make -s -C $KSRC" 2>/dev/null; pkill -x pyrogenesis 2>/dev/null; pkill -x gamescope 2>/dev/null
  [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { sudo -n "$A" stop >/dev/null 2>&1; scx_cleanup; sleep 1; sudo -n "$ROOT/scripts/recover.sh" --apply >/dev/null 2>&1; }
  true
}
trap cleanup EXIT
trap 'echo interrupted; exit 130' INT TERM

REPLAY_NAME=$(basename "$REPLAY" .txt) \
jq -n --arg c "$(git -C "$ROOT" rev-parse HEAD)" --arg scheds "$SCHEDS" --arg only "$ONLY" --arg tests "$TESTS" \
   --arg game "$(pacman -Q 0ad 2>/dev/null)" --arg gs "$(pacman -Q gamescope 2>/dev/null)" \
   --argjson reps "$REPS" --argjson n "$N" --argjson vis "$VIS" --argjson swa "$SWITCH_ALL" \
   '{schema:"aegis.gaming03/v1", aegis_x:($ENV.AEGIS_X // ""), commit:$c, game:$game, gamescope:$gs,
     schedulers:($scheds|split(",")), scenarios:($only|split(",")), tests:($tests|split(",")), reps:$reps,
     nproc:$n, visual_s:$vis, visual_warmup_s:15, replay:(($ENV.REPLAY_NAME // "") + " (seed 7, 4 Petra very hard, 256 tiles)"),
     switch_all:($swa==1), order:"scheduler order rotated by one position each round"}' >"$OUT/campaign.json"

run_replay() { # $1 base
  AEGIS_TURNLOG="$1.turns" LD_PRELOAD="$SHIM" timeout 600 "${PFX[@]}" pyrogenesis -replay="$REPLAY" >"$1.replay.log" 2>&1
}
run_visual() { # $1 base (gamescope 3.17 segfaults on exit once its child is gone: harmless)
  ( timeout $((VIS + 10)) "${PFX[@]}" gamescope --backend headless -W 1920 -H 1080 -w 1920 -h 1080 -r 144 -- \
    env SDL_VIDEODRIVER=x11 AEGIS_FRAMELOG="$1.frames" LD_PRELOAD="$SHIM" \
    timeout "$VIS" pyrogenesis -conf=adaptivefps.session:144 -autostart=random/mainland -autostart-seed=7 \
      -autostart-aiseed=7 -autostart-players=4 -autostart-ai=1:petra -autostart-ai=2:petra \
      -autostart-ai=3:petra -autostart-ai=4:petra -autostart-player=-1 -autostart-speed=2 \
      -autostart-disable-replay -nosound >"$1.visual.log" 2>&1; true ) 2>/dev/null
  pkill -x gamescope 2>/dev/null; true
}
cd "$OUT/raw" || exit 1 # pyrogenesis writes profile.txt / profile2.jsonp to its cwd
for rep in $(seq 1 "$REPS"); do
  k=$(( (rep - 1) % ${#SL[@]} )); ORDER=("${SL[@]:k}" "${SL[@]:0:k}")
  for s in "${ORDER[@]}"; do
    tag="r$rep-$s"; echo "== round $rep: $s"
    start_sched "$s" "$tag" || { stop_sched "$s"; exit 1; }
    PFX=(); [[ "$s" != eevdf ]] && ! ((SWITCH_ALL)) && PFX=(chrt -e 0)
    for r in "${RL[@]}"; do
      base="$OUT/raw/$tag-$r"
      bg_start "$r" "$base"
      for t in "${TL[@]}"; do
        "run_$t" "$base"; rc=$?
        jq -nc --arg sched "$s" --argjson rep "$rep" --arg sc "$r" --arg test "$t" --arg base "$base" --argjson rc "$rc" \
          '{sched:$sched, rep:$rep, scenario:$sc, test:$test, base:$base, rc:$rc}' >>"$OUT/runs.jsonl"
        echo "   $r $t done (rc=$rc)"
      done
      bg_stop "$r"
    done
    [[ "$s" == aegis* ]] && cp /run/aegis-sched/stats.json "$OUT/raw/$tag.aegis-stats.json" 2>/dev/null
    stop_sched "$s"
    scx_exit_check "$s" "$OUT/raw/$tag.loader.log" "$OUT/ejections.txt"
  done
done
echo "done: $OUT"
