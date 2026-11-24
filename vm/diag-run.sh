#!/usr/bin/env bash
# Host side of the NixOS 6.12 diagnosis (docs/nixos-6.12.md). No root, no BPF on the host.
#   DEVLOCK_AGENT=<name> scripts/devlock.sh build -- vm/diag-run.sh [--only nixos-c4,arch-c4] [--tag x]
#       [--bin build/bin-fix] [--cfgs "eevdf p04 ..."] [--traced "eevdf p04"]
# Options reach the guest through files copied with vm/ (.diag-bin, .diag-cfgs, .diag-traced),
# removed afterwards. Guest defaults: 6 s per run, 3 repetitions.
# Output: vm/results/<UTC>-nixos-<tag>/ (distroproof reports + collect/<target>/diag-out/).
set -uo pipefail
VM="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"; ROOT="$(dirname "$VM")"
DP="${DISTROPROOF:-$HOME/dev/distroproof/target/x86_64-unknown-linux-musl/release/distroproof}"
ONLY="nixos-c4,arch-c4"; TAG=diag; TOML=diag-nixos.toml; BIN=build/bin; CFGS=""; TRACED=""
while [[ $# -gt 0 ]]; do
  case "$1" in
    --only) ONLY="$2"; shift 2 ;; --tag) TAG="$2"; shift 2 ;; --toml) TOML="$2"; shift 2 ;;
    --bin) BIN="$2"; shift 2 ;; --cfgs) CFGS="$2"; shift 2 ;; --traced) TRACED="$2"; shift 2 ;;
    *) echo "unknown argument $1" >&2; exit 2 ;;
  esac
done
[[ "$(cat /sys/kernel/sched_ext/state 2>/dev/null)" == enabled ]] && { echo "host sched_ext enabled: refusing" >&2; exit 1; }
OUT="$VM/results/$(date -u +%Y%m%dT%H%M%SZ)-nixos-$TAG"; mkdir -p "$OUT"
{ echo "commit=$(git -C "$ROOT" rev-parse HEAD)"; echo "dirty=$(git -C "$ROOT" status --porcelain | wc -l)"
  echo "toml=$TOML"; echo "only=$ONLY"; echo "started_utc=$(date -u +%FT%TZ)"; } >"$OUT/campaign.env"
echo "bin=$BIN" >>"$OUT/campaign.env"; echo "cfgs=$CFGS" >>"$OUT/campaign.env"; echo "traced=$TRACED" >>"$OUT/campaign.env"
(cd "$VM/$BIN" && sha256sum aegis-sched synth-load wakeup-probe) >"$OUT/binaries.sha256"
echo "$BIN" >"$VM/.diag-bin"
if [[ -n "$CFGS" ]]; then echo "$CFGS" >"$VM/.diag-cfgs"; else rm -f "$VM/.diag-cfgs"; fi
if [[ -n "$TRACED" ]]; then echo "$TRACED" >"$VM/.diag-traced"; else rm -f "$VM/.diag-traced"; fi
rm -rf "$VM/.distroproof/collect"
(cd "$VM" && "$DP" up --no-tui -f "$TOML" --jobs 2 --only "$ONLY" --json "$OUT/matrix.json" \
    --markdown "$OUT/matrix.md" -v) >"$OUT/up.out" 2>"$OUT/progress.log"
echo "distroproof_rc=$?" >>"$OUT/campaign.env"
rm -f "$VM/.diag-bin" "$VM/.diag-cfgs" "$VM/.diag-traced"
echo "finished_utc=$(date -u +%FT%TZ)" >>"$OUT/campaign.env"
mkdir -p "$OUT/collect"; cp -a "$VM/.distroproof/collect/." "$OUT/collect/" 2>/dev/null
echo "results -> $OUT"
