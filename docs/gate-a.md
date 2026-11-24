# Gate A — preparing the first sched_ext load

Status: **executed** since 2026-11-13 (sudoers `50-aegis`), before each campaign and each
promotion; results in `benchmarks/results/*-gate-a-*`. (History: first prepared without
loading, for lack of fallback access independent of Tailscale.)

## 1. Safety checks (unprivileged)

| Condition | Result | Evidence |
|---|---|---|
| Dedicated machine | **favorable signs, to be confirmed by the user** | only 1 user; sessions: SSH + `systemd --user` only (no graphical session, `ly` waiting); no listening port outside Tailscale; no container/VM; standard system timers |
| Services to preserve | `tailscaled` (remote access), `NetworkManager`/`wpa_supplicant` (Wi-Fi), **`devctl-fan`** (keeps the GPU fans running), `ufw` | all in `SCHED_OTHER` → **not affected in partial mode** |
| Fallback access independent of Tailscale | **NOT AVAILABLE / NOT VERIFIABLE** | `sshd.service` disabled, no port 22; console: DP screen connected but no local session, physical presence not verifiable by the agent; keyboard SysRq off (`kernel.sysrq=16`); `ufw` active (a LAN sshd might need a rule) |
| `scx_rustland` supports `--partial` | **OK, checked in the code** | `--help`; `scheds/rust/scx_rustland/src/bpf.rs:259-260`: `flags \|= SCX_OPS_SWITCH_PARTIAL` |
| The flag is effective on this kernel | **OK** | the value is read from BTF (`compat.rs: read_enum("scx_ops_flags",…).unwrap_or(0)`); BTF 7.2.11: `SCX_OPS_SWITCH_PARTIAL = 8`. A missing value would have given 0 → **silent** switch-all: `gate-a.sh` re-checks `switch_all == 0` right at activation and aborts otherwise |
| The timeout stops the scheduler | **OK (mechanism), not tested on the real loader** | `scx_rustland`: `ctrlc` feature `termination` → SIGINT/SIGTERM/SIGHUP set `shutdown` → loop exit → `struct_ops.take()` (detaches the link); `timeout -s INT -k 5 30` tested on stand-ins: SIGINT at 30 s (rc 124), SIGKILL at 35 s if ignored (rc 137) |
| `recover.sh` suited to 7.2 | **OK** | sysfs paths `state`, `switch_all`, `root/ops`, `root/events` confirmed in `ext.c` (kobject `"root"`); per-thread census via `ext.enabled` (`debug.c:1427`, readable without root); detection of "violations" (thread on sched_ext without policy 7) |

A peculiarity of `scx_rustland` in partial mode: its process puts itself in `SCHED_EXT`
(`bpf.rs:297`); the BPF code gives it special treatment (`usersched_pid`). It will therefore
legitimately appear in the census of threads on sched_ext.

## 2. Risks of loading without fallback access

In **partial mode**, the risk to remote access is low: tailscaled, the Wi-Fi and the shell
stay in the fair class, and only the probe and the loader are under sched_ext. The residual
risk does not come from the policy but from a **bug in the sched_ext/BPF core of kernel 7.2.11**
(enable/disable path that touches all CPUs, global locks): a freeze or panic
→ the machine becomes unreachable and physical intervention (reboot) is needed. Since no setting
is persistent, a reboot returns to the baseline; there is no risk to data
beyond what an abrupt shutdown implies (btrfs, writes in progress).

| Scenario | Probability (qualitative) | Effect without console | Mitigation |
|---|---|---|---|
| The scheduler refuses to load (verifier, API) | medium | none | logs, `enable_seq` unchanged |
| The policy starves the probe | low | none (test task) | watchdog ≤ 30 s, timeout 30 s |
| The partial flag is ignored → switch-all | very low (checked in BTF) | degraded session ≤ 1 s before abort | immediate `switch_all` check |
| Kernel bug at enable/disable | very low, non-zero | **loss of access until a physical reboot** | only a fallback access |

## 3. Options to lift the block (user decision)

Update 2026-11-13: the user keeps Gate A blocked until a verified LAN OpenSSH access
is set up — procedure: [`lan-ssh-procedure.md`](lan-ssh-procedure.md). The user
says they can reboot the machine remotely: this is a fallback against a kernel freeze
only if it is **out of band** (smart plug + BIOS *Restore on AC Power Loss*), not a
command sent over the network.


A. **Physical presence** at the machine during the test (tty console + reset button). The simplest.
B. **OpenSSH on the LAN**, not persistent: `sudo systemctl start sshd` (+ `ufw` rule for
   192.168.1.0/24 if needed), then a connection test from the Mac via `192.168.1.36`. Caution:
   independent of tailscaled but **not** of the Wi-Fi (NetworkManager/wpa_supplicant).
C. **Explicitly accept the residual risk** in partial mode (no fallback access, physical
   reboot possible later).

Also recommended: `sudo sysctl kernel.sysrq=272` (not persistent) for keyboard SysRq-S.

## 4. Execution (after approval)

Full procedure and exact commands: [`first-load-procedure.md`](first-load-procedure.md).
Two successive tests, each with separate approval:
1. `sudo scripts/gate-a.sh` — reference scheduler `scx_rustland --partial` (≤ 30 s);
2. first load of **Aegis**: see `docs/phase-01.md` and the section "Before the first
   real load" of the Phase 01 report (`sudo scripts/gate-a.sh --scheduler aegis`).


```sh
scripts/gate-a.sh --dry-run      # replayable without root
sudo scripts/gate-a.sh           # ≤ 30 s; evidence in benchmarks/results/<UTC>-gate-a/
```
The script automatically checks the 5 requested criteria: real activation (`state`,
`enable_seq`), only `SCHED_EXT` tasks taken over (per-thread census, systemd and
tailscaled as controls), probe run under sched_ext (`ext.enabled=1` on its threads + JSON
policy `SCHED_EXT`), return to `disabled` after the timeout, no critical error in
`journalctl -k`. On an anomaly or interruption, a trap runs `recover.sh --apply`.
