#!/usr/bin/env python3
"""Summarize an Aegis VM matrix run (vm/results/<UTC>/) into Markdown tables + summary.json.

    python3 vm/summarize.py vm/results/<UTC> > vm/results/<UTC>/summary.md

Reads collect/<target>/out/{facts.env,status.tsv,check.json,raw/*} written by vm/guest-run.sh
and the distroproof matrix-*.json reports (for targets that produced no guest output).
Nothing is computed beyond medians/maxima of what the probes measured; missing data is "-".
"""
import glob
import json
import os
import re
import statistics
import sys

CONFIGS = ["eevdf", "p04-partial", "aegis-partial", "p04-switchall", "aegis-switchall"]


def read_env(path):
    d = {}
    try:
        for line in open(path, encoding="utf-8", errors="replace"):
            if "=" in line:
                k, v = line.rstrip("\n").split("=", 1)
                d[k] = v
    except OSError:
        pass
    return d


def jload(path):
    try:
        with open(path, encoding="utf-8") as f:
            return json.load(f)
    except (OSError, ValueError):
        return None


def probe(path):
    p = jload(path)
    if not p or "latency" not in p:
        return None
    lat = p["latency"]
    return {"p50_us": lat["p50_ns"] / 1e3, "p99_us": lat["p99_ns"] / 1e3,
            "max_us": lat["max_ns"] / 1e3, "missed": p.get("missed_periods"),
            "count": lat["count"], "policy": p.get("policy")}


def synth(path):
    s = jload(path)
    if not s:
        return None
    w = [t for t in s.get("threads", []) if t.get("role") == "worker" and t.get("wake_latency")]
    if not w:
        return None
    return {"p50_us": statistics.median(t["wake_latency"]["p50_ns"] for t in w) / 1e3,
            "p99_us": statistics.median(t["wake_latency"]["p99_ns"] for t in w) / 1e3,
            "p99_worst_us": max(t["wake_latency"]["p99_ns"] for t in w) / 1e3,
            "work_per_s": s["totals"]["work_units_per_s"], "policy": s.get("policy")}


def hog(base):
    """Aggregate hog throughput: stress-ng bogo-ops/s (real time) or synth-load work units/s."""
    y = base + ".stress.yaml"
    if os.path.exists(y):
        m = re.findall(r"bogo-ops-per-second-real-time:\s*([\d.]+)", open(y).read())
        return {"tool": "stress-ng", "rate": sum(map(float, m))} if m else None
    s = jload(base + ".hog.json")
    if s:
        return {"tool": "synth", "rate": s["totals"]["work_units_per_s"]}
    return None


def loader_error(path):
    """First 'error' line of a loader log, plus libbpf/verifier lines that explain it."""
    try:
        lines = open(path, encoding="utf-8", errors="replace").read().splitlines()
    except OSError:
        return None
    err = [l for l in lines if "error" in l.lower() and not l.startswith("aegis: prepared")]
    bpf = [l for l in lines if l.startswith("libbpf[")]
    if not err and not bpf:
        # e.g. "kernel has no /sys/kernel/sched_ext ..." written by guest-run.sh
        rest = [l for l in lines if l.strip()]
        return rest[-1].strip()[:600] if rest else None
    pick = err[-1:] + [l for l in bpf if "fail" in l.lower() or "error" in l.lower() or "invalid" in l.lower()][:3]
    return " | ".join(x.strip() for x in pick)[:600] if pick else None


def exit_info(path):
    try:
        for l in open(path, encoding="utf-8", errors="replace"):
            if l.startswith("aegis: exit kind="):
                return l.strip()[len("aegis: "):][:300]
            if l.startswith("aegis: stopped"):
                stopped = l.strip()
    except OSError:
        pass
    return None


def target_data(tdir):
    out = os.path.join(tdir, "out")
    facts = read_env(os.path.join(out, "facts.env"))
    status = {}
    try:
        for line in open(os.path.join(out, "status.tsv")):
            f = line.rstrip("\n").split("\t")
            if len(f) >= 7:
                status[f[0]] = {"sched": f[1], "mode": f[2], "load": f[3], "alive_after": f[4],
                                "stop": f[5], "state_after": f[6]}
    except OSError:
        pass
    raw = os.path.join(out, "raw")
    n = int(facts.get("nproc", "0") or 0)
    runs = {}
    for c in CONFIGS:
        r = {"status": status.get(c)}
        log = os.path.join(raw, c + ".loader.log")
        if os.path.exists(log):
            r["loader_error"] = loader_error(log)
            r["exit"] = exit_info(log)
        for load, lbl in ((0, "0"), (n, "N"), (2 * n, "2N")):
            b = os.path.join(raw, f"{c}-S1-load{load}")
            r[f"S1_{lbl}"] = probe(b + ".probe.json")
            if load:
                r[f"S1_{lbl}_hog"] = hog(b)
        b = os.path.join(raw, f"{c}-S2")
        r["S2"] = synth(b + ".synth.json")
        r["S2_hog"] = hog(b)
        runs[c] = r
    check = jload(os.path.join(out, "check.json"))
    return {"facts": facts, "runs": runs, "check": check}


def fmt(v, nd=0):
    if v is None:
        return "-"
    if isinstance(v, float):
        return f"{v:,.{nd}f}".replace(",", " ")
    return str(v)


def main():
    d = sys.argv[1]
    camp = read_env(os.path.join(d, "campaign.env"))
    dp = {}
    for m in sorted(glob.glob(os.path.join(d, "matrix-*.json"))):
        j = jload(m) or {}
        for t in j.get("targets", j.get("results", [])) if isinstance(j, dict) else []:
            name = t.get("name") or t.get("target")
            if name:
                dp[name] = t
    targets = sorted({os.path.basename(p) for p in glob.glob(os.path.join(d, "collect", "*"))} | set(dp))

    def order(t):
        m = re.match(r"(.*)-c(\d+)$", t)
        return (m.group(1), int(m.group(2))) if m else (t, 0)
    targets.sort(key=order)
    data = {t: target_data(os.path.join(d, "collect", t)) for t in targets}
    for t in targets:
        data[t]["distroproof"] = {k: dp.get(t, {}).get(k) for k in ("outcome", "error", "duration_ms", "boot_ms", "image_file")}

    P = print
    P(f"# Aegis VM matrix — {os.path.basename(d.rstrip('/'))}\n")
    P(f"commit `{camp.get('commit', '?')}` (modified files: {camp.get('dirty_files', '?')}), "
      f"host {camp.get('host_cpu', '?')} / {camp.get('host_kernel', '?')}, {camp.get('qemu', '?')}, "
      f"duration per measurement {camp.get('duration_s', '?')} s.\n")
    P("## Targets\n")
    P("| target | kernel | vCPU | sched_ext | CONFIG_SCHED_CLASS_EXT | BTF | hogs | P04 partial | Aegis default partial | P04 switch-all | Aegis default switch-all | final state |")
    P("|---|---|---|---|---|---|---|---|---|---|---|---|")
    errors = []
    for t in targets:
        f = data[t]["facts"]
        cells = []
        for c in ["p04-partial", "aegis-partial", "p04-switchall", "aegis-switchall"]:
            r = data[t]["runs"][c]
            s = r.get("status")
            if not s:
                cells.append("-")
                continue
            if s["load"] == "ok":
                cell = "yes" if s["alive_after"] == "yes" else "yes, ejected"
            elif s["load"] == "fail":
                cell = "**no**"
            else:
                cell = s["load"]
            cells.append(cell)
            if s["load"] != "ok" or s["alive_after"] != "yes":
                errors.append((t, c, r.get("loader_error") or "", r.get("exit") or ""))
        if not f:
            errors.append((t, "distroproof", json.dumps(data[t]["distroproof"])[:400], ""))
        P(f"| {t} | {f.get('kernel', '-')} | {f.get('nproc', '-')} | {f.get('sched_ext_sysfs', '-')} | "
          f"{f.get('config_sched_class_ext', '-')} | {f.get('btf_vmlinux', '-')} | {f.get('hog_tool', '-')} | "
          + " | ".join(cells) + f" | {f.get('sched_ext_state_end', '-')} |")
    if errors:
        P("\n### Failures and ejections (exact messages)\n")
        for t, c, e, x in errors:
            P(f"- **{t} / {c}**: `{e or '-'}`" + (f" — `{x}`" if x else ""))

    P("\n## wakeup-probe latency (S1, period 1 ms, jitter 1 ms) — p99 in µs\n")
    P("0, N, 2N = number of CPU hogs (N = vCPUs). `-`: no measurement (scheduler not loaded).\n")
    P("| target | " + " | ".join(f"{c} 0 / N / 2N" for c in CONFIGS) + " |")
    P("|---|" + "---|" * len(CONFIGS))
    for t in targets:
        row = []
        for c in CONFIGS:
            r = data[t]["runs"][c]
            row.append(" / ".join(fmt((r.get(f"S1_{l}") or {}).get("p99_us")) for l in ("0", "N", "2N")))
        P(f"| {t} | " + " | ".join(row) + " |")

    P("\n## wakeup-probe latency (S1) — p50 in µs\n")
    P("| target | " + " | ".join(f"{c} 0 / N / 2N" for c in CONFIGS) + " |")
    P("|---|" + "---|" * len(CONFIGS))
    for t in targets:
        row = []
        for c in CONFIGS:
            r = data[t]["runs"][c]
            row.append(" / ".join(fmt((r.get(f"S1_{l}") or {}).get("p50_us")) for l in ("0", "N", "2N")))
        P(f"| {t} | " + " | ".join(row) + " |")

    P("\n## S2: 8 interactive threads + N hogs — wakeup latency p50 / p99 (µs, median of threads)\n")
    P("| target | " + " | ".join(CONFIGS) + " |")
    P("|---|" + "---|" * len(CONFIGS))
    for t in targets:
        row = []
        for c in CONFIGS:
            s = data[t]["runs"][c].get("S2")
            row.append(f"{fmt(s['p50_us'])} / {fmt(s['p99_us'])}" if s else "-")
        P(f"| {t} | " + " | ".join(row) + " |")

    P("\n## Hog throughput (S1 with 2N hogs; S2 with N hogs)\n")
    P("Unit: bogo-ops/s (stress-ng) or work units/s (synth-load cpu-burn), depending on the \"hogs\" column "
      "of the targets table: comparable between schedulers of the same target, not between targets.\n")
    P("| target | " + " | ".join(f"{c} 2N / S2" for c in CONFIGS) + " |")
    P("|---|" + "---|" * len(CONFIGS))
    for t in targets:
        row = []
        for c in CONFIGS:
            r = data[t]["runs"][c]
            a = (r.get("S1_2N_hog") or {}).get("rate")
            b = (r.get("S2_hog") or {}).get("rate")
            row.append(f"{fmt(a)} / {fmt(b)}")
        P(f"| {t} | " + " | ".join(row) + " |")

    with open(os.path.join(d, "summary.json"), "w") as f:
        json.dump({"campaign": camp, "targets": data}, f, indent=1, sort_keys=True)


if __name__ == "__main__":
    main()
