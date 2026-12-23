# Benchmarks shell-mcp

Campagne de mesures reproductible, sans LLM, sans sudo, sans réseau.
Le client `bencher.py` parle le **vrai protocole MCP sur stdio** au serveur réel
(PTY persistants, socket Unix, émulateur), et la couche IPC brute pour isoler le coût MCP.

## Commande unique

```sh
benchmarks/run.sh
```

Paramètres : `BENCH_STABILITY_DUREE` (défaut 1800 s), et pour `bencher.py` :
`--mode quick|full` (full : 5 répétitions, 1000 appels pour les opérations courtes,
30 s de charges continues ; volumes coûteux adaptés et échantillons toujours indiqués),
`--reps N`, `--only cold,latence,micro,flux,humain,activite,ressources`, `--out chemin`.

## Contenu

| Fichier | Rôle |
| --- | --- |
| `bencher.py` | Client benchmark MCP + IPC, campagnes latence/charge/ressources |
| `micro/` | Harness Rust : serde réel 1/10/100 Kio, pipes bruts, socket Unix écho, PTY direct |
| `stability.py` | 30 min de churn (ouvertures/fermetures/reconnexions/tampons saturés) + repos |
| `fixtures/ansi_screen.py` | Écran alternatif ANSI reproductible |
| `report.py` | Rapport Markdown + courbes depuis les JSON bruts |
| `results/` | Résultats bruts JSON/CSV, `rapport.md`, courbes PNG, profils |

## Protocole

Environnement enregistré dans chaque JSON (matériel, noyau, gouverneur CPU, versions
Rust/dépendances du `Cargo.lock`, SHA-256 du binaire — le workspace n'a pas de commit git).
Service et sessions dédiés dans des répertoires temporaires ; aucune session utilisateur touchée.
Échauffement hors statistiques. Échantillonnage ressources (campagne distincte des latences) :
`/proc/<pid>/smaps_rollup` (PSS privilégié), CPU normalisé par cœur, à 100 ms.
Aucune instrumentation ajoutée au serveur : l'impact d'instrumentation est donc nul par construction,
et les couches sont isolées par des clients distincts plutôt que par soustraction de percentiles.
