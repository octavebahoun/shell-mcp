use crate::pty::{spawn_bash, Pty};
use crate::ring::Ring;
use crate::term::Term;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const MAX_ROWS: usize = 300;
pub const MAX_COLS: usize = 500;

#[derive(Clone, PartialEq)]
pub enum Mode {
    Agent,
    Human,
}
impl Mode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Mode::Agent => "AGENT",
            Mode::Human => "HUMAN",
        }
    }
}

#[derive(Clone)]
pub struct Caller {
    pub role: String,
    pub agent_id: String,
}
impl Caller {
    pub fn is_human(&self) -> bool {
        self.role == "human"
    }
}

pub struct ApiError {
    pub code: String,
    pub message: String,
}
impl ApiError {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}
pub type ApiResult<T> = Result<T, ApiError>;

enum Queued {
    Agent(Vec<u8>),
    Human(Vec<u8>),
}

struct State {
    mode: Mode,
    busy: bool,
    /// Vrai dès le premier marqueur du prompt : Bash a fini de démarrer et
    /// aucun marqueur périmé ne peut plus passer pour une fin de commande.
    ready: bool,
    /// Token à usage unique de l'`execute` en cours (None quand idle).
    armed: Option<String>,
    armed_at: Option<Instant>,
    /// Prompts restants avant complétion : l'amorce (ligne `printf` à part)
    /// produit son propre prompt, ignoré ; le suivant termine la commande.
    need: u8,
    last_exit: Option<i64>,
    cwd: Option<String>,
    closed: bool,
    last_activity: Instant,
    dropped_agent: u64,
    subs: Vec<Sender<Vec<u8>>>,
}

pub struct Session {
    pub id: String,
    pub owner: String,
    /// Token de session : signe les marqueurs de prompt. N'apparaît jamais
    /// dans le flux visible (les marqueurs sont interceptés), donc un
    /// programme distant ne peut pas l'apprendre pour forger une fin.
    token: String,
    pty: Pty,
    ring: Mutex<Ring>,
    term: Mutex<Term>,
    state: Mutex<State>,
    input_tx: Sender<Queued>,
    pub rows: Mutex<(usize, usize)>,
}

pub struct Service {
    sessions: Mutex<HashMap<String, Arc<Session>>>,
    counter: AtomicU64,
    ring_bytes: usize,
    ttl: Duration,
}

static SHUTDOWN: AtomicBool = AtomicBool::new(false);
extern "C" fn on_signal(_: i32) {
    SHUTDOWN.store(true, Ordering::SeqCst);
}

pub fn runtime_dir() -> PathBuf {
    if let Ok(d) = std::env::var("SHELL_MCP_RUNTIME_DIR") {
        return PathBuf::from(d);
    }
    if let Ok(d) = std::env::var("XDG_RUNTIME_DIR") {
        return PathBuf::from(d).join("shell-mcp");
    }
    PathBuf::from(format!("/tmp/shell-mcp-{}", unsafe { libc::getuid() }))
}
pub fn socket_path() -> PathBuf {
    std::env::var("SHELL_MCP_SOCKET")
        .map(PathBuf::from)
        .unwrap_or_else(|_| runtime_dir().join("shell-mcp.sock"))
}
pub fn token_path() -> PathBuf {
    std::env::var("SHELL_MCP_TOKEN_FILE")
        .map(PathBuf::from)
        .unwrap_or_else(|_| runtime_dir().join("token"))
}
pub fn read_token() -> std::io::Result<String> {
    if let Ok(t) = std::env::var("SHELL_MCP_TOKEN") {
        return Ok(t.trim().to_string());
    }
    Ok(std::fs::read_to_string(token_path())?.trim().to_string())
}
fn random_hex(n: usize) -> String {
    let mut b = vec![0u8; n];
    if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
        let _ = f.read_exact(&mut b);
    }
    b.iter().map(|x| format!("{x:02x}")).collect()
}

impl Service {
    pub fn new() -> Self {
        let ring_bytes = std::env::var("SHELL_MCP_RING_BYTES")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(262_144);
        let ttl_secs: u64 = std::env::var("SHELL_MCP_SESSION_TTL_SECS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(3600);
        Self {
            sessions: Mutex::new(HashMap::new()),
            counter: AtomicU64::new(0),
            ring_bytes,
            ttl: Duration::from_secs(ttl_secs),
        }
    }

    fn get(&self, caller: &Caller, id: &str) -> ApiResult<Arc<Session>> {
        let map = self.sessions.lock().unwrap();
        let s = map
            .get(id)
            .ok_or_else(|| ApiError::new("SESSION_NOT_FOUND", "session introuvable"))?;
        if !caller.is_human() && s.owner != caller.agent_id {
            return Err(ApiError::new(
                "FORBIDDEN",
                "cette session appartient à un autre agent",
            ));
        }
        Ok(s.clone())
    }

    pub fn open(
        &self,
        caller: &Caller,
        cwd: Option<String>,
        rows: usize,
        cols: usize,
    ) -> ApiResult<Value> {
        validate_dims(rows, cols)?;
        {
            let map = self.sessions.lock().unwrap();
            if let Some(s) = map
                .values()
                .find(|s| s.owner == caller.agent_id && !s.state.lock().unwrap().closed)
                .cloned()
            {
                wait_session_ready(&s)?;
                return Ok(
                    json!({"session_id": s.id, "state": state_name(&s), "cursor": s.ring.lock().unwrap().end(),
                                 "control_mode": s.state.lock().unwrap().mode.as_str()}),
                );
            }
        }
        let cwd = cwd.unwrap_or_else(|| {
            std::env::current_dir()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_else(|_| "/".into())
        });
        if !std::path::Path::new(&cwd).is_dir() {
            return Err(ApiError::new(
                "INVALID_CWD",
                format!("répertoire inexistant: {cwd}"),
            ));
        }
        let n = self.counter.fetch_add(1, Ordering::SeqCst);
        let id = format!("s-{}-{}-{}", std::process::id(), n, random_hex(6));
        let token = random_hex(16);
        let pty = spawn_bash(&cwd, rows as u16, cols as u16, &id, &token)
            .map_err(|e| ApiError::new("PTY_SPAWN_FAILED", e.to_string()))?;
        let (tx, rx) = channel::<Queued>();
        let session = Arc::new(Session {
            id: id.clone(),
            owner: caller.agent_id.clone(),
            token,
            pty,
            ring: Mutex::new(Ring::new(self.ring_bytes)),
            term: Mutex::new(Term::new(rows, cols)),
            state: Mutex::new(State {
                mode: Mode::Agent,
                busy: false,
                ready: false,
                armed: None,
                armed_at: None,
                need: 0,
                last_exit: None,
                cwd: Some(cwd),
                closed: false,
                last_activity: Instant::now(),
                dropped_agent: 0,
                subs: Vec::new(),
            }),
            input_tx: tx,
            rows: Mutex::new((rows, cols)),
        });
        spawn_writer(Arc::downgrade(&session), rx);
        spawn_reader(session.clone());
        let cursor = session.ring.lock().unwrap().end();
        self.sessions.lock().unwrap().insert(id.clone(), session.clone());
        // Bloque jusqu'au premier prompt : rend un `execute` immédiat déterministe
        // (sans ça, le marqueur initial peut passer pour la fin de la commande).
        if let Err(e) = wait_session_ready(&session) {
            session.state.lock().unwrap().closed = true;
            session.pty.hangup();
            self.sessions.lock().unwrap().remove(&id);
            return Err(e);
        }
        Ok(json!({"session_id": id, "state": "idle", "cursor": cursor, "control_mode": "AGENT"}))
    }

    pub fn list(&self, caller: &Caller) -> Value {
        let map = self.sessions.lock().unwrap();
        let list: Vec<Value> = map
            .values()
            .filter(|s| caller.is_human() || s.owner == caller.agent_id)
            .map(|s| {
                let st = s.state.lock().unwrap();
                let state = if st.closed {
                    "closed"
                } else if st.busy {
                    "busy"
                } else {
                    "idle"
                };
                json!({"session_id": s.id, "state": state, "control_mode": st.mode.as_str()})
            })
            .collect();
        json!({"sessions": list})
    }

    pub fn status(&self, caller: &Caller, id: &str) -> ApiResult<Value> {
        let s = self.get(caller, id)?;
        touch(&s);
        let st = s.state.lock().unwrap();
        let dims = *s.rows.lock().unwrap();
        let state = if st.closed || !s.pty.alive() {
            "closed"
        } else if st.busy {
            "busy"
        } else {
            "idle"
        };
        Ok(json!({
            "session_id": s.id, "state": state, "control_mode": st.mode.as_str(),
            "rows": dims.0, "cols": dims.1,
            "cwd": st.cwd.clone().or_else(|| s.pty.cwd()).map(Value::from).unwrap_or(Value::Null),
            "foreground": s.pty.foreground_name().map(Value::from).unwrap_or(Value::Null),
            "busy": st.busy, "exit_code": st.last_exit.map(Value::from).unwrap_or(Value::Null),
            "alive": s.pty.alive(),
        }))
    }

    pub fn resize(&self, caller: &Caller, id: &str, rows: usize, cols: usize) -> ApiResult<Value> {
        validate_dims(rows, cols)?;
        let s = self.get(caller, id)?;
        require_agent_control(&s)?;
        self.resize_inner(&s, rows, cols);
        Ok(json!({"session_id": s.id, "rows": rows, "cols": cols}))
    }
    fn resize_inner(&self, s: &Session, rows: usize, cols: usize) {
        s.pty.resize(rows as u16, cols as u16);
        s.term.lock().unwrap().resize(rows, cols);
        *s.rows.lock().unwrap() = (rows, cols);
        touch(s);
    }

    pub fn execute(
        &self,
        caller: &Caller,
        id: &str,
        command: &str,
        wait_ms: u64,
    ) -> ApiResult<Value> {
        let s = self.get(caller, id)?;
        require_agent_control(&s)?;
        {
            let st = s.state.lock().unwrap();
            if st.closed || !s.pty.alive() {
                return Err(ApiError::new("SESSION_CLOSED", "session fermée"));
            }
            if st.busy {
                return Err(ApiError::new("SESSION_BUSY", "le terminal est occupé (programme interactif ou commande en cours); utilisez shell_write/shell_screen"));
            }
        }
        // Un programme lancé via shell_write n'arme pas busy : on attend que le
        // premier plan revienne à Bash (un sous-shell transitoire part en ms,
        // marge large pour les machines chargées), sinon on refuse AVANT
        // d'enfiler quoi que ce soit (pas d'octets dans Vim).
        if !settle_foreground(&s, Duration::from_millis(2000)) {
            let fg = s.pty.foreground_name().unwrap_or_else(|| "?".into());
            return Err(ApiError::new("SESSION_BUSY", format!("le terminal est occupé par {fg} (lancé hors execute) ; terminez-le (shell_interrupt/shell_kill) ou pilotez-le via shell_write/shell_screen")));
        }
        // Token frais à chaque commande : même visible dans l'écho de saisie,
        // il est consommé aussitôt et ne permet pas de forger une autre fin.
        let amorce = random_hex(8);
        {
            let mut st = s.state.lock().unwrap();
            if st.closed || !s.pty.alive() {
                return Err(ApiError::new("SESSION_CLOSED", "session fermée"));
            }
            if st.busy {
                return Err(ApiError::new("SESSION_BUSY", "le terminal est occupé (programme interactif ou commande en cours); utilisez shell_write/shell_screen"));
            }
            st.busy = true;
            st.last_exit = None;
            st.armed = Some(amorce.clone());
            st.armed_at = Some(Instant::now());
            st.need = 0;
        }
        // L'amorce précède la commande dans le même envoi : l'ordre est garanti.
        // \036 = \x1e (interprété par le printf de Bash).
        enqueue(
            &s,
            Queued::Agent(
                format!("printf '\\036__MCP_EXEC__:{amorce}\\036'\n{command}\n").into_bytes(),
            ),
        )?;
        wait_idle(&s, wait_ms);
        let st = s.state.lock().unwrap();
        Ok(
            json!({"session_id": s.id, "state": if st.busy { "running" } else { "idle" },
                  "busy": st.busy, "known": !st.busy,
                  "exit_code": if st.busy { Value::Null } else { st.last_exit.map(Value::from).unwrap_or(Value::Null) }}),
        )
    }

    pub fn read(
        &self,
        caller: &Caller,
        id: &str,
        cursor: u64,
        max_bytes: usize,
        wait_ms: u64,
    ) -> ApiResult<Value> {
        let s = self.get(caller, id)?;
        let deadline = Instant::now() + Duration::from_millis(wait_ms.min(30_000));
        loop {
            let (text, next, has_more, truncated) = s
                .ring
                .lock()
                .unwrap()
                .read(cursor, max_bytes.clamp(1, 65_536));
            if !text.is_empty() || has_more || Instant::now() >= deadline {
                touch(&s);
                return Ok(
                    json!({"session_id": s.id, "data": text, "next_cursor": next,
                                 "has_more": has_more, "truncated": truncated}),
                );
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    pub fn write(&self, caller: &Caller, id: &str, bytes: Vec<u8>) -> ApiResult<Value> {
        let s = self.get(caller, id)?;
        require_agent_control(&s)?;
        enqueue(&s, Queued::Agent(bytes))?;
        Ok(json!({"session_id": s.id, "state": state_name(&s), "accepted": true}))
    }

    pub fn screen(&self, caller: &Caller, id: &str) -> ApiResult<Value> {
        let s = self.get(caller, id)?;
        let t = s.term.lock().unwrap();
        let dims = *s.rows.lock().unwrap();
        Ok(
            json!({"session_id": s.id, "screen": t.screen_text(), "cursor": {"row": t.cy, "col": t.cx},
                  "rows": dims.0, "cols": dims.1, "screen_mode": t.mode()}),
        )
    }

    pub fn interrupt(&self, caller: &Caller, id: &str) -> ApiResult<Value> {
        let s = self.get(caller, id)?;
        require_agent_control(&s)?;
        enqueue(&s, Queued::Agent(vec![0x03]))?;
        Ok(json!({"session_id": s.id, "state": state_name(&s)}))
    }

    pub fn kill(&self, caller: &Caller, id: &str) -> ApiResult<Value> {
        let s = self.get(caller, id)?;
        require_agent_control(&s)?;
        {
            let st = s.state.lock().unwrap();
            if st.closed || !s.pty.alive() {
                return Err(ApiError::new("SESSION_CLOSED", "session fermée"));
            }
        }
        let foreground = s.pty.foreground_name();
        let killed = s
            .pty
            .kill_foreground()
            .map_err(|e| ApiError::new("KILL_FAILED", e.to_string()))?;
        touch(&s);
        Ok(json!({"session_id": s.id, "state": state_name(&s), "killed": killed,
                  "foreground": foreground.map(Value::from).unwrap_or(Value::Null)}))
    }

    pub fn close(&self, caller: &Caller, id: &str) -> ApiResult<Value> {
        let s = self.get(caller, id)?;
        require_agent_control(&s)?;
        let final_state = state_name(&s);
        s.state.lock().unwrap().closed = true;
        s.pty.hangup();
        self.sessions.lock().unwrap().remove(id);
        Ok(json!({"session_id": id, "state": "closed", "previous_state": final_state}))
    }

    // --- Reprise humaine (canal humain local uniquement, jamais MCP) ---
    pub fn human_take(&self, caller: &Caller, id: &str) -> ApiResult<Value> {
        if !caller.is_human() {
            return Err(ApiError::new(
                "FORBIDDEN",
                "seul le client humain local peut prendre la main",
            ));
        }
        let s = self.get(caller, id)?;
        // Sérialisé avec les écritures : le writer revérifie le mode sous ce même verrou.
        s.state.lock().unwrap().mode = Mode::Human;
        Ok(json!({"session_id": s.id, "control_mode": "HUMAN"}))
    }
    pub fn human_give(&self, caller: &Caller, id: &str) -> ApiResult<Value> {
        if !caller.is_human() {
            return Err(ApiError::new(
                "FORBIDDEN",
                "seul le client humain peut rendre la main",
            ));
        }
        let s = self.get(caller, id)?;
        s.state.lock().unwrap().mode = Mode::Agent;
        Ok(json!({"session_id": s.id, "control_mode": "AGENT"}))
    }
    pub fn human_write(&self, caller: &Caller, id: &str, bytes: Vec<u8>) -> ApiResult<Value> {
        if !caller.is_human() {
            return Err(ApiError::new("FORBIDDEN", "canal humain requis"));
        }
        let s = self.get(caller, id)?;
        if s.state.lock().unwrap().mode != Mode::Human {
            return Err(ApiError::new(
                "NOT_IN_CONTROL",
                "prenez d'abord la main (Ctrl-A t dans attach)",
            ));
        }
        enqueue(&s, Queued::Human(bytes))?;
        Ok(json!({"accepted": true}))
    }
    pub fn human_resize(
        &self,
        caller: &Caller,
        id: &str,
        rows: usize,
        cols: usize,
    ) -> ApiResult<Value> {
        if !caller.is_human() {
            return Err(ApiError::new("FORBIDDEN", "canal humain requis"));
        }
        validate_dims(rows, cols)?;
        let s = self.get(caller, id)?;
        if s.state.lock().unwrap().mode == Mode::Human {
            self.resize_inner(&s, rows, cols);
        }
        Ok(json!({"rows": rows, "cols": cols}))
    }
    pub fn subscribe(
        &self,
        caller: &Caller,
        id: &str,
    ) -> ApiResult<(Arc<Session>, Receiver<Vec<u8>>)> {
        let s = self.get(caller, id)?;
        let (tx, rx) = channel();
        s.state.lock().unwrap().subs.push(tx);
        Ok((s, rx))
    }
    /// Libère les `execute` dont l'amorce n'est jamais partie (lignes jetées
    /// par un avort readline) : sans marqueur futur, seul le temps peut
    /// guérir. Ne touche que les sessions au repos (Bash seul au premier
    /// plan) : une commande en file derrière un programme vivant garde son
    /// attribution normale.
    pub fn reap_stale_armed(&self) {
        let ids: Vec<String> = self.sessions.lock().unwrap().keys().cloned().collect();
        for id in ids {
            let Some(s) = self.sessions.lock().unwrap().get(&id).cloned() else {
                continue;
            };
            let stale = {
                let st = s.state.lock().unwrap();
                st.armed.is_some()
                    && st.need == 0
                    && st.armed_at.is_some_and(|t| t.elapsed() > Duration::from_secs(3))
            };
            if stale && s.pty.bash_is_foreground() {
                // Revérifié sous verrou : une amorce arrivée entre-temps annule tout.
                let mut st = s.state.lock().unwrap();
                if st.armed.is_some() && st.need == 0 {
                    st.busy = false;
                    st.armed = None;
                    eprintln!("[shell-mcp] {id}: execute sans amorce depuis 3 s, libération (lignes jetées par un avort ?)");
                }
            }
        }
    }
    pub fn reap_idle(&self) {
        if self.ttl.is_zero() {
            return;
        }
        let mut dead = Vec::new();
        {
            let map = self.sessions.lock().unwrap();
            for s in map.values() {
                if s.state.lock().unwrap().last_activity.elapsed() > self.ttl {
                    dead.push(s.id.clone());
                }
            }
        }
        for id in dead {
            if let Some(s) = self.sessions.lock().unwrap().remove(&id) {
                s.state.lock().unwrap().closed = true;
                s.pty.hangup();
            }
        }
    }
}

fn touch(s: &Session) {
    s.state.lock().unwrap().last_activity = Instant::now();
}
fn state_name(s: &Session) -> &'static str {
    let st = s.state.lock().unwrap();
    if st.closed || !s.pty.alive() {
        "closed"
    } else if st.busy {
        "busy"
    } else {
        "idle"
    }
}
fn validate_dims(rows: usize, cols: usize) -> ApiResult<()> {
    if rows == 0 || cols == 0 || rows > MAX_ROWS || cols > MAX_COLS {
        return Err(ApiError::new(
            "INVALID_DIMENSIONS",
            format!("dimensions entières positives requises (max {MAX_ROWS}x{MAX_COLS})"),
        ));
    }
    Ok(())
}
fn require_agent_control(s: &Session) -> ApiResult<()> {
    if s.state.lock().unwrap().mode == Mode::Human {
        return Err(ApiError::new(
            "HUMAN_IN_CONTROL",
            "l'humain a la main; écritures agent refusées",
        ));
    }
    Ok(())
}
fn enqueue(s: &Session, q: Queued) -> ApiResult<()> {
    touch(s);
    s.input_tx
        .send(q)
        .map_err(|_| ApiError::new("SESSION_CLOSED", "session fermée"))
}
/// Vrai dès que Bash occupe le premier plan (faux après `timeout`).
fn settle_foreground(s: &Session, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if s.pty.bash_is_foreground() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}
/// Attend le premier marqueur du prompt (Bash prêt à recevoir des commandes).
fn wait_session_ready(s: &Session) -> ApiResult<()> {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        {
            let st = s.state.lock().unwrap();
            if st.ready {
                return Ok(());
            }
            if st.closed || !s.pty.alive() {
                return Err(ApiError::new(
                    "PTY_SPAWN_FAILED",
                    "Bash est mort avant son premier prompt",
                ));
            }
        }
        if Instant::now() >= deadline {
            return Err(ApiError::new(
                "PTY_NOT_READY",
                "Bash n'a pas affiché son premier prompt en 15 s",
            ));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}
fn wait_idle(s: &Session, wait_ms: u64) {
    let deadline = Instant::now() + Duration::from_millis(wait_ms.min(120_000));
    while Instant::now() < deadline {
        if !s.state.lock().unwrap().busy {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn write_all_fd(fd: i32, mut data: &[u8]) {
    while !data.is_empty() {
        let n = unsafe { libc::write(fd, data.as_ptr() as *const libc::c_void, data.len()) };
        if n > 0 {
            data = &data[n as usize..];
            continue;
        }
        if n < 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::EAGAIN) {
            let mut pfd: libc::pollfd = unsafe { std::mem::zeroed() };
            pfd.fd = fd;
            pfd.events = libc::POLLOUT;
            unsafe {
                libc::poll(&mut pfd, 1, 100);
            }
            continue;
        }
        break;
    }
}

fn spawn_writer(s: std::sync::Weak<Session>, rx: Receiver<Queued>) {
    std::thread::spawn(move || {
        // Référence faible indispensable : avec un Arc fort, la session (qui
        // possède l'émetteur du canal) ne mourrait jamais et ce thread non plus.
        let fd = match s.upgrade() {
            Some(sess) => sess.pty.master,
            None => return,
        };
        while let Ok(q) = rx.recv() {
            let Some(sess) = s.upgrade() else { break };
            // Revérification du mode au dernier moment : une entrée agent encore
            // en file lors d'une prise de main n'est jamais rejouée.
            let (bytes, allowed) = match &q {
                Queued::Agent(b) => (b.clone(), sess.state.lock().unwrap().mode == Mode::Agent),
                Queued::Human(b) => (b.clone(), sess.state.lock().unwrap().mode == Mode::Human),
            };
            if !allowed {
                if matches!(q, Queued::Agent(_)) {
                    sess.state.lock().unwrap().dropped_agent += 1;
                }
                continue;
            }
            write_all_fd(fd, &bytes);
        }
    });
}

const SENTINEL: &[u8] = b"\x1e__MCP__:";
const EXEC_SENTINEL: &[u8] = b"\x1e__MCP_EXEC__:";

fn spawn_reader(s: Arc<Session>) {
    let fd = s.pty.master;
    std::thread::spawn(move || {
        let mut hold: Vec<u8> = Vec::new();
        let mut buf = [0u8; 8192];
        loop {
            let mut pfd: libc::pollfd = unsafe { std::mem::zeroed() };
            pfd.fd = fd;
            pfd.events = libc::POLLIN;
            let r = unsafe { libc::poll(&mut pfd, 1, 100) };
            if s.state.lock().unwrap().closed {
                break;
            }
            if r <= 0 {
                if !s.pty.alive() {
                    break;
                }
                continue;
            }
            let n = unsafe { libc::read(fd, buf.as_mut_ptr() as *mut libc::c_void, buf.len()) };
            if n <= 0 {
                break;
            }
            hold.extend_from_slice(&buf[..n as usize]);
            // Extrait les marqueurs d'intégration shell, émet le reste.
            loop {
                match find_marker(&hold) {
                    Some((pos, is_exec)) => {
                        if pos > 0 {
                            emit(&s, &hold[..pos]);
                        }
                        let sent_len = if is_exec {
                            EXEC_SENTINEL.len()
                        } else {
                            SENTINEL.len()
                        };
                        match hold[pos + 1..]
                            .iter()
                            .position(|&b| b == 0x1e)
                            .map(|e| pos + 1 + e)
                        {
                            Some(end) => {
                                let inner =
                                    String::from_utf8_lossy(&hold[pos + sent_len..end])
                                        .into_owned();
                                let accepted = if is_exec {
                                    accept_exec(&s, &inner)
                                } else {
                                    accept_prompt(&s, &inner)
                                };
                                if !accepted {
                                    // Marqueur forgé ou malformé : rendu visible
                                    // tel quel, jamais interprété.
                                    let raw = hold[pos..=end].to_vec();
                                    emit(&s, &raw);
                                }
                                hold.drain(..=end);
                            }
                            None => {
                                // marqueur incomplet : on attend la suite
                                let rest = hold.split_off(pos);
                                hold = rest;
                                break;
                            }
                        }
                    }
                    None => {
                        // Garde un préfixe possible de marqueur en fin de tampon.
                        let keep = sentinel_prefix_suffix(&hold, SENTINEL)
                            .max(sentinel_prefix_suffix(&hold, EXEC_SENTINEL));
                        let emit_len = hold.len() - keep;
                        if emit_len > 0 {
                            let rest = hold.split_off(emit_len);
                            emit(&s, &hold);
                            hold = rest;
                        }
                        break;
                    }
                }
            }
        }
        let mut st = s.state.lock().unwrap();
        st.closed = true;
        st.busy = false;
    });
}

fn emit(s: &Session, bytes: &[u8]) {
    if bytes.is_empty() {
        return;
    }
    s.ring.lock().unwrap().push(bytes);
    let text = String::from_utf8_lossy(bytes).into_owned();
    s.term.lock().unwrap().feed(&text);
    let mut st = s.state.lock().unwrap();
    st.last_activity = Instant::now();
    st.subs.retain(|tx| tx.send(bytes.to_vec()).is_ok());
}

fn find_sub(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}
/// Position du premier marqueur (prompt ou amorce d'execute), l'amorce
/// signalée par vrai.
fn find_marker(hay: &[u8]) -> Option<(usize, bool)> {
    match (find_sub(hay, SENTINEL), find_sub(hay, EXEC_SENTINEL)) {
        (Some(a), Some(b)) => Some(if a <= b { (a, false) } else { (b, true) }),
        (Some(a), None) => Some((a, false)),
        (None, Some(b)) => Some((b, true)),
        (None, None) => None,
    }
}
/// Amorce d'execute : prise en compte seulement si le token à usage unique
/// correspond à la commande armée. Rend faux si forgé ou malformé.
fn accept_exec(s: &Session, inner: &str) -> bool {
    let mut st = s.state.lock().unwrap();
    if st.armed.as_deref() != Some(inner) {
        return false;
    }
    st.need = 2;
    true
}
/// Prompt : le token de session est vérifié avant toute mise à jour.
/// Rend faux si forgé ou malformé.
fn accept_prompt(s: &Session, inner: &str) -> bool {
    let Some((token, rest)) = inner.split_once(':') else {
        return false;
    };
    let Some((code, cwd)) = rest.split_once(':') else {
        return false;
    };
    if token != s.token {
        return false;
    }
    on_prompt_marker(s, code, cwd);
    true
}
/// Un prompt Bash vient de s'afficher : met à jour la session. L'amorce produit
/// son propre prompt (ignoré) ; le suivant termine la commande. Un marqueur
/// périmé (commande lancée via shell_write, amorce jamais vue) rafraîchit
/// cwd/ready sans libérer busy. Rattrapage : si l'amorce ne paraît jamais
/// (octets mangés par un programme interactif démarré entre le contrôle et
/// l'envoi) alors que Bash est seul au premier plan depuis plus de 2 s, on
/// libère plutôt que de coincer la session.
fn on_prompt_marker(s: &Session, code: &str, cwd: &str) {
    let mut st = s.state.lock().unwrap();
    st.ready = true;
    st.cwd = Some(cwd.to_string());
    if st.armed.is_some() && st.need > 0 {
        st.need -= 1;
        if st.need == 0 {
            st.busy = false;
            st.last_exit = code.parse().ok();
            st.armed = None;
        }
        return;
    }
    if st.armed.is_some()
        && st.need == 0
        && st.armed_at.is_some_and(|t| t.elapsed() > Duration::from_secs(2))
        && s.pty.bash_is_foreground()
    {
        st.busy = false;
        st.last_exit = code.parse().ok();
        st.armed = None;
    }
}
fn sentinel_prefix_suffix(hay: &[u8], needle: &[u8]) -> usize {
    let max = needle.len() - 1;
    for k in (1..=max.min(hay.len())).rev() {
        if hay[hay.len() - k..] == needle[..k] {
            return k;
        }
    }
    0
}

// ---------------- Service socket Unix ----------------

pub fn serve() -> std::io::Result<()> {
    let dir = runtime_dir();
    std::fs::create_dir_all(&dir)?;
    unsafe {
        libc::chmod(
            std::ffi::CString::new(dir.to_string_lossy().into_owned())
                .unwrap()
                .as_ptr(),
            0o700,
        );
    }
    let sock = socket_path();
    let _ = std::fs::remove_file(&sock);
    let token = random_hex(32);
    let tpath = token_path();
    std::fs::write(&tpath, &token)?;
    unsafe {
        libc::chmod(
            std::ffi::CString::new(tpath.to_string_lossy().into_owned())
                .unwrap()
                .as_ptr(),
            0o600,
        );
    }
    let listener = UnixListener::bind(&sock)?;
    listener.set_nonblocking(true)?;
    unsafe {
        libc::signal(libc::SIGINT, on_signal as *const () as libc::sighandler_t);
        libc::signal(libc::SIGTERM, on_signal as *const () as libc::sighandler_t);
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
        // SIG_IGN pour SIGCHLD : le noyau récolte automatiquement les Bash
        // terminés, donc aucun zombie. L'enfant réinitialise à SIG_DFL (pty.rs).
        libc::signal(libc::SIGCHLD, libc::SIG_IGN);
    }
    let service = Arc::new(Service::new());
    let reaper = service.clone();
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(10));
        reaper.reap_idle();
    });
    let stale = service.clone();
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(1));
        stale.reap_stale_armed();
    });
    eprintln!("[shell-mcp] service prêt (socket, aucun port réseau)");
    while !SHUTDOWN.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((stream, _)) => {
                let svc = service.clone();
                let tok = token.clone();
                std::thread::spawn(move || handle_conn(stream, svc, tok));
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(20))
            }
            Err(e) => {
                eprintln!("[shell-mcp] accept: {e}");
                break;
            }
        }
    }
    // Arrêt : fermer toutes les sessions (SIGHUP, pas de restauration).
    let ids: Vec<String> = service.sessions.lock().unwrap().keys().cloned().collect();
    for id in ids {
        if let Some(s) = service.sessions.lock().unwrap().remove(&id) {
            s.pty.hangup();
        }
    }
    let _ = std::fs::remove_file(&sock);
    Ok(())
}

fn send(stream: &UnixStream, v: &Value) {
    if let Ok(mut w) = stream.try_clone() {
        let _ = writeln!(w, "{v}");
        let _ = w.flush();
    }
}

fn handle_conn(stream: UnixStream, svc: Arc<Service>, token: String) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(120)));
    let mut reader = BufReader::new(match stream.try_clone() {
        Ok(s) => s,
        Err(_) => return,
    });
    let mut line = String::new();
    if reader.read_line(&mut line).unwrap_or(0) == 0 {
        return;
    }
    let hello: Value = match serde_json::from_str(&line) {
        Ok(v) => v,
        Err(_) => return,
    };
    if hello.get("token").and_then(|v| v.as_str()) != Some(token.as_str()) {
        send(
            &stream,
            &json!({"ok": false, "error": {"code": "UNAUTHENTICATED", "message": "jeton du lanceur absent ou invalide"}}),
        );
        return;
    }
    let caller = Caller {
        role: hello
            .get("role")
            .and_then(|v| v.as_str())
            .unwrap_or("agent")
            .to_string(),
        agent_id: hello
            .get("agent_id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
    };
    if caller.agent_id.is_empty() {
        return;
    }
    // Un adaptateur MCP ne peut jamais se déclarer humain.
    if caller.role == "human" && hello.get("via").and_then(|v| v.as_str()) == Some("mcp") {
        return;
    }
    send(&stream, &json!({"ok": true, "result": {"ready": true}}));
    line.clear();
    while reader.read_line(&mut line).unwrap_or(0) > 0 {
        let req: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(_) => {
                line.clear();
                continue;
            }
        };
        line.clear();
        let id = req.get("id").cloned().unwrap_or(Value::Null);
        let method = req
            .get("method")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let params = req.get("params").cloned().unwrap_or_else(|| json!({}));
        if method == "attach" {
            handle_attach(&stream, &mut reader, &svc, &caller, &params);
            return;
        }
        let result = dispatch(&svc, &caller, &method, &params);
        match result {
            Ok(v) => send(&stream, &json!({"id": id, "ok": true, "result": v})),
            Err(e) => send(
                &stream,
                &json!({"id": id, "ok": false, "error": {"code": e.code, "message": e.message}}),
            ),
        }
    }
}

fn handle_attach(
    stream: &UnixStream,
    reader: &mut BufReader<UnixStream>,
    svc: &Arc<Service>,
    caller: &Caller,
    params: &Value,
) {
    let sid = params
        .get("session_id")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let (session, rx) = match svc.subscribe(caller, sid) {
        Ok(v) => v,
        Err(e) => {
            send(
                stream,
                &json!({"type": "error", "code": e.code, "message": e.message}),
            );
            return;
        }
    };
    // Écran actuel d'un coup, puis flux continu.
    if let Ok(scr) = svc.screen(caller, sid) {
        send(
            stream,
            &json!({"type": "screen", "screen": scr["screen"], "screen_mode": scr["screen_mode"]}),
        );
    }
    let mut out = match stream.try_clone() {
        Ok(s) => s,
        Err(_) => return,
    };
    let writer = std::thread::spawn(move || {
        while let Ok(bytes) = rx.recv() {
            let msg =
                json!({"type": "output", "data": String::from_utf8_lossy(&bytes).into_owned()});
            if writeln!(out, "{msg}").is_err() {
                break;
            }
            let _ = out.flush();
        }
    });
    let _ = session; // garde la session référencée pendant l'attache
    let mut line = String::new();
    // À la déconnexion humaine en mode HUMAN, le mode reste HUMAN (brief §3).
    while reader.read_line(&mut line).unwrap_or(0) > 0 {
        let msg: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(_) => {
                line.clear();
                continue;
            }
        };
        line.clear();
        match msg.get("type").and_then(|v| v.as_str()).unwrap_or("") {
            "input" => {
                if let Some(d) = msg.get("data").and_then(|v| v.as_str()) {
                    let _ = svc.human_write(caller, sid, d.as_bytes().to_vec());
                }
            }
            "take" => {
                let _ = svc.human_take(caller, sid);
                send(stream, &json!({"type": "control", "control_mode": "HUMAN"}));
            }
            "give" => {
                let _ = svc.human_give(caller, sid);
                send(stream, &json!({"type": "control", "control_mode": "AGENT"}));
            }
            "resize" => {
                let r = msg.get("rows").and_then(|v| v.as_u64()).unwrap_or(24) as usize;
                let c = msg.get("cols").and_then(|v| v.as_u64()).unwrap_or(80) as usize;
                let _ = svc.human_resize(caller, sid, r, c);
            }
            "detach" => break,
            _ => {}
        }
    }
    drop(writer);
}

pub fn dispatch(svc: &Service, caller: &Caller, method: &str, p: &Value) -> ApiResult<Value> {
    let sid = || {
        p.get("session_id")
            .and_then(|v| v.as_str())
            .ok_or_else(|| ApiError::new("MISSING_SESSION", "session_id requis"))
    };
    let u = |k: &str, d: u64| p.get(k).and_then(|v| v.as_u64()).unwrap_or(d);
    match method {
        "open" => svc.open(
            caller,
            p.get("cwd").and_then(|v| v.as_str()).map(|s| s.to_string()),
            u("rows", 24) as usize,
            u("cols", 80) as usize,
        ),
        "list" => Ok(svc.list(caller)),
        "status" => svc.status(caller, sid()?),
        "resize" => svc.resize(caller, sid()?, u("rows", 0) as usize, u("cols", 0) as usize),
        "execute" => svc.execute(
            caller,
            sid()?,
            p.get("command").and_then(|v| v.as_str()).unwrap_or(""),
            u("wait_ms", 0),
        ),
        "read" => svc.read(
            caller,
            sid()?,
            u("cursor", 0),
            u("max_bytes", 8192) as usize,
            u("wait_ms", 0),
        ),
        "write" => {
            let bytes = if let Some(t) = p.get("text").and_then(|v| v.as_str()) {
                t.as_bytes().to_vec()
            } else if let Some(k) = p.get("keys").and_then(|v| v.as_str()) {
                keys_to_bytes(k)
                    .ok_or_else(|| ApiError::new("INVALID_KEYS", format!("touche inconnue: {k}")))?
            } else {
                return Err(ApiError::new("MISSING_INPUT", "text ou keys requis"));
            };
            svc.write(caller, sid()?, bytes)
        }
        "screen" => svc.screen(caller, sid()?),
        "interrupt" => svc.interrupt(caller, sid()?),
        "kill" => svc.kill(caller, sid()?),
        "close" => svc.close(caller, sid()?),
        "human_take" => svc.human_take(caller, sid()?),
        "human_give" => svc.human_give(caller, sid()?),
        _ => Err(ApiError::new(
            "UNKNOWN_METHOD",
            format!("méthode inconnue: {method}"),
        )),
    }
}

pub fn keys_to_bytes(keys: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    for k in keys.split('+').map(|s| s.trim()).filter(|s| !s.is_empty()) {
        match k {
            "Enter" => out.extend_from_slice(b"\r"),
            "Esc" | "Escape" => out.push(0x1b),
            "Tab" => out.push(b'\t'),
            "Backspace" => out.push(0x7f),
            "Up" => out.extend_from_slice(b"\x1b[A"),
            "Down" => out.extend_from_slice(b"\x1b[B"),
            "Right" => out.extend_from_slice(b"\x1b[C"),
            "Left" => out.extend_from_slice(b"\x1b[D"),
            "Home" => out.extend_from_slice(b"\x1b[H"),
            "End" => out.extend_from_slice(b"\x1b[F"),
            "PageUp" => out.extend_from_slice(b"\x1b[5~"),
            "PageDown" => out.extend_from_slice(b"\x1b[6~"),
            "Delete" => out.extend_from_slice(b"\x1b[3~"),
            "CtrlC" | "Ctrl-C" => out.push(0x03),
            "CtrlD" | "Ctrl-D" => out.push(0x04),
            "CtrlZ" | "Ctrl-Z" => out.push(0x1a),
            "CtrlL" | "Ctrl-L" => out.push(0x0c),
            "Space" => out.push(b' '),
            other if other.chars().count() == 1 => out.extend_from_slice(other.as_bytes()),
            _ => return None,
        }
    }
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}
