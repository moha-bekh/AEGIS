# Paper v1 — what a reviewer will object to, and how we close it

> 2026-11-23. Working title: *AEGIS: An Empirical Study of Adaptive, Workload-Aware CPU Scheduling
> on Linux*. Scope of v1: the sched_ext scheduler (current default). The in-kernel variant
> (KERN-01/02, `linux-aegis`) is paper 2. User: "on va d'abord couvrir tout ce qu'on peut nous
> reprocher pour être solide sur la v1".

| # | objection | today | action | who / cost | status |
|---|---|---|---|---|---|
| R1 | One machine (3900X); VMs for the rest | Intel and M1 VMs, 15 distro VMs (S2 only) | the headline measures on 2–3 more bare-metal machines with the portable bundle: AWS Intel (c7i.metal), AMD (m7a.metal), Graviton (c7g.metal); the user's hybrid Intel mini PC (P/E cores) | user provisions (AWS ≈ 3 × 3 h of `.metal`), a sched_ext kernel (Fedora 44+/Arch, not Ubuntu 24.04); Claude writes the run script | ☐ |
| R2 | 3 rounds and medians are thin | 3 rounds, rotated order, noise band | the 6 headline results at 10 rounds with bootstrap 95% CIs (median difference), on one frozen commit | Claude, one night (~3 h) + report code | ☐ |
| R3 | Results span Nov 15–23, two kernels, several defaults | each section cites its campaign | freeze tag `paper-v1`; every number in the paper comes from campaigns on that tag (R2 + ranking + apps rerun) | Claude, 1–2 nights | ☐ |
| R4 | The scx schedulers ran with default settings | stated on the site | the modes scx's own loader ships (sched-ext/scx-loader `crates/scx_loader/src/config.rs`, `get_default_scx_flags_for_mode`, read 2026-11-23): lavd Gaming/LowLatency `--performance --pinned-slice-us 500`; bpfland Gaming `-m all`, LowLatency `-m performance -w`; flash defines no mode (its default is its documented setting). Needs `scx-NAME@mode` in `lib/scx.sh` (not during a night run) | Claude, one night (~2 h) | ✓ 2026-11-24, modes change nothing on latency ([r4-r5-results.md](r4-r5-results.md)) |
| R5 | Magic constants | ADRs justify each; ablations per phase | one sensitivity table: ±50% on the 4–5 main thresholds (classifier, latency slice, 250 µs timer, churn gate) on S2, R1, R8, hackbench | Claude, one night (~3 h) | ✓ 2026-11-24, plateau; slice 10 ms under level-3 check ([r4-r5-results.md](r4-r5-results.md)) |
| R6 | vs kernel patch sets (BORE, CachyOS) and manual tuning | manual tuning measured (nice 19, batch, `eevdf-tune`, cgroups idle) | BORE on 7.3.5 in the same VM harness as KERN-01 (W1–W9) | Claude, ~half a day, VM | ☐ |
| R7 | Related work | literature note on 2026 arXiv papers | section: EEVDF/CFS, BORE, latency-nice, ghOSt, Enoki, Syrup, Plugsched, Shinjuku/Caladan, "Decade of wasted cores", scx schedulers (lavd, bpfland, rusty, flash), task-classification work | Claude, research + writing | ☐ |
| R8 | Reproducibility | `docs/reproduce.md` (7.2.11, Nov 15), raw results kept locally | update to 7.3.5 and `paper-v1`; tarball of the raw campaigns cited (Zenodo DOI: user's account) | Claude + user upload | ☐ |
| R9 | Is the classifier right? | 93–99% vs ground truth (Phase 03/05) | methods paragraph + table, no new run | Claude, writing | ☐ |
| R10 | Overhead | BPF CPU time (Phase 41), median +0.5–3 µs, idle power level (ADR 0027) | one overhead table from existing data | Claude, writing | ☐ |
| R11 | Weaknesses hidden? | site lists them | "Limitations" section: client/server −3 to −4%, lock-holder inversion (L1), light-server energy, VM ping-pong, partial vs switch-all | Claude, writing | ☐ |
| R12 | Synthetic desktop | busy-desktop scenario, games, real apps | threat to validity; GAMING (0 A.D., Cyberpunk, Witcher 3) as the real interactive cases | writing | ☐ |
| R13 | (scope, added 2026-11-23) one-PC streaming | not measured | STREAM-00: reproducer, then `--stream` profile if the problem is confirmed; part of tag `paper-v1` (user: "on va ajouter ça pour le tag-1") | Claude, 1–2 nights + a prototype | ✓ 2026-11-24, not reproduced on the 3900X: negative result (STREAM-00.md) |

## Order
1. Writing items that need no measurement (R7, R9, R10, R11, R12) and the plan of the paper,
   during the day.
2. Nights: R2+R3 (frozen tag), then R4, then R5. R6 in the VM by day.
3. R1 as soon as the machines exist; R8 last, on the final tag.
