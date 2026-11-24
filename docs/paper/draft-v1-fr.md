# AEGIS : étude empirique d'un ordonnancement CPU adaptatif et conscient de la charge sous Linux

> **Brouillon 0, 23 novembre 2026, traduction française de `draft-v1.md` (la version anglaise fait
> foi pour la soumission).** Texte complet avec les chiffres d'aujourd'hui. Tous les chiffres sont
> provisoires jusqu'aux campagnes `paper-v1` (10 rounds, intervalles de confiance bootstrap, R2/R3 de
> `v1-readiness.md`) ; `[R1]`, `[R5]`, `[R6]` signalent les sections qui attendent une campagne. Les
> sources sont des identifiants de campagne sous `benchmarks/results/` ou `vm/results/`.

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
de manuel. Pendant une compilation du noyau, la latence de réveil p99 des fils interactifs passe de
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

sched_ext (Linux 6.12) permet à un programme BPF de remplacer la politique d'ordonnancement à chaud,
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
10 s (`20261123T102115Z-phase06`). La médiane va bien ; la queue, non.

## 3. Conception

### 3.1 Observation
Pour chaque tâche, les callbacks `runnable`, `running`, `stopping` et `quiescent` mesurent, sur des
fenêtres de 100 ms : la part de son propre temps passée sur le CPU (hors attente pour s'exécuter), le
taux de réveils, la durée moyenne des rafales (temps sur le CPU entre deux blocages, rafale en cours
comprise) et la part du temps bloqué passée en sommeil non interruptible (D). Chaque fenêtre met à jour
des moyennes mobiles exponentielles entières, `e ← e + α(x − e)` avec α = 0,5 par fenêtre (ajusté à la
durée réelle de la fenêtre) ; les durées de rafale sont moyennées dans un domaine log2 linéaire par
morceaux, pour qu'une rafale de 100 ms n'écrase pas cent rafales de 50 µs. Pas de virgule flottante,
pas d'aller-retour vers l'espace utilisateur.

### 3.2 Classification
Des règles fixes sur les moyennes (ADR 0009 r3) choisissent entre cinq classes :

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

### 3.3 Politique
- **Placement (`select_cpu`).** À faible charge, les réveils sont regroupés sur quelques cœurs entiers
  (ADR 0025) ; sinon le CPU précédent s'il est libre (cache), puis n'importe quel cœur libre.
  L'indication de réveil synchrone (« prends mon CPU, je vais dormir ») n'est crue que venant de
  réveilleurs qui, dans 75 % de leurs réveils synchrones récents, se sont effectivement bloqués dans
  les 50 µs (ADR 0015, 0019). Une tâche qui trouve un CPU libre y va directement.
- **Préemption au réveil (`enqueue`).** Sans CPU libre, une tâche de classe latence ou inconnue, ou une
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
- **Choix (`dispatch`).** LAT d'abord, mais après 4 choix LAT d'affilée une tâche BATCH en attente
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
- **Garde-fou de renouvellement** (ADR 0035). Les tâches qui vivent moins de 300 ms ne quittent jamais
  *unknown*, et les tâches inconnues préemptent : un flot de tâches de 50 ms a affamé 24 tâches de
  calcul à 9 % de leur part (FAIR-05). Tant que les tâches inconnues utilisent plus de 15 % de la
  machine deux fenêtres de suite, une tâche inconnue dont la rafale en cours atteint 5 ms est envoyée
  dans BATCH. Erreur de part des tâches de calcul : 92 % → 10 %.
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
`amd-pstate-epp` powersave / balance_performance. `[R1]` ajoute un PC de bureau Intel hybride, un
serveur Intel Xeon et un serveur ARM.

**Rounds et statistiques.** Chaque campagne exécute chaque configuration à chaque round, l'ordre
tournant d'un cran par round ; nous rapportons la médiane et le [min..max] de 3 rounds (10 rounds avec
intervalles de confiance bootstrap à 95 % pour les résultats principaux, `[R2]`). Une différence n'est
dite meilleure ou pire que si elle dépasse max(10 %, dispersion relative de l'un ou l'autre côté).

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
(TUNE-01) ; sept ordonnanceurs sched_ext de scx 1.1.4 (lavd, bpfland, flash, rusty, cosmos, p2dq,
rustland) par défaut et dans les modes jeu / faible latence documentés par leur chargeur `[R4]` ;
scx_layered pour le serveur ; neuf politiques de manuel implémentées comme ordonnanceurs sched_ext
(FIFO, RR, SJF, MLFQ, stride, loterie, CFS-2.6, BFS, EDF ; phase 35) ; BORE `[R6]` et CFS en VM.

**Mesure indépendante.** Les latences viennent des charges elles-mêmes, jamais des compteurs d'Aegis.
Un traceur externe (tracepoints noyau et PMU) confirme les classements dans des exécutions séparées.

## 5. Évaluation

### 5.1 Latence sous saturation (tableau 1)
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

### 5.2 Applications réelles (tableau 2)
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

### 5.3 Le classement (figure 3)
Machine entière sous chaque ordonnanceur (switch-all), 12 mesures (6 de latence, 6 de débit), chacune
en rapport à EEVDF plafonné à ×10, combinées par moyenne géométrique. Aegis obtient 2,23 (latence
×4,54, débit ×1,09) ; viennent ensuite flash 1,08 et EEVDF 1,00, puis bpfland 0,99
(`20261123T113831Z-phase06`, `121910Z-phase09` ; 432 exécutions, 0 échec). Les neuf politiques de
manuel obtiennent toutes moins qu'EEVDF : chacune optimise un axe et le paie sur l'autre (phase 35,
VM). Les modes jeu et faible latence que le
chargeur scx fournit pour lavd et bpfland (R4, `20261124T030745Z-phase06`, `033934Z-phase09`)
laissent leur latence au niveau des valeurs par défaut (lavd 4–10 ms, bpfland ~1 ms au p99 contre
10–40 µs pour Aegis) ; le mode faible latence de bpfland ne récupère que son débit client/serveur.

### 5.4 Serveur
Chaîne de services sous contention (SERVER-02, machine entière, face à EEVDF et aux sept
ordonnanceurs scx, `20261123T205236Z-server02`). Avec une charge ouverte à 50 % de la capacité plus
2N tâches de lots (V5), 97,5 % des requêtes respectent leur SLO de 1 ms sous Aegis ; le meilleur
ordonnanceur scx (cosmos) atteint 7,6 %, EEVDF 0,01 %. Avec deux locataires (M1, M2), Aegis garde
97,6–97,7 % contre au plus 20 % pour tous les autres ; à 80 % de charge (V4), il perd 6,9 % des
requêtes contre 38 à 93 %. scx_layered, configuré à la main avec des couches explicites, atteint
98,8 % (SERVER-07). Le prix : débit en boucle fermée −4,1 % (V1) et −6,0 % (V2 TCP), et 7 à 8 % du
débit du locataire de lots.

### 5.5 Inférence LLM
vLLM servant un petit modèle sur le GPU à côté de tâches de calcul, machine entière
(`20261123T214502Z-inf03`). Avec 96 tâches de calcul, le délai avant le premier jeton p50 vaut 119 ms
sous EEVDF et 36,1 ms sous Aegis, son niveau sans charge (35,1 ms) ; les meilleurs ordonnanceurs scx
atteignent 40–42 ms (rustland, cosmos) et deux font pire qu'EEVDF (flash 160 ms, p2dq 230 ms).
Temps par jeton de sortie p50 11,1 → 4,55 ms, intervalle entre jetons p99 64,7 → 17,4 ms ; le
débit des tâches de calcul est le même sous tous les ordonnanceurs (±4 %). Une campagne antérieure
avec Llama-3.2-3B (INF-03, `20261120T130952Z-inf03`) donne le même ordre face à EEVDF en nice 19
(41 ms) et à lavd (57 ms).

### 5.6 Jeux et streaming
- **Cyberpunk 2077**, benchmark intégré à côté de 48 tâches de calcul (`20261121T155620Z-cp2077`) :
  EEVDF 25,7 FPS, 1 % low 4,4, image p99 228 ms ; Aegis 75,1 FPS (son niveau sans charge), 1 % low
  45,3, p99 22 ms ; les tâches de calcul cèdent 23 % de leur débit.
- **0 A.D.** face aux sept ordonnanceurs scx, machine entière (`20261123T225035Z-gaming03`) : à côté
  de 24 tâches de calcul, 1 % low 32,7 FPS sous EEVDF et 59,8 sous Aegis, dans le groupe de tête
  avec flash (60,2) et rustland (59,8) ; à côté d'une compilation, 31,0 → 52,6 (le meilleur). lavd
  a les replays de simulation les plus rapides. Seul et à côté de 48 tâches de calcul, le replay
  d'Aegis est 5 à 8 % plus lent que sous EEVDF (§7).
- **Steam Deck** (APU Zen 2, 8 threads) : Gate A et la phase 06 passent ; sonde p99,9 à 2N ÷27 à ÷83
  face à EEVDF (`steam-deck.md`).
- **Streaming sur un seul PC** `[STREAM-00]` : jeu + encodage x264 + capture, images perdues et retard
  d'encodage.

### 5.7 Autres machines `[R1]`
Sonde + 2N, interactif + N, ping-pong, client/serveur et (en option) une compilation du noyau, sur
chaque machine, eevdf contre Aegis contre chaque ordonnanceur scx trouvé ; tableau à venir. La matrice
de 15 distributions en VM montre déjà le chargeur et le gain S2 sur Arch, Fedora, Ubuntu, Debian,
openSUSE, NixOS et d'autres, en x86-64 et arm64 (`vm/results/20261113T235107Z`).

### 5.8 Ablation et sensibilité `[R5]`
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
Temps BPF par événement d'ordonnancement : 433 ns par réveil dans dispatch après la phase 41 ; le
chargeur prend 0,63 % d'un CPU. La consommation au repos est au niveau d'EEVDF (ADR 0027) ; un serveur
peu chargé coûte +9 % d'énergie par requête (§7).

## 6. D'où viennent les coûts
La perte de débit d'Aegis sur les piles client/serveur (−2,9 % à −3,8 %) pourrait venir de sa politique
ou de sched_ext lui-même. Deux témoins les séparent (phase 42) : `scx_null`, un ordonnanceur sched_ext
qui ne fait que transmettre les tâches à la file globale, et `scx_nullsel`, qui choisit en plus le CPU
libre comme la classe équitable. Tous deux perdent 3 à 4 % sur les mêmes piles : le coût est le chemin
de réveil de sched_ext (un aller-retour BPF et un passage par une DSQ en plus à chaque réveil), présent
avant toute décision de politique. À l'inverse, la même politique portée dans la classe équitable sous
forme de patchs EEVDF (KERN-01, 14 fonctionnalités d'ordonnanceur, en VM) coûte −1,4 % et −0,6 % sur
les charges client/serveur et +3 % sur hackbench, tout en gardant les gains de latence (compilation +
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
- **La simulation d'un jeu sous la charge la plus lourde** finit environ 14 % plus tard que sous
  EEVDF (replay de 0 A.D. à côté de 48 tâches de calcul). Ses à-coups ont disparu avec la tranche de
  10 ms (tours de plus de 50 ms 58 → 7, EEVDF 4, ADR 0037), mais la boucle principale attend encore
  derrière des tranches de lots plus longues que les 3 ms d'EEVDF.
- **Mode partiel** dans les campagnes principales ; les campagnes machine entière confirment la
  tendance.

**Menaces à la validité.** Une seule machine principale (atténué par `[R1]` et la matrice VM) ;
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
hackbench ; garde-fous et temps de maintien appris (phase 42). Nous les rapportons parce que l'espace
des heuristiques d'ordonnancement plausibles est vaste et que l'essentiel ne survit pas à la mesure.

## 9. Travaux connexes
*(Brouillon complet dans `related-work.md` ; ≈ 1 page.)* Ordonnancement à parts équitables : EEVDF
[Stoica 95], CFS et ses pièges d'équilibrage de charge [Lozi 16], BORE et latency-nice. Ordonnancement
modulaire : ghOSt [SOSP 21], Syrup [SOSP 21], Enoki [EuroSys 24], Ekiben, Plugsched [ASPLOS 23],
Skyloft [SOSP 24], et sched_ext avec sa collection d'ordonnanceurs ; Aegis s'en distingue par un
classifieur explicite mesuré contre une vérité terrain et une politique appuyée sur des ADR. Les plans
de données à la microseconde (Shinjuku, Caladan, Concord) résolvent la même tension latence/débit sur
des cœurs dédiés ; Aegis vise des applications non modifiées sur des machines généralistes. Estimation
de l'interactivité : la moyenne de sommeil de l'ordonnanceur O(1), BFS/MuQSS, les classes QoS des OS.

## 10. Conclusion
Un classifieur en ligne et une petite politique pilotée par les classes récupèrent, sans aucune
configuration, la latence qu'EEVDF réglé à la main obtient sur les mélanges simples, et bien plus sur
les mélanges qui changent trop vite pour des règles statiques : compilations, passage de messages,
bureaux, jeux à côté de travaux par lots. Son coût en débit appartient au mécanisme sched_ext, pas à la
politique. Le papier 2 mesurera la version dans le noyau (`linux-aegis`) sur machine réelle et fera des
classes des profils déclaratifs par rôle.

## Artefact
Tag `paper-v1` ; `docs/reproduce.md` ; campagnes brutes (DOI Zenodo) ; le bundle R1
(`vm/bundle/paper-r1.sh`) exécute les mesures principales sur toute machine dotée de sched_ext.
