#!/usr/bin/env python3
"""Refresh the "Aegis vs EEVDF" tables of docs/site/reference-page.html from raw campaigns.

Usage: page-tables.py PAGE --p06 DIR --p09 DIR [--cand aegis] [--ref eevdf]
Every known row label is rewritten in place: EEVDF value, Aegis value, verdict ("≈" inside the
noise band max(10 %, spread of either side), else the winner). Rows whose data the campaign does
not have (e.g. S6 without --s6) are left untouched and listed on stderr. Values: median of rounds.
Row labels are matched in French (the existing page, decimal comma) and in English (EN_LABELS,
decimal point), so both a French and an English page can be refreshed.
"""
import argparse
import importlib.util
import re
import statistics
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent


def mod(name):
    spec = importlib.util.spec_from_file_location(name.replace("-", "_"), HERE / f"{name}.py")
    m = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m)
    return m


P06, P09 = mod("phase06-report"), mod("phase09-report")

# French page label -> (campaign, scenario, load or None, metric, lower_is_better)
ROWS = {
    "Sonde p50, 24 hogs": ("06", "S1", 24, "probe_p50_us", True),
    "Sonde p99, 24 hogs": ("06", "S1", 24, "probe_p99_us", True),
    "Sonde p99.9, 24 hogs": ("06", "S1", 24, "probe_p999_us", True),
    "Sonde max, 24 hogs": ("06", "S1", 24, "probe_max_us", True),
    "Sonde p50, 48 hogs": ("06", "S1", 48, "probe_p50_us", True),
    "Sonde p99, 48 hogs": ("06", "S1", 48, "probe_p99_us", True),
    "Sonde p99.9, 48 hogs": ("06", "S1", 48, "probe_p999_us", True),
    "Sonde max, 48 hogs": ("06", "S1", 48, "probe_max_us", True),
    "Réveils ratés, 48 hogs (sur ~6 660)": ("06", "S1", 48, "probe_missed", True),
    "Débit des hogs, 48": ("06", "S1", 48, "hog_bogo_per_s", False),
    "Équité (Jain, 1 = parfaite), 48 hogs": ("06", "S1", 48, "hog_jain", False),
    "Interactif + 24 hogs : p50": ("06", "S2", None, "lat_p50_us", True),
    "Interactif + 24 hogs : p99": ("06", "S2", None, "lat_p99_us", True),
    "Rafales + 24 hogs : p50": ("06", "S3", None, "lat_p50_us", True),
    "Rafales + 24 hogs : p99": ("06", "S3", None, "lat_p99_us", True),
    "Travail des rafales (S3)": ("06", "S3", None, "work_units_per_s", False),
    "Cache chaud + 24 hogs : p50": ("06", "S6", None, "lat_p50_us", True),
    "Cache chaud + 24 hogs : p99": ("06", "S6", None, "lat_p99_us", True),
    "Parcours cache 2 Mio (S6, plus bas = plus chaud)": ("06", "S6", None, "touch_us", True),
    "Lectures disque + 24 hogs (S5)": ("06", "S5", None, "reads_per_s", False),
    "Latence E/S p99 (S5)": ("06", "S5", None, "lat_p99_us", True),
    "Débit des hogs pendant S5": ("06", "S5", None, "hog_bogo_per_s", False),
    "Compilation kernel : durée": ("09", "R1", None, "kbuild_s", True),
    "Compilation : sonde p99.9": ("09", "R1", None, "probe_p999", True),
    "Compilation : interactif p99": ("09", "R1", None, "inter_p99", True),
    "Encodage x264 : durée": ("09", "R2", None, "encode_s", True),
    "Encodage : sonde p99": ("09", "R2", None, "probe_p99", True),
    "Compression xz : durée": ("09", "R3", None, "xz_s", True),
    "Rendu Blender : durée": ("09", "R4", None, "render_s", True),
    "Blender : sonde p99.9": ("09", "R4", None, "probe_p999", True),
    "hackbench : durée": ("09", "R5", None, "messaging_s", True),
    "hackbench : sonde p99": ("09", "R5", None, "probe_p99", True),
    "hackbench : sonde p99.9": ("09", "R5", None, "probe_p999", True),
    "SQLite + 24 hogs : transactions": ("09", "R6", None, "tx_per_s", False),
    "SQLite : latence p99": ("09", "R6", None, "tx_p99", True),
    "Bureau : compilation": ("09", "R7", None, "kbuild_s", True),
    "Bureau : encodage": ("09", "R7", None, "encode_s", True),
    "Bureau : sonde p99": ("09", "R7", None, "probe_p99", True),
    "Bureau : interactif p99": ("09", "R7", None, "inter_p99", True),
    "Client/serveur R8 : requêtes/s": ("09", "R8", None, "rpc_rps", False),
    "Client/serveur R8 : latence p99": ("09", "R8", None, "rpc_p99", True),
    "Client/serveur R8 : latence p99.9": ("09", "R8", None, "rpc_p999", True),
    "Chaîne rpc R9 : requêtes/s": ("09", "R9", None, "rpc_rps", False),
    "Chaîne rpc R9 : latence p99": ("09", "R9", None, "rpc_p99", True),
    "Chaîne rpc R9 : latence p99.9": ("09", "R9", None, "rpc_p999", True),
}


# French page label -> English page label (same row, same data)
EN_LABELS = {
    "Sonde p50, 24 hogs": "Probe p50, 24 hogs",
    "Sonde p99, 24 hogs": "Probe p99, 24 hogs",
    "Sonde p99.9, 24 hogs": "Probe p99.9, 24 hogs",
    "Sonde max, 24 hogs": "Probe max, 24 hogs",
    "Sonde p50, 48 hogs": "Probe p50, 48 hogs",
    "Sonde p99, 48 hogs": "Probe p99, 48 hogs",
    "Sonde p99.9, 48 hogs": "Probe p99.9, 48 hogs",
    "Sonde max, 48 hogs": "Probe max, 48 hogs",
    "Réveils ratés, 48 hogs (sur ~6 660)": "Missed wakeups, 48 hogs (out of ~6,660)",
    "Débit des hogs, 48": "Hog throughput, 48",
    "Équité (Jain, 1 = parfaite), 48 hogs": "Fairness (Jain, 1 = perfect), 48 hogs",
    "Interactif + 24 hogs : p50": "Interactive + 24 hogs: p50",
    "Interactif + 24 hogs : p99": "Interactive + 24 hogs: p99",
    "Rafales + 24 hogs : p50": "Bursts + 24 hogs: p50",
    "Rafales + 24 hogs : p99": "Bursts + 24 hogs: p99",
    "Travail des rafales (S3)": "Burst work done (S3)",
    "Cache chaud + 24 hogs : p50": "Warm cache + 24 hogs: p50",
    "Cache chaud + 24 hogs : p99": "Warm cache + 24 hogs: p99",
    "Parcours cache 2 Mio (S6, plus bas = plus chaud)": "2 MiB cache walk (S6, lower = warmer)",
    "Lectures disque + 24 hogs (S5)": "Disk reads + 24 hogs (S5)",
    "Latence E/S p99 (S5)": "I/O latency p99 (S5)",
    "Débit des hogs pendant S5": "Hog throughput during S5",
    "Compilation kernel : durée": "Kernel compile: duration",
    "Compilation : sonde p99.9": "Compile: probe p99.9",
    "Compilation : interactif p99": "Compile: interactive p99",
    "Encodage x264 : durée": "x264 encode: duration",
    "Encodage : sonde p99": "Encode: probe p99",
    "Compression xz : durée": "xz compression: duration",
    "Rendu Blender : durée": "Blender render: duration",
    "Blender : sonde p99.9": "Blender: probe p99.9",
    "hackbench : durée": "hackbench: duration",
    "hackbench : sonde p99": "hackbench: probe p99",
    "hackbench : sonde p99.9": "hackbench: probe p99.9",
    "SQLite + 24 hogs : transactions": "SQLite + 24 hogs: transactions",
    "SQLite : latence p99": "SQLite: latency p99",
    "Bureau : compilation": "Desktop: compile",
    "Bureau : encodage": "Desktop: encode",
    "Bureau : sonde p99": "Desktop: probe p99",
    "Bureau : interactif p99": "Desktop: interactive p99",
    "Client/serveur R8 : requêtes/s": "Client/server R8: requests/s",
    "Client/serveur R8 : latence p99": "Client/server R8: latency p99",
    "Client/serveur R8 : latence p99.9": "Client/server R8: latency p99.9",
    "Chaîne rpc R9 : requêtes/s": "rpc chain R9: requests/s",
    "Chaîne rpc R9 : latence p99": "rpc chain R9: latency p99",
    "Chaîne rpc R9 : latence p99.9": "rpc chain R9: latency p99.9",
}


def p06_values(d):
    _, rows = P06.collect(str(d))
    out = {}
    for r in rows:
        m = dict(r["m"])
        if r["scenario"] == "S1":
            js = P06.load_json(r["base"] + ".probe.json")
            if js:
                m["probe_max_us"] = js["latency"]["max_ns"] / 1e3
        for k, v in m.items():
            if v is not None:
                out.setdefault((r["sched"], r["scenario"], r.get("load") if r["scenario"] == "S1" else None, k), []).append(v)
    return out


def p09_values(d):
    out = {}
    for line in (Path(d) / "runs.jsonl").read_text().splitlines():
        import json
        r = json.loads(line)
        m = dict(r.get("apps") or {})
        for f in (P09.probe, P09.synth, P09.sqlite, P09.rpc):
            try:
                m.update(f(r["base"]) or {})
            except Exception:
                pass
        for k, v in m.items():
            if isinstance(v, (int, float)) and k != "rc":
                out.setdefault((r["sched"], r["scenario"], None, k), []).append(v)
    return out


def fr(v, integer=False, comma=True):
    """Page number format: thin-space thousands; decimal comma (French page) or point (English)."""
    dec = (lambda s: s.replace(".", ",")) if comma else (lambda s: s)
    if integer:
        return f"{round(v):,}".replace(",", " ")
    if v >= 1000:
        return f"{v:,.0f}".replace(",", " ")
    if v >= 100:
        return f"{v:.0f}"
    if v >= 10:
        return dec(f"{v:.1f}")
    if v >= 1:
        return dec(f"{v:.2f}")
    return dec(f"{v:.3f}")


def verdict(ref, cand, lower):
    mr, mc = statistics.median(ref), statistics.median(cand)
    sp = lambda v: (max(v) - min(v)) / statistics.median(v) if statistics.median(v) else 0
    band = max(0.10, sp(ref), sp(cand))
    if mr == 0 or abs(mc - mr) / abs(mr) < band:
        return '<td>≈</td>'
    aegis_better = (mc < mr) == lower
    return '<td class="w">Aegis</td>' if aegis_better else '<td class="l">EEVDF</td>'


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("page")
    ap.add_argument("--p06")
    ap.add_argument("--p09")
    ap.add_argument("--cand", default="aegis")
    ap.add_argument("--ref", default="eevdf")
    a = ap.parse_args()
    vals = {}
    if a.p06:
        vals["06"] = p06_values(a.p06)
    if a.p09:
        vals["09"] = p09_values(a.p09)
    html = Path(a.page).read_text()
    done, skipped = [], []
    for fr_label, (camp, sc, load, key, lower) in ROWS.items():
        v = vals.get(camp)
        if v is None:
            continue
        ref, cand = v.get((a.ref, sc, load, key)), v.get((a.cand, sc, load, key))
        for label, comma in ((fr_label, True), (EN_LABELS.get(fr_label), False)):
            if label is None:
                continue
            pat = re.compile(r'<tr><td>' + re.escape(label) + r'</td><td class="n">([^<]*)</td><td class="n">([^<]*)</td>(<td[^>]*>[^<]*</td>)</tr>')
            m = pat.search(html)
            if not m:
                continue
            if not ref or not cand:
                skipped.append(label)
                continue
            unit = re.sub(r"^[\d\s ,.]+", "", m.group(1)).strip()
            u = f" {unit}" if unit else ""
            integer = key == "probe_missed"
            new = (f'<tr><td>{label}</td><td class="n">{fr(statistics.median(ref), integer, comma)}{u}</td>'
                   f'<td class="n">{fr(statistics.median(cand), integer, comma)}{u}</td>{verdict(ref, cand, lower)}</tr>')
            html = html[:m.start()] + new + html[m.end():]
            done.append(label)
    Path(a.page).write_text(html)
    print(f"updated {len(done)} rows", file=sys.stderr)
    for s in skipped:
        print(f"no data: {s}", file=sys.stderr)


if __name__ == "__main__":
    main()
