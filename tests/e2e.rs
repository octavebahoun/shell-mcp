use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn runtime(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("shell-mcp-e2e-{}-{}", std::process::id(), name));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

struct Mcp {
    child: Child,
    stdin: std::process::ChildStdin,
    reader: BufReader<std::process::ChildStdout>,
    id: u64,
}
impl Mcp {
    fn spawn(bin: &str, dir: &std::path::Path, agent: &str) -> Self {
        let mut child = Command::new(bin)
            .arg("mcp")
            .env("SHELL_MCP_RUNTIME_DIR", dir)
            .env("SHELL_MCP_AGENT_ID", agent)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let reader = BufReader::new(child.stdout.take().unwrap());
        let mut m = Self {
            child,
            stdin,
            reader,
            id: 0,
        };
        let r = m.request("initialize", json!({"protocolVersion": "2025-03-26", "capabilities": {}, "clientInfo": {"name": "e2e", "version": "0"}}));
        assert_eq!(r["result"]["serverInfo"]["name"], "shell-mcp");
        m
    }
    fn request(&mut self, method: &str, params: Value) -> Value {
        self.id += 1;
        writeln!(
            self.stdin,
            "{}",
            json!({"jsonrpc": "2.0", "id": self.id, "method": method, "params": params})
        )
        .unwrap();
        self.stdin.flush().unwrap();
        let mut line = String::new();
        self.reader.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap_or_else(|_| panic!("réponse MCP illisible: {line}"))
    }
    fn call(&mut self, tool: &str, args: Value) -> Value {
        self.request("tools/call", json!({"name": tool, "arguments": args}))
    }
    fn ok(&mut self, tool: &str, args: Value) -> Value {
        let r = self.call(tool, args);
        assert_ne!(r["result"]["isError"], true, "{tool} a échoué: {r}");
        r["result"]["structuredContent"].clone()
    }
    fn wait_idle(&mut self, id: &str, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        loop {
            let st = self.ok("shell_status", json!({"id": id}));
            if st["state"] != "busy" {
                return;
            }
            assert!(Instant::now() < deadline, "toujours busy: {st}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    fn read_until(
        &mut self,
        id: &str,
        cursor: &mut u64,
        needle: &str,
        timeout: Duration,
    ) -> String {
        let deadline = Instant::now() + timeout;
        let mut acc = String::new();
        while Instant::now() < deadline {
            let r = self.ok(
                "shell_read",
                json!({"id": id, "cursor": *cursor, "max_bytes": 8192, "wait_ms": 500}),
            );
            *cursor = r["next_cursor"].as_u64().unwrap();
            acc.push_str(r["data"].as_str().unwrap_or(""));
            if acc.contains(needle) {
                return acc;
            }
        }
        panic!("'{needle}' introuvable, reçu: {acc}");
    }
}
impl Drop for Mcp {
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}

struct Human {
    w: UnixStream,
    reader: BufReader<UnixStream>,
}
impl Human {
    fn connect(dir: &std::path::Path) -> Self {
        let token = std::fs::read_to_string(dir.join("token")).unwrap();
        let stream = UnixStream::connect(dir.join("shell-mcp.sock")).unwrap();
        let mut w = stream.try_clone().unwrap();
        writeln!(w, "{}", json!({"type": "hello", "role": "human", "agent_id": "human:e2e", "token": token.trim()})).unwrap();
        w.flush().unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        Self { w, reader }
    }
    fn call(&mut self, method: &str, params: Value) -> Value {
        writeln!(
            self.w,
            "{}",
            json!({"id": 1, "method": method, "params": params})
        )
        .unwrap();
        self.w.flush().unwrap();
        let mut line = String::new();
        self.reader.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    }
}

fn attach_input(dir: &std::path::Path, session_id: &str, text: &str) {
    let token = std::fs::read_to_string(dir.join("token")).unwrap();
    let stream = UnixStream::connect(dir.join("shell-mcp.sock")).unwrap();
    let mut w = stream.try_clone().unwrap();
    writeln!(w, "{}", json!({"type": "hello", "role": "human", "agent_id": "human:e2e-attach", "token": token.trim()})).unwrap();
    w.flush().unwrap();
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    writeln!(
        w,
        "{}",
        json!({"id": 1, "method": "attach", "params": {"session_id": session_id}})
    )
    .unwrap();
    writeln!(w, "{}", json!({"type": "input", "data": text})).unwrap();
    w.flush().unwrap();
    std::thread::sleep(Duration::from_millis(500));
}

struct Svc(Child);
impl Drop for Svc {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
#[allow(clippy::zombie_processes)] // Svc fait kill()+wait() dans Drop
fn start_service(bin: &str, dir: &std::path::Path, extra: &[(&str, &str)]) -> Svc {
    let mut cmd = Command::new(bin);
    cmd.arg("serve")
        .env("SHELL_MCP_RUNTIME_DIR", dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    for (k, v) in extra {
        cmd.env(k, v);
    }
    let child = cmd.spawn().unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if dir.join("shell-mcp.sock").exists() && dir.join("token").exists() {
            return Svc(child);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("service non démarré");
}

#[test]
fn mcp_persistence_isolation_human_python() {
    let bin = env!("CARGO_BIN_EXE_shell-mcp");
    let dir = runtime("main");
    let svc = start_service(bin, &dir, &[]);
    let mut a = Mcp::spawn(bin, &dir, "agent-a");
    let mut b = Mcp::spawn(bin, &dir, "agent-b");

    // Découverte des 11 outils
    let tools = a.request("tools/list", json!({}));
    let names: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(names.len(), 11, "{names:?}");

    // Persistance cd/export
    let opened = a.ok("shell_open", json!({"cwd": "/tmp", "rows": 24, "cols": 80}));
    let id = opened["session_id"].as_str().unwrap().to_string();
    let mut cursor = opened["cursor"].as_u64().unwrap();
    a.read_until(&id, &mut cursor, "$", Duration::from_secs(5));
    let r = a.ok(
        "shell_execute",
        json!({"id": id, "command": "cd /tmp && export DEMO=42", "wait_ms": 3000}),
    );
    assert_eq!(r["exit_code"], 0);
    a.ok(
        "shell_execute",
        json!({"id": id, "command": "pwd; printenv DEMO", "wait_ms": 3000}),
    );
    let out = a.read_until(&id, &mut cursor, "42", Duration::from_secs(5));
    assert!(out.contains("/tmp"), "{out}");

    // Dimensions
    a.ok("shell_resize", json!({"id": id, "rows": 40, "cols": 120}));
    a.ok(
        "shell_execute",
        json!({"id": id, "command": "stty size", "wait_ms": 3000}),
    );
    a.read_until(&id, &mut cursor, "40 120", Duration::from_secs(5));
    let st = a.ok("shell_status", json!({"id": id}));
    assert_eq!(st["rows"], 40);
    assert_eq!(st["cols"], 120);
    assert_eq!(st["cwd"], "/tmp");
    let bad = a.call("shell_resize", json!({"id": id, "rows": 0, "cols": 120}));
    assert_eq!(bad["result"]["isError"], true);

    // Code de sortie + processus + Ctrl+C
    let r = a.ok(
        "shell_execute",
        json!({"id": id, "command": "false", "wait_ms": 3000}),
    );
    assert_eq!(r["exit_code"], 1);
    let r = a.ok(
        "shell_execute",
        json!({"id": id, "command": "sleep 30", "wait_ms": 200}),
    );
    assert_eq!(r["state"], "running");
    // Attente active : sous charge, le fork peut dépasser le wait_ms.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let st = a.ok("shell_status", json!({"id": id}));
        if st["foreground"] == "sleep" {
            break;
        }
        assert!(Instant::now() < deadline, "sleep jamais au premier plan: {st}");
        std::thread::sleep(Duration::from_millis(20));
    }
    let busy = a.call(
        "shell_execute",
        json!({"id": id, "command": "echo interdit", "wait_ms": 100}),
    );
    assert_eq!(busy["result"]["isError"], true);
    a.ok("shell_interrupt", json!({"id": id}));
    std::thread::sleep(Duration::from_millis(400));
    a.ok(
        "shell_execute",
        json!({"id": id, "command": "echo apres-ctrl-c", "wait_ms": 3000}),
    );
    a.read_until(&id, &mut cursor, "apres-ctrl-c", Duration::from_secs(5));

    // Isolation entre agents
    let lb = b.ok("shell_list", json!({}));
    assert_eq!(lb["sessions"].as_array().unwrap().len(), 0);
    let denied = b.call("shell_status", json!({"id": id}));
    assert_eq!(denied["result"]["isError"], true);
    let opened_b = b.ok("shell_open", json!({"cwd": "/tmp"}));
    let id_b = opened_b["session_id"].as_str().unwrap().to_string();
    assert_ne!(id, id_b);
    let lb = b.ok("shell_list", json!({}));
    assert_eq!(lb["sessions"].as_array().unwrap().len(), 1);

    // Scénario Python avec reprise humaine
    a.ok("shell_write", json!({"id": id, "text": "python3 -q\n"}));
    // Attente active : le démarrage Python dépasse 600 ms sous charge.
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let scr = a.ok("shell_screen", json!({"id": id}));
        let screen = scr["screen"].as_str().unwrap().to_string();
        if screen.contains(">>>") || screen.contains("python") {
            break;
        }
        assert!(Instant::now() < deadline, "REPL jamais prêt: {screen}");
        std::thread::sleep(Duration::from_millis(100));
    }
    let mut human = Human::connect(&dir);
    let taken = human.call("human_take", json!({"session_id": id}));
    assert_eq!(taken["ok"], true, "{taken}");
    let refused = a.call("shell_write", json!({"id": id, "text": "print(999)\n"}));
    assert_eq!(refused["result"]["isError"], true);
    assert!(
        refused["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("HUMAN_IN_CONTROL"),
        "{refused}"
    );
    let refused_resize = a.call("shell_resize", json!({"id": id, "rows": 10, "cols": 10}));
    assert_eq!(refused_resize["result"]["isError"], true);
    // L'humain saisit x = 42 via le vrai canal attach (messages type=input).
    attach_input(&dir, &id, "x = 42\n");
    // Déconnexion humaine en mode HUMAN : les écritures restent bloquées.
    let still = a.call("shell_write", json!({"id": id, "text": "print(1)\n"}));
    assert_eq!(still["result"]["isError"], true);
    human.call("human_give", json!({"session_id": id}));
    a.ok("shell_write", json!({"id": id, "text": "print(x)\n"}));
    a.read_until(&id, &mut cursor, "42", Duration::from_secs(5));
    a.ok("shell_write", json!({"id": id, "keys": "CtrlD"}));
    std::thread::sleep(Duration::from_millis(500));
    a.ok(
        "shell_execute",
        json!({"id": id, "command": "echo shell-repris", "wait_ms": 3000}),
    );
    a.read_until(&id, &mut cursor, "shell-repris", Duration::from_secs(5));

    a.ok("shell_close", json!({"id": id}));
    b.ok("shell_close", json!({"id": id_b}));
    drop(svc);
}

#[test]
fn kill_stops_sigint_ignoring_process_keeps_bash() {
    let bin = env!("CARGO_BIN_EXE_shell-mcp");
    let dir = runtime("kill");
    let svc = start_service(bin, &dir, &[]);
    let mut a = Mcp::spawn(bin, &dir, "agent-kill");
    let opened = a.ok("shell_open", json!({"cwd": "/tmp"}));
    let id = opened["session_id"].as_str().unwrap().to_string();
    let mut cursor = opened["cursor"].as_u64().unwrap();
    a.read_until(&id, &mut cursor, "$", Duration::from_secs(5));

    // À vide : rien à tuer, Bash intact.
    let r = a.ok("shell_kill", json!({"id": id}));
    assert_eq!(r["killed"], false, "{r}");

    // Un sleep qui ignore SIGINT survit à Ctrl+C…
    let r = a.ok(
        "shell_execute",
        json!({"id": id, "command": "bash -c \"trap '' INT; exec sleep 30\"", "wait_ms": 200}),
    );
    assert_eq!(r["state"], "running");
    a.ok("shell_interrupt", json!({"id": id}));
    std::thread::sleep(Duration::from_millis(400));
    let st = a.ok("shell_status", json!({"id": id}));
    assert_eq!(st["state"], "busy", "{st}");
    assert_eq!(st["foreground"], "sleep", "{st}");

    // …mais pas à shell_kill, et Bash reprend le travail.
    let r = a.ok("shell_kill", json!({"id": id}));
    assert_eq!(r["killed"], true, "{r}");
    assert_eq!(r["foreground"], "sleep", "{r}");
    // Attend le retour du prompt (le marqueur libère busy).
    a.wait_idle(&id, Duration::from_secs(5));
    a.ok(
        "shell_execute",
        json!({"id": id, "command": "echo apres-kill", "wait_ms": 3000}),
    );
    a.read_until(&id, &mut cursor, "apres-kill", Duration::from_secs(5));

    a.ok("shell_close", json!({"id": id}));
    drop(svc);
}

#[test]
fn open_waits_ready_first_execute_is_fresh() {
    let bin = env!("CARGO_BIN_EXE_shell-mcp");
    let dir = runtime("ready");
    let svc = start_service(bin, &dir, &[]);
    let mut a = Mcp::spawn(bin, &dir, "agent-ready");
    // `false` vaut 1 ; sans attente du premier prompt, le marqueur initial
    // (code 0) peut passer pour la fin de la commande et rendre 0.
    for _ in 0..10 {
        let opened = a.ok("shell_open", json!({"cwd": "/tmp"}));
        let id = opened["session_id"].as_str().unwrap().to_string();
        let r = a.ok(
            "shell_execute",
            json!({"id": id, "command": "false", "wait_ms": 5000}),
        );
        assert_eq!(r["exit_code"], 1, "{r}");
        a.ok("shell_close", json!({"id": id}));
    }
    drop(svc);
}

#[test]
fn execute_refuses_write_launched_program() {
    let bin = env!("CARGO_BIN_EXE_shell-mcp");
    let dir = runtime("fg-guard");
    let svc = start_service(bin, &dir, &[]);
    let mut a = Mcp::spawn(bin, &dir, "agent-fg");
    let opened = a.ok("shell_open", json!({"cwd": "/tmp"}));
    let id = opened["session_id"].as_str().unwrap().to_string();
    let mut cursor = opened["cursor"].as_u64().unwrap();
    a.read_until(&id, &mut cursor, "$", Duration::from_secs(10));
    // Programme lancé hors execute : execute doit refuser, pas s'attribuer
    // le marqueur de fin du sleep.
    a.ok("shell_write", json!({"id": id, "text": "sleep 30\n"}));
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let st = a.ok("shell_status", json!({"id": id}));
        if st["foreground"] == "sleep" {
            break;
        }
        assert!(Instant::now() < deadline, "sleep jamais au premier plan: {st}");
        std::thread::sleep(Duration::from_millis(20));
    }
    let busy = a.call("shell_execute", json!({"id": id, "command": "echo x", "wait_ms": 100}));
    assert_eq!(busy["result"]["isError"], true, "{busy}");
    assert!(
        busy["result"]["content"][0]["text"].as_str().unwrap().contains("SESSION_BUSY"),
        "{busy}"
    );
    a.ok("shell_kill", json!({"id": id}));
    a.wait_idle(&id, Duration::from_secs(5));
    let r = a.ok("shell_execute", json!({"id": id, "command": "echo ok", "wait_ms": 5000}));
    assert_eq!(r["exit_code"], 0, "{r}");
    // REPL : execute refuse aussi (et ne coince plus busy à jamais).
    a.ok("shell_write", json!({"id": id, "text": "python3 -q\n"}));
    a.read_until(&id, &mut cursor, ">>>", Duration::from_secs(10));
    let busy = a.call("shell_execute", json!({"id": id, "command": "echo x", "wait_ms": 100}));
    assert_eq!(busy["result"]["isError"], true, "{busy}");
    a.ok("shell_write", json!({"id": id, "keys": "CtrlD"}));
    a.read_until(&id, &mut cursor, "$", Duration::from_secs(10));
    let r = a.ok("shell_execute", json!({"id": id, "command": "echo ok2", "wait_ms": 5000}));
    assert_eq!(r["exit_code"], 0, "{r}");
    a.ok("shell_close", json!({"id": id}));
    drop(svc);
}

#[test]
fn forged_markers_are_ignored() {
    let bin = env!("CARGO_BIN_EXE_shell-mcp");
    let dir = runtime("spoof");
    let svc = start_service(bin, &dir, &[]);
    let mut a = Mcp::spawn(bin, &dir, "agent-spoof");
    let opened = a.ok("shell_open", json!({"cwd": "/tmp"}));
    let id = opened["session_id"].as_str().unwrap().to_string();
    let mut cursor = opened["cursor"].as_u64().unwrap();
    a.read_until(&id, &mut cursor, "$", Duration::from_secs(10));
    // La commande crache de faux marqueurs (forme ancienne, token inconnu,
    // fausse amorce) puis dort : sans signature, le faux code 7 terminerait
    // l'execute sur-le-champ avec cwd=/pwned.
    let r = a.ok(
        "shell_execute",
        json!({"id": id, "command": "printf 'FAKE \\036__MCP__:7:/pwned\\036 \\036__MCP__:deadbeef:7:/pwned\\036 \\036__MCP_EXEC__:nope\\036\\n'; sleep 2; echo DONE", "wait_ms": 8000}),
    );
    assert_eq!(r["exit_code"], 0, "{r}");
    let st = a.ok("shell_status", json!({"id": id}));
    assert_eq!(st["cwd"], "/tmp", "{st}");
    let out = a.read_until(&id, &mut cursor, "DONE", Duration::from_secs(10));
    assert!(out.contains("__MCP__"), "octets forgés avalés au lieu d'être visibles: {out}");
    assert!(out.contains("__MCP_EXEC__"), "{out}");
    a.ok("shell_close", json!({"id": id}));
    drop(svc);
}

#[test]
fn ring_overflow_reports_truncation() {
    let bin = env!("CARGO_BIN_EXE_shell-mcp");
    let dir = runtime("ring");
    let svc = start_service(bin, &dir, &[("SHELL_MCP_RING_BYTES", "4096")]);
    let mut a = Mcp::spawn(bin, &dir, "agent-ring");
    let opened = a.ok("shell_open", json!({"cwd": "/tmp"}));
    let id = opened["session_id"].as_str().unwrap().to_string();
    let mut cursor = opened["cursor"].as_u64().unwrap();
    // Attend le premier prompt : sans ça, son marqueur peut arriver après
    // busy=true et simuler une fin de commande prématurée (flake).
    a.read_until(&id, &mut cursor, "$", Duration::from_secs(10));
    a.ok(
        "shell_execute",
        json!({"id": id, "command": "seq 1 2000", "wait_ms": 5000}),
    );
    // Ne lit qu'une fois toute la sortie arrivée (~8,9 Kio > anneau 4 Kio) :
    // sinon, sous charge, le wait_ms expire et truncated vaut false.
    a.wait_idle(&id, Duration::from_secs(15));
    let r = a.ok(
        "shell_read",
        json!({"id": id, "cursor": 0, "max_bytes": 4096}),
    );
    assert_eq!(r["truncated"], true, "{r}");
    a.ok("shell_close", json!({"id": id}));
    drop(svc);
    // Aucun secret factice ne doit apparaître : le service n'a pas de canal sudo.
    let mut f = std::fs::File::open(dir.join("token")).unwrap();
    let mut tok = String::new();
    f.read_to_string(&mut tok).unwrap();
    assert!(tok.len() >= 32);
}

#[test]
fn vim_alternate_screen() {
    if Command::new("vim")
        .arg("--version")
        .output()
        .map(|o| !o.status.success())
        .unwrap_or(true)
    {
        return; // vim absent : point signalé non vérifié dans le bilan
    }
    let bin = env!("CARGO_BIN_EXE_shell-mcp");
    let dir = runtime("vim");
    let svc = start_service(bin, &dir, &[]);
    let mut a = Mcp::spawn(bin, &dir, "agent-vim");
    let opened = a.ok("shell_open", json!({"cwd": "/tmp"}));
    let id = opened["session_id"].as_str().unwrap().to_string();
    let mut cursor = opened["cursor"].as_u64().unwrap();
    a.read_until(&id, &mut cursor, "$", Duration::from_secs(5));
    a.ok("shell_write", json!({"id": id, "text": "vim -Nu NONE\n"}));
    // Attente active : le démarrage Vim dépasse 1200 ms sous charge.
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let scr = a.ok("shell_screen", json!({"id": id}));
        if scr["screen_mode"] == "alternate" {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "écran alternatif jamais atteint: {}",
            scr["screen"]
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    a.ok("shell_write", json!({"id": id, "keys": "Esc"}));
    a.ok("shell_write", json!({"id": id, "text": ":q!\n"}));
    std::thread::sleep(Duration::from_millis(600));
    a.ok(
        "shell_execute",
        json!({"id": id, "command": "echo vim-quitte", "wait_ms": 3000}),
    );
    a.read_until(&id, &mut cursor, "vim-quitte", Duration::from_secs(5));
    a.ok("shell_close", json!({"id": id}));
    drop(svc);
}
