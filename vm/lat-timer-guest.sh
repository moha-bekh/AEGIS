#!/bin/sh
# Aegis --lat-timer-us A/B — guest side (docs/lat-timer.md). Run by distroproof as root in a
# disposable VM. Partial mode only. For REPS repetitions (outer loop, configurations
# interleaved so that slow drift of the host spreads over all of them), runs:
#   eevdf      no BPF scheduler
#   p08v       aegis-sched start --policy adaptive --no-class-slices --fast-select --victim-local
#   p08v-tNNN  ... --lat-timer-us NNN  (for NNN in TIMERS)
# and, for each, the scenarios of vm/guest-run.sh:
#   S1-load{0,N,2N}  wakeup-probe --period 1ms --jitter 1ms + 0 / N / 2N CPU hogs
#   S2               synth-load interactive --threads 8 + N CPU hogs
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
DUR=${AEGIS_VM_DUR:-$(cat "$W/.dur" 2>/dev/null || echo 6)}
REPS=$(cat "$W/.reps" 2>/dev/null || echo 3)
TIMERS=$(cat "$W/.timers" 2>/dev/null || echo "250 500")
STATE=/sys/kernel/sched_ext/state
P08V="--profile p04 --policy adaptive --no-class-slices --fast-select --victim-local"
mkdir -p "$R" "$RD"
STATUS=$O/status.tsv
: >"$STATUS"
log() { echo "[guest $(date +%H:%M:%S)] $*"; }
grep -qw hypervisor /proc/cpuinfo || { echo "no 'hypervisor' CPU flag: refusing" >&2; exit 3; }
[ "$(id -u)" = 0 ] || { echo "must run as root (in the VM)" >&2; exit 3; }
N=$(nproc)
H2=$((2 * N))
kcfg() {
    v=""
    [ -r /proc/config.gz ] && v=$(zcat /proc/config.gz 2>/dev/null | grep -E "^($1=|# $1 is not set)" | head -1)
    if [ -z "$v" ]; then
        for f in "/boot/config-$(uname -r)" "/lib/modules/$(uname -r)/config" "/usr/lib/modules/$(uname -r)/config"; do
            [ -r "$f" ] && { v=$(grep -E "^($1=|# $1 is not set)" "$f" | head -1); break; }
        done
    fi
    case "$v" in "") echo unknown ;; "# "*) echo n ;; *) echo "${v#*=}" ;; esac
}
HOG=synth
command -v stress-ng >/dev/null 2>&1 && HOG=stress-ng
{
    echo "target=${DP_TARGET:-?}"
    echo "kernel=$(uname -r)"
    echo "kernel_version=$(uname -v)"
    echo "nproc=$N"
    echo "hz_tick=$(kcfg CONFIG_HZ)"
    echo "hz_periodic=$(kcfg CONFIG_HZ_PERIODIC) no_hz_idle=$(kcfg CONFIG_NO_HZ_IDLE) no_hz_full=$(kcfg CONFIG_NO_HZ_FULL)"
    echo "high_res_timers=$(kcfg CONFIG_HIGH_RES_TIMERS)"
    echo "clocksource=$(cat /sys/devices/system/clocksource/clocksource0/current_clocksource 2>/dev/null)"
    echo "clockevent=$(grep -m1 'Clock Event Device' /proc/timer_list 2>/dev/null | sed 's/.*: //')"
    echo "hog_tool=$HOG"
    echo "duration_s=$DUR reps=$REPS timers=$TIMERS"
} >"$O/facts.env"
cat "$O/facts.env"
[ -d /sys/kernel/sched_ext ] || { log "no sched_ext"; exit 1; }

LPID=""
loader_alive() { [ -n "$LPID" ] && kill -0 "$LPID" 2>/dev/null; }
st() { cat $STATE 2>/dev/null || echo absent; }
start_aegis() { # start_aegis <tag> <flags...>
    tag=$1; shift
    "$A" start "$@" --duration 900 --run-dir "$RD" >"$R/$tag.loader.log" 2>&1 &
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
}
cleanup() { loader_alive && { "$A" stop --run-dir "$RD" >/dev/null 2>&1 || kill -KILL "$LPID" 2>/dev/null; }
            echo "sched_ext_state_end=$(st)" >>"$O/facts.env"; }
trap cleanup EXIT
trap 'exit 130' INT TERM

HPID=""
hogs() {
    n=$1; base=$2; shift 2
    if [ "$HOG" = stress-ng ]; then
        "$@" stress-ng --cpu "$n" --timeout "$((DUR + 2))s" --metrics --yaml "$base.stress.yaml" -q \
            >/dev/null 2>"$base.hog.err" &
    else
        "$@" "$S" cpu-burn --threads "$n" --duration "$((DUR + 2))s" --label "$(basename "$base")-hogs" \
            >"$base.hog.json" 2>"$base.hog.err" &
    fi
    HPID=$!
    sleep 1
}
scenarios() {
    tag=$1; shift
    for load in 0 "$N" "$H2"; do
        base=$R/$tag-S1-load$load; HPID=""
        [ "$load" -gt 0 ] && hogs "$load" "$base" "$@"
        "$@" "$P" --duration "${DUR}s" --period 1ms --jitter 1ms --seed 1 --label "$tag-S1-$load" \
            >"$base.probe.json" 2>"$base.probe.err"
        [ -n "$HPID" ] && wait "$HPID"
    done
    base=$R/$tag-S2
    hogs "$N" "$base" "$@"
    "$@" "$S" interactive --threads 8 --duration "${DUR}s" --seed 1 --label "$tag-S2" \
        >"$base.synth.json" 2>"$base.synth.err"
    wait "$HPID"
}
record() { printf '%s\t%s\t%s\n' "$@" >>"$STATUS"; log "status: $*"; }

rep=1
while [ $rep -le "$REPS" ]; do
    for c in eevdf p08v $(for t in $TIMERS; do echo "p08v-t$t"; done); do
        tag=$c-r$rep
        case $c in
            eevdf) log "$tag"; scenarios "$tag"; record "$tag" eevdf ok; continue ;;
            p08v) FLAGS=$P08V ;;
            p08v-t*) FLAGS="$P08V --lat-timer-us ${c#p08v-t}" ;;
        esac
        [ "$(st)" = disabled ] || { log "state $(st) before $tag"; exit 1; }
        log "$tag: start ($FLAGS)"
        # shellcheck disable=SC2086
        if start_aegis "$tag" $FLAGS; then
            scenarios "$tag" "$A" run --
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
