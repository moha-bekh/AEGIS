# AEGIS : étude empirique d'un ordonnancement CPU adaptatif et conscient de la charge sous Linux

> **Brouillon 2, 21 décembre 2026, traduction française de `draft-v1.md` (la version anglaise fait
> foi pour la soumission).** Chiffres du tag `paper-v1-rc1` (24 novembre), sauf le §5.7 (trois autres
> machines physiques, 4–11 décembre, après l'ADR 0038). Une mesure globale finale, sur la version
> stable, les remplacera avant la soumission. Les sources sont des identifiants de campagne sous
> `benchmarks/results/` ou `vm/results/`.

## Résumé

L'ordonnanceur équitable de Linux (EEVDF) donne à chaque tâche prête sa part de CPU, mais il ne sait
pas distinguer un fil interactif qui se réveille pour 50 µs d'un compilateur qui tournerait plusieurs
secondes. Sur une machine saturée, cela coûte des millisecondes à chaque réveil du travail interactif.
Le noyau offre des remèdes (`nice`, `SCHED_BATCH`, `SCHED_IDLE`, cgroups), mais il faut les régler à la
main, tâche par tâche. Nous présentons Aegis, un ordonnanceur sched_ext qui classe chaque tâche en
ligne à partir de compteurs eBPF (93 à 99 % d'accord avec la vérité terrain) et traduit quatre classes,
plus des garde-fous contre ses propres erreurs, en tranches de temps, préemption au réveil et placement
sur les CPU. Nous l'évaluons sur une machine de bureau à 24 threads, sur des micro-benchmarks, neuf
applications réelles, une pile client/serveur, un serveur d'inférence LLM local et deux jeux, face à
EEVDF, EEVDF réglé à la main de quatre façons, sept ordonnanceurs sched_ext publiés et neuf politiques
de manuel, et répétons les mesures principales sur trois autres machines physiques (un serveur AMD,
deux PC de bureau Intel hybrides). Pendant une compilation du noyau, la latence de réveil p99 des fils interactifs passe de
4,3 ms à 40 µs (÷106) ; un jeu à côté de 48 tâches de calcul tourne à 75 FPS au lieu de 26 ; Aegis se
classe premier sur neuf ordonnanceurs avec un score sur 12 mesures. Il coûte 3 à 4 % de débit
client/serveur saturé, et nous montrons que ce coût appartient au mécanisme sched_ext, pas à la
politique : la même politique portée dans le noyau coûte 0,6 à 1,4 %.

## 1. Introduction

Un ordinateur de bureau ou un petit serveur passe une bonne partie de sa vie en surcharge : une
compilation, un rendu ou un traitement par lots occupe tous les cœurs pendant qu'un utilisateur tape,
qu'un jeu dessine des images ou qu'un service répond à des requêtes. L'ordonnanceur de la classe
équitable de Linux, EEVDF depuis la 6.6, est conçu pour être équitable en temps CPU. Sous saturation,
il laisse une tâche interactive fraîchement réveillée attendre derrière les tâches de calcul, jusqu'à
une tranche chacune ; sur notre machine à 24 threads avec 48 tâches de calcul, les pires réveils d'une
sonde périodique atteignent 2,5 ms (p99,9), et un fil interactif à côté d'une compilation du noyau
attend 4,3 ms au p99.

Les outils pour l'éviter existent. Un utilisateur peut faire un `nice` sur la compilation, la mettre en
`SCHED_BATCH` ou dans un cgroup idle, ou donner au jeu une tranche plus courte. Nous les avons mesurés
(§5.3) : réglé à la main, EEVDF récupère l'essentiel du gain sur les mélanges simples et stables. Mais
il faut que quelqu'un sache quelle tâche est quoi, et cela échoue sur les mélanges qui changent toutes
les quelques millisecondes : processus de compilation à courte vie, benchmarks par passage de messages,
un encodeur qui alterne rafales et attentes.

sched_ext (Linux 6.12) [sched_ext] permet à un programme BPF de remplacer la politique d'ordonnancement à chaud,
avec un chien de garde qui rend toutes les tâches à la classe équitable si le programme se comporte
mal. Les expériences de politique deviennent peu coûteuses et sûres sur de vraies machines. Aegis s'en
sert pour poser une question simple : *si l'ordonnanceur classait lui-même chaque tâche, en ligne et en
continu, quelle part du gain du réglage manuel pourrait-il récupérer, sur quelles charges, et à quel
coût ?*

**Contributions.**
1. **Un classifieur en ligne en eBPF** (§3.2) qui étiquette chaque tâche interactive, endormie/E-S,
   mixte, liée au CPU ou inconnue à partir de compteurs entiers sur des fenêtres de 100 ms, avec
   hystérésis ; 95 % d'accord avec la vérité terrain après chauffe, 100 % sur les charges stables.
2. **Une politique pilotée par les classes, avec garde-fous** (§3.3–3.4) : une file de latence pour le
   travail interactif, la préemption au réveil des tâches de calcul en préservant le cache de la
   victime, une borne de latence de 250 µs, et trois garde-fous qui désactivent la politique là où sa
   classification serait fausse à grande échelle (renouvellement de tâches, plafond de latence, fond
   massif).
3. **Une large étude empirique** (§5) : 42 phases, chacune avec une note de conception, un plan de test
   et un enregistrement de décision ; neuf applications réelles, une pile serveur, de l'inférence LLM,
   des jeux ; 19 politiques comparées. Les résultats négatifs sont conservés (§8).
4. **Une comptabilité des coûts** (§6) : des témoins qui chargent un ordonnanceur sched_ext ne décidant
   rien, et un portage dans le noyau de la même politique, séparent ce que coûte le mécanisme de ce que
   coûte la politique.
5. **Un artefact** : code, campagnes brutes, scripts qui régénèrent chaque tableau, et une matrice de
   15 distributions en VM (§9).

## 2. Contexte

**EEVDF.** Depuis Linux 6.6, la classe équitable choisit, parmi les tâches éligibles (celles qui ne
sont pas en avance sur leur part, retard ≥ 0), celle dont l'échéance virtuelle (vruntime + tranche /
poids) est la plus proche. Une tâche réveillée est replacée en conservant son retard (`PLACE_LAG`) et ne
préempte la tâche courante que si son échéance est plus proche. La tranche de base vaut 0,75 ms
multipliée par 1 + log2(min(CPU, 8)), soit 3 ms ici ; des tranches par tâche se règlent par
`sched_attr.sched_runtime`. Une tâche réveillée derrière 2 tâches de calcul par cœur peut donc attendre
plusieurs tranches.

**sched_ext.** Un programme BPF `struct_ops` implémente des callbacks (`select_cpu`, `enqueue`,
`dispatch`, `running`, `stopping`…) et fait circuler les tâches dans des files de dispatch (DSQ) ;
chaque CPU exécute sa DSQ locale. En mode *partiel*, seules les tâches de politique `SCHED_EXT` sont
gérées et la classe équitable garde la priorité sur elles ; en mode *switch-all*, toutes les tâches
normales sont gérées. Un chien de garde décharge le programme si une tâche prête attend plus que son
délai (5 s ici), et toutes les tâches retombent dans la classe équitable.

**Mesure motivante.** Une sonde qui dort 1 ms ± 1 ms et mesure son délai de réveil, à côté de 2N
workers `stress-ng` de calcul (N = 24) : EEVDF p50 5,2 µs, p99,9 2 475 µs, et 19 périodes perdues en
10 s (`20261123T102115Z-phase06`). La médiane va bien ; la queue, non. La figure {fig:problem} montre pourquoi, sur un CPU.

## 3. Conception
Aegis a deux parties (figure {fig:arch}). Un programme BPF, chargé via sched_ext, tourne dans le
noyau et prend toutes les décisions, à chaque événement d'ordonnancement. Un chargeur en espace
utilisateur, `aegis-sched` (Rust), l'installe, règle ses paramètres par des maps BPF, marque les grands
groupes de threads comme tâches de fond et lit les statistiques ; il n'est jamais sur le chemin des
décisions. Le programme observe chaque tâche (§3.1), la classe (§3.2) et traduit la classe en
placement, préemption et ordre de file (§3.3), sous des garde-fous contre les erreurs à grande
échelle (§3.4).

### 3.1 Observation
Pour chaque tâche, les callbacks `runnable`, `running`, `stopping` et `quiescent` mesurent, sur des
fenêtres de 100 ms : la part de son propre temps passée sur le CPU (hors attente pour s'exécuter), le
taux de réveils, la durée moyenne des rafales (temps sur le CPU entre deux blocages, rafale en cours
comprise) et la part du temps bloqué passée en sommeil non interruptible (D). Chaque fenêtre met à jour
des moyennes mobiles exponentielles entières, `e ← e + α(x − e)` avec α = 0,5 par fenêtre (ajusté à la
durée réelle de la fenêtre) ; les durées de rafale sont moyennées dans un domaine log2 linéaire par
morceaux, pour qu'une rafale de 100 ms n'écrase pas cent rafales de 50 µs. Pas de virgule flottante,
pas d'aller-retour vers l'espace utilisateur (figure {fig:observe}).

### 3.2 Classification
Des règles fixes sur les moyennes (ADR 0009 r3) choisissent entre cinq classes (figure {fig:classes}) :

| classe | règle (entrée) | traitement |
|---|---|---|
| *sleepy_io* | bloquée ≥ 30 % de son temps dont ≥ 50 % en D ; ou bloquée ≥ 50 % et < 20 réveils/s | latence |
| *cpu_bound* | sur le CPU ≥ 70 % de son temps et rafale moyenne ≥ 5 ms | lots, préemptable |
| *interactive* | rafale moyenne ≤ 2 ms et ≥ 20 réveils/s | latence |
| *mixed* | tout le reste | lots, jamais préemptée |
| *unknown* | observée depuis moins de 3 fenêtres (300 ms) | latence, peut préempter (ADR 0026) |

Une tâche ne quitte sa classe que lorsque des seuils de maintien plus lâches échouent (par exemple
cpu_bound reste tant qu'elle est sur le CPU ≥ 50 % et que ses rafales font ≥ 2 ms), et une nouvelle
classe doit tenir 200 ms de fenêtres avant d'être adoptée (hystérésis). Face à des charges étiquetées
sous contention, l'accord est de 95,0 % des fenêtres (95,3 % du temps) après chauffe, 100 % sur les
charges stables, avec 3,3 % d'inconnues (`phase-03-eval.md`, D4). La prédiction de rafales et un arbre
de décision appris ont été essayés puis abandonnés (§8).

**Tableau 3 : accord du classifieur avec la vérité terrain** (`phase-03-eval.md`, charges synthétiques étiquetées).

| jeu | fils / fenêtres | inconnues (chauffe) | accord après chauffe (fenêtres / temps) | charges stables | mixtes : transitions détectées, délai moyen |
|---|---|---|---|---|---|
| EEVDF, sans contention (D2) | 54 / 2 557 | 2,9 % | 88,4 % / 85,7 % | 100 % (cpu-burn 97,2 %) | 80 sur 108 |
| EEVDF + 24 tâches de calcul (D3) | 20 / 1 070 | 3,4 % | 94,1 % / 94,3 % | 100 % | 20 sur 20, 456 ms |
| Aegis + 24 tâches de calcul (D4) | 20 / 1 080 | 3,3 % | 95,0 % / 95,3 % | 100 % | 20 sur 20, 384 ms |

Les tâches de calcul elles-mêmes sont classées cpu_bound 99,0 % du temps (3 % en mixed). Les ~5 %
restants sont surtout des changements de phase détectés 350 à 500 ms en retard, ce que l'hystérésis
échange contre la stabilité (0 changement de classe sur les charges stables).

### 3.3 Politique
- **Placement (`select_cpu`).** À faible charge, les réveils sont regroupés sur quelques cœurs entiers
  (ADR 0025) ; sinon le CPU précédent s'il est libre (cache), puis n'importe quel cœur libre.
  L'indication de réveil synchrone (« prends mon CPU, je vais dormir ») n'est crue que venant de
  réveilleurs qui, dans 75 % de leurs réveils synchrones récents, se sont effectivement bloqués dans
  les 50 µs (ADR 0015, 0019). Une tâche qui trouve un CPU libre y va directement.
- **Préemption au réveil (`enqueue`, figure {fig:wakeup}).** Sans CPU libre, une tâche de classe latence ou inconnue, ou une
  tâche *mixed* qui utilise au plus la moitié d'un CPU (ADR 0030), prend un CPU qui exécute une tâche
  *cpu_bound*, insérée en tête de sa file locale avec `SCX_ENQ_PREEMPT`. Le CPU est réservé pour
  qu'une seule préemption le vise à la fois. Les tâches latence, mixed et inconnues ne sont jamais
  préemptées.
- **Les victimes gardent leur cache.** La tâche préemptée retourne dans la file locale de son propre
  CPU (P08), sauf si ce CPU n'a pas servi les files partagées depuis 100 ms (ADR 0016) ou si la tâche a
  plus d'une tranche d'avance en temps virtuel.
- **Deux familles de files.** LAT (classes latence et inconnue) et BATCH, une par LLC (ADR 0024),
  chacune triée par temps virtuel pondéré : une tâche avance de son temps CPU × 1024 / poids(nice),
  avec la table de poids exacte du noyau (ADR 0036), un crédit de sommeil borné à une tranche, les
  dormeurs légers (≤ 3 % de CPU) en tête, et une horloge qui n'avance pas quand une tâche préemptée
  reprend (ADR 0023).
- **Choix (`dispatch`, figure {fig:pick}).** LAT d'abord, mais après 4 choix LAT d'affilée une tâche BATCH en attente
  est servie ; BATCH préfère une tâche qui a tourné en dernier sur ce CPU, dans des limites strictes ;
  une tâche dont la tranche a expiré garde le CPU si elle n'est pas en avance sur la tête de BATCH
  (ADR 0018). La tranche vaut 10 ms pour toutes les classes (ADR 0037, issu de l'étude de sensibilité R5) : c'est la préemption, pas des tranches
  courtes, qui protège la latence.
- **Borne de latence.** Une tâche mise dans LAT sans préempter arme un minuteur BPF de 250 µs ; à son
  expiration, les CPU qui exécutent du travail par lots sont relancés. Indépendant de `CONFIG_HZ`.
- **Threads noyau et tâches en éventail.** Un thread noyau épinglé sur un CPU le préempte (ADR 0017).
  Une tâche qui a réveillé ≥ 8 threads de son propre processus (la boucle principale d'un jeu, un
  pilote de compilation) peut préempter à son réveil si elle accuse plus de 2 ms de retard sur la tête
  de BATCH (ADR 0032).

### 3.4 Garde-fous contre les erreurs de classification à grande échelle
Un classifieur juste 95 % du temps se trompe des milliers de fois par seconde sur une machine chargée.
Trois garde-fous bornent les dégâts, chacun mesuré sur des fenêtres de 500 ms :
- **Garde-fou de renouvellement** (ADR 0035, 0038). Les tâches qui vivent moins de 300 ms ne
  quittent jamais *unknown*, et les tâches inconnues préemptent : un flot de tâches de 50 ms a affamé
  24 tâches de calcul à 9 % de leur part (FAIR-05).
  - **Règle.** Tant que les tâches inconnues utilisent plus de 4 % du temps CPU qu'Aegis
    ordonnance, deux fenêtres de suite, une tâche inconnue dont la rafale en cours atteint 5 ms est
    envoyée dans BATCH. La règle reste ensuite active pendant quatre fenêtres calmes. Erreur de part
    des tâches de calcul : 92 % → 10 %.
  - **Base.** La part était d'abord calculée sur la machine entière (15 %). Cela ratait une
    compilation confinée à 16 des 24 CPU, ce qu'un programme tiers a révélé (§5.6).
- **Plafond de latence conditionnel** (ADR 0036). Une tâche qui tourne 90 % de son temps avec de
  fréquents sommeils courts est classée *interactive* et préempte les tâches de calcul à chaque réveil
  (211 000 préemptions en 12 s, FAIR-01). Une tâche de classe latence au-delà de 80 % de CPU est mise
  en file comme *mixed*, mais seulement tant que de telles tâches utilisent plus de 25 % de la machine,
  pour qu'un fil de rendu de jeu très actif garde sa priorité sur un poste de bureau.
- **Fond automatique** (ADR 0022). Le chargeur étiquette *cpu_bound* un groupe d'au moins 32 threads
  de même nom qui utilisent ensemble au moins 4 CPU en rafales courtes (hackbench, un pool de workers) :
  sinon, leurs rafales courtes les feraient classer interactifs. Sonde sous hackbench : 1,2 ms → 23 µs.

### 3.5 Sûreté
Un garde-fou de progression remet en file toute tâche qui a attendu au-delà d'une borne dans la file
de lots ; les victimes ne sont jamais laissées hors file (un blocage du chien de garde en phase 18
venait de là). Sur 432 exécutions en switch-all des campagnes de classement, le chien de garde ne s'est
jamais déclenché.

## 4. Méthodologie

**Machine.** AMD Ryzen 9 3900X (Zen 2, 12 cœurs / 24 threads, 4 CCX avec L3 séparés de 16 Mio, un
nœud NUMA), 62 Gio, NVIDIA RTX 2080 Ti ; Linux 7.3.5 (Arch, `PREEMPT_DYNAMIC`, `HZ = 1000`),
`amd-pstate-epp` powersave / balance_performance. Trois autres machines physiques répètent les mesures principales
(§5.7) : un serveur AMD EPYC 8124P et deux PC de bureau Intel hybrides (i7-13700, i7-12700).

**Rounds et statistiques.** Chaque campagne exécute chaque configuration à chaque round, l'ordre
tournant d'un cran par round ; nous rapportons la médiane et le [min..max] de 3 rounds (10 rounds avec
intervalles de confiance bootstrap à 95 % pour les résultats principaux). Une différence n'est
dite meilleure ou pire que si elle dépasse max(10 %, dispersion relative de l'un ou l'autre côté). La
campagne de 10 rounds (`20261124T063246Z-phase06`, `071743Z-phase09`, mode partiel, bootstrap apparié
sur les rounds, B = 10 000, `docs/paper/r2-ci.md`) éloigne de 1 l'intervalle de chaque rapport
principal : sonde p99.9 à côté de 2N tâches ×0,0084 [0,0058 ; 0,026], interactif + N tâches ×0,0073
[0,0067 ; 0,0078], compilation + interactif ×0,0096 [0,0094 ; 0,0098], SQLite ×1,69 [1,67 ; 1,71] ;
les coûts aussi : client/serveur R8 ×0,969 [0,968 ; 0,971], R9 ×0,958 [0,956 ; 0,962].

**Partiel et switch-all.** La machine n'est joignable qu'en Wi-Fi, donc la plupart des campagnes
tournent en mode partiel : l'application mesurée, la sonde et les tâches de calcul sont toutes
`SCHED_EXT`, les autres tâches système restent dans la classe équitable. Le classement et les campagnes
jeu, serveur et inférence tournent en switch-all (§5.3).

**Charges.** Synthétiques S1–S6 (sonde + {0, N/2, N, 2N} tâches de calcul ; 8 fils interactifs + N
tâches de calcul ; fils en rafales ; lecteurs en E/S directe) ; applications réelles R1–R9 (compilation
du noyau + fils interactifs, encodage x264, `xz`, rendu Blender Cycles, hackbench, SQLite avec fsync à
côté de tâches de calcul, un « bureau » compilation + encodage, deux piles client/serveur RPC) ;
scénarios serveur V1–V5, M1–M2 (boucles ouvertes et fermées, SLO, locataires) ; inférence LLM (vLLM,
Llama-3.2-3B sur le GPU, à côté de tâches de calcul) ; jeux (rendu headless et replay de 0 A.D.,
benchmark intégré de Cyberpunk 2077, Witcher 3 sur Steam Deck).

**Références.** EEVDF ; EEVDF réglé à la main : tâches de calcul en nice 19, en `SCHED_BATCH`, dans un
cgroup idle, et `eevdf-tune`, un démon en espace utilisateur qui applique ces règles depuis `/proc`
(TUNE-01) ; sept ordonnanceurs sched_ext de scx 1.1.4 [scx] (lavd, bpfland, flash, rusty, cosmos, p2dq,
rustland) par défaut et dans les modes jeu / faible latence documentés par leur chargeur `[R4]` ;
scx_layered pour le serveur ; neuf politiques de manuel implémentées comme ordonnanceurs sched_ext
(FIFO, RR, SJF, MLFQ, stride, loterie, CFS-2.6, BFS, EDF ; phase 35), les six premières telles que décrites dans [Arpaci-Dusseau 23] ; BORE (§5.11) et CFS en VM.

**Mesure indépendante.** Les latences viennent des charges elles-mêmes, jamais des compteurs d'Aegis.
Un traceur externe (tracepoints noyau et PMU) confirme les classements dans des exécutions séparées.

## 5. Évaluation

### 5.1 Latence sous saturation (tableau 1, figure {fig:lat})
| mesure (médiane de 3) | EEVDF | eevdf-tune | Aegis |
|---|---:|---:|---:|
| sonde p99,9, 2N tâches de calcul (µs) | 2 475 | 616 | **18,9** |
| périodes de sonde perdues, 2N (sur 6 660) | 19 | 0 | 0 |
| interactif p99, N tâches de calcul (µs) | 1 360 | 13,8 | **10,3** |
| rafales p99, N tâches de calcul (µs) | 1 327 | 13,6 | **10,5** |
| lectures E/S directe/s, N tâches de calcul | 34 012 | 37 539 | **39 802** (+17 %) |
| débit des tâches de calcul, 2N (bogo/s) | 31 409 | 31 366 | 31 324 (−0,3 %) |
| sonde p50, 2N (µs) | **5,2** | 5,8 | 6,6 |

Source `20261123T102115Z-phase06`. Aegis divise les pires réveils par deux ordres de grandeur sans
prendre de débit aux tâches de calcul. Deux constats honnêtes : EEVDF réglé à la main l'égale sur le
mélange simple interactif + calcul (13,8 contre 10,3 µs), et le réveil médian d'Aegis est plus lent de
1,4 µs (le chemin sched_ext, §6).

**Quatre façons de régler EEVDF à la main** (`20261123T194238Z-phase06`, `200507Z-phase09`). Avec les
tâches de calcul en `SCHED_BATCH`, rien ne change (sonde p99,9 2 114 µs, interactif p99 1 292 µs) :
les tâches de lots tournent toujours des tranches entières. En `nice 19`, la queue de la sonde
tombe à 14 µs dans la plupart des rounds, mais pas de façon fiable (un round à 1,2 ms), et les
applications réelles bougent à peine (interactif pendant la compilation 1 781 µs). `eevdf-tune` est
le meilleur des quatre (13,5 µs sur le mélange stable), et reste 27× derrière Aegis pendant une
compilation (1 137 contre 41 µs) et 31× sur le bureau chargé (1 358 contre 44 µs).

### 5.2 Applications réelles (tableau 2, figure {fig:apps})
| application | EEVDF | eevdf-tune | Aegis |
|---|---:|---:|---:|
| R1 compilation noyau : interactif p99 (µs) | 4 278 | 1 046 | **40,3** (÷106) |
| R1 durée de compilation (s) | 29,1 | 29,3 | 28,2 |
| R5 hackbench : durée (s) / sonde p99,9 (µs) | 18,9 / 10 641 | 21,1 / 3 556 | **18,7 / 41** |
| R6 SQLite + calcul : transactions/s | 479 | 503 | **797** (+66 %) |
| R7 bureau : durée d'encodage (s) | 15,8 | 16,8 | **8,3** (÷1,9) |
| R7 bureau : interactif p99 (µs) | 4 397 | 1 364 | **42** |
| R2 x264 / R3 xz / R4 Blender, durée (s) | 19,9 / 22,4 / 10,4 | 20,1 / 22,4 / 10,4 | 20,3 / 22,3 / 10,4 |
| R8 client/serveur (req/s) | **158 255** | 157 512 | 153 625 (−2,9 %) |
| R9 chaîne RPC (req/s) | **82 002** | 80 910 | 79 063 (−3,6 %) |

Source `20261123T103452Z-phase09`. Ici le réglage aide beaucoup moins : la compilation lance des
milliers de processus courts qu'aucune règle statique n'attrape à temps, et hackbench devient *plus
lent* avec le réglage. Les travaux de débit (x264, xz, Blender) ne bougent pas. Les piles
client/serveur perdent 3 à 4 % (§6, §7).

### 5.3 Le classement (figure {fig:ranking})
Machine entière sous chaque ordonnanceur (switch-all), 12 mesures (6 de latence, 6 de débit), chacune
en rapport à EEVDF plafonné à ×10, combinées par moyenne géométrique. Aegis obtient 2,23 (latence
×4,54, débit ×1,09) ; viennent ensuite flash 1,05 et EEVDF 1,00, puis bpfland 0,95
(`20261124T085244Z-phase06`, `093324Z-phase09`, tag `paper-v1-rc1` ; 432 exécutions, 0 échec ; les
campagnes du 23 novembre donnaient le même ordre). Les neuf politiques de
manuel obtiennent toutes moins qu'EEVDF : chacune optimise un axe et le paie sur l'autre (phase 35,
mesurées dans une campagne séparée en mode partiel, face à leur propre EEVDF, donc hors de la
figure {fig:ranking}). Les modes jeu et faible latence que le
chargeur scx fournit pour lavd et bpfland (R4, `20261124T030745Z-phase06`, `033934Z-phase09`)
laissent leur latence au niveau des valeurs par défaut (lavd 4–10 ms, bpfland ~1 ms au p99 contre
10–40 µs pour Aegis) ; le mode faible latence de bpfland ne récupère que son débit client/serveur.

### 5.4 Serveur
Chaîne de services sous contention (SERVER-02, machine entière, face à EEVDF et aux sept
ordonnanceurs scx, `20261124T110235Z-server02`, tag `paper-v1-rc1`). Avec une charge ouverte à 50 %
de la capacité plus 2N tâches de lots (V5), 97,7 % des requêtes respectent leur SLO de 1 ms sous
Aegis (p99 de bout en bout 1,29 ms, EEVDF 210 ms) ; le meilleur ordonnanceur scx (rusty) atteint
18,7 %, avec un écart de 0 à 31 % selon les rounds, EEVDF 0,01 %. Avec deux locataires (M1, M2),
Aegis garde 97,7–97,8 % contre au plus 12,6 % pour tous les autres ; à 80 % de charge (V4), il perd
6,7 % des requêtes contre 38 à 95 %. scx_layered, configuré à la main avec des couches explicites,
atteint 98,8 % (SERVER-07). Le prix : débit en boucle fermée −3,8 % (V1) et −5,6 % (V2 TCP), et 8 à
11 % du débit du locataire de lots.

### 5.5 Inférence LLM
vLLM servant un petit modèle (Qwen2.5-0.5B) sur le GPU à côté de tâches de calcul, machine entière
(`20261124T115503Z-inf03`, tag `paper-v1-rc1`). Sans charge, tous les ordonnanceurs sont à moins de
2 % d'EEVDF. Avec 96 tâches de calcul, le délai avant le premier jeton p50 vaut 131 ms sous EEVDF et
36,2 ms sous Aegis, son niveau sans charge (34,9 ms) ; les meilleurs ordonnanceurs scx atteignent
40–42 ms (rustland, cosmos), flash fait pire qu'EEVDF (156 ms) et p2dq s'en approche (108 ms). Temps
par jeton de sortie p50 13,5 → 4,53 ms, intervalle entre jetons p99 70,3 → 16,4 ms ; le débit des
tâches de calcul est le même sous tous les ordonnanceurs (±4 %). Une campagne antérieure avec
Llama-3.2-3B (INF-03, `20261120T130952Z-inf03`) donne le même ordre face à EEVDF en nice 19 (41 ms)
et à lavd (57 ms).

### 5.6 Jeux et streaming
- **Cyberpunk 2077**, benchmark intégré à côté de 48 tâches de calcul (`20261121T155620Z-cp2077`) :
  EEVDF 25,7 FPS, 1 % low 4,4, image p99 228 ms ; Aegis 75,1 FPS (son niveau sans charge), 1 % low
  45,3, p99 22 ms ; les tâches de calcul cèdent 23 % de leur débit.
- **0 A.D.** face aux sept ordonnanceurs scx, machine entière (`20261124T130001Z-gaming03`, tag
  `paper-v1-rc1`) : à côté de 24 tâches de calcul, 1 % low 33,8 FPS sous EEVDF et 59,8 sous Aegis,
  dans le groupe de tête avec rustland et cosmos (58,4–58,5) ; à côté d'une compilation, 33,0 → 52,4
  (le meilleur) ; à côté de 48 tâches de calcul, 28,6 → 61,4 (le meilleur) et à-coups 23,5 % → 6,5 %
  des images, sans perte de débit pour les tâches de calcul. Seul, le replay d'Aegis est 4 % plus
  lent que sous EEVDF ; à côté de 48 tâches de calcul, 12 % plus lent, là où rustland, lavd et cosmos
  sont 27 à 38 % plus rapides (§7).
- **Steam Deck** (APU Zen 2, 8 threads) : Gate A et la phase 06 passent ; sonde p99,9 à 2N ÷27 à ÷83
  face à EEVDF (`steam-deck.md`).
- **Streaming sur un seul PC** `[STREAM-00]` : jeu + encodage x264 + capture, images perdues et retard
  d'encodage.
- **Un programme tiers : le bureau à distance Kyber** (`docs/kyber/`). Kyber est une pile de bureau à
  distance open source : capture Xvfb, conversion de pixels, x264, QUIC. Son côté hôte tournait sur
  16 CPU à côté de charges synthétiques, et le client lisait les mesures par image de Kyber lui-même,
  de la capture à l'affichage.
  - **Victoires, 1 session.** Aegis a battu EEVDF là où on l'attendait : hôte saturé, rafales, repos.
  - **Un angle mort.** À côté d'une compilation du noyau confinée aux mêmes 16 CPU, Aegis perdait
    (p99 190 ms contre 122 ms, 127 saccades par session contre 1). Chaque nouveau `cc1` reste
    *unknown*, et les tâches inconnues passaient devant les threads d'encodage *mixed* de Kyber. Le
    garde-fou de renouvellement ne s'activait jamais, car la compilation n'utilisait que 14 % de la
    machine entière. Calculer la part sur le temps qu'Aegis ordonnance (ADR 0038) a corrigé le
    cas : p99 64 ms, 5 saccades. L'échelle complète de campagnes n'a montré aucune régression.
  - **Un cas ouvert : 4 sessions sur un hôte saturé.** Aegis reste derrière (p99 395 contre 242 ms ;
    25 contre 32 images/s). Les 16 threads légers de conversion de chaque session passent en priorité
    devant l'encodeur qui limite le débit d'images. Plafonner la priorité de latence de tout thread
    au-delà de 10 % de CPU règle le cas (176 ms, 42 images/s), mais coûte 80 % de débit à une chaîne
    de service : cela reste une option (KYBER-02).
  - **Un client distant** sur un autre site (VM Linux, à travers un relais) a gardé 58,6 à 59
    images/s sous charge, contre 52 à 57 pour EEVDF, avec 2 à 3 fois moins de saccades. La latence de
    bout en bout était dominée par le relais et n'est pas comparée.

### 5.7 Autres machines
Le bundle R1 (`vm/bundle/paper-r1.sh`, mêmes binaires scx) a refait les scénarios principaux sur trois
autres machines physiques, 3 rounds, en mode partiel et machine entière (`r1-results.md`) :

- **AMD EPYC 8124P** (Zen 4c, 16 cœurs / 32 threads, 4 instances L3) : serveur Scaleway, Ubuntu 26.04,
  noyau 7.0.
- **Intel Core i7-13700** (hybride : 8 cœurs P avec SMT et 8 cœurs E, 24 CPU) : PC de bureau à
  42 Paris, Ubuntu 26.04 sur clé USB live, noyau 7.0.
- **Intel Core i7-12700** (hybride : 8 cœurs P avec SMT et 4 cœurs E, 20 CPU) : PC de bureau à
  42 Paris, Fedora 41 installé, noyau 6.17 de la distribution.

| machine entière, médiane (EEVDF → Aegis) | EPYC 8124P | i7-13700 | i7-12700 |
|---|---|---|---|
| 8 interactifs + N tâches de calcul : p99 (µs) | 984 → **14,8** (÷67) | 987 → **6,1** (÷162) | 2 520 → **10,7** (÷235) |
| sonde + 2N tâches de calcul : p99,9 (µs) | 2 499 → **16,1** (÷155) | 141 → **16,8** (÷8,4)† | 3 079 → **23,5** (÷131) |
| meilleur autre scx, interactif p99 (µs) | 1 004 (cosmos) | 994 (flash) | 987 (flash) |
| client/serveur : requêtes/s face à EEVDF | −1,6 % | −2,4 % | −3,4 % |
| ping-pong saturé : allers-retours/s face à EEVDF | −93 % | −89 % | −85 % |

† EEVDF est bimodal sur l'i7-13700 : 2,2 à 2,6 ms dans 3 des 6 rounds (partiel et machine entière),
18 à 141 µs dans les 3 autres. Aegis reste entre 8 et 27 µs et est plus bas à chaque round (médiane
partielle ÷242).

- **Latence.** Le gain interactif tient sur les trois machines, de deux ordres de grandeur, malgré
  des types de cœurs, des caches, des noyaux (6.17, 7.0) et des distributions différents. Aucun autre
  ordonnanceur ne descend sous ≈1 ms sur ces deux lignes.
- **Client/serveur.** −1,6 à −3,4 %, dans la bande du §7. Sur les machines Intel, flash et cosmos
  perdent moins (+1,1 à −1,7 %).
- **Ping-pong saturé.** −85 à −93 %. Sur les machines Intel, lavd, rusty, flash et cosmos perdent
  autant (−83 à −88 %), ce qui désigne le coût du mécanisme du §6.
- **Queue de la sonde pendant le ping-pong.** Partagé : EEVDF est plus bas sur l'EPYC et l'i7-13700,
  Aegis sur l'i7-12700 (71 contre 1 007 µs).
- **Non couvert.** Pas de machine arm64 physique ni de scénario de compilation du noyau. Le passage
  sur l'EPYC a utilisé un bundle antérieur à l'ADR 0038, dont le garde-fou n'est déclenché par aucun
  de ces scénarios.

La matrice
de 15 distributions en VM montre déjà le chargeur et le gain S2 sur Arch, Fedora, Ubuntu, Debian,
openSUSE, NixOS et d'autres, en x86-64 et arm64 (`vm/results/20261113T235107Z`).

### 5.8 Ablation et sensibilité
Chaque règle du défaut a été ajoutée par un ADR exigeant l'absence de régression sur la campagne
complète. Le portage dans le noyau donne une ablation propre (KERN-01,
`vm/results/20261123T164315Z-kfair-ablation`) : sur un mélange compilation + interactif (W9), couper le
garde-fou de renouvellement fait passer le p99 de 141 à 427 µs, le plafond de latence à 200 µs, le
fond automatique à 196 µs (et hackbench +13 %), la préemption des inconnues à 182 µs. **Sensibilité** (R5,
`docs/paper/r4-r5-results.md`) : ±50 % sur sept seuils (fenêtre du classifieur, tranche, minuteur
LAT, garde-fou de renouvellement, plafond de latence et sa condition, retard des tâches en éventail),
3 rounds appariés chacun. Le débit reste à ±2 % pour toutes les variantes ; la fenêtre a une falaise
au-dessus de sa valeur (150 ms : sonde p99,9 +83 %, sonde pendant une compilation ×4, tâches courtes
classées trop tard) ; les autres sont sur un plateau. Le seul paramètre avec une meilleure valeur
était la tranche : 10 ms a supprimé les à-coups de la simulation du jeu sous charge sans coût
ailleurs, et est devenue le défaut avant les campagnes figées (ADR 0037).

### 5.9 Équité et conformité
Aegis respecte exactement les poids `nice` (FAIR-03) ainsi que `SCHED_IDLE` et les poids de cgroups ;
l'indice de Jain sur 48 tâches de calcul vaut 1,00 (EEVDF 0,993).

### 5.10 Surcoût
| coût | valeur | source |
|---|---|---|
| temps BPF par réveil (`dispatch`, client/serveur saturé) | 433 ns (734 avant la phase 41) | `phase-41.md`, `bpf_stats` |
| `dispatch` BPF sur un CPU au repos | 117 ns par appel (1 101 avant l'ADR 0027) | `phase-41.md` |
| chargeur (espace utilisateur) | 0,63 % d'un CPU (un passage de 4,4 ms par seconde) | `phase-41.md` |
| puissance du processeur, machine au repos | 18,1 W contre 18,7 W pour EEVDF (au niveau) | `20261119T063132Z-phase32-energy` |
| réveil médian sans contention | +0,5 à 3 µs (le chemin sched_ext) | phase 29, tableau 1 |
| énergie par requête, serveur peu chargé | +9 % | phase 33, §7 |

### 5.11 Face à BORE (dans le noyau, VM)
BORE [BORE] 7.0.0 sur v7.3.5, dans le même banc VM et la même nuit qu'Aegis dans le noyau (16 vCPU, 3 tours ;
chaque rapport face à l'EEVDF de son propre noyau ; `vm/results/20261124T230432Z-kfair-bore`,
`231917Z-kfair-b8`, `docs/paper/r6-bore.md`). BORE est le concurrent le plus solide mesuré, et gagne
nettement un cas : des threads interactifs à côté d'un flot de tâches courtes (W9, le motif d'une
compilation) atteignent 35 µs au p99 sous BORE contre 526 µs pour Aegis dans le noyau et ~970 µs via
sched_ext ; son score de rafale pénalise les tâches courtes dès leur création, le cas que le
classifieur d'Aegis voit trop tard (§7). Aegis gagne les pires réveils en surcharge (sonde p99.9 avec
2N tâches de calcul 14–15 µs contre 159 µs) et l'échange de messages (pendant hackbench, BORE rend la
queue de la sonde pire qu'EEVDF, +67 % ; Aegis −81 % dans le noyau). Sur une charge interactive
typique, les deux sont ~100× meilleurs qu'EEVDF (8,7 et 10 µs). BORE garde le débit client/serveur et
coûte le moins sur hackbench (+12 % contre +20 %), mais coûte à faible charge (p99 +63 % avec N/2
tâches). Pas de vainqueur unique ; un résultat en VM, des tendances plutôt que des ordres de grandeur
sur machine physique.

## 6. D'où viennent les coûts
La perte de débit d'Aegis sur les piles client/serveur (−2,9 % à −3,8 %) pourrait venir de sa politique
ou de sched_ext lui-même. Deux témoins les séparent (phase 42) : `scx_null`, un ordonnanceur sched_ext
qui ne fait que transmettre les tâches à la file globale, et `scx_nullsel`, qui choisit en plus le CPU
libre comme la classe équitable. Tous deux perdent 3 à 4 % sur les mêmes piles : le coût est le chemin
de réveil de sched_ext (un aller-retour BPF et un passage par une DSQ en plus à chaque réveil, figure {fig:path}), présent
avant toute décision de politique. À l'inverse, la même politique portée dans la classe équitable sous
forme de patchs EEVDF (KERN-01, 14 fonctionnalités d'ordonnanceur, en VM) coûte −1,4 % et −0,6 % sur
les charges client/serveur (figure {fig:cost}) et +3 % sur hackbench, tout en gardant les gains de latence (compilation +
interactif p99 2 774 → 146 µs ; Aegis sched_ext 977 µs dans la même VM). La politique est bon marché ;
le mécanisme ne l'est pas. Le papier 2 porte sur la version dans le noyau.

## 7. Limites
- **Débit client/serveur saturé −3 à −4 %**, expliqué au §6.
- **Inversion avec un détenteur de verrou.** Des threads de fond qui détiennent un verrou partagé avec
  le chemin de latence sont rétrogradés avec lui ; dans SERVER-02 L1, les requêtes dans le SLO tombent
  de 96 % à 11 %. Une option serveur le limite (61 %) ; un correctif conscient des verrous reste ouvert.
- **Énergie sur un serveur peu chargé :** +9 % par requête (la consommation au repos est au niveau).
- **Latence médiane** +0,5 à 3 µs quand rien n'est en concurrence.
- **Les tâches de calcul courtes** finissent un peu plus lentement à côté du travail interactif (−8 %
  de complétions dans W9 en version noyau) : une partie du gain de latence leur est prise, par
  conception.
- **Pas un candidat à l'intégration en amont tel quel.** La version noyau ajoute ~830 lignes à
  `fair.c` (16 000 lignes), autant que BORE (822), qui n'a jamais été intégré ; ce qui bloque n'est pas
  la taille mais la nature : des heuristiques de classification et 106 paramètres, alors qu'EEVDF a
  remplacé les heuristiques par un algorithme démontrable. sched_ext est la place naturelle d'Aegis ;
  un seul mécanisme isolé pourrait être proposé, mesuré sur plusieurs machines.
- **La simulation d'un jeu sous la charge la plus lourde** finit environ 12 % plus tard que sous
  EEVDF (replay de 0 A.D. à côté de 48 tâches de calcul, tour p99 +59 %), alors que rustland, lavd et
  cosmos finissent 27 à 38 % plus tôt. La tranche de 10 ms a supprimé l'essentiel de ses à-coups
  (tours de plus de 50 ms 58 → 7 dans l'ADR 0037, 6 dans la campagne figée, EEVDF 4), mais la boucle
  principale attend encore derrière des tranches de lots plus longues que les 3 ms d'EEVDF.
- **Ping-pong saturé.** Sur un ping-pong de réveils pur (4N threads, aucun travail entre deux
  réveils), Aegis fait 86 à 93 % d'allers-retours en moins qu'EEVDF (3900X et EPYC).
  - L'essentiel vient du mécanisme sched_ext : `scx_null`, qui n'ordonnance rien lui-même, perd déjà
    78 % sur le 3900X.
  - La politique d'Aegis ajoute 38 % par-dessus, plus que lavd ou rustland.
  - Hackbench et les chaînes client/serveur ne le montrent pas (`r1-results.md`).
- **Mode partiel** dans les campagnes principales ; les campagnes machine entière confirment la
  tendance.

**Menaces à la validité.** Une seule machine principale (atténué par trois autres machines physiques, §5.7, et la matrice VM) ;
modèles interactifs synthétiques (atténué par les vrais jeux, l'inférence et le mélange bureau ; pas
d'étude de perception humaine) ; Aegis a été développé sur ces benchmarks (atténué par la règle de
non-régression, par des charges ajoutées après le réglage : serveur, inférence, Cyberpunk, Steam Deck,
streaming, et par la publication des résultats négatifs) ; les campagnes couvrent 7.2.11 et 7.3.5 (le
jeu `paper-v1` est rejoué sur 7.3.5).

## 8. Résultats négatifs
Idées mesurées moins bonnes et abandonnées, chacune avec sa campagne : prédiction de rafales
(phase 05) ; réglage automatique en ligne (phase 14) ; arbre de décision appris (phase 15) ; yield
local (livelock) ; trois critères de vidage ; dispatch local par LLC (phases 10, 12) ; placement par
dispersion du cache ; prêt de CPU au chemin critique (`--cp-loan`, ADR 0034) ; quatre pistes propres à
hackbench ; garde-fous et temps de maintien appris (phase 42) ; et un scénario entier : le streaming sur un seul PC (jeu +
encodage x264 en direct sur la même machine, STREAM-00), où aucun ordonnanceur, Aegis compris,
n'avait rien à corriger sur une machine à 24 threads (encodeur jamais en retard, images du jeu égales
sous EEVDF, Aegis et lavd). Nous les rapportons parce que l'espace
des heuristiques d'ordonnancement plausibles est vaste et que l'essentiel ne survit pas à la mesure.

## 9. Travaux connexes
**Politiques classiques.** FIFO, tourniquet, plus court d'abord (SJF), files multiniveaux à
rétroaction, loterie et stride [Arpaci-Dusseau 23] arbitrent chacune entre temps de réponse et débit
ou équité. Nous en implémentons neuf en ordonnanceurs sched_ext et nous en servons de références. Les
files multiniveaux sont l'ancêtre le plus proche : elles aussi déduisent l'interactivité du
comportement. Aegis garde l'idée, mais la mesure par fenêtre de 500 ms, la confronte à une vérité
terrain (tableau 3) et borne les dégâts de ses erreurs.

**Ordonnancement équitable dans Linux.**
- EEVDF [Stoica 95] a remplacé le choix de la tâche de CFS dans Linux 6.6. L'équilibreur de charge
  de la classe équitable, dont les bugs laissaient jadis des cœurs inactifs pendant que du travail
  attendait [Lozi 16], a été conservé.
- Les deux évitent délibérément les heuristiques de charge : CFS a été conçu « sans aucune
  heuristique » (*no heuristics whatsoever*) [CFS doc].
- Des jeux de patchs hors arbre comme BORE [BORE] ajoutent une heuristique de rafale à EEVDF ;
  latency-nice [latency-nice] laissait les applications déclarer une préférence de latence, et n'a
  jamais été fusionné.

Aegis prend le contre-pied : un ensemble d'heuristiques explicites, mesurées une à une (un ADR
chacune). Il tourne à côté d'EEVDF via sched_ext et, sous sa forme noyau, à l'intérieur (le §5.11 le
compare à BORE).

**Ordonnancement modulaire.** ghOSt [ghOSt] et Syrup [Syrup] délèguent les décisions à l'espace
utilisateur ou à des politiques par application. Enoki [Enoki] et Plugsched [Plugsched]
rendent les ordonnanceurs du noyau plus rapides à développer ou à mettre à jour à chaud, et Skyloft
[Skyloft] ordonnance en espace utilisateur à l'échelle de la microseconde. sched_ext (Linux 6.12)
[sched_ext] a fait des ordonnanceurs BPF un mécanisme officiel, et sa collection [scx] (lavd, bpfland, flash, rusty,
cosmos, p2dq, rustland) est notre principale comparaison. Ces travaux fournissent des mécanismes, ou
des politiques réglées pour une seule charge. Aegis apporte une politique généraliste, évaluée face à
sept de ces ordonnanceurs sur le même banc. Il mesure aussi ce que coûte le mécanisme lui-même (§6 et
le témoin `scx_null` du §7).

**Plans de données à la microseconde.** Shinjuku [Shinjuku], Caladan [Caladan] et Concord [Concord]
traitent la même tension entre latence de queue et débit, avec une préemption à la microseconde
(Shinjuku), une réallocation rapide des cœurs à l'échelle de la microseconde (Caladan) ou un
runtime coopératif doté d'un cœur répartiteur (Concord). Tous trois exigent leur propre runtime et
des cœurs qu'il contrôle. Aegis vise des applications non
modifiées sur une machine généraliste partagée.

**Détection d'interactivité et classes déclarées.**
- L'ordonnanceur O(1) de Linux avait un estimateur d'interactivité, retiré en 2.6.23 avec CFS
  [Linux 2.6.23].
- MuQSS, hors arbre, a gardé une conception simple à échéances, avec pour l'essentiel un seul
  réglage, l'intervalle de tourniquet [MuQSS].
- Les systèmes commerciaux demandent aux développeurs de déclarer leur intention : classes QoS
  d'Apple [Apple QoS], EcoQoS de Windows [EcoQoS].
- La classification par compteurs matériels a servi au partage des caches [LFOC, LFOC+].

Aegis déduit les classes en ligne, sans déclaration. Contrairement à l'estimateur d'O(1), il borne
ses propres erreurs de classement à grande échelle : garde-fou de renouvellement,
plafond de latence, arrière-plan automatique (§3.4).

**Travaux concurrents de 2026.** UFS [Bilodeau-Savaria 26] est un ordonnanceur sched_ext
sélectivement inéquitable pour les charges de bases de données mixtes. MorphSched [MorphSched] génère des
ordonnanceurs sched_ext avec un modèle de langage. Une étude mesure l'isolation par cgroups et
`SCHED_IDLE` [Arpaci-Dusseau A. 26], et un correctif d'EEVDF réarme le hrtick à la resélection
[Kaushik 26]. Aegis se distingue des deux premiers en ne demandant ni connaissance de l'application
ni génération hors ligne. Les deux derniers sont des références ou des correctifs à côté desquels il
peut fonctionner (§5, réglage manuel).

## 10. Conclusion
Un classifieur en ligne et une petite politique pilotée par les classes récupèrent, sans aucune
configuration, la latence qu'EEVDF réglé à la main obtient sur les mélanges simples, et bien plus sur
les mélanges qui changent trop vite pour des règles statiques : compilations, passage de messages,
bureaux, jeux à côté de travaux par lots. Son coût en débit appartient au mécanisme sched_ext, pas à la
politique. Le papier 2 mesurera la version dans le noyau (`linux-aegis`) sur machine réelle et fera des
classes des profils déclaratifs par rôle.

## Note de l'auteur et usage d'outils d'IA
AEGIS est parti d'une question personnelle d'une ligne : un ordonnanceur pourrait-il observer ce
que fait un processus et lui attribuer une politique différente en conséquence ? L'auteur,
programmeur autodidacte et étudiant à 42 Paris, a mené le travail seul, du premier prototype sched_ext aux campagnes
rapportées ici ; la conception est passée de cette idée initiale de prédiction à la
classification en ligne du §3 au fil de nombreuses variantes mesurées puis rejetées (§8). Des
agents de programmation IA ont été utilisés intensivement et ouvertement comme outils de
prototypage : l'essentiel du code, les bancs de mesure, la recherche bibliographique et la mise en
forme de ce texte ont été produits avec eux. L'auteur a posé les questions de recherche et les
hypothèses, décidé sur mesures quelles variantes garder ou abandonner, analysé les données brutes, et vérifié
chaque affirmation par des tests reproductibles dans plusieurs environnements (la matrice VM de
distributions et de noyaux, et quatre machines physiques) ; il porte la responsabilité de chaque
interprétation et conclusion. Nous considérons que la
contribution tient aux idées et aux résultats mesurés, pas à la façon dont le code a été tapé ; ce
qui compte est qu'ils soient vérifiables : chaque chiffre de cet article provient d'une campagne
dont les données brutes, les scripts et le code sont publiés avec l'artefact, et le bundle R1
refait les mesures principales sur toute machine dotée de sched_ext.

## Artefact
- Code, scripts et sources de ce papier : https://github.com/moha-bekh/AEGIS (tag `paper-v1`) ;
  `docs/reproduce.md` refait chaque campagne.
- Site du projet, avec les résultats, le journal et les schémas de ce papier : https://aegis.devutils-org.com
- Page de synthèse sur DevUtils : https://devutils-org.com/fr/tools/aegis/
- Campagnes brutes : archive sur Zenodo, DOI à ajouter avant la soumission.
- Le bundle R1 (`vm/bundle/paper-r1.sh`) exécute les mesures principales sur toute machine dotée de sched_ext.

## Références
> Chaque entrée a été vérifiée le 2026-12-23 auprès de la notice de l'éditeur (DOI / Crossref), du PDF des auteurs, de la page arXiv ou de l'archive de la liste de diffusion ; le détail est dans `docs/paper/references-audit.md`.

- [Apple QoS] Apple. *Prioritize Work with Quality of Service Classes*, Energy Efficiency Guide for iOS Apps, 2016. https://developer.apple.com/library/archive/documentation/Performance/Conceptual/EnergyGuide-iOS/PrioritizeWorkWithQoS.html
- [Arpaci-Dusseau A. 26] Anna Arpaci-Dusseau. *Benchmarking Linux CGroup and Schedule Idle*. arXiv:2611.23655, November 2026.
- [Arpaci-Dusseau 23] Remzi H. Arpaci-Dusseau, Andrea C. Arpaci-Dusseau. *Operating Systems: Three Easy Pieces*. Arpaci-Dusseau Books, version 1.10, November 2023. https://pages.cs.wisc.edu/~remzi/OSTEP/
- [Bilodeau-Savaria 26] Carl-Elliott Bilodeau-Savaria, Jan Kristof Nidzwetzki, Stefanie Scherzinger, Bettina Kemme. *Unfair by design: eBPF-based scheduling of mixed database workloads*. arXiv:2605.02377, May 2026.
- [BORE] Masahito Suzuki. *BORE (Burst-Oriented Response Enhancer)*. https://github.com/firelzrd/bore-scheduler, since 2021.
- [Caladan] Joshua Fried, Zhenyuan Ruan, Amy Ousterhout, Adam Belay. *Caladan: Mitigating Interference at Microsecond Timescales*. OSDI 2020, pp. 281–297.
- [CFS doc] *CFS Scheduler*. Linux kernel documentation, https://docs.kernel.org/scheduler/sched-design-CFS.html (§4).
- [Concord] Rishabh Iyer, Musa Unal, Marios Kogias, George Candea. *Achieving Microsecond-Scale Tail Latency Efficiently with Approximate Optimal Scheduling*. SOSP 2023. DOI 10.1145/3600006.3613136.
- [EcoQoS] Microsoft. *Quality of Service*, Win32 documentation (EcoQoS, `SetProcessInformation` / `SetThreadInformation`). https://learn.microsoft.com/windows/win32/procthread/quality-of-service
- [Enoki] Samantha Miller, Anirudh Kumar, Tanay Vakharia, Ang Chen, Danyang Zhuo, Thomas Anderson. *Enoki: High Velocity Linux Kernel Scheduler Development*. EuroSys 2024, pp. 962–980. DOI 10.1145/3627703.3629569 (preprint: *Agile Development of Linux Schedulers with Ekiben*, arXiv:2306.15076).
- [ghOSt] Jack Tigar Humphries, Neel Natu, Ashwin Chaugule, Ofir Weisse, Barret Rhoden, Josh Don, Luigi Rizzo, Oleg Rombakh, Paul Turner, Christos Kozyrakis. *ghOSt: Fast & Flexible User-Space Delegation of Linux Scheduling*. SOSP 2021, pp. 588–604. DOI 10.1145/3477132.3483542.
- [Kaushik 26] Shubhang Kaushik. *Restoring Fair Hrtick Re-arming After Same-Task Repicks in the Linux EEVDF Scheduler*. arXiv:2611.19893, November 2026.
- [latency-nice] Vincent Guittot. *Add latency priority for CFS class*, LKML patch series, March 2022 to v12 (February 24, 2023), building on Parth Shah, *Introduce per-task latency_nice for scheduler hints*, LKML, v1 (November 2019) to v5 (February 2020). Not merged.
- [LFOC] Adrián García-García, Juan Carlos Sáez, Fernando Castro, Manuel Prieto-Matías. *LFOC: A Lightweight Fairness-Oriented Cache Clustering Policy for Commodity Multicores*. ICPP 2019. DOI 10.1145/3337821.3337925; arXiv:2402.07578.
- [LFOC+] Juan Carlos Saez, Fernando Castro, Graziano Fanizzi, Manuel Prieto-Matias. *LFOC+: A Fair OS-level Cache-Clustering Policy for Commodity Multicore Systems*. IEEE Transactions on Computers 71(8):1952–1967, 2022. DOI 10.1109/TC.2021.3112970; arXiv:2402.07693.
- [Linux 2.6.23] *Linux 2.6.23*. kernelnewbies.org/Linux_2_6_23, released October 9, 2007.
- [Lozi 16] Jean-Pierre Lozi, Baptiste Lepers, Justin Funston, Fabien Gaud, Vivien Quéma, Alexandra Fedorova. *The Linux Scheduler: A Decade of Wasted Cores*. EuroSys 2016. DOI 10.1145/2901318.2901326.
- [MorphSched] Yifan Zhang, Hengxuan Lou, Xinkui Zhao, Rengrong Xiong, Naibo Wang, Chang Liu, Guanjie Cheng, Shuiguang Deng, Jianwei Yin. *MorphSched: Workload-Aware Adaptive Scheduler Generation for Linux*. arXiv:2611.08509, 2026.
- [MuQSS] Con Kolivas. *[ANNOUNCE] Multiple Queue Skiplist Scheduler version 0.120*. LKML, October 29, 2016.
- [Plugsched] Teng Ma, Shanpei Chen, Yihao Wu, Erwei Deng, Zhuo Song, Quan Chen, Minyi Guo. *Efficient Scheduler Live Update for Linux Kernel with Modularization*. ASPLOS 2023, pp. 194–207. DOI 10.1145/3582016.3582054.
- [sched_ext] *Extensible Scheduler Class*. Linux kernel documentation, https://docs.kernel.org/scheduler/sched-ext.html (merged in Linux 6.12, kernelnewbies.org/Linux_6.12).
- [scx] sched-ext/scx scheduler collection, tag v1.1.4 (October 2026). https://github.com/sched-ext/scx
- [Shinjuku] Kostis Kaffes, Timothy Chong, Jack Tigar Humphries, Adam Belay, David Mazières, Christos Kozyrakis. *Shinjuku: Preemptive Scheduling for µsecond-scale Tail Latency*. NSDI 2019, pp. 345–360.
- [Skyloft] Yuekai Jia, Kaifu Tian, Yuyang You, Yu Chen, Kang Chen. *Skyloft: A General High-Efficient Scheduling Framework in User Space*. SOSP 2024, pp. 265–279. DOI 10.1145/3694715.3695973.
- [Stoica 95] Ion Stoica, Hussein Abdel-Wahab. *Earliest Eligible Virtual Deadline First: A Flexible and Accurate Mechanism for Proportional Share Resource Allocation*. TR-95-22, Department of Computer Science, Old Dominion University, 1995 (revised January 1996). https://people.eecs.berkeley.edu/~istoica/papers/eevdf-tr-95.pdf
- [Syrup] Kostis Kaffes, Jack Tigar Humphries, David Mazières, Christos Kozyrakis. *Syrup: User-Defined Scheduling Across the Stack*. SOSP 2021, pp. 605–620. DOI 10.1145/3477132.3483548.
