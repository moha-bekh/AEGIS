#!/usr/bin/env bash
# Phase 01 ABA comparison for ONE slice: EEVDF (A) -> Aegis (X) -> EEVDF (B) -> verdict.
#
#   sudo -v                                   # cache credentials first (the script uses sudo -n)
#   benchmarks/scripts/phase01-aba.sh --slice-us 5000 [--scenario all|ccx0]
#
# Runs as the normal user (campaigns are unprivileged); only `aegis-sched start/stop` use sudo.
# Requires explicit approval (Gate A passed). Aegis is always stopped on exit (trap), with
# recover.sh as fallback. Results: three campaign directories + aba-<UTC>.txt verdict.
set -uo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
A_BIN="$ROOT/target/release/aegis-sched"
P="$ROOT/benchmarks/scripts/phase01.sh"
RES="$ROOT/benchmarks/results"
SLICE=""; SCEN=all; POLICY=adaptive; EXTRA=()
while [[ $# -gt 0 ]]; do
  case "$1" in
    --slice-us) SLICE="$2"; shift 2 ;;
    --scenario) SCEN="$2"; shift 2 ;;
    --policy) POLICY="$2"; shift 2 ;;            # adaptive (default) | simple (Phase 01)
    --aegis-arg) EXTRA+=("$2"); shift 2 ;;       # extra aegis-sched start flag (ablation), repeatable
    -h|--help) sed -n '2,10p' "$0"; exit 0 ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
done
[[ "$SLICE" =~ ^[0-9]+$ ]] || { echo "--slice-us N is required" >&2; exit 2; }
[[ $EUID -ne 0 ]] || { echo "run as your normal user (not root); sudo is used only for aegis-sched" >&2; exit 2; }
"$P" plan --scenario "$SCEN" >/dev/null || exit 2
"$A_BIN" start --dry-run --slice-us "$SLICE" --duration 600 --policy "$POLICY" "${EXTRA[@]}" >/dev/null 2>&1 || { echo "invalid slice for aegis-sched (dry-run failed)" >&2; exit 2; }
"$A_BIN" check >/dev/null || { echo "aegis-sched check failed" >&2; exit 1; }
[[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { echo "sched_ext is not disabled" >&2; exit 1; }
# Works with cached credentials (sudo -v) or the NOPASSWD rule /etc/sudoers.d/50-aegis.
sudo -n "$A_BIN" --version >/dev/null 2>&1 || { echo "sudo cannot run aegis-sched without a password: run 'sudo -v' first" >&2; exit 1; }
# sudo's credential cache expires (Arch default: 5 min) while a campaign runs: refresh it.
( while sleep 60; do sudo -n -v 2>/dev/null || exit; done ) &
KEEPALIVE=$!

source "$ROOT/benchmarks/configs/phase01.conf"
loads_var="SCENARIO_${SCEN}_LOADS"; nl=$(wc -w <<<"${!loads_var}")
CAMPAIGN_S=$((nl * REPS * (DURATION + 4))); AEGIS_DUR=$((CAMPAIGN_S + 90))
newest() { ls -dt "$RES"/*-phase01-"$SCEN"-"$1"* 2>/dev/null | head -1; }

AEGIS_PID=""
# AEGIS_PID is the root-owned sudo process: `kill -0` from this user would fail with EPERM,
# so test liveness through /proc instead.
alive() { [[ -n "$1" && -e "/proc/$1" ]]; }
cleanup() {
  kill "$KEEPALIVE" 2>/dev/null
  if alive "$AEGIS_PID"; then
    sudo -n "$A_BIN" stop || sudo -n "$ROOT/scripts/recover.sh" --apply
    wait "$AEGIS_PID" 2>/dev/null
  fi
  [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || sudo -n "$ROOT/scripts/recover.sh" --apply
}
trap cleanup EXIT
trap 'echo "interrupted"; exit 130' INT TERM

echo "== [A] EEVDF campaign (~${CAMPAIGN_S}s)"
"$P" eevdf --scenario "$SCEN" || exit 1
DIR_A=$(newest eevdf)

echo "== [X] starting aegis (slice ${SLICE}us, max ${AEGIS_DUR}s)"
LOG="$RES/aegis-loader-$(date -u +%Y%m%dT%H%M%SZ)-slice${SLICE}us.log"
sudo -n "$A_BIN" start --slice-us "$SLICE" --duration "$AEGIS_DUR" --policy "$POLICY" "${EXTRA[@]}" >"$LOG" 2>&1 &
AEGIS_PID=$!
for _ in $(seq 100); do
  [[ "$(cat /sys/kernel/sched_ext/state)" == enabled && "$(cat /sys/kernel/sched_ext/root/ops 2>/dev/null)" == aegis ]] && break
  alive "$AEGIS_PID" || break
  sleep 0.1
done
if [[ "$(cat /sys/kernel/sched_ext/root/ops 2>/dev/null)" != aegis ]]; then
  echo "aegis did not enable; loader log: $LOG"; tail -20 "$LOG"; exit 1
fi
# stats.json may be left over (running=false) from a previous run: wait for THIS loader's file.
st_fresh() { jq -e '.running == true' /run/aegis-sched/stats.json >/dev/null 2>&1 &&
  [[ "$(cat /proc/"$(jq -r .pid /run/aegis-sched/stats.json)"/comm 2>/dev/null)" == aegis-sched ]]; }
for _ in $(seq 100); do st_fresh && break; sleep 0.1; done
st_fresh || { echo "aegis enabled but its stats.json never became fresh; loader log: $LOG"; exit 1; }
MARK=$(mktemp); "$P" aegis --scenario "$SCEN"; RC=$?
DIR_X=$(newest "aegis-$POLICY-slice${SLICE}us")
if [[ -z "$DIR_X" || ! "$DIR_X" -nt "$MARK" ]]; then rm -f "$MARK"; echo "aegis campaign produced no results (rc=$RC); loader log: $LOG"; exit 1; fi
rm -f "$MARK"
sudo -n "$A_BIN" stop; wait "$AEGIS_PID"; AEGIS_PID=""
cp /run/aegis-sched/stats.json "$DIR_X/aegis-final-stats.json" 2>/dev/null
cp "$LOG" "$DIR_X/aegis-loader.log" 2>/dev/null
(( RC == 0 )) || { echo "aegis campaign failed (see $DIR_X, $LOG)"; exit 1; }

echo "== [B] EEVDF campaign (~${CAMPAIGN_S}s)"
"$P" eevdf --scenario "$SCEN" || exit 1
DIR_B=$(newest eevdf)

TAGX=$(printf "%s" "${EXTRA[*]}" | tr -c "a-z0-9-" "_" | tr -s "_"); OUT="$RES/aba-$(date -u +%Y%m%dT%H%M%SZ)-$SCEN-$POLICY${TAGX:+-$TAGX}-slice${SLICE}us.txt"
{ echo "A=$DIR_A"; echo "X=$DIR_X"; echo "B=$DIR_B"; echo
  "$P" verdict "$DIR_A" "$DIR_X" "$DIR_B"; echo
  echo "aegis invariants:"; jq -r '.invariants[] | "  \(if .holds then "ok  " elif .exact then "FAIL" else "WARN" end) \(.name): \(.detail)"' "$DIR_X/aegis-final-stats.json" 2>/dev/null
  echo "aegis exit: $(jq -c .exit "$DIR_X/aegis-final-stats.json" 2>/dev/null)"
} | tee "$OUT"
