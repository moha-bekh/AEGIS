#!/usr/bin/env bash
# Aegis — GAMING-01: a game engine's frame pipeline (synth-load game) alone and beside the
# background work a gamer runs (docs/gaming-roadmap.md).
#
#   benchmarks/scripts/gaming01.sh [--reps 3] [--scheds eevdf,aegis,scx-lavd] [--only G1,...]
#                                  [--duration 15] [--fps 144] [--switch-all] [--dry-run]
#
# Scenarios (N = nproc):
#   G1 the game alone              G2 + N/2 CPU hogs           G3 + N CPU hogs
#   G4 + kernel build -j N         G5 + x264 encode, 4 threads ("streaming while playing")
#   G6 + 2N CPU hogs
# Configurations: eevdf, aegis (default), aegis-x ($AEGIS_X), scx-NAME (third_party/scx, partial
# for lavd/rusty/rustland; others need --switch-all). In partial mode the game and its background
# work run in SCHED_EXT (chrt -e 0). Order rotated each round.
# Per run: RAW/TAG-Gx.game.json (frames, FPS, 1% low, stutters, frame time, input-to-present,
# fork-join wall time, audio misses) and the background's own output.
set -uo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
A="$ROOT/target/release/aegis-sched"; SYN="$ROOT/target/release/synth-load"
source "$ROOT/benchmarks/scripts/lib/scx.sh"
APPS="$HOME/.cache/aegis/apps"; KSRC="$APPS/linux-7.2.11"; KOBJ="$HOME/.cache/aegis/kbuild"
REPS=3; SCHEDS="eevdf,aegis,scx-lavd"; ONLY="G1,G2,G3,G4,G5,G6"; DUR=15; FPS=144; DRY=0
while [[ $# -gt 0 ]]; do
  case "$1" in
    --reps) REPS="$2"; shift 2 ;; --scheds) SCHEDS="$2"; shift 2 ;; --only) ONLY="$2"; shift 2 ;;
    --duration) DUR="$2"; shift 2 ;; --fps) FPS="$2"; shift 2 ;;
    --switch-all) SWITCH_ALL=1; shift ;; --dry-run) DRY=1; shift ;;
    -h|--help) sed -n '2,17p' "$0"; exit 0 ;; *) echo "unknown argument $1" >&2; exit 2 ;;
  esac
done
N=$(nproc)
[[ "$DUR" =~ ^[0-9]+$ ]] && ((DUR >= 5 && DUR <= 300)) || { echo "--duration 5..300" >&2; exit 2; }
"$SYN" game --help 2>&1 | grep -q 'synth-load game' || { echo "synth-load has no game mode (rebuild)" >&2; exit 1; }
for t in stress-ng ffmpeg jq; do command -v "$t" >/dev/null || { echo "missing tool $t" >&2; exit 1; }; done
scx_mode_init
IFS=, read -ra SL <<<"$SCHEDS"; IFS=, read -ra RL <<<"$ONLY"
for s in "${SL[@]}"; do
  case "$s" in eevdf|aegis|aegis-x|aegis-y) ;; scx-*) scx_check "$s" ;; *) echo "unknown scheduler $s" >&2; exit 2 ;; esac
done
for r in "${RL[@]}"; do [[ "$r" =~ ^G[1-6]$ ]] || { echo "unknown scenario $r" >&2; exit 2; }; done
[[ " ${RL[*]} " == *" G4 "* ]] && [[ ! -e "$KSRC/Makefile" ]] && { echo "G4 needs $KSRC (phase09.sh --prepare)" >&2; exit 1; }
if ((DRY)); then echo "dry run OK: scheds=${SL[*]} scenarios=${RL[*]} reps=$REPS duration=${DUR}s fps=$FPS switch_all=$SWITCH_ALL"; exit 0; fi
[[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { echo "sched_ext not disabled" >&2; exit 1; }

OUT="$ROOT/benchmarks/results/$(date -u +%Y%m%dT%H%M%SZ)-gaming01"; mkdir -p "$OUT/raw"
SPID=""
start_sched() { # $1 sched $2 tag
  case "$1" in
    eevdf) return 0 ;;
    aegis) sudo -n "$A" start "${SWA[@]}" --duration 3600 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    aegis-x) read -ra XA <<<"${AEGIS_X:-}"; sudo -n "$A" start "${SWA[@]}" "${XA[@]}" --duration 3600 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    aegis-y) read -ra YA <<<"${AEGIS_Y:-}"; sudo -n "$A" start "${SWA[@]}" "${YA[@]}" --duration 3600 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    scx-*) scx_start "$1" "$OUT/raw/$2.loader.log" 3600 ;;
  esac
  for _ in $(seq 100); do [[ "$(cat /sys/kernel/sched_ext/state)" == enabled ]] && return 0; sleep 0.1; done
  echo "scheduler $1 did not enable" >&2; return 1
}
stop_sched() {
  case "$1" in eevdf) ;; aegis|aegis-x|aegis-y) sudo -n "$A" stop >/dev/null 2>&1 ;; scx-*) scx_stop "$1" ;; esac
  [[ -n "$SPID" ]] && wait "$SPID" 2>/dev/null; SPID=""
  for _ in $(seq 50); do [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] && return 0; sleep 0.1; done
  sudo -n "$ROOT/scripts/recover.sh" --apply >/dev/null 2>&1
}
cleanup() {
  [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { sudo -n "$A" stop >/dev/null 2>&1; scx_cleanup; sleep 1; sudo -n "$ROOT/scripts/recover.sh" --apply >/dev/null 2>&1; }
  pkill -x stress-ng 2>/dev/null; pkill -f "make -s -C $KSRC" 2>/dev/null; true
}
trap cleanup EXIT
trap 'echo interrupted; exit 130' INT TERM

jq -n --arg c "$(git -C "$ROOT" rev-parse HEAD)" --arg scheds "$SCHEDS" --arg only "$ONLY" \
   --argjson reps "$REPS" --argjson n "$N" --argjson dur "$DUR" --argjson fps "$FPS" --argjson swa "$SWITCH_ALL" \
   '{schema:"aegis.gaming01/v1", aegis_x:($ENV.AEGIS_X // ""), aegis_y:($ENV.AEGIS_Y // ""), commit:$c, schedulers:($scheds|split(",")),
     scenarios:($only|split(",")), reps:$reps, nproc:$n, duration_s:$dur, fps:$fps, switch_all:($swa==1),
     order:"scheduler order rotated by one position each round"}' >"$OUT/campaign.json"

game() { # $1 base $2 label
  "${PFX[@]}" "$SYN" game --fps "$FPS" --duration "${DUR}s" --seed "$rep" --label "$2" >"$1.game.json" 2>"$1.game.err"
}
for rep in $(seq 1 "$REPS"); do
  k=$(( (rep - 1) % ${#SL[@]} )); ORDER=("${SL[@]:k}" "${SL[@]:0:k}")
  for s in "${ORDER[@]}"; do
    tag="r$rep-$s"; echo "== round $rep: $s"
    start_sched "$s" "$tag" || { stop_sched "$s"; exit 1; }
    PFX=(); [[ "$s" != eevdf ]] && ! ((SWITCH_ALL)) && PFX=(chrt -e 0)
    for r in "${RL[@]}"; do
      base="$OUT/raw/$tag-$r"; bp=""
      case "$r" in
        G2|G3|G6) h=$N; [[ $r == G2 ]] && h=$((N / 2)); [[ $r == G6 ]] && h=$((2 * N))
          "${PFX[@]}" stress-ng --cpu "$h" --timeout $((DUR + 4))s --metrics-brief --yaml "$base.stress.yaml" >/dev/null 2>&1 & bp=$! ;;
        G4) rm -rf "$KOBJ/kernel" "$KOBJ/mm" "$KOBJ/fs"
          ( "${PFX[@]}" make -s -C "$KSRC" O="$KOBJ" -j"$N" kernel/ mm/ fs/ >"$base.make.log" 2>&1 ) & bp=$! ;;
        G5) ( "${PFX[@]}" ffmpeg -nostdin -y -re -threads 4 -f lavfi -i testsrc2=size=1920x1080:rate=60 \
                -t $((DUR + 4)) -c:v libx264 -preset veryfast -f null - >"$base.ffmpeg.log" 2>&1 ) & bp=$! ;;
      esac
      [[ -n "$bp" ]] && sleep 2
      game "$base" "$tag-$r"; rc=$?
      [[ -n "$bp" ]] && { [[ $r == G4 ]] && pkill -f "make -s -C $KSRC" 2>/dev/null; wait "$bp" 2>/dev/null; }
      jq -nc --arg sched "$s" --argjson rep "$rep" --arg sc "$r" --arg base "$base" --argjson rc "$rc" \
        '{sched:$sched, rep:$rep, scenario:$sc, base:$base, rc:$rc}' >>"$OUT/runs.jsonl"
      echo "   $r done (rc=$rc)"
    done
    [[ "$s" == aegis* ]] && cp /run/aegis-sched/stats.json "$OUT/raw/$tag.aegis-stats.json" 2>/dev/null
    stop_sched "$s"
    scx_exit_check "$s" "$OUT/raw/$tag.loader.log" "$OUT/ejections.txt"
  done
done
echo "done: $OUT"
