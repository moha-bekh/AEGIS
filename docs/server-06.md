# SERVER-06 — Server profile (`--server`)

> 2026-11-20. Plan: `docs/server-roadmap.md` §SERVER-06.

## What it is
`--server` = the fixed set of mechanisms that won in SERVER-03..05, on top of `--profile p10`.
Each member stays available alone.

| member | phase | measured gain | why not in the default |
|---|---|---|---|
| `--wake-llc-mode 9` | SERVER-03 | V4 dropped 8.41 → 0.21%, V5 p99 16.4 → 1.24 ms, M2 p99 2.46 → 1.26 ms | G6 game replay 24.8 → 35.5 s |

Not members: the SERVER-04 loan (dropped, H-4b refuted), `--cgroup-share` (SERVER-05 refuted),
`--cgroup-weight`/`--cgroup-max` (worse for the latency tenant, SERVER-03).

An explicit `--wake-llc-mode N` wins over `--server`. Without `--server` the configuration is
bit for bit the default (`wake_llc_mode` 1).

## Validation
`--server` sets only the one rodata value already measured as `--wake-llc-mode 9` at levels 2
and 3 (`docs/server-03.md`), so no new campaign: Gate A with `--server`, and `stats.json` must
show `wake_llc_mode` 9 with `--server` and 1 without.

Result: Gate A `--server` 0 failures at 0, 12, 48 hogs (`20261120T053457Z`, `053528Z`,
`053559Z`); `stats.json`: `wake_llc_mode` 9 with `--server`, 1 without (`20261120T051110Z`).
