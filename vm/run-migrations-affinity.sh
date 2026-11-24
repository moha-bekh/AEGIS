#!/usr/bin/env bash
# Run through scripts/devlock.sh build; distroproof starts only guest-side BPF.
set -euo pipefail
VM="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"; ROOT="$(dirname "$VM")"
DP="${DISTROPROOF:-$HOME/dev/distroproof/target/x86_64-unknown-linux-musl/release/distroproof}"
ONLY="${1:-arch-c8,nixos-c4}"
[[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || exit 1
OUT="$VM/results/$(date -u +%Y%m%dT%H%M%SZ)-migrations-affinity"; mkdir -p "$OUT"
printf 'commit=%s\nonly=%s\n' "$(git -C "$ROOT" rev-parse HEAD)" "$ONLY" >"$OUT/campaign.env"
git -C "$ROOT" diff >"$OUT/worktree.diff"
(cd "$VM/build/bin" && sha256sum aegis-sched synth-load) >"$OUT/binaries.sha256"
cp "$VM/migrations-affinity-guest.sh" "$VM/migrations-affinity.toml" "$OUT/"
rm -rf "$VM/.distroproof/collect"
echo "results -> $OUT"
rc=0
(cd "$VM" && "$DP" up -f migrations-affinity.toml --no-tui --jobs 1 --only "$ONLY" --json "$OUT/matrix.json" --markdown "$OUT/matrix.md" -v) >"$OUT/up.out" 2>"$OUT/progress.log" || rc=$?
mkdir -p "$OUT/collect"; cp -a "$VM/.distroproof/collect/." "$OUT/collect/" 2>/dev/null || :
exit "$rc"
