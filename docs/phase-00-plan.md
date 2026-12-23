# Phase 00 — Host qualification and reproducible lab

## Design note
Goal: prove that the host can run sched_ext, pin the versions, have unprivileged
build/test/measurement tooling and a rollback procedure, **without** loading a
scheduler or modifying the system.

Main choices (details in `docs/decisions/`):
- ADR 0001 — kernel 7.2.11 + sources v7.2.11 + scx v1.1.4 pinned (`scripts/third-party.lock`).
- ADR 0002 — start from `scx_simple` v7.2.11 (BPF/C), Rust for the loader/tooling *(proposed)*.
- ADR 0003 — partial switch (`SCX_OPS_SWITCH_PARTIAL`) mandatory for the first loads.
- ADR 0004 — unprivileged `wakeup-probe` probe for latency.

## Deliverables
| Roadmap deliverable | File | State |
|---|---|---|
| preflight | `scripts/preflight.sh` (+ `--json` → machine.json) | done, tested |
| environment | `docs/environment.md` | done |
| recover | `scripts/recover.sh` | done; status mode tested; `--apply` tested only on the "nothing to do" case |
| baseline harness | `benchmarks/scripts/baseline.sh` + `workloads/` | done, run |
| proposed toolchain | `docs/environment.md` §Toolchain, `scripts/third-party.lock` | done |
| scx_simple / scx_rustland revisions | v7.2.11 / scx v1.1.4 | built, **not loaded** |

## Test plan
1. `tests/run.sh`: `bash -n`/`sh -n` of the scripts, `cargo fmt/clippy/test`, preflight exit 0 + JSON
   schema, recover status, probe (OTHER and EXT policy), rejection of invalid arguments.
2. `scripts/fetch-third-party.sh --no-build`: checks that the pinned commits match.
3. Build of the 8 `tools/sched_ext` examples and of `scx_rustland`/`scx_lavd` against the current BTF.
4. Fair baseline: `benchmarks/scripts/baseline.sh --duration 20 --reps 3` (loads 0/12/24/48).

## Not tested (requires Gate A)
- Actual load/stop of a sched_ext scheduler (`enable_seq` = 0 since boot).
- `scripts/recover.sh --apply` on a really active scheduler (SIGINT/SIGKILL/SysRq-S steps).
- Behavior of the Tailscale SSH session during a load.

## Acceptance checklist (roadmap exit criterion)
- [x] Physical host identified, topology, kernel and build IDs documented.
- [x] Required kernel options checked (`CONFIG_SCHED_CLASS_EXT`, BPF, JIT, BTF); sched_ext state read.
- [x] clang/LLVM, bpftool, libbpf, Rust, kernel sources checked; BPF policies (permissions) recorded.
- [x] Kernel/toolchain/scx versions pinned and verifiable.
- [x] Reproducible build (`make third-party`, `make build`, `make test`).
- [x] Idle + mixed-load baseline on the fair class recorded.
- [ ] Run and stop a known compatible sched_ext example → **Gate A**.
- [ ] Rollback procedure validated for real → **Gate A**.
- [ ] Return to baseline possible without an agent session: `recover.sh` is self-contained, but an
      access path independent of tailscaled remains to be established → **user decision**.

## Gate A — authorization requests (each one separately)
1. **Confirm** that the machine is dedicated to testing (no work/service to preserve).
2. *(recommended)* Independent recovery path, either:
   - local console (screen/keyboard) available during the tests; and/or
   - enable OpenSSH on the LAN: `sudo systemctl start sshd` (non-persistent), or `enable` (persistent).
3. *(recommended)* Allow keyboard SysRq-S, **non-persistent** (lost at reboot):
   `sudo sysctl kernel.sysrq=272` (current 16 + 256).
4. Copy `scripts/recover.sh` out of the repo: `sudo install -m 0755 scripts/recover.sh /usr/local/sbin/aegis-recover`.
5. **First controlled load** — automated by `scripts/gate-a.sh` (see `docs/gate-a.md`):
   ```sh
   scripts/gate-a.sh --dry-run     # no root: all pre-checks, loads nothing
   sudo scripts/gate-a.sh          # real test, 30 s max, partial mode, evidence in benchmarks/results/
   ```
6. Test of the kernel step of the rollback (`echo S | sudo tee /proc/sysrq-trigger` during a load):
   optional, to be done separately after a first success.
