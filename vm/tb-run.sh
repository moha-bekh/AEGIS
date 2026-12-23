#!/usr/bin/env bash
# Phase 35 VM run. DEVLOCK_AGENT=<name> scripts/devlock.sh build -- vm/tb-run.sh [--only T] [--reps 3] [--dur 6] [--configs "..."] [--tag T]
set -euo pipefail
VM="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"; ROOT="$(dirname "$VM")"
DP="${DISTROPROOF:-$HOME/dev/distroproof/target/x86_64-unknown-linux-musl/release/distroproof}"
ONLY=arch-c4,debian12-c4; REPS=3; DUR=6; TAG=run
CONFIGS="native aegis tb-fifo tb-rr tb-mlfq tb-lottery tb-stride tb-cfs tb-o1 tb-bfs tb-sjf"
while (($#)); do case "$1" in
  --only) ONLY=$2; shift 2;; --reps) REPS=$2; shift 2;; --dur) DUR=$2; shift 2;;
  --configs) CONFIGS=$2; shift 2;; --tag) TAG=$2; shift 2;; *) echo "unknown $1" >&2; exit 2;; esac; done
for b in aegis-sched scx-textbook wakeup-probe synth-load; do [[ -x "$VM/build/bin/$b" ]] || { echo "missing $b: run vm/build-portable.sh" >&2; exit 1; }; done
[[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { echo 'host sched_ext not disabled' >&2; exit 1; }
OUT="$VM/results/$(date -u +%Y%m%dT%H%M%SZ)-tb-$TAG"; mkdir -p "$OUT"
{ echo "commit=$(git -C "$ROOT" rev-parse HEAD)"; echo "started_utc=$(date -u +%FT%TZ)"; echo "only=$ONLY reps=$REPS dur=$DUR configs=$CONFIGS"; } >"$OUT/campaign.env"
git -C "$ROOT" diff HEAD >"$OUT/worktree.diff"
(cd "$VM/build/bin" && sha256sum aegis-sched scx-textbook wakeup-probe synth-load) >"$OUT/binaries.sha256"
cp "$VM/tb-guest.sh" "$VM/tb-matrix.toml" "$OUT/"
printf '%s\n' "$DUR" >"$VM/.tb-dur"; printf '%s\n' "$REPS" >"$VM/.tb-reps"; printf '%s\n' "$CONFIGS" >"$VM/.tb-configs"
trap 'rm -f "$VM/.tb-dur" "$VM/.tb-reps" "$VM/.tb-configs"' EXIT
rm -rf "$VM/.distroproof/collect"
echo "results -> $OUT"
rc=0
(cd "$VM" && "$DP" up -f tb-matrix.toml --no-tui --jobs 2 --only "$ONLY" --json "$OUT/matrix.json" --markdown "$OUT/matrix.md" -v) >"$OUT/up.out" 2>"$OUT/progress.log" || rc=$?
mkdir -p "$OUT/collect"; cp -a "$VM/.distroproof/collect/." "$OUT/collect/" 2>/dev/null || :
echo "distroproof_rc=$rc finished_utc=$(date -u +%FT%TZ)" >>"$OUT/campaign.env"
exit "$rc"
