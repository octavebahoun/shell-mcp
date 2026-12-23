# shell-mcp — serveur MCP shell local en Rust

Un agent ouvre Bash, revient plusieurs appels plus tard dans **le même terminal**, et un humain peut prendre la main pendant que l'agent continue d'observer. Conçu pour Linux Ubuntu, sans interface graphique, sans LLM embarqué et **sans aucun port réseau**.

## Architecture

| Composant | Rôle |
| --- | --- |
| `shell-mcp serve` | Service local propriétaire des PTY. Écoute un socket Unix privé (dossier `0700`, jeton `0600`). |
| `shell-mcp mcp` | Adaptateur MCP sur **stdio** (stdout réservé au protocole, stderr aux diagnostics expurgés). |
| `shell-mcp attach <session_id>` | Client CLI humain : même PTY, observation et reprise de contrôle. |

```sh
# Terminal 1 — le service
shell-mcp serve

# Terminal 2 — normalement lancé par le client MCP (voir mcp.example.json)
SHELL_MCP_AGENT_ID=agent-a shell-mcp mcp

# Terminal 3 — l'humain
shell-mcp attach <session_id>
```

Choix de bibliothèques : le SDK Rust MCP officiel (`rmcp`) n'était pas disponible dans l'environnement de build hors-ligne, donc l'adaptateur implémente directement le protocole MCP sur stdio (JSON-RPC, `initialize`, `tools/list`, `tools/call`), ce qui reste interopérable avec un client MCP standard. Le PTY est créé avec `libc::openpty` + `setsid` + `TIOCSCTTY` (terminal de contrôle, gestion des tâches par Bash lui-même). L'émulateur de terminal et le tampon circulaire sont implémentés dans le projet pour n'avoir que trois dépendances : `serde`, `serde_json`, `libc`.

### Identité et droits

- L'identité de l'agent est fournie par le **lanceur de confiance** via `SHELL_MCP_AGENT_ID` ; le jeton d'accès au service est lu dans `$SHELL_MCP_RUNTIME_DIR/token` (ou `SHELL_MCP_TOKEN` / `SHELL_MCP_TOKEN_FILE`).
- Chaque appel vérifie que la session appartient à l'agent appelant. **Un `session_id` seul ne donne aucun droit** : un autre agent reçoit `FORBIDDEN`.
- Une session active par agent par défaut : `shell_open` retrouve la session existante de l'agent.
- Aucun outil MCP ne peut se déclarer humain : le rôle `human` n'est accepté que sur le canal local du client `attach`, jamais avec `via=mcp`.

## Les 11 outils MCP

`shell_open(cwd?, rows?, cols?)`, `shell_list()`, `shell_status(id)`, `shell_resize(id, rows, cols)`, `shell_execute(id, command, wait_ms?)`, `shell_read(id, cursor, max_bytes?, wait_ms?)`, `shell_write(id, text? ou keys?)`, `shell_screen(id)`, `shell_interrupt(id)`, `shell_kill(id)`, `shell_close(id)`. Si un programme ignore Ctrl+C, `shell_kill` le tue (SIGKILL) sans toucher Bash ; il rend `killed: false` quand rien ne tourne.

### Fin de commande fiable

La fin d'un appel MCP n'est **pas** la fin d'une commande. Bash est lancé avec un `--rcfile` généré qui installe un `PROMPT_COMMAND` émettant le marqueur `\x1e__MCP__:<code>:<cwd>\x1e` avant chaque prompt. Le lecteur unique du PTY intercepte ce marqueur (il ne pollue ni le tampon ni l'écran) et en déduit : commande terminée, code de sortie réel, répertoire courant. Aucune déduction depuis un `$`, un silence ou un délai. `shell_open` ne rend la main qu'une fois le premier prompt affiché, donc un `shell_execute` immédiat reçoit le vrai code de sortie (jamais celui du démarrage). Chaque `shell_execute` envoie d'abord une amorce à token unique (visible dans le flux) : seul le prompt qui la suit termine la commande, un marqueur périmé ne peut pas être attribué à tort. Si les lignes sont jetées par un avort readline avant l'amorce, le serveur libère au bout de 3 s : `busy=false` avec `exit_code=null` veut dire « exécution non prouvée », renvoyez la commande. Les marqueurs sont signés (token de session pour les prompts, token à usage unique par commande) : une sortie malveillante qui affiche un faux `\x1e__MCP__:` est rendue visible telle quelle, jamais interprétée. Si le terminal est occupé — commande en cours, ou programme lancé via `shell_write` (Vim, REPL, SSH, `sleep`…) détecté au premier plan — `shell_execute` refuse avec `SESSION_BUSY` : terminez-le (`shell_interrupt`/`shell_kill`) ou pilotez-le via `shell_write` + `shell_screen`. Ne pilotez pas une session depuis deux clients en parallèle : le garde du premier plan ne couvre que les clients séquentiels. `shell_status` donne le nom du processus **local** au premier plan (via `tcgetpgrp`, sans ses arguments) — pendant SSH, c'est `ssh`, pas le shell distant — et le cwd du Bash local.

### Sorties = données non fiables

Un lecteur unique par PTY alimente un tampon circulaire borné (`SHELL_MCP_RING_BYTES`, défaut 256 Kio) et l'émulateur. Chaque lecteur a son curseur indépendant ; une éviction est signalée par `truncated: true`. Les caractères UTF-8 fractionnés en fin de fenêtre sont retenus pour le prochain `shell_read`. Un lecteur lent ne bloque ni le PTY ni les autres sessions (les abonnés `attach` lents sont déconnectés du flux, pas les autres).

## Reprise humaine

Dans `attach` : **Ctrl-A t** prendre la main, **Ctrl-A r** rendre la main, **Ctrl-A d** se détacher. Le terminal local est restauré à la sortie (mode raw installé/restauré par RAII). Le client qui a la main transmet ses changements de dimensions.

- **AGENT** — l'agent écrit ; l'humain observe et peut prendre la main.
- **HUMAN** — seul l'humain écrit. L'agent garde `shell_list`, `shell_status`, `shell_read`, `shell_screen`. Exécution, écriture, interruption, kill, redimensionnement et fermeture reçoivent `HUMAN_IN_CONTROL`. Les dimensions ne changent pas.

Le changement de contrôle est sérialisé avec les écritures : le fil d'écriture du PTY revérifie le mode juste avant chaque écriture, donc une entrée agent encore en file lors d'une prise de main n'est **jamais rejouée**. Les octets déjà transmis au PTY ne sont pas révocables. Si l'humain se déconnecte en mode HUMAN, les écritures restent bloquées jusqu'à restitution explicite.

### Démonstration (scénario du brief)

1. L'agent ouvre une session, lance `python3 -q` via `shell_write`.
2. L'humain fait `shell-mcp attach <id>`, **Ctrl-A t**, saisit `x = 42` + Entrée.
3. L'agent observe la sortie avec `shell_read`/`shell_screen` ; sa tentative de `shell_write` est refusée (`HUMAN_IN_CONTROL`).
4. L'humain fait **Ctrl-A r**. L'agent envoie `print(x)` + Entrée et lit `42` dans le même interpréteur.

Ce scénario est exécuté automatiquement par le test d'intégration `tests/e2e.rs` (saisie humaine via le vrai protocole `attach`).

## Secrets, sudo, limites

- Aucun mot de passe n'est demandé dans un argument MCP. Ni frappes, ni contenu brut du terminal, ni environnement complet ne sont journalisés (stderr ne contient que des diagnostics expurgés). Bash démarre avec un environnement minimal (`PATH`, `TERM`, `SHELL`, `HOME`/`USER`/`LANG` hérités).
- **Avertissement** : tout secret affiché dans le PTY partagé peut être lu par l'agent (`shell_read`/`shell_screen`).
- **Sudo : désactivé par défaut, et aucun outil MCP ne l'expose.** Le chemin prévu, à activer seulement avec un canal fiable : l'humain valide localement l'exécutable et les arguments exacts à chaque demande, hors du PTY partagé, via un composant de confiance utilisant `sudo -A` et un assistant de saisie (`askpass`) contrôlé par l'hôte. Aucun mot de passe ne traverse le serveur, le tampon, l'écran ou les journaux ; aucun droit sudo réutilisable n'est accordé au shell de l'agent. Sans canal fiable, l'opération est refusée. Le test utilise un faux assistant avec un secret factice et vérifie son absence des flux observables (le serveur n'ayant aucun canal sudo, le secret ne peut pas y transiter).
- Pour SSH : gardez la vérification des clés d'hôte (`StrictHostKeyChecking`) et privilégiez une authentification par clé, sans saisie de secret dans le PTY.
- Limite d'isolation : un PTY par agent sépare l'état des terminaux, mais des processus sous le même compte Linux partagent fichiers et permissions. Ce n'est pas une barrière de sécurité entre agents de même uid. Aucun filtre de chaînes n'est utilisé comme barrière.

## Expiration et nettoyage

- Expiration : une session inactive depuis `SHELL_MCP_SESSION_TTL_SECS` (défaut 3600 s, `0` = jamais) est fermée par le service (SIGHUP au groupe de processus).
- Arrêt du service (SIGINT/SIGTERM) : toutes les sessions sont fermées, le socket est supprimé. Aucune restauration après redémarrage de la machine.
- Une déconnexion (MCP ou `attach`) détache le client ; le PTY reste vivant tant que le service tourne.

## Configuration

| Variable | Défaut | Rôle |
| --- | --- | --- |
| `SHELL_MCP_RUNTIME_DIR` | `$XDG_RUNTIME_DIR/shell-mcp` ou `/tmp/shell-mcp-<uid>` | Socket + jeton |
| `SHELL_MCP_SOCKET`, `SHELL_MCP_TOKEN_FILE`, `SHELL_MCP_TOKEN` | dérivés | Surcharge explicite |
| `SHELL_MCP_AGENT_ID` | `agent-<pid>` (avec avertissement) | Identité fournie par le lanceur |
| `SHELL_MCP_RING_BYTES` | `262144` | Capacité du tampon circulaire |
| `SHELL_MCP_SESSION_TTL_SECS` | `3600` | Expiration des sessions inactives |

Dimensions : lignes 1..300, colonnes 1..500, entières positives, sinon `INVALID_DIMENSIONS`.

## Vérification

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

Le test d'intégration démarre le vrai service et un vrai adaptateur MCP sur stdio, puis vérifie : découverte des 10 outils, persistance (`cd /tmp && export DEMO=42`), dimensions (`stty size` = `40 120`), `false` → code 1, `sleep 30` en cours + Ctrl+C, isolation entre deux agents, scénario Python avec reprise humaine, dépassement du tampon (`truncated`), et fermeture sans zombies (le service ferme ses sessions et les processus sont reapés par init).

Profilage reproductible (release, 1 puis 5 sessions, au repos et en activité ; RAM/CPU par processus, latences p50/p95 des appels hors LLM) :

```sh
scripts/profile.sh
```

Résultats réels mesurés sur la machine de développement (Ubuntu, noyau 7.0, x86_64, binaire release) : service ≈ 3,0 Mo RSS au repos comme en charge, chaque Bash ≈ 4,9 Mo RSS, latences `shell_status` p50 ≈ 0,2–0,7 ms / p95 ≈ 0,5–5 ms, `shell_execute` court p50 ≈ 10 ms (granularité de scrutation de fin de commande). Aucune estimation : relancez le script pour vos propres chiffres.

## Exemple de configuration MCP

Voir `mcp.example.json`. Branchement futur à O-Jarvis : pointer son client MCP vers la commande `shell-mcp mcp` avec un `SHELL_MCP_AGENT_ID` distinct par agent. Le projet est indépendant et ne modifie pas O-Jarvis.
