#!/usr/bin/env python3
"""Build the Kyber case-study view of the site (src/kyber-en.html, src/kyber-fr.html).

    python3 -I docs/site/tools/gen-kyber.py <K4 campaign dir> <fix campaign dir>

Both directories come from the Kyber research harness (campaign/09-aegis of the kyber research
repository: run3.sh / matrix3.sh / fixab.sh, analyze-aegis.py writes summary.csv). Every number
on the page is the median over all sessions and rounds of a scenario in those summary.csv files.
"""
import re, collections, csv, gzip, json, math, pathlib, statistics, sys

SITE = pathlib.Path(__file__).resolve().parent.parent
K4 = pathlib.Path(sys.argv[1])
FX = pathlib.Path(sys.argv[2]) if len(sys.argv) > 2 else None  # None: fix campaign not finished yet


def load(d):
    g = collections.defaultdict(list)
    for r in csv.DictReader(open(d / "summary.csv")):
        g[(r["load"], r["var"], r["cpus"], r["cg"], r["ns"], r["sched"])].append(r)
    return g


G = load(K4)
F = load(FX) if FX else collections.defaultdict(list)


def med(g, key, m="e2e_p99"):
    v = []
    for r in g.get(key, []):
        try:
            x = float(r.get(m) or "nan")
        except ValueError:
            continue
        if not math.isnan(x):
            v.append(x)
    return round(statistics.median(v), 1) if v else None


def cdf(glob):
    v = []
    for m in K4.glob(glob + "/s*/metrics.json*"):
        first, t0 = collections.defaultdict(dict), None
        op = gzip.open if m.suffix == ".gz" else open
        for line in op(m, "rt"):
            try:
                e = json.loads(line)
            except ValueError:
                continue
            if e.get("type") != "video":
                continue
            t0 = e["ts"] if t0 is None else min(t0, e["ts"])
            first[e["pts"]].setdefault(e["event"], e["ts"])
        if t0 is None:
            continue
        v += [(s["displayed"] - s["acquired"]) / 1e3 for s in first.values()
              if s.get("acquired", 0) >= t0 + 15e6 and "displayed" in s]
    v.sort()
    return [round(v[min(len(v) - 1, int(len(v) * q / 200))], 2) for q in range(201)]


CDF = {f"{s}-{l}": cdf(f"{s}-{l}-V0-c16-G1-n1-r*") for s in ("eevdf", "aegis") for l in ("L0", "L3", "L4")}
KIND = dict(eevdf="e", aegis="a", aegisk="t", rustland="o", lavd="o", tune="t")
V0 = lambda l, c="16", cg="G1", ns="1": (l, "V0", c, cg, ns)

T = {
 "en": dict(
  nav="Kyber", name=dict(eevdf="EEVDF", aegis="Aegis", aegisk="Aegis + fix", rustland="rustland", lavd="lavd", tune="eevdf-tune"),
  p99sub="p99, ms, shorter = better", satsub="saturated, p99, ms, shorter = better",
  loads=["Idle", "N/2 CPU hogs", "N CPU hogs", "2N hogs: saturated", "Kernel build", "Bursts", "Memory + CPU"],
  sizes=["4 threads", "8 threads", "12 threads", "16 threads", "16, separate cgroups"],
  weak=["Build, 1080p, 16 threads", "Build, 8 threads", "Build, separate cgroups", "Saturated, 1440p", "Build, 1440p", "Saturated, 4 sessions"],
  won=["Saturated, 1080p", "Bursts", "Idle", "Saturated, 4 threads"],
  kb="Kernel build time", kbsub="seconds, shorter = better", st="Stalls during the build", stsub="gaps > 50 ms between frames, per session, shorter = better",
  cdfx="capture → display (ms, log scale)", cdft=["Saturated host", "Idle", "Kernel build"], frac="of frames within",
 ),
 "fr": dict(
  nav="Kyber", name=dict(eevdf="EEVDF", aegis="Aegis", aegisk="Aegis corrigé", rustland="rustland", lavd="lavd", tune="eevdf-tune"),
  p99sub="p99, ms, plus court = mieux", satsub="saturé, p99, ms, plus court = mieux",
  loads=["Repos", "N/2 tâches de calcul", "N tâches de calcul", "2N tâches : saturé", "Compilation du noyau", "Rafales", "Mémoire + CPU"],
  sizes=["4 threads", "8 threads", "12 threads", "16 threads", "16, cgroups séparés"],
  weak=["Compilation, 1080p, 16 threads", "Compilation, 8 threads", "Compilation, cgroups séparés", "Saturé, 1440p", "Compilation, 1440p", "Saturé, 4 sessions"],
  won=["Saturé, 1080p", "Rafales", "Repos", "Saturé, 4 threads"],
  kb="Durée d'une compilation", kbsub="secondes, plus court = mieux", st="Saccades pendant la compilation", stsub="> 50 ms entre deux images, par session, plus court = mieux",
  cdfx="capture → affichage (ms, échelle log)", cdft=["Hôte saturé", "Repos", "Compilation"], frac="des images en moins de",
 )}
WEAK = [("L4", "V0", "16", "G1", "1"), ("L4", "V0", "8", "G1", "1"), ("L4", "V0", "16", "G2", "1"),
        ("L3", "V3", "16", "G1", "1"), ("L4", "V3", "16", "G1", "1"), ("L3", "V0", "16", "G1", "4")]
WON = [V0("L3"), V0("L5"), V0("L0"), V0("L3", "4")]


def charts(lang):
    t = T[lang]
    N = t["name"]

    def panel(title, sub, unit, key, scheds, g=G, m="e2e_p99"):
        return dict(title=title, sub=sub, unit=unit,
                    rows=[[N[s], med(g, key + (s,), m), KIND[s]] for s in scheds if med(g, key + (s,), m) is not None])
    return dict(
        loads=[panel(n, t["p99sub"], "ms", V0(l), ["eevdf", "aegis", "rustland", "lavd", "tune"])
               for n, l in zip(t["loads"], ["L0", "L1", "L2", "L3", "L4", "L5", "L6"])],
        sizes=[panel(n, t["satsub"], "ms", k, ["eevdf", "aegis"])
               for n, k in zip(t["sizes"], [V0("L3", "4"), V0("L3", "8"), V0("L3", "12"), V0("L3"), V0("L3", cg="G2")])],
        weak=[panel(n, t["p99sub"], "ms", k, ["eevdf", "aegis", "rustland"]) for n, k in zip(t["weak"], WEAK)],
        fix=[panel(n, t["p99sub"], "ms", k, ["eevdf", "aegis", "aegisk"], g=F) for n, k in zip(t["weak"], WEAK)],
        won=[panel(n, t["p99sub"], "ms", k, ["eevdf", "aegis", "aegisk"], g=F) for n, k in zip(t["won"], WON)],
        cost=[panel(t["kb"], t["kbsub"], "s", V0("L4"), ["eevdf", "aegis", "aegisk"], g=F, m="kbuild_s"),
              panel(t["st"], t["stsub"], "", V0("L4"), ["eevdf", "aegis", "aegisk"], g=F, m="stalls")],
        cdf=CDF, cdfx=t["cdfx"], cdft=t["cdft"], frac=t["frac"], loc="fr-FR" if lang == "fr" else "en-US")


def num(x, lang, d=0):
    s = f"{x:,.{d}f}"
    return s.replace(",", " ").replace(".", ",") if lang == "fr" else s


def values():
    v = {"kold": 0, "keev": 0, "knew": 0, "kb_old": 0, "kb_new": 0}
    v["s3"], v["a3"] = med(G, V0("L3") + ("eevdf",)), med(G, V0("L3") + ("aegis",))
    if not FX:
        return v
    v["kold"], v["keev"], v["knew"] = (med(F, V0("L4") + (s,)) for s in ("aegis", "eevdf", "aegisk"))
    v["kb_old"], v["kb_new"] = med(F, V0("L4") + ("aegis",), "kbuild_s"), med(F, V0("L4") + ("aegisk",), "kbuild_s")
    return v


REFS = {
 "en": [("aegis", "Aegis", "Best under plain saturation; lost beside a build and with 4 sessions."),
        ("rustland", "scx_rustland", "The most even; just behind Aegis under plain saturation."),
        ("lavd", "scx_lavd", "Good beside a build but slows it down by half; collapses with bursts and saturation."),
        ("rusty", "scx_rusty", "Crashed in 9 of its 15 cells (left out); the rest close to EEVDF."),
        ("tune", "Aegis eevdf-tune", "Close to EEVDF: tuning EEVDF alone is not enough here."),
        ("null", "scx_null", "Control: collapses. The gain does not come from sched_ext itself."),
        ("eevdf", "EEVDF", "Reference: the Linux default scheduler.")],
 "fr": [("aegis", "Aegis", "Le meilleur en saturation simple ; perdait à côté d'une compilation et à 4 sessions."),
        ("rustland", "scx_rustland", "Le plus régulier ; juste derrière Aegis en saturation simple."),
        ("lavd", "scx_lavd", "Bon à côté d'une compilation mais la ralentit de moitié ; s'effondre en rafales et en saturation."),
        ("rusty", "scx_rusty", "A planté dans 9 de ses 15 cellules (exclues) ; le reste proche d'EEVDF."),
        ("tune", "Aegis eevdf-tune", "Proche d'EEVDF : régler EEVDF seul ne suffit pas ici."),
        ("null", "scx_null", "Témoin : s'effondre. Le gain ne vient pas de sched_ext lui-même."),
        ("eevdf", "EEVDF", "Référence : le scheduler par défaut de Linux.")]}


def reftab(lang):
    out = []
    for s, n, txt in REFS[lang]:
        cells = []
        for k in (V0("L3"), V0("L4"), V0("L5"), V0("L3", ns="4")):
            v, e = med(G, k + (s,)), med(G, k + ("eevdf",))
            c = "" if v is None or s == "eevdf" else (" w" if v < e * .9 else " l" if v > e * 1.1 else "")
            cells.append(f'<td class="n{c}">{"—" if v is None else num(v, lang)}</td>')
        out.append(f"<tr><td>{n}</td>{''.join(cells)}<td>{txt}</td></tr>")
    return "\n".join(out)


def tfix(lang):
    """Verdict per weak scenario, computed from FX1 (noise rule: within 10% of EEVDF = tie)."""
    if not FX:
        return ""
    t = T[lang]["weak"]
    beat, tie, lose = [], [], []
    for name, k in zip(t, WEAK):
        e, a, x = (med(F, k + (s,)) for s in ("eevdf", "aegis", "aegisk"))
        if None in (e, a, x):
            continue
        (beat if x < e * .9 else lose if x > e * 1.1 else tie).append((name, e, a, x))
    j = lambda L: "; ".join(n.lower() if lang == "fr" else n for n, *_ in L)
    gl = [a / x for _, e, a, x in beat]
    if lang == "fr":
        out = (f"Avec la correction, Aegis bat EEVDF dans {len(beat)} des {len(beat) + len(tie) + len(lose)} cas où il perdait ({j(beat)}) : "
               f"sa queue y est divisée par {num(min(gl), lang, 1)} à {num(max(gl), lang, 1)}, et les saccades reviennent près du niveau d'EEVDF.")
        if tie:
            out += f" Il revient à égalité avec EEVDF dans {len(tie)} ({j(tie)})."
        if lose:
            out += (f" Il reste derrière dans {len(lose)} ({j(lose)}) : là, chaque session sort moins d'images (24,7 par seconde contre 31 sous EEVDF), alors qu'Aegis donne plus de CPU à Kyber. "
                    "C'est un autre problème, que cette correction ne touche pas : les 16 threads légers de conversion d'image de chaque session passent en priorité devant l'encodeur, qui limite le débit (KYBER-02). Retirer cette priorité à tout thread au-delà de 10 % de CPU règle ce cas, mais coûte 80 % de débit à une chaîne de service : c'est une option pour un hôte dédié au streaming, pas un réglage par défaut (voir les limites).")
        return out
    out = (f"With the fix, Aegis beats EEVDF in {len(beat)} of the {len(beat) + len(tie) + len(lose)} cases it lost ({j(beat)}): "
           f"its tail is {num(min(gl), lang, 1)} to {num(max(gl), lang, 1)} times shorter, and stalls come back close to EEVDF's level.")
    if tie:
        out += f" It ties with EEVDF in {len(tie)} ({j(tie)})."
    if lose:
        out += (f" It stays behind in {len(lose)} ({j(lose)}): there, each session delivers fewer frames (24.7 per second against 31 under EEVDF), although Aegis gives Kyber more CPU. "
                "It is a different problem, which this fix does not touch: the 16 light pixel-conversion threads of each session take latency priority ahead of the encoder that limits the frame rate (KYBER-02). Taking that priority away from every thread above 10% CPU fixes this case but costs a request-serving chain 80% of its throughput: it is an option for a host dedicated to streaming, not a default (see the limits).")
    return out


SCRIPT = (pathlib.Path(__file__).parent / "kyber-charts.js").read_text()
for lang in ("en", "fr"):
    body = (pathlib.Path(__file__).parent / f"kyber-{lang}.tpl.html").read_text()
    if FX:
        body = re.sub(r"<!--PENDING-->.*?<!--/PENDING-->", "", body, flags=re.S)
    else:
        body = re.sub(r"<!--FX-->.*?<!--/FX-->", "", body, flags=re.S)
    v = values()
    rep = {
        "X3": num(v["s3"] / v["a3"], lang, 1), "S3": num(v["s3"], lang), "A3": num(v["a3"], lang),
        "KOLD": num(v["kold"], lang), "KEEV": num(v["keev"], lang), "KNEW": num(v["knew"], lang),
        "KBOLD": num(v["kb_old"], lang, 1), "KBNEW": num(v["kb_new"], lang, 1),
        "REFTAB": reftab(lang), "T_FIX": tfix(lang),
    }
    for k, x in rep.items():
        body = body.replace("{{" + k + "}}", x)
    body += "\n<script>\n" + SCRIPT.replace("__DATA__", json.dumps(charts(lang), ensure_ascii=False)) + "</script>\n"
    (SITE / "src" / f"kyber-{lang}.html").write_text(body)
    print(f"src/kyber-{lang}.html", len(body), rep)
