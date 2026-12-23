#!/usr/bin/env python3
"""Phase 28 summary: vm/results/<id>-kfair-*/ -> summary.json + summary.md.

Reads only runs.jsonl and raw/ (no re-measurement). For every workload metric and configuration:
median [min..max] over rounds, n, and the median's change vs eevdf (or vs kaegis in ablation).
"""
import json
import re
import statistics
import sys
from pathlib import Path


def load_json(p):
    try:
        return json.loads(Path(p).read_text())
    except (OSError, ValueError):
        return None


def stress_metric(p, key="bogo-ops-per-second-real-time"):
    """Top-level (all instances) value of the first stressor in a stress-ng --yaml file."""
    try:
        txt = Path(p).read_text()
    except OSError:
        return None
    m = re.search(r"^metrics:\n    - stressor: \w+\n((?:      [\w-]+: .*\n)+)", txt, re.M)
    if not m:
        return None
    for line in m.group(1).splitlines():
        k, _, v = line.strip().partition(": ")
        if k == key:
            return float(v)
    return None


def kstats(p):
    out = {}
    try:
        for line in Path(p).read_text().splitlines():
            k, v = line.split()
            out[k] = int(v)
    except (OSError, ValueError):
        pass
    return out


def metrics(out, run):
    base = out / run["base"]
    w, m = run["w"], {}
    pr = load_json(f"{base}.probe.json")
    if pr and "latency" in pr:
        L = pr["latency"]
        m.update(probe_p50=L["p50_ns"] / 1e3, probe_p99=L["p99_ns"] / 1e3,
                 probe_p999=L["p999_ns"] / 1e3, probe_missed=pr.get("missed_periods"))
    if w in ("W1", "W2", "W6"):
        v = stress_metric(f"{base}.stress.yaml")
        if v is not None:
            m["hog_bogo_s"] = v
    if w == "W3" and run["extra"].get("messaging_s") is not None:
        m["messaging_s"] = run["extra"]["messaging_s"]
    if w in ("W4", "W5"):
        rp = load_json(f"{base}.rpc.json")
        if rp and "totals" in rp:
            L = rp["latency"]
            m.update(rpc_rps=rp["totals"]["requests_per_s"], rpc_p50=L["p50_ns"] / 1e3,
                     rpc_p99=L["p99_ns"] / 1e3, rpc_p999=L["p999_ns"] / 1e3)
            # Phase 42: thread CPU time per request, by role (servers are saturated in W4)
            n = sum(t["requests"] for t in rp.get("threads", []) if t["role"] == "client")
            for role in ("server", "client", "backend"):
                c = sum(t["cpu_ns"] for t in rp.get("threads", []) if t["role"] == role)
                if n and c:
                    m[f"rpc_{role}_cpu_us"] = c / n / 1e3
    if w in ("W8", "W9"):
        sy = load_json(f"{base}.synth.json")
        if sy and sy.get("threads"):
            p99 = sorted(th["wake_latency"]["p99_ns"] for th in sy["threads"])
            p50 = sorted(th["wake_latency"]["p50_ns"] for th in sy["threads"])
            m.update(int_p50=p50[len(p50) // 2] / 1e3, int_p99=p99[len(p99) // 2] / 1e3)
        if w == "W8":
            v = stress_metric(f"{base}.stress.yaml")
            if v is not None:
                m["hog_bogo_s"] = v
        elif run["extra"].get("churn_tasks") is not None:
            m["churn_tasks"] = run["extra"]["churn_tasks"]
    if w == "W10":
        try:
            v = [int(x) for x in Path(f"{base}.turns").read_text().split()]
        except (OSError, ValueError):
            v = []
        if len(v) > 1000:
            d = [(b - a) / 1e6 for a, b in zip(v, v[1:])]
            m.update(replay_s=(v[-1] - v[0]) / 1e9, replay_hitch=sum(1 for x in d if x > 50))
    if w == "W11":
        sv = load_json(f"{base}.svc.json")
        if sv and "totals" in sv:
            lat = sv.get("latency") or {}
            m["svc_rps"] = sv["totals"]["requests_per_s"]
            for k in ("p99", "p999"):
                if lat.get(k + "_ns") is not None:
                    m["svc_" + k] = lat[k + "_ns"] / 1e3
    if w == "W7":
        a = stress_metric(f"{base}.n0.yaml", "bogo-ops")
        b = stress_metric(f"{base}.n19.yaml", "bogo-ops")
        if a is not None and b is not None and a + b > 0:
            m["nice0_share_pct"] = 100.0 * a / (a + b)
    return m


LABELS = [
    ("W8", "int_p50", "W8 interactif + N hogs : p50", "µs"),
    ("W8", "int_p99", "W8 interactif + N hogs : p99", "µs"),
    ("W8", "hog_bogo_s", "W8 débit des N hogs", "bogo/s"),
    ("W9", "int_p50", "W9 interactif + tâches courtes : p50", "µs"),
    ("W9", "int_p99", "W9 interactif + tâches courtes : p99", "µs"),
    ("W9", "churn_tasks", "W9 tâches courtes terminées", ""),
    ("W1", "probe_p50", "W1 sonde, 2N hogs : p50", "µs"),
    ("W1", "probe_p99", "W1 sonde, 2N hogs : p99", "µs"),
    ("W1", "probe_p999", "W1 sonde, 2N hogs : p99.9", "µs"),
    ("W1", "hog_bogo_s", "W1 débit des 2N hogs", "bogo/s"),
    ("W2", "probe_p50", "W2 sonde, N/2 hogs : p50", "µs"),
    ("W2", "probe_p99", "W2 sonde, N/2 hogs : p99", "µs"),
    ("W2", "probe_p999", "W2 sonde, N/2 hogs : p99.9", "µs"),
    ("W2", "hog_bogo_s", "W2 débit des N/2 hogs", "bogo/s"),
    ("W3", "messaging_s", "W3 hackbench : durée", "s"),
    ("W3", "probe_p50", "W3 hackbench : sonde p50", "µs"),
    ("W3", "probe_p999", "W3 hackbench : sonde p99.9", "µs"),
    ("W4", "rpc_rps", "W4 rpc : requêtes/s", "/s"),
    ("W4", "rpc_p50", "W4 rpc : latence p50", "µs"),
    ("W4", "rpc_p99", "W4 rpc : latence p99", "µs"),
    ("W4", "rpc_p999", "W4 rpc : latence p99.9", "µs"),
    ("W4", "rpc_server_cpu_us", "W4 rpc: server thread CPU per request", "µs"),
    ("W4", "rpc_client_cpu_us", "W4 rpc: client thread CPU per request", "µs"),
    ("W5", "rpc_rps", "W5 chaîne rpc : requêtes/s", "/s"),
    ("W5", "rpc_p50", "W5 chaîne rpc : latence p50", "µs"),
    ("W5", "rpc_p99", "W5 chaîne rpc : latence p99", "µs"),
    ("W5", "rpc_p999", "W5 chaîne rpc : latence p99.9", "µs"),
    ("W5", "rpc_server_cpu_us", "W5 rpc chain: server thread CPU per request", "µs"),
    ("W5", "rpc_backend_cpu_us", "W5 rpc chain: backend thread CPU per request", "µs"),
    ("W5", "rpc_client_cpu_us", "W5 rpc chain: client thread CPU per request", "µs"),
    ("W6", "hog_bogo_s", "W6 débit, N hogs seuls", "bogo/s"),
    ("W10", "replay_s", "W10 0 A.D. replay 2000 turns + 2N hogs", "s"),
    ("W10", "replay_hitch", "W10 replay: turns > 50 ms", ""),
    ("W11", "svc_rps", "W11 service chain 80% + N hogs: requests/s", "/s"),
    ("W11", "svc_p99", "W11 service chain: p99", "µs"),
    ("W11", "svc_p999", "W11 service chain: p99.9", "µs"),
    ("W7", "nice0_share_pct", "W7 nice 0 contre nice 19 : part du nice 0 (attendu 98,6)", "%"),
]


def fmt(v):
    if v is None:
        return "—"
    a = abs(v)
    if a >= 1000:
        return f"{v:,.0f}".replace(",", " ")
    if a >= 100:
        return f"{v:.0f}"
    if a >= 10:
        return f"{v:.1f}"
    return f"{v:.2f}"


def main():
    out = Path(sys.argv[1])
    camp = load_json(out / "campaign.json") or {}
    runs = []
    try:
        for line in (out / "runs.jsonl").read_text().splitlines():
            if line.strip():
                runs.append(json.loads(line))
    except OSError:
        pass
    cfgs = []
    for r in runs:
        if r["cfg"] not in cfgs:
            cfgs.append(r["cfg"])
    ref = "eevdf" if "eevdf" in cfgs else ("kaegis" if "kaegis" in cfgs else (cfgs[0] if cfgs else None))
    vals = {}  # (w, metric, cfg) -> [values by round]
    for r in runs:
        for k, v in metrics(out, r).items():
            if v is not None:
                vals.setdefault((r["w"], k, r["cfg"]), []).append(v)
    # in-kernel mechanism counters per run (after - before)
    kst = {}
    for p in sorted((out / "raw").glob("*.kstats.before.txt")):
        tag = p.name[: -len(".kstats.before.txt")]
        b, a = kstats(p), kstats(out / "raw" / f"{tag}.kstats.after.txt")
        kst[tag] = {k: a.get(k, 0) - b.get(k, 0) for k in a}
    # sched_ext exits
    exits = {}
    for p in sorted((out / "raw").glob("*.aegis-stats.json")):
        s = load_json(p) or {}
        exits[p.name.split(".")[0]] = (s.get("exit") or {}).get("kind_name", "none")

    summ = {"campaign": camp.get("mode"), "reference": ref, "configs": cfgs, "metrics": [],
            "kstats": kst, "scx_exits": exits}
    lines = [f"# Phase 28 — {out.name}", "",
             f"Mode `{camp.get('mode')}`, VM {camp.get('vm')}, noyau {camp.get('kernel', {}).get('commit', '?')[:12]}"
             f" (patch sha256 {camp.get('kernel', {}).get('patch_sha256', '?')[:12]}), qemu « {camp.get('qemu')} ».",
             "Valeurs : médiane [min..max] (n tours) ; Δ = écart de la médiane à la référence "
             f"`{ref}`. Généré par `vm/kfair/summary.py` depuis `runs.jsonl` et `raw/`.", "",
             "| métrique | " + " | ".join(cfgs) + " |", "|---|" + "---|" * len(cfgs)]
    for w, k, label, unit in LABELS:
        cells, any_v = [], False
        refv = vals.get((w, k, ref))
        refm = statistics.median(refv) if refv else None
        row = {"w": w, "metric": k, "label": label, "unit": unit, "by_cfg": {}}
        for c in cfgs:
            v = vals.get((w, k, c))
            if not v:
                cells.append("—")
                continue
            any_v = True
            med = statistics.median(v)
            d = "" if c == ref or not refm else f" ({100.0 * (med - refm) / refm:+.0f} %)"
            cells.append(f"{fmt(med)} [{fmt(min(v))}..{fmt(max(v))}] ({len(v)}){d}")
            row["by_cfg"][c] = {"median": med, "min": min(v), "max": max(v), "n": len(v), "values": v}
        if any_v:
            lines.append(f"| {label} ({unit}) | " + " | ".join(cells) + " |")
            summ["metrics"].append(row)
    if kst:
        keys = sorted({k for d in kst.values() for k in d})
        lines += ["", "## Compteurs du noyau (`/sys/kernel/debug/sched/aegis_stats`, delta par run)", "",
                  "| run | " + " | ".join(keys) + " |", "|---|" + "---|" * len(keys)]
        for tag, d in kst.items():
            lines.append(f"| {tag} | " + " | ".join(str(d.get(k, 0)) for k in keys) + " |")
    if exits:
        lines += ["", "## Arrêts de sched_ext (configuration scx)", ""]
        lines += [f"- {t} : `{k}`" for t, k in exits.items()]
    (out / "summary.json").write_text(json.dumps(summ, indent=1) + "\n")
    (out / "summary.md").write_text("\n".join(lines) + "\n")
    print("\n".join(lines))


if __name__ == "__main__":
    main()
