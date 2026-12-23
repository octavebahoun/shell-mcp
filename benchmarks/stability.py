#!/usr/bin/env python3
"""Campagne de stabilité : churn ouvertures/fermetures/reconnexions, tampons
saturés, échantillonnage mémoire/fds/threads/zombies toutes les 30 s.
Usage : stability.py [--duree 1800] [--intervalle 30] [--out stability.csv]
"""
import argparse, csv, os, sys, time
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from bencher import Mcp, Svc, open_ready, proc_info, children_of  # noqa: E402
import tempfile, subprocess  # noqa: E402

ap = argparse.ArgumentParser()
ap.add_argument("--duree", type=int, default=1800)
ap.add_argument("--intervalle", type=int, default=30)
ap.add_argument("--repos-final", type=int, default=60)
ap.add_argument("--out", default="benchmarks/results/stability.csv")
args = ap.parse_args()

runtime = tempfile.mkdtemp(prefix="shellmcp-stab-")
svc = Svc(runtime)
rows = []
t0 = time.time()
cycle = 0
m = Mcp(runtime, "stab-agent"); m.init()
sid = open_ready(m)["session_id"]

def snapshot(phase):
    svc_info = proc_info(svc.proc.pid)
    shells = children_of(svc.proc.pid)
    zombies = 0
    pss_shells = 0.0
    fds = svc_info.get("fds") or 0
    threads = svc_info.get("num_threads") or 0
    for pid in shells:
        i = proc_info(pid)
        if i.get("state") == "Z":
            zombies += 1
        pss_shells += i.get("Pss") or 0
        fds += i.get("fds") or 0
        threads += i.get("num_threads") or 0
    return {"t_s": round(time.time() - t0, 1), "phase": phase, "cycle": cycle,
            "service_pss_mib": round(svc_info.get("Pss") or 0, 3),
            "shells_pss_mib": round(pss_shells, 3), "shells": len(shells),
            "fds_total": fds, "threads_total": threads, "zombies": zombies}

next_sample = time.time()
while time.time() - t0 < args.duree:
    cycle += 1
    # churn : ferme et rouvre, sature le tampon, se reconnecte
    try:
        m.call("shell_close", {"id": sid})
        sid = open_ready(m)["session_id"]
        m.call_ok("shell_execute", {"id": sid, "command": "seq 1 3000", "wait_ms": 8000})
        if cycle % 5 == 0:
            m.close()
            m = Mcp(runtime, "stab-agent"); m.init()
            sid = m.call_ok("shell_open", {})["session_id"]
    except Exception as e:
        print(f"cycle {cycle}: {e}", file=sys.stderr)
    if time.time() >= next_sample:
        rows.append(snapshot("charge"))
        next_sample = time.time() + args.intervalle
    time.sleep(0.2)

rows.append(snapshot("fin_charge"))
# repos final : sessions fermées, on observe la mémoire conservée
try:
    m.call("shell_close", {"id": sid})
except Exception:
    pass
time.sleep(args.repos_final)
rows.append(snapshot("apres_repos"))
m.close(); svc.stop()
with open(args.out, "w", newline="") as f:
    w = csv.DictWriter(f, fieldnames=list(rows[0].keys()))
    w.writeheader(); w.writerows(rows)
subprocess.run(["rm", "-rf", runtime])
print(f"stabilité écrite dans {args.out} ({len(rows)} échantillons, {cycle} cycles)")
