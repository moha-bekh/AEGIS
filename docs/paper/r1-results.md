# R1 — the headline measures on a second bare-metal machine

> 2026-12-04. Machine: Scaleway Elastic Metal, AMD EPYC 8124P (16 cores, 32 threads, Zen 4c,
> 4 L3 instances of 16 MiB), Ubuntu 26.04.1, kernel 7.0.0-38-generic, governor schedutil.
> Bundle `2380765e` (`vm/bundle/paper-r1.sh`, the paper's scx v1.1.4 binaries and static stress-ng),
> 3 rounds × 15 s, order rotated. Raw archives (kept locally, not in git):
> `aegis-r1-r1-scaleway-epyc-20261203T122620Z.tar.gz` (partial), `…T125818Z.tar.gz` (whole machine).
> Tables made by `vm/r1-summary.py`. The machine was deleted after the run.

## Summary
- **Latency.** The 3900X's headline results hold on a different CPU (Zen 4c, twice the L3
  instances, 32 threads):
  - probe + 2N hogs: p99.9 2.5 ms → 16–19 µs (÷138 to ÷155);
  - 8 interactive + N hogs: p99 986 → 15–18 µs (÷56 to ÷67).

  No other scheduler comes within a factor of 50 on these two rows.
- **Client/server.** −6.8% in partial mode and −1.6% whole-machine, in the range of §7 (−3 to −4%).
  Only scx_flash (+2.9%) and scx_p2dq (−6.5%) are as close.
- **Saturated ping-pong** is the exception: −93% of round trips/s. The control on the 3900X below
  shows that most of it is the sched_ext mechanism on this kind of load, not Aegis's policy.

## Partial mode (`…T122620Z`)

| measure | eevdf | aegis | scx-lavd | scx-rusty | scx-rustland |
|---|---|---|---|---|---|
| probe + 2N hogs: p99.9 (µs) | 2,595 [932..2,886] | 18.8 [16.8..22.4] (×137.88) | 4,957 [4,737..19,948] (×0.52) | 1,945 [1,914..1,961] (×1.33) | 9,640 [9,474..9,658] (×0.27) |
| probe + 2N hogs: p99 (µs) | 14.0 [13.8..14.7] | 14.8 [14.2..17.4] (×0.95) | 3,994 [3,828..18,103] (×0.00) | 1,344 [1,159..1,580] (×0.01) | 1,014 [1,009..1,018] (×0.01) |
| 8 interactive + N hogs: p99 (µs) | 986 [986..988] | 17.6 [16.3..17.9] (×56.12) | 4,442 [4,285..4,461] (×0.22) | 10,366 [10,001..11,471] (×0.10) | 1,252 [1,249..1,258] (×0.79) |
| ping-pong: round trips/s | 3,061,243 [3,050,245..3,068,615] | 221,184 [219,025..235,174] (-92.8 %) | 1,024,302 [1,020,645..1,032,681] (-66.5 %) | 501,351 [488,079..509,139] (-83.6 %) | 1,371,580 [1,369,562..1,376,817] (-55.2 %) |
| ping-pong: probe p99.9 (µs) | 39.4 [38.7..42.2] | 210 [190..219] (×0.19) | 1,275 [1,134..3,540] (×0.03) | 65.6 [59.4..84.2] (×0.60) | 369 [355..377] (×0.11) |
| client/server: requests/s | 52,680 [48,267..53,590] | 49,107 [48,942..49,143] (-6.8 %) | 34,726 [34,677..35,610] (-34.1 %) | 28,539 [27,717..29,260] (-45.8 %) | 36,646 [36,292..36,864] (-30.4 %) |

## Whole machine (`…T125818Z`)

| measure | eevdf | aegis | scx-lavd | scx-bpfland | scx-flash | scx-rusty | scx-cosmos | scx-p2dq | scx-rustland |
|---|---|---|---|---|---|---|---|---|---|
| probe + 2N hogs: p99.9 (µs) | 2,499 [2,136..2,665] | 16.1 [16.0..17.6] (×154.97) | 4,682 [3,917..9,710] (×0.53) | 1,083 [1,079..1,084] (×2.31) | 1,084 [1,082..1,084] (×2.31) | 1,018 [1,008..1,023] (×2.45) | 1,039 [1,038..1,040] (×2.40) | 2,995 [2,068..3,991] (×0.83) | 9,249 [8,018..10,704] (×0.27) |
| probe + 2N hogs: p99 (µs) | 13.5 [13.5..13.7] | 13.7 [13.5..13.7] (×0.99) | 3,490 [2,805..3,689] (×0.00) | 1,059 [1,056..1,059] (×0.01) | 1,064 [1,062..1,064] (×0.01) | 1,009 [996..1,009] (×0.01) | 1,018 [1,018..1,019] (×0.01) | 2,870 [1,997..3,888] (×0.00) | 1,013 [1,012..1,014] (×0.01) |
| 8 interactive + N hogs: p99 (µs) | 984 [984..986] | 14.8 [14.7..15.7] (×66.69) | 4,441 [4,433..4,476] (×0.22) | 1,017 [1,016..1,019] (×0.97) | 1,019 [1,018..1,021] (×0.97) | 10,302 [10,146..10,517] (×0.10) | 1,004 [1,003..1,006] (×0.98) | 18,293 [17,743..18,535] (×0.05) | 1,251 [1,235..1,263] (×0.79) |
| ping-pong: round trips/s | 3,064,716 [3,021,761..3,067,846] | 218,605 [218,557..234,083] (-92.9 %) | 1,062,573 [1,022,274..1,093,350] (-65.3 %) | 135,654 [132,645..136,767] (-95.6 %) | 235,077 [232,803..252,664] (-92.3 %) | 533,122 [513,619..576,636] (-82.6 %) | 199,001 [198,497..220,583] (-93.5 %) | 718,350 [707,026..735,747] (-76.6 %) | 1,410,465 [1,409,254..1,422,086] (-54.0 %) |
| ping-pong: probe p99.9 (µs) | 40.6 [40.1..41.6] | 210 [196..210] (×0.19) | 2,857 [1,101..4,693] (×0.01) | 463 [456..465] (×0.09) | 271 [248..276] (×0.15) | 61.9 [59.3..70.5] (×0.66) | 299 [263..307] (×0.14) | 79.3 [77.7..80.0] (×0.51) | 349 [346..359] (×0.12) |
| client/server: requests/s | 50,129 [48,925..53,647] | 49,313 [49,292..49,390] (-1.6 %) | 29,207 [29,060..29,863] (-41.7 %) | 23,349 [23,095..24,758] (-53.4 %) | 51,597 [51,438..51,693] (+2.9 %) | 28,494 [28,188..32,160] (-43.2 %) | 35,418 [35,276..35,476] (-29.3 %) | 46,868 [46,694..46,984] (-6.5 %) | 36,538 [36,457..36,770] (-27.1 %) |

All 15 (partial) and 27 (whole-machine) configuration runs ended `ok`, and sched_ext was
`disabled` at the end of both.

## Saturated ping-pong: the control on the 3900X
The R1 PP scenario (`synth-load pingpong --threads 4N` plus the 1 ms probe) had never run on the
3900X. It was reproduced in partial mode at commit `0a59eca3`, kernel 7.3.5, 3 rounds
(`benchmarks/results/20261204T091343Z-pp-repro`, `20261204T091613Z-pp-repro-null`):

| configuration | round trips/s (median of 3) | Δ vs EEVDF | probe p99.9 (µs) |
|---|---|---|---|
| EEVDF | 2,780,973 | — | 277–1,318 |
| scx_null (no callback, kernel defaults) | 606,082 | −78% | 63–65 |
| scx_nullsel | 606,216 | −78% | 63–63 |
| Aegis | 378,366 | −86% | 85–86 |

- **Mechanism.** A sched_ext scheduler that does nothing already loses 78% of the round trips. On
  this load (96 threads, zero work between wakeups, more runnable threads than CPUs), each wakeup
  costs much more through sched_ext than through EEVDF's in-kernel path.
- **Aegis's policy** costs a further 38% on top of the mechanism (606k → 378k). On the EPYC, lavd
  (−66%) and rustland (−54%) lose less, so part of this cost is Aegis's own.
- **Real message-passing workloads** do not show it: hackbench completes in the same time as under
  EEVDF (18.7 s against 18.9 s, Table 2), and the client/server rows stay within −7%. The worst
  case needs wakeups with no work at all between them.
- **Probe tail.** Aegis keeps the probe's tail far below EEVDF's during the ping-pong (85 µs
  against 0.3–1.3 ms on the 3900X). The EPYC run shows the opposite (210 against 39 µs).

## Third machine: 42 Paris, Intel i7-13700 (2026-12-10)

> Lenovo desktop lent by 42 Paris: Intel Core i7-13700 (13th gen, hybrid: 8 P-cores with SMT and
> 8 E-cores, 24 CPUs, one 30 MiB L3), 16 GB, Ubuntu 26.04.1 live USB, kernel 7.0.0-30-generic,
> HZ 1000, governor powersave (intel_pstate default). Bundle `3de6702a` (after ADR 0038), 3 rounds
> × 15 s, order rotated. `btop` ran in a tmux pane during both runs (light, same for every
> configuration). Raw archives (local, not in git): `aegis-r1-ubuntu-20261210T150420Z.tar.gz`
> (partial), `…T153950Z.tar.gz` (whole machine), unpacked under `vm/results/42-lenovo-*`.

### Summary
- **Latency.** The headline holds on a hybrid Intel CPU, the first one in R1:
  - 8 interactive + N hogs: p99 989 µs → 5.7 µs partial (÷174), 987 → 6.1 µs whole machine
    (÷162);
  - probe + 2N hogs: Aegis's p99.9 stays at 8–27 µs in every round. EEVDF is bimodal on this
    machine: 2.2–2.6 ms in 3 of 6 rounds, 18–141 µs in the other 3. Hence the partial median
    ×242 and the whole-machine median only ×8.4 (EEVDF 141 µs). Per round, Aegis is always lower.
  - No other scheduler comes close: all of them sit at 1–5 ms on these two rows except bpfland,
    flash and cosmos on the interactive row (≈1 ms, the same as EEVDF).
- **Client/server.** −2.0% partial, −2.4% whole machine, inside §7's range. scx_flash (−0.5%),
  scx_cosmos (−1.7%) and scx_rustland (−1.8 to −2.0%) are as close.
- **Saturated ping-pong.** −88% for Aegis, the same order as lavd, rusty, flash and cosmos
  (−84 to −88%); only rustland (−47%) loses less. Consistent with the mechanism cost measured on
  the 3900X above.
- **Probe tail during ping-pong.** Aegis 65–67 µs against EEVDF 20–28 µs: as on the EPYC, EEVDF
  keeps the shorter tail here.
- All 15 (partial) and 27 (whole-machine) configuration runs ended `ok`; sched_ext was `disabled`
  and `kernel.sysrq` back to 176 at the end of both.

### Partial mode (`…T150420Z`)

| measure | eevdf | aegis | scx-lavd | scx-rusty | scx-rustland |
|---|---|---|---|---|---|
| probe + 2N hogs: p99.9 (µs) | 2,179 [17.9..2,602] | 9.02 [8.26..24.8] (×241.56) | 4,215 [3,118..5,421] (×0.52) | 1,013 [1,012..1,020] (×2.15) | 1,010 [1,007..1,010] (×2.16) |
| probe + 2N hogs: p99 (µs) | 5.37 [4.48..6.11] | 5.00 [4.90..5.81] (×1.08) | 2,547 [2,005..3,713] (×0.00) | 999 [998..1,000] (×0.01) | 997 [995..998] (×0.01) |
| 8 interactive + N hogs: p99 (µs) | 989 [980..1,001] | 5.67 [5.14..6.76] (×174.33) | 4,128 [4,053..4,148] (×0.24) | 8,182 [7,897..8,781] (×0.12) | 1,221 [1,201..1,252] (×0.81) |
| ping-pong: round trips/s | 4,333,859 [4,326,027..5,283,561] | 524,955 [497,903..531,844] (-87.9 %) | 672,288 [658,853..679,319] (-84.5 %) | 523,658 [491,303..523,857] (-87.9 %) | 2,292,807 [2,282,713..2,297,867] (-47.1 %) |
| ping-pong: probe p99.9 (µs) | 19.8 [18.2..19.9] | 65.4 [61.6..67.8] (×0.30) | 122,456 [87,629..166,760] (×0.00) | 49.3 [48.8..52.7] (×0.40) | 143 [141..145] (×0.14) |
| client/server: requests/s | 59,105 [59,056..59,220] | 57,941 [57,737..58,015] (-2.0 %) | 56,129 [56,110..56,132] (-5.0 %) | 55,135 [54,140..55,329] (-6.7 %) | 57,923 [57,861..58,107] (-2.0 %) |

### Whole machine (`…T153950Z`)

| measure | eevdf | aegis | scx-lavd | scx-bpfland | scx-flash | scx-rusty | scx-cosmos | scx-p2dq | scx-rustland |
|---|---|---|---|---|---|---|---|---|---|
| probe + 2N hogs: p99.9 (µs) | 141 [21.4..2,361] | 16.8 [10.4..26.9] (×8.37) | 4,896 [4,846..5,894] (×0.03) | 1,031 [1,030..1,031] (×0.14) | 1,030 [1,029..1,031] (×0.14) | 1,012 [1,010..1,013] (×0.14) | 1,011 [1,010..1,013] (×0.14) | 2,028 [2,027..2,028] (×0.07) | 1,562 [1,408..1,592] (×0.09) |
| probe + 2N hogs: p99 (µs) | 4.99 [4.29..5.65] | 5.42 [5.10..6.36] (×0.92) | 3,809 [3,712..4,860] (×0.00) | 1,014 [1,014..1,015] (×0.00) | 1,015 [1,015..1,016] (×0.00) | 999 [998..999] (×0.01) | 998 [997..998] (×0.01) | 2,006 [2,003..2,008] (×0.00) | 999 [997..999] (×0.00) |
| 8 interactive + N hogs: p99 (µs) | 987 [978..987] | 6.08 [5.89..6.95] (×162.50) | 4,142 [4,093..4,215] (×0.24) | 1,005 [1,000..1,006] (×0.98) | 994 [991..999] (×0.99) | 6,139 [5,086..7,199] (×0.16) | 998 [994..1,002] (×0.99) | 11,628 [11,052..12,974] (×0.08) | 1,238 [1,216..1,273] (×0.80) |
| ping-pong: round trips/s | 4,367,860 [4,300,101..5,215,152] | 499,661 [496,905..504,274] (-88.6 %) | 668,993 [665,325..691,290] (-84.7 %) | 317,275 [316,540..317,437] (-92.7 %) | 545,131 [507,271..546,400] (-87.5 %) | 532,862 [531,858..532,974] (-87.8 %) | 546,463 [510,245..547,909] (-87.5 %) | 282,021 [271,811..282,932] (-93.5 %) | 2,338,354 [2,336,825..2,351,108] (-46.5 %) |
| ping-pong: probe p99.9 (µs) | 28.0 [13.2..103] | 66.5 [64.6..66.8] (×0.42) | 31,779 [30,952..35,264] (×0.00) | 81.2 [79.3..85.0] (×0.34) | 60.2 [56.0..62.3] (×0.47) | 47.4 [47.1..47.9] (×0.59) | 56.7 [56.1..61.6] (×0.49) | 139 [136..145] (×0.20) | 139 [138..147] (×0.20) |
| client/server: requests/s | 59,193 [59,176..59,300] | 57,775 [57,727..57,940] (-2.4 %) | 56,328 [56,316..56,336] (-4.8 %) | 32,652 [32,635..32,689] (-44.8 %) | 58,907 [58,906..58,946] (-0.5 %) | 55,620 [55,483..55,648] (-6.0 %) | 58,178 [58,134..58,312] (-1.7 %) | 57,390 [57,212..57,398] (-3.0 %) | 58,135 [58,079..58,223] (-1.8 %) |

## Fourth machine: 42 Paris, Intel i7-12700 (2026-12-11)

> Dell desktop at 42 Paris: Intel Core i7-12700 (12th gen, hybrid: 8 P-cores with SMT and 4 E-cores,
> 20 CPUs, one 25 MiB L3), 16 GB, **installed** Fedora 41 Workstation, kernel 6.17.10-100.fc41
> (Fedora's own build), HZ 1000, governor powersave. Bundle `3de6702a`, 3 rounds × 15 s, order
> rotated. No `btop` this time. Raw archives (local, not in git):
> `aegis-r1-dell-i7-12700-20261211T143031Z.tar.gz` (partial), `…T150233Z.tar.gz` (whole
> machine), unpacked under `vm/results/42-dell-*`.

### Summary
- **Latency.** Same picture as on the three other machines, with an older kernel (6.17) and a
  distribution kernel build:
  - 8 interactive + N hogs: p99 2,701 µs → 10.9 µs partial (÷247), 2,520 → 10.7 µs whole machine
    (÷235);
  - probe + 2N hogs: p99.9 2,983 → 14.7 µs partial (÷203), 3,079 → 23.5 µs whole machine (÷131).
    EEVDF is not bimodal here (2.97–3.2 ms in 5 of 6 rounds); Aegis stays at 14–66 µs.
  - EEVDF's interactive tail is ~2.6 ms here against ~1 ms on the i7-13700 (Ubuntu, kernel 7.0).
    Not investigated; kernel version, build and the installed desktop's services all differ.
  - No other scheduler comes within a factor of 40 on these two rows: the best are flash and
    cosmos at ≈1 ms.
- **Client/server.** −3.3% partial, −3.4% whole machine, inside §7's range (−3 to −4%). flash
  (+1.1%), cosmos (−1.0%), rustland (−1.3%) and bpfland (−1.6%) lose less; lavd −2.7 to −3.9%,
  rusty −5.6 to −5.9%.
- **Saturated ping-pong.** −85% for Aegis, the same as lavd, flash, rusty and cosmos (−83 to
  −85%); bpfland and p2dq lose more (−90%), rustland less (−70%).
- **Probe tail during ping-pong.** Unlike the EPYC and the i7-13700, Aegis is lower than EEVDF
  here: 52 µs against 472 µs partial, 71 against 1,007 µs whole machine (EEVDF varies
  194–2,143 µs between rounds).
- All 15 (partial) and 27 (whole-machine) configuration runs ended `ok`; sched_ext was `disabled`
  and `kernel.sysrq` back to 16 at the end of both.

### Partial mode (`…T143031Z`)

| measure | eevdf | aegis | scx-lavd | scx-rusty | scx-rustland |
|---|---|---|---|---|---|
| probe + 2N hogs: p99.9 (µs) | 2,983 [2,975..11,617] | 14.7 [14.0..22.1] (×203.22) | 4,562 [2,750..4,662] (×0.65) | 3,395 [3,059..5,574] (×0.88) | 31,414 [3,920..47,222] (×0.09) |
| probe + 2N hogs: p99 (µs) | 274 [10.4..839] | 8.92 [8.54..9.58] (×30.70) | 2,313 [1,910..2,729] (×0.12) | 1,005 [1,004..1,008] (×0.27) | 1,016 [1,010..1,314] (×0.27) |
| 8 interactive + N hogs: p99 (µs) | 2,701 [2,563..2,756] | 10.9 [10.6..12.0] (×247.30) | 3,375 [3,363..3,483] (×0.80) | 7,552 [6,272..9,764] (×0.36) | 1,383 [1,261..1,390] (×1.95) |
| ping-pong: round trips/s | 3,427,397 [3,356,655..3,615,537] | 518,875 [516,114..541,508] (-84.9 %) | 576,366 [575,268..580,658] (-83.2 %) | 538,362 [530,367..540,314] (-84.3 %) | 1,028,963 [1,008,766..1,036,169] (-70.0 %) |
| ping-pong: probe p99.9 (µs) | 472 [393..541] | 52.2 [48.8..52.6] (×9.05) | 8,405 [2,550..37,232] (×0.06) | 39.2 [37.7..41.4] (×12.04) | 150 [148..156] (×3.14) |
| client/server: requests/s | 59,401 [59,368..59,688] | 57,424 [57,273..57,592] (-3.3 %) | 57,090 [57,076..57,385] (-3.9 %) | 55,908 [55,830..56,102] (-5.9 %) | 57,644 [57,307..58,291] (-3.0 %) |

### Whole machine (`…T150233Z`)

| measure | eevdf | aegis | scx-lavd | scx-bpfland | scx-flash | scx-rusty | scx-cosmos | scx-p2dq | scx-rustland |
|---|---|---|---|---|---|---|---|---|---|
| probe + 2N hogs: p99.9 (µs) | 3,079 [2,969..3,219] | 23.5 [23.1..65.7] (×131.02) | 5,758 [5,037..5,797] (×0.53) | 1,029 [1,029..1,030] (×2.99) | 1,028 [1,026..1,030] (×2.99) | 1,907 [1,703..1,911] (×1.61) | 1,135 [1,020..1,436] (×2.71) | 2,030 [2,029..2,031] (×1.52) | 1,727 [1,514..1,815] (×1.78) |
| probe + 2N hogs: p99 (µs) | 147 [88.9..167] | 11.4 [10.9..12.7] (×12.90) | 4,977 [4,007..4,987] (×0.03) | 1,006 [1,005..1,008] (×0.15) | 1,011 [1,008..1,012] (×0.15) | 1,115 [996..1,174] (×0.13) | 996 [995..996] (×0.15) | 2,007 [2,005..2,008] (×0.07) | 996 [995..1,009] (×0.15) |
| 8 interactive + N hogs: p99 (µs) | 2,520 [1,591..2,618] | 10.7 [10.6..12.8] (×235.44) | 3,732 [3,636..3,761] (×0.68) | 1,339 [1,142..1,370] (×1.88) | 987 [986..990] (×2.55) | 5,893 [4,852..6,037] (×0.43) | 1,002 [1,000..1,153] (×2.52) | 8,946 [8,801..10,622] (×0.28) | 1,256 [1,216..1,274] (×2.01) |
| ping-pong: round trips/s | 3,439,940 [3,385,992..3,459,755] | 510,891 [508,480..532,190] (-85.1 %) | 577,388 [574,431..583,081] (-83.2 %) | 351,813 [347,596..354,782] (-89.8 %) | 526,026 [522,887..526,264] (-84.7 %) | 536,518 [514,747..541,788] (-84.4 %) | 535,566 [524,753..554,402] (-84.4 %) | 318,810 [311,733..319,296] (-90.7 %) | 1,034,904 [1,012,551..1,038,093] (-69.9 %) |
| ping-pong: probe p99.9 (µs) | 1,007 [194..2,143] | 71.4 [60.1..72.4] (×14.10) | 5,022 [4,885..5,173] (×0.20) | 61.1 [60.7..61.9] (×16.47) | 49.3 [46.9..50.7] (×20.42) | 40.9 [40.4..41.5] (×24.63) | 47.6 [46.9..48.1] (×21.17) | 102 [102..104] (×9.85) | 152 [152..155] (×6.61) |
| client/server: requests/s | 59,328 [59,258..59,372] | 57,325 [57,148..57,566] (-3.4 %) | 57,726 [57,468..57,784] (-2.7 %) | 58,369 [58,339..58,609] (-1.6 %) | 59,998 [59,936..60,196] (+1.1 %) | 55,997 [55,703..56,080] (-5.6 %) | 58,730 [58,616..58,810] (-1.0 %) | 57,458 [57,230..57,660] (-3.2 %) | 58,535 [58,442..58,561] (-1.3 %) |

## What this does not cover
- Three extra machines so far (EPYC 8124P, i7-13700, i7-12700), all x86. An Intel iMac at 42
  may follow; AWS (Graviton) was not run.
- The EPYC run used bundle `2380765e`, which predates ADR 0038 (churn gate over Aegis's run
  time); none of these five scenarios triggers the gate. The i7-13700 and i7-12700 runs used `3de6702a`.
- No kernel build scenario (`AEGIS_R1_COMPILE` was off).
