#!/usr/bin/env python3
"""Report for benchmarks/scripts/deck-game-power.sh: cuts the MangoHud log on each step window
and gives, per scheduler, the median over rounds of average FPS, 1 % low, frame time p99,
CPU load, CPU power, GPU power, GPU clock and CPU clock (plus the per-round values).

usage: deck-game-power-report.py RESULTS_DIR   (writes RESULTS_DIR/report.md, prints it)
The log's time origin is its birth time (campaign.json csv_birth_unix), else the time in its name.
"""
import csv, datetime as dt, json, statistics as st, sys
from collections import defaultdict
from pathlib import Path

d = Path(sys.argv[1])
camp = json.load(open(d / "campaign.json"))
path = d / "mangohud" / camp["mangohud_csv"]
rows = list(csv.reader(open(path)))
hdr = rows[2]; idx = {k: i for i, k in enumerate(hdr)}
data = [r for r in rows[3:] if len(r) == len(hdr)]
try:
    origin = float(camp["csv_birth_unix"]); assert origin > 0
except (ValueError, AssertionError, KeyError):
    stamp = path.stem.split("_", 1)[1]
    origin = dt.datetime.strptime(stamp, "%Y-%m-%d_%H-%M-%S").timestamp()
steps = [json.loads(l) for l in open(d / "steps.jsonl")]


def q(xs, p):
    xs = sorted(xs); return xs[min(len(xs) - 1, int(p * len(xs)))]


def window(s):
    sel = [r for r in data if s["t0"] <= origin + float(r[idx["elapsed"]]) / 1e9 <= s["t1"]]
    if len(sel) < 50:
        return None
    ft = [float(r[idx["frametime"]]) for r in sel]
    worst = sorted(ft)[-max(1, len(ft) // 100):]
    f = lambda k: st.median(float(r[idx[k]]) for r in sel)
    return {"FPS": 1000 * len(ft) / sum(ft), "1% low": 1000 / st.mean(worst), "ft p99 ms": q(ft, 0.99),
            "CPU %": f("cpu_load"), "CPU W": f("cpu_power"), "GPU W": f("gpu_power"),
            "GPU MHz": f("gpu_core_clock"), "CPU MHz": f("cpu_mhz"), "frames": len(ft)}


def cpusnap(tag):
    """Per-CPU deltas from the step snapshots (absent in the first campaign)."""
    a, b = d / "raw" / f"{tag}.snap0", d / "raw" / f"{tag}.snap1"
    if not (a.exists() and b.exists()):
        return {}
    def rd(p):
        m = defaultdict(dict)
        for l in open(p):
            t = l.split(); c = t[0]
            for k, v in zip(t[1::2], t[2::2]):
                m[c][k] = float(v)
        return m
    x, y = rd(a), rd(b)
    busy = {c: (y[c]["busy"] - x[c]["busy"]) / max(1, y[c]["total"] - x[c]["total"]) for c in x if "busy" in x[c]}
    dl = {c: {k: y[c][k] - x[c][k] for k in x[c]} for c in x}
    idle = sum(v for c in dl for k, v in dl[c].items() if k.endswith("_time"))
    deep = sum(v for c in dl for k, v in dl[c].items() if k.endswith("_time") and k.startswith(("state2", "state3")))
    ent = sum(v for c in dl for k, v in dl[c].items() if k.endswith("_usage"))
    return {"deep %": 100 * deep / idle if idle else 0.0, "idle ent/s": ent / camp["step_s"],
            "CPUs >50 %": sum(1 for v in busy.values() if v > 0.5),
            "busy spread": "/".join(f"{100 * busy[c]:.0f}" for c in sorted(busy, key=lambda c: int(c[3:])))}


agg = defaultdict(lambda: defaultdict(list)); per = defaultdict(list)
for s in steps:
    m = window(s)
    if m is None:
        continue
    hl = d / "raw" / f"r{s['rep']}-{s['sched']}.hogs.log"
    if hl.exists():
        for l in open(hl):
            t = l.split()
            if len(t) >= 9 and t[1] == "metrc:" and t[3] == "cpu" and t[4].isdigit():
                m["hogs ops/s"] = float(t[8])
    cs = cpusnap(f"r{s['rep']}-{s['sched']}")
    spread = cs.pop("busy spread", None); m.update(cs)
    per[s["sched"]].append((s["rep"], m, spread))
    for k, v in m.items():
        agg[s["sched"]][k].append(v)
cols = ["FPS", "1% low", "ft p99 ms", "CPU %", "CPU W", "GPU W", "GPU MHz", "CPU MHz"]
cols += [c for c in ("deep %", "idle ent/s", "CPUs >50 %", "hogs ops/s") if any(agg[s].get(c) for s in agg)]
vf = d / "variants.txt"
order = ([l.split()[0] for l in open(vf) if l.strip() and not l.startswith("#")] if vf.exists()
         else list(dict.fromkeys(s["sched"] for s in sorted(steps, key=lambda s: s["sched"] != "eevdf"))))
order = [s for s in order if s in agg]
out = [f"# Steam Deck in-game power rounds: `{d.name}`", "",
       f"Game log `{camp['mangohud_csv']}`; {camp['reps']} rounds x {camp['step_s']} s per scheduler "
       f"(after {camp['settle_s']} s settle), player standing still. Median over rounds; Δ vs EEVDF in brackets.", "",
       "| sched | n | " + " | ".join(cols) + " |", "|---|---|" + "---|" * len(cols)]
base = {c: st.median(agg["eevdf"][c]) for c in cols} if agg.get("eevdf") else {}
for s in order:
    a = agg[s]; cells = []
    for c in cols:
        x = st.median(a[c]); cell = f"{x:.1f}" if x < 1000 else f"{x:.0f}"
        if base and s != "eevdf" and c in ("FPS", "1% low", "CPU W", "GPU MHz"):
            cell += f" ({100 * (x - base[c]) / base[c]:+.0f} %)" if c != "CPU W" else f" ({x - base[c]:+.1f})"
        cells.append(cell)
    out.append(f"| {s} | {len(a['FPS'])} | " + " | ".join(cells) + " |")
out += ["", "Per round (FPS / CPU W / GPU MHz):", ""]
for s in order:
    out.append(f"- {s}: " + ", ".join(f"r{r} {m['FPS']:.1f} / {m['CPU W']:.1f} / {m['GPU MHz']:.0f}" + (f" [busy % per CPU {sp}]" if sp else "")
                                       for r, m, sp in sorted(per[s], key=lambda t: t[0])))
txt = "\n".join(out) + "\n"
(d / "report.md").write_text(txt)
print(txt)
