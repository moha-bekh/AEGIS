#!/usr/bin/env bash
# Aegis --lat-timer-us A/B in VMs — host side (docs/lat-timer.md). No root, no BPF on the host.
#
#   DEVLOCK_AGENT=<name> scripts/devlock.sh build -- vm/build-portable.sh
#   DEVLOCK_AGENT=<name> scripts/devlock.sh build -- vm/run-lat-timer.sh --only arch-c4,debian-sid-c4 \
#       [--jobs 2] [--reps 3] [--dur 6] [--timers "250 500"] [--tag c4]
#
# One distroproof pass over the selected targets of vm/lat-timer.toml (keep the vCPUs of the
# VMs running at once <= 16). Output: vm/results/<UTC>-lat-timer-<tag>/.
set -uo pipefail
VM="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"; ROOT="$(dirname "$VM")"
DP="${DISTROPROOF:-$HOME/dev/distroproof/target/x86_64-unknown-linux-musl/release/distroproof}"
ONLY=""; JOBS=2; REPS=3; DUR=6; TIMERS="250 500"; TAG=run
while [[ $# -gt 0 ]]; do
  case "$1" in
    --only) ONLY="$2"; shift 2 ;; --jobs) JOBS="$2"; shift 2 ;; --reps) REPS="$2"; shift 2 ;;
    --dur) DUR="$2"; shift 2 ;; --timers) TIMERS="$2"; shift 2 ;; --tag) TAG="$2"; shift 2 ;;
    *) echo "unknown argument $1" >&2; exit 2 ;;
  esac
done
[[ -n "$ONLY" ]] || { echo "--only is required" >&2; exit 2; }
for b in aegis-sched wakeup-probe synth-load; do
  [[ -x "$VM/build/bin/$b" ]] || { echo "missing vm/build/bin/$b: run vm/build-portable.sh" >&2; exit 1; }
done
[[ "$(cat /sys/kernel/sched_ext/state 2>/dev/null)" == enabled ]] && { echo "host sched_ext enabled: refusing" >&2; exit 1; }
OUT="$VM/results/$(date -u +%Y%m%dT%H%M%SZ)-lat-timer-$TAG"; mkdir -p "$OUT"
echo "results -> $OUT"
{
  echo "commit=$(git -C "$ROOT" rev-parse HEAD)"
  echo "branch=$(git -C "$ROOT" rev-parse --abbrev-ref HEAD)"
  echo "dirty_files=$(git -C "$ROOT" status --porcelain | wc -l)"
  echo "host_kernel=$(uname -r)"
  echo "host_nproc=$(nproc)"
  echo "qemu=$(qemu-system-x86_64 --version | head -1)"
  echo "distroproof=$("$DP" --version 2>&1 | head -1)"
  echo "only=$ONLY jobs=$JOBS reps=$REPS duration_s=$DUR timers=$TIMERS"
  echo "started_utc=$(date -u +%FT%TZ)"
} >"$OUT/campaign.env"
git -C "$ROOT" diff >"$OUT/worktree.diff"
(cd "$VM/build/bin" && sha256sum aegis-sched wakeup-probe synth-load) >"$OUT/binaries.sha256"
echo "$DUR" >"$VM/.dur"; echo "$REPS" >"$VM/.reps"; echo "$TIMERS" >"$VM/.timers"
rm -rf "$VM/.distroproof/collect"
(cd "$VM" && "$DP" up -f lat-timer.toml --no-tui --jobs "$JOBS" --only "$ONLY" \
    --json "$OUT/matrix.json" --markdown "$OUT/matrix.md" -v) >"$OUT/up.out" 2>"$OUT/progress.log"
rc=$?
echo "distroproof_rc=$rc finished_utc=$(date -u +%FT%TZ)" >>"$OUT/campaign.env"
rm -f "$VM/.dur" "$VM/.reps" "$VM/.timers"
mkdir -p "$OUT/collect"; cp -a "$VM/.distroproof/collect/." "$OUT/collect/" 2>/dev/null
python3 "$VM/lat-timer-summary.py" "$OUT" >"$OUT/summary.md" && echo "summary -> $OUT/summary.md"
exit $rc
