# Reproducing Aegis's headline results: checklist

> 2026-11-15, commit `52b6ba19`. Context and rationale: [`docs/synthesis.md`](synthesis.md).
> All expected values were **observed** on the reference host (Ryzen 9 3900X,
> 24 threads, 4 CCXs, kernel 7.2.11-arch1-1, HZ = 1000, `powersave`). Each range is the
> [min..max] of the 3 rounds of the cited campaign. On another machine, absolute values
> will change; you should find the same **direction** and **order of magnitude** of the gaps. These results
> have **not** been reproduced on another machine.

## 0. Prepare (once, unprivileged)

| step | command | duration |
|---|---|---|
| ☐ qualify the host | `make preflight` (0 FAIL; `CONFIG_SCHED_CLASS_EXT=y`, BTF) | < 1 min |
| ☐ fetch the pinned sources | `make third-party` (linux v7.2.11, scx v1.1.4) | not measured |
| ☐ build | `DEVLOCK_AGENT=me scripts/devlock.sh build -- make build` | not measured |
| ☐ test | `DEVLOCK_AGENT=me scripts/devlock.sh build -- make test` (0 failures) | not measured |
| ☐ tools | `stress-ng jq python3 perf ffmpeg xz blender` installed | — |
| ☐ application files | `benchmarks/scripts/phase09.sh --prepare` (downloads linux-7.2.11 and checks its sha256, `defconfig`, `prepare`, corpus) | not measured |
| ☐ passwordless sudo for `target/release/aegis-sched` (start/stop), `scripts/gate-a.sh`, `scripts/recover.sh --apply` | rules in `AGENTS.md` (sudoers files not provided) | — |

Checks before each measurement:
- `cat /sys/kernel/sched_ext/state` must print `disabled`;
- the machine must be idle: no compilation or VM running.

After each measurement:
- `state` is back to `disabled`;
- no ejection: `jq -r '.exit.kind_name' benchmarks/results/<id>/raw/*.aegis-stats.json`
  prints only `SCX_EXIT_UNREG`.

## 1. Safety: Gate A (~1 min)

```sh
sudo scripts/gate-a.sh --scheduler aegis --ext-hogs 0
sudo scripts/gate-a.sh --scheduler aegis --ext-hogs 48
```

☐ `result.json` of each `benchmarks/results/<UTC>-gate-a-aegis*` directory: `failures` = 0.
Reference: `20261115T153107Z-gate-a-aegis` and `20261115T153138Z-gate-a-aegis-hogs48` (36 checks,
0 failures).

## 2. Results 1 and 2: synthetic latency tails (~10 min)

```sh
DEVLOCK_AGENT=me scripts/devlock.sh bench -- benchmarks/scripts/phase06.sh --reps 3 --scheds eevdf,p18dp
python3 -I benchmarks/scripts/phase06-report.py benchmarks/results/<UTC>-phase06
```

`p18dp` is the current default written as explicit options. Observed duration: ~10 min for
2 configurations with `--s6` (`20261115T150018Z` → `20261115T151031Z`).

| ☐ | metric (`report.md`) | expected EEVDF (`20261115T121442Z-phase06`) | expected default (`20261115T150018Z-phase06`) |
|---|---|---|---|
| ☐ | **R-1** interactive p99 (µs) + N hogs | 1,228 [1,042..1,372] | **266.1 [265.2..266.1]** |
| ☐ | **R-2** probe p99.9 (µs), 2N | 2,287 [1,744..2,522] | **10.9 [10.8..11.0]** |
| ☐ | probe p50 (µs), 2N (cost) | **4.96 [4.95..4.98]** | 5.40 [5.34..5.46] |
| ☐ | hogs throughput 2N (bogo/s) | 32,870 [32,870..32,912] | 32,784 [32,769..32,789] |

Success criteria:
- R-1: the default is ≈ 250 µs + ~16 µs. That is the LAT timer period, and the value is the same
  in every P10 campaign since `20261114T084401Z-phase06`. EEVDF is above 1 ms.
- R-2: the default is 2 orders of magnitude below EEVDF.
- The median is **higher** under Aegis (+9% in the same campaign, 121442Z).
- Throughputs are within the noise band.

## 3. Result 3: latency during a kernel compilation (R1)

```sh
DEVLOCK_AGENT=me scripts/devlock.sh bench -- benchmarks/scripts/phase09.sh --reps 3 --scheds eevdf,p18dp --only R1,R8,R9
python3 -I benchmarks/scripts/phase09-report.py benchmarks/results/<UTC>-phase09
```

Duration: not measured for this exact combination. For 2 configurations, R1–R7 take ~16 min and
R8 + R9 ~4 min (`20261115T151031Z`, `20261115T152650Z`).

| ☐ | metric | expected EEVDF (`20261115T123506Z-phase09`) | expected default (`20261115T151031Z-phase09`) |
|---|---|---|---|
| ☐ | **R-3** R1 probe p99.9 (µs) | 2,743 [2,401..2,751] | **59.7 [57.2..62.9]** |
| ☐ | R1 interactive p99 (µs) | 3,857 [3,831..3,939] | 154 [151..187] |
| ☐ | R1 compilation time (s) | 28.8 [28.7..29.0] | 28.0 [27.1..28.3] |
| ☐ | R1 probe p50 (µs) (cost) | **9.54 [9.35..9.8]** | 11.5 [11.5..11.6] |

Success criteria:
- tails ÷ 25 (interactive) to ÷ 46 (probe p99.9);
- compilation time within the 10% band;
- median higher under Aegis.

## 4. Result 4: the measured limit, rpc throughput (same command as in §3)

| ☐ | metric | expected EEVDF (`20261115T123506Z-phase09`) | expected default (`20261115T152650Z-phase09`) |
|---|---|---|---|
| ☐ | **R-4** R8 req/s | **159,363 [159,233..159,601]** | 146,588 [146,420..146,800] (−8%) |
| ☐ | R8 p99.9 (µs) | 281 [271..290] | 284 [284..285] |
| ☐ | R9 req/s | **83,322 [83,108..83,594]** | 75,306 [75,306..75,309] (−10%) |
| ☐ | R9 p99 (µs) | **205 [203..210]** | 272 [271..273] |

Success criteria:
- R8 and R9 stay **below** EEVDF in throughput;
- R8 p99.9 is at EEVDF's level, whereas it was ~21 ms before ADR 0015.

The EEVDF values in this table and the two previous ones come from a different campaign than the
default's. Running the command with `eevdf,p18dp` finally compares them within the same campaign.

## 5. Optional: stall fix (~3 min)

```sh
# adapt the script's `cd ~/dev/AEGIS` line to the repository path
bash benchmarks/results/20261115T120701Z-p18-host-stall/stall-host.sh
```

☐ With the current binary, the `p10-live` and `p10-many` cases end in `SCX_EXIT_UNREG`. Expected
probe p99: 6.3 and 7.9 µs (`20261115T153208Z-p18-host-stall`).

For comparison, the binary from `94ba23f` (before ADR 0016) gave `SCX_EXIT_ERROR_STALL` in both
cases (`20261115T120701Z-p18-host-stall`).

## 6. Without a machine: regenerate the reports from raw data (< 1 min)

```sh
cp -r benchmarks/results/20261115T121442Z-phase06 /tmp/check06 && rm /tmp/check06/report.md
python3 -I benchmarks/scripts/phase06-report.py /tmp/check06
diff /tmp/check06/report.md benchmarks/results/20261115T121442Z-phase06/report.md   # no difference
```

☐ The result is the same for `20261115T123506Z-phase09`, `20261115T150018Z-phase06` and
`20261115T151031Z-phase09`, with `phase09-report.py` for the `phase09` directories.

## End

☐ `cat /sys/kernel/sched_ext/state` prints `disabled`. If not: `sudo scripts/recover.sh --apply`.
