#!/bin/sh
# Phase 35: classic policies (scx-textbook) vs EEVDF / CFS (the guest's own kernel) vs Aegis, in a
# disposable distroproof guest. Never run on the host. Configs from .tb-configs:
#   native     the guest kernel's own fair class (EEVDF on >= 6.6, CFS before)
#   aegis      aegis-sched start (binary default), partial mode
#   tb-<name>  scx-textbook --policy <name>, partial mode
# Scenarios: S1 probe + 2N hogs | S2 8 interactive threads + N hogs | H 4N ping-pong pairs + probe.
# Without sched_ext in the guest kernel, only "native" runs (the others are recorded as skipped).
set -u
W=$(pwd); A=$W/build/bin/aegis-sched; TB=$W/build/bin/scx-textbook; S=$W/build/bin/synth-load
P=$W/build/bin/wakeup-probe; O=$W/out; R=$O/raw; RD=/run/aegis-tb; STATE=/sys/kernel/sched_ext/state
DUR=$(cat "$W/.tb-dur"); REPS=$(cat "$W/.tb-reps"); CONFIGS=$(cat "$W/.tb-configs")
mkdir -p "$R" "$RD"
grep -qw hypervisor /proc/cpuinfo && [ "$(id -u)" = 0 ] || exit 3
N=$(nproc); LPID=""; HPID=""; APID=""
state() { cat "$STATE" 2>/dev/null || echo absent; }
cleanup() {
    [ -n "$APID" ] && kill "$APID" 2>/dev/null || :
    [ -n "$HPID" ] && kill "$HPID" 2>/dev/null || :
    [ -n "$LPID" ] && { kill -INT "$LPID" 2>/dev/null; wait "$LPID" 2>/dev/null; } || :
    echo "sched_ext_state_end=$(state)" >>"$O/facts.env"
}
trap cleanup EXIT
trap 'exit 130' INT TERM
{ echo "kernel=$(uname -r)"; echo "nproc=$N"; echo "sched_ext=$(state)"; echo "dur=$DUR reps=$REPS configs=$CONFIGS"; } >"$O/facts.env"
{ grep -E "^CONFIG_(HZ|PREEMPT[A-Z_]*|SCHED_[A-Z_]*|NO_HZ[A-Z_]*)=" "/boot/config-$(uname -r)" 2>/dev/null; cat /sys/kernel/debug/sched/preempt 2>/dev/null; } >"$O/kconfig.txt"
for pol in fifo rr mlfq lottery stride cfs o1 bfs sjf; do "$TB" --policy "$pol" --dry-run >>"$O/dry-run.jsonl" 2>&1 || :; done
rep=1
while [ "$rep" -le "$REPS" ]; do
    for config in $CONFIGS; do
        if [ "$config" != native ] && [ "$(state)" = absent ]; then
            printf '%s\tskipped\tno-sched_ext\n' "$config" >>"$O/status.tsv"; continue
        fi
        for scenario in S1 S2 H; do
            tag=$config-r$rep-$scenario; base=$R/$tag; prefix=""
            [ "$(state)" = disabled ] || [ "$(state)" = absent ] || exit 1
            case $config in
                native) ;;
                aegis) "$A" start --duration 900 --run-dir "$RD" >"$base.loader.log" 2>&1 & LPID=$! ;;
                tb-*) "$TB" --policy "${config#tb-}" --duration 900 >"$base.loader.json" 2>"$base.loader.err" & LPID=$! ;;
                *) echo "unknown config $config" >&2; exit 2 ;;
            esac
            if [ -n "$LPID" ]; then
                i=0; while [ "$(state)" != enabled ] && kill -0 "$LPID" 2>/dev/null && [ "$i" -lt 100 ]; do sleep .2; i=$((i+1)); done
                [ "$(state)" = enabled ] || { echo "$tag load failed" >&2; cat "$base.loader.err" >&2 2>/dev/null; exit 1; }
                prefix="chrt -e 0"
            fi
            if [ "$scenario" = H ]; then
                # shellcheck disable=SC2086
                $prefix "$S" pingpong --threads "$((8*N))" --work-min 5us --work-max 50us --duration "$((DUR+2))s" --label "$tag-pp" >"$base.hog.json" 2>"$base.hog.err" & HPID=$!
            else
                hogs=$N; [ "$scenario" = S1 ] && hogs=$((2*N))
                # shellcheck disable=SC2086
                $prefix "$S" cpu-burn --threads "$hogs" --duration "$((DUR+2))s" --label "$tag-hogs" >"$base.hog.json" 2>"$base.hog.err" & HPID=$!
            fi
            sleep 1
            if [ "$scenario" = S2 ]; then
                # shellcheck disable=SC2086
                $prefix "$S" interactive --threads 8 --duration "${DUR}s" --seed 1 --label "$tag-interactive" >"$base.synth.json" 2>"$base.synth.err" || :
            else
                # shellcheck disable=SC2086
                $prefix "$P" --duration "${DUR}s" --period 1ms --jitter 1ms --seed 1 --label "$tag" >"$base.probe.json" 2>"$base.probe.err" || :
            fi
            wait "$HPID" || :; HPID=""
            if [ -n "$LPID" ]; then
                alive=no; kill -0 "$LPID" 2>/dev/null && [ "$(state)" = enabled ] && alive=yes
                case $config in
                    aegis) "$A" stop --run-dir "$RD" >"$base.stop.log" 2>&1 || : ;;
                    *) kill -INT "$LPID" 2>/dev/null || : ;;
                esac
                wait "$LPID" 2>/dev/null || :; LPID=""
                cp "$RD/stats.json" "$base.aegis-stats.json" 2>/dev/null || :
                i=0; while [ "$(state)" != disabled ] && [ "$i" -lt 50 ]; do sleep .2; i=$((i+1)); done
                printf '%s\t%s\t%s\n' "$tag" "$alive" "$(state)" >>"$O/status.tsv"
                [ "$(state)" = disabled ] || exit 1
            else printf '%s\tbaseline\t%s\n' "$tag" "$(state)" >>"$O/status.tsv"; fi
        done
    done
    rep=$((rep+1))
done
