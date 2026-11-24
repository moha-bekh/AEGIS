#!/usr/bin/env bash
# Phase 20b VM runs (docs/phase-20b-vm.md). Run under:
#   DEVLOCK_AGENT=<name> scripts/devlock.sh build -- vm/p20b-run.sh --cases FILE --only TARGETS [--tag T]
#     [--select REGEX] [--one-vm] [--prefix p29]
# Targets are in vm/p20b-matrix.toml; "-l<S>" in a target name gives S LLCs (vm/p18-qemu.sh).
# By default every case gets its own VM (a guest that hangs only loses its own case) with a
# distroproof timeout of max(DUR,150)+420 s; --one-vm runs the whole file in one VM (old mode).
# The guest announces each step on stdout before running it; distroproof relays it live into
# <case>/progress.log, so a hung case still shows the step it hung at (hosts.tsv: last step).
# --select keeps the cases whose NAME matches the (awk extended) regex.
# Never touches the host scheduler: it only checks that sched_ext is disabled here.
set -euo pipefail
VM="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"; ROOT="$(dirname "$VM")"
DP="${DISTROPROOF:-$HOME/dev/distroproof/target/x86_64-unknown-linux-musl/release/distroproof}"
ONLY=""; CASES=""; JOBS=1; TAG=run; TOML=p20b-matrix.toml; SELECT=""; ONEVM=0; PREFIX=p20b
while (($#)); do
 case "$1" in
 --only) ONLY=$2; shift 2;; --cases) CASES=$2; shift 2;; --jobs) JOBS=$2; shift 2;;
 --tag) TAG=$2; shift 2;; --toml) TOML=$2; shift 2;; --select) SELECT=$2; shift 2;;
 --one-vm) ONEVM=1; shift;; --prefix) PREFIX=$2; shift 2;;
 *) echo "unknown argument: $1" >&2; exit 2;; esac
done
[[ -n "$ONLY" && -r "$CASES" ]] || { echo "need --only TARGETS and --cases FILE" >&2; exit 2; }
for b in aegis-sched wakeup-probe synth-load scale-load; do [[ -x "$VM/build/bin/$b" ]] || { echo "missing $b" >&2; exit 1; }; done
[[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { echo 'host sched_ext not disabled' >&2; exit 1; }
OUT="$VM/results/$(date -u +%Y%m%dT%H%M%SZ)-$PREFIX-$TAG"; mkdir -p "$OUT"
{ echo "commit=$(git -C "$ROOT" rev-parse HEAD)"; echo "kernel=$(uname -r)"; echo "qemu=$(qemu-system-x86_64 --version | head -1)"; echo "rustc=$(rustc --version)"; echo "distroproof=$("$DP" --version)"; echo "started_utc=$(date -u +%FT%TZ)"; echo "only=$ONLY jobs=$JOBS toml=$TOML select=$SELECT one_vm=$ONEVM"; } >"$OUT/campaign.env"
git -C "$ROOT" diff HEAD >"$OUT/worktree.diff"
(cd "$VM/build/bin" && sha256sum ./*) >"$OUT/binaries.sha256"
cp "$VM/p20b-guest.sh" "$VM/$TOML" "$VM/p18-qemu.sh" "$OUT/"
grep -Ev '^[[:space:]]*(#|$)' "$CASES" | { if [[ -n "$SELECT" ]]; then awk -v re="$SELECT" '$1 ~ re'; else cat; fi; } >"$OUT/cases.txt" || :
[[ -s "$OUT/cases.txt" ]] || { echo "no case selected" >&2; exit 2; }
trap 'rm -f "$VM/.p20b-cases" "$VM/.p20b-matrix.toml" "$OUT/.one"' EXIT
echo "results -> $OUT"

# run_vm DIR CASEFILE TIMEOUT_S: one distroproof up, results in DIR; one line in hosts.tsv
run_vm() {
  local dir=$1 cf=$2 to=$3 rc=0 t0 last res
  mkdir -p "$dir"; cp "$cf" "$VM/.p20b-cases"
  sed -E "s/^timeout = .*/timeout = \"${to}s\"/" "$VM/$TOML" >"$VM/.p20b-matrix.toml"
  rm -rf "$VM/.distroproof/collect"; t0=$(date +%s)
  (cd "$VM" && DISTROPROOF_QEMU="$VM/p18-qemu.sh" "$DP" up -f .p20b-matrix.toml --no-tui --jobs "$JOBS" --only "$ONLY" --json "$dir/matrix.json" --markdown "$dir/matrix.md" -v) </dev/null >"$dir/up.out" 2>"$dir/progress.log" || rc=$?
  mkdir -p "$dir/collect"; cp -a "$VM/.distroproof/collect/." "$dir/collect/" 2>/dev/null || :
  last=$(grep -E ' p20b: ' "$dir/progress.log" | tail -1 | sed -E 's/.* p20b: //') || last=""
  res=$(awk 'NR==2 {print $4}' "$dir/up.out" 2>/dev/null) || res=""
  printf '%s\t%s\t%s\t%s\t%s\n' "$(basename "$dir")" "$rc" "$(( $(date +%s) - t0 ))" "${res:-?}" "${last:-none}" >>"$OUT/hosts.tsv"
  echo "$(date -u +%T) $(basename "$dir") rc=$rc result=${res:-?} last: ${last:-none}"
}

if ((ONEVM)); then
  max=0; while read -r _ _ _ _ d _; do ((d > max)) && max=$d; done <"$OUT/cases.txt"
  run_vm "$OUT/all" "$OUT/cases.txt" $(( $(wc -l <"$OUT/cases.txt") * (max + 420) ))
else
  while read -r name mode config scen dur rest; do
    printf '%s %s %s %s %s %s\n' "$name" "$mode" "$config" "$scen" "$dur" "$rest" >"$OUT/.one"
    run_vm "$OUT/cases/$name" "$OUT/.one" $(( (dur > 150 ? dur : 150) + 420 ))
  done <"$OUT/cases.txt"
fi
echo "finished_utc=$(date -u +%FT%TZ)" >>"$OUT/campaign.env"
python3 "$VM/p20b-summary.py" "$OUT" >"$OUT/summary.md" 2>"$OUT/summary.err" || echo "summary failed (see summary.err)"
