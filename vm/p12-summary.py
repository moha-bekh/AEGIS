#!/usr/bin/env python3
"""Summarize a Phase 12 VM campaign (vm/p12-run.sh): median [min..max] per target and config.

Fails (exit 1) on any ejection, missing stats, scheduler not disabled at the end, or unstable
task set. Migrations are se.nr_migrations deltas of the measured threads (+ main thread)."""
import argparse
import json
from collections import defaultdict
from pathlib import Path
from statistics import median

ORDER = ["eevdf", "p10", "p10m", "p10a", "p10b", "p10ab"]


def snapshot(path):
    return {int(t): int(c) for t, c in (line.split() for line in path.read_text().splitlines())}


def migration_rate(base, expected, app=False):
    stem = f"{base}.app" if app else str(base)
    before, after = snapshot(Path(f"{stem}.before")), snapshot(Path(f"{stem}.after"))
    if before.keys() != after.keys() or len(before) != expected + 1:
        raise ValueError(f"unstable task set: {stem} ({len(before)} vs {expected + 1})")
    delta = sum(after[t] - before[t] for t in before)
    if delta < 0:
        raise ValueError(f"counter decreased: {stem}")
    t0, t1 = (int(Path(f"{base}.{x}_ns").read_text()) for x in ("before", "after"))
    return delta / ((t1 - t0) / 1e9)


def agg(values, fmt="{:.1f}"):
    if not values:
        return "—"
    f = lambda v: fmt.format(v)
    return f"{f(median(values))} [{f(min(values))}..{f(max(values))}]"


def load(path):
    return json.loads(path.read_text())


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("directory", type=Path)
    ap.add_argument("--json", type=Path, help="also write the raw per-rep values here")
    args = ap.parse_args()
    outs = sorted(args.directory.glob("collect/*/out"))
    if not outs:
        raise SystemExit("no collected targets")
    everything = {}
    print("# Phase 12 in VMs\n")
    for out in outs:
        target = out.parent.name
        facts = {}
        llcs = []
        for line in (out / "facts.env").read_text().splitlines():
            if line.startswith("llc="):
                llcs.append(line[4:])
            elif "=" in line:
                k, v = line.split("=", 1)
                facts[k] = v
        ncpu = int(facts["nproc"])
        if facts.get("sched_ext_state_end") != "disabled":
            raise ValueError(f"scheduler not disabled at end: {out}")
        status = (out / "status.tsv").read_text().splitlines()
        for line in status:
            if line.split("\t")[1:] not in (["baseline", "disabled"], ["yes", "disabled"]):
                raise ValueError(f"scheduler failure: {line}")
        exits = defaultdict(int)
        for sp in (out / "raw").glob("*.aegis-stats.json"):
            ex = load(sp).get("exit") or {}
            exits[(ex.get("kind_name"), ex.get("exit_code"))] += 1
            if ex.get("kind_name") != "SCX_EXIT_UNREG" or ex.get("exit_code") != 0:
                raise ValueError(f"ejection or missing exit: {sp}: {ex}")
        nstats = sum(exits.values())
        nsched = sum(1 for line in status if line.split("\t")[1] == "yes")
        if nstats != nsched:
            raise ValueError(f"{target}: {nsched} scheduler runs but {nstats} stats files")
        res = defaultdict(lambda: defaultdict(list))
        unstable = []
        for before in sorted((out / "raw").glob("*.before")):
            base = before.with_suffix("")
            if base.name.endswith(".app"):
                continue
            config, rest = base.name.rsplit("-r", 1)
            scen = rest.split("-", 1)[1]
            m = res[config]
            if scen == "H":
                try:
                    m["H_mig"].append(migration_rate(base, 8 * ncpu))
                except ValueError as e:
                    # pingpong threads may exit before the late "after" snapshot (EEVDF, 16 vCPU:
                    # the fair-class shell competes with 128 threads); excluded, reported below
                    unstable.append(str(e))
                pp = load(Path(f"{base}.hog.json"))
                dur = (pp["end_ns"] - pp["start_ns"]) / 1e9
                m["H_rt"].append(pp["totals"]["roundtrips"] / dur / 1000)
                pr = load(Path(f"{base}.probe.json"))["latency"]
                m["H_p50"].append(pr["p50_ns"] / 1000)
                m["H_p99"].append(pr["p99_ns"] / 1000)
                continue
            m[f"{scen}_mig"].append(migration_rate(base, ncpu * (2 if scen == "S1" else 1)))
            m[f"{scen}_rate"].append(load(Path(f"{base}.hog.json"))["totals"]["work_units_per_s"] / 1e6)
            if scen == "S1":
                pr = load(Path(f"{base}.probe.json"))["latency"]
                m["S1_p99"].append(pr["p99_ns"] / 1000)
            else:
                m[f"{scen}_app_mig"].append(migration_rate(base, 8, app=True))
                syn = load(Path(f"{base}.synth.json"))
                w = [t for t in syn["threads"] if t["role"] == "worker"]
                if len(w) != 8:
                    raise ValueError(f"expected 8 workers: {base}")
                m[f"{scen}_p99"].append(median(t["wake_latency"]["p99_ns"] for t in w) / 1000)
                if scen == "S6":
                    tt = [t["touch_ns"] / t["touches"] / 1000 for t in w if t["touches"]]
                    m["S6_touch"].append(median(tt))
        # scheduler counters per config (whole loader lifetime, all scenarios of one rep)
        for sp in sorted((out / "raw").glob("*.aegis-stats.json")):
            config = sp.name.rsplit("-r", 1)[0]
            t = load(sp)["totals"]
            own, steal, aged = t.get("llc_own", 0), t.get("llc_steal", 0), t.get("llc_steal_aged", 0)
            if own + steal:
                res[config]["llc_steal_pct"].append(100 * steal / (own + steal))
                res[config]["llc_aged_pct"].append(100 * aged / (own + steal))
            lp, lf = t.get("local_pick", 0), t.get("local_fallback", 0)
            if lp + lf:
                res[config]["local_pick_pct"].append(100 * lp / (lp + lf))
        everything[target] = {c: dict(v) for c, v in res.items()}
        print(f"## {target} — {facts.get('kernel')} — {ncpu} vCPU, {len(llcs)} LLC ({'; '.join(llcs)})\n")
        print(f"Aegis exits: {dict((f'{k[0]}/{k[1]}', v) for k, v in exits.items())}; "
              f"final state {facts.get('sched_ext_state_end')}\n")
        cols = [
            ("S1_mig", "S1 hog migr./s"), ("S1_p99", "S1 probe p99 µs"),
            ("S2_p99", "S2 p99 µs"), ("S2_app_mig", "S2 inter. migr./s"),
            ("S6_p99", "S6 p99 µs"), ("S6_touch", "S6 walk µs"),
            ("H_p50", "H probe p50 µs"), ("H_p99", "H probe p99 µs"),
            ("H_rt", "H round trips k/s"), ("H_mig", "H migr./s"),
            ("S1_rate", "S1 hog throughput M/s"), ("S2_rate", "S2 hog throughput M/s"),
        ]
        print("| config | " + " | ".join(c[1] for c in cols) + " |")
        print("|---|" + "---:|" * len(cols))
        for config in sorted(res, key=lambda c: ORDER.index(c) if c in ORDER else 99):
            m = res[config]
            print(f"| {config} | " + " | ".join(agg(m.get(k, [])) for k, _ in cols) + " |")
        if unstable:
            print("H migrations excluded (unstable thread set): " +
                  ", ".join(u.split("/raw/")[-1].split(" ")[0] for u in unstable) + "\n")
        extra = [(c, res[c]) for c in res if res[c].get("llc_steal_pct") or res[c].get("local_pick_pct")]
        if extra:
            print("\nCounters (loader lifetime, per round):\n")
            print("| config | LLC steals % | \"aged\" steals % | local picks % |")
            print("|---|---:|---:|---:|")
            for c, m in sorted(extra, key=lambda x: ORDER.index(x[0]) if x[0] in ORDER else 99):
                print(f"| {c} | {agg(m.get('llc_steal_pct', []), '{:.2f}')} | "
                      f"{agg(m.get('llc_aged_pct', []), '{:.2f}')} | {agg(m.get('local_pick_pct', []))} |")
        print()
    if args.json:
        args.json.write_text(json.dumps(everything, indent=1))


if __name__ == "__main__":
    main()
