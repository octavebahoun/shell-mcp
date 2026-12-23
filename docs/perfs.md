# Performances shell-mcp

Synthèse de la campagne full du 23/12/2026 (commit `7199e00`, 11 outils).
Machine : i5-6200U 4 cœurs, Ubuntu noyau 7.0, binaire release, rustc 1.97.0.
Protocole : vrai MCP sur stdio, horloge monotone, médiane de 5 répétitions.
Détails, méthode et limites : [`benchmarks/results/rapport.md`](../benchmarks/results/rapport.md) ;
pour vos propres chiffres : `sh benchmarks/run.sh`.

## Latences (ms)

| Outil / cas | p50 | p95 |
| --- | --- | --- |
| shell_open (reprise) | 0,10 | 0,13 |
| shell_list | 0,10 | 0,13 |
| shell_status repos / occupé | 0,15 / 0,17 | 0,22 / 0,27 |
| shell_execute acceptation | 0,18 | 0,57 |
| shell_execute jusqu'à fin | 10,40 | 10,49 |
| shell_read vide / disponible | 0,11 / 3,77 | 0,14 / 4,33 |
| shell_write (REPL) / → visible | 0,17 / 10,41 | 0,43 / 10,99 |
| shell_screen normal / alternatif | 0,13 / 0,17 | 0,18 / 0,23 |
| shell_resize appel / → effectif | 0,12 / 0,24 | 0,16 / 0,31 |
| shell_interrupt appel / → retour shell | 0,31 / 1,61 | 0,97 / 2,18 |
| shell_kill à vide / appel / → retour shell | 0,13 / 0,22 / 1,55 | 0,18 / 0,64 / 1,93 |
| shell_close appel / → libéré | 0,25 / 0,24 | 0,52 / 0,69 |

Le plancher ≈ 10,4 ms des fins de commande = la granularité de scrutation du
service (10 ms), pas le coût des commandes.

## Débit (commandes `:` en boucle, 0 erreur)

| Agents | Appels/s total |
| --- | --- |
| 1 | 16,5 |
| 5 | 82,7 |
| 10 | 165,3 |

## Démarrage et mémoire

- Froid total : 42,5 ms (service 10,6 + adaptateur 10,5 + premier PTY prêt 10,5).
- Reconnexion à un PTY existant : 17,9 ms.
- RAM (PSS hors générateur) : 1 session au repos 2,11 Mio, 5 sessions 6,37 Mio,
  soit ≈ 1,1 Mio par session ; en activité : 2,22 / 6,70 Mio.
- Surcoût MCP sur `shell_status` : 0,09 ms (IPC brut) contre 0,16 ms (chaîne MCP).

## Débit du flux

Réception intégrale : 1 Kio à 35 Ko/s, 10 Kio à 317 Ko/s, 100 Kio à 3,7 Mo/s.
Au-delà du tampon de 256 Kio : troncature prévue et signalée, pas une perte.

## Stabilité 30 minutes (après correction de la fuite)

55 échantillons, 6741 cycles open/close : PSS service 0,72 → 0,78 Mio,
zombies max 0, descripteurs 11 → 6. Aucune fuite résiduelle mesurable.
