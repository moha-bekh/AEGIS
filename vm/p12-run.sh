#!/usr/bin/env bash
# Phase 12 VM matrix. Run under: DEVLOCK_AGENT=<name> scripts/devlock.sh build -- vm/p12-run.sh ...
# Guests get several LLCs through vm/p12-qemu.sh (P12_LLCS, default auto). Never touches the host
# scheduler: it only checks that sched_ext is disabled here.
set -euo pipefail
VM="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"; ROOT="$(dirname "$VM")"
DP="${DISTROPROOF:-$HOME/dev/distroproof/target/x86_64-unknown-linux-musl/release/distroproof}"
ONLY=arch-c8; REPS=3; DUR=6; CONFIGS='eevdf p10 p10m p10a p10b'; SCEN='S1 S2 S6 H'; JOBS=1; TAG=run
while (($#)); do
 case "$1" in
 --only) ONLY=$2; shift 2;; --reps) REPS=$2; shift 2;; --dur) DUR=$2; shift 2;;
 --configs) CONFIGS=$2; shift 2;; --scenarios) SCEN=$2; shift 2;; --jobs) JOBS=$2; shift 2;;
 --tag) TAG=$2; shift 2;;
 *) echo "unknown argument: $1" >&2; exit 2;; esac
done
for b in aegis-sched wakeup-probe synth-load; do [[ -x "$VM/build/bin/$b" ]] || { echo "missing $b" >&2; exit 1; }; done
[[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { echo 'host sched_ext not disabled' >&2; exit 1; }
OUT="$VM/results/$(date -u +%Y%m%dT%H%M%SZ)-p12-$TAG"; mkdir -p "$OUT"
{ echo "commit=$(git -C "$ROOT" rev-parse HEAD)"; echo "kernel=$(uname -r)"; echo "qemu=$(qemu-system-x86_64 --version | head -1)"; echo "rustc=$(rustc --version)"; echo "cargo=$(cargo --version)"; echo "clang=$(clang --version | head -1)"; echo "distroproof=$("$DP" --version)"; echo "started_utc=$(date -u +%FT%TZ)"; echo "only=$ONLY reps=$REPS dur=$DUR configs=$CONFIGS scenarios=$SCEN jobs=$JOBS llcs=${P12_LLCS:-auto}"; } >"$OUT/campaign.env"
git -C "$ROOT" diff HEAD >"$OUT/worktree.diff"
(cd "$VM/build/bin" && sha256sum aegis-sched wakeup-probe synth-load) >"$OUT/binaries.sha256"
cp "$VM/p12-guest.sh" "$VM/p12-matrix.toml" "$VM/p12-summary.py" "$VM/p12-qemu.sh" "$OUT/"
printf '%s\n' "$DUR" >"$VM/.p12-dur"; printf '%s\n' "$REPS" >"$VM/.p12-reps"
printf '%s\n' "$CONFIGS" >"$VM/.p12-configs"; printf '%s\n' "$SCEN" >"$VM/.p12-scenarios"
trap 'rm -f "$VM/.p12-dur" "$VM/.p12-reps" "$VM/.p12-configs" "$VM/.p12-scenarios"' EXIT
rm -rf "$VM/.distroproof/collect"
echo "results -> $OUT"
rc=0
(cd "$VM" && DISTROPROOF_QEMU="$VM/p12-qemu.sh" "$DP" up -f p12-matrix.toml --no-tui --jobs "$JOBS" --only "$ONLY" --json "$OUT/matrix.json" --markdown "$OUT/matrix.md" -v) >"$OUT/up.out" 2>"$OUT/progress.log" || rc=$?
mkdir -p "$OUT/collect"; cp -a "$VM/.distroproof/collect/." "$OUT/collect/" 2>/dev/null || :
echo "distroproof_rc=$rc finished_utc=$(date -u +%FT%TZ)" >>"$OUT/campaign.env"
exit "$rc"
