#!/bin/sh
# Aegis Phase 14 (--autotune) — guest side (docs/phase-14.md). Run by distroproof as root in a
# disposable VM. Partial mode only. For REPS repetitions (outer loop, configurations
# interleaved), each configuration runs ONE scheduler instance over a phased sequence:
#   S2   N CPU hogs + synth-load interactive --threads 8          (interactive + throughput)
#   PP   synth-load pingpong --threads 2N                          (IPC, hackbench-like)
#   RPC  synth-load rpc --clients 24 --servers 4 --req-us 20        (client/server)
#   OV   2N CPU hogs                                               (overload)
# each with wakeup-probe (1 ms period, 1 ms jitter). Configurations (CONFIGS):
#   eevdf, p10 (lat_timer 250 us, clamp_head 30), p10t1000 (lat_timer 1000 us), p10c0 (clamp 0),
#   p14obs / p14hill / p14bandit / p14ctx (P10 + --autotune observe/hill/bandit/ctx).
# Measured tasks and hogs are SCHED_EXT under Aegis (aegis-sched run --).
set -u
W=$(pwd)
B=$W/build/bin
A=$B/aegis-sched
P=$B/wakeup-probe
S=$B/synth-load
O=$W/out
R=$O/raw
RD=/run/aegis-vm
PH=$(cat "$W/.phase_s" 2>/dev/null || echo 30)
REPS=$(cat "$W/.reps" 2>/dev/null || echo 3)
CONFIGS=$(cat "$W/.configs" 2>/dev/null || echo "eevdf p10 p10t1000 p14hill p14bandit")
WIN=$(cat "$W/.window" 2>/dev/null || echo 3)
STATE=/sys/kernel/sched_ext/state
P10="--profile p04 --policy adaptive --no-class-slices --fast-select --victim-local"
mkdir -p "$R" "$RD"
STATUS=$O/status.tsv
PHASES=$O/phases.tsv
: >"$STATUS"; : >"$PHASES"
log() { echo "[guest $(date +%H:%M:%S)] $*"; }
grep -qw hypervisor /proc/cpuinfo || { echo "no 'hypervisor' CPU flag: refusing" >&2; exit 3; }
[ "$(id -u)" = 0 ] || { echo "must run as root (in the VM)" >&2; exit 3; }
N=$(nproc)
H2=$((2 * N))
PD=$((PH - 2))
HOG=synth
command -v stress-ng >/dev/null 2>&1 && HOG=stress-ng
{
    echo "target=${DP_TARGET:-?}"
    echo "kernel=$(uname -r)"
    echo "nproc=$N"
    echo "hog_tool=$HOG"
    echo "phase_s=$PH reps=$REPS window=$WIN configs=$CONFIGS"
} >"$O/facts.env"
cat "$O/facts.env"
[ -d /sys/kernel/sched_ext ] || { log "no sched_ext"; exit 1; }
# hot-path cost per BPF program (prog_stats.json), only when asked (adds its own overhead)
if [ -f "$W/.bpfstats" ]; then
    sysctl -q kernel.bpf_stats_enabled=1 && echo "bpf_stats=1" >>"$O/facts.env"
fi

LPID=""
loader_alive() { [ -n "$LPID" ] && kill -0 "$LPID" 2>/dev/null; }
st() { cat $STATE 2>/dev/null || echo absent; }
start_aegis() { # start_aegis <tag> <flags...>
    tag=$1; shift
    "$A" start "$@" --duration $((4 * PH + 300)) --run-dir "$RD" >"$R/$tag.loader.log" 2>&1 &
    LPID=$!
    i=0
    while [ $i -lt 100 ]; do
        [ "$(st)" = enabled ] && loader_alive && return 0
        loader_alive || break
        sleep 0.2; i=$((i + 1))
    done
    return 1
}
stop_aegis() {
    tag=$1
    if loader_alive; then
        "$A" stop --run-dir "$RD" >"$R/$tag.stop.log" 2>&1 || {
            kill -INT "$LPID" 2>/dev/null; sleep 3; loader_alive && kill -KILL "$LPID" 2>/dev/null; }
    fi
    [ -n "$LPID" ] && wait "$LPID" 2>/dev/null
    LPID=""
    i=0
    while [ $i -lt 50 ] && [ "$(st)" != disabled ]; do sleep 0.2; i=$((i + 1)); done
    cp "$RD/stats.json" "$R/$tag.aegis-stats.json" 2>/dev/null
    cp "$RD/autotune.jsonl" "$R/$tag.autotune.jsonl" 2>/dev/null
    cp "$RD/prog_stats.json" "$R/$tag.prog_stats.json" 2>/dev/null
    rm -f "$RD/autotune.jsonl" "$RD/prog_stats.json"
}
cleanup() { loader_alive && { "$A" stop --run-dir "$RD" >/dev/null 2>&1 || kill -KILL "$LPID" 2>/dev/null; }
            echo "sched_ext_state_end=$(st)" >>"$O/facts.env"; }
trap cleanup EXIT
trap 'exit 130' INT TERM

HPID=""
hogs() { # hogs <n> <base> <prefix...>
    n=$1; base=$2; shift 2
    if [ "$HOG" = stress-ng ]; then
        "$@" stress-ng --cpu "$n" --timeout "${PH}s" --metrics --yaml "$base.stress.yaml" -q \
            >/dev/null 2>"$base.hog.err" &
    else
        "$@" "$S" cpu-burn --threads "$n" --duration "${PH}s" --label "$(basename "$base")-hogs" \
            >"$base.hog.json" 2>"$base.hog.err" &
    fi
    HPID=$!
}
probe() { "$@" "$P" --duration "${PD}s" --period 1ms --jitter 1ms --seed "$rep" --label "$(basename "$base")" \
            >"$base.probe.json" 2>"$base.probe.err" & PPID_=$!; }
sequence() { # sequence <tag> <prefix...>
    tag=$1; shift
    for ph in S2 PP RPC OV; do
        base=$R/$tag-$ph; t0=$(date +%s.%N)
        case $ph in
            S2) hogs "$N" "$base" "$@"; probe "$@"
                "$@" "$S" interactive --threads 8 --duration "${PD}s" --seed "$rep" --label "$tag-S2" \
                    >"$base.synth.json" 2>"$base.synth.err"
                wait "$HPID" "$PPID_" ;;
            PP) probe "$@"
                "$@" "$S" pingpong --threads "$H2" --duration "${PH}s" --seed "$rep" --label "$tag-PP" \
                    >"$base.synth.json" 2>"$base.synth.err"
                wait "$PPID_" ;;
            RPC) probe "$@"
                "$@" "$S" rpc --clients 24 --servers 4 --req-us 20 --duration "${PH}s" --seed "$rep" \
                    --label "$tag-RPC" >"$base.rpc.json" 2>"$base.rpc.err"
                wait "$PPID_" ;;
            OV) hogs "$H2" "$base" "$@"; probe "$@"
                wait "$HPID" "$PPID_" ;;
        esac
        printf '%s\t%s\t%s\t%s\n' "$tag" "$ph" "$t0" "$(date +%s.%N)" >>"$PHASES"
    done
}
record() { printf '%s\t%s\t%s\n' "$@" >>"$STATUS"; log "status: $*"; }

rep=1
while [ $rep -le "$REPS" ]; do
    for c in $CONFIGS; do
        tag=$c-r$rep
        case $c in
            eevdf) log "$tag"; sequence "$tag"; record "$tag" eevdf ok; continue ;;
            p10) FLAGS="$P10 --lat-timer-us 250 --clamp-head-pm 30" ;;
            p10t1000) FLAGS="$P10 --lat-timer-us 1000 --clamp-head-pm 30" ;;
            p10c0) FLAGS="$P10 --lat-timer-us 250 --clamp-head-pm 0" ;;
            p14obs) FLAGS="$P10 --lat-timer-us 250 --clamp-head-pm 30 --autotune observe --autotune-window $WIN" ;;
            p14hill) FLAGS="$P10 --lat-timer-us 250 --clamp-head-pm 30 --autotune hill --autotune-window $WIN" ;;
            p14bandit) FLAGS="$P10 --lat-timer-us 250 --clamp-head-pm 30 --autotune bandit --autotune-window $WIN --autotune-seed $rep" ;;
            p14ctx) FLAGS="$P10 --lat-timer-us 250 --clamp-head-pm 30 --autotune ctx --autotune-window $WIN --autotune-seed $rep" ;;
            *) log "unknown config $c"; continue ;;
        esac
        [ "$(st)" = disabled ] || { log "state $(st) before $tag"; exit 1; }
        log "$tag: start ($FLAGS)"
        # shellcheck disable=SC2086
        if start_aegis "$tag" $FLAGS; then
            sequence "$tag" "$A" run --
            alive=no; { [ "$(st)" = enabled ] && loader_alive; } && alive=yes
            stop_aegis "$tag"
            record "$tag" "$c" "ok alive=$alive end=$(st)"
        else
            stop_aegis "$tag"
            record "$tag" "$c" "fail end=$(st)"
            tail -5 "$R/$tag.loader.log" | sed "s/^/[$tag loader] /"
        fi
        [ "$(st)" = disabled ] || { log "!! state $(st) after $tag"; exit 1; }
    done
    rep=$((rep + 1))
done
log "done; sched_ext state $(st)"
