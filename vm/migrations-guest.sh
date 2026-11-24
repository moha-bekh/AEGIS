#!/bin/sh
# Migration experiment in an isolated distroproof guest. Never run on the host.
set -u
W=$(pwd); A=$W/build/bin/aegis-sched; S=$W/build/bin/synth-load; P=$W/build/bin/wakeup-probe
O=$W/out; R=$O/raw; RD=/run/aegis-migrations; STATE=/sys/kernel/sched_ext/state
DUR=$(cat "$W/.migration-dur"); REPS=$(cat "$W/.migration-reps"); CONFIGS=$(cat "$W/.migration-configs")
mkdir -p "$R" "$RD"
grep -qw hypervisor /proc/cpuinfo && [ "$(id -u)" = 0 ] || exit 3
[ "$DUR" -ge 3 ] || { echo 'duration must be >= 3s' >&2; exit 2; }
N=$(nproc); LPID=""; HPID=""; APID=""
state() { cat "$STATE" 2>/dev/null || echo absent; }
cleanup() {
    [ -n "$APID" ] && kill "$APID" 2>/dev/null || :
    [ -n "$HPID" ] && kill "$HPID" 2>/dev/null || :
    if [ -n "$LPID" ]; then "$A" stop --run-dir "$RD" >/dev/null 2>&1 || kill "$LPID" 2>/dev/null || :; wait "$LPID" 2>/dev/null || :; fi
    echo "sched_ext_state_end=$(state)" >>"$O/facts.env"
}
trap cleanup EXIT
trap 'exit 130' INT TERM
{ echo "kernel=$(uname -r)"; echo "kernel_version=$(uname -v)"; echo "nproc=$N"; echo "duration_s=$DUR reps=$REPS configs=$CONFIGS"; cat /sys/devices/system/cpu/cpu*/cache/index3/shared_cpu_list 2>/dev/null | sort -u | sed 's/^/llc=/'; } >"$O/facts.env"
: >"$O/status.tsv"
snapshot() {
    pid=$1; dest=$2
    : >"$dest"
    for f in /proc/"$pid"/task/*/sched; do
        [ -r "$f" ] || continue
        tid=${f%/sched}; tid=${tid##*/}
        awk -v tid="$tid" '$1 == "se.nr_migrations" { print tid, $3 }' "$f" >>"$dest"
    done
}
rep=1
while [ "$rep" -le "$REPS" ]; do
    for config in $CONFIGS; do
        for scenario in S1 S2 S6; do
            tag=$config-r$rep-$scenario; base=$R/$tag
            [ "$(state)" = disabled ] || exit 1
            prefix=""
            if [ "$config" != eevdf ]; then
                case "$config" in
                    p10) flags="" ;; p10-stats) flags="--migration-stats" ;;
                    p10-local) flags="--local-dispatch" ;;
                    p10-local-stats) flags="--local-dispatch --migration-stats" ;;
                    p10-victim-locality) flags="--victim-order locality" ;;
                    *) echo "unknown config $config" >&2; exit 2 ;;
                esac
                # Word splitting is intentional for experimental CLI flags.
                # shellcheck disable=SC2086
                "$A" start --profile p10 $flags --duration 900 --run-dir "$RD" >"$base.loader.log" 2>&1 & LPID=$!
                i=0; while [ "$(state)" != enabled ] && kill -0 "$LPID" 2>/dev/null && [ "$i" -lt 100 ]; do sleep .2; i=$((i+1)); done
                [ "$(state)" = enabled ] && kill -0 "$LPID" 2>/dev/null || { echo "$tag load failed" >&2; exit 1; }
                prefix="$A run --"
            fi
            hogs=$N; [ "$scenario" = S1 ] && hogs=$((2*N))
            # shellcheck disable=SC2086
            $prefix "$S" cpu-burn --threads "$hogs" --duration "$((DUR+2))s" --label "$tag-hogs" >"$base.hog.json" 2>"$base.hog.err" & HPID=$!
            sleep 1
            if [ "$scenario" = S1 ]; then
                snapshot "$HPID" "$base.before"
                date +%s%N >"$base.before_ns"
                # shellcheck disable=SC2086
                $prefix "$P" --duration "${DUR}s" --period 1ms --jitter 1ms --seed 1 --label "$tag" >"$base.probe.json" 2>"$base.probe.err" || exit 1
                date +%s%N >"$base.after_ns"
                snapshot "$HPID" "$base.after"
            else
                touch_kb=0; [ "$scenario" = S6 ] && touch_kb=2048
                # shellcheck disable=SC2086
                $prefix "$S" interactive --threads 8 --duration "${DUR}s" --seed 1 --touch-kb "$touch_kb" --label "$tag-interactive" >"$base.synth.json" 2>"$base.synth.err" & APID=$!
                sleep 1
                snapshot "$HPID" "$base.before"; snapshot "$APID" "$base.app.before"
                date +%s%N >"$base.before_ns"
                sleep "$((DUR-2))"
                date +%s%N >"$base.after_ns"
                snapshot "$HPID" "$base.after"; snapshot "$APID" "$base.app.after"
                wait "$APID" || exit 1; APID=""
            fi
            wait "$HPID" || exit 1; HPID=""
            if [ -n "$LPID" ]; then
                alive=no; kill -0 "$LPID" 2>/dev/null && [ "$(state)" = enabled ] && alive=yes
                "$A" stop --run-dir "$RD" >"$base.stop.log" 2>&1 || :
                wait "$LPID" 2>/dev/null || :; LPID=""
                cp "$RD/stats.json" "$base.aegis-stats.json" 2>/dev/null || :
                printf '%s\t%s\t%s\n' "$tag" "$alive" "$(state)" >>"$O/status.tsv"
                [ "$alive" = yes ] && [ "$(state)" = disabled ] || exit 1
            else printf '%s\tbaseline\t%s\n' "$tag" "$(state)" >>"$O/status.tsv"; fi
        done
    done
    rep=$((rep+1))
done
