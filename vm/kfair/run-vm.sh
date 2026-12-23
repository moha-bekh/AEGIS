#!/usr/bin/env bash
# Phase 28: boot the in-kernel Aegis kernel in QEMU/KVM (no sudo, nothing installed on the host)
# and run the guest plan. Run through devlock (the VM is a load on the host):
#   DEVLOCK_AGENT=kport scripts/devlock.sh build -- vm/kfair/run-vm.sh --mode main --rounds 3
# Modes:
#   main      configurations eevdf, kaegis, scx, rotated by one position per round
#   ablation  kaegis and abl-<FEATURE> (all AEGIS_* on but one), rotated
#   smoke     one short round of eevdf, kaegis, scx (W1 and W4 only)
#   mech      eevdf, scxsimple (aegis-sched --policy simple: sched_ext mechanism control), scx,
#             kaegis on W1, W3, W4, W5
#   qw        eevdf, kaegis, scx, scxqw (scx + --queued-wakeup: ttwu wakelist allowed), W1-W7
#   prof      Phase 42: eevdf, scxsimple, scx, scxsimpleall (switch-all) on W4, W5, each workload run twice under perf
#             (perf stat -a counts, then perf record -a -g; throughput of these runs is perturbed)
#   cost      Phase 42: eevdf, scxsimple, scx on W4, W5 with the patched kernel's per-hook cost
#             accounting on (raw/*.cost.txt; the clock reads perturb throughput)
#   bore      paper v1 R6: eevdf (sched_bore=0), bore, scx on the BORE kernel, b8 workloads (KBASE=v7.3.5)
#   ab        Phase 42: eevdf, scxsimple, scxsimple_k, scx, scx_k on W4, W5 (<cfg>_k = same with
#             the patched kernel's sched_ext fast path enabled at runtime, needs the scx-rpc-cost kernel)
# Env: KSRC, KOBJ (kernel), KAPPEND (extra kernel arguments, e.g. aegis=1 for KERN-02 A2), BINDIR (guest binaries, default $ROOT/target/release), OUTROOT
# (results go to $OUTROOT/vm/results, default $ROOT), CFGS_OVERRIDE (space-separated configurations).
# Results: vm/results/<UTC>-kfair[-<mode>]/ (campaign.json, plan.sh, runs.jsonl, raw/, logs,
# summary.md from vm/kfair/summary.py).
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"; ROOT="$(cd "$HERE/../.." && pwd)"
KSRC="${KSRC:-~/dev/AEGIS-kernel}"; KOBJ="${KOBJ:-~/dev/AEGIS-kbuild-7.3}"
BINDIR="${BINDIR:-$ROOT/target/release}"; OUTROOT="${OUTROOT:-$ROOT}"; PROF=0
THREADS=1; MODE=main; ROUNDS=3; SMP=16; SOCKETS=2; MEM=8G; WORKLOADS=""; ABL=""; TIMEOUT_MIN=45
while [[ $# -gt 0 ]]; do
  case "$1" in
    --mode) MODE="$2"; shift 2 ;; --rounds) ROUNDS="$2"; shift 2 ;; --smp) SMP="$2"; shift 2 ;;
    --sockets) SOCKETS="$2"; shift 2 ;; --threads) THREADS="$2"; shift 2 ;; --mem) MEM="$2"; shift 2 ;; --workloads) WORKLOADS="$2"; shift 2 ;;
    --ablate) ABL="$2"; shift 2 ;; --timeout-min) TIMEOUT_MIN="$2"; shift 2 ;;
    -h|--help) sed -n '2,20p' "$0"; exit 0 ;; *) echo "unknown argument $1" >&2; exit 2 ;;
  esac
done
BZ="$KOBJ/arch/x86/boot/bzImage"
[[ -f "$BZ" ]] || { echo "missing $BZ (vm/kfair/build-kernel.sh)" >&2; exit 1; }
[[ -w /dev/kvm ]] || { echo "/dev/kvm not writable" >&2; exit 1; }

case "$MODE" in
  main) CFGS=(eevdf kaegis scx); : "${WORKLOADS:=W1,W2,W3,W4,W5,W6,W7}" ;;
  ablation) CFGS=(kaegis); for f in ${ABL:-LAT_SLICE PREEMPT VICTIM TICK LAT_TIMER HEAD SYNC KTHREAD}; do CFGS+=("abl-$f"); done
            : "${WORKLOADS:=W1,W2,W3,W4,W5}" ;;
  smoke) CFGS=(eevdf kaegis scx); ROUNDS=1; : "${WORKLOADS:=W1,W4}" ;;
  b8) CFGS=(eevdf kaegis scx); : "${WORKLOADS:=W1,W2,W3,W4,W5,W6,W8,W9}" ;;  # plan step 8 (kernel 7.3.5 + ADR 0026/0030/0035/0036)
  bore) CFGS=(eevdf bore scx); : "${WORKLOADS:=W1,W2,W3,W4,W5,W6,W8,W9}" ;;  # paper v1 R6: BORE kernel (KSRC/KOBJ of the BORE build), eevdf = sched_bore 0
  pabl) CFGS=(eevdf kaegis kpick); for f in ${ABL:-LAT_SLICE PREEMPT VICTIM TICK LAT_TIMER HEAD SYNC KTHREAD PREEMPT_UNKNOWN PREEMPT_MIXED CHURN LATCAP AUTOBG}; do CFGS+=("pabl-$f"); done
        : "${WORKLOADS:=W3,W10,W11}" ;;  # KERN-02: which aegis2 feature costs hackbench, the replay and the service chain
  pick) CFGS=(eevdf kaegis kpick); : "${WORKLOADS:=W1,W2,W3,W4,W5,W6,W8,W9}" ;;  # KERN-02 A3 (AEGIS_PICK)
  mech) CFGS=(eevdf scxsimple scx kaegis); : "${WORKLOADS:=W1,W3,W4,W5}" ;;
  qw) CFGS=(eevdf kaegis scx scxqw); : "${WORKLOADS:=W1,W2,W3,W4,W5,W6,W7}" ;;
  prof) CFGS=(eevdf scxsimple scx scxsimpleall); PROF=1; : "${WORKLOADS:=W4,W5}" ;;
  ab) CFGS=(eevdf scxsimple scxsimple_k scx scx_k); : "${WORKLOADS:=W4,W5}" ;;
  cost) CFGS=(eevdf scxsimple scx); COST=1; : "${WORKLOADS:=W4,W5}" ;;
  *) echo "unknown mode $MODE" >&2; exit 2 ;;
esac
[[ -n "${CFGS_OVERRIDE:-}" ]] && read -r -a CFGS <<<"$CFGS_OVERRIDE"
RUNS=""
for r in $(seq 1 "$ROUNDS"); do
  n=${#CFGS[@]}; off=$(( (r - 1) % n ))
  for i in $(seq 0 $((n - 1))); do RUNS+="r$r:${CFGS[$(( (i + off) % n ))]} "; done
done

OUT="$OUTROOT/vm/results/$(date -u +%Y%m%dT%H%M%SZ)-kfair-$MODE"; mkdir -p "$OUT/raw"
# Guest binaries: a snapshot, so a rebuild of target/ during the run cannot change them
BIN="$KOBJ/guest-bin/$(basename "$OUT")"; mkdir -p "$BIN"
for b in aegis-sched wakeup-probe synth-load; do cp "$BINDIR/$b" "$BIN/"; done
[[ -f "$ROOT/target/gameshim.so" ]] && cp "$ROOT/target/gameshim.so" "$BIN/"  # W10 (0 A.D. turn log)
# Phase 42: upstream tools/sched_ext loaders of the kernel branch, when built
for b in scx_null scx_nullsel scx_simple; do
  [[ -x "$KSRC/tools/sched_ext/build/bin/$b" ]] && cp "$KSRC/tools/sched_ext/build/bin/$b" "$BIN/"
done
N=$SMP
cat >"$OUT/plan.sh" <<EOF
RUNS="$RUNS"
WORKLOADS="$WORKLOADS"
BIN="$BIN"
PROBE_S=10
MSG_G=$N
MSG_L=5000
RPC_C=$N
RPC_S=$(( (N + 5) / 6 ))
RPC_D=10
REPLAY="$ROOT/benchmarks/data/0ad/mainland-4petra-2000.txt"
PROF=$PROF
PERF_EV=${PERF_EV:-cycles}
COST=${COST:-0}
KNOB=${KNOB:-1}
EOF
sha() { sha256sum "$1" | cut -d' ' -f1; }
patch_sha=$(git -C "$KSRC" diff v7.2.11 | sha256sum | cut -d' ' -f1)  # working tree vs v7.2.11
jq -n --arg commit "$(git -C "$ROOT" rev-parse HEAD)" --arg kbranch "$(git -C "$KSRC" rev-parse --abbrev-ref HEAD)" --arg bindir "$BINDIR" --arg dirty "$(git -C "$ROOT" status --porcelain | wc -l)" \
  --arg kcommit "$(git -C "$KSRC" rev-parse HEAD)" --arg kdirty "$(git -C "$KSRC" status --porcelain | wc -l)" \
  --arg patch "$patch_sha" --arg kcfg "$(sha "$KOBJ/.config")" --arg bz "$(sha "$BZ")" \
  --arg qemu "$(qemu-system-x86_64 --version | head -1)" --arg host "$(uname -r)" --arg hnproc "$(nproc)" \
  --arg mode "$MODE" --arg runs "$RUNS" --arg wl "$WORKLOADS" --arg smp "$SMP" --arg sockets "$SOCKETS" --arg threads "$THREADS" --arg mem "$MEM" \
  --arg a "$(sha "$BIN/aegis-sched")" --arg p "$(sha "$BIN/wakeup-probe")" --arg s "$(sha "$BIN/synth-load")" \
  --arg stress "$(stress-ng --version 2>&1 | head -1)" --arg perf "$(perf --version 2>&1)" \
  '{schema:"aegis.kfair/v1", commit:$commit, dirty_files:($dirty|tonumber),
    bindir:$bindir, kernel:{base:"v7.2.11", branch:$kbranch, commit:$kcommit, dirty_files:($kdirty|tonumber), patch_sha256:$patch,
            config_sha256:$kcfg, bzimage_sha256:$bz},
    qemu:$qemu, host_kernel:$host, host_nproc:($hnproc|tonumber),
    vm:{smp:($smp|tonumber), sockets:($sockets|tonumber), threads_per_core:($threads|tonumber), mem:$mem, cpu:"host", accel:"kvm"},
    mode:$mode, runs:($runs|split(" ")|map(select(.!=""))), workloads:($wl|split(",")),
    order:"configurations rotated by one position per round",
    binaries:{"aegis-sched":$a, "wakeup-probe":$p, "synth-load":$s}, stress_ng:$stress, perf:$perf,
    probe:{period:"1ms", jitter:"1ms", duration_s:10}}' >"$OUT/campaign.json"
cp "$KOBJ/.config" "$OUT/kernel.config"
git -C "$KSRC" diff "${KBASE:-v7.2.11}" >"$OUT/kernel.patch"
echo "results -> $OUT"
echo "runs: $RUNS"

CORES=$(( SMP / SOCKETS / THREADS ))
set +e
timeout --kill-after=30s "${TIMEOUT_MIN}m" qemu-system-x86_64 \
  -name kfair -machine q35,accel=kvm -cpu host -m "$MEM" \
  -smp "$SMP,sockets=$SOCKETS,cores=$CORES,threads=$THREADS" \
  -kernel "$BZ" \
  -append "console=ttyS0 loglevel=4 panic=-1 root=rootfs rootfstype=9p rootflags=trans=virtio,version=9p2000.L,msize=262144,cache=loose ro init=$HERE/guest-init.sh${KAPPEND:+ $KAPPEND}" \
  -fsdev local,id=rootfs,path=/,security_model=none,readonly=on,multidevs=remap \
  -device virtio-9p-pci,fsdev=rootfs,mount_tag=rootfs \
  -fsdev local,id=results,path="$OUT",security_model=none \
  -device virtio-9p-pci,fsdev=results,mount_tag=results \
  -nographic -serial file:"$OUT/console.log" -monitor none -no-reboot -nic none
rc=$?
set -e
echo "qemu exit $rc"
echo "$rc" >"$OUT/qemu.rc"
[[ -f "$OUT/guest.done" ]] || echo "WARNING: guest did not finish (see $OUT/console.log, $OUT/guest.log)" >&2
python3 "$HERE/summary.py" "$OUT" >/dev/null && echo "summary: $OUT/summary.md" || echo "summary failed" >&2
