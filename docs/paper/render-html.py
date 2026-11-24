#!/usr/bin/env python3
"""Render the paper draft (FR + EN markdown) as one bilingual paper-styled page with SVG figures.

    paper_html.py draft-v1-fr.md draft-v1.md out.html
"""
import html, math, re, sys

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
    return f'<figure>{leg}<div class="fw">{svg}</div><figcaption><b>{"Figure"} {n}.</b> {cap}</figcaption></figure>'


def make_figs(L):
    T = lambda en, fr: fr if L == "fr" else en
    S3 = ["EEVDF", "eevdf-tune", "Aegis"]
    f1 = figure(1, log_groups([
        (T("probe p99.9, 2N hogs", "sonde p99,9, 2N calculs"), {"EEVDF": 2475, "eevdf-tune": 616, "Aegis": 18.9}),
        (T("interactive p99, N hogs", "interactif p99, N calculs"), {"EEVDF": 1360, "eevdf-tune": 13.8, "Aegis": 10.3}),
        (T("bursty p99, N hogs", "rafales p99, N calculs"), {"EEVDF": 1327, "eevdf-tune": 13.6, "Aegis": 10.5}),
        (T("direct-I/O p99, N hogs", "E/S directe p99, N calculs"), {"EEVDF": 1101, "eevdf-tune": 153, "Aegis": 145}),
    ], "µs", L), T("Wakeup latency tails under saturation, log scale, lower is better. Median of 3 rounds, "
                   "<code>20261123T102115Z-phase06</code>. Tuned EEVDF nearly matches Aegis on stable mixes, not on the probe.",
                   "Queues de latence de réveil sous saturation, échelle log, plus bas = mieux. Médiane de 3 rounds, "
                   "<code>20261123T102115Z-phase06</code>. EEVDF réglé égale presque Aegis sur les mélanges stables, pas sur la sonde."), S3, L)
    f2 = figure(2, log_groups([
        (T("R1 build: interactive p99", "R1 compilation : interactif p99"), {"EEVDF": 4278, "eevdf-tune": 1046, "Aegis": 40.3}),
        (T("R5 hackbench: probe p99.9", "R5 hackbench : sonde p99,9"), {"EEVDF": 10641, "eevdf-tune": 3556, "Aegis": 41.4}),
        (T("R7 desktop: interactive p99", "R7 bureau : interactif p99"), {"EEVDF": 4397, "eevdf-tune": 1364, "Aegis": 42.1}),
        (T("R2 x264: probe p99", "R2 x264 : sonde p99"), {"EEVDF": 477, "eevdf-tune": 293, "Aegis": 31.9}),
    ], "µs", L), T("Real applications, log scale. Short-lived processes (builds, hackbench) escape static tuning rules; "
                   "Aegis treats them as latency work until classified. <code>20261123T103452Z-phase09</code>.",
                   "Applications réelles, échelle log. Les processus courts (compilations, hackbench) échappent aux règles de réglage "
                   "statiques ; Aegis les traite en travail de latence tant qu'ils ne sont pas classés. <code>20261123T103452Z-phase09</code>."), S3, L)
    f3 = figure(3, hbars([
        ("Aegis", 2.23, "var(--s-aegis)"), ("scx_flash", 1.08, "var(--s-other)"),
        ("EEVDF (Linux)", 1.00, "var(--s-eevdf)"), ("scx_bpfland", 0.99, "var(--s-other)"),
    ], 1.0, lambda v: num(v, L), hi=2.6),
        T("Ranking score: geometric mean of 12 ratios to EEVDF (6 latency, 6 throughput, each capped at ×10), whole machine, "
          "3 rounds, 432 runs, 0 failures. The dashed line marks EEVDF = 1. Other schedulers and the nine textbook policies "
          "score below 1 (full list to draw from the campaign).",
          "Score de classement : moyenne géométrique de 12 rapports à EEVDF (6 latence, 6 débit, chacun plafonné à ×10), "
          "machine entière, 3 rounds, 432 exécutions, 0 échec. La ligne pointillée marque EEVDF = 1. Les autres ordonnanceurs "
          "et les neuf politiques de manuel sont sous 1 (liste complète à tirer de la campagne)."), None, L)
    k1, k2 = T("sched_ext Aegis", "Aegis sched_ext"), T("in-kernel Aegis", "Aegis dans le noyau")
    pct = lambda v: (f"{v:+.1f} %".replace(".", ",") if L == "fr" else f"{v:+.1f}%")
    f4 = figure(4, hbars([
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
    return {"### 5.2": f1, "### 5.3": f2, "### 5.4": f3, "## 7.": f4}


def convert(md, L):
    figs = make_figs(L)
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
        for k, f in figs.items():
            if ln.startswith(k):
                flush(); out.append(f)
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
            out.append(f"<h{h}{cls}>{inline(txt)}</h{h}>"); i += 1; continue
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

CSS = """
:root{--bg:#fbfaf7;--fg:#1d1c1a;--mut:#5e5a53;--rule:#d9d4c9;--acc:#8a2b1f;--code:#efebe3;--todo-bg:#fdecc8;--todo-fg:#6b4a00;
--s-eevdf:#8d877d;--s-tune:#4f7cac;--s-aegis:#b5462f;--s-other:#a9a297;--s-kern:#2f7a5b}
@media (prefers-color-scheme:dark){:root:not([data-theme="light"]){--bg:#17171a;--fg:#e8e5df;--mut:#a29d94;--rule:#3a3936;--acc:#e48a72;--code:#25252a;--todo-bg:#4a3a12;--todo-fg:#f5d68a;
--s-eevdf:#8f8a82;--s-tune:#78a3d1;--s-aegis:#e0694e;--s-other:#6d6962;--s-kern:#4fae86;color-scheme:dark}}
:root[data-theme="dark"]{--bg:#17171a;--fg:#e8e5df;--mut:#a29d94;--rule:#3a3936;--acc:#e48a72;--code:#25252a;--todo-bg:#4a3a12;--todo-fg:#f5d68a;
--s-eevdf:#8f8a82;--s-tune:#78a3d1;--s-aegis:#e0694e;--s-other:#6d6962;--s-kern:#4fae86;color-scheme:dark}
body{background:var(--bg);color:var(--fg);font:17px/1.6 "Source Serif 4",Georgia,serif;padding-left:max(16px,env(safe-area-inset-left,0px));padding-right:max(16px,env(safe-area-inset-right,0px))}
main{max-width:720px;margin:0 auto;padding-block:40px 96px}
.lang{display:flex;justify-content:center;gap:4px;margin-bottom:22px}
.lang button{font:600 12px/1 "IBM Plex Sans",system-ui,sans-serif;letter-spacing:.08em;border:1px solid var(--rule);background:transparent;color:var(--mut);padding:7px 12px;border-radius:999px;cursor:pointer}
.lang button[aria-pressed="true"]{background:var(--fg);color:var(--bg);border-color:var(--fg)}
.kicker{font:600 12px/1 "IBM Plex Sans",system-ui,sans-serif;letter-spacing:.12em;text-transform:uppercase;color:var(--acc);text-align:center}
h1{font-weight:600;font-size:30px;line-height:1.25;text-align:center;text-wrap:balance;margin:14px 0 8px}
.authors{text-align:center;color:var(--mut);font-style:italic;margin-bottom:28px}
h2{font:600 15px/1.3 "IBM Plex Sans",system-ui,sans-serif;letter-spacing:.06em;text-transform:uppercase;margin:44px 0 10px;padding-top:14px;border-top:1px solid var(--rule)}
h2.abs{text-align:center;border:0;margin-top:20px}
h3{font-size:18px;font-style:italic;font-weight:600;margin:28px 0 6px}
h2.abs+p{font-size:15.5px;margin:0 28px;text-align:justify;hyphens:auto}
p,li{text-align:justify;hyphens:auto}
code{font:13.5px "IBM Plex Mono",ui-monospace,monospace;background:var(--code);padding:1px 4px;border-radius:3px;word-break:break-word}
aside.draft{font:14px/1.5 "IBM Plex Sans",system-ui,sans-serif;background:var(--todo-bg);color:var(--todo-fg);border-radius:6px;padding:12px 16px;margin:0 0 20px}
aside.draft code{background:transparent}
.todo{font:600 11.5px "IBM Plex Sans",system-ui,sans-serif;background:var(--todo-bg);color:var(--todo-fg);padding:1px 6px;border-radius:10px;white-space:nowrap}
.tw{overflow-x:auto;margin:14px 0}
table{border-collapse:collapse;width:100%;font:13.5px/1.4 "IBM Plex Sans",system-ui,sans-serif;font-variant-numeric:tabular-nums}
th{text-align:left;font-weight:600;border-top:1.5px solid var(--fg);border-bottom:1px solid var(--fg);padding:6px 8px}
td{padding:5px 8px;border-bottom:1px solid var(--rule)}
tbody tr:last-child td{border-bottom:1.5px solid var(--fg)}
td.r{text-align:right;white-space:nowrap}
figure{margin:26px 0;padding:0}
.fw{overflow-x:auto}
svg.fig{width:100%;min-width:560px;height:auto;display:block;font-family:"IBM Plex Sans",system-ui,sans-serif}
svg .grid{stroke:var(--rule);stroke-width:1}
svg .refl{stroke:var(--fg);stroke-width:1.5;stroke-dasharray:4 3}
svg .ax{font-size:10.5px;fill:var(--mut)}
svg .lab{font-size:12px;fill:var(--fg)}
svg .val{font-size:11px;fill:var(--mut);font-variant-numeric:tabular-nums}
svg g:hover rect{opacity:.8}
figcaption{font:13.5px/1.5 "IBM Plex Sans",system-ui,sans-serif;color:var(--mut);margin-top:8px}
figcaption b{color:var(--fg)}
.legend{display:flex;gap:16px;flex-wrap:wrap;font:12.5px "IBM Plex Sans",system-ui,sans-serif;color:var(--mut);margin-bottom:6px}
.legend i{display:inline-block;width:11px;height:11px;border-radius:2px;margin-right:6px;vertical-align:-1px}
@media (max-width:520px){body{font-size:16px}h1{font-size:24px}h2.abs+p{margin:0}p,li,h2.abs+p{text-align:left;hyphens:manual}}
"""
page = f"""<title>AEGIS Paper Draft</title>
<meta name="claude:viewport-fit-sides" content="cover">
<link rel="stylesheet" href="https://fonts.googleapis.com/css2?family=Source+Serif+4:ital,opsz,wght@0,8..60,400;0,8..60,600;1,8..60,400;1,8..60,600&family=IBM+Plex+Sans:wght@400;600&family=IBM+Plex+Mono&display=swap">
<style>{CSS}</style>
<main>
<div class="lang" role="group" aria-label="Language"><button data-l="fr" aria-pressed="true">FR</button><button data-l="en" aria-pressed="false">EN</button></div>
<article lang="fr" id="fr">
<div class="kicker">Brouillon 0 · ne pas diffuser</div>
<h1>{inline(tfr)}</h1>
<div class="authors">Liste des auteurs à décider</div>
{bfr}
</article>
<article lang="en" id="en" hidden>
<div class="kicker">Draft 0 · not for circulation</div>
<h1>{inline(ten)}</h1>
<div class="authors">Author list to be decided</div>
{ben}
</article>
</main>
<script>
(function(){{
  function show(l){{
    document.getElementById('fr').hidden = l !== 'fr';
    document.getElementById('en').hidden = l !== 'en';
    document.querySelectorAll('.lang button').forEach(function(b){{ b.setAttribute('aria-pressed', b.dataset.l === l); }});
    document.documentElement.lang = l;
    try {{ localStorage.setItem('aegis-paper-lang', l); }} catch (e) {{}}
  }}
  document.querySelectorAll('.lang button').forEach(function(b){{ b.addEventListener('click', function(){{ show(b.dataset.l); }}); }});
  var s = null; try {{ s = localStorage.getItem('aegis-paper-lang'); }} catch (e) {{}}
  show(s === 'en' ? 'en' : 'fr');
}})();
</script>
"""
open(OUT, "w").write(page)
print("ok", len(page))
