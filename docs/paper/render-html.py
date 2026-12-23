#!/usr/bin/env python3
"""Render the paper draft (FR + EN markdown) as one bilingual paper-styled page with SVG figures.

    render-html.py draft-v1-fr.md draft-v1.md out.html   (English first; light "PDF" theme by default)
"""
import html, importlib.util, math, re, sys
from pathlib import Path

# Concept diagrams: the same SVGs as the site's "Aegis in diagrams" view (docs/site/tools/gen-schemas.py).
_SITE = Path(__file__).resolve().parent.parent / "site" / "tools"
_spec = importlib.util.spec_from_file_location("gs", _SITE / "gen-schemas.py")
gs = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(gs)
nd = gs.nd

FR_MD, EN_MD, OUT = sys.argv[1], sys.argv[2], sys.argv[3]
C = {"EEVDF": "var(--s-eevdf)", "eevdf-tune": "var(--s-tune)", "Aegis": "var(--s-aegis)",
     "sched_ext Aegis": "var(--s-aegis)", "in-kernel Aegis": "var(--s-kern)", "Aegis sched_ext": "var(--s-aegis)",
     "Aegis dans le noyau": "var(--s-kern)"}


def inline(t):
    t = html.escape(t, quote=False)
    t = re.sub(r"`([^`]+)`", r"<code>\1</code>", t)
    t = re.sub(r"\*\*([^*]+)\*\*", r"<strong>\1</strong>", t)
    t = re.sub(r"(?<![\w*])\*([^*]+)\*(?![\w*])", r"<em>\1</em>", t)
    t = re.sub(r"\[(R\d|STREAM-00)\]", r'<span class="todo">\1</span>', t)
    t = re.sub(r"(https?://[^\s<]*[^\s<).,;:])", r'<a href="\1">\1</a>', t)
    return t


def num(v, L):
    s = f"{v:,.0f}" if v >= 100 else f"{v:.1f}" if v >= 10 else f"{v:.2f}"
    return s.replace(",", " ").replace(".", ",") if L == "fr" else s


def log_groups(groups, unit, L, lo=5, hi=20000):
    W, LM, R, bh, gap, gg = 640, 200, 70, 14, 3, 22
    n = len(groups[0][1])
    H = 34 + len(groups) * (n * (bh + gap) + gg)
    x = lambda v: LM + (math.log10(v) - math.log10(lo)) / (math.log10(hi) - math.log10(lo)) * (W - LM - R)
    o = [f'<svg viewBox="0 0 {W} {H}" role="img" class="fig">']
    for t in [10, 100, 1000, 10000]:
        o.append(f'<line x1="{x(t):.1f}" x2="{x(t):.1f}" y1="18" y2="{H-8}" class="grid"/>'
                 f'<text x="{x(t):.1f}" y="12" class="ax" text-anchor="middle">{num(t, L)} {unit}</text>')
    y = 26
    for label, vals in groups:
        o.append(f'<text x="{LM-10}" y="{y + n*(bh+gap)/2 + 2}" class="lab" text-anchor="end">{html.escape(label)}</text>')
        for s, v in vals.items():
            w = x(v) - LM
            o.append(f'<g><title>{s} : {num(v, L)} {unit}</title><rect x="{LM}" y="{y}" width="{max(w,2):.1f}" height="{bh}" rx="3" fill="{C[s]}"/>'
                     f'<text x="{LM+w+6:.1f}" y="{y+bh-3}" class="val">{num(v, L)}</text></g>')
            y += bh + gap
        y += gg
    o.append("</svg>")
    return "".join(o)


def hbars(rows, ref, fmtv, LM=200, lo=0, hi=None):
    W, R, bh, gap = 640, 70, 18, 8
    hi = hi or max(v for _, v, _ in rows) * 1.1
    H = 20 + len(rows) * (bh + gap)
    x = lambda v: LM + (v - lo) / (hi - lo) * (W - LM - R)
    o = [f'<svg viewBox="0 0 {W} {H}" role="img" class="fig">']
    if ref is not None:
        o.append(f'<line x1="{x(ref):.1f}" x2="{x(ref):.1f}" y1="4" y2="{H-4}" class="refl"/>')
    y = 10
    for label, v, col in rows:
        x0, x1 = sorted((x(max(lo, 0)), x(v)))
        pos = v >= 0
        o.append(f'<text x="{LM-10}" y="{y+bh-5}" class="lab" text-anchor="end">{html.escape(label)}</text>'
                 f'<g><title>{html.escape(label)} : {fmtv(v)}</title><rect x="{x0:.1f}" y="{y}" width="{max(x1-x0,2):.1f}" height="{bh}" rx="3" fill="{col}"/>'
                 f'<text x="{(x1 + 6) if pos else (x0 - 6):.1f}" y="{y+bh-5}" class="val" text-anchor="{"start" if pos else "end"}">{fmtv(v)}</text></g>')
        y += bh + gap
    o.append("</svg>")
    return "".join(o)


def figure(n, svg, cap, series, L):
    leg = ('<div class="legend">' + "".join(f'<span><i style="background:{C[s]}"></i>{s}</span>' for s in series)
           + "</div>") if series else ""
    return f'<figure>{leg}<div class="fw">{svg}</div><figcaption><b>Figure {n}.</b> {cap}</figcaption></figure>'


def concept_svg(section_html):
    """Lift the SVG out of one gen-schemas section and style it as a paper figure."""
    m = re.search(r"<svg .*?</svg>", section_html, re.S)
    return m.group(0).replace("<svg ", '<svg class="fig cfig" ', 1)


def path_svg():
    """The wakeup path under EEVDF and under sched_ext (top half of gen-schemas s_cost)."""
    T, rect, text, node, arrow = gs.T, nd.rect, nd.text, nd.node, nd.arrow
    b = text(20, 40, "EEVDF", "nd-te")
    b += node(190, 20, 110, 34, [T("wakeup", "réveil")]) + node(560, 20, 180, 34, [T("CPU queue → runs", "file du CPU → exécute")])
    b += arrow(300, 37, 558, 37)
    b += text(20, 110, "sched_ext", "nd-b")
    b += node(190, 90, 110, 34, [T("wakeup", "réveil")]) + node(322, 90, 100, 34, [T("BPF call", "appel BPF")], "nd-unk")
    b += node(444, 90, 96, 34, ["DSQ"], "nd-unk") + node(560, 90, 180, 34, [T("local queue → runs", "file locale → exécute")])
    b += arrow(300, 107, 320, 107) + arrow(422, 107, 442, 107) + arrow(540, 107, 558, 107)
    b += text(432, 150, T("two extra steps at every wakeup, before any policy decision",
                          "deux étapes de plus à chaque réveil, avant toute décision de politique"), "nd-tbad", "middle")
    return nd.svg(760, 162, T("Under sched_ext a wakeup goes through a BPF call and a DSQ before the CPU's local queue.",
                              "Sous sched_ext, un réveil passe par un appel BPF et une DSQ avant la file locale du CPU."), b).replace("<svg ", '<svg class="fig cfig" ', 1)


def cfig(n, svg, cap):
    return f'<figure class="concept"><div class="fw">{svg}</div><figcaption><b>Figure {n}.</b> {cap}</figcaption></figure>'


def concept_figs(L):
    """Ordered (anchor, key, builder) for the concept diagrams; builders take the figure number."""
    nd.LANG = L
    T = gs.T
    C2 = T("Red: latency work (LAT queue); grey: background work (BATCH).",
           "Rouge : travail de latence (file LAT) ; gris : travail de fond (BATCH).")
    sv = {k: concept_svg(f()) for k, f in (("problem", gs.s_problem), ("arch", gs.s_overview), ("observe", gs.s_observe),
                                           ("classes", gs.s_classify), ("wakeup", gs.s_wakeup), ("pick", gs.s_pick))}
    sv["path"] = path_svg()
    cap = {
        "problem": T("Why a woken task waits under EEVDF (one CPU, simplified time scale). A probe that wakes while a CPU-bound "
                     "task runs waits for the end of its 3 ms slice, or several slices with two CPU-bound tasks per core. Aegis "
                     "preempts the CPU-bound task at once; that task resumes on the same CPU, with its cache. Measured p99.9 "
                     "beside 2N CPU-bound tasks: EEVDF 2,475 µs, Aegis 18.9 µs (§5.1).",
                     "Pourquoi une tâche réveillée attend sous EEVDF (un CPU, échelle de temps simplifiée). Une sonde qui se réveille "
                     "pendant qu'une tâche de calcul tourne attend la fin de sa tranche de 3 ms, ou plusieurs tranches avec deux "
                     "tâches de calcul par cœur. Aegis préempte tout de suite la tâche de calcul, qui reprend ensuite sur le même CPU, "
                     "avec son cache. p99,9 mesuré à côté de 2N tâches de calcul : EEVDF 2 475 µs, Aegis 18,9 µs (§5.1)."),
        "arch": T("Architecture. <code>aegis-sched</code> loads the BPF program and exchanges parameters, labels and counters with "
                  "it through BPF maps; it is never on the decision path. The program sorts tasks into the LAT queue and the "
                  "per-LLC BATCH queues, from which each CPU fills its local queue. In partial mode EEVDF keeps priority over "
                  "Aegis; in switch-all mode Aegis runs every normal task. The sched_ext watchdog returns every task to EEVDF "
                  "if a runnable task waits more than 5 s; it never fired in the 432 switch-all runs of §5.3. " + C2,
                  "Architecture. <code>aegis-sched</code> charge le programme BPF et échange avec lui paramètres, étiquettes et "
                  "compteurs par des maps BPF ; il n'est jamais sur le chemin des décisions. Le programme range les tâches dans la "
                  "file LAT et les files BATCH (une par LLC), d'où chaque CPU remplit sa file locale. En mode partiel, EEVDF garde la "
                  "priorité sur Aegis ; en mode switch-all, Aegis gère toutes les tâches normales. Le chien de garde de sched_ext "
                  "rend toutes les tâches à EEVDF si une tâche prête attend plus de 5 s ; il ne s'est jamais déclenché dans les 432 "
                  "exécutions switch-all du §5.3. " + C2),
        "observe": T("Observation (§3.1). A task moves between runnable, running and quiescent, and the kernel calls Aegis at each "
                     "transition. Four measures per 100 ms window are smoothed (e ← e + ½(x − e), burst lengths in a log2 domain, "
                     "integers only) and feed the classifier.",
                     "Observation (§3.1). Une tâche passe entre prête, en cours et endormie, et le noyau appelle Aegis à chaque "
                     "passage. Quatre mesures par fenêtre de 100 ms sont lissées (e ← e + ½(x − e), rafales dans un domaine log2, "
                     "entiers seulement) et alimentent le classifieur."),
        "classes": T("Classification (§3.2): five classes, two treatments. Only cpu_bound tasks may be preempted. Leaving a class "
                     "uses looser thresholds than entering it, and a new class must hold for 200 ms (hysteresis). " + C2,
                     "Classification (§3.2) : cinq classes, deux traitements. Seules les tâches cpu_bound peuvent être préemptées. "
                     "Quitter une classe utilise des seuils plus larges que pour y entrer, et une nouvelle classe doit tenir 200 ms "
                     "(hystérésis). " + C2),
        "wakeup": T("The wakeup path (§3.3). An idle CPU is taken first, the previous one if possible. Otherwise a latency task "
                    "takes the place of a cpu_bound task, which waits on its own CPU and keeps its cache. Otherwise the task "
                    "queues in LAT with a 250 µs BPF timer, after which CPUs running background work are kicked.",
                    "Le chemin d'un réveil (§3.3). Un CPU libre d'abord, le précédent si possible. Sinon, une tâche de latence prend "
                    "la place d'une tâche cpu_bound, qui attend sur son propre CPU et garde son cache. Sinon, la tâche attend dans "
                    "LAT avec un minuteur BPF de 250 µs, après lequel les CPU qui exécutent du travail de fond sont relancés."),
        "pick": T("Choosing the next task (§3.3). A free CPU serves LAT first, but one BATCH task after four LAT picks in a row. "
                  "Each queue is ordered by weighted virtual time with the kernel's nice weights. The slice is 10 ms (R5, §5.8): "
                  "preemption at wakeup, not a short slice, protects latency.",
                  "Choisir la tâche suivante (§3.3). Un CPU libre sert LAT d'abord, mais une tâche BATCH après quatre choix LAT "
                  "d'affilée. Chaque file est triée par temps virtuel pondéré, avec les poids nice du noyau. La tranche est de "
                  "10 ms (R5, §5.8) : c'est la préemption au réveil, pas une tranche courte, qui protège la latence."),
        "path": T("The extra steps of sched_ext (§6). Under EEVDF a wakeup goes straight to the CPU's queue; under sched_ext it "
                  "first goes through a BPF callback and a dispatch queue (DSQ). Controls with no policy (<code>scx_null</code>, "
                  "<code>scx_nullsel</code>) already lose 3–4% of client/server throughput on these steps.",
                  "Les étapes en plus de sched_ext (§6). Sous EEVDF, un réveil va directement dans la file du CPU ; sous sched_ext, "
                  "il passe d'abord par un callback BPF et une file de dispatch (DSQ). Des témoins sans politique "
                  "(<code>scx_null</code>, <code>scx_nullsel</code>) perdent déjà 3 à 4 % de débit client/serveur sur ces étapes."),
    }
    return {k: (lambda n, k=k: cfig(n, sv[k], cap[k])) for k in sv}


def make_figs(L):
    T = lambda en, fr: fr if L == "fr" else en
    S3 = ["EEVDF", "eevdf-tune", "Aegis"]
    f1 = lambda n: figure(n, log_groups([
        (T("probe p99.9, 2N hogs", "sonde p99,9, 2N calculs"), {"EEVDF": 2475, "eevdf-tune": 616, "Aegis": 18.9}),
        (T("interactive p99, N hogs", "interactif p99, N calculs"), {"EEVDF": 1360, "eevdf-tune": 13.8, "Aegis": 10.3}),
        (T("bursty p99, N hogs", "rafales p99, N calculs"), {"EEVDF": 1327, "eevdf-tune": 13.6, "Aegis": 10.5}),
        (T("direct-I/O p99, N hogs", "E/S directe p99, N calculs"), {"EEVDF": 1101, "eevdf-tune": 153, "Aegis": 145}),
    ], "µs", L), T("Wakeup latency tails under saturation, log scale, lower is better. Median of 3 rounds, "
                   "<code>20261123T102115Z-phase06</code>. Tuned EEVDF nearly matches Aegis on stable mixes, not on the probe.",
                   "Queues de latence de réveil sous saturation, échelle log, plus bas = mieux. Médiane de 3 rounds, "
                   "<code>20261123T102115Z-phase06</code>. EEVDF réglé égale presque Aegis sur les mélanges stables, pas sur la sonde."), S3, L)
    f2 = lambda n: figure(n, log_groups([
        (T("R1 build: interactive p99", "R1 compilation : interactif p99"), {"EEVDF": 4278, "eevdf-tune": 1046, "Aegis": 40.3}),
        (T("R5 hackbench: probe p99.9", "R5 hackbench : sonde p99,9"), {"EEVDF": 10641, "eevdf-tune": 3556, "Aegis": 41.4}),
        (T("R7 desktop: interactive p99", "R7 bureau : interactif p99"), {"EEVDF": 4397, "eevdf-tune": 1364, "Aegis": 42.1}),
        (T("R2 x264: probe p99", "R2 x264 : sonde p99"), {"EEVDF": 477, "eevdf-tune": 293, "Aegis": 31.9}),
    ], "µs", L), T("Real applications, log scale. Short-lived processes (builds, hackbench) escape static tuning rules; "
                   "Aegis treats them as latency work until classified. <code>20261123T103452Z-phase09</code>.",
                   "Applications réelles, échelle log. Les processus courts (compilations, hackbench) échappent aux règles de réglage "
                   "statiques ; Aegis les traite en travail de latence tant qu'ils ne sont pas classés. <code>20261123T103452Z-phase09</code>."), S3, L)
    f3 = lambda n: figure(n, hbars([
        ("Aegis", 2.23, "var(--s-aegis)"), ("scx_flash", 1.05, "var(--s-other)"),
        ("EEVDF (Linux)", 1.00, "var(--s-eevdf)"), ("scx_bpfland", 0.95, "var(--s-other)"),
    ], 1.0, lambda v: num(v, L), hi=2.6),
        T("Ranking score: geometric mean of 12 ratios to EEVDF (6 latency, 6 throughput, each capped at ×10), whole machine, "
          "3 rounds, 432 runs, 0 failures. The dashed line marks EEVDF = 1. Other schedulers and the nine textbook policies "
          "score below 1.",
          "Score de classement : moyenne géométrique de 12 rapports à EEVDF (6 latence, 6 débit, chacun plafonné à ×10), "
          "machine entière, 3 rounds, 432 exécutions, 0 échec. La ligne pointillée marque EEVDF = 1. Les autres ordonnanceurs "
          "et les neuf politiques de manuel sont sous 1."), None, L)
    k1, k2 = T("sched_ext Aegis", "Aegis sched_ext"), T("in-kernel Aegis", "Aegis dans le noyau")
    pct = lambda v: (f"{v:+.1f} %".replace(".", ",") if L == "fr" else f"{v:+.1f}%")
    f4 = lambda n: figure(n, hbars([
        (T("R8 client/server", "R8 client/serveur") + " · sched_ext", -2.9, "var(--s-aegis)"),
        (T("R9 RPC chain", "R9 chaîne RPC") + " · sched_ext", -3.6, "var(--s-aegis)"),
        (T("V1 closed loop", "V1 boucle fermée") + " · sched_ext", -3.8, "var(--s-aegis)"),
        (T("W4 · in-kernel (VM)", "W4 · dans le noyau (VM)"), -1.4, "var(--s-kern)"),
        (T("W5 · in-kernel (VM)", "W5 · dans le noyau (VM)"), -0.6, "var(--s-kern)"),
    ], 0, pct, LM=230, lo=-5, hi=0.6),
        T("Throughput cost on saturated client/server stacks versus EEVDF. A sched_ext scheduler that decides nothing "
          "(<code>scx_null</code>) already loses 3–4%; the same policy ported into the fair class loses 0.6–1.4%. "
          "The cost is the mechanism, not the policy.",
          "Coût en débit sur les piles client/serveur saturées face à EEVDF. Un ordonnanceur sched_ext qui ne décide rien "
          "(<code>scx_null</code>) perd déjà 3 à 4 % ; la même politique portée dans la classe équitable perd 0,6 à 1,4 %. "
          "Le coût vient du mécanisme, pas de la politique."), [k1, k2], L)
    c = concept_figs(L)
    # (anchor line prefix, key, builder): each figure goes just before its anchor, i.e. at the end of its section.
    return [("## 3.", "problem", c["problem"]), ("### 3.1", "arch", c["arch"]), ("### 3.2", "observe", c["observe"]),
            ("### 3.3", "classes", c["classes"]), ("### 3.4", "wakeup", c["wakeup"]), ("### 3.4", "pick", c["pick"]),
            ("### 5.2", "lat", f1), ("### 5.3", "apps", f2), ("### 5.4", "ranking", f3),
            ("## 7.", "path", c["path"]), ("## 7.", "cost", f4)]


def convert(md, L):
    figs = make_figs(L)
    num_of = {k: i + 1 for i, (_, k, _) in enumerate(figs)}
    md = re.sub(r"\{fig:(\w+)\}", lambda m: str(num_of[m.group(1)]), md)
    out, para, lst, title = [], [], None, None
    lines, i = md.splitlines(), 0

    def flush():
        nonlocal para, lst
        if para:
            out.append("<p>" + inline(" ".join(para)) + "</p>"); para = []
        if lst:
            out.append(f"<{lst[0]}>" + "".join(f"<li>{inline(x)}</li>" for x in lst[1]) + f"</{lst[0]}>"); lst = None

    while i < len(lines):
        ln = lines[i]
        for anchor, key, build in figs:
            if ln.startswith(anchor):
                flush(); out.append(build(num_of[key]))
        if ln.startswith("# "):
            flush(); title = ln[2:]; i += 1; continue
        if ln.startswith("> "):
            flush(); q = []
            while i < len(lines) and lines[i].startswith(">"):
                q.append(lines[i][1:].strip()); i += 1
            out.append('<aside class="draft">' + inline(" ".join(q)) + "</aside>"); continue
        m = re.match(r"(#{2,3}) (.*)", ln)
        if m:
            flush(); h = len(m.group(1)); txt = m.group(2)
            cls = ' class="abs"' if txt in ("Abstract", "Résumé") else ""
            sm = re.match(r"(\d+(?:\.\d+)*)\.?\s+(.*)", txt)
            body = (f'<span class="sn">{sm.group(1)}</span>' + inline(sm.group(2))) if sm else inline(txt)
            out.append(f"<h{h}{cls}>{body}</h{h}>"); i += 1; continue
        if ln.startswith("|"):
            flush(); rows = []
            while i < len(lines) and lines[i].startswith("|"):
                rows.append([c.strip() for c in lines[i].strip().strip("|").split("|")]); i += 1
            al = ["r" if c.endswith(":") else "" for c in rows[1]]
            t = ['<div class="tw"><table><thead><tr>' + "".join(f"<th>{inline(c)}</th>" for c in rows[0]) + "</tr></thead><tbody>"]
            for r in rows[2:]:
                t.append("<tr>" + "".join(f'<td class="{al[j] if j < len(al) else ""}">{inline(c)}</td>' for j, c in enumerate(r)) + "</tr>")
            out.append("".join(t) + "</tbody></table></div>"); continue
        m = re.match(r"(- |\d+\. )(.*)", ln)
        if m:
            if para:
                flush()
            tag = "ol" if m.group(1)[0].isdigit() else "ul"
            if lst is None:
                lst = (tag, [])
            lst[1].append(m.group(2)); i += 1; continue
        if ln.startswith("  ") and lst is not None and ln.strip():
            lst[1][-1] += " " + ln.strip(); i += 1; continue
        if not ln.strip():
            flush(); i += 1; continue
        if lst is not None:
            flush()
        para.append(ln.strip()); i += 1
    flush()
    return title, "\n".join(out)


tfr, bfr = convert(open(FR_MD).read(), "fr")
ten, ben = convert(open(EN_MD).read(), "en")

LIGHT = """--desk:#e6e5e1;--page:#ffffff;--fg:#141414;--mut:#555;--rule:#c8c8c8;--code:#f2f2f0;--note:#f6f5f1;--note-rule:#9a9a9a;--todo-bg:#f1ead6;--todo-fg:#5a4500;--shadow:0 1px 3px rgba(0,0,0,.12),0 8px 28px rgba(0,0,0,.10);
--s-eevdf:#7a7a7a;--s-tune:#3a6ea5;--s-aegis:#b0392b;--s-other:#bcbcbc;--s-kern:#2b7a4b;--bad:#8a5a00;--link:#1d4f8a"""
DARK = """--desk:#121214;--page:#212124;--fg:#e7e5e0;--mut:#a5a29b;--rule:#45454a;--code:#2c2c30;--note:#2a2a2e;--note-rule:#6e6e73;--todo-bg:#433a1d;--todo-fg:#f0d98e;--shadow:0 1px 3px rgba(0,0,0,.5);
--s-eevdf:#97948e;--s-tune:#76a2d4;--s-aegis:#e06a52;--s-other:#5f5e5b;--s-kern:#55b383;--bad:#e0a548;--link:#8db8ea;color-scheme:dark"""
SANS = '"IBM Plex Sans",system-ui,sans-serif'
CSS = f"""
:root{{{LIGHT}}}
@media (prefers-color-scheme:dark){{:root:not([data-theme="light"]){{{DARK}}}}}
:root[data-theme="dark"]{{{DARK}}}
body{{background:var(--desk);color:var(--fg);font:16.5px/1.5 "STIX Two Text","Times New Roman",Times,serif;
padding-left:max(16px,env(safe-area-inset-left,0px));padding-right:max(16px,env(safe-area-inset-right,0px));padding-block:0 64px}}
.bar{{position:sticky;top:env(safe-area-inset-top,0px);z-index:5;display:flex;justify-content:flex-end;gap:14px;padding-block:10px;max-width:816px;margin:0 auto;font:500 12px/1 {SANS}}}
.seg{{display:flex;border:1px solid var(--rule);border-radius:6px;overflow:hidden;background:var(--page)}}
.seg button{{font:inherit;letter-spacing:.04em;border:0;background:transparent;color:var(--mut);padding:7px 11px;cursor:pointer}}
.seg button+button{{border-left:1px solid var(--rule)}}
.seg button[aria-pressed="true"]{{background:var(--fg);color:var(--page)}}
.sheet{{max-width:816px;margin:0 auto;background:var(--page);box-shadow:var(--shadow);padding:64px 80px 80px;box-sizing:border-box}}
.stamp{{font:italic 13px/1.4 "STIX Two Text",Georgia,serif;color:var(--mut);text-align:center;margin-bottom:26px}}
h1{{font-weight:700;font-size:24px;line-height:1.25;text-align:center;text-wrap:balance;margin:0 0 14px}}
.authors{{text-align:center;font-size:16px;margin-bottom:2px}}
.affil{{text-align:center;font-size:14px;color:var(--mut);font-style:italic;margin-bottom:30px}}
h2{{font-weight:700;font-size:19px;line-height:1.3;margin:30px 0 8px;text-wrap:balance}}
h3{{font-weight:700;font-size:16.5px;margin:20px 0 4px}}
.sn{{display:inline-block;min-width:1.9em}}
h3 .sn{{min-width:2.6em}}
h2.abs{{text-align:center;font-size:15px;margin:0 0 6px}}
h2.abs+p{{font-size:15px;margin:0 40px 28px;text-align:justify;hyphens:auto}}
p{{margin:0 0 .7em;text-align:justify;hyphens:auto}}
h2+p,h3+p{{text-indent:0}}
li{{text-align:justify;hyphens:auto;margin-bottom:.25em}}
ul,ol{{padding-left:1.6em}}
code{{font:13.5px "IBM Plex Mono",ui-monospace,monospace;background:var(--code);padding:0 3px;border-radius:2px;word-break:break-word}}
aside.draft{{font-size:14px;line-height:1.45;background:var(--note);border-left:3px solid var(--note-rule);padding:9px 14px;margin:0 0 24px;font-style:italic}}
aside.draft code{{background:transparent}}
.todo{{font:600 11px {SANS};background:var(--todo-bg);color:var(--todo-fg);padding:1px 5px;border-radius:3px;white-space:nowrap;font-style:normal}}
.tw{{overflow-x:auto;margin:16px 0 20px}}
table{{border-collapse:collapse;width:100%;font-size:14px;line-height:1.35;font-variant-numeric:tabular-nums lining-nums}}
th{{text-align:left;font-weight:700;border-top:1.5px solid var(--fg);border-bottom:.8px solid var(--fg);padding:5px 7px}}
td{{padding:4px 7px}}
tbody tr:last-child td{{border-bottom:1.5px solid var(--fg)}}
td.r{{text-align:right;white-space:nowrap}}
figure{{margin:24px 0;padding:0}}
.fw{{overflow-x:auto}}
svg.fig{{width:100%;min-width:560px;height:auto;display:block;font-family:"STIX Two Text","Times New Roman",serif}}
svg .grid{{stroke:var(--rule);stroke-width:.8}}
svg .refl{{stroke:var(--fg);stroke-width:1.2;stroke-dasharray:4 3}}
svg .ax{{font-size:11px;fill:var(--mut)}}
svg .lab{{font-size:12.5px;fill:var(--fg)}}
svg .val{{font-size:11.5px;fill:var(--mut);font-variant-numeric:tabular-nums}}
svg g:hover rect{{opacity:.8}}
a{{color:var(--link);text-decoration-thickness:.06em;text-underline-offset:2px;word-break:break-word}}
.links{{text-align:center;font:500 12.5px/1.6 {SANS};margin:-20px 0 30px;display:flex;flex-wrap:wrap;justify-content:center;gap:4px 18px}}
.links a{{text-decoration:none;color:var(--mut)}}.links a:hover{{color:var(--link)}}
svg.cfig{{color:var(--fg)}}
svg .nd-t{{fill:currentColor;font-size:13px}}
svg .nd-b{{fill:currentColor;font-size:13px;font-weight:700}}
svg .nd-s{{fill:var(--mut);font-size:12px}}
svg .nd-m{{fill:var(--mut);font:11.5px "IBM Plex Mono",ui-monospace,monospace}}
svg .nd-ta{{fill:var(--s-aegis);font-size:13px;font-weight:700}}
svg .nd-te{{fill:var(--s-eevdf);font-size:13px;font-weight:700}}
svg .nd-tbad{{fill:var(--bad);font-size:12px}}
svg .nd-box{{fill:var(--page);stroke:var(--mut);stroke-width:1}}
svg .nd-band{{fill:var(--note);stroke:var(--rule);stroke-dasharray:4 4}}
svg .nd-lat{{fill:color-mix(in srgb,var(--s-aegis) 16%,var(--page));stroke:var(--s-aegis);stroke-width:1.3}}
svg .nd-latf{{fill:var(--s-aegis)}}
svg .nd-bat{{fill:color-mix(in srgb,var(--s-eevdf) 24%,var(--page));stroke:var(--s-eevdf);stroke-width:1.1}}
svg .nd-unk{{fill:color-mix(in srgb,var(--s-eevdf) 12%,var(--page));stroke:var(--s-eevdf);stroke-width:1.1}}
svg .nd-wait{{fill:none;stroke:var(--bad);stroke-width:1.4;stroke-dasharray:3 3}}
svg .nd-ln{{stroke:currentColor;stroke-width:1.3;fill:none}}
svg .nd-lnm{{stroke:var(--rule);stroke-width:1.1;fill:none;stroke-dasharray:4 4}}
svg .nd-lna{{stroke:var(--s-aegis);stroke-width:1.7;fill:none}}
svg .nd-lnb{{stroke:var(--bad);stroke-width:1.5;fill:none}}
svg .nd-ah{{fill:currentColor}}svg .nd-aha{{fill:var(--s-aegis)}}svg .nd-ahb{{fill:var(--bad)}}
figure.concept svg.fig{{max-width:720px;margin:0 auto}}
figcaption{{font-size:14px;line-height:1.45;margin-top:8px;text-align:justify;hyphens:auto}}
.legend{{display:flex;gap:16px;flex-wrap:wrap;font-size:13px;color:var(--mut);margin-bottom:6px;justify-content:center}}
.legend i{{display:inline-block;width:10px;height:10px;margin-right:6px;vertical-align:-1px}}
@media (max-width:720px){{.sheet{{padding:32px 22px 48px}}h2.abs+p{{margin:0 0 24px}}}}
@media (max-width:520px){{body{{font-size:16px}}h1{{font-size:21px}}p,li,figcaption,h2.abs+p{{text-align:left;hyphens:manual}}}}
"""
page = f"""<title>AEGIS Paper Draft</title>
<meta name="claude:viewport-fit-sides" content="cover">
<link rel="stylesheet" href="https://fonts.googleapis.com/css2?family=STIX+Two+Text:ital,wght@0,400;0,700;1,400;1,700&family=IBM+Plex+Sans:wght@500;600&family=IBM+Plex+Mono&display=swap">
<style>{CSS}</style>
<div class="bar">
<div class="seg" role="group" aria-label="Language"><button data-l="en" aria-pressed="true">EN</button><button data-l="fr" aria-pressed="false">FR</button></div>
<div class="seg" role="group" aria-label="Theme"><button data-t="light" aria-pressed="true">Light</button><button data-t="dark" aria-pressed="false">Dark</button></div>
</div>
<main class="sheet">
<article lang="en" id="en">
<div class="stamp">Preprint · draft 2, December 21, 2026 · for review</div>
<h1>{inline(ten)}</h1>
<div class="authors">Mohamed Bekheira</div>
<div class="affil">42 Paris</div>
<div class="links"><a href="https://github.com/moha-bekh/AEGIS">github.com/moha-bekh/AEGIS</a><a href="https://aegis.devutils-org.com">aegis.devutils-org.com</a><a href="https://devutils-org.com/tools/aegis/">devutils-org.com/tools/aegis</a></div>
{ben}
</article>
<article lang="fr" id="fr" hidden>
<div class="stamp">Prépublication · brouillon 2, 21 décembre 2026 · pour relecture</div>
<h1>{inline(tfr)}</h1>
<div class="authors">Mohamed Bekheira</div>
<div class="affil">42 Paris</div>
<div class="links"><a href="https://github.com/moha-bekh/AEGIS">github.com/moha-bekh/AEGIS</a><a href="https://aegis.devutils-org.com">aegis.devutils-org.com</a><a href="https://devutils-org.com/fr/tools/aegis/">devutils-org.com/fr/tools/aegis</a></div>
{bfr}
</article>
</main>
<script>
(function(){{
  function get(k){{ try {{ return localStorage.getItem(k); }} catch (e) {{ return null; }} }}
  function put(k, v){{ try {{ localStorage.setItem(k, v); }} catch (e) {{}} }}
  function lang(l){{
    document.getElementById('fr').hidden = l !== 'fr';
    document.getElementById('en').hidden = l !== 'en';
    document.querySelectorAll('[data-l]').forEach(function(b){{ b.setAttribute('aria-pressed', b.dataset.l === l); }});
    document.documentElement.lang = l; put('aegis-paper-lang2', l);
  }}
  function theme(t){{
    document.documentElement.setAttribute('data-theme', t);
    document.querySelectorAll('[data-t]').forEach(function(b){{ b.setAttribute('aria-pressed', b.dataset.t === t); }});
    put('aegis-paper-theme', t);
  }}
  document.querySelectorAll('[data-l]').forEach(function(b){{ b.addEventListener('click', function(){{ lang(b.dataset.l); }}); }});
  document.querySelectorAll('[data-t]').forEach(function(b){{ b.addEventListener('click', function(){{ theme(b.dataset.t); }}); }});
  lang(get('aegis-paper-lang2') === 'fr' ? 'fr' : 'en');
  theme(get('aegis-paper-theme') === 'dark' ? 'dark' : 'light');
}})();
</script>
"""
open(OUT, "w").write(page)
print("ok", len(page))
