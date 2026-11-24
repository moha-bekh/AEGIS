# EXP-00 — prédictibilité hors ligne (`20261115T061925Z-phase15-capture`, condition `eevdf`)

Apprentissage sur le tour r1, évaluation sur r2. Fenêtres de 100 ms consécutives d'une même tâche. H2 exclut les fenêtres encore `unknown` (sortie de chauffe, triviale).
Brier : score du modèle calibré / score de la constante (taux de base) ; plus bas = mieux.

## H2 — la classe change-t-elle à la fenêtre suivante ?

| charge | fenêtres test | taux d'événement | AUC | précision à 50 % de rappel | Brier modèle | Brier constante |
|---|---|---|---|---|---|---|
| R1 | 11702 | 0.44 % | 0.950 | 5.7 % | 0.0043 | 0.0044 |
| R5 | 88098 | 0.15 % | 0.984 | 33.2 % | 0.0014 | 0.0015 |
| R8 | 3843 | 0.00 % | – | – | – | – |
| R9 | 4442 | 0.00 % | – | – | – | – |
| S1 | 8336 | 0.01 % | – | – | – | – |
| S2 | 3388 | 0.03 % | – | – | – | – |
| S3 | 3376 | 0.03 % | – | – | – | – |
| S5 | 2833 | 0.04 % | – | – | – | – |
| S6 | 3424 | 0.03 % | – | – | – | – |
| **toutes** | 129442 | 0.14 % | 0.974 | 7.6 % | 0.0014 | 0.0014 |

## H3 — une tâche sans réveil se réveille-t-elle à la fenêtre suivante ?

| charge | fenêtres test | taux d'événement | AUC | précision à 50 % de rappel | Brier modèle | Brier constante |
|---|---|---|---|---|---|---|
| R1 | 8671 | 0.13 % | 0.766 | 0.4 % | 0.0013 | 0.0013 |
| R5 | 304 | 37.17 % | 0.856 | 98.3 % | 0.1434 | 0.2381 |
| R8 | 293 | 0.68 % | – | – | – | – |
| R9 | 0 | 0.00 % | – | – | – | – |
| S1 | 8215 | 0.00 % | – | – | – | – |
| S2 | 2248 | 0.00 % | – | – | – | – |
| S3 | 2249 | 0.00 % | – | – | – | – |
| S5 | 2223 | 0.00 % | – | – | – | – |
| S6 | 2281 | 0.00 % | – | – | – | – |
| **toutes** | 26484 | 0.48 % | 0.976 | 88.7 % | 0.0043 | 0.0047 |

