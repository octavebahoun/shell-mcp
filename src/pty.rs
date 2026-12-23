use std::ffi::CString;
use std::io::Write;
use std::os::unix::io::RawFd;
use std::path::PathBuf;

pub struct Pty {
    pub master: RawFd,
    pub pid: i32,
    rcfile: PathBuf,
}

/// Crée un vrai PTY (terminal de contrôle, setsid) et y lance Bash interactif.
/// L'intégration shell émet, avant chaque prompt, le marqueur
/// `\x1e__MCP__:<code>:<cwd>\x1e` via PROMPT_COMMAND : c'est lui, et lui seul,
/// qui signale la fin d'une commande et son code de sortie.
pub fn spawn_bash(
    cwd: &str,
    rows: u16,
    cols: u16,
    id: &str,
    token: &str,
) -> std::io::Result<Pty> {
    let rcfile =
        std::env::temp_dir().join(format!("shell-mcp-rc-{}-{}.sh", std::process::id(), id));
    // Le token signe les marqueurs : une sortie malveillante (ssh distant…),
    // qui l'ignore, ne peut pas forger une fin de commande.
    let rc = format!(
        " __shell_mcp_prompt(){{ local ec=$?; printf '\\036__MCP__:{token}:%s:%s\\036' \"$ec\" \"$PWD\"; }}\n\
         PROMPT_COMMAND=__shell_mcp_prompt\nPS1='$ '\n"
    );
    // 0600 : le token n'est lisible que par cet utilisateur.
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .mode(0o600)
        .open(&rcfile)?
        .write_all(rc.as_bytes())?;
    unsafe {
        let mut ws: libc::winsize = std::mem::zeroed();
        ws.ws_row = rows;
        ws.ws_col = cols;
        let mut master: RawFd = -1;
        let mut slave: RawFd = -1;
        if libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null(),
            &ws,
        ) != 0
        {
            return Err(std::io::Error::last_os_error());
        }
        let pid = libc::fork();
        if pid < 0 {
            return Err(std::io::Error::last_os_error());
        }
        if pid == 0 {
            // Enfant : nouvelle session, PTY esclave = terminal de contrôle.
            libc::close(master);
            // Le service ignore SIGCHLD (récolte auto) ; Bash doit repartir à SIG_DFL.
            libc::signal(libc::SIGCHLD, libc::SIG_DFL);
            libc::setsid();
            libc::ioctl(slave, libc::TIOCSCTTY, 0);
            libc::dup2(slave, 0);
            libc::dup2(slave, 1);
            libc::dup2(slave, 2);
            if slave > 2 {
                libc::close(slave);
            }
            let cwd_c = CString::new(cwd).unwrap_or_else(|_| CString::new("/").unwrap());
            libc::chdir(cwd_c.as_ptr());
            let env = minimal_env();
            let env_ptrs: Vec<*const libc::c_char> = env
                .iter()
                .map(|s| s.as_ptr())
                .chain(std::iter::once(std::ptr::null()))
                .collect();
            let bash = CString::new("/bin/bash").unwrap();
            let rcarg = CString::new("--rcfile").unwrap();
            let rcpath = CString::new(rcfile.to_string_lossy().into_owned()).unwrap();
            let iarg = CString::new("-i").unwrap();
            let argv: [*const libc::c_char; 5] = [
                bash.as_ptr(),
                rcarg.as_ptr(),
                rcpath.as_ptr(),
                iarg.as_ptr(),
                std::ptr::null(),
            ];
            libc::execve(bash.as_ptr(), argv.as_ptr(), env_ptrs.as_ptr());
            libc::_exit(127);
        }
        libc::close(slave);
        let flags = libc::fcntl(master, libc::F_GETFL);
        libc::fcntl(master, libc::F_SETFL, flags | libc::O_NONBLOCK);
        Ok(Pty {
            master,
            pid,
            rcfile,
        })
    }
}

fn minimal_env() -> Vec<CString> {
    let mut env = vec![
        CString::new("PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin").unwrap(),
        CString::new("TERM=xterm-256color").unwrap(),
        CString::new("SHELL=/bin/bash").unwrap(),
    ];
    for key in ["HOME", "USER", "LOGNAME", "LANG", "LC_ALL"] {
        if let Ok(v) = std::env::var(key) {
            if let Ok(c) = CString::new(format!("{key}={v}")) {
                env.push(c);
            }
        }
    }
    if std::env::var("LANG").is_err() {
        env.push(CString::new("LANG=C.UTF-8").unwrap());
    }
    env
}

impl Pty {
    pub fn resize(&self, rows: u16, cols: u16) {
        unsafe {
            let mut ws: libc::winsize = std::mem::zeroed();
            ws.ws_row = rows;
            ws.ws_col = cols;
            libc::ioctl(self.master, libc::TIOCSWINSZ, &ws);
        }
    }
    /// Nom (sans arguments) du processus au premier plan du terminal local.
    pub fn foreground_name(&self) -> Option<String> {
        unsafe {
            let pgid = libc::tcgetpgrp(self.master);
            if pgid <= 0 {
                return None;
            }
            // Premier processus du groupe au premier plan.
            let comm = std::fs::read_to_string(format!("/proc/{pgid}/comm")).ok()?;
            let name = comm.trim().to_string();
            if name.is_empty() {
                None
            } else {
                Some(name)
            }
        }
    }
    /// Envoie SIGKILL au groupe au premier plan. Ne touche jamais Bash :
    /// si Bash est seul au premier plan (ou si le groupe a déjà disparu),
    /// ne fait rien et rend `Ok(false)`.
    pub fn kill_foreground(&self) -> std::io::Result<bool> {
        unsafe {
            let fg = libc::tcgetpgrp(self.master);
            if fg <= 0 {
                return Ok(false);
            }
            if fg == libc::getpgid(self.pid) {
                return Ok(false);
            }
            if libc::killpg(fg, libc::SIGKILL) != 0 {
                let e = std::io::Error::last_os_error();
                if e.raw_os_error() == Some(libc::ESRCH) {
                    return Ok(false); // groupe déjà parti entre les deux appels
                }
                return Err(e);
            }
            Ok(true)
        }
    }
    /// Vrai si Bash lui-même occupe le premier plan (terminal libre pour `execute`).
    /// En cas de doute (premier plan illisible), rend vrai : le refus d'`execute`
    /// reste un garde-fou, pas un verrou.
    pub fn bash_is_foreground(&self) -> bool {
        unsafe {
            let fg = libc::tcgetpgrp(self.master);
            if fg <= 0 {
                return true;
            }
            fg == libc::getpgid(self.pid)
        }
    }
    pub fn cwd(&self) -> Option<String> {
        std::fs::read_link(format!("/proc/{}/cwd", self.pid))
            .ok()
            .map(|p| p.to_string_lossy().into_owned())
    }
    pub fn alive(&self) -> bool {
        unsafe { libc::kill(self.pid, 0) == 0 }
    }
    pub fn hangup(&self) {
        unsafe {
            let pgid = libc::getpgid(self.pid);
            if pgid > 0 {
                libc::killpg(pgid, libc::SIGHUP);
            }
            libc::close(self.master);
        }
    }
}
impl Drop for Pty {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.rcfile);
    }
}
