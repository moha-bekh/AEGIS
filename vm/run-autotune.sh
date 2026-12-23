#!/usr/bin/env bash
# Aegis Phase 14 (--autotune) in VMs — host side (docs/phase-14.md). No root, no BPF on the host.
#
#   DEVLOCK_AGENT=<name> scripts/devlock.sh build -- vm/build-portable.sh
#   DEVLOCK_AGENT=<name> scripts/devlock.sh build -- vm/run-autotune.sh --only arch-c8 \
#       [--jobs 1] [--reps 3] [--phase-s 30] [--window 3] [--configs "eevdf p10 p10t1000 p14hill p14bandit"] [--tag c8] [--bpf-stats]
#
# One distroproof pass over the selected targets of vm/autotune.toml (keep the vCPUs of the VMs
# running at once <= 16). Output: vm/results/<UTC>-autotune-<tag>/.
set -uo pipefail
VM="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"; ROOT="$(dirname "$VM")"
DP="${DISTROPROOF:-$HOME/dev/distroproof/target/x86_64-unknown-linux-musl/release/distroproof}"
BPFSTATS=0; ONLY=""; JOBS=1; REPS=3; PH=30; WIN=3; CONFIGS="eevdf p10 p10t1000 p14hill p14bandit"; TAG=run
while [[ $# -gt 0 ]]; do
  case "$1" in
    --only) ONLY="$2"; shift 2 ;; --jobs) JOBS="$2"; shift 2 ;; --reps) REPS="$2"; shift 2 ;;
    --phase-s) PH="$2"; shift 2 ;; --window) WIN="$2"; shift 2 ;; --configs) CONFIGS="$2"; shift 2 ;;
    --tag) TAG="$2"; shift 2 ;; --bpf-stats) BPFSTATS=1; shift ;;
    *) echo "unknown argument $1" >&2; exit 2 ;;
  esac
done
[[ -n "$ONLY" ]] || { echo "--only is required" >&2; exit 2; }
for b in aegis-sched wakeup-probe synth-load; do
  [[ -x "$VM/build/bin/$b" ]] || { echo "missing vm/build/bin/$b: run vm/build-portable.sh" >&2; exit 1; }
done
[[ "$(cat /sys/kernel/sched_ext/state 2>/dev/null)" == enabled ]] && { echo "host sched_ext enabled: refusing" >&2; exit 1; }
OUT="$VM/results/$(date -u +%Y%m%dT%H%M%SZ)-autotune-$TAG"; mkdir -p "$OUT"
echo "results -> $OUT"
{
  echo "commit=$(git -C "$ROOT" rev-parse HEAD)"
  echo "branch=$(git -C "$ROOT" rev-parse --abbrev-ref HEAD)"
  echo "dirty_files=$(git -C "$ROOT" status --porcelain | wc -l)"
  echo "host_kernel=$(uname -r)"
  echo "host_nproc=$(nproc)"
  echo "host_load=$(cut -d' ' -f1-3 /proc/loadavg)"
  echo "qemu=$(qemu-system-x86_64 --version | head -1)"
  echo "distroproof=$("$DP" --version 2>&1 | head -1)"
  echo "only=$ONLY jobs=$JOBS reps=$REPS phase_s=$PH window=$WIN configs=$CONFIGS"
  echo "started_utc=$(date -u +%FT%TZ)"
} >"$OUT/campaign.env"
git -C "$ROOT" diff >"$OUT/worktree.diff"
(cd "$VM/build/bin" && sha256sum aegis-sched wakeup-probe synth-load) >"$OUT/binaries.sha256"
echo "$PH" >"$VM/.phase_s"; echo "$REPS" >"$VM/.reps"; echo "$CONFIGS" >"$VM/.configs"; echo "$WIN" >"$VM/.window"
if ((BPFSTATS)); then : >"$VM/.bpfstats"; else rm -f "$VM/.bpfstats"; fi
rm -rf "$VM/.distroproof/collect"
(cd "$VM" && "$DP" up -f autotune.toml --no-tui --jobs "$JOBS" --only "$ONLY" \
    --json "$OUT/matrix.json" --markdown "$OUT/matrix.md" -v) >"$OUT/up.out" 2>"$OUT/progress.log"
rc=$?
echo "distroproof_rc=$rc finished_utc=$(date -u +%FT%TZ) host_load_end=$(cut -d' ' -f1-3 /proc/loadavg)" >>"$OUT/campaign.env"
rm -f "$VM/.phase_s" "$VM/.reps" "$VM/.configs" "$VM/.window" "$VM/.bpfstats"
mkdir -p "$OUT/collect"; cp -a "$VM/.distroproof/collect/." "$OUT/collect/" 2>/dev/null
python3 "$VM/autotune-summary.py" "$OUT" >"$OUT/summary.md" && echo "summary -> $OUT/summary.md"
exit $rc
