# Rapport de benchmark shell-mcp

- Date : 2026-12-23T15:26:16+0100 · OS : Linux precieux-HP-ProBook-650-G1 7.0.0-48-generic #48-Ubuntu SMP PREEMPT_DYNAMIC Wed Dec  2 13:12:37 UTC 2026 x86_64 GNU/Linux
- CPU : Intel(R) Core(TM) i5-6200U CPU @ 2.30GHz · cœurs : 4 · RAM : 7481536 kB · gouverneur : powersave · virt : none
- Rust : rustc 1.97.0 (2d8144b78 2026-07-07) · dépendances (Cargo.lock) : {'serde': '1.0.230', 'serde_json': '1.0.157', 'libc': '0.2.191'}
- Binaire : `./target/release/shell-mcp` SHA-256 `df9e40a599baedda…` · commit : 7199e00 (+modifs non commitées)
- Instrumentation ajoutée au serveur : aucune dans le serveur ; impact nul par construction

## Chiffres essentiels

- **Démarrage à froid total** : 42.531 ms (service 10.609 ms, adaptateur+init 10.525 ms, premier PTY prêt 10.474 ms) ; reconnexion à un PTY existant : 17.905 ms.
- **repos_1** : PSS total hors générateur 2.11 Mio, surcoût/session 1.252 Mio, CPU par groupe {'service': 0.0, 'adaptateurs': 0.0, 'shells': 0.0, 'commandes': 0.0}.
- **repos_5** : PSS total hors générateur 6.367 Mio, surcoût/session 1.102 Mio, CPU par groupe {'service': 0.2, 'adaptateurs': 0.0, 'shells': 0.0, 'commandes': 0.0}.
- **activite_1** : PSS total hors générateur 2.223 Mio, surcoût/session n/a Mio, CPU par groupe {'service': 3.2, 'adaptateurs': 0.8, 'shells': 12.2, 'commandes': 0.0}.
- **activite_5** : PSS total hors générateur 6.702 Mio, surcoût/session n/a Mio, CPU par groupe {'service': 9.2, 'adaptateurs': 2.6, 'shells': 39.0, 'commandes': 0.0}.
- **Surcoût MCP** (`shell_status`) : IPC socket direct p50 0.091 ms contre chaîne MCP complète p50 0.163 ms (distributions indépendantes, pas de soustraction de percentiles).
- **Couches isolées (1 Kio)** : JSON serde sér 1.172 µs / désér 1.349 µs, pipes 12.734 µs, socket Unix écho 17.495 µs, PTY direct 62.857 µs.

## Latences des 11 outils (full, médiane des répétitions)

| Outil / cas | p50 (ms) | p95 (ms) | n/rép |
| --- | --- | --- | --- |
| shell_open (reprise) | 0.104 | 0.128 | 1000 |
| shell_list | 0.1 | 0.126 | 1000 |
| shell_status repos | 0.15 | 0.218 | 1000 |
| shell_status occupé | 0.166 | 0.268 | 50 |
| shell_execute acceptation | 0.178 | 0.574 | 200 |
| shell_execute jusqu'à fin | 10.398 | 10.491 | 200 |
| shell_read vide | 0.111 | 0.137 | 1000 |
| shell_read disponible | 3.766 | 4.326 | 30 |
| shell_write (REPL) | 0.172 | 0.43 | 30 |
| shell_write → visible | 10.407 | 10.992 | 30 |
| shell_screen normal | 0.132 | 0.175 | 1000 |
| shell_screen alternatif | 0.17 | 0.231 | 50 |
| shell_resize appel | 0.118 | 0.162 | 500 |
| shell_resize → effectif | 0.241 | 0.314 | 30 |
| shell_interrupt appel | 0.309 | 0.969 | 30 |
| shell_interrupt → retour shell | 1.606 | 2.183 | 30 |
| shell_kill à vide | 0.13 | 0.182 | 1000 |
| shell_kill appel | 0.22 | 0.641 | 30 |
| shell_kill → retour shell | 1.546 | 1.93 | 30 |
| shell_close appel | 0.245 | 0.518 | 30 |
| shell_close → libéré | 0.236 | 0.69 | 30 |

## Flux, activité, humain

- Flux : `{"1024": {"bytes_utiles": 1198, "attendu_octets_texte": 1024, "premier_octet_ms": 10.554, "reception_integrale_ms": 34.179, "debit_octets_s": 35050, "truncated": false, "classification": "ok", "queue_verifiee": true}, "10240": {"bytes_utiles": 10417, "attendu_octets_texte": 10240, "premier_octet_ms": 10.579, "reception_integrale_ms": 32.821, "debit_octets_s": 317390, "truncated": false, "classification": "ok", "queue_verifiee": true}, "102400": {"bytes_utiles": 106092, "attendu_octets_texte": 102400, "premier_octet_ms": 0.494, "reception_integrale_ms": 28.961, "debit_octets_s": 3663238, "truncated": false, "classification": "ok", "queue_verifiee": true}, "1048576": {"bytes_utiles": 892717, "attendu_octets_texte": 1048576, "premier_octet_ms": 2.456, "reception_integrale_ms": 59.842, "debit_octets_s": 14917887, "truncated": true, "classification": "troncature_prevue_tampon_256Kio", "queue_verifiee": true}}`
- Activité : `{"1": {"duree_s": 30, "appels_par_agent": {"0": 496}, "erreurs": {"0": 0}, "latence_execute_wait": {"n": 496, "errors": 0, "min_ms": 10.302, "p50_ms": 10.451, "p95_ms": 10.53, "p99_ms": 10.556, "max_ms": 24.509, "mean_ms": 10.473}, "debit_total_appels_s": 16.5}, "5": {"duree_s": 30, "appels_par_agent": {"0": 496, "1": 496, "2": 496, "3": 496, "4": 496}, "erreurs": {"0": 0, "1": 0, "2": 0, "3": 0, "4": 0}, "latence_execute_wait": {"n": 2480, "errors": 0, "min_ms": 10.24, "p50_ms": 10.378, "p95_ms": 10.599, "p99_ms": 11.199, "max_ms": 23.149, "mean_ms": 10.423}, "debit_total_appels_s": 82.7}, "10": {"duree_s": 30, "appels_par_agent": {"0": 496, "1": 496, "2": 496, "3": 496, "4": 496, "5": 496, "6": 496, "7": 496, "8": 496, "9": 496}, "erreurs": {"0": 0, "1": 0, "2": 0, "3": 0, "4": 0, "5": 0, "6": 0, "7": 0, "8": 0, "9": 0}, "latence_execute_wait": {"n": 4960, "errors": 0, "min_ms": 0.976, "p50_ms": 10.365, "p95_ms": 10.687, "p99_ms": 11.528, "max_ms": 16.314, "mean_ms": 10.409}, "debit_total_appels_s": 165.3}}`
- Pression : `{"producteur_cycles_seq200": 960, "status_autres_sous_pression": {"n": 2706, "errors": 0, "min_ms": 0.163, "p50_ms": 0.254, "p95_ms": 0.623, "p99_ms": 1.77, "max_ms": 6.003, "mean_ms": 0.325}}`
- Reprise humaine : `{"prise_human_take_ms": 0.095, "rejet_agent_en_human": {"is_error": true, "code_ok": true, "latence_ms": 0.169}, "observation_pendant_human": {"lu": 0, "exemple": ""}, "ecriture_humaine_visible_par_agent": true, "blocage_apres_deconnexion_humaine": {"is_error": true, "latence_ms": 0.122}, "restitution_human_give_ms": 0.081, "print_x_apres_restitution_contient_42": true, "aucune_ecriture_agent_rejouee": true}`
- Observation : `{"lecture_incrementale_20_appels": {"json_octets": 10202, "texte_utile_octets": 1088}, "screen_20_appels": {"json_octets": 12700, "texte_ecran_octets": 1860}, "tokens": "non mesurés (aucun tokenizer local identifié) : octets rapportés"}`

## Stabilité 30 minutes

- 55 échantillons, 6741 cycles. Service PSS : 0.723 → 0.783 Mio ; zombies max : 0 ; fds : 11 → 6.
- Une RAM conservée après repos ne prouve pas une fuite (allocateur) : comparer les phases `fin_charge` et `apres_repos` du CSV.

## Fuite de ressources à la fermeture (finding principal)

- Reproduction (20 cycles open/close, service frais) : threads du service 3 → 23, zombies 0 → 20, PSS 0,43 → 1,34 Mio, descripteurs stables à 6.
- Campagne 30 min : PSS service 0,49 → 26,72 Mio, threads 8 → 6150, zombies jusqu'à 3073. Ce n'est pas une simple rétention d'allocateur : threads et zombies prouvent une fuite réelle.
- Causes probables (lecture du code) : le thread d'écriture détient un `Arc<Session>` alors que la session possède l'émetteur du canal qu'il attend (auto-référence, jamais terminé) ; le service ne récolte jamais ses enfants Bash (aucun `waitpid`).
- **Corrigée depuis** : thread d'écriture en `Weak`, `SIGCHLD=SIG_IGN` côté service (retour `SIG_DFL` chez Bash). Preuves : 50 cycles → threads 3, zombies 0, PSS stable ; stabilité 180 s / 784 cycles → zombies max 0 (voir `fuite-sessions.json` et `stability-apres.csv`) ; la section Stabilité ci-dessus vient d'une campagne 30 min **après** correction.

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

