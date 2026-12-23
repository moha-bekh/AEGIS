#!/usr/bin/env python3
"""Concept diagrams for the Journal (What's new), EN and FR.

Each news item gets one inline SVG that explains the idea behind it (the mechanism, the rule,
the cause), for readers who do not know scheduling. The measurements stay in the charts.

    python3 docs/site/tools/news-diagrams.py

Inserts or replaces <figure class="ndiag" data-nd="news-N"> right after the first <p> of each
<article class="news" id="news-N"> in reference-page.html (EN) and reference-page-fr.html (FR).
Idempotent. Styles: .ndiag rules in src/site.css (theme tokens only, light and dark).
Colours: violet = latency work (Aegis serves it first), grey = background / CPU-bound work,
orange = new, still unclassified ("unknown") tasks, red dashes = waiting.
"""
import html
import math
import re
from pathlib import Path

D = Path(__file__).resolve().parent.parent
LANG = "en"


def T(en, fr):
    return en if LANG == "en" else fr


def esc(s):
    return html.escape(s, quote=True)


# ---- SVG primitives -------------------------------------------------------------------------
def rect(x, y, w, h, cls="nd-box", rx=5):
    return f'<rect class="{cls}" x="{x}" y="{y}" width="{w}" height="{h}" rx="{rx}"/>'


def text(x, y, s, cls="nd-t", anchor="start"):
    a = "" if anchor == "start" else f' text-anchor="{anchor}"'
    return f'<text class="{cls}" x="{x}" y="{y}"{a}>{esc(s)}</text>'


def lines(x, y, rows, cls="nd-t", anchor="start", dy=16):
    return "".join(text(x, y + i * dy, r, cls, anchor) for i, r in enumerate(rows))


def line(x1, y1, x2, y2, cls="nd-ln"):
    return f'<line class="{cls}" x1="{x1}" y1="{y1}" x2="{x2}" y2="{y2}"/>'


def arrow(x1, y1, x2, y2, kind=""):
    """Line with a filled head at (x2, y2). kind: '' (ink), 'a' (Aegis violet), 'b' (red)."""
    lc = {"": "nd-ln", "a": "nd-lna", "b": "nd-lnb", "m": "nd-lnm"}[kind]
    hc = {"": "nd-ah", "a": "nd-aha", "b": "nd-ahb", "m": "nd-ah"}[kind]
    ang = math.atan2(y2 - y1, x2 - x1)
    L, W = 8, 4.5
    bx, by = x2 - L * math.cos(ang), y2 - L * math.sin(ang)
    px, py = -math.sin(ang) * W, math.cos(ang) * W
    pts = f"{x2:.1f},{y2:.1f} {bx+px:.1f},{by+py:.1f} {bx-px:.1f},{by-py:.1f}"
    return line(x1, y1, f"{bx:.1f}", f"{by:.1f}", lc) + f'<polygon class="{hc}" points="{pts}"/>'


def node(x, y, w, h, rows, cls="nd-box", tcls="nd-t", sub=None):
    """Box with centred lines of text (and an optional muted sub line)."""
    n = len(rows) + (1 if sub else 0)
    y0 = y + h / 2 - (n - 1) * 8 + 4.5
    out = rect(x, y, w, h, cls) + lines(x + w / 2, y0, rows, tcls, "middle")
    if sub:
        out += text(x + w / 2, y0 + len(rows) * 16, sub, "nd-s", "middle")
    return out


def swatch(x, y, cls, label):
    return rect(x, y - 10, 12, 12, cls, 3) + text(x + 18, y, label, "nd-s")


def svg(w, h, aria, body):
    return (f'<svg viewBox="0 0 {w} {h}" role="img" aria-label="{esc(aria)}" '
            f'xmlns="http://www.w3.org/2000/svg">{body}</svg>')


# ---- the diagrams, newest first ---------------------------------------------------------------
def d21():  # same Intel family, different software: EEVDF's tail moves, Aegis's does not
    import math as _m
    x0, sc = 236, 92  # px per decade, 1 µs .. 10 ms
    def xs(us):
        return x0 + _m.log10(us) * sc
    b = text(16, 24, T("Interactive tasks beside CPU hogs, p99 (log scale), whole machine:", "Tâches interactives à côté de calculs, p99 (échelle log), toute la machine :"), "nd-s")
    for us, lab in ((1, "1 µs"), (10, "10 µs"), (100, "100 µs"), (1000, "1 ms"), (10000, "10 ms")):
        b += line(xs(us), 40, xs(us), 210, "nd-lnm") + text(xs(us), 226, lab, "nd-s", "middle")
    def mach(y, name, cores, sw, e, a):
        r = text(16, y + 14, name, "nd-b") + text(16, y + 32, cores, "nd-s") + text(16, y + 50, sw, "nd-s")
        r += rect(x0, y, xs(e) - x0, 22, "nd-unk", 3) + text(x0 + 8, y + 15, f"EEVDF {e:,} µs".replace(",", "," if LANG == "en" else " "), "nd-te")
        r += rect(x0, y + 30, xs(a) - x0, 22, "nd-lat", 3) + text(max(xs(a), xs(10)) + 8, y + 45, ("Aegis " + f"{a} µs").replace(".", "." if LANG == "en" else ","), "nd-ta")
        return r
    b += mach(46, "Core i7-13700", T("8 P + 8 E cores", "8 cœurs P + 8 E"), T("Ubuntu live USB, kernel 7.0", "Ubuntu sur clé, noyau 7.0"), 987, 6.1)
    b += mach(140, "Core i7-12700", T("8 P + 4 E cores", "8 cœurs P + 4 E"), T("Fedora installed, kernel 6.17", "Fedora installé, noyau 6.17"), 2520, 10.7)
    cap = T("<b>Same family, different software.</b> Two Intel hybrid desktops at 42 Paris, one generation apart. "
            "Between them the default scheduler's tail moved from 1 ms to 2.5 ms: a different kernel version and "
            "build, a full desktop installed. Aegis stayed near 10 µs on both, so the gap grew from ÷162 to ÷235.",
            "<b>Même famille, autre logiciel.</b> Deux PC Intel hybrides de 42 Paris, à une génération d'écart. "
            "D'une machine à l'autre, la pire latence de l'ordonnanceur par défaut passe de 1 ms à 2,5 ms : autre "
            "version et autre compilation du noyau, bureau complet installé. Aegis reste vers 10 µs sur les deux : "
            "l'écart passe de ÷162 à ÷235.")
    return svg(680, 240, T("Two Intel machines: EEVDF interactive p99 987 µs and 2,520 µs, Aegis 6.1 µs and 10.7 µs.", "Deux machines Intel : p99 interactif EEVDF 987 µs et 2 520 µs, Aegis 6,1 µs et 10,7 µs."), b), cap


def d20():  # three CPU layouts, same test
    b = text(16, 24, T("The same test bundle on three CPU designs (one square = one core):", "Le même test sur trois architectures de processeur (un carré = un cœur) :"), "nd-s")
    X = 170

    def row(y, name, sub, res):
        r = lines(16, y + 20, [name], "nd-b") + text(16, y + 38, sub, "nd-s")
        r += lines(518, y + 20, res, "nd-ta", dy=18)
        return r
    # Ryzen 9 3900X: 4 groups of 3 cores, one L3 each
    y = 44
    b += row(y, "Ryzen 9 3900X", T("AMD, home machine", "AMD, machine perso"), [T("all campaigns", "toutes les campagnes"), T("of the site", "du site")])
    for i in range(4):
        bx = X + i * 82
        b += rect(bx, y, 76, 50, "nd-band", 4)
        for j in range(3):
            b += rect(bx + 6 + j * 23, y + 6, 19, 22, "nd-box", 2)
        b += text(bx + 38, y + 43, "L3 16 MiB", "nd-s", "middle")
    # EPYC 8124P: 4 groups of 4 cores
    y = 112
    b += row(y, "EPYC 8124P", T("AMD, rented server", "AMD, serveur loué"), [T("interactive ÷67", "interactif ÷67"), T("worst wakeup ÷155", "pire réveil ÷155")])
    for i in range(4):
        bx = X + i * 82
        b += rect(bx, y, 76, 50, "nd-band", 4)
        for j in range(4):
            b += rect(bx + 5 + j * 17, y + 6, 15, 22, "nd-box", 2)
        b += text(bx + 38, y + 43, "L3 16 MiB", "nd-s", "middle")
    # i7-13700: hybrid, one L3
    y = 180
    b += row(y, "Core i7-13700", T("Intel, lent by 42 Paris", "Intel, prêté par 42 Paris"), [T("interactive ÷162", "interactif ÷162"), T("to ÷174", "à ÷174")])
    b += rect(X, y, 322, 50, "nd-band", 4)
    for j in range(8):
        b += rect(X + 6 + j * 25, y + 6, 22, 22, "nd-box", 2)
    for j in range(8):
        b += rect(X + 210 + j * 13.5, y + 12, 11, 16, "nd-box", 2)
    b += text(X + 103, y + 43, T("8 P-cores, 2 threads each", "8 cœurs P, 2 threads chacun"), "nd-s", "middle")
    b += text(X + 263, y + 43, T("8 E-cores", "8 cœurs E"), "nd-s", "middle")
    cap = T("<b>Why other machines matter.</b> A scheduler decides which core runs what, so its results "
            "could depend on how the cores are laid out. The 3900X and the EPYC split their cores into "
            "groups that each share a cache (L3); the i7-13700 has one shared cache but mixes fast "
            "P-cores with slower, smaller E-cores. Aegis was tuned on the 3900X only, and its latency "
            "gains held on both other designs.",
            "<b>Pourquoi d'autres machines.</b> Un ordonnanceur décide quel cœur exécute quoi, donc ses "
            "résultats pourraient dépendre de l'organisation des cœurs. Le 3900X et l'EPYC regroupent "
            "leurs cœurs par paquets qui partagent chacun un cache (L3) ; l'i7-13700 n'a qu'un cache "
            "commun mais mélange des cœurs P rapides et des cœurs E plus petits et plus lents. Aegis a "
            "été réglé sur le 3900X seul, et ses gains de latence ont tenu sur les deux autres.")
    return svg(680, 244, T("Three CPU layouts: Ryzen 3900X and EPYC 8124P with four cache groups, i7-13700 with one cache and mixed P and E cores.", "Trois organisations de processeur : Ryzen 3900X et EPYC 8124P à quatre groupes de cache, i7-13700 à un seul cache et cœurs P et E mélangés."), b), cap


def d19():  # latency slice 0.1 ms vs 1 ms
    x0, sc = 150, 250  # px per ms, 0..2 ms
    b = ""
    for t in (0, 1, 2):
        b += line(x0 + t * sc, 40, x0 + t * sc, 196, "nd-lnm") + text(x0 + t * sc, 214, f"{t} ms", "nd-s", "middle")
    b += text(16, 30, T("Two latency tasks share one CPU (a service and its client):", "Deux tâches pressées se partagent un CPU (un service et son client) :"), "nd-s")
    # 0.1 ms row
    b += lines(16, 76, [T("slice 0.1 ms", "tranche 0,1 ms"), T("(first build)", "(1re version)")], "nd-b")
    for i in range(20):
        b += rect(x0 + i * 25 + 1, 58, 23, 30, "nd-lat" if i % 2 == 0 else "nd-bat", 2)
    b += text(x0 + 250, 104, T("20 switches in 2 ms: each one costs time and empties the cache", "20 changements en 2 ms : chacun coûte du temps et vide le cache"), "nd-tbad", "middle")
    # 1 ms row
    b += lines(16, 150, [T("slice 1 ms", "tranche 1 ms"), "(aegis3)"], "nd-b")
    b += rect(x0 + 1, 132, 248, 30, "nd-lat", 3) + text(x0 + 125, 152, T("service", "service"), "nd-t", "middle")
    b += rect(x0 + 251, 132, 248, 30, "nd-bat", 3) + text(x0 + 375, 152, T("client", "client"), "nd-t", "middle")
    b += text(x0 + 250, 180, T("2 switches: the work gets done", "2 changements : le travail avance"), "nd-ta", "middle")
    cap = T("<b>The slice</b> is how long a task keeps the CPU before the scheduler may switch. "
            "The first kernel build gave latency tasks 0.1 ms, so two busy latency tasks swapped the CPU "
            "ten times a millisecond. At 1 ms they swap ten times less, and the worst-case latencies "
            "stay low because a task that wakes still preempts at once.",
            "<b>La tranche</b> est le temps qu'une tâche garde le CPU avant que l'ordonnanceur puisse "
            "changer. La première version du noyau donnait 0,1 ms aux tâches pressées : deux tâches "
            "pressées occupées s'échangeaient le CPU dix fois par milliseconde. À 1 ms, dix fois moins, "
            "et les pires latences restent basses car une tâche qui se réveille passe toujours devant tout de suite.")
    return svg(680, 224, T("One CPU over 2 ms: with a 0.1 ms slice two tasks swap 20 times, with 1 ms twice.", "Un CPU sur 2 ms : avec une tranche de 0,1 ms deux tâches s'échangent 20 fois, avec 1 ms deux fois."), b), cap


def d18():  # churn gate base: whole machine vs Aegis's own run time
    b = text(16, 26, T("A kernel build confined to 16 of the 24 CPUs; the remote desktop runs beside it.", "Une compilation du noyau limitée à 16 des 24 CPU ; le bureau à distance tourne à côté."), "nd-s")
    # 24 CPU grid: 16 build (unknown), 8 other
    gx, gy, cw = 16, 44, 26
    for i in range(24):
        r, c = divmod(i, 12)
        cls = "nd-unk" if c < 8 else "nd-box"
        b += rect(gx + c * cw, gy + r * 30, cw - 4, 24, cls, 3)
    b += text(gx + 4 * cw, gy + 76, T("16 CPUs: compilers", "16 CPU : compilateurs"), "nd-s", "middle")
    b += text(gx + 10 * cw, gy + 76, T("8 CPUs: other", "8 CPU : le reste"), "nd-s", "middle")
    # two measures
    X, Wd = 350, 310
    b += text(X, 50, T("Share of new tasks, measured…", "Part des nouvelles tâches, mesurée…"), "nd-b")
    b += text(X, 78, T("over the whole machine (before)", "sur toute la machine (avant)"), "nd-t")
    b += rect(X, 86, Wd, 14, "nd-box", 3) + rect(X, 86, 0.14 * Wd, 14, "nd-unk", 3)
    b += line(X + 0.15 * Wd, 82, X + 0.15 * Wd, 104, "nd-lnb")
    b += lines(X, 118, [T("≈ 14%, under the 15% gate:", "≈ 14 %, sous le seuil de 15 % :"), T("the rule stays off", "la règle reste éteinte")], "nd-tbad", dy=15)
    b += lines(X, 168, [T("over the CPU time Aegis", "sur le temps CPU qu'Aegis"), T("actually schedules (now)", "ordonnance vraiment (maintenant)")], "nd-t")
    b += rect(X, 192, Wd, 14, "nd-box", 3) + rect(X, 192, 0.5 * Wd, 14, "nd-unk", 3)
    b += line(X + 0.04 * Wd, 188, X + 0.04 * Wd, 210, "nd-lna")
    b += text(X, 226, T("far over the 4% gate: the rule turns on", "bien au-dessus du seuil de 4 % : elle s'allume"), "nd-ta")
    cap = T("<b>The rule:</b> when new, not-yet-classified tasks take a large share, they lose their "
            "head-of-queue privilege. Measured against the whole machine, a build on part of the CPUs looked "
            "small, so the rule never fired and the remote desktop stalled behind compilers. Measured against "
            "the CPU time Aegis itself schedules, the same build is large: the rule fires.",
            "<b>La règle :</b> quand les nouvelles tâches, pas encore classées, prennent une grosse part, "
            "elles perdent leur passe-droit en tête de file. Mesurée sur toute la machine, une compilation "
            "sur une partie des CPU semblait petite : la règle ne s'allumait jamais et le bureau à distance "
            "attendait derrière les compilateurs. Mesurée sur le temps CPU qu'Aegis ordonnance lui-même, "
            "la même compilation est grosse : la règle s'allume.")
    return svg(680, 240, T("The same build is 14% of the machine but most of what Aegis schedules; measured the second way, the rule turns on.", "La même compilation fait 14 % de la machine mais l'essentiel de ce qu'Aegis ordonnance ; mesurée ainsi, la règle s'allume."), b), cap


def d17():  # ranking score
    b = ""
    b += node(16, 40, 170, 50, [T("6 latency measures", "6 mesures de latence")], "nd-lat", sub=T("response time", "temps de réponse"))
    b += node(16, 110, 170, 50, [T("6 throughput measures", "6 mesures de débit")], "nd-bat", sub=T("work done", "travail fait"))
    b += arrow(190, 65, 246, 92) + arrow(190, 135, 246, 108)
    b += node(250, 66, 196, 68, [T("each one ÷ EEVDF", "chacune ÷ EEVDF")], sub=T("capped at ×10 either way", "plafonnée à ×10 (±)"))
    b += arrow(446, 100, 472, 100)
    b += node(474, 66, 190, 68, [T("geometric mean", "moyenne géométrique")], sub=T("of the 12 ratios = score", "des 12 rapports = score"))
    b += lines(16, 192, [T("Score 2 = twice as good as EEVDF on average (half the latency or twice the work).", "Score 2 = deux fois mieux qu'EEVDF en moyenne (moitié moins d'attente ou deux fois plus de travail)."), T("EEVDF = 1 by definition.", "EEVDF = 1 par définition.")], "nd-s")
    cap = T("<b>How the ranking is built.</b> A geometric mean rewards being good everywhere: a huge gain on one "
            "measure cannot hide a loss on another, and the ×10 cap stops one latency tail from deciding alone. "
            "<b>1% low</b> (games): the frame rate of the slowest 1% of frames, the stutters you feel.",
            "<b>Comment le classement est calculé.</b> Une moyenne géométrique récompense le fait d'être bon partout : "
            "un énorme gain sur une mesure ne cache pas une perte sur une autre, et le plafond ×10 empêche une "
            "seule latence extrême de tout décider. <b>1 % low</b> (jeux) : la fréquence d'images des 1 % d'images "
            "les plus lentes, les saccades qu'on ressent.")
    return svg(680, 220, T("12 measures, each divided by EEVDF and capped at ten, combined by geometric mean into one score.", "12 mesures, chacune divisée par EEVDF et plafonnée à dix, combinées par moyenne géométrique en un score."), b), cap


def d16():  # EEVDF tuned four ways
    b = node(262, 84, 156, 56, [T("stock EEVDF", "EEVDF d'origine")], sub=T("no new code", "aucun nouveau code"))
    knobs = [
        (16, 30, "SCHED_BATCH", T("on the hogs: no effect", "sur les tâches lourdes : sans effet"), "b"),
        (16, 150, "nice 19", T("on the hogs: helps, not reliably", "sur les tâches lourdes : pas fiable"), "b"),
        (448, 30, "eevdf-tune", T("Aegis's classes as settings", "les classes d'Aegis en réglages"), "a"),
        (448, 150, T("plain, as installed", "tel qu'installé"), T("the reference", "la référence"), ""),
    ]
    for x, y, t1, t2, k in knobs:
        b += node(x, y, 216, 46, [t1], sub=t2)
        cx = x + 216 if x < 250 else x
        cy = y + 23
        b += line(cx, cy, 262 if x < 250 else 418, 112, "nd-lnm")
    b += text(340, 216, T("Best tuning (eevdf-tune) during a kernel build: still 27× slower to answer than Aegis", "Meilleur réglage (eevdf-tune) pendant une compilation du noyau : encore 27× plus lent à répondre qu'Aegis"), "nd-tbad", "middle")
    cap = T("<b>Could you get Aegis's gains by tuning Linux's own scheduler?</b> Four ways were measured: "
            "as installed, the batch policy, the lowest priority (nice 19), and eevdf-tune, which applies "
            "Aegis's task classes through those standard settings. Settings help on simple mixes, not on a real build.",
            "<b>Peut-on obtenir les gains d'Aegis en réglant l'ordonnanceur de Linux ?</b> Quatre façons ont été "
            "mesurées : tel qu'installé, la politique batch, la priorité la plus basse (nice 19) et eevdf-tune, qui "
            "applique les classes d'Aegis avec ces réglages standard. Les réglages aident sur des mélanges simples, "
            "pas sur une vraie compilation.")
    return svg(680, 230, T("Stock EEVDF with three tunings around it; the best still trails Aegis 27 times during a kernel build.", "EEVDF d'origine avec trois réglages autour ; le meilleur reste 27 fois derrière Aegis pendant une compilation."), b), cap


def d15():  # sched_ext hop vs in-kernel
    b = text(16, 26, T("What happens when a task wakes up:", "Ce qui se passe quand une tâche se réveille :"), "nd-s")
    # path A
    b += text(16, 70, T("via sched_ext", "via sched_ext"), "nd-b")
    xs = [120, 258, 396, 534]
    labA = [T("Linux core", "cœur de Linux"), T("sched_ext layer", "couche sched_ext"), T("Aegis BPF program", "programme BPF Aegis"), T("queues → CPU", "files → CPU")]
    for i, x in enumerate(xs):
        b += node(x, 48, 130, 38, [labA[i]], "nd-lat" if i == 2 else "nd-box")
        if i:
            b += arrow(xs[i - 1] + 130, 67, x - 2, 67)
    b += text(392, 104, T("two extra hops on every decision", "deux étapes de plus à chaque décision"), "nd-tbad", "middle")
    # path B
    b += text(16, 160, T("in the kernel", "dans le noyau"), "nd-b")
    b += node(120, 138, 130, 38, [T("Linux core", "cœur de Linux")])
    b += node(258, 138, 268, 38, [T("EEVDF + Aegis rules (patch)", "EEVDF + règles Aegis (patch)")], "nd-lat")
    b += node(534, 138, 130, 38, [T("CPU", "CPU")])
    b += arrow(250, 157, 256, 157) + arrow(526, 157, 532, 157)
    b += text(387, 196, T("same decisions, no detour", "mêmes décisions, sans détour"), "nd-ta", "middle")
    cap = T("<b>sched_ext</b> lets a scheduler be loaded without rebuilding the kernel, but every decision "
            "goes through an extra layer and a BPF program. That detour costs about 4% of client/server "
            "throughput. Written straight into the kernel's scheduler, the same rules cost 0.6 to 1.4%.",
            "<b>sched_ext</b> permet de charger un ordonnanceur sans recompiler le noyau, mais chaque décision "
            "passe par une couche de plus et un programme BPF. Ce détour coûte environ 4 % de débit "
            "client/serveur. Écrites directement dans l'ordonnanceur du noyau, les mêmes règles coûtent 0,6 à 1,4 %.")
    return svg(680, 210, T("Via sched_ext a wakeup goes through two extra steps; in the kernel the Aegis rules sit inside EEVDF.", "Via sched_ext un réveil passe par deux étapes de plus ; dans le noyau les règles d'Aegis sont dans EEVDF."), b), cap


def d14():  # three ways to run the policy
    b = rect(16, 34, 648, 70, "nd-band", 6) + text(28, 52, T("user space (ordinary programs)", "espace utilisateur (programmes ordinaires)"), "nd-s")
    b += rect(16, 112, 648, 82, "nd-band", 6) + text(28, 130, T("kernel", "noyau"), "nd-s")
    cols = [
        (40, T("Aegis + sched_ext", "Aegis + sched_ext"), T("loader", "chargeur"), T("BPF scheduler", "ordonnanceur BPF"), T("any kernel ≥ 6.12", "tout noyau ≥ 6.12")),
        (256, "eevdf-tune", T("classifier", "classifieur"), T("stock EEVDF + settings", "EEVDF + réglages"), T("no BPF at all", "aucun BPF")),
        (472, "linux-aegis", "—", T("EEVDF with Aegis rules", "EEVDF avec règles Aegis"), T("a kernel to install", "un noyau à installer")),
    ]
    for x, title, up, down, note in cols:
        b += text(x + 84, 24, title, "nd-b", "middle")
        if up != "—":
            b += node(x, 60, 168, 32, [up])
            b += arrow(x + 84, 92, x + 84, 136, "a")
        b += node(x, 138, 168, 36, [down], "nd-lat")
        b += text(x + 84, 188, note, "nd-s", "middle")
    b += text(340, 216, T("eevdf-tune misses tasks that end before they are classified (the compilers of a build)", "eevdf-tune rate les tâches qui finissent avant d'être classées (les compilateurs d'une compilation)"), "nd-tbad", "middle")
    cap = T("<b>Three ways to run the same idea.</b> The portable bundle tests the first on any distribution. "
            "eevdf-tune keeps Linux's scheduler and only adjusts settings from outside; the kernel version "
            "puts the rules inside, where even very short tasks are handled.",
            "<b>Trois façons de faire tourner la même idée.</b> Le bundle portable teste la première sur n'importe "
            "quelle distribution. eevdf-tune garde l'ordonnanceur de Linux et règle seulement des paramètres de "
            "l'extérieur ; la version noyau met les règles dedans, où même les tâches très courtes sont prises en charge.")
    return svg(680, 228, T("Three deliveries: BPF scheduler loaded through sched_ext, stock EEVDF tuned from user space, or a patched kernel.", "Trois formes : ordonnanceur BPF via sched_ext, EEVDF réglé depuis l'espace utilisateur, ou noyau patché."), b), cap


def d13():  # server: told vs inferred
    b = node(250, 88, 180, 54, [T("one machine", "une machine")], sub=T("API + batch jobs", "API + tâches de fond"))
    b += node(16, 30, 200, 50, [T("API requests", "requêtes de l'API")], "nd-lat", sub=T("must answer in < 1 ms", "réponse en < 1 ms"))
    b += node(16, 150, 200, 50, [T("batch jobs", "tâches de fond")], "nd-bat", sub=T("only throughput matters", "seul le débit compte"))
    b += arrow(216, 55, 248, 100) + arrow(216, 175, 248, 130)
    b += node(464, 30, 200, 50, ["scx_layered"], sub=T("told by a config file", "informé par un fichier"))
    b += node(464, 150, 200, 50, ["Aegis"], "nd-lat", sub=T("infers it from behaviour", "le déduit du comportement"))
    b += line(430, 105, 464, 55, "nd-lnm") + line(430, 125, 464, 175, "nd-lnm")
    b += text(340, 222, T("Who is the API? Both put it first; only Aegis needs no configuration.", "Qui est l'API ? Les deux la servent d'abord ; seul Aegis n'a besoin d'aucune configuration."), "nd-s", "middle")
    cap = T("<b>The server case.</b> An API that must answer within 1 ms shares the machine with batch work. "
            "scx_layered is told which group of processes is the API; Aegis watches how threads behave "
            "(short bursts, frequent sleeps) and puts them first on its own.",
            "<b>Le cas serveur.</b> Une API qui doit répondre en moins de 1 ms partage la machine avec des "
            "tâches de fond. On dit à scx_layered quel groupe de processus est l'API ; Aegis observe le "
            "comportement des threads (calculs courts, sommeils fréquents) et les sert d'abord tout seul.")
    return svg(680, 234, T("API and batch work share a machine; scx_layered is told which is which, Aegis infers it.", "API et tâches de fond partagent une machine ; on le dit à scx_layered, Aegis le déduit."), b), cap


def d12():  # nice weights
    b = text(16, 26, T("CPU weight of a nice 19 task, relative to a normal (nice 0) task:", "Poids CPU d'une tâche nice 19, par rapport à une tâche normale (nice 0) :"), "nd-s")
    X, Wd = 250, 360
    rows = [(T("Linux (kernel table)", "Linux (table du noyau)"), 1.46, "nd-bat", "1.46%" if LANG == "en" else "1,46 %"),
            (T("sched_ext, before", "sched_ext, avant"), 1.0, "nd-unk", T("1% (rounded down)", "1 % (arrondi en dessous)")),
            (T("Aegis now", "Aegis maintenant"), 1.46, "nd-lat", T("1.46%, exact", "1,46 %, exact"))]
    for i, (lab, v, cls, vl) in enumerate(rows):
        y = 50 + i * 46
        b += text(16, y + 18, lab, "nd-b")
        b += rect(X, y, Wd, 26, "nd-box", 4) + rect(X, y, v / 2 * Wd, 26, cls, 4)
        b += text(X + v / 2 * Wd + 10, y + 18, vl, "nd-t")
    b += text(X, 200, T("(scale: 0 to 2% of a normal task)", "(échelle : 0 à 2 % d'une tâche normale)"), "nd-s")
    cap = T("<b>nice</b> sets how much CPU a task gets when the machine is busy. sched_ext counts weights in "
            "whole numbers, so nice 19's 1.46 became 1: those tasks got a third less than the kernel promises. "
            "Aegis now keeps the exact kernel weight.",
            "<b>nice</b> règle la part de CPU qu'une tâche reçoit quand la machine est occupée. sched_ext compte "
            "les poids en nombres entiers : le 1,46 de nice 19 devenait 1, soit un tiers de moins que ce que "
            "promet le noyau. Aegis garde maintenant le poids exact du noyau.")
    return svg(680, 214, T("A nice 19 task weighs 1.46% of a normal task in Linux; sched_ext rounded it to 1%; Aegis now keeps 1.46%.", "Une tâche nice 19 pèse 1,46 % d'une tâche normale sous Linux ; sched_ext arrondissait à 1 % ; Aegis garde 1,46 %."), b), cap


def d11():  # churn gate flow
    b = node(16, 80, 150, 50, [T("a new task", "une nouvelle tâche")], "nd-unk", sub=T("wakes up", "se réveille"))
    b += arrow(166, 105, 196, 105)
    b += node(198, 66, 196, 78, [T("new tasks > 15% of", "nouvelles tâches > 15 %"), T("the machine for 1 s?", "de la machine pendant 1 s ?")], sub=T("(a build is starting)", "(une compilation démarre)"))
    b += arrow(296, 144, 296, 176) + text(304, 166, T("no", "non"), "nd-s")
    b += node(198, 178, 196, 36, [T("head of the queue", "tête de file")], "nd-lat")
    b += arrow(394, 105, 424, 105) + text(400, 98, T("yes", "oui"), "nd-s")
    b += node(426, 66, 238, 78, [T("has it computed", "a-t-elle calculé"), T("5 ms in a row?", "5 ms d'affilée ?")])
    b += arrow(545, 66, 545, 34) + text(552, 52, T("yes", "oui"), "nd-s")
    b += node(426, 0, 238, 34, [T("ordinary queue, no privilege", "file normale, sans passe-droit")], "nd-bat")
    b += arrow(545, 144, 545, 176) + text(552, 166, T("no", "non"), "nd-s")
    b += node(426, 178, 238, 36, [T("head of the queue", "tête de file")], "nd-lat")
    cap = T("<b>The fix as a rule.</b> New tasks are served first for their first 300 ms, which is right for a "
            "window that just opened. When a stream of them floods the machine, only those that compute for long "
            "lose the privilege, so long-running work gets its share again.",
            "<b>La correction sous forme de règle.</b> Les nouvelles tâches sont servies d'abord pendant leurs "
            "300 premières ms, ce qui est juste pour une fenêtre qui vient de s'ouvrir. Quand un flot d'entre elles "
            "inonde la machine, seules celles qui calculent longtemps perdent ce passe-droit : les tâches longues "
            "retrouvent leur part.")
    b = f'<g transform="translate(0,8)">{b}</g>'
    return svg(680, 230, T("Decision: if new tasks exceed 15% of the machine for a second, those that compute 5 ms in a row go to the ordinary queue.", "Décision : si les nouvelles tâches dépassent 15 % de la machine pendant une seconde, celles qui calculent 5 ms d'affilée vont dans la file normale."), b), cap


def d10():  # short-lived tasks always unknown
    x0, sc = 150, 330  # px per s, 0..1.5 s
    b = ""
    for t, lab in ((0, "0"), (0.5, "0.5 s" if LANG == "en" else "0,5 s"), (1, "1 s"), (1.5, "1.5 s" if LANG == "en" else "1,5 s")):
        b += line(x0 + t * sc, 30, x0 + t * sc, 176, "nd-lnm") + text(x0 + t * sc, 194, lab, "nd-s", "middle")
    b += lines(16, 50, [T("new tasks", "nouvelles"), T("(50 ms each)", "(50 ms chacune)")], "nd-b")
    for i in range(30):
        x = x0 + i * 0.05 * sc
        b += rect(x + 1, 36 + (i % 3) * 14, 0.05 * sc - 2, 11, "nd-unk", 2)
    b += text(x0 + 0.75 * sc, 96, T("each one dies before 300 ms, so it is always “unknown” and served first", "chacune meurt avant 300 ms : toujours « inconnue », donc servie d'abord"), "nd-s", "middle")
    b += lines(16, 136, [T("long task", "tâche longue")], "nd-b")
    for i in range(15):
        x = x0 + i * 0.1 * sc
        b += rect(x, 124, 0.009 * sc, 22, "nd-bat", 1)
        b += rect(x + 0.01 * sc, 128, 0.088 * sc, 14, "nd-wait", 2)
    b += text(x0 + 0.75 * sc, 166, T("waits almost all the time: 9% of its fair share", "attend presque tout le temps : 9 % de sa juste part"), "nd-tbad", "middle")
    cap = T("<b>Why a build starved long tasks.</b> Aegis cannot know a brand-new task, so for 300 ms it "
            "gives it the benefit of the doubt and serves it first. A build starts compilers that each live "
            "about 50 ms: the doubt never ends, and a long-running task waits behind an endless line.",
            "<b>Pourquoi une compilation affamait les tâches longues.</b> Aegis ne connaît pas une tâche toute "
            "neuve : pendant 300 ms, il lui accorde le bénéfice du doute et la sert d'abord. Une compilation "
            "lance des compilateurs qui vivent chacun environ 50 ms : le doute ne finit jamais, et une tâche "
            "longue attend derrière une file sans fin.")
    return svg(680, 204, T("A stream of 50 ms tasks, each always unknown and served first, leaves a long task waiting.", "Un flot de tâches de 50 ms, toujours inconnues et servies d'abord, laisse une tâche longue attendre."), b), cap


def d9():  # nested cgroups
    b = node(270, 10, 140, 34, [T("the machine", "la machine")])
    b += node(110, 76, 170, 40, [T("slice A", "groupe A")], sub="50%" if LANG == "en" else "50 %")
    b += node(400, 76, 170, 40, [T("slice B", "groupe B")], sub="50%" if LANG == "en" else "50 %")
    b += line(340, 44, 195, 76) + line(340, 44, 485, 76)
    b += node(30, 150, 150, 40, [T("A1: 1 task", "A1 : 1 tâche")], "nd-lat", sub="50% × 50% = 25%" if LANG == "en" else "50 % × 50 % = 25 %")
    b += node(210, 150, 150, 40, [T("A2: 4 tasks", "A2 : 4 tâches")], "nd-lat", sub="50% × 50% = 25%" if LANG == "en" else "50 % × 50 % = 25 %")
    b += line(195, 116, 105, 150) + line(195, 116, 285, 150)
    b += node(400, 150, 170, 40, [T("B: 2 tasks", "B : 2 tâches")], "nd-bat", sub="50%" if LANG == "en" else "50 %")
    b += line(485, 116, 485, 150)
    b += text(340, 222, T("Shares multiply level by level, whatever the number of tasks inside each group.", "Les parts se multiplient niveau par niveau, quel que soit le nombre de tâches dans chaque groupe."), "nd-s", "middle")
    cap = T("<b>cgroups</b> are how Linux (and systemd) groups processes to share the machine: each group "
            "gets its weight's share among its active siblings. With groups inside groups the shares multiply. "
            "Schedulers that look at one level only give A2 more because it has more tasks.",
            "<b>Les cgroups</b> sont la façon dont Linux (et systemd) regroupe les processus pour partager la machine : "
            "chaque groupe reçoit sa part selon son poids parmi ses voisins actifs. Avec des groupes dans des groupes, "
            "les parts se multiplient. Un ordonnanceur qui ne regarde qu'un niveau donne plus à A2 parce qu'il a plus de tâches.")
    return svg(680, 234, T("Group tree: A and B get 50% each, A1 and A2 get 25% each whatever their task counts.", "Arbre de groupes : A et B ont 50 % chacun, A1 et A2 25 % chacun quel que soit leur nombre de tâches."), b), cap


def d8():  # fairness flaw: 90% computer looks interactive
    x0, sc = 170, 48  # px per 10 ms
    b = text(16, 26, T("Two tasks share one CPU. Fair: 50% each.", "Deux tâches se partagent un CPU. Équitable : 50 % chacune."), "nd-s")
    b += lines(16, 58, [T("task A", "tâche A"), T("computes 90%,", "calcule 90 %,"), T("sleeps very often", "dort très souvent")], "nd-b", dy=15)
    for i in range(10):
        b += rect(x0 + i * sc, 44, sc * 0.9, 24, "nd-lat", 2)
    b += text(x0 + 5 * sc, 88, T("it wakes up so often that it looks interactive → served first", "elle se réveille si souvent qu'elle a l'air interactive → servie d'abord"), "nd-ta", "middle")
    b += lines(16, 120, [T("task B", "tâche B"), T("computes 100%", "calcule 100 %")], "nd-b", dy=15)
    for i in range(10):
        b += rect(x0 + i * sc, 108, sc * 0.2, 24, "nd-bat", 2) + rect(x0 + i * sc + sc * 0.2, 112, sc * 0.75, 16, "nd-wait", 2)
    b += text(x0 + 5 * sc, 152, T("gets the gaps: 18% instead of 50%", "ne reçoit que les trous : 18 % au lieu de 50 %"), "nd-tbad", "middle")
    b += text(16, 190, T("--lat-cpu-cap 800: a task that computes more than 80% of its time loses the “served first” privilege.", "--lat-cpu-cap 800 : une tâche qui calcule plus de 80 % de son temps perd le passe-droit « servie d'abord »."), "nd-s")
    cap = T("<b>The fairness check</b> compares, every 100 ms, the CPU time each task really got with its fair share. "
            "It found one flaw: Aegis judges interactivity by how often a task wakes up, and a task that sleeps "
            "for a moment between long computations fooled it.",
            "<b>La mesure d'équité</b> compare, toutes les 100 ms, le temps CPU que chaque tâche a vraiment reçu avec sa "
            "juste part. Elle a trouvé un défaut : Aegis juge l'interactivité à la fréquence des réveils, et une tâche "
            "qui dort un instant entre de longs calculs le trompait.")
    return svg(680, 204, T("Task A computes 90% but wakes often, so it is served first and task B gets 18% instead of 50%.", "La tâche A calcule 90 % mais se réveille souvent : servie d'abord, la tâche B ne reçoit que 18 % au lieu de 50 %."), b), cap


def d7():  # lock held by a background thread
    b = node(16, 70, 160, 54, [T("request thread", "thread de requête")], "nd-lat", sub=T("urgent, 1 ms target", "urgent, objectif 1 ms"))
    b += arrow(176, 97, 238, 97, "b") + text(207, 88, T("waits for", "attend"), "nd-s", "middle")
    b += node(240, 74, 100, 46, [T("lock", "verrou")])
    b += arrow(420, 97, 342, 97) + text(381, 88, T("holds", "tient"), "nd-s", "middle")
    b += node(422, 70, 140, 54, [T("background thread", "thread de fond")], "nd-bat", sub=T("low priority", "basse priorité"))
    b += arrow(492, 124, 492, 156, "b") + text(500, 146, T("waits behind", "attend derrière"), "nd-s")
    for i in range(8):
        b += rect(380 + i * 30, 160, 26, 26, "nd-bat", 3)
    b += text(500, 204, T("48 CPU-bound tasks", "48 tâches de calcul"), "nd-s", "middle")
    b += text(16, 30, T("The urgent request is stuck behind the least urgent work in the machine:", "La requête urgente est bloquée derrière le travail le moins urgent de la machine :"), "nd-s")
    cap = T("<b>Priority inversion.</b> The scheduler serves the urgent request first, but the request needs a lock "
            "that a low-priority thread holds, and that thread waits behind every CPU-bound task. Later measurements "
            "showed the lock holder was already running in 96% of the waits: the limit is the lock itself.",
            "<b>Inversion de priorité.</b> L'ordonnanceur sert la requête urgente d'abord, mais elle a besoin d'un "
            "verrou tenu par un thread de basse priorité, qui attend derrière toutes les tâches de calcul. Des mesures "
            "plus tard ont montré que ce thread tournait déjà dans 96 % des attentes : la limite, c'est le verrou lui-même.")
    return svg(680, 214, T("A request waits for a lock held by a background thread, which waits behind 48 CPU-bound tasks.", "Une requête attend un verrou tenu par un thread de fond, qui attend derrière 48 tâches de calcul."), b), cap


def d6():  # game vs 48 hogs on one CPU
    x0, sc = 120, 27  # px per ms, 0..20 ms
    b = text(16, 24, T("One CPU over one frame (16.7 ms at 60 FPS); 48 background tasks share the 24 CPUs with the game.", "Un CPU pendant une image (16,7 ms à 60 FPS) ; 48 tâches de fond partagent les 24 CPU avec le jeu."), "nd-s")
    b += line(x0 + 16.7 * sc, 34, x0 + 16.7 * sc, 168, "nd-lnb") + text(x0 + 16.7 * sc, 184, T("frame due", "image attendue"), "nd-tbad", "middle")
    b += text(16, 70, "EEVDF", "nd-te")
    segs = [(0, 2, "g"), (2, 5, "h"), (5, 8, "h"), (8, 10, "g"), (10, 13, "h"), (13, 16, "h"), (16, 18, "g")]
    for a, z, k in segs:
        b += rect(x0 + a * sc + 1, 52, (z - a) * sc - 2, 28, "nd-lat" if k == "g" else "nd-bat", 3)
    b += rect(x0 + 2 * sc, 86, 6 * sc, 12, "nd-wait", 2) + text(x0 + 5 * sc, 112, T("game waits its turn", "le jeu attend son tour"), "nd-tbad", "middle")
    b += text(16, 148, "Aegis", "nd-ta")
    segs = [(0, 6, "g"), (6, 9, "h"), (9, 15, "g"), (15, 20, "h")]
    for a, z, k in segs:
        b += rect(x0 + a * sc + 1, 130, (z - a) * sc - 2, 28, "nd-lat" if k == "g" else "nd-bat", 3)
    b += text(x0 + 3 * sc, 149, T("game", "jeu"), "nd-t", "middle") + text(x0 + 7.5 * sc, 149, T("bg", "fond"), "nd-s", "middle")
    b += swatch(470, 210, "nd-lat", T("game threads", "threads du jeu")) + swatch(590, 210, "nd-bat", T("background", "fond"))
    cap = T("<b>Equal turns vs. priority to the game.</b> EEVDF gives the game the same turns as each background task, "
            "so a frame's work is spread out and arrives late. Aegis runs the game whenever it is ready and gives the "
            "background tasks the gaps: they lose 23–31% of their work, the game keeps its unloaded frame rate.",
            "<b>Tours égaux ou priorité au jeu.</b> EEVDF donne au jeu les mêmes tours qu'à chaque tâche de fond : le "
            "travail d'une image s'étale et arrive en retard. Aegis fait tourner le jeu dès qu'il est prêt et laisse les "
            "trous aux tâches de fond : elles perdent 23 à 31 % de leur travail, le jeu garde sa fréquence à vide.")
    return svg(680, 222, T("One CPU over a frame: under EEVDF the game waits its turn and misses the frame; under Aegis it runs first.", "Un CPU pendant une image : sous EEVDF le jeu attend son tour et rate l'image ; sous Aegis il passe d'abord."), b), cap


def d5():  # Steam Deck render thread
    x0, sc = 150, 26
    b = text(16, 24, T("One CPU of the Steam Deck while the game prepares a frame:", "Un CPU du Steam Deck pendant que le jeu prépare une image :"), "nd-s")
    b += line(x0 + 16.7 * sc, 32, x0 + 16.7 * sc, 168, "nd-lnb") + text(x0 + 16.7 * sc, 184, T("frame due", "image attendue"), "nd-tbad", "middle")
    b += lines(16, 62, [T("default", "par défaut"), T("render = “compute”", "rendu = « calcul »")], "nd-b")
    segs = [(0, 3, "r"), (3, 5, "w"), (5, 8, "r"), (8, 10, "w"), (10, 12, "r"), (12, 14, "w"), (14, 17, "r"), (17, 19.5, "r")]
    for a, z, k in segs:
        b += rect(x0 + a * sc + 1, 48, (z - a) * sc - 2, 28, "nd-bat" if k == "r" else "nd-lat", 3)
    b += text(x0 + 9 * sc, 98, T("short worker threads keep preempting the render thread: the frame is late", "les threads courts interrompent sans cesse le rendu : l'image est en retard"), "nd-tbad", "middle")
    b += lines(16, 140, ["--gpu-fg-gfx", T("render = latency", "rendu = pressé")], "nd-b")
    b += rect(x0 + 1, 126, 14 * sc - 2, 28, "nd-lat", 3) + text(x0 + 7 * sc, 145, T("render thread", "thread de rendu"), "nd-t", "middle")
    b += rect(x0 + 14 * sc + 1, 126, 2.5 * sc, 28, "nd-lat", 3) + rect(x0 + 16.8 * sc, 126, 2.6 * sc, 28, "nd-bat", 3)
    b += swatch(16, 210, "nd-bat", T("served after (compute class)", "servi après (classe calcul)")) + swatch(260, 210, "nd-lat", T("served first (latency class)", "servi d'abord (classe pressée)"))
    cap = T("<b>A misclassified thread.</b> A game's render thread is busy most of the time, so Aegis took it for "
            "computation and let the workers it feeds cut in. --gpu-fg-gfx marks processes that hold the GPU and "
            "load a graphics library (Vulkan, OpenGL) as latency work: +18% FPS against EEVDF under load.",
            "<b>Un thread mal classé.</b> Le thread de rendu d'un jeu est occupé presque tout le temps : Aegis le "
            "prenait pour du calcul et laissait passer devant les threads qu'il alimente. --gpu-fg-gfx classe en "
            "« pressé » les processus qui tiennent le GPU et chargent une bibliothèque graphique (Vulkan, OpenGL) : "
            "+18 % d'images par seconde face à EEVDF sous charge.")
    return svg(680, 222, T("By default the render thread is chopped by short workers and the frame is late; with --gpu-fg-gfx it runs first.", "Par défaut le thread de rendu est haché par des threads courts et l'image est en retard ; avec --gpu-fg-gfx il passe d'abord."), b), cap


def d4():  # classifier + gpu-fg override
    b = node(16, 80, 150, 54, [T("every thread", "chaque thread")], sub=T("of every process", "de chaque processus"))
    b += arrow(166, 107, 206, 107)
    b += node(208, 66, 200, 82, [T("classifier", "classifieur")], sub=T("watches bursts and sleeps", "observe calculs et sommeils"))
    b += arrow(408, 90, 470, 54, "a") + arrow(408, 124, 470, 160)
    b += node(472, 30, 192, 46, [T("LAT queue", "file LAT")], "nd-lat", sub=T("served first", "servie d'abord"))
    b += node(472, 138, 192, 46, [T("BATCH queue", "file BATCH")], "nd-bat", sub=T("background", "fond"))
    b += text(440, 206, T("vLLM beside a compile: busy like the compiler → BATCH", "vLLM à côté d'une compilation : occupé comme le compilateur → BATCH"), "nd-tbad", "middle")
    b += node(208, 0, 200, 40, [T("holds a GPU (/dev/nvidia…)", "tient un GPU (/dev/nvidia…)")], "nd-lat")
    b += arrow(408, 20, 470, 40, "a") + text(440, 18, "--gpu-fg", "nd-ta", "middle")
    cap = T("<b>How Aegis sorts threads.</b> It never asks programs what they are: it watches how each thread uses "
            "the CPU. An AI engine that computes hard can look like a compiler and land in the background queue. "
            "--gpu-fg adds one hint: a process holding a GPU is latency work.",
            "<b>Comment Aegis trie les threads.</b> Il ne demande jamais aux programmes ce qu'ils sont : il observe comment "
            "chaque thread utilise le CPU. Un moteur d'IA qui calcule beaucoup peut ressembler à un compilateur et finir "
            "dans la file de fond. --gpu-fg ajoute un indice : un processus qui tient un GPU est du travail pressé.")
    b = f'<g transform="translate(0,8)">{b}</g>'
    return svg(680, 230, T("Threads go through the classifier into LAT or BATCH; --gpu-fg sends GPU-holding processes to LAT.", "Les threads passent par le classifieur vers LAT ou BATCH ; --gpu-fg envoie les processus qui tiennent un GPU vers LAT."), b), cap


def d3():  # local victim vs back to the shared queue
    x0, sc = 210, 20  # px per ms
    b = text(16, 24, T("One CPU. A compile task X is preempted so the game's thread G1 can run; G1 then wakes G2.", "Un CPU. Une tâche de compilation X est interrompue pour laisser passer le thread du jeu G1 ; G1 réveille G2."), "nd-s")
    b += lines(16, 62, [T("“local victim”", "« victime locale »"), T("X stays on this CPU", "X reste sur ce CPU")], "nd-b")
    b += rect(x0, 46, 3 * sc - 2, 28, "nd-bat", 3) + text(x0 + 1.5 * sc, 65, "X", "nd-t", "middle")
    b += rect(x0 + 3 * sc, 46, 2 * sc - 2, 28, "nd-lat", 3) + text(x0 + 4 * sc, 65, "G1", "nd-t", "middle")
    b += rect(x0 + 5 * sc, 46, 14 * sc - 2, 28, "nd-bat", 3) + text(x0 + 12 * sc, 65, T("X again, up to 20 ms", "X à nouveau, jusqu'à 20 ms"), "nd-t", "middle")
    b += rect(x0 + 5 * sc, 80, 14 * sc - 2, 12, "nd-wait", 2) + text(x0 + 12 * sc, 108, T("G2 waits behind X: the game is 12% slower", "G2 attend derrière X : le jeu est 12 % plus lent"), "nd-tbad", "middle")
    b += lines(16, 148, [T("fixed", "corrigé"), T("X goes back to the queue", "X retourne dans la file")], "nd-b")
    b += rect(x0, 132, 3 * sc - 2, 28, "nd-bat", 3) + text(x0 + 1.5 * sc, 151, "X", "nd-t", "middle")
    b += rect(x0 + 3 * sc, 132, 2 * sc - 2, 28, "nd-lat", 3) + text(x0 + 4 * sc, 151, "G1", "nd-t", "middle")
    b += rect(x0 + 5 * sc, 132, 2 * sc - 2, 28, "nd-lat", 3) + text(x0 + 6 * sc, 151, "G2", "nd-t", "middle")
    b += rect(x0 + 7 * sc, 132, 12 * sc - 2, 28, "nd-bat", 3) + text(x0 + 13 * sc, 151, T("X or any task, by turn", "X ou une autre, à son tour"), "nd-t", "middle")
    b += text(x0 + 9 * sc, 186, T("the game's threads follow each other: 12% faster than EEVDF", "les threads du jeu s'enchaînent : 12 % plus rapide qu'EEVDF"), "nd-ta", "middle")
    cap = T("<b>“Lag” preemption</b> lets a game's main thread interrupt CPU-bound work when it has fallen behind. "
            "The detail that mattered is where the interrupted task goes: kept at the front of the same CPU, it "
            "blocked the next game thread; sent back to the ordinary queue, it does not.",
            "<b>La préemption « lag »</b> permet au thread principal d'un jeu d'interrompre une tâche de calcul quand il a "
            "pris du retard. Le détail qui comptait, c'est où va la tâche interrompue : gardée en tête du même CPU, elle "
            "bloquait le thread suivant du jeu ; renvoyée dans la file normale, non.")
    return svg(680, 200, T("Keeping the preempted task on the CPU makes the next game thread wait; returning it to the queue lets the game's threads chain.", "Garder la tâche interrompue sur le CPU fait attendre le thread suivant du jeu ; la renvoyer dans la file laisse les threads du jeu s'enchaîner."), b), cap


def d2():  # where the client/server cost comes from
    b = text(16, 24, T("Client/server throughput, compared with EEVDF (100%):", "Débit client/serveur, comparé à EEVDF (100 %) :"), "nd-s")
    X, sc = 250, 70  # px per percentage point, 95..100
    rows = [("EEVDF", 100, "nd-box", ""),
            (T("sched_ext, no policy", "sched_ext sans politique"), 96.5, "nd-bat", T("−3 to −4: the mechanism", "−3 à −4 : le mécanisme")),
            ("Aegis", 95, "nd-lat", T("−1 to −2 more: Aegis's decisions", "−1 à −2 de plus : les décisions d'Aegis"))]
    for i, (lab, v, cls, note) in enumerate(rows):
        y = 40 + i * 44
        b += text(16, y + 19, lab, "nd-b")
        b += rect(X, y, (v - 94) * sc, 28, cls, 4)
        if note:
            b += text(X + (v - 94) * sc + 10, y + 19, note, "nd-t")
        else:
            b += text(X + (v - 94) * sc - 10, y + 19, "100%" if LANG == "en" else "100 %", "nd-t", "end")
    b += text(X, 186, T("(axis starts at 94%)", "(l'axe commence à 94 %)"), "nd-s")
    b += text(16, 214, T("A scheduler that makes no decision of its own already loses most of the gap: it is the price of sched_ext.", "Un ordonnanceur qui ne décide rien perd déjà l'essentiel de l'écart : c'est le prix de sched_ext."), "nd-s")
    cap = T("<b>Splitting a cost in two.</b> To know whether Aegis's 5% loss comes from its ideas or from the way it is "
            "loaded, the same test ran under a sched_ext scheduler that only forwards tasks. Most of the gap is "
            "already there; Aegis's own choices add 1 to 2 points. The kernel version later removed the first part.",
            "<b>Couper un coût en deux.</b> Pour savoir si la perte de 5 % vient des idées d'Aegis ou de la façon dont il est "
            "chargé, le même test a tourné sous un ordonnanceur sched_ext qui ne fait que transmettre les tâches. "
            "L'essentiel de l'écart est déjà là ; les choix d'Aegis ajoutent 1 à 2 points. La version noyau a ensuite "
            "supprimé la première partie.")
    return svg(680, 226, T("EEVDF 100%, a policy-free sched_ext scheduler about 96.5%, Aegis about 95%: most of the cost is the mechanism.", "EEVDF 100 %, un ordonnanceur sched_ext sans politique environ 96,5 %, Aegis environ 95 % : l'essentiel du coût vient du mécanisme."), b), cap


def d1():  # the 266 µs floor
    x0, sc = 150, 1.7  # px per µs
    b = lines(16, 18, [T("A new task (still “unknown” for its first 300 ms)", "Une nouvelle tâche (encore « inconnue » pendant ses 300 premières ms)"), T("wakes while a CPU-bound task runs:", "se réveille pendant qu'une tâche de calcul tourne :")], "nd-s", dy=15)
    for t in (0, 100, 200, 300):
        b += line(x0 + t * sc, 40, x0 + t * sc, 196, "nd-lnm") + text(x0 + t * sc, 212, f"{t} µs", "nd-s", "middle")
    b += text(16, 72, T("before", "avant"), "nd-b")
    b += rect(x0, 54, 260 * sc, 28, "nd-bat", 3) + text(x0 + 140 * sc, 73, T("CPU-bound task", "tâche de calcul"), "nd-t", "middle")
    b += arrow(x0 + 10 * sc, 40, x0 + 10 * sc, 53, "a")
    b += rect(x0 + 10 * sc, 88, 250 * sc, 12, "nd-wait", 2) + text(x0 + 135 * sc, 116, T("may not preempt: waits for the 250 µs safety timer", "n'a pas le droit d'interrompre : attend le minuteur de secours de 250 µs"), "nd-tbad", "middle")
    b += rect(x0 + 260 * sc, 54, 8 * sc, 28, "nd-latf", 2)
    b += text(16, 152, T("now", "maintenant"), "nd-b")
    b += rect(x0, 134, 10 * sc, 28, "nd-bat", 3) + rect(x0 + 10 * sc, 134, 6 * sc, 28, "nd-latf", 2)
    b += rect(x0 + 17 * sc, 134, 283 * sc, 28, "nd-bat", 3) + text(x0 + 160 * sc, 153, T("CPU-bound task resumes", "la tâche de calcul reprend"), "nd-t", "middle")
    b += text(x0 + 13 * sc, 182, T("↑ preempts at once", "↑ interrompt tout de suite"), "nd-ta")
    cap = T("<b>The floor.</b> For its first 300 ms a task is “unknown”: the classifier has not seen enough of it. "
            "Unknown tasks were not allowed to preempt, so each of their wakeups waited for a safety timer. Letting "
            "them preempt like latency tasks (--preempt-unknown) took the 99th percentile from 267 µs to 9.1 µs.",
            "<b>Le plancher.</b> Pendant ses 300 premières ms, une tâche est « inconnue » : le classifieur ne l'a pas encore "
            "assez vue. Les tâches inconnues n'avaient pas le droit d'interrompre, donc chacun de leurs réveils attendait "
            "un minuteur de secours. Les laisser interrompre comme les tâches pressées (--preempt-unknown) a fait passer "
            "le 99e centile de 267 µs à 9,1 µs.")
    return svg(680, 220, T("Before, an unknown task waited for the 250 µs timer; now it preempts the CPU-bound task at once.", "Avant, une tâche inconnue attendait le minuteur de 250 µs ; maintenant elle interrompt tout de suite la tâche de calcul."), b), cap


DIAGRAMS = {f"news-{n}": f for n, f in (
    (21, d21), (20, d20), (19, d19), (18, d18), (17, d17), (16, d16), (15, d15), (14, d14), (13, d13), (12, d12), (11, d11),
    (10, d10), (9, d9), (8, d8), (7, d7), (6, d6), (5, d5), (4, d4), (3, d3), (2, d2), (1, d1))}

FIG = re.compile(r'<figure class="ndiag" data-nd="[^"]*">.*?</figure>', re.S)
ART = re.compile(r'(<article class="news" id="(news-\d+)"><h3>.*?</h3>\s*<p>.*?</p>)', re.S)


def apply(path, lang):
    global LANG
    LANG = lang
    s = FIG.sub("", path.read_text())
    done = []

    def rep(m):
        f = DIAGRAMS.get(m.group(2))
        if not f:
            return m.group(1)
        sv, cap = f()
        done.append(m.group(2))
        return m.group(1) + f'<figure class="ndiag" data-nd="{m.group(2)}">{sv}<figcaption>{cap}</figcaption></figure>'

    s = ART.sub(rep, s)
    missing = sorted(set(DIAGRAMS) - set(done))
    if missing:
        raise SystemExit(f"{path.name}: no article for {missing}")
    path.write_text(s)
    print(f"{path.name}: {len(done)} diagrams")


if __name__ == "__main__":
    apply(D / "reference-page.html", "en")
    apply(D / "reference-page-fr.html", "fr")
