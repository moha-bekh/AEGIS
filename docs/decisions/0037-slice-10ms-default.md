# ADR 0037 — 10 ms slice under the p10 profile, by default

- Status: accepted (2026-11-24), under the user's mandate "go tout enchaîner en autonomie" and the
  standing rule that a change becomes the default after the full ladder with no regression.

## Context
The paper v1 sensitivity study (R5, `docs/paper/r4-r5-results.md`) varied the main thresholds by
±50%. Only the slice moved something: at 10 ms instead of 20 ms, the 0 A.D. replay under 2N hogs
had 9 turns over 50 ms instead of 52 (`20261124T005600Z-quick`), and 30 ms made it worse (71). The
night of November 23 had also recorded, as a limitation, that the game's main loop waits behind
20 ms batch slices where EEVDF's are 3 ms.

## Evidence (level 3, `AEGIS_X="--slice-us 10000"` against the default and EEVDF, 3 rounds)
- phase06 `20261124T045000Z`: every metric within noise of the default (probe p99.9 at 2N 13.9 →
  15.5 µs, interactive p99 10.0 → 9.82 µs, disk reads, hogs' throughput and Jain unchanged).
- phase09 `20261124T050333Z` (R1–R9): every duration and throughput within 8%; R3 `xz` probe p99.9
  129 → 49.5 µs (EEVDF 28.8), the small regression left by ADR 0032.
- GAMING-03 short, whole machine `20261124T053153Z`: G6 (48 hogs) turns over 50 ms **58 → 7**
  (EEVDF 4), replay 18.5 → 18.2 s (EEVDF 16.0); 1% low FPS G3 63.3 → 64.0, G4 53.3 → 53.1, G6
  64.7 → 60.5 (overlapping ranges; EEVDF 26.6); alone unchanged.
- SERVER-02, whole machine `20261124T061048Z`: every scenario within noise (V1 53,644 → 53,559 req/s,
  V2 45,710 → 46,363, V5/M1/M2 within SLO 97.7–97.8% both, V4 dropped 6.6% both, batch throughput
  unchanged).
- Gate A `20261124T062937Z` and `063018Z-gate-a-aegis-hogs48`: 0 failures; `slice_ns` = 10,000,000.

## Decision
Under `--profile p10`, `--slice-us` defaults to 10000. An explicit value overrides it; other
profiles and policies keep 20000.

## Consequences
- The game's simulation stutters under heavy load are gone; its total replay time under 48 hogs
  stays ~14% above EEVDF (limitation kept in the paper).
- Twice as many slice expiries for CPU-bound tasks: no measured throughput cost (hogs, build, x264,
  xz, Blender, client/server).
- Docs that said "20 ms for every class" now say 10 ms.
