#!/usr/bin/env python3
"""Summarize migration experiments and optionally enforce the S1 improvement target."""
import argparse
import json
from collections import defaultdict
from pathlib import Path
from statistics import median


def snapshot(path):
    return {int(tid): int(count) for tid, count in
            (line.split() for line in path.read_text().splitlines())}


def migration_rate(base, expected, app=False):
    stem = f"{base}.app" if app else str(base)
    before = snapshot(Path(f"{stem}.before"))
    after = snapshot(Path(f"{stem}.after"))
    if before.keys() != after.keys() or len(before) != expected + 1:
        raise ValueError(f"unstable task set: {stem}")
    delta = sum(after[t] - before[t] for t in before)
    if delta < 0:
        raise ValueError(f"counter decreased: {stem}")
    start, end = (Path(f"{base}.{x}_ns") for x in ("before", "after"))
    elapsed = (int(end.read_text()) - int(start.read_text())) / 1e9 if start.exists() else 0
    return delta, elapsed


def aggregate(values):
    if not values:
        return "—"
    return f"{median(values):.1f} [{min(values):.1f}..{max(values):.1f}] (n={len(values)})"


def load(path):
    return json.loads(path.read_text())


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("directory", type=Path)
    parser.add_argument("--assert-improved", action="store_true",
                        help="fail unless p10-local migrations/s <= p10 / 3 on every target")
    args = parser.parse_args()
    print("# Migrations in VMs\n")
    failed = False
    targets = list(sorted(args.directory.glob("collect/*/out")))
    if not targets:
        raise ValueError("no collected targets")
    for out in targets:
        facts = dict(line.split("=", 1) for line in (out / "facts.env").read_text().splitlines()
                     if "=" in line and not line.startswith("llc="))
        dur = int(facts["duration_s"].split()[0])
        ncpu = int(facts["nproc"])
        status = (out / "status.tsv").read_text().splitlines()
        if facts.get("sched_ext_state_end") != "disabled":
            raise ValueError(f"scheduler not disabled at end: {out}")
        if any(line.split("\t")[1:] not in (["baseline", "disabled"], ["yes", "disabled"])
               for line in status):
            raise ValueError(f"scheduler failure: {out / 'status.tsv'}")
        for stats_path in (out / "raw").glob("*.aegis-stats.json"):
            exit_info = load(stats_path).get("exit") or {}
            if exit_info.get("kind_name") != "SCX_EXIT_UNREG" or exit_info.get("exit_code") != 0:
                raise ValueError(f"scheduler ejection or missing exit: {stats_path}")
        results = defaultdict(lambda: defaultdict(list))
        for scenario in ("S1", "S2", "S6"):
            for before_path in sorted((out / "raw").glob(f"*-{scenario}.before")):
                base = before_path.with_suffix("")
                config = base.name.rsplit("-r", 1)[0]
                delta, elapsed = migration_rate(base, ncpu * (2 if scenario == "S1" else 1))
                results[config][f"{scenario}_hog_mig"].append(delta / (elapsed or dur))
                hog = load(Path(f"{base}.hog.json"))
                results[config][f"{scenario}_hog_rate"].append(hog["totals"]["work_units_per_s"])
                if scenario == "S1":
                    probe = load(Path(f"{base}.probe.json"))
                    results[config]["S1_p99"].append(probe["latency"]["p99_ns"] / 1000)
                else:
                    delta, elapsed = migration_rate(base, 8, app=True)
                    results[config][f"{scenario}_app_mig"].append(delta / (elapsed or (dur - 2)))
                    synth = load(Path(f"{base}.synth.json"))
                    workers = [t for t in synth["threads"] if t["role"] == "worker"]
                    if len(workers) != 8:
                        raise ValueError(f"expected 8 workers: {base}")
                    results[config][f"{scenario}_p99"].append(
                        median(t["wake_latency"]["p99_ns"] for t in workers) / 1000)
                    if scenario == "S6":
                        times = [t["touch_ns"] / t["touches"] / 1000 for t in workers if t["touches"]]
                        if len(times) != 8:
                            raise ValueError(f"missing cache touches: {base}")
                        results[config]["S6_touch"].append(median(times))
        print(f"## {out.parent.name}\n")
        print("| Configuration | S1 hog migrations/s | S1 p99 µs | S2 interactive migrations/s | S2 p99 µs | S6 interactive migrations/s | S6 p99 µs | S6 walk µs | S1 hog throughput | S2 hog throughput | S6 hog throughput |")
        print("|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|")
        cols = ("S1_hog_mig", "S1_p99", "S2_app_mig", "S2_p99", "S6_app_mig", "S6_p99", "S6_touch", "S1_hog_rate", "S2_hog_rate", "S6_hog_rate")
        for config, metrics in sorted(results.items()):
            print("| " + " | ".join([config] + [aggregate(metrics[c]) for c in cols]) + " |")
        print("\nBreakdown of instrumented migrations, percentage of the total per round:\n")
        print("| Scenario | LAT | BATCH | direct | preemption | SMT | victim | other |")
        print("|---|---:|---:|---:|---:|---:|---:|---:|")
        paths = ("mig_lat", "mig_batch", "mig_direct", "mig_preempt", "mig_smt", "mig_victim", "mig_other")
        for scenario in ("S1", "S2", "S6"):
            stats = [load(f)["totals"] for f in sorted((out / "raw").glob(f"p10-stats-r*-{scenario}.aegis-stats.json"))]
            if not stats:
                continue
            ratios = {path: [] for path in paths}
            for row in stats:
                total = sum(row.get(path, 0) for path in paths)
                if total:
                    for path in paths:
                        ratios[path].append(100 * row.get(path, 0) / total)
            print("| " + " | ".join([scenario] + [aggregate(ratios[path]) for path in paths]) + " |")
        if args.assert_improved:
            params = facts["duration_s"]
            reps = int(params.split("reps=", 1)[1].split()[0])
            configs = params.split("configs=", 1)[1].split()
            expected = {f"{config}-r{rep}-{scenario}" for config in configs
                        for rep in range(1, reps + 1) for scenario in ("S1", "S2", "S6")}
            actual = {line.split("\t", 1)[0] for line in status}
            if expected != actual:
                raise ValueError(f"missing or unexpected scenario statuses: {out}")
            for tag in expected:
                if not tag.startswith("eevdf-") and not (out / "raw" / f"{tag}.aegis-stats.json").is_file():
                    raise ValueError(f"missing final scheduler stats: {tag}")
            for config in ("eevdf", "p10", "p10-local"):
                for scenario in ("S1", "S2", "S6"):
                    if len(results.get(config, {}).get(f"{scenario}_hog_mig", [])) < 3:
                        raise ValueError(f"three {config} {scenario} repetitions are required")
            p10 = results.get("p10", {}).get("S1_hog_mig", [])
            local = results.get("p10-local", {}).get("S1_hog_mig", [])
            if len(p10) < 3 or len(local) < 3:
                raise ValueError("three p10 and p10-local repetitions are required")
            if median(local) > median(p10) / 3:
                failed = True
        print()
    return int(failed)


if __name__ == "__main__":
    raise SystemExit(main())
