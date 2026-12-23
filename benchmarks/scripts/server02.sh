#!/usr/bin/env bash
# Aegis — SERVER-02: service benchmarks with per-request ground truth (docs/server-roadmap.md).
#
#   benchmarks/scripts/server02.sh [--reps 3] [--scheds eevdf,eevdf-cg,aegis,aegis-srv,aegis-x]
#                                  [--only V1,V2,V3,V4,V5,M1,M2,L1,L2] [--duration 15] [--rqwait]
#                                  [--switch-all] [--lock-impl std|pthread]
#   aegis = binary default (p10); aegis-srv = default + --cgroup-weight --cgroup-max
#   ("Server minimal"); aegis-x = default + $AEGIS_X.
#   scx-layered = third_party/scx scx_layered (sudoers 52-aegis-layered), one Open layer per
#   tenant cgroup (CgroupContains srv02-api / srv02-batch) with the tenants' weights, plus an
#   Open catch-all layer; restarted for each scenario since the weights change. It has no
#   partial mode: it needs --switch-all (every task of the machine on sched_ext, kernel.sysrq
#   enabling SysRq-S; standing user authorisation 2026-11-17), and then Aegis runs
#   --switch-all --attended-host and no workload is wrapped in chrt.
#   eevdf = no cgroup weights; every other configuration runs the tenants in user scopes with
#   the weights below (Aegis honours them only with --cgroup-weight).
#   eevdf-idle = eevdf-cg with the batch tenant (stress-ng) under SCHED_IDLE (chrt -i 0): the
#   tuned-EEVDF baseline (literature: Arpaci-Dusseau, arXiv 2611.23655). Task SCHED_IDLE only
#   acts inside the batch cgroup: against the API cgroup the batch group keeps its weight.
#   eevdf-cgidle = eevdf-idle with the batch cgroup idle too (CPUWeight=idle -> cpu.idle=1, the
#   group-level SCHED_IDLE; no root needed).
#
# Each tenant is one process in its own transient user scope (systemd-run --user --scope; the
# cpu controller is delegated to the user manager, no root needed). Measured processes run under
# the scheduler (chrt -e 0) except for eevdf*. Scenarios (synth-load svc, see workloads/src/svc.rs):
#   V1 chain over unix sockets, closed loop: api:4:20,db:2:30, 24 clients
#   V2 same over TCP loopback
#   V3 api:4:10,work:8:40,db:2:20:lock, open loop at 50% of the calibrated capacity
#   V4 V3 at 80% of capacity + N stress-ng hogs (same policy)        -> chain under contention
#   V5 V3 at 50% of capacity + 2N hogs
#   M1 tenants: V3-api at 50% (weight 100) + batch N hogs (weight 100)
#   M2 same, batch weight 400 (the API tenant is entitled to 20% of the CPU)
#   L1 M1 + 4 background threads inside the API process that take the db stage's mutex
#      (--bg-lock 4:2000:100: 2 ms of CPU outside, 100 us inside), at nice 19, or SCHED_IDLE
#      for eevdf-idle: lock-holder inversion (literature: UFS, arXiv 2605.02377)
#   L2 control of L1: same background CPU, the lock held 1 us (--bg-lock 4:2100:1)
# --lock-impl pthread: the lock stage and the --bg-lock holders use a glibc pthread mutex instead
# of Rust's std mutex (svc --lock-impl; glibc records the owner, which Aegis --futex-boost reads).
# Capacity: one closed-loop run of the V3 chain with 48 clients under EEVDF at the start of the
# campaign (calibration.json); open-loop rates are fractions of it. SLO for slo_ok: 1 ms.
# --rqwait: one extra, separate round per scheduler with bpftrace measuring run-queue wait
# (wakeup or preemption -> switch-in) of every svc-* thread (H-B0); never mixed with the
# measured rounds (observer effect).
set -uo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
A="$ROOT/target/release/aegis-sched"; SYN="$ROOT/target/release/synth-load"
LAY="$ROOT/third_party/scx/target/release/scx_layered"; SWITCH_ALL=0; LPRE=false
LOCK_IMPL=std; REPS=3; SCHEDS="eevdf,eevdf-cg,aegis,aegis-srv"; ONLY="V1,V2,V3,V4,V5,M1,M2"; DUR=15; RQWAIT=0; DRY=0
while [[ $# -gt 0 ]]; do
  case "$1" in
    --reps) REPS="$2"; shift 2 ;; --scheds) SCHEDS="$2"; shift 2 ;; --only) ONLY="$2"; shift 2 ;;
    --duration) DUR="$2"; shift 2 ;; --rqwait) RQWAIT=1; shift ;; --dry-run) DRY=1; shift ;;
    --switch-all) SWITCH_ALL=1; shift ;;
    --lock-impl) LOCK_IMPL="$2"; shift 2 ;;
    --layered-preempt) LPRE=true; shift ;; # scx_layered: the api layer preempts (latency tenant)
    -h|--help) sed -n '2,34p' "$0"; exit 0 ;; *) echo "unknown argument $1" >&2; exit 2 ;;
  esac
done
N=$(nproc)
CHAIN3="api:4:10,work:8:40,db:2:20:lock"
W_API=100; W_BATCH_M1=100; W_BATCH_M2=400; SLO_US=1000

IFS=, read -ra SL <<<"$SCHEDS"; IFS=, read -ra RL <<<"$ONLY"
source "$ROOT/benchmarks/scripts/lib/scx.sh"
for s in "${SL[@]}"; do case "$s" in eevdf|eevdf-cg|eevdf-idle|eevdf-cgidle|aegis|aegis-srv|aegis-x) ;;
  scx-layered) [[ -x "$LAY" ]] || { echo "missing $LAY (cargo build --release -p scx_layered in third_party/scx)" >&2; exit 1; }
    sudo -n -l "$LAY" >/dev/null 2>&1 || { echo "scx-layered: sudo -n not allowed for $LAY" >&2; exit 1; }
    ((SWITCH_ALL)) || { echo "scx-layered has no partial mode: add --switch-all" >&2; exit 2; } ;;
  scx-*) scx_check "$s" ;;  # published scx schedulers, default settings (lib/scx.sh)
  *) echo "unknown scheduler $s" >&2; exit 2 ;; esac; done
SWA=()
if ((SWITCH_ALL)); then
  v=$(cat /proc/sys/kernel/sysrq)
  (( v == 1 || (v & 0x100) )) || { echo "--switch-all: kernel.sysrq=$v does not enable SysRq-S" >&2; exit 1; }
  SWA=(--switch-all --attended-host)
fi
for r in "${RL[@]}"; do case "$r" in V1|V2|V3|V4|V5|M1|M2|L1|L2) ;; *) echo "unknown scenario $r" >&2; exit 2 ;; esac; done
[[ "$DUR" =~ ^[0-9]+$ ]] && ((DUR >= 5 && DUR <= 300)) || { echo "--duration must be 5..300 s" >&2; exit 2; }
for b in "$A" "$SYN"; do [[ -x "$b" ]] || { echo "missing $b (make build)" >&2; exit 1; }; done
for t in stress-ng jq systemd-run systemctl python3; do command -v "$t" >/dev/null || { echo "missing tool $t" >&2; exit 1; }; done
"$SYN" svc --stages "$CHAIN3" --duration 1s --help >/dev/null 2>&1 || { echo "synth-load has no svc mode (rebuild)" >&2; exit 1; }
if ((DRY)); then echo "dry run OK: scheds=${SL[*]} scenarios=${RL[*]} reps=$REPS duration=${DUR}s rqwait=$RQWAIT switch_all=$SWITCH_ALL"; exit 0; fi
[[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { echo "sched_ext not disabled" >&2; exit 1; }
sudo -n "$A" --version >/dev/null || { echo "sudo -n aegis-sched not allowed" >&2; exit 1; }
((RQWAIT)) && { sudo -n /usr/bin/bpftrace --version >/dev/null 2>&1 || { echo "sudo -n bpftrace not allowed" >&2; exit 1; }; }

OUT="$ROOT/benchmarks/results/$(date -u +%Y%m%dT%H%M%SZ)-server02"; mkdir -p "$OUT/raw"
echo "results -> $OUT"
"$ROOT/scripts/preflight.sh" --quiet --json "$OUT/machine.json" >/dev/null 2>&1 || true

SPID=""
# CgroupRegex, not CgroupContains: in scx_layered 1.1.4 CgroupContains matched no task (a
# 2026-11-19 test: a stress-ng in srv02-api-*.scope stayed in the catch-all layer; the regex
# matcher, resolved in user space, placed it).
layered_spec() { # $1 file $2 api weight $3 batch weight
  jq -n --argjson wa "$2" --argjson wb "$3" --argjson pre "$LPRE" '[
    {name:"api", matches:[[{CgroupRegex:"srv02-api-"}]], kind:{Open:{weight:$wa, preempt:$pre}}},
    {name:"batch", matches:[[{CgroupRegex:"srv02-batch-"}]], kind:{Open:{weight:$wb}}},
    {name:"rest", matches:[[]], kind:{Open:{}}}]' >"$1"
}
start_sched() { # $1 sched $2 tag [$3 api weight $4 batch weight: scx-layered]
  local xa=()
  case "$1" in
    eevdf|eevdf-cg|eevdf-idle|eevdf-cgidle) return 0 ;;
    scx-layered)
      layered_spec "$OUT/raw/$2.layered.json" "${3:-100}" "${4:-100}"
      timeout -s INT -k 5 3600 sudo -n "$LAY" "f:$OUT/raw/$2.layered.json" ${LAYERED_EXTRA:-} >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$!
      for _ in $(seq 150); do [[ "$(cat /sys/kernel/sched_ext/state)" == enabled ]] && return 0; sleep 0.1; done
      echo "scheduler $1 did not enable" >&2; return 1 ;;
    scx-*)
      scx_start "$1" "$OUT/raw/$2.loader.log" 3600
      for _ in $(seq 150); do [[ "$(cat /sys/kernel/sched_ext/state)" == enabled ]] && return 0; sleep 0.1; done
      echo "scheduler $1 did not enable" >&2; return 1 ;;
    aegis) ;;
    aegis-srv) xa=(--cgroup-weight --cgroup-max) ;;
    aegis-x) read -ra xa <<<"${AEGIS_X:-}" ;;
  esac
  sudo -n "$A" start "${SWA[@]}" "${xa[@]}" --duration 3600 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$!
  for _ in $(seq 100); do [[ "$(cat /sys/kernel/sched_ext/state)" == enabled ]] && return 0; sleep 0.1; done
  echo "scheduler $1 did not enable" >&2; return 1
}
stop_sched() {
  case "$1" in
    eevdf*) ;;
    scx-layered) sudo -n /usr/bin/pkill -INT -x scx_layered 2>/dev/null ;;
    scx-*) scx_stop "$1" ;;
    *) sudo -n "$A" stop >/dev/null 2>&1 ;;
  esac
  [[ -n "$SPID" ]] && wait "$SPID" 2>/dev/null; SPID=""
  for _ in $(seq 50); do [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] && return 0; sleep 0.1; done
  sudo -n "$ROOT/scripts/recover.sh" --apply >/dev/null 2>&1
}
cleanup() {
  [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { sudo -n "$A" stop >/dev/null 2>&1; sudo -n /usr/bin/pkill -INT -x scx_layered 2>/dev/null; for x in flash bpfland cosmos lavd p2dq rusty rustland; do sudo -n /usr/bin/pkill -INT -x "scx_$x" 2>/dev/null; done; sleep 1; sudo -n "$ROOT/scripts/recover.sh" --apply >/dev/null 2>&1; }
  systemctl --user stop 'srv02-*.scope' >/dev/null 2>&1 || true
}
trap cleanup EXIT
trap 'echo interrupted; exit 130' INT TERM

# tenant NAME WEIGHT LOG -- CMD...: run CMD in scope srv02-NAME (weight only when WEIGHTED=1)
tenant() {
  local name="$1" w="$2" log="$3"; shift 4
  local props=(); ((WEIGHTED)) && props=(-p "CPUWeight=$w")
  systemd-run --user --scope --quiet --collect --unit "srv02-$name-$$" "${props[@]}" -- "$@" >"$log" 2>"$log.err"
}
cg_usage() { # $1 unit -> usage_usec (or empty)
  local cg; cg=$(systemctl --user show -p ControlGroup --value "$1" 2>/dev/null)
  [[ -n "$cg" && -r "/sys/fs/cgroup$cg/cpu.stat" ]] && awk '$1=="usage_usec"{print $2}' "/sys/fs/cgroup$cg/cpu.stat"
}
# sample each tenant's CPU over [2 s, DUR-1 s] into $1 (JSON lines)
cg_window() {
  local out="$1"; shift; local -A u0
  sleep 2; for n in "$@"; do u0[$n]=$(cg_usage "srv02-$n-$$.scope"); done
  sleep $((DUR - 3)); for n in "$@"; do
    local u1; u1=$(cg_usage "srv02-$n-$$.scope")
    jq -nc --arg t "$n" --arg a "${u0[$n]:-}" --arg b "${u1:-}" --argjson w $((DUR - 3)) \
      '{tenant:$t, usage_usec:(if $a=="" or $b=="" then null else (($b|tonumber)-($a|tonumber)) end), window_s:$w}' >>"$out"
  done
}

BT='tracepoint:sched:sched_wakeup,tracepoint:sched:sched_wakeup_new /strncmp(args.comm, "svc-", 4) == 0/ { @w[args.pid] = nsecs; }
tracepoint:sched:sched_switch {
  if (args.prev_state == 0 && strncmp(args.prev_comm, "svc-", 4) == 0) { @w[args.prev_pid] = nsecs; }
  $t = @w[args.next_pid];
  if ($t) { @rq_us[args.next_comm] = hist((nsecs - $t) / 1000); @rq_sum[args.next_comm] = sum(nsecs - $t); @rq_n[args.next_comm] = count(); delete(@w[args.next_pid]); }
}
interval:s:'$((DUR + 4))' { exit(); }'

run_scenario() { # $1 sched $2 rep $3 scenario $4 base $5 label
  local r="$3" base="$4" lbl="$5" rc=0 hp="" bp="" seed="$2"
  local rate50=$((CAP / 2)) rate80=$((CAP * 4 / 5))
  case $r in
    V1) tenant api $W_API "$base.svc.json" -- "${PFX[@]}" "$SYN" svc --duration "${DUR}s" --slo-us $SLO_US --stages api:4:20,db:2:30 --clients 24 --seed "$seed" --label "$lbl" & hp=$! ;;
    V2) tenant api $W_API "$base.svc.json" -- "${PFX[@]}" "$SYN" svc --duration "${DUR}s" --slo-us $SLO_US --stages api:4:20,db:2:30 --clients 24 --transport tcp --seed "$seed" --label "$lbl" & hp=$! ;;
    V3|V4|V5|M1|M2|L1|L2)
      local rate=$rate50 hogs=0 wb=$W_BATCH_M1 bgl=()
      [[ $r == V4 ]] && { rate=$rate80; hogs=$N; }; [[ $r == V5 ]] && hogs=$((2 * N))
      [[ $r == M1 || $r == M2 || $r == L* ]] && hogs=$N; [[ $r == M2 ]] && wb=$W_BATCH_M2
      local bspec=4:2000:100; [[ $r == L2 ]] && bspec=4:2100:1
      [[ $r == L* ]] && { bgl=(--bg-lock $bspec:nice); [[ $1 == eevdf-idle || $1 == eevdf-cgidle ]] && bgl=(--bg-lock $bspec:idle); }
      local bpfx=("${PFX[@]}"); [[ $1 == eevdf-idle || $1 == eevdf-cgidle ]] && bpfx=(chrt -i 0)
      [[ $1 == eevdf-cgidle ]] && wb=idle
      ((hogs)) && { tenant batch "$wb" "$base.stress.log" -- "${bpfx[@]}" stress-ng --cpu "$hogs" --timeout "$((DUR + 2))s" --metrics --yaml "$base.stress.yaml" -q & bp=$!; }
      sleep 1
      tenant api $W_API "$base.svc.json" -- "${PFX[@]}" "$SYN" svc --duration "${DUR}s" --slo-us $SLO_US --stages "$CHAIN3" --clients 48 --rate "$rate" --timeout-ms 200 --seed "$seed" --label "$lbl" --trace "$base.trace.jsonl" --trace-every 50 --lock-impl "$LOCK_IMPL" "${bgl[@]}" & hp=$! ;;
  esac
  local tn=(api); [[ $r == V4 || $r == V5 || $r == M* || $r == L* ]] && tn=(api batch)
  cg_window "$base.cg.jsonl" "${tn[@]}" & local cw=$!
  wait "$hp"; rc=$?; [[ -n "$bp" ]] && wait "$bp"; wait "$cw" 2>/dev/null
  jq -nc --arg sched "$1" --argjson rep "$2" --arg sc "$r" --arg base "$base" --argjson rc "$rc" --argjson cap "$CAP" \
    '{sched:$sched, rep:$rep, scenario:$sc, base:$base, rc:$rc, capacity:$cap}' >>"$OUT/runs.jsonl"
}

# capacity calibration (EEVDF, no weights, closed loop, 48 clients)
PFX=(); WEIGHTED=0
"$SYN" svc --duration 10s --stages "$CHAIN3" --clients 48 --label calib >"$OUT/raw/calibration.svc.json" 2>/dev/null || { echo "calibration failed" >&2; exit 1; }
CAP=$(jq -r '.totals.requests_per_s|floor' "$OUT/raw/calibration.svc.json")
[[ "$CAP" =~ ^[0-9]+$ ]] && ((CAP > 1000)) || { echo "bad capacity $CAP" >&2; exit 1; }
echo "capacity: $CAP req/s"

jq -n --arg c "$(git -C "$ROOT" rev-parse HEAD)" --arg d "$(git -C "$ROOT" status --porcelain | wc -l)" \
   --arg scheds "$SCHEDS" --arg only "$ONLY" --argjson reps "$REPS" --argjson n "$N" --argjson cap "$CAP" \
   --argjson dur "$DUR" --argjson rqw "$RQWAIT" --arg chain "$CHAIN3" --argjson swa "$SWITCH_ALL" --argjson lpre "$LPRE" --arg lki "$LOCK_IMPL" \
   '{schema:"aegis.server02/v1", aegis_x:($ENV.AEGIS_X // ""), commit:$c, dirty_files:($d|tonumber), schedulers:($scheds|split(",")),
     scenarios:($only|split(",")), reps:$reps, nproc:$n, capacity_rps:$cap, duration_s:$dur, rqwait:($rqw==1), switch_all:($swa==1), layered_preempt:$lpre, chain3:$chain, lock_impl:$lki,
     weights:{api:100, batch_m1:100, batch_m2:400}, slo_us:1000,
     order:"scheduler order rotated by one position each round"}' >"$OUT/campaign.json"

TOTAL=$REPS; ((RQWAIT)) && TOTAL=$((REPS + 1))
for rep in $(seq 1 "$TOTAL"); do
  k=$(( (rep - 1) % ${#SL[@]} )); ORDER=("${SL[@]:k}" "${SL[@]:0:k}")
  rqw=0; ((RQWAIT && rep > REPS)) && rqw=1
  for s in "${ORDER[@]}"; do
    tag="r$rep-$s"; ((rqw)) && tag="rq-$s"; echo "== round $rep: $s$( ((rqw)) && echo ' (rq-wait)')"
    per=0; [[ "$s" == scx-layered ]] && per=1   # restarted per scenario (weights)
    ((per)) || start_sched "$s" "$tag" || { stop_sched "$s"; exit 1; }
    PFX=(); [[ "$s" != eevdf* && "$s" != scx-* ]] && ! ((SWITCH_ALL)) && PFX=(chrt -e 0)
    WEIGHTED=1; [[ "$s" == eevdf ]] && WEIGHTED=0
    for r in "${RL[@]}"; do
      base="$OUT/raw/$tag-$r"; BTP=""
      if ((per)); then
        wb=$W_BATCH_M1; [[ $r == M2 ]] && wb=$W_BATCH_M2
        start_sched "$s" "$tag-$r" "$W_API" "$wb" || { stop_sched "$s"; exit 1; }
      fi
      if ((rqw)); then sudo -n /usr/bin/bpftrace -e "$BT" >"$base.rq.txt" 2>"$base.rq.err" & BTP=$!; sleep 1; fi
      run_scenario "$s" "$rep" "$r" "$base" "$tag-$r"
      [[ -n "$BTP" ]] && wait "$BTP" 2>/dev/null
      if ((per)); then
        stop_sched "$s"
        grep -qi "unregistered from user space" "$OUT/raw/$tag-$r.loader.log" || echo "$tag-$r: $(grep -iE 'exit|error|stall' "$OUT/raw/$tag-$r.loader.log" | tail -2 | tr '\n' ' ')" >>"$OUT/ejections.txt"
      fi
      echo "   $r done"
    done
    [[ "$s" == aegis* ]] && cp /run/aegis-sched/stats.json "$OUT/raw/$tag.aegis-stats.before-stop.json" 2>/dev/null
    ((per)) || stop_sched "$s"
    [[ "$s" == aegis* ]] && cp /run/aegis-sched/stats.json "$OUT/raw/$tag.aegis-stats.json" 2>/dev/null
    [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { echo "!! not disabled after $s" >&2; exit 1; }
  done
done
echo "done: $OUT"
