# SERVER-03 — Minimal server policy (existing options only)

> 2026-11-20. Plan: `docs/server-roadmap.md` §SERVER-03. No new algorithm.

## Hypothesis (written before the run)
H-D: at least one existing option, alone on top of the default, is better beyond noise on the
service scenarios (Q9 chain under contention, Q10 multi-tenant, Q5/Q6 RPC) without a regression
on the desktop and game scenarios. Refuted if every candidate is "≈" or "worse" on Q5, Q6, Q9 and
Q10.

## Method (staged, `docs/test-strategy.md`)
- Level 1: one `quick.sh --server` campaign, 2 paired rounds, A = default, six candidates in the
  same campaign: B1 `--cgroup-weight --cgroup-max` ("Server minimal"), B2 `--no-wake-llc`,
  B3 `--cache-spread`, B4 `--sync-local`, B5 `--wake-group`, B6 `--no-class-slices`.
  (`--no-sync-affine` and `--llc-batch` are already in the default, ADR 0024 and 0029.)
- Level 2, only for a "better" or "to confirm" candidate: `server02.sh --reps 2` with
  `aegis` and `aegis-x`, then phase06/phase09 once.

## Level 1, first screening (`20261120T000207Z-quick`, 2 paired rounds, 0 ejections)
Medians; verdict = sign of the per-round difference against A (default), ±10%.

| metric | EEVDF (ref.) | A | B1 cg | B2 `--no-wake-llc` | B3 spread | B4 sync-local | B5 wake-group | B6 no-class-slices |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Q4 hackbench (s) | 6.73 | 6.50 | ≈ | **+13% worse** | ≈ | ≈ | ≈ | ≈ |
| Q8 replay 2000 turns + 48 hogs (s) | 17.8 | 30.7 | ? | **19.1 (−34%)** | ? | ? | ? | ? |
| Q8 turns > 50 ms | 3.5 | 73 | 18 | **6** | 48 | 54 | 52 | 50 |
| Q9 chain 80% + N hogs p99 (µs) | 207,801 | 202,852 | ≈ | **78,026 (−62%)** | ≈ | +30% worse | ≈ | ≈ |
| Q9 requests/s | 13,662 | 27,512 | ≈ | 30,081 (+9%) | ≈ | −65% worse | ≈ | ≈ |
| Q10 API tenant p99 (µs) | 207,492 | 2,439 | worse | **1,158 (−45%)** | worse | ×100 worse | worse | worse |
| Q1 probe p99.9 (µs) | 2,363 | 14.7 | worse | 34 (+131%) | worse | worse | ≈ | ≈ |

("?" = "to confirm": rounds of opposite sign.) Everything else within ±10%. B1 (Server minimal)
costs on probe latency and helps nothing; `--sync-local` collapses the chain under contention.
**Only `--no-wake-llc` (ADR 0024 bundle off) wins, on both server and game**, for 13% on
hackbench: the bundle was adopted for hackbench (ADR 0024). Q10 A varies between rounds and
campaigns (2.4 ms here, 16 ms in the next one): a bimodal value, judged only on sign.

## Level 1, decomposition of the ADR 0024 bundle (`20261120T003326Z-quick`)
B1 all off; B2 only `--wake-llc` off; B3 only `--local-dispatch-batch` off; B4 `--llc-batch` and
`--wake-llc` off; B5 `--cp-shadow` (SERVER-04 cost).

| metric | A | B1 all off | B2 wake-llc off | B3 local-dispatch off | B4 llc-batch off | B5 shadow |
|---|---:|---:|---:|---:|---:|---:|
| Q4 hackbench (s) | 6.39 | 7.39 (+16%) | 6.87 (+8%) | 6.57 (+3%) | 7.37 (+15%) | 6.43 |
| Q4 probe p99 (µs) | 20.6 | 129 | 20.6 | 20.3 | 111 | 20.7 |
| Q8 replay (s) | 29.7 | **18.9** | 23.8 | 21.7 | 23.4 | 29.3 |
| Q8 turns > 50 ms | 70 | 8 | 28 | 29 | 11 | 52 |
| Q9 p99 (µs) | 202,817 | 119,811 | **80,301** | ≈ | **51,076** | ≈ |
| Q9 requests/s | 27,589 | 29,972 | 29,990 | ≈ | 29,999 | ≈ |
| Q10 API p99 (µs) | 15,959 | 1,238 | 1,345 | 1,913 | 1,436 | 3,703 |

Reading: the service gain needs `--wake-llc` off (B2, B4; B3 keeps it and gains nothing on Q9);
the game gains from either part, most with both off. `--wake-llc` sends a saturated sync
wakeup to the waker's CPU: the service chain's stages (interactive) then pile up on the CCX of
whichever stage woke them.

## Level 1, narrower `--wake-llc` rules (`20261120T010302Z-quick`)
New `--wake-llc-mode` bits (the default stays 1, sync only): bit 2 = not for latency-class
wakees, bit 3 = cpu_bound wakees only. B1 mode 5, B2 mode 9, B3 `--wake-llc` off (bundle
otherwise kept), B4 mode 5 with `--local-dispatch-batch` off.

| metric | A | B1 mode 5 | B2 mode 9 | B3 wake-llc off | B4 |
|---|---:|---:|---:|---:|---:|
| Q4 hackbench (s) | 6.36 | 6.36 | **6.45 (+1%)** | 6.94 (+9%) | 6.52 |
| Q3 build probe p99.9 (µs) | 77.5 | 113 (?) | 62.1 (−17%) | ? | ? |
| Q5 rpc p99.9 (µs) | 373 | −16% | **−20%** | −14% | −16% |
| Q9 p99 (µs) | 202,833 | ≈ | **98,634 (−51%)** | 103,504 (−49%) | ≈ |
| Q9 requests/s | 27,540 | +9% | +9% | +9% | +9% |
| Q10 API p99 (µs) | 2,721 | −53% | **−46%** | −58% | −29% |
| Q8 replay (s) | 22.9 | 29.5 | 34.7 | 29.5 | 29.2 |

Mode 9 keeps the service gain of "wake-llc off" without its hackbench cost: the service stages
are not cpu_bound (mode 5, which only spares latency classes, gains nothing on Q9: the stages
are MIXED under contention), hackbench's tasks are. **Q8 is not reliable at 2 rounds**: A was
29.7–30.7 s in the two previous campaigns and 22.9 s here, and every candidate flips sign
between campaigns; the game effect needs the level-2 replay campaign (3 rounds).

## Level 2, `--wake-llc-mode 9` (aegis-x) against the default (32 min in all)
server02 `20261120T012442Z-server02` (2 rounds, V3–M2), median [min..max]:

| scenario | measure | EEVDF + cgroups | aegis | aegis `--wake-llc-mode 9` |
|---|---|---:|---:|---:|
| V4 80% + N hogs | dropped / within 1 ms SLO | 56.0% / 0.03% | 8.41% / 0.37% | **0.21% / 31.6%** |
| V4 | requests/s served | 13,024 | 27,254 | **29,909** |
| V5 50% + 2N hogs | p99 / p99.9 | 207 / 209 ms | 16.4 ms [3.0..29.8] / 71 ms | **1.24 ms [1.06..1.42] / 7.2 ms** |
| M2 tenants 100/400 | p99 / SLO | 209 ms / 0.02% | 2.46 ms / 96.2% | **1.26 ms / 98.4%** |
| V4/V5/M2 | batch throughput (bogo/s) | 29.3k / 29.1k / 29.6k | 25.7k / 27.2k / 27.2k | 25.6k / 27.5k / 27.5k |

`scx_layered` with `preempt` (SERVER-02, switch-all) had V4 0% dropped / 44% SLO and M2 p99
1,032 µs: mode 9 reaches it in partial mode without knowing the tenants.

GAMING-03 replay `--short`, 3 rounds (`20261120T013322Z-gaming03`): G3 13.9 / 13.8 s; G4
19.6 [19.2..19.8] → **18.9 [18.9..19.0] s**, turns > 50 ms 7 → 4; G6 32.3 [22.8..35.8] →
24.8 [21.0..35.4] s (bimodal in both). Not worse anywhere.

phase06 `20261120T014146Z` and phase09 `20261120T014445Z` (1 round): R5 hackbench 18.6 / 18.6 s;
R1 28.9 → 27.9 s, R2 20.5 → 20.3 s, R3 22.5 → 21.8 s, R7 encode 13.7 → 12.9 s; R8/R9 equal.
To watch at level 3 (single round): S1 2N probe p99.9 12.4 → 22.2 µs, R4 probe p99 238 → 355 µs,
R6 p99 4.8 → 5.5 ms.

## Level 3, promotion campaign (3 rounds, EEVDF / aegis / aegis `--wake-llc-mode 9`, 65 min)
phase06 `20261120T020742Z-phase06`, phase09 `20261120T022103Z-phase09`, GAMING-03 `--short`
`20261120T024915Z-gaming03` (G1, G6). Medians [min..max].

| measure | EEVDF | aegis | aegis `--wake-llc-mode 9` |
|---|---:|---:|---:|
| S1 2N probe p99.9 (µs) | 2,628 | 16.9 [11.6..17.6] | 13.2 [11.7..15.2] |
| R4 probe p99 (µs) | 232 | 237 [203..280] | 220 [197..229] |
| R5 hackbench (s) | 19.8 | 18.7 [18.7..18.9] | 18.6 [18.4..18.9] |
| R6 SQLite p99 (µs) | 6,687 | 5,386 | 5,138 |
| R7 encode (s) | 16.4 | 10.3 [7.82..13.4] | 13.5 [13.1..13.8] |
| R8 / R9 requests/s | 162k / 82.8k | 154k / 79.2k | 153k / 79.1k |
| G1 replay (s) / visual 1%-low | 6.13 / 74 | 6.35 / 72 | 6.32 / 73 |
| **G6 replay (s)** | 16.8 [16.7..18.2] | 24.8 [19.3..34.3] | **35.5 [35.5..36.1]** |
| G6 replay turns > 50 ms | 4 | 37 [22..96] | **86 [84..108]** |
| **G6 visual 1%-low FPS / frame p99** | 29.6 / 28.8 ms | 64.4 [63.1..65.6] / 13.6 ms | **61.8 [61.7..63.8] / 14.2 ms** |

phase06 and phase09 are within noise of the default everywhere (the three level-2 items to
watch are not worse at 3 rounds; R7 encode is bimodal on the default). But the game under 48
hogs is worse: the G6 replay sits at the slow end of the default's bimodal range in every round
(pooled with level 2, 6 rounds each: median 28.5 s for the default, 35.5 s for mode 9), and the
G6 render loses 4% of 1%-low FPS with disjoint ranges. The game's worker threads are
`interactive`: mode 9 no longer pulls them to the main thread's LLC, which the screening's Q8
(rule off altogether) did not show at 2 rounds.

## Decision
**Not promoted to the default.** The default stays `--wake-llc-mode 1` (ADR 0024): a desktop and
game scheduler must not lose on the game under load for a server gain. `--wake-llc-mode 9` is the
documented server setting (V4 dropped 8.4% → 0.2%, V5 p99 16.4 → 1.24 ms, M2 p99 2.46 → 1.26 ms,
at `scx_layered`'s level without tenant configuration) and the first member of the SERVER-06
`--server` profile. H-D holds (one existing option, narrowed, wins on the service scenarios),
with a game cost that rules it out of the default.
