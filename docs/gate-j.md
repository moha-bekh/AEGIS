# Gate J — Review of Part III (Phases 20b–27) and decisions to make

> 2026-11-16, late night. Everything ran on the host `test-host` in partial mode, autonomously
> (user authorization: full campaigns without supervision). 0 ejections across all
> campaigns; `sched_ext` returned to `disabled` at each end.
> No switch-all was run during the night (the user was not at the machine).

## Already promoted
- **`--fair-keep`** (ADR 0018, user approval): `nice` respected between two tasks
  (nice 0/19: 50 % → 98.9 %, expected 98.6 %).

## Phase table

| phase | mechanism | verdict | main evidence |
|---|---|---|---|
| 20b | conformance audit + `--fair-keep` + restart after hotplug | fair-keep **promoted**; cgroups and RT: known limits; VMs not completed | `docs/phase-20b.md` |
| 21 | `--sync-learn`: sync hint learned per waker | **gain**: R9 +3.3 % req/s, p99 −11 %, p99.9 −9 %; no regression | `docs/phase-21.md` |
| 22 | `--las` (v1–v3): least attained service | **null** (v1/v2 ×7 on the probe under hackbench) | `docs/phase-22.md` |
| 23 | `--codel`: LAT sojourn time | **null** (no permanently full queue) | `docs/phase-23.md` |
| 24 | `--steal-cold-us`: stealing cold tasks | **null** (cross-LLC steals: 0.4 % of picks) | `docs/phase-24.md` |
| 25 | `--prefcore`: CPPC preferred cores | **null** (rpc −3 %) | `docs/phase-25.md` |
| 26 | `--realloc`: fast-turnover cores | **small gain** (R5 probe p99 −14 %, R2 probe p99 −25 %) but rarely activates | `docs/phase-26.md` |
| 27 | `--qos`: roles → core sets | **= its components** (`--roles` + `--pack`) | `docs/phase-27.md` |

## Decisions for the user
1. **`--sync-learn` promoted** into the P10 default (user approval on 2026-11-16, ADR 0019).
   Then, Phase 28: **`--queued-wakeup` promoted** (ADR 0020); rpc brought back to −2 / −2.5 % (`docs/phase-28.md`).
   Gate A on the promoted binary: 0 failures at 0/12/48 hogs (`20261116T050314Z`, `050344Z`, `050415Z`).
   Still to do: a switch-all pass with the user present (the sync trap was seen in
   switch-all on rusty).
2. `--realloc`: gain too small and too rare for a default; keep it as an option.
3. "Desktop" profile documented: `--roles <file> --pack 12` (media and energy, Phases 16–17, 27).
4. Propose Aegis or its mechanisms to `sched-ext/scx`: the strongest candidates are
   fixes, not policies: the sync guard (a trap known to the scx authors, but measured here),
   `fair_keep` (`dispatch()` order / requeueing of the expired task), the opaque mask against
   clang reloading the index. To be discussed with you.

## Remaining gaps against EEVDF (after Part III)
- rpc: R8 −8 %, R9 −6 % (with `--sync-learn`); hackbench +10 % duration, probe p99.9
  12 ms versus 7.8 ms.
- Median latency under load: +12–16 % (5.6 versus 4.8–5.1 µs).
- Energy per rpc request at low load: +16 to +23 %.
- cgroups (`cpu.weight`, `cpu.max`) not handled.

## Bugs found along the way
- `--llc-batch` no longer loaded (verifier: CPU index reloaded from the stack without a bound
  after a longer `enqueue()`); fixed by an opaque mask (`697d002`).
- `gate-a.sh`: an empty `recover.sh --census` under load gives a false failure
  `ext.only_sched_ext_tasks` (1 in ~45 Gate A runs this night); to be made robust.
