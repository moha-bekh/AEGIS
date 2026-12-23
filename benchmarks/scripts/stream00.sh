#!/usr/bin/env bash
# Aegis — STREAM-00: one-PC streaming, a game and a live software encoder on the same machine
# (docs/stream/STREAM-00.md). Reproducer: does EEVDF hurt the game, does Aegis starve the encoder?
#
#   benchmarks/scripts/stream00.sh [--reps 3] [--scheds eevdf,aegis,aegis-x,scx-lavd]
#                                  [--only S1,S2,S3,S4] [--visual-s 60] [--switch-all] [--dry-run]
#
# Game: 0 A.D. live 4-AI game rendered with OpenGL in a headless gamescope, 1080p, cap 144 FPS
# (GAMING-03 visual test, frame times from benchmarks/tools/gameshim.c).
# Encoder: ffmpeg reading a 1080p60 source in real time (-re, looped) and encoding it live with
# libx264, as OBS's x264 path does; the source is prepared once (noisy, so x264 works as on a busy
# game scene). Every 0.5 s ffmpeg's -progress gives frames done and output time: the encoder's lag
# (wall time since start minus output time) and the frames it owes at the end are what OBS would
# show as "skipped frames due to encoding lag".
# Scenarios (N = nproc):
#   E0  encoder alone (x264 veryfast): baseline, must keep up
#   S1  game alone
#   S2  game + live x264 veryfast 6 Mb/s (the common streaming preset)
#   S3  game + live x264 medium 6 Mb/s (quality preset, the reason people use a second PC)
#   S4  S2 + N/2 CPU hogs (browser, chat, a download: the rest of a streamer's desktop)
# Configurations: eevdf, aegis (default), aegis-x ($AEGIS_X, e.g. "--roles FILE"), scx-NAME.
set -uo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
A="$ROOT/target/release/aegis-sched"; SHIM="$ROOT/target/gameshim.so"
SRC="$HOME/.cache/aegis/apps/stream-src-1080p60.mkv"
source "$ROOT/benchmarks/scripts/lib/scx.sh"
REPS=3; SCHEDS="eevdf,aegis,scx-lavd"; ONLY="E0,S1,S2,S3,S4"; VIS=60; DRY=0; BITRATE=6000k
while [[ $# -gt 0 ]]; do
  case "$1" in
    --reps) REPS="$2"; shift 2 ;; --scheds) SCHEDS="$2"; shift 2 ;; --only) ONLY="$2"; shift 2 ;;
    --visual-s) VIS="$2"; shift 2 ;; --switch-all) SWITCH_ALL=1; shift ;; --dry-run) DRY=1; shift ;;
    -h|--help) sed -n '2,24p' "$0"; exit 0 ;; *) echo "unknown argument $1" >&2; exit 2 ;;
  esac
done
N=$(nproc); WARM=15
[[ "$VIS" =~ ^[0-9]+$ ]] && ((VIS >= 30 && VIS <= 300)) || { echo "--visual-s 30..300" >&2; exit 2; }
for t in pyrogenesis gamescope stress-ng jq ffmpeg; do command -v "$t" >/dev/null || { echo "missing tool $t" >&2; exit 1; }; done
[[ "$(ffmpeg -hide_banner -encoders 2>/dev/null)" == *libx264* ]] || { echo "ffmpeg has no libx264" >&2; exit 1; }
scx_mode_init
IFS=, read -ra SL <<<"$SCHEDS"; IFS=, read -ra RL <<<"$ONLY"
for s in "${SL[@]}"; do
  case "$s" in eevdf|aegis|aegis-x) ;; scx-*) scx_check "$s" ;; *) echo "unknown scheduler $s" >&2; exit 2 ;; esac
done
for r in "${RL[@]}"; do [[ "$r" =~ ^(E0|S[1-4])$ ]] || { echo "unknown scenario $r" >&2; exit 2; }; done
if ((DRY)); then echo "dry run OK: scheds=${SL[*]} scenarios=${RL[*]} reps=$REPS visual=${VIS}s switch_all=$SWITCH_ALL"; exit 0; fi
[[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { echo "sched_ext not disabled" >&2; exit 1; }
cc -O2 -Wall -shared -fPIC -o "$SHIM" "$ROOT/benchmarks/tools/gameshim.c" -ldl || exit 1
if [[ ! -s "$SRC" ]]; then  # 20 s of 1080p60 test pattern with temporal noise, near-lossless (cheap to decode)
  mkdir -p "$(dirname "$SRC")"
  ffmpeg -nostdin -hide_banner -loglevel error -f lavfi -i "testsrc2=s=1920x1080:r=60,noise=alls=24:allf=t+u" \
    -t 20 -c:v libx264 -preset ultrafast -qp 8 -pix_fmt yuv420p "$SRC.tmp.mkv" && mv "$SRC.tmp.mkv" "$SRC" || exit 1
fi

OUT="$ROOT/benchmarks/results/$(date -u +%Y%m%dT%H%M%SZ)-stream00"; mkdir -p "$OUT/raw"
SPID=""; BGPID=""; ENCPID=""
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
enc_start() { # $1 preset $2 base $3 seconds
  date +%s.%N >"$2.enc.t0"
  timeout -s INT "$3" "${PFX[@]}" ffmpeg -nostdin -hide_banner -loglevel error -stream_loop -1 -re -i "$SRC" \
    -an -c:v libx264 -preset "$1" -tune zerolatency -b:v "$BITRATE" -maxrate "$BITRATE" -bufsize 12000k -g 120 \
    -stats_period 0.5 -progress "$2.enc.progress" -f null - >"$2.enc.log" 2>&1 & ENCPID=$!
}
enc_wait() { [[ -n "$ENCPID" ]] && wait "$ENCPID" 2>/dev/null; ENCPID=""; date +%s.%N >"$1.enc.t1"; }
bg_start() { # $1 scenario $2 base
  BGPID=""
  if [[ $1 == S4 ]]; then
    "${PFX[@]}" stress-ng --cpu $((N / 2)) --timeout 900s --metrics-brief --yaml "$2.stress.yaml" >/dev/null 2>&1 & BGPID=$!
    sleep 2
  fi
}
bg_stop() { [[ -n "$BGPID" ]] && { kill -INT "$BGPID" 2>/dev/null; wait "$BGPID" 2>/dev/null; }; BGPID=""; }
cleanup() {
  [[ -n "$BGPID" ]] && kill "$BGPID" 2>/dev/null; [[ -n "$ENCPID" ]] && kill "$ENCPID" 2>/dev/null
  pkill -x stress-ng 2>/dev/null; pkill -x pyrogenesis 2>/dev/null; pkill -x gamescope 2>/dev/null
  [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { sudo -n "$A" stop >/dev/null 2>&1; scx_cleanup; sleep 1; sudo -n "$ROOT/scripts/recover.sh" --apply >/dev/null 2>&1; }
  true
}
trap cleanup EXIT
trap 'echo interrupted; exit 130' INT TERM

jq -n --arg c "$(git -C "$ROOT" rev-parse HEAD)" --arg scheds "$SCHEDS" --arg only "$ONLY" \
   --arg game "$(pacman -Q 0ad 2>/dev/null)" --arg ff "$(ffmpeg -version | head -1)" \
   --argjson reps "$REPS" --argjson n "$N" --argjson vis "$VIS" --argjson warm "$WARM" --argjson swa "$SWITCH_ALL" --arg br "$BITRATE" \
   '{schema:"aegis.stream00/v1", aegis_x:($ENV.AEGIS_X // ""), commit:$c, game:$game, ffmpeg:$ff,
     schedulers:($scheds|split(",")), scenarios:($only|split(",")), reps:$reps, nproc:$n, visual_s:$vis,
     visual_warmup_s:$warm, encoder:{codec:"libx264", tune:"zerolatency", bitrate:$br, fps:60, size:"1920x1080",
     presets:{S2:"veryfast", S3:"medium", S4:"veryfast", E0:"veryfast"}},
     switch_all:($swa==1), order:"scheduler order rotated by one position each round"}' >"$OUT/campaign.json"

run_game() { # $1 base
  ( timeout $((VIS + 10)) "${PFX[@]}" gamescope --backend headless -W 1920 -H 1080 -w 1920 -h 1080 -r 144 -- \
    env SDL_VIDEODRIVER=x11 AEGIS_FRAMELOG="$1.frames" LD_PRELOAD="$SHIM" \
    timeout "$VIS" pyrogenesis -conf=adaptivefps.session:144 -autostart=random/mainland -autostart-seed=7 \
      -autostart-aiseed=7 -autostart-players=4 -autostart-ai=1:petra -autostart-ai=2:petra \
      -autostart-ai=3:petra -autostart-ai=4:petra -autostart-player=-1 -autostart-speed=2 \
      -autostart-disable-replay -nosound >"$1.visual.log" 2>&1; true ) 2>/dev/null
  pkill -x gamescope 2>/dev/null; true
}
cd "$OUT/raw" || exit 1
for rep in $(seq 1 "$REPS"); do
  k=$(( (rep - 1) % ${#SL[@]} )); ORDER=("${SL[@]:k}" "${SL[@]:0:k}")
  for s in "${ORDER[@]}"; do
    tag="r$rep-$s"; echo "== round $rep: $s"
    start_sched "$s" "$tag" || { stop_sched "$s"; exit 1; }
    PFX=(); [[ "$s" != eevdf ]] && ! ((SWITCH_ALL)) && PFX=(chrt -e 0)
    for r in "${RL[@]}"; do
      base="$OUT/raw/$tag-$r"
      bg_start "$r" "$base"
      case "$r" in
        E0) enc_start veryfast "$base" "$VIS"; enc_wait "$base" ;;
        S1) run_game "$base" ;;
        S2|S4) enc_start veryfast "$base" $((VIS + 5)); run_game "$base"; enc_wait "$base" ;;
        S3) enc_start medium "$base" $((VIS + 5)); run_game "$base"; enc_wait "$base" ;;
      esac
      bg_stop
      jq -nc --arg sched "$s" --argjson rep "$rep" --arg sc "$r" --arg base "$base" \
        '{sched:$sched, rep:$rep, scenario:$sc, base:$base}' >>"$OUT/runs.jsonl"
      echo "   $r done"
    done
    [[ "$s" == aegis* ]] && cp /run/aegis-sched/stats.json "$OUT/raw/$tag.aegis-stats.json" 2>/dev/null
    stop_sched "$s"
    scx_exit_check "$s" "$OUT/raw/$tag.loader.log" "$OUT/ejections.txt"
  done
done
python3 "$ROOT/benchmarks/scripts/stream00-report.py" "$OUT" >"$OUT/report.md" 2>"$OUT/report.err" || true
echo "done: $OUT"
