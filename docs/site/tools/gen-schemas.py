#!/usr/bin/env python3
"""The "Aegis in diagrams" view of the site (src/schemas-en.html, src/schemas-fr.html).

    python3 docs/site/tools/gen-schemas.py && python3 docs/site/build-bilingual.py

One diagram per mechanism, in the paper's order (§2–§6), in plain words, for readers who do not
know scheduling. Ported from the "Aegis en schémas" artifact (2026-12-02) and brought up to date
(ADR 0038 churn gate, linux-aegis on the real machine). Shares the SVG helpers and the .ndiag
styles of tools/news-diagrams.py. build-bilingual.py inserts the view after Home.
Colours: violet = urgent work (LAT queue), grey = background work (BATCH), red = waiting/limits.
"""
import importlib.util
from pathlib import Path

D = Path(__file__).resolve().parent.parent
_spec = importlib.util.spec_from_file_location("nd", D / "tools" / "news-diagrams.py")
nd = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(nd)
rect, text, lines, line, arrow, node, svg, esc = nd.rect, nd.text, nd.lines, nd.line, nd.arrow, nd.node, nd.svg, nd.esc


def T(en, fr):
    return en if nd.LANG == "en" else fr


def fig(svgs, cap):
    return f'<figure class="ndiag">{svgs}<figcaption>{cap}</figcaption></figure>'


def sec(sid, num, title, body):
    return f'<section id="{sid}"><h2>{title}</h2><p class="fine">{num}</p>{body}</section>\n'


# ---- 1. the problem -----------------------------------------------------------------------
def s_problem():
    x0, sc = 120, 100  # px per ms
    b = ""
    for t in (0, 3, 6):
        b += line(x0 + t * sc, 40, x0 + t * sc, 210, "nd-lnm") + text(x0 + t * sc, 228, f"{t} ms" if t else "0", "nd-s", "middle")
    b += text(16, 82, "EEVDF", "nd-te")
    b += rect(x0, 60, 300, 34, "nd-bat", 4) + text(x0 + 150, 82, T("compute A (3 ms slice)", "calcul A (tranche 3 ms)"), "nd-t", "middle")
    b += rect(x0 + 300, 60, 300, 34, "nd-bat", 4) + text(x0 + 450, 82, T("compute B", "calcul B"), "nd-t", "middle")
    b += arrow(170, 28, 170, 57, "a") + text(178, 30, T("the probe wakes up", "la sonde se réveille"), "nd-t")
    b += rect(170, 100, 250, 18, "nd-wait", 3) + text(295, 134, T("waits for the slice to end", "attend la fin de la tranche"), "nd-tbad", "middle")
    b += rect(420, 100, 10, 18, "nd-latf", 2)
    b += text(16, 172, "Aegis", "nd-ta")
    b += rect(x0, 150, 50, 34, "nd-bat", 4) + rect(170, 150, 10, 34, "nd-latf", 2)
    b += rect(180, 150, 540, 34, "nd-bat", 4) + text(450, 172, T("compute A resumes, on the same CPU (cache kept)", "calcul A reprend, sur le même CPU (cache conservé)"), "nd-t", "middle")
    b += text(186, 204, T("Aegis interrupts the computation: the probe runs", "Aegis interrompt le calcul : la sonde passe"), "nd-ta")
    cap = T("The “probe” is a small test program that sleeps 1 ms and then measures how long it waited for its CPU, "
            "beside 48 compute tasks. Worst cases (p99.9): EEVDF 2,011 µs, Aegis about 10 to 15 µs. In normal times "
            "(median) both are good: it all happens in the worst cases. Simplified scale: the probe runs only a few µs.",
            "La «&nbsp;sonde&nbsp;» est un petit programme de test qui dort 1 ms puis mesure combien de temps il a attendu son "
            "CPU, à côté de 48 tâches de calcul. Pires cas (p99,9) : EEVDF 2 011 µs, Aegis ≈ 10 à 15 µs. En temps normal "
            "(médiane), les deux sont bons : c'est dans les pires cas que tout se joue. Échelle simplifiée : la sonde ne tourne que quelques µs.")
    p = T("<p>Under EEVDF, a task that wakes up only jumps ahead of the running task if its fairness accounting allows it. "
          "Otherwise it waits for the other to finish its 3 ms slice, sometimes several slices when there are two compute "
          "tasks per core. Aegis interrupts the compute task right away and lets it through.</p>",
          "<p>Sous EEVDF, une tâche qui se réveille ne passe devant la tâche en cours que si ses calculs d'équité le permettent. "
          "Sinon elle attend que l'autre finisse sa tranche de 3 ms, parfois plusieurs tranches quand il y a deux tâches de "
          "calcul par cœur. Aegis, lui, interrompt tout de suite la tâche de calcul pour la laisser passer.</p>")
    return sec("sc-problem", T("§2 · the problem", "§2 · le problème"),
               T("A task that wakes up waits behind whole slices", "Une tâche réveillée attend derrière des tranches entières"),
               p + fig(svg(760, 240, T("One CPU: under EEVDF the probe waits for the end of the 3 ms slice; under Aegis it interrupts the compute task at once.", "Un CPU : sous EEVDF la sonde attend la fin de la tranche de 3 ms ; sous Aegis elle interrompt tout de suite la tâche de calcul."), b), cap))


# ---- 2. overview --------------------------------------------------------------------------
def s_overview():
    b = rect(10, 10, 740, 104, "nd-band", 8) + text(24, 30, T("ordinary programs (user space)", "applications normales (espace utilisateur)"), "nd-s")
    b += rect(10, 134, 740, 256, "nd-band", 8) + text(24, 154, T("kernel", "noyau"), "nd-s")
    b += rect(210, 34, 340, 66, "nd-box", 6) + text(380, 56, "aegis-sched (Rust)", "nd-b", "middle")
    b += text(380, 76, T("loads the program · sets ~100 parameters", "charge le programme · règle ~100 paramètres"), "nd-s", "middle")
    b += text(380, 92, T("auto background (groups ≥ 32 threads) · statistics", "fond automatique (groupes ≥ 32 threads) · statistiques"), "nd-s", "middle")
    b += arrow(300, 100, 300, 174) + text(294, 128, T("program + parameters", "programme + paramètres"), "nd-s", "end")
    b += arrow(380, 100, 380, 174) + text(386, 128, T("cpu_bound labels", "étiquettes cpu_bound"), "nd-s")
    b += arrow(470, 174, 470, 100) + text(476, 150, T("counters", "compteurs"), "nd-s")
    b += rect(210, 176, 340, 96, "nd-lat", 6) + text(380, 198, T("Aegis BPF program", "programme BPF Aegis"), "nd-b", "middle")
    b += text(232, 224, "select_cpu", "nd-m") + text(326, 224, "enqueue", "nd-m") + text(404, 224, "dispatch", "nd-m")
    b += text(232, 246, "running · stopping · quiescent", "nd-m")
    b += text(380, 264, T("called by the kernel: observe → classify → decide", "appelé par le noyau : observe → classe → décide"), "nd-s", "middle")
    b += rect(250, 300, 120, 30, "nd-lat", 4) + text(310, 320, T("LAT queue", "file LAT"), "nd-t", "middle")
    b += rect(390, 300, 120, 30, "nd-bat", 4) + text(450, 320, T("BATCH queues", "files BATCH"), "nd-t", "middle")
    b += arrow(310, 272, 310, 298) + arrow(450, 272, 450, 298)
    for x, w, lab in ((230, 70, "CPU 0"), (310, 70, "CPU 1"), (420, 80, "CPU 23")):
        b += rect(x, 350, w, 28, "nd-box", 4) + text(x + w / 2, 368, lab, "nd-m", "middle")
    b += text(400, 368, "…", "nd-t", "middle") + arrow(380, 330, 380, 348)
    b += text(512, 368, T("each CPU runs its local queue", "chaque CPU vide sa file locale"), "nd-s")
    b += rect(580, 176, 156, 96, "nd-box", 6) + text(658, 198, "EEVDF", "nd-te", "middle")
    b += text(658, 216, T("(the default scheduler)", "(ordonnanceur par défaut)"), "nd-s", "middle")
    b += text(658, 240, T("partial mode: runs", "mode partiel : passe"), "nd-s", "middle") + text(658, 256, T("before Aegis", "avant Aegis"), "nd-s", "middle")
    b += line(550, 214, 578, 214, "nd-lnm")
    b += lines(650, 296, [T("watchdog: a ready task", "chien de garde : une tâche"), T("waits > 5 s → Aegis is", "prête attend > 5 s → Aegis"), T("removed, back to EEVDF", "est retiré, retour à EEVDF")], "nd-tbad", "middle")
    cap = T("<b>Partial</b> mode: Aegis only runs the tasks it is given (in the tests, the measurement and its compute tasks); "
            "the rest of the machine stays under EEVDF, which goes first. <b>Switch-all</b> mode: Aegis runs the whole machine. "
            "In 432 switch-all tests the watchdog never fired.",
            "Mode <b>partiel</b> : Aegis ne gère que les tâches qu'on lui confie (dans les tests, la mesure et ses tâches de calcul) ; "
            "tout le reste de la machine reste sous EEVDF, qui passe en priorité. Mode <b>switch-all</b> : Aegis gère toute la "
            "machine. En 432 tests switch-all, le chien de garde ne s'est jamais déclenché.")
    p = T("<p>Aegis has two parts. The BPF program runs inside the kernel and makes every decision, at every wakeup, without "
          "going through an ordinary program (far too slow). The Rust program runs like any application: it installs the BPF "
          "program, sets its parameters, spots large groups of threads and reads the statistics. If anything goes wrong, "
          "sched_ext removes Aegis and Linux goes back to EEVDF on its own.</p>",
          "<p>Aegis a deux morceaux. Le programme BPF tourne dans le noyau et prend toutes les décisions, à chaque réveil, sans "
          "repasser par un programme normal (trop lent). Le programme Rust tourne comme une application ordinaire : il installe "
          "le programme BPF, règle ses paramètres, repère les grands groupes de threads et lit les statistiques. Si quelque chose "
          "se passe mal, sched_ext retire Aegis et Linux revient tout seul à EEVDF.</p>")
    return sec("sc-overview", T("§2–§3 · architecture", "§2–§3 · architecture"), T("Who does what", "Qui fait quoi"),
               p + fig(svg(760, 400, T("aegis-sched loads the BPF program, which sorts tasks into LAT and BATCH queues feeding each CPU; a watchdog falls back to EEVDF.", "aegis-sched charge le programme BPF, qui range les tâches dans les files LAT et BATCH puis vers chaque CPU ; un chien de garde revient à EEVDF."), b), cap))


# ---- 3. observe ---------------------------------------------------------------------------
def s_observe():
    b = ""
    for x, y, t1, t2 in ((30, 40, T("waits for a CPU", "attend un CPU"), "runnable"), (290, 40, T("runs", "tourne"), "running"), (160, 190, T("sleeps", "dort"), "quiescent")):
        b += rect(x, y, 150, 50, "nd-box", 25) + text(x + 75, y + 22, t1, "nd-b", "middle") + text(x + 75, y + 40, t2, "nd-m", "middle")
    b += arrow(180, 56, 288, 56) + text(234, 48, T("gets the CPU", "prend le CPU"), "nd-s", "middle")
    b += arrow(290, 78, 182, 78) + text(236, 100, T("preempted / slice over", "interrompue / tranche finie"), "nd-s", "middle")
    b += arrow(350, 90, 280, 188) + text(330, 150, T("waits for a click, the disk…", "attend un clic, le disque…"), "nd-s")
    b += arrow(190, 188, 110, 92) + text(40, 150, T("wakes up (counted)", "réveil (compté)"), "nd-s")
    b += rect(480, 24, 260, 168, "nd-box", 6) + text(496, 46, T("Per 100 ms window", "Par fenêtre de 100 ms"), "nd-b")
    rows = [(72, T("① share of time on the CPU", "① part du temps sur le CPU"), "nd-t"), (96, T("② wakeups per second", "② réveils par seconde"), "nd-t"),
            (120, T("③ average burst length", "③ durée moyenne des bursts"), "nd-t"), (138, T("(CPU time between two blocks)", "(temps CPU entre deux blocages)"), "nd-s"),
            (162, T("④ share of sleep in D state", "④ part du sommeil en état D"), "nd-t"), (180, T("(waiting for the disk)", "(à attendre le disque)"), "nd-s")]
    for y, s, c in rows:
        b += text(496 if c == "nd-t" else 512, y, s, c)
    b += rect(480, 222, 260, 44, "nd-lat", 6) + text(610, 249, T("smoothed averages → classifier", "moyennes lissées → classifieur"), "nd-t", "middle")
    b += arrow(610, 192, 610, 220)
    cap = T("Each new measurement counts for half of the average, the old average for the other half (e ← e + ½(x − e)): the "
            "average follows changes without jumping at every sample. Burst lengths are averaged on a log scale, so a single "
            "100 ms burst does not crush a hundred 50 µs ones. All in whole numbers, in the kernel (BPF has no floating point).",
            "Chaque nouvelle mesure compte pour moitié dans la moyenne, l'ancienne moyenne pour l'autre moitié (e ← e + ½(x − e)) : "
            "la moyenne suit les changements sans sauter à chaque mesure. Les bursts sont moyennés sur une échelle logarithmique, "
            "pour qu'un seul burst de 100 ms n'écrase pas cent bursts de 50 µs. Tout en nombres entiers, dans le noyau (le BPF n'a pas de nombres à virgule).")
    p = T("<p>A task keeps moving between three states: it waits for a CPU, it runs, or it sleeps. The kernel tells Aegis at "
          "every move. That is enough to measure four things every 100 ms.</p>",
          "<p>Une tâche passe sans cesse entre trois états : elle attend un CPU, elle tourne, ou elle dort. Le noyau prévient Aegis "
          "à chaque passage. Ça suffit pour mesurer quatre choses, toutes les 100 ms.</p>")
    return sec("sc-observe", T("§3.1 · observation", "§3.1 · observation"), T("Watching a task, window by window", "Observer une tâche, fenêtre par fenêtre"),
               p + fig(svg(760, 280, T("A task cycles between waiting, running and sleeping; four measures per 100 ms window feed the classifier.", "Une tâche passe entre attente, exécution et sommeil ; quatre mesures par fenêtre de 100 ms alimentent le classifieur."), b), cap))


# ---- 4. classify --------------------------------------------------------------------------
def s_classify():
    b = ""
    cls = [("unknown", T("too young to judge (< 300 ms) · may interrupt computation", "trop jeune pour être jugée (< 300 ms) · peut interrompre le calcul"), "nd-lat"),
           ("interactive", T("wakes often (≥ 20/s), works little each time (≤ 2 ms)", "se réveille souvent (≥ 20/s), travaille peu à chaque fois (≤ 2 ms)"), "nd-lat"),
           ("sleepy_io", T("mostly waits for the disk, or sleeps more than half the time", "attend surtout le disque, ou dort plus de la moitié du temps"), "nd-lat"),
           ("mixed", T("neither · never interrupted", "ni l'un ni l'autre · jamais interrompue"), "nd-bat"),
           ("cpu_bound", T("computes almost nonstop (≥ 70%, bursts ≥ 5 ms) · interruptible", "calcule presque sans arrêt (≥ 70 %, bursts ≥ 5 ms) · interruptible"), "nd-bat")]
    ys = [20, 78, 136, 200, 258]
    for (name, desc, c), y in zip(cls, ys):
        b += rect(20, y, 460, 46, c, 6) + text(34, y + 20, name, "nd-b") + text(34, y + 37, desc, "nd-s")
    b += node(590, 70, 150, 64, [T("LAT queue", "file LAT")], "nd-lat", sub=T("served first", "servie en premier"))
    b += node(590, 220, 150, 64, [T("BATCH queues", "files BATCH")], "nd-bat", sub=T("one per core group", "une par groupe de cœurs"))
    for y, ty in ((43, 96), (101, 101), (159, 106)):
        b += arrow(480, y, 588, ty, "a")
    for y, ty in ((223, 248), (281, 256)):
        b += arrow(480, y, 588, ty)
    cap = T("Anti-flapping: a new class must hold for 200 ms before it is adopted, and leaving a class needs wider thresholds "
            "than entering it (a cpu_bound task stays cpu_bound while it computes ≥ 50% of the time). Checked on test programs "
            "whose true class is known: 95% right, 100% on steady programs; most errors are behaviour changes seen 350 to 500 ms late.",
            "Anti-yo-yo : une nouvelle classe doit tenir 200 ms avant d'être adoptée, et pour quitter sa classe une tâche doit sortir "
            "de seuils plus larges que ceux d'entrée (une cpu_bound reste cpu_bound tant qu'elle calcule ≥ 50 % du temps). Contrôle "
            "sur des programmes de test dont on connaît la vraie classe : 95 % de bonnes réponses, 100 % sur les programmes stables ; "
            "les erreurs sont surtout des changements de comportement vus avec 350 à 500 ms de retard.")
    p = T("<p>Fixed rules on these averages put each task in one of five classes. What matters next is the treatment: three "
          "classes are treated as <b>urgent</b>, two as <b>background</b>.</p>",
          "<p>Des règles fixes sur ces moyennes rangent chaque tâche dans une classe parmi cinq. Ce qui compte ensuite, c'est le "
          "traitement : trois classes sont traitées comme <b>pressées</b>, deux comme <b>tâches de fond</b>.</p>")
    return sec("sc-classify", T("§3.2 · classification", "§3.2 · classification"), T("Five classes, two treatments", "Cinq classes, deux traitements"),
               p + fig(svg(760, 320, T("unknown, interactive and sleepy_io go to the LAT queue; mixed and cpu_bound to the BATCH queues.", "unknown, interactive et sleepy_io vont dans la file LAT ; mixed et cpu_bound dans les files BATCH."), b), cap))


# ---- 5. wakeup path -----------------------------------------------------------------------
def s_wakeup():
    b = rect(300, 14, 160, 38, "nd-box", 19) + text(380, 38, T("the task wakes up", "la tâche se réveille"), "nd-b", "middle")
    b += arrow(380, 52, 380, 74)
    b += rect(270, 76, 220, 50, "nd-box", 6) + text(380, 96, "select_cpu", "nd-m", "middle") + text(380, 115, T("is a CPU idle?", "un CPU est-il libre ?"), "nd-t", "middle")
    b += arrow(490, 101, 560, 101) + text(525, 94, T("yes", "oui"), "nd-s", "middle")
    b += node(562, 76, 186, 50, [T("it goes straight there", "elle y va directement")], sub=T("previous CPU first (cache)", "CPU précédent d'abord (cache)"))
    b += arrow(380, 126, 380, 154) + text(388, 144, T("no", "non"), "nd-s")
    b += rect(230, 156, 300, 64, "nd-box", 6) + text(380, 176, "enqueue", "nd-m", "middle")
    b += text(380, 195, T("urgent task (or a light mixed one),", "tâche pressée (ou mixed qui calcule peu),"), "nd-t", "middle")
    b += text(380, 212, T("and a CPU is running a cpu_bound?", "et un CPU fait tourner une cpu_bound ?"), "nd-t", "middle")
    b += arrow(530, 188, 560, 188, "a") + text(545, 180, T("yes", "oui"), "nd-ta", "middle")
    b += rect(562, 150, 186, 104, "nd-lat", 6) + text(655, 172, T("it takes its place", "elle prend sa place"), "nd-b", "middle")
    b += text(655, 192, T("the cpu_bound is interrupted", "la cpu_bound est interrompue"), "nd-s", "middle")
    b += text(655, 208, "SCX_ENQ_PREEMPT", "nd-m", "middle")
    b += text(655, 226, T("one wakeup at a time", "un seul réveil à la fois"), "nd-s", "middle") + text(655, 242, T("may target that CPU", "peut viser ce CPU"), "nd-s", "middle")
    b += arrow(655, 254, 655, 292)
    b += rect(562, 294, 186, 58, "nd-bat", 6) + text(655, 316, T("the cpu_bound waits", "la cpu_bound attend"), "nd-t", "middle")
    b += text(655, 334, T("on its own CPU and resumes", "sur son propre CPU et reprend"), "nd-s", "middle") + text(655, 348, T("right after (cache kept)", "juste après (cache gardé)"), "nd-s", "middle")
    b += arrow(380, 220, 380, 250) + text(388, 240, T("no", "non"), "nd-s")
    b += rect(140, 252, 200, 70, "nd-lat", 6) + text(240, 274, T("urgent → LAT queue", "pressée → file LAT"), "nd-t", "middle")
    b += text(240, 294, T("+ a 250 µs alarm", "+ un réveil-matin de 250 µs"), "nd-s", "middle") + text(240, 310, T("(BPF timer)", "(minuteur BPF)"), "nd-s", "middle")
    b += rect(356, 252, 180, 70, "nd-bat", 6) + text(446, 282, T("background → BATCH", "de fond → file BATCH"), "nd-t", "middle")
    b += text(446, 302, T("of its core group", "de son groupe de cœurs"), "nd-s", "middle")
    b += arrow(240, 322, 240, 358, "a")
    b += rect(100, 360, 280, 60, "nd-box", 6) + text(240, 382, T("still waiting at 250 µs:", "si elle attend encore à 250 µs :"), "nd-t", "middle")
    b += text(240, 398, T("CPUs busy with background tasks", "les CPU pris par des tâches de fond"), "nd-s", "middle") + text(240, 412, T("must choose again", "doivent choisir à nouveau"), "nd-s", "middle")
    cap = T("Only a cpu_bound task can be interrupted: urgent and mixed tasks never are. The interrupted task stays on its CPU to "
            "keep its cache, except in special cases. One detail: when a task wakes another saying “take my CPU, I am going to "
            "sleep”, Aegis believes it only if it usually does fall asleep within 50 µs.",
            "Seule une cpu_bound peut être interrompue : les tâches pressées et les mixed, jamais. La tâche interrompue reste sur son CPU "
            "pour garder son cache, sauf cas particuliers. Un détail : quand une tâche en réveille une autre en disant «&nbsp;prends mon "
            "CPU, je vais dormir&nbsp;», Aegis ne la croit que si elle s'endort vraiment dans les 50 µs d'habitude.")
    p = T("<p>This is where the gain comes from. When a task wakes up, Aegis first looks for an idle CPU. If there is none and the "
          "task is urgent, it interrupts a compute task and puts it in its place, instead of making it wait behind.</p>",
          "<p>C'est le cœur du gain. Quand une tâche se réveille, Aegis cherche d'abord un CPU libre. S'il n'y en a pas et que la tâche "
          "est pressée, il interrompt une tâche de calcul et la met à sa place, au lieu de la faire attendre derrière.</p>")
    return sec("sc-wakeup", T("§3.3 · placement and preemption", "§3.3 · placement et préemption"), T("The path of a wakeup", "Le chemin d'un réveil"),
               p + fig(svg(760, 424, T("Wakeup flowchart: idle CPU, else preempt a cpu_bound task, else wait in LAT with a 250 µs timer or in BATCH.", "Organigramme du réveil : CPU libre, sinon préempter une cpu_bound, sinon attendre en LAT avec un minuteur de 250 µs, ou en BATCH."), b), cap))


# ---- 6. pick next -------------------------------------------------------------------------
def s_pick():
    b = text(20, 38, T("LAT queue", "file LAT"), "nd-b")
    for i in range(3):
        b += rect(120 + i * 54, 20, 48, 26, "nd-latf", 4)
    b += text(20, 138, T("BATCH queue", "file BATCH"), "nd-b")
    for i in range(4):
        b += rect(120 + i * 54, 120, 48, 26, "nd-bat", 4)
    b += text(120, 168, T("at the head: the furthest behind its share", "en tête : la plus en retard sur sa part"), "nd-s")
    b += node(560, 56, 180, 70, [T("a CPU frees up", "un CPU se libère")], sub=T("(dispatch)", "(fonction dispatch)"))
    b += arrow(280, 33, 558, 80, "a") + text(420, 44, T("first", "d'abord"), "nd-ta")
    b += arrow(334, 133, 558, 102) + text(372, 150, T("after 4 urgent ones in a row", "après 4 pressées de suite"), "nd-s")
    b += rect(20, 196, 720, 58, "nd-box", 6)
    b += text(36, 220, T("virtual time += CPU time used × 1024 / weight(nice)", "temps virtuel += temps CPU utilisé × 1024 / poids(nice)"), "nd-m")
    b += text(36, 242, T("same nice weights as Linux · after a sleep, at most one slice ahead · 10 ms slice", "mêmes poids nice que Linux · après un sommeil, au plus une tranche d'avance · tranche de 10 ms"), "nd-s")
    cap = T("The 10 ms slice looks long next to EEVDF's 3 ms: that is on purpose. It is not a short slice that protects urgent "
            "tasks, it is the interruption at wakeup. 10 ms gave the best results in the sensitivity study (R5).",
            "La tranche de 10 ms paraît longue face aux 3 ms d'EEVDF : c'est voulu. Ce n'est pas la tranche courte qui protège les "
            "tâches pressées, c'est l'interruption au réveil. 10 ms est la valeur qui a donné les meilleurs résultats dans l'étude de sensibilité (R5).")
    p = T("<p>When a CPU frees up, it takes an urgent task first. So that background tasks do not wait forever, after 4 urgent "
          "tasks in a row a background task goes. Among background tasks, the one furthest behind its share goes (smallest virtual time).</p>",
          "<p>Quand un CPU se libère, il prend d'abord une tâche pressée. Mais pour que les tâches de fond n'attendent pas indéfiniment, "
          "après 4 tâches pressées de suite, une tâche de fond passe. Entre tâches de fond, c'est la plus en retard sur sa part qui passe (le plus petit temps virtuel).</p>")
    return sec("sc-pick", T("§3.3 · dispatch", "§3.3 · dispatch"), T("Picking the next task", "Choisir la tâche suivante"),
               p + fig(svg(760, 264, T("A free CPU takes from LAT first, but one BATCH task after four LAT ones; BATCH is ordered by weighted virtual time.", "Un CPU libre prend d'abord dans LAT, mais une tâche BATCH après quatre LAT ; BATCH est triée par temps virtuel pondéré."), b), cap))


# ---- 7. guards ----------------------------------------------------------------------------
def s_guards():
    rows = [
        (T("churn gate", "renouvellement"), "ADR 0035, 0038",
         T("tasks that live 50 ms die before they are judged: they stay <i>unknown</i>, so urgent, and keep interrupting the compute tasks",
           "des tâches qui vivent 50 ms meurent avant d'être jugées : elles restent <i>unknown</i>, donc pressées, et interrompent sans cesse les tâches de calcul"),
         T("if unknown tasks take more than 4% of the CPU time Aegis schedules (since ADR 0038; 15% of the machine before), an unknown task that computes 5 ms in a row goes to the background",
           "si les unknown prennent plus de 4 % du temps CPU qu'Aegis ordonnance (depuis l'ADR 0038 ; 15 % de la machine avant), une unknown qui calcule 5 ms d'affilée passe en tâche de fond"),
         T("compute tasks no longer starve (error to their share: 92% → 10%)", "les tâches de calcul ne sont plus affamées (écart à leur part : 92 % → 10 %)")),
        (T("latency cap", "plafond de latence"), "ADR 0036",
         T("a task that computes 90% of the time but takes very short pauses looks interactive and interrupts the others at every wakeup (211,000 times in 12 s)",
           "une tâche qui calcule 90 % du temps mais fait de très courtes pauses passe pour interactive et interrompt les autres à chaque réveil (211 000 fois en 12 s)"),
         T("an urgent task that computes more than 80% of the time is treated as mixed, but only while such tasks take more than 25% of the machine",
           "une tâche pressée qui calcule plus de 80 % du temps est traitée comme mixed, mais seulement si ces tâches occupent plus de 25 % de la machine"),
         T("no more interruption storms", "plus d'interruptions en série")),
        (T("auto background", "fond automatique"), "ADR 0022",
         T("a group of at least 32 threads with the same name (hackbench, a worker pool) makes short bursts and looks interactive",
           "un groupe d'au moins 32 threads du même nom (hackbench, un pool de workers) fait des bursts courts et passe pour interactif"),
         T("the Rust program labels them cpu_bound if together they use at least 4 CPUs", "le programme Rust les marque cpu_bound s'ils occupent ensemble au moins 4 CPU"),
         T("probe under hackbench 1.2 ms → 23 µs", "sonde sous hackbench 1,2 ms → 23 µs")),
    ]
    th = T("<th>guard</th><th>what goes wrong</th><th>the rule</th><th>result</th>", "<th>garde-fou</th><th>ce qui déraille</th><th>la règle</th><th>résultat</th>")
    tb = "".join(f"<tr><td><b>{a}</b><br><code>{b_}</code></td><td>{c}</td><td>{d}</td><td>{e}</td></tr>" for a, b_, c, d, e in rows)
    p = T("<p>A classifier right 95% of the time is still wrong thousands of times a second on a loaded machine. Most errors do "
          "no harm; three guards spot the ones that repeat en masse and limit the damage. Each looks at the machine every 500 ms.</p>",
          "<p>Un classifieur juste 95 % du temps se trompe quand même des milliers de fois par seconde sur une machine chargée. La "
          "plupart des erreurs sont sans conséquence ; trois garde-fous repèrent celles qui se répètent en masse et limitent les dégâts. "
          "Chacun regarde la machine toutes les 500 ms.</p>")
    p2 = T("<p>Why the 25% threshold? For games: a game's render thread computes a lot, but it is alone of its kind. It stays under "
           "the threshold and keeps its priority. Why the CPU time Aegis schedules, and not the whole machine? A build confined to "
           "16 of 24 CPUs stayed under a whole-machine threshold, and a remote-desktop session stalled behind it (Kyber case study).</p>",
           "<p>Pourquoi le seuil de 25 % ? Pour le jeu : le thread de rendu d'un jeu calcule beaucoup, mais il est seul de son espèce. "
           "Il reste sous le seuil et garde sa priorité. Pourquoi le temps qu'Aegis ordonnance, et pas toute la machine ? Une compilation "
           "limitée à 16 des 24 CPU restait sous un seuil calculé sur toute la machine, et une session de bureau à distance attendait derrière (étude Kyber).</p>")
    return sec("sc-guards", T("§3.4 · guards", "§3.4 · garde-fous"), T("When the classifier is wrong at scale", "Quand le classifieur se trompe à grande échelle"),
               p + f'<div class="tablewrap"><table><thead><tr>{th}</tr></thead><tbody>{tb}</tbody></table></div>' + p2)


# ---- 8. cost ------------------------------------------------------------------------------
def s_cost():
    b = text(20, 40, "EEVDF", "nd-te")
    b += node(190, 20, 110, 34, [T("wakeup", "réveil")]) + node(560, 20, 180, 34, [T("CPU queue → runs", "file du CPU → exécute")])
    b += arrow(300, 37, 558, 37)
    b += text(20, 110, "sched_ext", "nd-b")
    b += node(190, 90, 110, 34, [T("wakeup", "réveil")]) + node(322, 90, 100, 34, [T("BPF call", "appel BPF")], "nd-lat")
    b += node(444, 90, 96, 34, ["DSQ"], "nd-lat") + node(560, 90, 180, 34, [T("local queue → runs", "file locale → exécute")])
    b += arrow(300, 107, 320, 107) + arrow(422, 107, 442, 107) + arrow(540, 107, 558, 107)
    b += text(432, 146, T("two extra steps at every wakeup", "deux étapes de plus à chaque réveil"), "nd-tbad", "middle")
    X, sc = 330, 80  # px per percentage point of loss
    for v in (0, 2, 4):
        b += line(X + v * sc, 172, X + v * sc, 330, "nd-lnm") + text(X + v * sc, 346, f"−{v}%" if v and nd.LANG == "en" else (f"−{v} %" if v else "0"), "nd-s", "middle")
    bars = [(T("policy-free controls", "témoins sans politique"), 3, 4, "nd-bat", T("−3 to −4%", "−3 à −4 %")),
            (T("Aegis via sched_ext", "Aegis via sched_ext"), 2.5, 3.8, "nd-lat", T("−2.5 to −3.8%", "−2,5 à −3,8 %")),
            (T("Aegis in the kernel (VM)", "Aegis dans le noyau (VM)"), 0.6, 1.4, "nd-lat", T("−0.6 to −1.4%", "−0,6 à −1,4 %")),
            (T("linux-aegis, real machine", "linux-aegis, vraie machine"), 1, 2, "nd-latf", T("−1 to −2% (rpc)", "−1 à −2 % (rpc)"))]
    for i, (lab, a, z, c, vl) in enumerate(bars):
        y = 182 + i * 36
        b += text(20, y + 15, lab, "nd-t") + rect(X + a * sc, y, (z - a) * sc, 20, c, 3) + text(X + z * sc + 8, y + 15, vl, "nd-s")
    cap = T("“DSQ” = a sched_ext queue. Each bar spans the smallest to the largest loss measured (client/server tests R8 and R9; "
            "rpc for the installed kernel). The controls are scx_null and scx_nullsel, which make no decision of their own. "
            "On the real machine the linux-aegis kernel even serves a service chain 42% faster than EEVDF. "
            "In one sentence: Aegis's decisions cost little, the trip through sched_ext is what costs.",
            "«&nbsp;DSQ&nbsp;» = file d'attente de sched_ext. Chaque barre va de la plus petite à la plus grande perte mesurée (tests "
            "client/serveur R8 et R9 ; rpc pour le noyau installé). Les témoins sont scx_null et scx_nullsel, qui ne décident rien. "
            "Sur la vraie machine, le noyau linux-aegis sert même une chaîne de services 42 % plus vite qu'EEVDF. En une phrase : "
            "les décisions d'Aegis coûtent peu, c'est le passage par sched_ext qui coûte.")
    p = T("<p>On client/server tests at full load, Aegis via sched_ext handles 3 to 4% fewer requests per second. Two control "
          "schedulers that do almost nothing lose as much: the cost is sched_ext itself, not Aegis's decisions. The same logic "
          "written into the kernel loses almost nothing.</p>",
          "<p>Sur les tests client/serveur à pleine charge, Aegis via sched_ext traite 3 à 4 % de requêtes en moins par seconde. Deux "
          "ordonnanceurs témoins, qui ne font presque rien, perdent autant : le coût vient de sched_ext lui-même, pas des décisions "
          "d'Aegis. La même logique écrite directement dans le noyau ne perd presque rien.</p>")
    return sec("sc-cost", T("§6 · the cost", "§6 · le coût"), T("Where the −3 to −4% of throughput comes from", "D'où viennent les −3 à −4 % de débit"),
               p + fig(svg(760, 356, T("sched_ext adds a BPF call and a DSQ to each wakeup; controls lose 3 to 4%, Aegis via sched_ext 2.9 to 3.8%, in the kernel 0.6 to 2%.", "sched_ext ajoute un appel BPF et une DSQ à chaque réveil ; témoins −3 à −4 %, Aegis via sched_ext −2,9 à −3,8 %, dans le noyau −0,6 à −2 %."), b), cap))


# ---- 9. all together ----------------------------------------------------------------------
def s_all():
    b = rect(160, 16, 290, 66, "nd-box", 6) + text(305, 38, "aegis-sched (Rust)", "nd-b", "middle")
    b += text(305, 56, T("loads · ~100 parameters · auto background", "charge · ~100 paramètres · fond automatique"), "nd-s", "middle")
    b += text(305, 72, T("reads the counters · must stay alive", "lit les compteurs · doit rester en vie"), "nd-s", "middle")
    b += rect(480, 16, 260, 66, "nd-box", 6) + text(610, 38, T("sched_ext (kernel)", "sched_ext (noyau)"), "nd-b", "middle")
    b += text(610, 56, T("watchdog: a ready task waits", "chien de garde : une tâche prête"), "nd-tbad", "middle")
    b += text(610, 72, T("> 5 s → back to EEVDF", "attend > 5 s → retour à EEVDF"), "nd-tbad", "middle")
    b += rect(10, 100, 740, 226, "nd-band", 8) + text(24, 118, T("BPF program · called by the kernel at every event", "programme BPF · appelé par le noyau à chaque événement"), "nd-s")
    b += arrow(235, 82, 235, 128) + text(243, 98, T("BPF maps", "maps BPF"), "nd-s")
    steps = [(20, 110, T("① wakeup", "① réveil"), T("ready again", "redevient prête"), ""),
             (160, 160, T("② place", "② placer"), T("idle CPU, else", "CPU libre, sinon"), T("preempt a cpu_bound", "préempte une cpu_bound")),
             (340, 110, T("③ wait", "③ attendre"), T("LAT queue", "file LAT"), T("BATCH queues", "files BATCH")),
             (480, 120, T("④ pick", "④ choisir"), T("LAT first,", "LAT d'abord,"), T("1 BATCH after 4", "1 BATCH après 4")),
             (630, 110, T("⑤ run", "⑤ tourner"), T("slice ≤ 10 ms", "tranche ≤ 10 ms"), T("or preempted", "ou préemptée"))]
    for x, w, t1, t2, t3 in steps:
        b += rect(x, 130, w, 62, "nd-box", 6) + text(x + w / 2, 152, t1, "nd-b", "middle") + text(x + w / 2, 170, t2, "nd-s", "middle")
        if t3:
            b += text(x + w / 2, 184, t3, "nd-s", "middle")
    for x1, x2 in ((130, 158), (320, 338), (450, 478), (600, 628)):
        b += arrow(x1, 161, x2, 161)
    b += rect(480, 250, 260, 62, "nd-lat", 6) + text(610, 272, T("⑥ observe", "⑥ observer"), "nd-b", "middle")
    b += text(610, 290, "running · stopping · quiescent", "nd-m", "middle") + text(610, 304, T("4 measures, smoothed every 100 ms", "4 mesures, lissées toutes les 100 ms"), "nd-s", "middle")
    b += rect(160, 250, 290, 62, "nd-lat", 6) + text(305, 272, T("⑦ classify", "⑦ classer"), "nd-b", "middle")
    b += text(305, 290, T("5 classes → urgent or background", "5 classes → pressée ou de fond"), "nd-s", "middle") + text(305, 304, T("anti-flapping + 3 guards (500 ms)", "anti-yo-yo + 3 garde-fous (500 ms)"), "nd-s", "middle")
    b += arrow(685, 192, 685, 248) + arrow(480, 281, 452, 281)
    b += f'<path class="nd-ln" d="M160 281 H75 V200"/>' + arrow(75, 204, 75, 194) + text(84, 234, T("sleeps → next wakeup", "dort → prochain réveil"), "nd-s")
    b += text(380, 344, T("the class computed in ⑦ decides the treatment at the next ② and ④", "la classe calculée en ⑦ décide du traitement au prochain ② et ④"), "nd-s", "middle")
    cap = T("The whole cycle ①→⑦ runs in the BPF program, a few microseconds per step. The Rust program is never on this path: "
            "it writes and reads BPF maps at its own pace.",
            "Tout le cycle ①→⑦ se passe dans le programme BPF, en quelques microsecondes par étape. Le programme Rust n'est jamais sur "
            "ce chemin : il écrit et lit des maps BPF, à son propre rythme.")
    p = T("<p>Aegis is a Linux scheduler loaded through sched_ext. Its bet: keep recognising urgent tasks and give them a CPU at "
          "once, by interrupting background computation rather than shortening everyone's slices.</p>",
          "<p>Aegis est un ordonnanceur Linux chargé via sched_ext. Son pari : reconnaître en continu les tâches pressées et leur donner "
          "un CPU tout de suite, en interrompant le calcul de fond plutôt qu'en raccourcissant les tranches pour tout le monde.</p>")
    p2 = T("<p><b>In one sentence:</b> Aegis watches every task, guesses whether it is urgent and, if so, gives it a CPU right away "
           "by interrupting a compute task; guards catch mass errors, and the small throughput cost comes mostly from sched_ext.</p>",
           "<p><b>En une phrase :</b> Aegis observe chaque tâche, devine si elle est pressée et, si oui, lui donne un CPU tout de suite en "
           "interrompant une tâche de calcul ; des garde-fous rattrapent les erreurs de masse, et le petit coût en débit vient surtout de sched_ext.</p>")
    return sec("sc-all", T("summary · the whole paper", "synthèse · tout le papier"), T("All together", "Le tout ensemble"),
               p + fig(svg(760, 352, T("The full loop in the BPF program: wakeup, place, wait, pick, run, observe, classify; aegis-sched sets parameters through BPF maps.", "La boucle complète dans le programme BPF : réveil, placer, attendre, choisir, tourner, observer, classer ; aegis-sched règle les paramètres via les maps BPF."), b), cap) + p2)


# ---- 0. glossary --------------------------------------------------------------------------
def s_words():
    W = [
        ("scheduler", "ordonnanceur (scheduler)", "The part of the kernel that decides, at every moment, which program runs on which core. EEVDF is Linux's default one; Aegis is another.", "La partie du noyau qui décide, à chaque instant, quel programme tourne sur quel cœur. EEVDF est celui de Linux par défaut ; Aegis en est un autre."),
        ("task (thread)", "tâche (thread)", "What the scheduler runs. A program has one or more.", "Ce que l'ordonnanceur fait tourner. Un programme en a une ou plusieurs."),
        ("CPU", "CPU", "One logical core: the paper's machine has 24.", "Un cœur logique : la machine du papier en a 24."),
        ("wake up", "se réveiller", "A sleeping task (waiting for a click, a message, a timer) becomes ready to run again. Everything here is about how long it then waits for a CPU.", "Une tâche qui dormait (attente d'un clic, d'un message, d'un minuteur) redevient prête. Tout ici parle du temps qu'elle attend ensuite avant d'avoir un CPU."),
        ("slice", "tranche (slice)", "How long a task may keep a CPU in one go before the scheduler checks whether to switch. 3 ms for EEVDF here, 10 ms for Aegis.", "Le temps qu'une tâche peut garder un CPU d'affilée avant que l'ordonnanceur regarde s'il faut changer. 3 ms pour EEVDF ici, 10 ms pour Aegis."),
        ("preempt", "préempter", "The scheduler interrupts the running task to give the CPU to another. The interrupted task is not killed: it goes back to the queue and resumes right after.", "L'ordonnanceur interrompt la tâche en cours pour donner le CPU à une autre. La tâche interrompue n'est pas tuée : elle retourne dans la file et reprend juste après."),
        ("burst", "burst", "A stretch of computing between two pauses. A game makes short bursts; a compiler makes long ones.", "Une période de calcul d'affilée, entre deux pauses. Un jeu fait des bursts courts ; une compilation des bursts longs."),
        ("queue (DSQ)", "file d'attente (DSQ)", "A list of ready tasks waiting for a CPU. sched_ext calls them dispatch queues. Each CPU also has its local queue.", "Une liste de tâches prêtes qui attendent un CPU. sched_ext les appelle dispatch queues. Chaque CPU a aussi sa file locale."),
        ("p99, p99.9", "p99, p99,9", "The latency that 99% (or 99.9%) of wakeups stay under: the worst cases, what you feel as stutter.", "La latence que 99 % (ou 99,9 %) des réveils ne dépassent pas : les pires cas, ce qu'on ressent comme des saccades."),
        ("throughput", "débit", "Work done per second (requests, builds). Aegis wins latency and loses a little throughput on some workloads.", "Le travail fait par seconde (requêtes, compilations). Aegis gagne en latence et perd un peu de débit sur certaines charges."),
        ("sched_ext, BPF", "sched_ext, BPF", "sched_ext lets you load a scheduler written in BPF, a small language the kernel checks and then runs. No kernel rebuild: that is how Aegis runs.", "sched_ext permet de charger un ordonnanceur écrit en BPF, un petit langage que le noyau vérifie puis exécute. Pas besoin de recompiler le noyau : c'est comme ça qu'Aegis tourne."),
        ("virtual time", "temps virtuel", "A per-task counter that advances while it uses the CPU; the smallest counter is furthest behind its share and is served next. nice changes its speed.", "Un compteur par tâche qui avance quand elle utilise le CPU ; le plus petit est le plus en retard sur sa part et passe ensuite. nice change sa vitesse."),
        ("L3 cache", "cache L3", "The fast memory shared by a group of cores (here 4 groups of 3 cores). Moving a task to another group loses what it had in cache.", "La mémoire rapide partagée par un groupe de cœurs (ici 4 groupes de 3 cœurs). Changer une tâche de groupe lui fait perdre ce qu'elle avait en cache."),
    ]
    rows = "".join(f"<tr><td><b>{esc(T(a, b_))}</b></td><td>{esc(T(c, d))}</td></tr>" for a, b_, c, d in W)
    return sec("sc-words", T("glossary", "lexique"), T("The words, once and for all", "Les mots, une fois pour toutes"),
               f'<div class="tablewrap"><table><tbody>{rows}</tbody></table></div>')


def page(lang):
    nd.LANG = lang
    head = T('<header class="vhead"><div class="eyebrow">Reading notes · paper v1, §2–§6</div><h1>Aegis in diagrams</h1>'
             '<p class="lede">One diagram per mechanism, in the paper\'s order, in plain words. Two colours appear everywhere: '
             '<b style="color:var(--s2)">urgent tasks (LAT queue)</b>, served first, and <b>background tasks (BATCH)</b> in grey. '
             'New to scheduling? Start with the glossary.</p></header>',
             '<header class="vhead"><div class="eyebrow">Notes de lecture · papier v1, §2–§6</div><h1>Aegis en schémas</h1>'
             '<p class="lede">Un schéma par mécanisme, dans l\'ordre du papier, avec des mots simples. Deux couleurs reviennent partout : '
             'les <b style="color:var(--s2)">tâches pressées (file LAT)</b>, servies d\'abord, et les <b>tâches de fond (BATCH)</b> en gris. '
             'Vous découvrez le sujet ? Commencez par le lexique.</p></header>')
    nav = T("In diagrams", "En schémas")
    body = s_words() + s_problem() + s_overview() + s_observe() + s_classify() + s_wakeup() + s_pick() + s_guards() + s_cost() + s_all()
    return f'<div class="view" id="v-schemas" data-nav="{nav}" hidden>\n{head}\n{body}</div>\n'


if __name__ == "__main__":
    for lang in ("en", "fr"):
        out = D / "src" / f"schemas-{lang}.html"
        out.write_text(page(lang))
        print(out.relative_to(D.parent.parent), out.stat().st_size)
