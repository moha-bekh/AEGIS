#!/usr/bin/env bash
# aarch64 battle-test binaries, built natively in an arm64 VM (vm/arm64/guest-build.sh):
#   DEVLOCK_AGENT=<name> scripts/devlock.sh build -- vm/arm64/build.sh
# Exports HEAD (git archive) to vm/build/arm64-src, runs distroproof there, and installs the
# collected binaries into vm/build/bin-aarch64/.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"; cd "$ROOT"
DP="${DISTROPROOF:-$HOME/dev/distroproof/target/release/distroproof}"
S=vm/build/arm64-src; rm -rf "$S"; mkdir -p "$S"
git archive HEAD | tar x -C "$S"
cp vm/arm64/distroproof.toml "$S/distroproof.toml"
(cd "$S" && "$DP" up --no-tui --json report.json)
O=$(find "$S" -path '*fedora-aarch64-build*/out/bin' -type d | head -1)
[[ -n "$O" ]] || { echo "no collected out/bin (see $S/report.json and the guest's out/build.log)" >&2; find "$S" -name build.log -exec tail -30 {} \; ; exit 1; }
mkdir -p vm/build/bin-aarch64; cp "$O"/* vm/build/bin-aarch64/; file vm/build/bin-aarch64/*
