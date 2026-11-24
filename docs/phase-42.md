# Phase 42 — Light-server energy: `--sync-affine` with a tighter load guard, promoted

Phase 41 left one gap that a policy could close: a small, almost idle request/response server
(E2, `phase32-energy.sh`) spent 6 to 9% more energy per request under Aegis than under EEVDF.
The known lever was `--sync-affine` (Phase 33): a synchronous wakeup from one of our tasks,
while few CPUs are busy, goes to an idle CPU in the waker's LLC (its previous CPU first) instead
of wherever the wakee last ran. Phase 33 kept it opt-in because the guard it used (a quarter of
the CPUs busy) cost a little throughput on the service chain.

## Design
- No new mechanism in the default path: `sync_affine_pick()` (`scheduler/bpf/aegis.bpf.c`) is
  unchanged. Its load guard, `sync_affine_busy`, becomes a loader option,
  `--sync-affine-busy N` (0 = default).
- Two smarter gates were tried and dropped (below), so the change is only the threshold.

## Test plan
1. Screening on E2 (`phase32-energy.sh --only E2`, 3 to 5 rounds of 20 s): EEVDF, `p10`,
   `--sync-affine` with the guard at 6 (a quarter), 3 and 2 busy CPUs, and two gate variants.
2. R8/R9 (`phase09.sh --only R8,R9`) for each kept threshold: the guard must not cost the
   saturated cases.
3. Promotion campaign for the kept threshold: Gate A at 0/12/48 hogs, `phase06 --s6` and
   `phase09` R1–R9, 3 rounds, default against default + option.
4. After the switch: Gate A on the new default, E2 again with `--no-sync-affine` as reference.

## Results

### Screening (E2, energy per request, median [min..max], µJ)

| run | EEVDF | `p10` | guard 6 | guard 3 | guard 2 |
|---|---|---|---|---|---|
| `20261119T080550Z` (3 rounds) | 1,239 [1,213..1,258] | 1,303 [1,293..1,305] | 1,134 [1,121..1,272] | – | – |
| `20261119T083044Z` (5 rounds) | 1,194 [1,174..1,221] | 1,303 [1,298..1,361] | 1,165 [1,144..1,212] | – | – |
| `20261119T094831Z` (5 rounds) | 1,243 [1,203..1,328] | 1,352 [1,267..1,375] | 1,238 [1,186..1,305] | 1,217 [1,126..1,293] | 1,189 [1,130..1,315] |

Every threshold removes the whole `p10` − EEVDF overhead (105 to 266% of it). Requests per
second and rpc p99 move with it (E2 `094831Z`: `p10` 38,357/s and 163 µs, guard 3 39,594/s and
159 µs, EEVDF 40,175/s and 157 µs). IRQs per second drop from ~26,900 to ~21,200 (EEVDF
~19,300): fewer remote wakeups.

**Gates tried and dropped** (negative results):
- *Learned gate* (`sa2` in `080550Z`): apply the rule only to wakers that block within 50 µs of
  the wakeup. In E2 no waker blocks that fast (miss rate ~100%), the rule never fired (counter 0)
  and the energy stayed at the `p10` level (1,293 µJ).
- *Hold time* (`sa3` in `083044Z`): keep the rule on for a few milliseconds after the load
  drops, to avoid flapping. It kept the rule on during the bursts that matter and lost the
  whole gain (1,316 µJ).

### Saturated cases
- Guard 6, full campaign (Gate A `20261119T090042Z` ×3: 0 failures; `090225Z-phase06`,
  `091754Z-phase09`): within noise everywhere except R9, −1.25% requests/s and p99 +4%, in the
  same direction in every round.
- Guard 3, R8/R9 (`095946Z-phase09`): R9 neutral (79,442 against 79,396/s), R8 −0.7% (the rule
  fired only ~13k times in the run).

### Promotion campaign (guard 3)
Gate A (`--sync-affine --sync-affine-busy=3`): 0 failures at 0, 12 and 48 hogs
(`20261119T100505Z`, `100536Z`, `100607Z`). `20261119T100650Z-phase06` and
`20261119T102219Z-phase09`, default (`aegis`) against default + option (`aegis-x`):
- phase06: every verdict against EEVDF is the same for both; the largest move is the 2 MiB
  cache walk (51.6 → 56.3 µs, inside the ±69% band of the default).
- phase09: R1–R7 within noise of each other. R3 probe p99.9 is flagged against EEVDF for
  `aegis-x` (89.9 against 32.5 µs), but in the previous campaign (`091754Z`) it was the default
  that was flagged (95.3 µs) and the option that was not: the R3 tail flips between runs.
  R8 −1.0% (152,948 against 154,451/s), R9 −0.3% (79,031 against 79,274/s), both inside the
  ±10% band; R8 was −0.7% in `095946Z` too, so a cost below 1% on R8 is possible.

### After the switch
- Gate A of the new default (no extra argument): 0 failures at 0, 12 and 48 hogs
  (`20261119T110513Z`, `110543Z`, `110614Z`).
- E2, 5 rounds (`20261119T111218Z-phase32-energy`), energy per request: EEVDF 1,212
  [1,177..1,238] µJ, new default 1,206 [1,145..1,269] µJ, `--no-sync-affine` 1,295
  [1,241..1,377] µJ. Requests/s 40,123 / 39,850 / 38,345; rpc p99 158 / 157 / 163 µs; IRQs/s
  17,344 / 20,574 / 26,968. The E2 gap to EEVDF is gone (−0.5%).

Kernel side of the R8/R9 gap, measured in a VM in the same phase: `docs/phase-42-kernel.md`.

## Decision
Promoted (ADR 0029): `--sync-affine` is on in the `p10` profile with the guard at an eighth of
the CPUs (3 of 24); `--no-sync-affine` turns it off, `--sync-affine-busy N` sets the guard.

## Acceptance checklist
- [x] Hypothesis and refutation criterion written before the runs (E2 gain, no regression
  beyond noise on Gate A, phase06, phase09).
- [x] Negative results kept (learned gate, hold time, guard 6 on R9).
- [x] Gate A of the option: 0 failures at 0/12/48 hogs.
- [x] Full campaign within noise.
- [x] Gate A of the new default (0 failures) and E2 confirmation (tie with EEVDF).
