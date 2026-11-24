#!/usr/bin/env python3
"""Level-1 screening report (benchmarks/scripts/quick.sh) -> report.md + summary.json.

Usage: quick-report.py RESULTS_DIR
Paired verdict per metric: d_r = (B - A) / A in each round r (A and B ran back to back).
  **better** / worse : every d_r has the same sign and |median d| > 10 %
  ≈                  : every |d_r| <= 10 %
  to confirm         : anything else (send to level 2)
Counts (xruns) use an absolute floor of 5. The EEVDF column comes from
benchmarks/reference/eevdf-quick.json when it matches kernel and governor and is < 24 h old.
"""
import json
import statistics
import sys
import time
from pathlib import Path


def load(p):
    try:
        return json.loads(Path(p).read_text())
    except (OSError, ValueError):
        return None


def metrics(sc, base, apps):
    m = {k: v for k, v in apps.items() if k != "rc" and isinstance(v, (int, float))}
    pr = load(f"{base}.probe.json")
    if pr and "latency" in pr:
        L = pr["latency"]
        m.update(probe_p50=L["p50_ns"] / 1e3, probe_p99=L["p99_ns"] / 1e3, probe_p999=L["p999_ns"] / 1e3)
    if sc in ("Q1", "Q2"):
        try:
            for line in Path(f"{base}.stress.yaml").read_text().splitlines():
                if "bogo-ops-per-second-real-time" in line:
                    m["hogs_bogo_s"] = m.get("hogs_bogo_s", 0) + float(line.split(":")[1])
        except (OSError, ValueError):
            pass
    sy = load(f"{base}.synth.json")
    if sy:
        w = [t for t in sy.get("threads", []) if t.get("wake_latency")]
        if w:
            m["inter_p99"] = statistics.median(t["wake_latency"]["p99_ns"] / 1e3 for t in w)
    rp = load(f"{base}.rpc.json")
    if rp and "latency" in rp:
        m.update(rpc_rps=rp["totals"]["requests_per_s"], rpc_p99=rp["latency"]["p99_ns"] / 1e3,
                 rpc_p999=rp["latency"]["p999_ns"] / 1e3)
    if sc == "Q8":
        try:
            v = [int(x) for x in Path(f"{base}.turns").read_text().split()]
        except (OSError, ValueError):
            v = []
        if len(v) > 1000:
            d = [(b - a) / 1e6 for a, b in zip(v, v[1:])]
            m.update(replay_s=(v[-1] - v[0]) / 1e9, replay_hitch=sum(1 for x in d if x > 50))
    sv = load(f"{base}.svc.json")
    if sv and "totals" in sv:
        lat = sv.get("latency") or {}
        m["svc_rps"] = sv["totals"]["requests_per_s"]
        for k in ("p99", "p999"):
            if lat.get(k + "_ns") is not None:
                m["svc_" + k] = lat[k + "_ns"] / 1e3
    if sc == "Q9":
        try:
            for line in Path(f"{base}.stress.yaml").read_text().splitlines():
                if "bogo-ops-per-second-real-time" in line:
                    m["hogs_bogo_s"] = m.get("hogs_bogo_s", 0) + float(line.split(":")[1])
        except (OSError, ValueError):
            pass
    md = load(f"{base}.media.json")
    if md:
        a, r = md["roles"].get("audio") or {}, md["roles"].get("render") or {}
        m.update(audio_miss=a.get("misses", 0), frame_p99=((r.get("frame_interval") or {}).get("p99_ns", 0)) / 1e3)
    return m


# (scenario, key, label, unit, lower_is_better)
ROWS = [
    ("Q1", "probe_p50", "Q1 2N hogs: probe p50", "µs", True),
    ("Q1", "probe_p99", "Q1 2N hogs: probe p99", "µs", True),
    ("Q1", "probe_p999", "Q1 2N hogs: probe p99.9", "µs", True),
    ("Q1", "hogs_bogo_s", "Q1 hog throughput", "bogo/s", False),
    ("Q2", "inter_p99", "Q2 N hogs: interactive p99", "µs", True),
    ("Q3", "kbuild_s", "Q3 kernel/ build: duration", "s", True),
    ("Q3", "probe_p999", "Q3 build: probe p99.9", "µs", True),
    ("Q4", "messaging_s", "Q4 hackbench: duration", "s", True),
    ("Q4", "probe_p99", "Q4 hackbench: probe p99", "µs", True),
    ("Q5", "rpc_rps", "Q5 rpc 24/4: requests/s", "/s", False),
    ("Q5", "rpc_p999", "Q5 rpc: latency p99.9", "µs", True),
    ("Q6", "rpc_rps", "Q6 rpc chain: requests/s", "/s", False),
    ("Q6", "rpc_p99", "Q6 rpc chain: latency p99", "µs", True),
    ("Q7", "audio_miss", "Q7 media + hogs: audio xruns", "", True),
    ("Q7", "frame_p99", "Q7 media: frame interval p99", "µs", True),
    ("Q8", "replay_s", "Q8 0 A.D. replay 2000 turns + 2N hogs", "s", True),
    ("Q8", "replay_hitch", "Q8 replay: turns > 50 ms", "", True),
    ("Q9", "svc_p99", "Q9 service chain 80% + N hogs: p99", "µs", True),
    ("Q9", "svc_p999", "Q9 service chain: p99.9", "µs", True),
    ("Q9", "svc_rps", "Q9 service chain: requests/s", "/s", False),
    ("Q10", "svc_p99", "Q10 API tenant vs batch w400: p99", "µs", True),
    ("Q10", "batch_cpu_pct", "Q10 batch tenant CPU", "%", False),
]


def fmt(v):
    if v is None:
        return "–"
    if abs(v) >= 1000:
        return f"{v:,.0f}".replace(",", " ")
    if abs(v) >= 100:
        return f"{v:.0f}"
    return f"{v:.3g}"


def paired(a_by_rep, b_by_rep, lower, key):
    reps = sorted(set(a_by_rep) & set(b_by_rep))
    if not reps:
        return "n/a"
    if key.endswith("_miss") or key.endswith("_hitch"):
        ma = statistics.median(a_by_rep[r] for r in reps)
        mb = statistics.median(b_by_rep[r] for r in reps)
        if abs(mb - ma) <= max(5, 0.1 * max(ma, mb)):
            return f"{ma:.0f} → {mb:.0f} ≈"
        return f"{ma:.0f} → {mb:.0f} " + ("**better**" if (mb < ma) == lower else "worse")
    ds = [(b_by_rep[r] - a_by_rep[r]) / a_by_rep[r] for r in reps if a_by_rep[r]]
    if not ds:
        return "n/a"
    md = statistics.median(ds)
    if all(abs(d) <= 0.10 for d in ds):
        tag = "≈"
    elif (all(d > 0 for d in ds) or all(d < 0 for d in ds)) and abs(md) > 0.10:
        tag = "**better**" if (md < 0) == lower else "worse"
    else:
        tag = "to confirm"
    return f"{md:+.0%} {tag} ({', '.join(f'{d:+.0%}' for d in ds)})"


def main():
    out = Path(sys.argv[1])
    camp = load(out / "campaign.json") or {}
    data = {}  # (cfg, sc, key) -> {rep: value}
    for line in (out / "runs.jsonl").read_text().splitlines():
        r = json.loads(line)
        for k, v in metrics(r["scenario"], r["base"], r.get("apps", {})).items():
            data.setdefault((r["cfg"], r["scenario"], k), {})[r["rep"]] = float(v)
    summary = {"kernel": camp.get("kernel"), "governor": camp.get("governor"), "time": time.time(),
               "commit": camp.get("commit"), "medians": {}}
    for (cfg, sc, k), v in data.items():
        summary["medians"].setdefault(cfg, {})[f"{sc}.{k}"] = statistics.median(v.values())
    (out / "summary.json").write_text(json.dumps(summary, indent=1) + "\n")

    ref = load(Path(__file__).resolve().parents[1] / "reference" / "eevdf-quick.json")
    ref_ok = bool(ref and ref.get("kernel") == camp.get("kernel") and ref.get("governor") == camp.get("governor")
                  and time.time() - ref.get("time", 0) < 86400)
    refm = (ref or {}).get("medians", {}).get("eevdf", {}) if ref_ok else {}
    scen = set(camp.get("scenarios", []))
    L = [f"# Quick screening (level 1): `{out.name}`", "",
         f"Commit `{(camp.get('commit') or '?')[:7]}` ({camp.get('dirty_files')} modified files), "
         f"{camp.get('reps')} paired rounds (A,B then B,A). A = default `{camp.get('base') or '(no option)'}`, "
         f"candidates = A + flags. 8 s probe: p99.9 indicative only (~8 samples).",
         "", f"EEVDF reference: {'cached ' + time.strftime('%Y-%m-%d %H:%M', time.localtime(ref['time'])) if ref_ok else 'missing or stale (quick.sh --ref-eevdf)'}", ""]
    ej = out / "ejections.txt"
    L += [f"**Ejections**: {ej.read_text().strip() if ej.exists() else 'none'}", ""]
    if camp.get("ref_eevdf"):
        L += ["| metric | EEVDF |", "|---|---|"]
        for sc, k, lab, unit, _ in ROWS:
            if sc in scen:
                L.append(f"| {lab} ({unit}) | {fmt(summary['medians'].get('eevdf', {}).get(f'{sc}.{k}'))} |")
    else:
        cfgs = camp.get("cfgs") or ["A", "B"]
        cands = [c for c in cfgs if c != "A"]
        flags = dict(zip(cands, camp.get("cands") or [camp.get("cand")]))
        if len(cands) > 1:
            L += ["Candidates: " + "; ".join(f"{c} = `{flags.get(c, '?')}`" for c in cands), ""]
        hdr = "| metric | EEVDF (ref.) | A (default) | " + " | ".join(f"{c} (median, verdict vs A)" for c in cands) + " |"
        L += [hdr, "|---" * (3 + len(cands)) + "|"]
        med = lambda d: statistics.median(d.values()) if d else None  # noqa: E731
        for sc, k, lab, unit, lower in ROWS:
            if sc not in scen:
                continue
            a = data.get(("A", sc, k), {})
            cells = [f"{fmt(med(data.get((c, sc, k), {})))}: {paired(a, data.get((c, sc, k), {}), lower, k)}" for c in cands]
            L.append(f"| {lab}{' (' + unit + ')' if unit else ''} | {fmt(refm.get(f'{sc}.{k}'))} | {fmt(med(a))} | "
                     + " | ".join(cells) + " |")
    (out / "report.md").write_text("\n".join(L) + "\n")
    print("\n".join(L))


if __name__ == "__main__":
    main()
