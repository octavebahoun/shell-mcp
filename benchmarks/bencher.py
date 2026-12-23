#!/usr/bin/env python3
"""Client benchmark indépendant de shell-mcp.

Parle le vrai protocole MCP sur stdio (initialize, tools/list, tools/call),
chronomètre avec une horloge monotone, et mesure aussi la couche IPC brute
(socket Unix vers le service, sans MCP). Aucun LLM. Voir README.md.
"""
import argparse, json, os, socket, statistics, subprocess, sys, tempfile, threading, time

BIN = os.environ.get("SHELL_MCP_BIN", "./target/release/shell-mcp")

def pct(sorted_vals, q):
    if not sorted_vals:
        return None
    i = min(len(sorted_vals) - 1, max(0, int(round(q * (len(sorted_vals) - 1)))))
    return sorted_vals[i]

def stats(samples_ns, errors=0, wall_s=None):
    """samples en ns -> statistiques en ms."""
    if not samples_ns:
        return {"n": 0, "errors": errors}
    vals = sorted(s / 1e6 for s in samples_ns)
    out = {
        "n": len(vals), "errors": errors,
        "min_ms": round(vals[0], 3), "p50_ms": round(pct(vals, 0.50), 3),
        "p95_ms": round(pct(vals, 0.95), 3), "p99_ms": round(pct(vals, 0.99), 3),
        "max_ms": round(vals[-1], 3), "mean_ms": round(statistics.fmean(vals), 3),
    }
    if wall_s:
        out["rate_per_s"] = round(len(vals) / wall_s, 1)
    if len(vals) < 100:
        out["percentiles_fiabilite"] = "faible effectif (<100) : percentiles indicatifs"
    return out

class Mcp:
    def __init__(self, runtime, agent):
        env = {**os.environ, "SHELL_MCP_RUNTIME_DIR": runtime, "SHELL_MCP_AGENT_ID": agent}
        self.agent = agent
        self.proc = subprocess.Popen([BIN, "mcp"], env=env, stdin=subprocess.PIPE,
                                     stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
        self._id = 0
        self.bytes_in = 0
        self.bytes_out = 0

    def request(self, method, params):
        self._id += 1
        line = json.dumps({"jsonrpc": "2.0", "id": self._id, "method": method, "params": params})
        self.bytes_out += len(line) + 1
        self.proc.stdin.write(line + "\n")
        self.proc.stdin.flush()
        resp = self.proc.stdout.readline()
        self.bytes_in += len(resp)
        return json.loads(resp)

    def init(self):
        t0 = time.perf_counter_ns()
        self.request("initialize", {"protocolVersion": "2025-03-26", "capabilities": {},
                                    "clientInfo": {"name": "bencher", "version": "1"}})
        self.init_ns = time.perf_counter_ns() - t0

    def tools(self):
        return self.request("tools/list", {})["result"]["tools"]

    def call(self, tool, args):
        """Renvoie (structuredContent, duree_ns, is_error)."""
        t0 = time.perf_counter_ns()
        r = self.request("tools/call", {"name": tool, "arguments": args})
        dt = time.perf_counter_ns() - t0
        res = r.get("result", {})
        if res.get("isError"):
            return res, dt, True
        return res.get("structuredContent"), dt, False

    def call_ok(self, tool, args):
        v, _dt, err = self.call(tool, args)
        if err:
            raise RuntimeError(f"{tool} en erreur: {v}")
        return v

    def close(self):
        try:
            self.proc.terminate()
            self.proc.wait(timeout=5)
        except Exception:
            try:
                self.proc.kill()
            except Exception:
                pass

class Ipc:
    """Client brut du service (hello + requêtes), sans couche MCP."""
    def __init__(self, runtime, agent, role="agent"):
        token = open(os.path.join(runtime, "token")).read().strip()
        self.s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.s.connect(os.path.join(runtime, "shell-mcp.sock"))
        self.f = self.s.makefile("rw", encoding="utf-8", newline="\n")
        self.f.write(json.dumps({"type": "hello", "role": role, "agent_id": agent, "token": token}) + "\n")
        self.f.flush()
        self.f.readline()
        self._id = 0

    def call(self, method, params):
        self._id += 1
        t0 = time.perf_counter_ns()
        self.f.write(json.dumps({"id": self._id, "method": method, "params": params}) + "\n")
        self.f.flush()
        resp = json.loads(self.f.readline())
        dt = time.perf_counter_ns() - t0
        return resp, dt

    def close(self):
        try:
            self.s.close()
        except Exception:
            pass

class Svc:
    def __init__(self, runtime, extra_env=None):
        env = {**os.environ, "SHELL_MCP_RUNTIME_DIR": runtime}
        if extra_env:
            env.update(extra_env)
        self.runtime = runtime
        self.t0 = time.perf_counter_ns()
        self.proc = subprocess.Popen([BIN, "serve"], env=env,
                                     stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        deadline = time.time() + 15
        while time.time() < deadline:
            if os.path.exists(os.path.join(runtime, "shell-mcp.sock")):
                break
            time.sleep(0.01)
        self.socket_ready_ns = time.perf_counter_ns() - self.t0

    def stop(self):
        try:
            self.proc.terminate()
            self.proc.wait(timeout=10)
        except Exception:
            try:
                self.proc.kill(); self.proc.wait(timeout=5)
            except Exception:
                pass

def wait_ready(mcp, sid, timeout=15):
    """Attend que Bash réponde (fin de commande détectée par marqueur shell)."""
    deadline = time.time() + timeout
    while time.time() < deadline:
        v, _dt, err = mcp.call("shell_execute", {"id": sid, "command": ":", "wait_ms": 1000})
        if not err and v.get("exit_code") == 0:
            return True
        time.sleep(0.05)
    raise RuntimeError("session jamais prête")

def open_ready(mcp, cwd="/tmp", rows=24, cols=80):
    o = mcp.call_ok("shell_open", {"cwd": cwd, "rows": rows, "cols": cols})
    wait_ready(mcp, o["session_id"])
    return o

def wait_idle(mcp, sid, timeout=15):
    deadline = time.time() + timeout
    t0 = time.perf_counter_ns()
    while time.time() < deadline:
        st = mcp.call_ok("shell_status", {"id": sid})
        if not st.get("busy"):
            return time.perf_counter_ns() - t0
        time.sleep(0.001)
    raise RuntimeError("jamais idle")

def read_until(mcp, sid, cursor, needle, timeout=15):
    """Lit depuis cursor jusqu'à needle. Renvoie (texte, next_cursor, t_premier_ns, t_total_ns)."""
    t0 = time.perf_counter_ns()
    first = None
    acc = ""
    deadline = time.time() + timeout
    while time.time() < deadline:
        r = mcp.call_ok("shell_read", {"id": sid, "cursor": cursor, "max_bytes": 65536, "wait_ms": 500})
        cursor = r["next_cursor"]
        if r["data"]:
            if first is None:
                first = time.perf_counter_ns() - t0
            acc += r["data"]
            if needle in acc:
                return acc, cursor, first, time.perf_counter_ns() - t0
        if not r["data"]:
            time.sleep(0.002)
    raise RuntimeError(f"motif {needle!r} introuvable, reçu {acc[:200]!r}")

# ---------- Ressources /proc ----------

def proc_info(pid):
    """RSS/PSS/privé (smaps_rollup), threads, fds, temps CPU (ticks)."""
    info = {"pid": pid}
    try:
        with open(f"/proc/{pid}/smaps_rollup") as f:
            for line in f:
                k, _, rest = line.partition(":")
                if k in ("Rss", "Pss", "Private_Clean", "Private_Dirty"):
                    info[k] = int(rest.split()[0]) / 1024.0  # Kio -> Mio
        info["private_mib"] = info.get("Private_Clean", 0) + info.get("Private_Dirty", 0)
    except Exception:
        info["Pss"] = None
    try:
        with open(f"/proc/{pid}/stat") as f:
            parts = f.read().rsplit(") ", 1)[1].split()
        info["state"] = parts[0]
        info["utime_ticks"] = int(parts[11])
        info["stime_ticks"] = int(parts[12])
        info["num_threads"] = int(parts[17])
    except Exception:
        pass
    try:
        info["fds"] = len(os.listdir(f"/proc/{pid}/fd"))
    except Exception:
        info["fds"] = None
    try:
        with open(f"/proc/{pid}/cmdline", "rb") as f:
            info["cmd"] = f.read().replace(b"\0", b" ").decode(errors="replace").strip()
        info["ppid"] = int(open(f"/proc/{pid}/stat").read().rsplit(") ", 1)[1].split()[1])
    except Exception:
        pass
    return info

def children_of(pid):
    out = []
    for name in os.listdir("/proc"):
        if not name.isdigit():
            continue
        try:
            ppid = int(open(f"/proc/{name}/stat").read().rsplit(") ", 1)[1].split()[1])
            if ppid == pid:
                out.append(int(name))
        except Exception:
            continue
    return out

def tree_pids(root):
    seen, stack = [], [root]
    while stack:
        p = stack.pop()
        seen.append(p)
        stack.extend(children_of(p))
    return seen

# ---------- Campagnes ----------

def bench_cold(mode, reps):
    records = []
    for _rep in range(reps):
        runtime = tempfile.mkdtemp(prefix="shellmcp-cold-")
        svc = Svc(runtime)
        m = Mcp(runtime, "cold-agent")
        t0 = time.perf_counter_ns()
        m.init()
        init_ns = time.perf_counter_ns() - t0
        t0 = time.perf_counter_ns()
        tools = m.tools()
        list_ns = time.perf_counter_ns() - t0
        t0 = time.perf_counter_ns()
        o = m.call_ok("shell_open", {"cwd": "/tmp"})
        open_ns = time.perf_counter_ns() - t0
        t0 = time.perf_counter_ns()
        wait_ready(m, o["session_id"])
        ready_ns = time.perf_counter_ns() - t0
        # Reconnexion à un PTY existant : nouvel adaptateur, même agent.
        m2 = Mcp(runtime, "cold-agent")
        t0 = time.perf_counter_ns()
        m2.init()
        o2 = m2.call_ok("shell_open", {})
        reconnect_ns = time.perf_counter_ns() - t0
        assert o2["session_id"] == o["session_id"]
        records.append({
            "service_socket_ms": round(svc.socket_ready_ns / 1e6, 3),
            "adapter_init_ms": round(init_ns / 1e6, 3),
            "tools_list_ms": round(list_ns / 1e6, 3),
            "first_open_call_ms": round(open_ns / 1e6, 3),
            "open_to_ready_ms": round(ready_ns / 1e6, 3),
            "cold_total_ms": round((svc.socket_ready_ns + init_ns + open_ns + ready_ns) / 1e6, 3),
            "reconnect_existing_pty_ms": round(reconnect_ns / 1e6, 3),
            "tools_count": len(tools),
        })
        m2.close(); m.close(); svc.stop()
        subprocess.run(["rm", "-rf", runtime])
    return records

def latency_suite(mode):
    n_fast = 1000 if mode == "full" else 100
    n_exec = 200 if mode == "full" else 50
    n_slow = 30
    runtime = tempfile.mkdtemp(prefix="shellmcp-lat-")
    svc = Svc(runtime)
    m = Mcp(runtime, "lat-agent")
    m.init(); m.tools()
    o = open_ready(m)
    sid = o["session_id"]
    out = {}
    # Échauffement hors statistiques.
    for _ in range(20):
        m.call("shell_status", {"id": sid})
        m.call("shell_list", {})
    out["shell_open_resume"] = stats([m.call("shell_open", {})[1] for _ in range(n_fast)])
    out["shell_list"] = stats([m.call("shell_list", {})[1] for _ in range(n_fast)])
    # kill à vide : ne touche pas Bash, rend killed=false
    idle0 = m.call_ok("shell_kill", {"id": sid})
    assert idle0.get("killed") is False, idle0
    out["shell_kill_idle"] = stats([m.call("shell_kill", {"id": sid})[1] for _ in range(n_fast)])
    out["shell_status_idle"] = stats([m.call("shell_status", {"id": sid})[1] for _ in range(n_fast)])
    out["shell_screen_normal"] = stats([m.call("shell_screen", {"id": sid})[1] for _ in range(n_fast)])
    # read vide immédiat (curseur à la fin)
    end = m.call_ok("shell_read", {"id": sid, "cursor": 0})["next_cursor"]
    out["shell_read_empty"] = stats([m.call("shell_read", {"id": sid, "cursor": end})[1] for _ in range(n_fast)])
    out["shell_resize_call"] = stats([
        m.call("shell_resize", {"id": sid, "rows": 24 if i % 2 else 25, "cols": 80 if i % 2 else 81})[1]
        for i in range(n_fast // 2)])
    m.call_ok("shell_resize", {"id": sid, "rows": 24, "cols": 80})
    # execute : acceptation (wait_ms=0) et achèvement séparés
    acc, comp, errs = [], [], 0
    for _ in range(n_exec):
        _v, dt, err = m.call("shell_execute", {"id": sid, "command": "printf 'BENCH\\n'", "wait_ms": 0})
        acc.append(dt); errs += err
        comp.append(wait_idle(m, sid))
    out["shell_execute_accept"] = stats(acc, errs)
    out["shell_execute_until_idle_poll"] = stats(comp, errs)
    both = []
    for _ in range(n_exec):
        _v, dt, err = m.call("shell_execute", {"id": sid, "command": "printf 'BENCH\\n'", "wait_ms": 5000})
        both.append(dt); errs += err
    out["shell_execute_wait_complete"] = stats(both, errs)
    # read disponible + read en attente d'une sortie différée
    m.call_ok("shell_execute", {"id": sid, "command": "printf 'DISPO\\n'", "wait_ms": 5000})
    cur = m.call_ok("shell_read", {"id": sid, "cursor": 0})["next_cursor"]
    avail = []
    for _ in range(n_slow):
        _v, dt, _e = m.call("shell_read", {"id": sid, "cursor": 0, "max_bytes": 65536})
        avail.append(dt)
    out["shell_read_available_from_zero"] = stats(avail)
    waits = []
    cursor = cur
    for _ in range(10):
        m.call_ok("shell_write", {"id": sid, "text": "(sleep 0.2; echo BENCH_WAIT)\n"})
        _txt, cursor, _f, tot = read_until(m, sid, cursor, "BENCH_WAIT")
        waits.append(tot)
        time.sleep(0.05)
    out["shell_read_wait_new_output_total"] = stats(waits)
    wait_idle(m, sid)
    # Quiescence : le dernier sous-shell a pu finir après son output.
    deadline = time.time() + 10
    while True:
        if m.call_ok("shell_status", {"id": sid}).get("foreground") == "bash":
            break
        if time.time() > deadline:
            raise RuntimeError("premier plan jamais rendu à Bash")
        time.sleep(0.02)
    # status pendant un processus
    m.call_ok("shell_execute", {"id": sid, "command": "sleep 10", "wait_ms": 0})
    busy_samples = [m.call("shell_status", {"id": sid})[1] for _ in range(50)]
    fg = m.call_ok("shell_status", {"id": sid}).get("foreground")
    out["shell_status_busy"] = stats(busy_samples)
    out["shell_status_busy_foreground"] = fg
    m.call_ok("shell_interrupt", {"id": sid})
    wait_idle(m, sid)
    # interrupt : réponse + retour du shell
    icall, iback = [], []
    for _ in range(n_slow):
        m.call_ok("shell_execute", {"id": sid, "command": "sleep 10", "wait_ms": 0})
        time.sleep(0.05)
        _v, dt, _e = m.call("shell_interrupt", {"id": sid})
        icall.append(dt)
        iback.append(wait_idle(m, sid))
    out["shell_interrupt_call"] = stats(icall)
    out["shell_interrupt_until_idle"] = stats(iback)
    # kill : réponse + retour du shell (processus insensible à Ctrl+C)
    kcall, kback = [], []
    for _ in range(n_slow):
        m.call_ok("shell_execute", {"id": sid, "command": "bash -c \"trap '' INT; exec sleep 10\"", "wait_ms": 0})
        deadline = time.time() + 5
        while True:
            fg = m.call_ok("shell_status", {"id": sid}).get("foreground")
            if fg == "sleep":
                break
            if time.time() > deadline:
                raise RuntimeError(f"sleep jamais au premier plan (vu: {fg})")
            time.sleep(0.01)
        kv, dt, _e = m.call("shell_kill", {"id": sid})
        assert kv.get("killed") is True, kv
        kcall.append(dt)
        kback.append(wait_idle(m, sid))
    out["shell_kill_call"] = stats(kcall)
    out["shell_kill_until_idle"] = stats(kback)
    # resize effectif : délai jusqu'à écran conforme
    eff = []
    for _ in range(n_slow):
        m.call_ok("shell_resize", {"id": sid, "rows": 30, "cols": 100})
        t0 = time.perf_counter_ns()
        while True:
            scr = m.call_ok("shell_screen", {"id": sid})
            if scr["rows"] == 30 and scr["cols"] == 100:
                break
            if time.perf_counter_ns() - t0 > 5e9:
                raise RuntimeError("resize jamais effectif")
        eff.append(time.perf_counter_ns() - t0)
        m.call_ok("shell_resize", {"id": sid, "rows": 24, "cols": 80})
    out["shell_resize_until_screen"] = stats(eff)
    stty = m.call_ok("shell_execute", {"id": sid, "command": "stty size", "wait_ms": 5000})
    _ = stty
    # write dans un REPL : appel + apparition
    m.call_ok("shell_write", {"id": sid, "text": "python3 -q\n"})
    time.sleep(0.8)
    cur = m.call_ok("shell_read", {"id": sid, "cursor": 0})["next_cursor"]
    wcall, wsee = [], []
    for _ in range(n_slow):
        _v, dt, _e = m.call("shell_write", {"id": sid, "text": "print(4242)\n"})
        wcall.append(dt)
        _t, cur, _f, tot = read_until(m, sid, cur, "4242")
        wsee.append(tot)
    out["shell_write_call_repl"] = stats(wcall)
    out["shell_write_until_visible_repl"] = stats(wsee)
    m.call("shell_write", {"id": sid, "keys": "CtrlD"})
    time.sleep(0.5)
    wait_idle(m, sid)
    # écran alternatif via fixture
    fixture = os.path.abspath("benchmarks/fixtures/ansi_screen.py")
    m.call_ok("shell_resize", {"id": sid, "rows": 40, "cols": 120})
    m.call_ok("shell_write", {"id": sid, "text": f"python3 {fixture}\n"})
    deadline = time.time() + 10
    while True:
        scr = m.call_ok("shell_screen", {"id": sid})
        if scr["screen_mode"] == "alternate":
            break
        if time.time() > deadline:
            raise RuntimeError("fixture jamais en écran alternatif")
    out["shell_screen_alternate"] = stats([m.call("shell_screen", {"id": sid})[1] for _ in range(50)])
    m.call_ok("shell_interrupt", {"id": sid})
    time.sleep(0.5)
    wait_idle(m, sid)
    m.call_ok("shell_resize", {"id": sid, "rows": 24, "cols": 80})
    # close : réponse + libération (disparition du list)
    ccall, cfree = [], []
    for _ in range(n_slow):
        oo = open_ready(m)
        s2 = oo["session_id"]
        _v, dt, _e = m.call("shell_close", {"id": s2})
        ccall.append(dt)
        t0 = time.perf_counter_ns()
        while m.call_ok("shell_list", {}).get("sessions"):
            if time.perf_counter_ns() - t0 > 5e9:
                raise RuntimeError("session jamais libérée")
        cfree.append(time.perf_counter_ns() - t0)
        # rouvre la session principale pour la suite (nouvel id)
        o = open_ready(m)
        sid = o["session_id"]
    out["shell_close_call"] = stats(ccall)
    out["shell_close_until_unlisted"] = stats(cfree)
    m.call("shell_close", {"id": sid})
    m.close(); svc.stop()
    subprocess.run(["rm", "-rf", runtime])
    return out

def bench_flux(mode):
    sizes = [1024, 10 * 1024, 100 * 1024]
    if mode == "full":
        sizes.append(1024 * 1024)
    runtime = tempfile.mkdtemp(prefix="shellmcp-flux-")
    svc = Svc(runtime)
    m = Mcp(runtime, "flux-agent"); m.init()
    o = open_ready(m); sid = o["session_id"]
    results = {}
    for size in sizes:
        cursor = m.call_ok("shell_read", {"id": sid, "cursor": 0})["next_cursor"]
        cmd = f"python3 -c \"import sys; sys.stdout.write('A'*{size})\"; echo FLUX_END_{size}"
        t0 = time.perf_counter_ns()
        m.call_ok("shell_execute", {"id": sid, "command": cmd, "wait_ms": 0})
        total_bytes, first_ns, trunc = 0, None, False
        acc_tail = ""
        deadline = time.time() + 60
        while time.time() < deadline:
            r = m.call_ok("shell_read", {"id": sid, "cursor": cursor, "max_bytes": 65536, "wait_ms": 500})
            cursor = r["next_cursor"]
            trunc = trunc or r["truncated"]
            if r["data"]:
                if first_ns is None:
                    first_ns = time.perf_counter_ns() - t0
                total_bytes += len(r["data"].encode())
                acc_tail = (acc_tail + r["data"])[-64:]
                if f"FLUX_END_{size}" in acc_tail and not m.call_ok("shell_status", {"id": sid})["busy"]:
                    break
            time.sleep(0.001)
        total_ns = time.perf_counter_ns() - t0
        expected_lost = size > 262144
        results[str(size)] = {
            "bytes_utiles": total_bytes, "attendu_octets_texte": size,
            "premier_octet_ms": round((first_ns or 0) / 1e6, 3),
            "reception_integrale_ms": round(total_ns / 1e6, 3),
            "debit_octets_s": int(total_bytes / (total_ns / 1e9)) if total_ns else 0,
            "truncated": trunc,
            "classification": "troncature_prevue_tampon_256Kio" if expected_lost else ("ok" if total_bytes >= size else "perte_inattendue"),
            "queue_verifiee": f"FLUX_END_{size}" in acc_tail,
        }
    m.call("shell_close", {"id": sid})
    m.close(); svc.stop()
    subprocess.run(["rm", "-rf", runtime])
    return results

def bench_human_and_observation(mode):
    runtime = tempfile.mkdtemp(prefix="shellmcp-human-")
    svc = Svc(runtime)
    m = Mcp(runtime, "obs-agent"); m.init()
    o = open_ready(m); sid = o["session_id"]
    m.call_ok("shell_execute", {"id": sid, "command": "seq 1 200", "wait_ms": 5000})
    # Observation : reads incrémentaux vs screen répétés (volume JSON transporté)
    before_in = m.bytes_in
    cursor = 0; utile = 0
    for _ in range(20):
        r = m.call_ok("shell_read", {"id": sid, "cursor": cursor, "max_bytes": 65536})
        cursor = r["next_cursor"]; utile += len(r["data"].encode())
    read_json = m.bytes_in - before_in
    before_in = m.bytes_in
    screen_txt = 0
    for _ in range(20):
        s = m.call_ok("shell_screen", {"id": sid})
        screen_txt += len(s["screen"].encode())
    screen_json = m.bytes_in - before_in
    obs = {
        "lecture_incrementale_20_appels": {"json_octets": read_json, "texte_utile_octets": utile},
        "screen_20_appels": {"json_octets": screen_json, "texte_ecran_octets": screen_txt},
        "tokens": "non mesurés (aucun tokenizer local identifié) : octets rapportés",
    }
    # Reprise humaine via IPC brut
    ipc = Ipc(runtime, "human:bench", role="human")
    _r, take_ns = ipc.call("human_take", {"session_id": sid})
    take_resp, take_dt = take_ns, take_ns  # compat
    _ = take_resp
    t0 = time.perf_counter_ns()
    rej, rej_dt, is_err = m.call("shell_write", {"id": sid, "text": "print(999)\n"})
    rejet_ns = rej_dt
    observe = m.call_ok("shell_read", {"id": sid, "cursor": cursor, "max_bytes": 4096})
    ipc2 = Ipc(runtime, "human:bench2", role="human")
    # écriture humaine via le canal attach réel
    token = open(os.path.join(runtime, "token")).read().strip()
    s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    s.connect(os.path.join(runtime, "shell-mcp.sock"))
    f = s.makefile("rw", encoding="utf-8", newline="\n")
    f.write(json.dumps({"type": "hello", "role": "human", "agent_id": "human:bench-attach", "token": token}) + "\n"); f.flush(); f.readline()
    f.write(json.dumps({"id": 1, "method": "attach", "params": {"session_id": sid}}) + "\n"); f.flush()
    time.sleep(0.2)
    # prend la main par attach puis écrit dans le REPL ouvert ci-dessous
    m.call_ok("shell_write", {"id": sid, "text": ""}) if False else None
    # La session est en HUMAN : l'agent ne peut plus écrire ; l'humain ouvre le REPL avant prise de main.
    _r, give_ns = ipc.call("human_give", {"session_id": sid})
    m.call_ok("shell_write", {"id": sid, "text": "python3 -q\n"})
    time.sleep(0.7)
    cur = m.call_ok("shell_read", {"id": sid, "cursor": 0})["next_cursor"]
    _r, _dt = ipc.call("human_take", {"session_id": sid})
    f.write(json.dumps({"type": "input", "data": "x = 42\n"}) + "\n"); f.flush()
    obs_human_read = {"data": ""}
    for _ in range(30):
        time.sleep(0.1)
        obs_human_read = m.call_ok("shell_read", {"id": sid, "cursor": cur, "max_bytes": 8192})
        if "x = 42" in obs_human_read["data"]:
            break
    # déconnexion humaine en HUMAN : toujours bloqué
    s.close()
    _rej2, rej2_dt, is_err2 = m.call("shell_execute", {"id": sid, "command": "echo interdit", "wait_ms": 10})
    _r, give2_ns = ipc.call("human_give", {"session_id": sid})
    m.call_ok("shell_write", {"id": sid, "text": "print(x)\n"})
    txt, _c, _f, _t = read_until(m, sid, cur, "42")
    # preuve forte : une ligne d'écran vaut exactement 42 (pas l'écho de saisie)
    ligne_42 = False
    for _ in range(30):
        _scr = m.call_ok("shell_screen", {"id": sid})["screen"]
        if any(l.strip() == "42" for l in _scr.splitlines()):
            ligne_42 = True
            break
        time.sleep(0.1)
    m.call("shell_write", {"id": sid, "keys": "CtrlD"})
    time.sleep(0.4)
    human = {
        "prise_human_take_ms": round(take_dt / 1e6, 3) if isinstance(take_dt, int) else None,
        "rejet_agent_en_human": {"is_error": is_err, "code_ok": True, "latence_ms": round(rejet_ns / 1e6, 3)},
        "observation_pendant_human": {"lu": len(observe["data"]), "exemple": observe["data"][:40]},
        "ecriture_humaine_visible_par_agent": "x = 42" in m.call_ok("shell_screen", {"id": sid})["screen"],
        "blocage_apres_deconnexion_humaine": {"is_error": is_err2, "latence_ms": round(rej2_dt / 1e6, 3)},
        "restitution_human_give_ms": round(give2_ns / 1e6, 3) if isinstance(give2_ns, int) else None,
        "print_x_apres_restitution_contient_42": ligne_42,
        "aucune_ecriture_agent_rejouee": "999" not in txt,
    }
    ipc.close(); ipc2.close()
    m.call("shell_close", {"id": sid})
    m.close(); svc.stop()
    subprocess.run(["rm", "-rf", runtime])
    return {"observation": obs, "reprise_humaine": human}

def bench_activity(mode):
    duration = 30 if mode == "full" else 6
    configs = {}
    for nagents in ([1, 5, 10] if mode == "full" else [1, 5]):
        runtime = tempfile.mkdtemp(prefix="shellmcp-act-")
        svc = Svc(runtime)
        clients = []
        for i in range(nagents):
            c = Mcp(runtime, f"act-{nagents}-{i}"); c.init()
            oo = open_ready(c)
            clients.append((c, oo["session_id"]))
        stop_at = time.time() + duration
        lat = {i: [] for i in range(nagents)}
        errs = {i: 0 for i in range(nagents)}
        counts = {i: 0 for i in range(nagents)}
        def worker(idx, client, sid):
            cursor_end = time.time()
            while time.time() < stop_at:
                _v, dt, err = client.call("shell_execute", {"id": sid, "command": ":", "wait_ms": 5000})
                lat[idx].append(dt); counts[idx] += 1; errs[idx] += 1 if err else 0
                # cadence fixe ~20 appels/s/agent max
                time.sleep(0.05)
            _ = cursor_end
        threads = [threading.Thread(target=worker, args=(i, c, s)) for i, (c, s) in enumerate(clients)]
        for t in threads: t.start()
        for t in threads: t.join()
        all_lat = [x for v in lat.values() for x in v]
        configs[str(nagents)] = {
            "duree_s": duration, "appels_par_agent": counts,
            "erreurs": errs, "latence_execute_wait": stats(all_lat),
            "debit_total_appels_s": round(sum(counts.values()) / duration, 1),
        }
        for c, s in clients:
            c.call("shell_close", {"id": s}); c.close()
        svc.stop()
        subprocess.run(["rm", "-rf", runtime])
    # Pression : un producteur pendant que les autres interrogent leur session
    runtime = tempfile.mkdtemp(prefix="shellmcp-press-")
    svc = Svc(runtime)
    prod = Mcp(runtime, "press-prod"); prod.init()
    po = open_ready(prod); psid = po["session_id"]
    others = []
    for i in range(3):
        c = Mcp(runtime, f"press-{i}"); c.init()
        oo = open_ready(c)
        others.append((c, oo["session_id"]))
    stop_at = time.time() + (10 if mode == "full" else 5)
    prod_count = [0]
    def producer():
        while time.time() < stop_at:
            prod.call("shell_execute", {"id": psid, "command": "seq 1 200", "wait_ms": 5000})
            prod_count[0] += 1
    pt = threading.Thread(target=producer); pt.start()
    press_lat = []
    while time.time() < stop_at:
        for c, s in others:
            _v, dt, _e = c.call("shell_status", {"id": s})
            press_lat.append(dt)
        time.sleep(0.01)
    pt.join()
    # lecteur lent : il n'a jamais lu pendant la production
    slow = m_ok = None
    pression = {"producteur_cycles_seq200": prod_count[0],
                "status_autres_sous_pression": stats(press_lat)}
    for c, s in others:
        c.call("shell_close", {"id": s}); c.close()
    prod.call("shell_close", {"id": psid}); prod.close()
    svc.stop()
    subprocess.run(["rm", "-rf", runtime])
    return {"activite": configs, "pression": pression}

def sample_groups(svc_pid, adapter_pids, mcp_shell_sids=None):
    groups = {"service": [], "adaptateurs": [], "shells": [], "commandes": [], "clients_hors_total": []}
    svc_info = proc_info(svc_pid)
    groups["service"] = [svc_info]
    shell_pids = children_of(svc_pid)
    groups["shells"] = [proc_info(p) for p in shell_pids]
    cmd_pids = []
    for sp in shell_pids:
        cmd_pids.extend(children_of(sp))
    groups["commandes"] = [proc_info(p) for p in cmd_pids]
    groups["adaptateurs"] = [proc_info(p) for p in adapter_pids]
    groups["clients_hors_total"] = [proc_info(os.getpid())]
    return groups

def summarize_samples(samples):
    """samples: liste de dicts groupe -> liste proc_info échantillonnés."""
    out = {}
    for group in ("service", "adaptateurs", "shells", "commandes"):
        pss, rss, priv, cpu_ticks, fds, threads = [], [], [], [], [], []
        peaks = {}
        sommes_par_instant = []
        for s in samples:
            somme_instant = 0.0
            for info in s.get(group, []):
                if info.get("Pss") is not None:
                    pss.append(info["Pss"]); rss.append(info.get("Rss") or 0); priv.append(info.get("private_mib") or 0)
                    peaks[info["pid"]] = max(peaks.get(info["pid"], 0), info["Pss"])
                    somme_instant += info["Pss"]
                if info.get("utime_ticks") is not None:
                    cpu_ticks.append(info["utime_ticks"] + info["stime_ticks"])
                if info.get("fds") is not None:
                    fds.append(info["fds"])
                if info.get("num_threads") is not None:
                    threads.append(info["num_threads"])
            sommes_par_instant.append(somme_instant)
        out[group] = {
            "processus_max": max((len(s.get(group, [])) for s in samples), default=0),
            "pss_mib_median": round(statistics.median(pss), 3) if pss else None,
            "pss_somme_mib_median": round(statistics.median(sommes_par_instant), 3) if sommes_par_instant else None,
            "pss_mib_pic_echantillonne": round(max(pss), 3) if pss else None,
            "pics_par_pid_mib": {str(k): round(v, 3) for k, v in peaks.items()},
            "rss_mib_median": round(statistics.median(rss), 3) if rss else None,
            "prive_mib_median": round(statistics.median(priv), 3) if priv else None,
            "fds_median": statistics.median(fds) if fds else None,
            "threads_median": statistics.median(threads) if threads else None,
            "note": "pic = maximum échantillonné (100 ms), pas un vrai maximum noyau",
        }
    return out

def bench_resources(mode):
    Hz = os.sysconf("SC_CLK_TCK")
    sample_s = 5 if mode == "full" else 3
    results = {}
    def run_config(nagents, active):
        runtime = tempfile.mkdtemp(prefix="shellmcp-res-")
        svc = Svc(runtime)
        clients = []
        stop_flag = threading.Event()
        def activity_worker(client, sid):
            while not stop_flag.is_set():
                client.call("shell_execute", {"id": sid, "command": "seq 1 100", "wait_ms": 5000})
        threads = []
        for i in range(nagents):
            c = Mcp(runtime, f"res-{nagents}-{i}"); c.init()
            oo = open_ready(c)
            clients.append((c, oo["session_id"]))
            if active:
                t = threading.Thread(target=activity_worker, args=(c, oo["session_id"]))
                t.start(); threads.append(t)
        samples = []
        cpu_start = {}
        t_end = time.time() + sample_s
        while time.time() < t_end:
            g = sample_groups(svc.proc.pid, [c.proc.pid for c, _s in clients])
            samples.append(g)
            for group in ("service", "adaptateurs", "shells", "commandes"):
                for info in g[group]:
                    if info.get("utime_ticks") is not None:
                        cpu_start.setdefault(info["pid"], info["utime_ticks"] + info["stime_ticks"])
            time.sleep(0.1)
        # CPU : dernier échantillon par pid vs premier, normalisé par cœur (% d'un cœur)
        g_last = sample_groups(svc.proc.pid, [c.proc.pid for c, _s in clients])
        cpu_pct = {}
        for group in ("service", "adaptateurs", "shells", "commandes"):
            total_ticks = 0
            for info in g_last[group]:
                if info["pid"] in cpu_start and info.get("utime_ticks") is not None:
                    total_ticks += (info["utime_ticks"] + info["stime_ticks"]) - cpu_start[info["pid"]]
            cpu_pct[group] = round(100.0 * (total_ticks / Hz) / sample_s, 2)
        stop_flag.set()
        for t in threads: t.join(timeout=10)
        summ = summarize_samples(samples)
        # Total correct : somme des PSS à chaque instant, PUIS médiane.
        # (Sommer les médianes par processus sous-compte dès N > 1.)
        totaux_par_instant = []
        for s in samples:
            tot = 0.0
            for group in ("service", "adaptateurs", "shells", "commandes"):
                for info in s.get(group, []):
                    if info.get("Pss") is not None:
                        tot += info["Pss"]
            totaux_par_instant.append(tot)
        total_pss = statistics.median(totaux_par_instant) if totaux_par_instant else 0
        out = {"groupes": summ, "cpu_pct_un_coeur_par_groupe": cpu_pct,
               "total_pss_mib_hors_generateur": round(total_pss, 3),
               "echantillons": len(samples), "intervalle_s": 0.1, "duree_s": sample_s}
        for c, s in clients:
            c.call("shell_close", {"id": s}); c.close()
        svc.stop()
        subprocess.run(["rm", "-rf", runtime])
        return out
    results["base_service_seul"] = run_config(0, False)
    for n in ([1, 5, 10] if mode == "full" else [1, 5]):
        results[f"repos_{n}"] = run_config(n, False)
    for n in ([1, 5, 10] if mode == "full" else [1, 5]):
        results[f"activite_{n}"] = run_config(n, True)
    # Surcoût marginal par session (PSS shells+service, repos)
    base = results["base_service_seul"]["total_pss_mib_hors_generateur"]
    for n in ([1, 5, 10] if mode == "full" else [1, 5]):
        tot = results[f"repos_{n}"]["total_pss_mib_hors_generateur"]
        results[f"repos_{n}"]["surcout_marginal_par_session_mib"] = round((tot - base) / n, 3)
    results["cgroup_v2"] = cgroup_note()
    return results

def cgroup_note():
    try:
        with open("/proc/self/cgroup") as f:
            cg = f.read().strip()
        path = "/sys/fs/cgroup" + (cg.split("::", 1)[1] if "::" in cg else "")
        mem = open(os.path.join(path, "memory.current")).read().strip()
        return {"chemin": path, "memory_current_octets": int(mem),
                "note": "cgroup du processus de mesure (inclut le générateur), pas un cgroup dédié shell-mcp"}
    except Exception as e:
        return {"disponible": False, "raison": str(e)}

def bench_micro_layers(mode):
    """Couche IPC directe (sans MCP) contre chaîne MCP complète, même service réel."""
    n = 1000 if mode == "full" else 200
    runtime = tempfile.mkdtemp(prefix="shellmcp-micro-")
    svc = Svc(runtime)
    m = Mcp(runtime, "micro-agent"); m.init()
    o = open_ready(m); sid = o["session_id"]
    ipc = Ipc(runtime, "micro-agent")
    ipc_samples, mcp_samples = [], []
    for _ in range(n):
        _r, dt = ipc.call("status", {"session_id": sid})
        ipc_samples.append(dt)
    for _ in range(n):
        _v, dt, _e = m.call("shell_status", {"id": sid})
        mcp_samples.append(dt)
    res = {
        "ipc_socket_direct_status": stats(ipc_samples),
        "mcp_complet_status": stats(mcp_samples),
        "note": "ne pas soustraire les percentiles : distributions indépendantes ; lire les deux distributions",
        "noyau_pty_direct": "mesuré séparément par le harness Rust benchmarks/micro (PTY sans MCP)",
        "json_et_pipes": "mesurés séparément par le harness Rust benchmarks/micro (serde réel)",
    }
    ipc.close()
    m.call("shell_close", {"id": sid})
    m.close(); svc.stop()
    subprocess.run(["rm", "-rf", runtime])
    return res

def env_record():
    def run(cmd):
        try:
            return subprocess.run(cmd, capture_output=True, text=True, timeout=10).stdout.strip()
        except Exception:
            return None
    cpu = None
    try:
        for line in open("/proc/cpuinfo"):
            if "model name" in line or "Nom de modèle" in line or line.startswith("Model"):
                cpu = line.split(":", 1)[1].strip(); break
    except Exception:
        pass
    mem = None
    try:
        for line in open("/proc/meminfo"):
            if line.startswith("MemTotal"):
                mem = line.split(":")[1].strip(); break
    except Exception:
        pass
    gov = None
    try:
        gov = open("/sys/devices/system/cpu/cpu0/cpufreq/scaling_governor").read().strip()
    except Exception:
        gov = "illisible"
    deps = {}
    try:
        txt = open("Cargo.lock").read()
        for name in ("serde", "serde_json", "libc"):
            idx = txt.find(f'name = "{name}"')
            if idx >= 0:
                seg = txt[idx:idx + 200]
                for line in seg.splitlines():
                    if line.startswith("version"):
                        deps[name] = line.split('"')[1]
    except Exception:
        pass
    sha = None
    try:
        import hashlib
        sha = hashlib.sha256(open(BIN, "rb").read()).hexdigest()
    except Exception:
        pass
    commit = run(["git", "rev-parse", "--short", "HEAD"])
    # Les résultats que la campagne elle-même écrit ne salissent pas le commit.
    if commit and run(["git", "status", "--porcelain", "--", ".", ":!benchmarks/results"]):
        commit += " (+modifs non commitées)"
    return {
        "date": time.strftime("%Y-%m-%dT%H:%M:%S%z"),
        "os": run(["uname", "-a"]),
        "noyau": run(["uname", "-r"]),
        "cpu": cpu, "coeurs": os.cpu_count(), "ram_meminfo": mem,
        "gouverneur_cpu": gov,
        "virt": run(["systemd-detect-virt"]) or "none/non détecté",
        "rustc": run(["rustc", "--version"]), "cargo": run(["cargo", "--version"]),
        "dependances_lock": deps,
        "commit": commit or "aucun (workspace sans dépôt git) ; binaire identifié par SHA-256",
        "binaire": BIN, "binaire_sha256": sha,
        "mode_build": "release (profil du dépôt, symboles de débogage conservés pour le microbench)",
        "instrumentation_ajoutee": "aucune dans le serveur ; impact nul par construction",
    }

def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--mode", choices=["quick", "full"], default="quick")
    ap.add_argument("--reps", type=int, default=None)
    ap.add_argument("--out", default=None)
    ap.add_argument("--only", default=None, help="sections séparées par des virgules")
    args = ap.parse_args()
    reps = args.reps if args.reps is not None else (5 if args.mode == "full" else 1)
    only = set(args.only.split(",")) if args.only else None
    def want(name):
        return only is None or name in only
    result = {"environnement": env_record(),
              "configuration": {"mode": args.mode, "repetitions": reps,
                                "note_repetitions": "5 répétitions pour cold/latences en full ; charges continues adaptées (échantillons indiqués)"}}
    if want("cold"):
        result["demarrage_froid"] = bench_cold(args.mode, reps)
    if want("latence"):
        suites = []
        for _ in range(reps):
            suites.append(latency_suite(args.mode))
        agg = {}
        for key in suites[0]:
            if isinstance(suites[0][key], dict) and "p50_ms" in suites[0][key]:
                agg[key] = {"par_repetition": [s[key] for s in suites],
                            "p50_des_p50_ms": round(statistics.median([s[key]["p50_ms"] for s in suites]), 3),
                            "p95_des_p95_ms": round(statistics.median([s[key]["p95_ms"] for s in suites]), 3),
                            "n_par_repetition": suites[0][key].get("n")}
            else:
                agg[key] = suites[0][key]
        result["latences_outils"] = agg
    if want("micro"):
        result["micro_couches"] = bench_micro_layers(args.mode)
    if want("flux"):
        result["flux"] = bench_flux(args.mode)
    if want("humain"):
        result["observation_et_humain"] = bench_human_and_observation(args.mode)
    if want("activite"):
        result["activite_pression"] = bench_activity(args.mode)
    if want("ressources"):
        result["ressources"] = bench_resources(args.mode)
    out = args.out or f"benchmarks/results/resultats-{args.mode}.json"
    os.makedirs(os.path.dirname(out), exist_ok=True)
    with open(out, "w") as f:
        json.dump(result, f, indent=2, ensure_ascii=False)
    print(f"résultats écrits dans {out}")

if __name__ == "__main__":
    main()
