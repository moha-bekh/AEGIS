#!/bin/sh
# Aegis — NixOS 6.12 S2 regression diagnosis (docs/nixos-6.12.md). Guest side, run by
# distroproof (vm/diag-nixos.toml) as root inside a disposable VM. POSIX sh.
#
# S2 = synth-load interactive --threads 8 + N synth-load cpu-burn hogs (same as guest-run.sh,
# hogs forced to synth-load on every target so targets are comparable). Configurations (list in
# .diag-cfgs, default "eevdf p04 p04-nopreempt p04-notick simple1ms"), each repeated REPS times:
#   eevdf            no BPF scheduler
#   p04              --policy adaptive (default P04), partial
#   p04-nopreempt    + --no-preempt          p04-notick  + --no-tick-bound
#   simple1ms        --policy simple --slice-us 1000
#   p08v             P08v flags, partial     p04-sa / p08v-sa  same in switch-all (VM only)
# In partial mode the measured tasks are SCHED_EXT via `aegis-sched run`. One extra traced run
# per config of .diag-traced (default "eevdf p04"): ftrace (sched_waking/wakeup/switch/
# migrate_task, hrtimer_expire_entry) during S2, raw in diag-out/trace-<cfg>-traced.txt, plus
# the aegis taskwin trace. Binaries: build/bin, or the directory named in .diag-bin.
set -u
W=$(pwd)
B=$W/$(cat "$W/.diag-bin" 2>/dev/null || echo build/bin)
A=$B/aegis-sched
S=$B/synth-load
O=$W/diag-out
RD=/run/aegis-diag
DUR=${DIAG_DUR:-6}
REPS=${DIAG_REPS:-3}
CFGS=$(cat "$W/.diag-cfgs" 2>/dev/null || echo "eevdf p04 p04-nopreempt p04-notick simple1ms")
TRACED=$(cat "$W/.diag-traced" 2>/dev/null || echo "eevdf p04")
STATE=/sys/kernel/sched_ext/state
mkdir -p "$O" "$RD"
grep -qw hypervisor /proc/cpuinfo || { echo "not a VM: refusing" >&2; exit 3; }
[ "$(id -u)" = 0 ] || exit 3
N=$(nproc)
st() { cat $STATE 2>/dev/null || echo absent; }
log() { echo "[diag $(date +%H:%M:%S)] $*"; }

# ---- facts
T=/sys/kernel/tracing
[ -d $T/events ] || mount -t tracefs nodev $T 2>/dev/null
[ -d /sys/kernel/debug/sched ] || mount -t debugfs nodev /sys/kernel/debug 2>/dev/null
{
    echo "kernel=$(uname -r)"
    echo "kernel_version=$(uname -v)"
    echo "cmdline=$(cat /proc/cmdline)"
    echo "nproc=$N"
    echo "preempt_dynamic=$(cat /sys/kernel/debug/sched/preempt 2>/dev/null || echo ?)"
    echo "clocksource=$(cat /sys/devices/system/clocksource/clocksource0/current_clocksource 2>/dev/null)"
    echo "sched_ext_ops=$(cat /sys/kernel/sched_ext/root/ops 2>/dev/null)"
    echo "tracefs=$([ -d $T/events ] && echo yes || echo no)"
    for o in CONFIG_HZ CONFIG_NO_HZ_FULL CONFIG_NO_HZ_IDLE CONFIG_PREEMPT_DYNAMIC CONFIG_PREEMPT \
             CONFIG_PREEMPT_VOLUNTARY CONFIG_PREEMPT_NONE CONFIG_PREEMPT_LAZY CONFIG_SCHED_CORE \
             CONFIG_SCHED_CLASS_EXT CONFIG_HIGH_RES_TIMERS CONFIG_PARAVIRT CONFIG_KVM_GUEST; do
        v=$(zcat /proc/config.gz 2>/dev/null | grep -E "^($o=|# $o is not set)" | head -1)
        [ -z "$v" ] && [ -r /boot/config-"$(uname -r)" ] && v=$(grep -E "^($o=|# $o is not set)" /boot/config-"$(uname -r)" | head -1)
        echo "cfg_$o=${v:-unknown}"
    done
} >"$O/facts.env"
cat "$O/facts.env"

LPID=""
start_aegis() { # start_aegis <tag> <flags...>
    tag=$1; shift
    AEGIS_ALLOW_SWITCH_ALL=vm "$A" start "$@" --duration 600 --run-dir "$RD" >"$O/$tag.loader.log" 2>&1 &
    LPID=$!
    i=0
    while [ $i -lt 100 ]; do
        [ "$(st)" = enabled ] && return 0
        kill -0 "$LPID" 2>/dev/null || return 1
        sleep 0.2; i=$((i + 1))
    done
    return 1
}
stop_aegis() {
    tag=$1
    [ -n "$LPID" ] && { "$A" stop --run-dir "$RD" >/dev/null 2>&1 || kill -KILL "$LPID"; wait "$LPID" 2>/dev/null; }
    LPID=""
    i=0; while [ $i -lt 50 ] && [ "$(st)" != disabled ]; do sleep 0.2; i=$((i + 1)); done
    cp "$RD/stats.json" "$O/$tag.aegis-stats.json" 2>/dev/null
}
trap '[ -n "$LPID" ] && kill -KILL "$LPID" 2>/dev/null' EXIT

trace_on() {
    echo 0 >$T/tracing_on; echo >$T/trace
    echo 16384 >$T/buffer_size_kb
    echo mono >$T/trace_clock 2>/dev/null
    for e in sched/sched_waking sched/sched_wakeup sched/sched_switch sched/sched_migrate_task \
             timer/hrtimer_expire_entry; do echo 1 >$T/events/$e/enable; done
    echo 1 >$T/tracing_on
}
trace_off() { # trace_off <file>
    echo 0 >$T/tracing_on
    cat $T/trace >"$1"
    echo 0 >$T/events/enable; echo >$T/trace
}

s2() { # s2 <base> [prefix...]
    base=$1; shift
    "$@" "$S" cpu-burn --threads "$N" --duration "$((DUR + 2))s" --label hogs >"$base.hog.json" 2>"$base.hog.err" &
    hp=$!
    sleep 1
    "$@" "$S" interactive --threads 8 --duration "${DUR}s" --seed 1 --label "$(basename "$base")" \
        >"$base.synth.json" 2>"$base.synth.err"
    wait $hp
}

flags_of() {
    case $1 in
        p04) echo "--profile p04 --policy adaptive" ;;
        p04-nopreempt) echo "--profile p04 --policy adaptive --no-preempt" ;;
        p04-notick) echo "--profile p04 --policy adaptive --no-tick-bound" ;;
        simple1ms) echo "--policy simple --slice-us 1000" ;;
        p08v) echo "--profile p04 --policy adaptive --no-class-slices --fast-select --victim-local" ;;
        p04-sa) echo "--profile p04 --policy adaptive --switch-all" ;;
        p08v-sa) echo "--profile p04 --policy adaptive --no-class-slices --fast-select --victim-local --switch-all" ;;
    esac
}

run_cfg() { # run_cfg <cfg> <tag> <traced 0|1>
    cfg=$1; tag=$2; tr=$3
    if [ "$cfg" = eevdf ]; then
        [ "$tr" = 1 ] && trace_on
        s2 "$O/$tag"
        [ "$tr" = 1 ] && trace_off "$O/trace-$tag.txt"
        return
    fi
    [ "$(st)" = disabled ] || { log "state $(st) before $tag"; return; }
    extra=""
    [ "$tr" = 1 ] && extra="--trace $O/$tag.taskwin.jsonl"
    # shellcheck disable=SC2046
    if start_aegis "$tag" $(flags_of "$cfg") $extra; then
        [ "$tr" = 1 ] && trace_on
        case $cfg in *-sa) s2 "$O/$tag" ;; *) s2 "$O/$tag" "$A" run -- ;; esac
        [ "$tr" = 1 ] && trace_off "$O/trace-$tag.txt"
    else
        log "$tag: start failed"; tail -3 "$O/$tag.loader.log"
    fi
    stop_aegis "$tag"
}

r=1
while [ $r -le "$REPS" ]; do
    for cfg in $CFGS; do
        log "$cfg rep $r"; run_cfg "$cfg" "$cfg-r$r" 0
    done
    r=$((r + 1))
done
echo "bin=$B" >>"$O/facts.env"; (cd "$B" && sha256sum aegis-sched synth-load) >>"$O/facts.env"
for cfg in $TRACED; do log "$cfg traced"; run_cfg "$cfg" "$cfg-traced" 1; done
log "done; state $(st)"
