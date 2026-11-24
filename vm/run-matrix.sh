#!/usr/bin/env bash
# Aegis VM matrix — host side (docs/vm-matrix.md). Never needs root on the host, never loads
# BPF on the host: everything privileged happens inside the disposable distroproof VMs.
#
#   DEVLOCK_AGENT=<name> scripts/devlock.sh build -- vm/build-portable.sh
#   DEVLOCK_AGENT=<name> scripts/devlock.sh build -- vm/run-matrix.sh [--only a,b] [--dur 6] [--hog synth]
#
# Runs in three passes so that the vCPUs of the VMs running at once stay <= 16 (host: 24
# threads): targets with <= 4 vCPUs 4 at a time, 8 vCPUs 2 at a time, 16 vCPUs alone.
# Output: vm/results/<UTC>/ (distroproof JSON/markdown reports, progress logs, collected guest
# outputs under collect/<target>/out/, summary.{md,json}).
set -uo pipefail
VM="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"; ROOT="$(dirname "$VM")"
DP="${DISTROPROOF:-$HOME/dev/distroproof/target/x86_64-unknown-linux-musl/release/distroproof}"
ONLY=""; DUR=6; HOGF=""
while [[ $# -gt 0 ]]; do
  case "$1" in
    --only) ONLY="$2"; shift 2 ;; --dur) DUR="$2"; shift 2 ;; --hog) HOGF="$2"; shift 2 ;;
    -h|--help) sed -n '2,12p' "$0"; exit 0 ;; *) echo "unknown argument $1" >&2; exit 2 ;;
  esac
done
for b in aegis-sched wakeup-probe synth-load; do
  [[ -x "$VM/build/bin/$b" ]] || { echo "missing vm/build/bin/$b: run vm/build-portable.sh" >&2; exit 1; }
done
[[ -x "$DP" ]] || { echo "distroproof not found at $DP (set DISTROPROOF)" >&2; exit 1; }
[[ "$(cat /sys/kernel/sched_ext/state 2>/dev/null)" == enabled ]] && { echo "host sched_ext enabled: a campaign runs, refusing" >&2; exit 1; }

OUT="$VM/results/$(date -u +%Y%m%dT%H%M%SZ)"; mkdir -p "$OUT"
echo "results -> $OUT"
{
  echo "commit=$(git -C "$ROOT" rev-parse HEAD)"
  echo "dirty_files=$(git -C "$ROOT" status --porcelain | wc -l)"
  echo "host_kernel=$(uname -r)"
  echo "host_cpu=$(lscpu | sed -n 's/^Model name: *//p')"
  echo "host_nproc=$(nproc)"
  echo "qemu=$(qemu-system-x86_64 --version | head -1)"
  echo "distroproof=$("$DP" --version 2>&1 | head -1) ($(git -C "$(dirname "$DP")/../../.." rev-parse --short HEAD 2>/dev/null))"
  echo "duration_s=$DUR"
  echo "started_utc=$(date -u +%FT%TZ)"
} >"$OUT/campaign.env"
(cd "$VM/build/bin" && sha256sum aegis-sched wakeup-probe synth-load) >"$OUT/binaries.sha256"
"$VM/build/bin/aegis-sched" --version >>"$OUT/campaign.env" 2>&1

# AEGIS_VM_DUR reaches the guest through the copied file (distroproof has no per-run env here).
echo "$DUR" >"$VM/.dur"
if [[ -n "$HOGF" ]]; then echo "$HOGF" >"$VM/.hog"; echo "hog_forced=$HOGF" >>"$OUT/campaign.env"; else rm -f "$VM/.hog"; fi
rm -rf "$VM/.distroproof/collect"

names() { # names <min cpus> <max cpus>: targets of distroproof.toml in that vCPU range
  awk -v lo="$1" -v hi="$2" '
    /^\[\[target\]\]/ { if (n != "") print n "\t" c; n = ""; c = 4 }
    /^name *=/ { gsub(/[" ]/, "", $0); sub(/^name=/, "", $0); n = $0 }
    /^cpus *=/ { gsub(/ /, "", $0); sub(/^cpus=/, "", $0); c = $0 }
    /^\[run\]/ { if (n != "") print n "\t" c; n = "" }
  ' "$VM/distroproof.toml" | awk -F'\t' -v lo="$1" -v hi="$2" '$2 >= lo && $2 <= hi { print $1 }'
}
keep() { # filter by --only
  if [[ -z "$ONLY" ]]; then cat; else grep -Fx -f <(tr , '\n' <<<"$ONLY"); fi
}
rc_all=0
pass() { # pass <label> <jobs> <min cpus> <max cpus>
  local sel; sel="$(names "$3" "$4" | keep | paste -sd,)"
  [[ -n "$sel" ]] || return 0
  echo "== pass $1 (jobs $2): $sel"
  (cd "$VM" && "$DP" up --no-tui --jobs "$2" --only "$sel" \
      --json "$OUT/matrix-$1.json" --markdown "$OUT/matrix-$1.md" -v) \
      >"$OUT/up-$1.out" 2>"$OUT/progress-$1.log"
  local rc=$?; echo "pass $1: distroproof exit $rc" | tee -a "$OUT/campaign.env"
  (( rc == 0 )) || rc_all=1
}
pass small 4 1 4
pass c8 2 5 8
pass c16 1 9 16
echo "finished_utc=$(date -u +%FT%TZ)" >>"$OUT/campaign.env"
rm -f "$VM/.dur" "$VM/.hog"
mkdir -p "$OUT/collect"
cp -a "$VM/.distroproof/collect/." "$OUT/collect/" 2>/dev/null
python3 "$VM/summarize.py" "$OUT" >"$OUT/summary.md" && echo "summary -> $OUT/summary.md"
exit $rc_all
