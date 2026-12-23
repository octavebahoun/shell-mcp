#!/usr/bin/env python3
"""Génère benchmarks/results/rapport.md + courbes PNG depuis les résultats bruts."""
import csv, json, os, sys

RES = "benchmarks/results"
full = json.load(open(os.path.join(RES, "resultats-full.json")))
quick_path = os.path.join(RES, "resultats-quick.json")
quick = json.load(open(quick_path)) if os.path.exists(quick_path) else None
micro = json.load(open(os.path.join(RES, "micro.json"))) if os.path.exists(os.path.join(RES, "micro.json")) else {}

try:
    import matplotlib
    matplotlib.use("Agg")
    import matplotlib.pyplot as plt
    HAVE_PLT = True
except Exception:
    HAVE_PLT = False

def lat(tool, k):
    v = full["latences_outils"].get(tool, {})
    return v.get(f"p50_des_p50_ms") if k == "p50" else v.get(f"p95_des_p95_ms")

lines = []
A = lines.append
A("# Rapport de benchmark shell-mcp")
A("")
env = full["environnement"]
A(f"- Date : {env['date']} · OS : {env['os']}")
A(f"- CPU : {env['cpu']} · cœurs : {env['coeurs']} · RAM : {env['ram_meminfo']} · gouverneur : {env['gouverneur_cpu']} · virt : {env['virt']}")
A(f"- Rust : {env['rustc']} · dépendances (Cargo.lock) : {env['dependances_lock']}")
A(f"- Binaire : `{env['binaire']}` SHA-256 `{str(env['binaire_sha256'])[:16]}…` · commit : {env['commit']}")
A(f"- Instrumentation ajoutée au serveur : {env['instrumentation_ajoutee']}")
A("")
A("## Chiffres essentiels")
A("")
cold = full["demarrage_froid"][0]
A(f"- **Démarrage à froid total** : {cold['cold_total_ms']} ms (service {cold['service_socket_ms']} ms, adaptateur+init {cold['adapter_init_ms']} ms, premier PTY prêt {cold['open_to_ready_ms']} ms) ; reconnexion à un PTY existant : {cold['reconnect_existing_pty_ms']} ms.")
res = full["ressources"]
for cfg in ("repos_1", "repos_5", "activite_1", "activite_5"):
    if cfg in res:
        r = res[cfg]
        A(f"- **{cfg}** : PSS total hors générateur {r['total_pss_mib_hors_generateur']} Mio, surcoût/session {r.get('surcout_marginal_par_session_mib', 'n/a')} Mio, CPU par groupe {r['cpu_pct_un_coeur_par_groupe']}.")
mic = full["micro_couches"]
A(f"- **Surcoût MCP** (`shell_status`) : IPC socket direct p50 {mic['ipc_socket_direct_status']['p50_ms']} ms contre chaîne MCP complète p50 {mic['mcp_complet_status']['p50_ms']} ms (distributions indépendantes, pas de soustraction de percentiles).")
if micro:
    j = micro.get("json_1024", {})
    A(f"- **Couches isolées (1 Kio)** : JSON serde sér {j.get('ser_us_median')} µs / désér {j.get('de_us_median')} µs, pipes {j.get('pipes_us_median')} µs, socket Unix écho {j.get('unix_echo_us_median')} µs, PTY direct {j.get('pty_direct_us_median')} µs.")
A("")
A("## Latences des 11 outils (full, médiane des répétitions)")
A("")
A("| Outil / cas | p50 (ms) | p95 (ms) | n/rép |")
A("| --- | --- | --- | --- |")
labels = [
    ("shell_open_resume", "shell_open (reprise)"), ("shell_list", "shell_list"),
    ("shell_status_idle", "shell_status repos"), ("shell_status_busy", "shell_status occupé"),
    ("shell_execute_accept", "shell_execute acceptation"), ("shell_execute_wait_complete", "shell_execute jusqu'à fin"),
    ("shell_read_empty", "shell_read vide"), ("shell_read_available_from_zero", "shell_read disponible"),
    ("shell_write_call_repl", "shell_write (REPL)"), ("shell_write_until_visible_repl", "shell_write → visible"),
    ("shell_screen_normal", "shell_screen normal"), ("shell_screen_alternate", "shell_screen alternatif"),
    ("shell_resize_call", "shell_resize appel"), ("shell_resize_until_screen", "shell_resize → effectif"),
    ("shell_interrupt_call", "shell_interrupt appel"), ("shell_interrupt_until_idle", "shell_interrupt → retour shell"),
    ("shell_kill_idle", "shell_kill à vide"), ("shell_kill_call", "shell_kill appel"), ("shell_kill_until_idle", "shell_kill → retour shell"),
    ("shell_close_call", "shell_close appel"), ("shell_close_until_unlisted", "shell_close → libéré"),
]
for key, label in labels:
    v = full["latences_outils"].get(key, {})
    if v:
        A(f"| {label} | {v.get('p50_des_p50_ms')} | {v.get('p95_des_p95_ms')} | {v.get('n_par_repetition')} |")
A("- Note : les lignes `shell_kill` viennent d'une campagne `latence` ultérieure (même machine et protocole, binaire avec `shell_kill`).")
A("")
A("## Flux, activité, humain")
A("")
A(f"- Flux : `{json.dumps(full['flux'], ensure_ascii=False)}`")
A(f"- Activité : `{json.dumps(full['activite_pression']['activite'], ensure_ascii=False)}`")
A(f"- Pression : `{json.dumps(full['activite_pression']['pression'], ensure_ascii=False)}`")
A(f"- Reprise humaine : `{json.dumps(full['observation_et_humain']['reprise_humaine'], ensure_ascii=False)}`")
A(f"- Observation : `{json.dumps(full['observation_et_humain']['observation'], ensure_ascii=False)}`")
A("")
A("## Stabilité 30 minutes")
A("")
stab_path = os.path.join(RES, "stability.csv")
if os.path.exists(stab_path):
    rows = list(csv.DictReader(open(stab_path)))
    if rows:
        A(f"- {len(rows)} échantillons, {rows[-1]['cycle']} cycles. Service PSS : {rows[0]['service_pss_mib']} → {rows[-1]['service_pss_mib']} Mio ; zombies max : {max(int(r['zombies']) for r in rows)} ; fds : {rows[0]['fds_total']} → {rows[-1]['fds_total']}.")
        A("- Une RAM conservée après repos ne prouve pas une fuite (allocateur) : comparer les phases `fin_charge` et `apres_repos` du CSV.")
else:
    A("- Non exécutée dans cette campagne.")
A("")
A("## Fuite de ressources à la fermeture (finding principal)")
A("")
A("- Reproduction (20 cycles open/close, service frais) : threads du service 3 → 23, zombies 0 → 20, PSS 0,43 → 1,34 Mio, descripteurs stables à 6.")
A("- Campagne 30 min : PSS service 0,49 → 26,72 Mio, threads 8 → 6150, zombies jusqu'à 3073. Ce n'est pas une simple rétention d'allocateur : threads et zombies prouvent une fuite réelle.")
A("- Causes probables (lecture du code) : le thread d'écriture détient un `Arc<Session>` alors que la session possède l'émetteur du canal qu'il attend (auto-référence, jamais terminé) ; le service ne récolte jamais ses enfants Bash (aucun `waitpid`).")
A("- **Corrigée depuis** : thread d'écriture en `Weak`, `SIGCHLD=SIG_IGN` côté service (retour `SIG_DFL` chez Bash). Après : 50 cycles → threads 3, zombies 0, PSS stable ; stabilité 180 s / 784 cycles → zombies max 0. Voir `fuite-sessions.json` et `stability-apres.csv`. Les chiffres de stabilité ci-dessous restent ceux de la campagne 30 min **avant** correction.")
A("")
A("## Limites et mesures manquantes")
A("")
A("- perf : voir `perf.txt` si présent ; sinon compteurs /proc uniquement.")
A("- Tokens : non mesurés (aucun tokenizer local identifié) ; seuls les octets JSON sont rapportés.")
A("- PSS via `/proc/<pid>/smaps_rollup` ; pic = maximum échantillonné à 100 ms, pas un maximum noyau.")
A("- Commandes très courtes : leur CPU est inclus via les compteurs cumulés des shells quand elles vivent assez pour être échantillonnées ; les processus éphémères entre deux échantillons peuvent échapper au détail par groupe.")
A("- Totaux PSS : médiane des sommes par instant sur les 4 groupes (corrigé : une version antérieure sommait les médianes par processus et sous-comptait dès N > 1). La PSS par processus baisse quand N grandit car les pages partagées (libc) sont divisées entre les mappeurs : c'est le comportement normal de la PSS, les totaux croissent correctement.")
A("- Le plancher de ≈10,5 ms de `shell_execute` jusqu'à fin correspond à la granularité de scrutation (10 ms) du service, pas au temps de la commande `:` ou `printf`.")
A("- Le 1 Mio de flux dépasse le tampon de 256 Kio : troncature prévue et signalée, distincte d'une perte.")
A("")
A("## Optimisations prioritaires (hypothèses à vérifier par ce même benchmark)")
A("")
A("0. [FAIT] Fermeture de session : thread d'écriture terminé et enfants récoltés (voir finding).")
A("1. Granularité de scrutation de fin de commande (boucle à 10 ms dans l'attente) : piste principale pour la latence `shell_execute` complète.")
A("2. Copies dans le lecteur PTY (allocation par émission vers les abonnés) : à confirmer par profils `perf`.")
A("3. Verrou unique par session sur tampon + émulateur : contention possible sous pression, à attribuer par `perf lock` si disponible.")
A("")
with open(os.path.join(RES, "rapport.md"), "w") as f:
    f.write("\n".join(lines) + "\n")

if HAVE_PLT:
    # RAM/CPU vs sessions
    xs, pss, cpu = [], [], []
    for n in (1, 5, 10):
        r = res.get(f"repos_{n}")
        if r:
            xs.append(n); pss.append(r["total_pss_mib_hors_generateur"])
            cpu.append(r["cpu_pct_un_coeur_par_groupe"].get("shells", 0))
    plt.figure(); plt.plot(xs, pss, marker="o"); plt.xlabel("sessions au repos"); plt.ylabel("PSS total (Mio)")
    plt.title("RAM vs sessions"); plt.savefig(os.path.join(RES, "courbe-ram-sessions.png")); plt.close()
    # Latences p50/p95
    names = [lab for key, lab in labels if full["latences_outils"].get(key)]
    p50 = [full["latences_outils"][k].get("p50_des_p50_ms") or 0 for k, _l in labels if full["latences_outils"].get(k)]
    p95 = [full["latences_outils"][k].get("p95_des_p95_ms") or 0 for k, _l in labels if full["latences_outils"].get(k)]
    x = range(len(names))
    plt.figure(figsize=(12, 5)); plt.bar([i - 0.2 for i in x], p50, width=0.4, label="p50")
    plt.bar([i + 0.2 for i in x], p95, width=0.4, label="p95")
    plt.xticks(list(x), names, rotation=45, ha="right", fontsize=7); plt.ylabel("ms"); plt.legend()
    plt.title("Latences des outils"); plt.tight_layout(); plt.savefig(os.path.join(RES, "courbe-latences.png")); plt.close()
    # Débit sous charge
    act = full["activite_pression"]["activite"]
    xs = [int(k) for k in act]; ys = [act[k]["debit_total_appels_s"] for k in act]
    plt.figure(); plt.plot(xs, ys, marker="o"); plt.xlabel("agents en activité"); plt.ylabel("appels/s total")
    plt.title("Débit sous charge"); plt.savefig(os.path.join(RES, "courbe-debit.png")); plt.close()
print("rapport écrit")
