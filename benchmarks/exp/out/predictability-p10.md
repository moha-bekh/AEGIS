# EXP-00 — prédictibilité hors ligne (`20261115T061925Z-phase15-capture`, condition `p10`)

Apprentissage sur le tour r1, évaluation sur r2. Fenêtres de 100 ms consécutives d'une même tâche. H2 exclut les fenêtres encore `unknown` (sortie de chauffe, triviale).
Brier : score du modèle calibré / score de la constante (taux de base) ; plus bas = mieux.

## H2 — la classe change-t-elle à la fenêtre suivante ?

| charge | fenêtres test | taux d'événement | AUC | précision à 50 % de rappel | Brier modèle | Brier constante |
|---|---|---|---|---|---|---|
| R1 | 11057 | 0.53 % | 0.933 | 4.2 % | 0.0052 | 0.0053 |
| R5 | 154485 | 6.94 % | 0.902 | 40.3 % | 0.0506 | 0.0646 |
| R8 | 4058 | 0.00 % | – | – | – | – |
| R9 | 4442 | 0.00 % | – | – | – | – |
| S1 | 8122 | 0.01 % | – | – | – | – |
| S2 | 3438 | 0.03 % | – | – | – | – |
| S3 | 3199 | 0.03 % | – | – | – | – |
| S5 | 2768 | 0.04 % | – | – | – | – |
| S6 | 3242 | 0.03 % | – | – | – | – |
| **toutes** | 194811 | 5.54 % | 0.918 | 38.0 % | 0.0409 | 0.0523 |

## H3 — une tâche sans réveil se réveille-t-elle à la fenêtre suivante ?

| charge | fenêtres test | taux d'événement | AUC | précision à 50 % de rappel | Brier modèle | Brier constante |
|---|---|---|---|---|---|---|
| R1 | 8764 | 6.32 % | 0.989 | 100.0 % | 0.0083 | 0.0592 |
| R5 | 1789 | 70.77 % | 0.873 | 100.0 % | 0.1366 | 0.2073 |
| R8 | 568 | 0.70 % | – | – | – | – |
| R9 | 0 | 0.00 % | – | – | – | – |
| S1 | 8017 | 0.05 % | – | – | – | – |
| S2 | 2316 | 0.13 % | – | – | – | – |
| S3 | 2058 | 0.15 % | – | – | – | – |
| S5 | 2163 | 0.14 % | – | – | – | – |
| S6 | 2107 | 0.14 % | – | – | – | – |
| **toutes** | 27782 | 6.62 % | 0.994 | 100.0 % | 0.0115 | 0.0619 |

