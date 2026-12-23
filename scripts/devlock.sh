#!/usr/bin/env bash
# Coordination between agents (main session + one sub-agent) and benchmark campaigns.
#
#   scripts/devlock.sh status                 who holds what, is a benchmark running?
#   scripts/devlock.sh build -- CMD...        wait until no benchmark runs, then run CMD (nice 19)
#                                             under the exclusive build lock (one build at a time)
#   scripts/devlock.sh bench -- CMD...        run a measurement campaign: take bench.lock (new builds wait),
#                                             then wait for any running build and hold build.lock too
#                                             (a campaign must never start on top of a build), settle 10 s
#   scripts/devlock.sh git -- CMD...          run a git command that writes (add/commit) under the git lock
#   scripts/devlock.sh claim AGENT PATH...    record that AGENT edits PATH (refused if another agent holds it)
#   scripts/devlock.sh release AGENT          drop all of AGENT's claims
#
# Rules (see AGENTS.md "Parallel work"):
#   - every cargo/make/clang/test command goes through `devlock.sh build`: builds perturb latency
#     measurements and two builds at once double the noise and fight over target/;
#   - only edit paths you claimed; claims are advisory but checked by `claim`;
#   - commits go through `devlock.sh git` (one index, one writer).
# A benchmark is "running" if bench.lock is held OR a known campaign process is alive (campaign
# scripts written before this file do not take the lock) OR sched_ext is enabled.
# Locks live in the main checkout's .locks/ (shared with git worktrees), never committed.
set -uo pipefail

COMMON="$(git -C "$(dirname "${BASH_SOURCE[0]}")" rev-parse --path-format=absolute --git-common-dir 2>/dev/null)" \
  || { echo "not in the Aegis git repository" >&2; exit 2; }
LOCKS="$(dirname "$COMMON")/.locks"
mkdir -p "$LOCKS/claims"
POLL=15

bench_procs() {
  ps -eo pid=,args= | grep -E '^ *[0-9]+ (/usr/bin/)?bash [^ ]*(benchmarks/scripts/[a-z0-9-]+\.sh|scripts/gate-a\.sh)|^ *[0-9]+ [^ ]*(aegis-sched start|scx_rustland|stress-ng|wakeup-probe)( |$)' \
    | grep -v -- '--dry-run' || true
}
bench_lock_held() { ! flock -n "$LOCKS/bench.lock" true 2>/dev/null; }
bench_running() {
  bench_lock_held && return 0
  [[ -n "$(bench_procs)" ]] && return 0
  [[ "$(cat /sys/kernel/sched_ext/state 2>/dev/null)" == enabled ]] && return 0
  return 1
}

cmd="${1:-status}"; shift || true
case "$cmd" in
  bench)
    [[ "${1:-}" == -- ]] && shift
    exec 7>"$LOCKS/bench.lock"
    flock -n 7 || { echo "devlock: another campaign holds bench.lock, waiting" >&2; flock 7; }
    exec 9>"$LOCKS/build.lock"
    flock -n 9 || { echo "devlock: build running ($(cat "$LOCKS/build.owner" 2>/dev/null)), campaign waits" >&2; flock 9; }
    echo "${DEVLOCK_AGENT:-unknown} pid $$ since $(date +%T): CAMPAIGN $*" >"$LOCKS/build.owner"
    sleep 10
    "$@"; rc=$?; : >"$LOCKS/build.owner"; exit $rc ;;
  status)
    if bench_lock_held; then echo "bench.lock : HELD"; else echo "bench.lock : free"; fi
    echo "sched_ext  : $(cat /sys/kernel/sched_ext/state 2>/dev/null)"
    p="$(bench_procs)"; echo "campaign processes: ${p:+$'\n'}${p:-none}"
    for l in build git; do
      if flock -n "$LOCKS/$l.lock" true 2>/dev/null; then echo "$l.lock : free"
      else echo "$l.lock : HELD by $(cat "$LOCKS/$l.owner" 2>/dev/null || echo '?')"; fi
    done
    echo "claims:"; for f in "$LOCKS"/claims/*; do [[ -f "$f" ]] && sed "s/^/  $(basename "$f"): /" "$f"; done; true ;;
  build|git)
    [[ "${1:-}" == -- ]] && shift
    [[ $# -gt 0 ]] || { echo "usage: $0 $cmd -- CMD..." >&2; exit 2; }
    if [[ "$cmd" == build ]]; then
      announced=0
      while bench_running; do
        (( announced )) || { echo "devlock: benchmark running, build waits (poll ${POLL}s)" >&2; announced=1; }
        sleep "$POLL"
      done
    fi
    exec 9>"$LOCKS/$cmd.lock"
    flock -n 9 || { echo "devlock: $cmd.lock held by $(cat "$LOCKS/$cmd.owner" 2>/dev/null), waiting" >&2; flock 9; }
    echo "${DEVLOCK_AGENT:-unknown} pid $$ since $(date +%T): $*" >"$LOCKS/$cmd.owner"
    if [[ "$cmd" == build ]]; then nice -n 19 "$@"; else "$@"; fi
    rc=$?; : >"$LOCKS/$cmd.owner"; exit $rc ;;
  claim)
    agent="${1:?agent}"; shift
    exec 8>"$LOCKS/claims.lock"; flock 8
    for p in "$@"; do
      for f in "$LOCKS"/claims/*; do
        [[ -f "$f" && "$(basename "$f")" != "$agent" ]] || continue
        while read -r q; do
          [[ "$p" == "$q" || "$p" == "$q"/* || "$q" == "$p"/* ]] && { echo "devlock: $p conflicts with $(basename "$f")'s claim $q" >&2; exit 1; }
        done <"$f"
      done
    done
    printf '%s\n' "$@" >>"$LOCKS/claims/$agent"; sort -u -o "$LOCKS/claims/$agent" "$LOCKS/claims/$agent"
    echo "claimed by $agent: $*" ;;
  release) rm -f "$LOCKS/claims/${1:?agent}"; echo "released ${1}" ;;
  *) sed -n '2,12p' "$0"; exit 2 ;;
esac
