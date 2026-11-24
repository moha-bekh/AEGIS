# FAIR-04 — Hierarchical cgroup weights: `--cgroup-hier` (FAIR-D, opt-in)

> 2026-11-22. User request: "ok go tous faire" (follow-up 3: FAIR-D, cgroup hierarchy).
> Baseline: `FAIR-01-baseline.md` (F5b fails for every scheduler, EEVDF included).

## Failure
FAIR-01 F5b: slice P contains two child groups, p1 (12 hogs) and p2 (36 hogs). Slice Q (12 hogs) is
its sibling. All weights are 100. GPS gives P and Q 12 CPUs each, and splits P's 12 between p1 and
p2 (6 + 6). So the expected share per task is 50% for p1, 16.7% for p2 and 100% for Q.
- Flat `--cgroup-weight` divides a leaf group's weight among its runnable tasks, but it treats p1, p2
  and Q as three peers. Result: 64 / 23 / 64%, share error 34%.
- EEVDF misses by 76–79%, at 10, 30 and 60 s (`20261122T164205Z`, `20261122T170118Z`). Q gets
  about 7.8 CPUs instead of 12. This is not a settling artefact.

## Mechanism
`--cgroup-hier` (BPF `feat_cg_hier`; it implies `--cgroup-weight`, conflicts with `--cgroup-share`)
is scx_flatcg's flattening, applied to Aegis's vtime charge:
- `cg_nr` (hash keyed by `task_group` pointer) counts **runnable tasks per subtree**. In
  `ops.runnable` / `ops.quiescent`, `cg_hier_add()` walks from the task's group to the root (at most
  10 levels) and adds ±1 at every level.
- When a subtree becomes active (0 → 1), its `cpu.weight` is added to the parent's `csum`. When it
  goes idle (1 → 0), it is removed.
- A group's flattened share is `f = Π over levels of w / csum(parent)`.
- The task's vtime charge is `d × nr(leaf) / f`. Tasks in the root group are not scaled.
- `cpu.weight` can change while a group stays runnable, so `cg_scale` re-reads it and moves `csum` by
  the difference. A cmpxchg on the cached weight makes sure each change is applied once. Without
  this, one F5a round in three kept weight 100 (the weight was set after hogs that never sleep had
  started): share error 98%.
- The charge is normalised by the runnable count at the root, `d × nr / (f × N)`. A machine with one
  active group is then charged exactly `d`, as without the option. Only the ratios between groups
  matter for fairness, but an absolute `× nr` charge skews every vtime constant (vclock, LAT credit,
  lag bounds). The first build, without the normalisation, cost Q1 probe p50 +30%, Q8 0 A.D. +46% and
  Q10 API p99 +138% (`20261122T174055Z-quick`).
- `--cgroup-max` (cpu.max quota) is unchanged and combines with it.

Known approximations:
- The 0 → 1 / 1 → 0 transitions update `nr` and `csum` in two atomic steps, so concurrent
  transitions on two CPUs can leave a transient error.
- A group that has both its own tasks and active child groups splits by `nr` of the whole subtree.
  The kernel would instead give its own tasks a share next to the children's.
- Cost: two walks of up to 10 levels of hash lookups per wakeup/sleep pair, and one walk per charge.

## Measurements
| run | what | result |
|---|---|---|
| `20261122T170118Z-fair01` | F5a/F5b/F5c/F1b/F3, 3 rounds of 30 s, eevdf vs `--cgroup-weight --cgroup-max` vs `--cgroup-hier --cgroup-max` (first build) | **F5b 34.1 → 1.67%** (EEVDF 79.0), Jain 0.952 → 1.000, max lag 10.4 → 0.72 s. F5c, F1b, F3 equal to flat. F5a: 1 round of 3 at 98% (stale weight, fixed below) |
| `20261122T172903Z-fair01` | F5a/F5b, 5 rounds of 30 s, after the weight fix | F5a 2.55% [1.88..3.34] (flat 1.36, EEVDF 1.5–3.5); F5b **2.03% [1.61..2.28]** vs flat 34.3% |
| Gate A | `--cgroup-hier`, 0/12/48 hogs, then 0/48 after the fix | 0 failures (`20261122T1659*`, `1700*`, `172735Z`, `172816Z`); `cgroup_hier: true` in the stats |
| `20261122T174055Z-quick` | first build (no normalisation), 2 rounds | Q1 probe p50 +30%, Q2 +27%, Q8 +46%, Q10 API p99 +138%: rejected, led to the normalisation |
| Gate A | normalised build, 0/48 hogs | 0 failures (`20261122T175008Z`, `175049Z`) |
| `20261122T175140Z-fair01` | normalised build, F5a/F5b/F5c/F3, 3 rounds of 30 s, vs flat | F5a 3.79% (flat 1.03), **F5b 1.67%** (flat 34.7), F5c 0.56% (flat 0.55), F3 equal share, 1 s window error p99 11% (flat 4.9%) |
| `20261122T180519Z-quick` | normalised `--cgroup-hier` (B1) and flat `--cgroup-weight` (B2) vs default, 2 rounds | see Cost |

## Cost (quick screen `20261122T180519Z`, verdicts vs default)
| row | `--cgroup-hier` | flat `--cgroup-weight` |
|---|---|---|
| Q1 probe p50 / p99 | +24% / +20% worse | +12% / +16% worse |
| Q2 interactive p99 | +20% worse | +7% to confirm |
| Q6 rpc chain p99 | +6% | +2% |
| Q8 0 A.D. 2000 turns | +17% to confirm; turns > 50 ms 42 → 26 | **+52% worse**; turns > 50 ms 42 → 22 |
| Q9 service chain requests/s | −7% | −1% |
| Q10 API tenant p99 | to confirm (rounds +112%, −74%); 5 rounds `20261122T234201Z`: +16% (−72%, +1522%, +16%, −66%, +305%) | to confirm (+560%, −83%); 5 rounds: −13% (−42%, +29%, −13%, −76%, +23%) |
| Q3, Q4, Q5, hog throughput | in noise | in noise |

Any per-group charge costs on a desktop, where the probe, the game and the hogs sit in different
systemd scopes. Each scope is a group, so the cgroup policy now arbitrates between them. That is the
cost of enforcing cgroup weights, not a bug of the hierarchy: flat `--cgroup-weight` pays it too.
`--cgroup-hier` pays a little more on the probe and the service chain, and less on the game.

## Decision
- `--cgroup-hier` is **accepted, opt-in**. It is the only configuration measured here that meets
  contract T4 (group share error ≤ 5%) on the nested case, where EEVDF does not.
- Not promoted (see Cost): cgroup weights stay off by default, like `--cgroup-weight` (Phase 28). Default
  Aegis is cgroup-blind by design (SERVER-05: per-group charging costs latency tenants).
- Recommended where cgroup weights are a policy: systemd slices with `CPUWeight=`, containers.
