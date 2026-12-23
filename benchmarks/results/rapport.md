# Rapport de benchmark shell-mcp

- Date : 2026-12-18T04:29:18+0100 · OS : Linux precieux-HP-ProBook-650-G1 7.0.0-48-generic #48-Ubuntu SMP PREEMPT_DYNAMIC Wed Dec  2 13:12:37 UTC 2026 x86_64 GNU/Linux
- CPU : Intel(R) Core(TM) i5-6200U CPU @ 2.30GHz · cœurs : 4 · RAM : 7481532 kB · gouverneur : powersave · virt : none
- Rust : rustc 1.97.0 (2d8144b78 2026-07-07) · dépendances (Cargo.lock) : {'serde': '1.0.230', 'serde_json': '1.0.157', 'libc': '0.2.191'}
- Binaire : `./target/release/shell-mcp` SHA-256 `a6f406e0090264b4…` · commit : aucun (workspace sans dépôt git) ; binaire identifié par SHA-256
- Instrumentation ajoutée au serveur : aucune dans le serveur ; impact nul par construction

## Chiffres essentiels

- **Démarrage à froid total** : 32.569 ms (service 10.665 ms, adaptateur+init 10.765 ms, premier PTY prêt 10.374 ms) ; reconnexion à un PTY existant : 8.192 ms.
- **repos_1** : PSS total hors générateur 2.522 Mio, surcoût/session 1.686 Mio, CPU par groupe {'service': 0.2, 'adaptateurs': 0.0, 'shells': 0.0, 'commandes': 0.0}.
- **repos_5** : PSS total hors générateur 6.647 Mio, surcoût/session 1.162 Mio, CPU par groupe {'service': 0.4, 'adaptateurs': 0.0, 'shells': 0.0, 'commandes': 0.0}.
- **activite_1** : PSS total hors générateur 2.628 Mio, surcoût/session n/a Mio, CPU par groupe {'service': 2.4, 'adaptateurs': 0.8, 'shells': 7.2, 'commandes': 0.0}.
- **activite_5** : PSS total hors générateur 6.929 Mio, surcoût/session n/a Mio, CPU par groupe {'service': 6.0, 'adaptateurs': 1.8, 'shells': 18.2, 'commandes': 0.0}.
- **Surcoût MCP** (`shell_status`) : IPC socket direct p50 0.087 ms contre chaîne MCP complète p50 0.139 ms (distributions indépendantes, pas de soustraction de percentiles).
- **Couches isolées (1 Kio)** : JSON serde sér 1.799 µs / désér 2.466 µs, pipes 12.293 µs, socket Unix écho 13.689 µs, PTY direct 83.299 µs.

## Latences des 11 outils (full, médiane des répétitions)

| Outil / cas | p50 (ms) | p95 (ms) | n/rép |
| --- | --- | --- | --- |
| shell_open (reprise) | 0.105 | 0.164 | 1000 |
| shell_list | 0.098 | 0.167 | 1000 |
| shell_status repos | 0.145 | 0.25 | 1000 |
| shell_status occupé | 0.132 | 0.273 | 50 |
| shell_execute acceptation | 0.2 | 0.394 | 200 |
| shell_execute jusqu'à fin | 10.515 | 11.204 | 200 |
| shell_read vide | 0.11 | 0.182 | 1000 |
| shell_read disponible | 1.809 | 2.39 | 30 |
| shell_write (REPL) | 0.246 | 0.94 | 30 |
| shell_write → visible | 10.502 | 12.718 | 30 |
| shell_screen normal | 0.128 | 0.218 | 1000 |
| shell_screen alternatif | 0.147 | 0.267 | 50 |
| shell_resize appel | 0.13 | 0.204 | 500 |
| shell_resize → effectif | 0.176 | 0.295 | 30 |
| shell_interrupt appel | 0.343 | 0.818 | 30 |
| shell_interrupt → retour shell | 1.784 | 3.548 | 30 |
| shell_kill à vide | 0.136 | 0.382 | 1000 |
| shell_kill appel | 0.25 | 0.855 | 30 |
| shell_kill → retour shell | 1.612 | 3.402 | 30 |
| shell_close appel | 0.288 | 0.872 | 30 |
| shell_close → libéré | 0.253 | 0.663 | 30 |
- Note : les lignes `shell_kill` viennent d'une campagne `latence` ultérieure (même machine et protocole, binaire avec `shell_kill`).

## Flux, activité, humain

- Flux : `{"1024": {"bytes_utiles": 1131, "attendu_octets_texte": 1024, "premier_octet_ms": 10.518, "reception_integrale_ms": 33.022, "debit_octets_s": 34249, "truncated": false, "classification": "ok", "queue_verifiee": true}, "10240": {"bytes_utiles": 10350, "attendu_octets_texte": 10240, "premier_octet_ms": 10.682, "reception_integrale_ms": 34.509, "debit_octets_s": 299921, "truncated": false, "classification": "ok", "queue_verifiee": true}, "102400": {"bytes_utiles": 105837, "attendu_octets_texte": 102400, "premier_octet_ms": 0.488, "reception_integrale_ms": 43.915, "debit_octets_s": 2410030, "truncated": false, "classification": "ok", "queue_verifiee": true}, "1048576": {"bytes_utiles": 630241, "attendu_octets_texte": 1048576, "premier_octet_ms": 2.292, "reception_integrale_ms": 60.478, "debit_octets_s": 10421019, "truncated": true, "classification": "troncature_prevue_tampon_256Kio", "queue_verifiee": true}}`
- Activité : `{"1": {"duree_s": 30, "appels_par_agent": {"0": 493}, "erreurs": {"0": 0}, "latence_execute_wait": {"n": 493, "errors": 0, "min_ms": 10.292, "p50_ms": 10.581, "p95_ms": 11.081, "p99_ms": 13.013, "max_ms": 33.151, "mean_ms": 10.712}, "debit_total_appels_s": 16.4}, "5": {"duree_s": 30, "appels_par_agent": {"0": 491, "1": 493, "2": 491, "3": 492, "4": 492}, "erreurs": {"0": 0, "1": 0, "2": 0, "3": 0, "4": 0}, "latence_execute_wait": {"n": 2459, "errors": 0, "min_ms": 10.237, "p50_ms": 10.513, "p95_ms": 12.417, "p99_ms": 16.674, "max_ms": 42.426, "mean_ms": 10.846}, "debit_total_appels_s": 82.0}, "10": {"duree_s": 30, "appels_par_agent": {"0": 486, "1": 487, "2": 488, "3": 487, "4": 488, "5": 487, "6": 488, "7": 488, "8": 488, "9": 488}, "erreurs": {"0": 0, "1": 0, "2": 0, "3": 0, "4": 0, "5": 0, "6": 0, "7": 0, "8": 0, "9": 0}, "latence_execute_wait": {"n": 4875, "errors": 0, "min_ms": 0.698, "p50_ms": 10.484, "p95_ms": 14.345, "p99_ms": 26.68, "max_ms": 69.089, "mean_ms": 11.252}, "debit_total_appels_s": 162.5}}`
- Pression : `{"producteur_cycles_seq200": 739, "status_autres_sous_pression": {"n": 2187, "errors": 0, "min_ms": 0.149, "p50_ms": 0.405, "p95_ms": 3.949, "p99_ms": 8.276, "max_ms": 30.183, "mean_ms": 1.037}}`
- Reprise humaine : `{"prise_human_take_ms": 0.217, "rejet_agent_en_human": {"is_error": true, "code_ok": true, "latence_ms": 0.217}, "observation_pendant_human": {"lu": 0, "exemple": ""}, "ecriture_humaine_visible_par_agent": true, "blocage_apres_deconnexion_humaine": {"is_error": true, "latence_ms": 0.137}, "restitution_human_give_ms": 0.11, "print_x_apres_restitution_contient_42": true, "aucune_ecriture_agent_rejouee": true}`
- Observation : `{"lecture_incrementale_20_appels": {"json_octets": 9828, "texte_utile_octets": 957}, "screen_20_appels": {"json_octets": 12700, "texte_ecran_octets": 1860}, "tokens": "non mesurés (aucun tokenizer local identifié) : octets rapportés"}`

## Stabilité 30 minutes

- 61 échantillons, 7675 cycles. Service PSS : 0.491 → 26.72 Mio ; zombies max : 3073 ; fds : 11 → 9.
- Une RAM conservée après repos ne prouve pas une fuite (allocateur) : comparer les phases `fin_charge` et `apres_repos` du CSV.

## Fuite de ressources à la fermeture (finding principal)

- Reproduction (20 cycles open/close, service frais) : threads du service 3 → 23, zombies 0 → 20, PSS 0,43 → 1,34 Mio, descripteurs stables à 6.
- Campagne 30 min : PSS service 0,49 → 26,72 Mio, threads 8 → 6150, zombies jusqu'à 3073. Ce n'est pas une simple rétention d'allocateur : threads et zombies prouvent une fuite réelle.
- Causes probables (lecture du code) : le thread d'écriture détient un `Arc<Session>` alors que la session possède l'émetteur du canal qu'il attend (auto-référence, jamais terminé) ; le service ne récolte jamais ses enfants Bash (aucun `waitpid`).
- **Corrigée depuis** : thread d'écriture en `Weak`, `SIGCHLD=SIG_IGN` côté service (retour `SIG_DFL` chez Bash). Après : 50 cycles → threads 3, zombies 0, PSS stable ; stabilité 180 s / 784 cycles → zombies max 0. Voir `fuite-sessions.json` et `stability-apres.csv`. Les chiffres de stabilité ci-dessous restent ceux de la campagne 30 min **avant** correction.

## Limites et mesures manquantes

- perf : voir `perf.txt` si présent ; sinon compteurs /proc uniquement.
- Tokens : non mesurés (aucun tokenizer local identifié) ; seuls les octets JSON sont rapportés.
- PSS via `/proc/<pid>/smaps_rollup` ; pic = maximum échantillonné à 100 ms, pas un maximum noyau.
- Commandes très courtes : leur CPU est inclus via les compteurs cumulés des shells quand elles vivent assez pour être échantillonnées ; les processus éphémères entre deux échantillons peuvent échapper au détail par groupe.
- Totaux PSS : médiane des sommes par instant sur les 4 groupes (corrigé : une version antérieure sommait les médianes par processus et sous-comptait dès N > 1). La PSS par processus baisse quand N grandit car les pages partagées (libc) sont divisées entre les mappeurs : c'est le comportement normal de la PSS, les totaux croissent correctement.
- Le plancher de ≈10,5 ms de `shell_execute` jusqu'à fin correspond à la granularité de scrutation (10 ms) du service, pas au temps de la commande `:` ou `printf`.
- Le 1 Mio de flux dépasse le tampon de 256 Kio : troncature prévue et signalée, distincte d'une perte.

## Optimisations prioritaires (hypothèses à vérifier par ce même benchmark)

0. [FAIT] Fermeture de session : thread d'écriture terminé et enfants récoltés (voir finding).
1. Granularité de scrutation de fin de commande (boucle à 10 ms dans l'attente) : piste principale pour la latence `shell_execute` complète.
2. Copies dans le lecteur PTY (allocation par émission vers les abonnés) : à confirmer par profils `perf`.
3. Verrou unique par session sur tampon + émulateur : contention possible sous pression, à attribuer par `perf lock` si disponible.

