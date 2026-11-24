# Brief: Aegis presentation website

> Historical brief (2026-11-16). The site has since moved to English along with the rest of the
> documentation.
>
> For the agent building the site (Codex or other). Written on 2026-11-16 from the state
> of the repository at commit `ce45a3b2`. Also read `AGENTS.md` (repository rules) before any action.

## 1. Goal
A static site, in French, that presents Aegis (experimental sched_ext + eBPF + Rust CPU scheduler)
and **all** its measurements. It must clearly show who is best, measurement by
measurement, among EEVDF (the Linux default), Aegis and 7 published sched_ext schedulers. Audience:
Linux developers and technically curious readers, on desktop as well as on phone.

Visual and editorial starting point: `docs/site/reference-page.html`. This is the current page (a
single, long page). It serves as the model for colors, typography, tone and
charts, and already contains the validated texts and figures. The site must split it into
several pages and wire the figures to the raw data rather than copying them.

## 2. Do measurements need to be redone? No.
**All the necessary data are in the repository.** No measurement needs to be redone for the site.
- **Forbidden**: launching a scheduler, `sudo`, loading BPF, launching a campaign
  (`benchmarks/scripts/*.sh`, `quick.sh`, `gate-a.sh`), touching the kernel or the VM. The site is
  built **only from existing files**.
- Only known gap, to be shown as such (do not invent it): Aegis's **current** default has not
  been measured in switch-all mode alongside the 7 scx schedulers. The "current
  Aegis" row of the ranking comes from partial mode, normalized to the EEVDF of its own campaign
  (see §5.1).
- Other "not tested" items (already written in the docs): hotplug/RT/suspend in VM, energy in switch-all
  mode, nested cgroups, patched kernel on the host.

## 3. Where the data is

### 3.1 Formats
Each campaign is a `benchmarks/results/<UTC>-<type>/` directory (or `vm/results/…`):
- `campaign.json`: commit, schedulers, scenarios, rounds, tool versions, mode
  (`switch_all`);
- `machine.json`: hardware, kernel, governor;
- `runs.jsonl`: one line per run. The `base` field is an **absolute path**
  (`~/dev/AEGIS/...`): rewrite it relative to the repository root;
- `raw/`: raw outputs per run (`*.probe.json` = wakeup probe, percentiles in ns;
  `*.rpc.json` = client/server; `*.synth.json` = synthetic workloads; `*.perf.txt` = hackbench;
  `*.stress.yaml` = stress-ng throughput; `*.aegis-stats.json` = Aegis counters);
- `report.md`: already computed tables (median [min..max] over the rounds, verdicts against EEVDF);
- `summary.json`: present only for `quick`, `phase17`, `phase28-cost`.

**Recommended**: write an export script (`site/tools/export.py`, Python, no dependencies) that
reuses the logic of the existing report scripts (`benchmarks/scripts/phase06-report.py`,
`phase09-report.py`, `phase17-report.py`, `phase20b-report.py`, `quick-report.py`,
`phase28-cost-report.py`, `vm/kfair/summary.py`) to produce clean JSON
(`site/data/*.json`). The site reads these JSON files. Do not modify the report scripts or the results
directories. Failing that, parsing the `report.md` tables is acceptable.

### 3.2 Workload definitions
- S1–S6 (synthetic latency), R1–R9 (real applications), Q1–Q7 (quick screening):
  `docs/synthesis.md` §3 (scenario tables), `docs/test-strategy.md`.
- Noise rule: a gap is "better/worse" only beyond max(10%, round spread)
  (`docs/synthesis.md` §3.4). Use it as is.

### 3.3 Campaigns to use, per page

| site page | content | campaigns (directories) | reference doc |
|---|---|---|---|
| Home | idea, overall ranking, "in short" | Phase 20 + Phase 28 confirmation (below) | `docs/synthesis.md` §1, §6 |
| Ranking (all schedulers) | 12 common measurements, normalized scores, heat map | `20261115T154619Z-phase06`, `20261115T163239Z-phase09` (switch-all mode, 9 schedulers, 3 rounds); "current Aegis" row: `20261116T073527Z-phase06`, `20261116T075551Z-phase09` (column `aegis-x` = current default) | `docs/phase-20.md`; score method: §5.1 |
| Aegis against EEVDF, synthetic | S1 (probe per load 0/12/24/48), S2 interactive, S3 bursts, S5 disk, S6 cache | `20261116T073527Z-phase06` (current default = column `aegis-x`); detailed latency ladder: `20261115T091745Z-phase06` | `docs/phase-28.md`, `docs/synthesis.md` §6 |
| Real applications | R1 compilation, R2 x264, R3 xz, R4 Blender, R5 hackbench, R6 SQLite, R7 desktop, R8/R9 client/server | `20261116T075551Z-phase09` (column `aegis-x`) | `docs/phase-28.md` |
| Tuned EEVDF (nice 19, SCHED_BATCH) | the "just tune EEVDF" objection | `20261115T190432Z-phase06`, `20261115T194031Z-phase09` | `docs/phase-20.md` |
| Client/server, the story | 21 ms → sync guard → previous CPU → learned sync → queued-wakeup | `20261115T084359Z-phase09` (initial P10), `20261115T123506Z-phase09`, `20261115T152650Z-phase09`, `20261116T012858Z-phase09`, `20261116T020139Z-phase09`, `20261116T075551Z-phase09` | `docs/phase-13.md`, `docs/phase-21.md`, `docs/phase-28.md`, ADR 0015/0016/0019/0020 |
| Phase 28: closing the gaps | attribution (BPF cost), queued-wakeup, energy, cgroups, hackbench | `20261116T051847Z-phase28-cost`, `20261116T052824Z-phase28-cost`, `20261116T060613Z-quick`, `20261116T064817Z-quick`, `20261116T071055Z-phase17`, `20261116T062758Z-phase20b`, hackbench: `20261116T091738Z`…`093403Z-quick`, `20261116T093935Z-phase09`, `20261116T095710Z-phase06`, `20261116T101228Z-phase09` | `docs/phase-28.md` |
| On equal terms: the policy in the kernel (VM) | EEVDF / Aegis in fair.c / Aegis via sched_ext / + queued-wakeup; ablation | `vm/results/20261116T063536Z-kfair-main`, `…065229Z-kfair-ablation`, `…072538Z-kfair-mech`, `…083318Z-kfair-qw` (each has `summary.json` + `summary.md`) | `docs/phase-28-kernel.md` |
| Media (audio, rendering) | application roles | `20261115T143959Z-quick` | `docs/phase-16.md` |
| Energy | RAPL, low load | `20261115T134539Z-phase17`, `20261116T071055Z-phase17` | `docs/phase-17.md`, `docs/phase-28.md` |
| Compliance | nice, SCHED_IDLE, cgroups, affinity | `20261115T211836Z-phase20b`, `20261115T213413Z-phase20b`, `20261116T062758Z-phase20b` | `docs/phase-20b.md`, `docs/phase-28.md` |
| Robustness | watchdog, 10,000 threads | `20261115T120701Z-p18-host-stall`, `20261115T153208Z-p18-host-stall`, `vm/results/*-p18-*` | `docs/phase-18.md` |
| Independent source (omniscient) | migrations, IPC, cache | `20261114T101045Z-phase10-omn` | `docs/phase-10-omn.md` |
| Other kernels (VM) | Arch, Debian, Fedora, Gentoo, NixOS | distroproof matrix | `docs/vm-matrix.md`, `docs/nixos-6.12.md` |
| All hypotheses | ~50 ideas tested, positive and negative | table | `docs/synthesis.md` §5 and Part III, `docs/gate-j.md` |
| Decisions | ADR 0001–0020 | — | `docs/decisions/` |
| Reproduce | method, commands | — | `docs/reproduce.md` |

The `gate-a-*` directories (≈150) are safety evidence, not results to plot: at most cite them
as a count ("0 failures in N passes").

## 4. Content rules (mandatory)
- **Never invent or round in Aegis's favor.** Every figure shown comes from a
  file; every chart or table cites its campaign (id `<UTC>-<type>`).
- Keep the **negative results** (Phases 05, 14, 15, 22–25, hackbench): they are part of the
  message.
- Always state the **mode** (partial / switch-all) and the number of rounds. Phase 20 is in switch-all
  mode; the rest in partial mode; VMs are flagged as VMs.
- Median of the rounds, with [min..max] on hover or in a table. No mean.
- The probe's p99.9 percentiles rest on ~7–8 samples: say so where they are
  highlighted.
- Name the baseline "EEVDF", never "CFS".
- Keep the final note of the reference page: experimental project, built with the help
  of an AI assistant, replayable measurements.

## 5. Methods already set

### 5.1 Overall ranking score
12 common measurements (6 latency, 6 throughput), see the reference page script (block
`const M=[…]`). For each scheduler and each measurement, ratio to EEVDF oriented "higher =
better" (`ref/v` if lower = better, otherwise `v/ref`), capped to [1/10, 10]. Score = geometric
mean (overall: 12; latency: first 6; throughput: last 6). The ranking of the first
two (Aegis, flash) does not change for a cap from ×3 to ×1,000; say so.

### 5.2 Colors
Reuse the reference page tokens (`--s1` EEVDF blue, `--s2` Aegis orange, `--s0`
others in gray; diverging `--dpos` blue / `--dneg` red / `--dmid` gray), in light and dark.

## 6. Technical
- **Static** site (HTML/CSS/JS, or a simple generator), in `site/`. No server, no
  external service, no tracker. Google Fonts accepted (already used).
- Readable at 400 px wide; light and dark mode; wide tables in a scrolling container.
- Charts in SVG or with a lightweight library, each with a table version.
- Work in a **worktree** or a branch, without modifying `scheduler/`, `benchmarks/`,
  `scripts/`, `vm/` or the existing docs. Do not commit to `main`: leave the work on
  a branch for review.

## 7. Deliverables
1. `site/`: the pages (home, ranking, then one page per row of the §3.3 table or
   grouped), a common navigation.
2. `site/tools/export.py` + regenerable `site/data/*.json` (`python3 site/tools/export.py`).
3. `site/README.md`: how to regenerate and preview, which campaign feeds which page.
4. A list of reference page figures that the export does not reproduce identically
   (gap > 1%), without correcting them automatically: to be checked by a human.

## Bilingual page (2026-11-20)
The published page is `aegis-site.html`, built by `build-bilingual.py` from `reference-page.html`
(English) and `reference-page-fr.html` (French): English by default, a FR/EN button in the top bar,
the choice remembered per viewer. Edit the two source pages, then rebuild.

## Structure since 2026-11-21 (readability pass)
Nine views: Home (former Overview + Home merged; the old Home's "In brief" list was superseded and
dropped), Ranking (with the textbook policies, `#manuels` scrolls there), Aegis vs EEVDF (with
Phase 28, `#phase-28` scrolls there), Game, Server, Inference, Steam Deck, Robustness, History.
Conventions in the source pages:
- `<details class="more">` for secondary explanations, `<details class="src">` for method/source lines.
- Table pickers: `<table data-pick="col">` with `<th data-s="1">` (shown) or `<th data-s="alt">`
  (hidden by default: older versions, dropped options); `data-pick="row"` with `<tr data-s=…>`;
  `data-pick="pill"` filters rows by their status pill.
- The per-page contents bar and the prev/next pager are generated by the router script from the
  `<section><h2>` headings and the tab order.
