#!/usr/bin/env bash
# Phase 18 VM runs (docs/phase-18.md). Run under:
#   DEVLOCK_AGENT=<name> scripts/devlock.sh build -- vm/p18-run.sh --cases FILE --only TARGETS [--tag T]
# Targets are in vm/p18-matrix.toml; "-l<S>" in a target name gives S LLCs (vm/p18-qemu.sh).
# Never touches the host scheduler: it only checks that sched_ext is disabled here.
set -euo pipefail
VM="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"; ROOT="$(dirname "$VM")"
DP="${DISTROPROOF:-$HOME/dev/distroproof/target/x86_64-unknown-linux-musl/release/distroproof}"
ONLY=""; CASES=""; JOBS=1; TAG=run; TOML=p18-matrix.toml
while (($#)); do
 case "$1" in
 --only) ONLY=$2; shift 2;; --cases) CASES=$2; shift 2;; --jobs) JOBS=$2; shift 2;;
 --tag) TAG=$2; shift 2;; --toml) TOML=$2; shift 2;;
 *) echo "unknown argument: $1" >&2; exit 2;; esac
done
[[ -n "$ONLY" && -r "$CASES" ]] || { echo "need --only TARGETS and --cases FILE" >&2; exit 2; }
for b in aegis-sched wakeup-probe synth-load scale-load; do [[ -x "$VM/build/bin/$b" ]] || { echo "missing $b" >&2; exit 1; }; done
[[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { echo 'host sched_ext not disabled' >&2; exit 1; }
OUT="$VM/results/$(date -u +%Y%m%dT%H%M%SZ)-p18-$TAG"; mkdir -p "$OUT"
{ echo "commit=$(git -C "$ROOT" rev-parse HEAD)"; echo "kernel=$(uname -r)"; echo "qemu=$(qemu-system-x86_64 --version | head -1)"; echo "rustc=$(rustc --version)"; echo "distroproof=$("$DP" --version)"; echo "started_utc=$(date -u +%FT%TZ)"; echo "only=$ONLY jobs=$JOBS toml=$TOML"; } >"$OUT/campaign.env"
git -C "$ROOT" diff HEAD >"$OUT/worktree.diff"
(cd "$VM/build/bin" && sha256sum ./*) >"$OUT/binaries.sha256"
cp "$VM/p18-guest.sh" "$VM/$TOML" "$VM/p18-qemu.sh" "$OUT/"; cp "$CASES" "$OUT/cases.txt"
cp "$CASES" "$VM/.p18-cases"
trap 'rm -f "$VM/.p18-cases"' EXIT
rm -rf "$VM/.distroproof/collect"
echo "results -> $OUT"
rc=0
(cd "$VM" && DISTROPROOF_QEMU="$VM/p18-qemu.sh" "$DP" up -f "$TOML" --no-tui --jobs "$JOBS" --only "$ONLY" --json "$OUT/matrix.json" --markdown "$OUT/matrix.md" -v) >"$OUT/up.out" 2>"$OUT/progress.log" || rc=$?
mkdir -p "$OUT/collect"; cp -a "$VM/.distroproof/collect/." "$OUT/collect/" 2>/dev/null || :
echo "distroproof_rc=$rc finished_utc=$(date -u +%FT%TZ)" >>"$OUT/campaign.env"
exit "$rc"
