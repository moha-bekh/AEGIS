#!/bin/sh
# Exercise pinned and unpinned tasks under the experimental policy in a VM only.
set -u
W=$(pwd); A=$W/build/bin/aegis-sched; S=$W/build/bin/synth-load; O=$W/out
RD=/run/aegis-affinity; STATE=/sys/kernel/sched_ext/state
mkdir -p "$O" "$RD"
grep -qw hypervisor /proc/cpuinfo && [ "$(id -u)" = 0 ] || exit 3
command -v taskset >/dev/null 2>&1 || { echo 'taskset unavailable' >&2; exit 2; }
L=""; P=""; H=""
cleanup() {
    [ -n "$P" ] && kill "$P" 2>/dev/null || :
    [ -n "$H" ] && kill "$H" 2>/dev/null || :
    if [ -n "$L" ]; then "$A" stop --run-dir "$RD" >/dev/null 2>&1 || kill "$L" 2>/dev/null || :; wait "$L" 2>/dev/null || :; fi
    cat "$STATE" >"$O/final-state" 2>/dev/null || :
}
trap cleanup EXIT
trap 'exit 130' INT TERM
[ "$(cat "$STATE")" = disabled ] || exit 1
uname -a >"$O/uname.txt"
"$A" start --profile p10 --local-dispatch --duration 120 --run-dir "$RD" >"$O/loader.log" 2>&1 & L=$!
i=0; while [ "$(cat "$STATE")" != enabled ] && kill -0 "$L" 2>/dev/null && [ "$i" -lt 100 ]; do sleep .2; i=$((i+1)); done
[ "$(cat "$STATE")" = enabled ] && kill -0 "$L" 2>/dev/null || exit 1
"$A" run -- taskset -c 0 "$S" cpu-burn --threads 8 --duration 20s --label pinned >"$O/pinned.json" 2>"$O/pinned.err" & P=$!
"$A" run -- "$S" cpu-burn --threads "$(nproc)" --duration 20s --label unpinned >"$O/unpinned.json" 2>"$O/unpinned.err" & H=$!
sleep 2
: >"$O/affinity.txt"
for f in /proc/"$P"/task/*/status; do
    [ -r "$f" ] || exit 1
    awk '/^Cpus_allowed_list:/ {print $2}' "$f" >>"$O/affinity.txt"
done
[ "$(wc -l <"$O/affinity.txt")" -eq 9 ] || exit 1
[ "$(sort -u "$O/affinity.txt")" = 0 ] || exit 1
wait "$P" || exit 1; P=""
wait "$H" || exit 1; H=""
kill -0 "$L" 2>/dev/null && [ "$(cat "$STATE")" = enabled ] || exit 1
"$A" stop --run-dir "$RD" >"$O/stop.log" 2>&1 || exit 1
wait "$L" || exit 1; L=""
cp "$RD/stats.json" "$O/stats.json" || exit 1
[ "$(cat "$STATE")" = disabled ] || exit 1
