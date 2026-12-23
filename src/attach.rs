use crate::service::{read_token, socket_path};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

struct RawGuard(libc::termios);
impl RawGuard {
    fn new() -> Option<Self> {
        unsafe {
            let mut orig: libc::termios = std::mem::zeroed();
            if libc::tcgetattr(0, &mut orig) != 0 {
                return None;
            }
            let mut raw = orig;
            libc::cfmakeraw(&mut raw);
            libc::tcsetattr(0, libc::TCSANOW, &raw);
            Some(Self(orig))
        }
    }
}
impl Drop for RawGuard {
    fn drop(&mut self) {
        unsafe {
            libc::tcsetattr(0, libc::TCSANOW, &self.0);
        }
    }
}

fn winsize() -> (usize, usize) {
    unsafe {
        let mut ws: libc::winsize = std::mem::zeroed();
        if libc::ioctl(1, libc::TIOCGWINSZ, &mut ws) == 0 && ws.ws_row > 0 {
            return (ws.ws_row as usize, ws.ws_col as usize);
        }
        (24, 80)
    }
}

/// Client humain : même PTY, raccourcis locaux Ctrl-A t (prendre), Ctrl-A r (rendre), Ctrl-A d (détacher).
pub fn run(session_id: &str) -> i32 {
    let token = match read_token() {
        Ok(t) => t,
        Err(e) => {
            eprintln!("jeton illisible: {e}");
            return 1;
        }
    };
    let stream = match UnixStream::connect(socket_path()) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("service injoignable: {e}");
            return 1;
        }
    };
    let user = std::env::var("USER").unwrap_or_else(|_| "humain".into());
    let mut w = match stream.try_clone() {
        Ok(s) => s,
        Err(_) => return 1,
    };
    let hello = json!({"type": "hello", "role": "human", "agent_id": format!("human:{user}"), "token": token});
    if writeln!(w, "{hello}").is_err() {
        return 1;
    }
    let _ = w.flush();
    let mut reader = BufReader::new(match stream.try_clone() {
        Ok(s) => s,
        Err(_) => return 1,
    });
    let mut line = String::new();
    if reader.read_line(&mut line).is_err() {
        return 1;
    }

    let _raw = RawGuard::new();
    let in_control = Arc::new(AtomicBool::new(false));
    let detached = Arc::new(AtomicBool::new(false));

    // Thread stdin -> service
    {
        let mut w2 = match stream.try_clone() {
            Ok(s) => s,
            Err(_) => return 1,
        };
        let ic = in_control.clone();
        let det = detached.clone();
        std::thread::spawn(move || {
            let mut stdin = std::io::stdin().lock();
            let mut buf = [0u8; 1024];
            let mut prefix = false;
            loop {
                let n = match stdin.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                };
                for &b in &buf[..n] {
                    if prefix {
                        prefix = false;
                        match b {
                            b't' => {
                                ic.store(true, Ordering::SeqCst);
                                let _ = writeln!(w2, "{}", json!({"type": "take"}));
                            }
                            b'r' => {
                                ic.store(false, Ordering::SeqCst);
                                let _ = writeln!(w2, "{}", json!({"type": "give"}));
                            }
                            b'd' => {
                                let _ = writeln!(w2, "{}", json!({"type": "detach"}));
                                det.store(true, Ordering::SeqCst);
                                let _ = w2.flush();
                                // Restauration assurée par la sortie du processus.
                                std::process::exit(0);
                            }
                            0x01 if ic.load(Ordering::SeqCst) => {
                                let _ =
                                    writeln!(w2, "{}", json!({"type": "input", "data": "\u{1}"}));
                            }
                            _ => {}
                        }
                        let _ = w2.flush();
                        continue;
                    }
                    if b == 0x01 {
                        prefix = true;
                        continue;
                    }
                    if ic.load(Ordering::SeqCst) {
                        let s = String::from_utf8_lossy(&[b]).into_owned();
                        let _ = writeln!(w2, "{}", json!({"type": "input", "data": s}));
                        let _ = w2.flush();
                    }
                }
            }
        });
    }
    // Thread dimensions du client qui a la main
    {
        let mut w3 = match stream.try_clone() {
            Ok(s) => s,
            Err(_) => return 1,
        };
        let ic = in_control.clone();
        std::thread::spawn(move || {
            let mut last = winsize();
            loop {
                std::thread::sleep(std::time::Duration::from_millis(300));
                let cur = winsize();
                if cur != last {
                    last = cur;
                    if ic.load(Ordering::SeqCst) {
                        let _ = writeln!(
                            w3,
                            "{}",
                            json!({"type": "resize", "rows": cur.0, "cols": cur.1})
                        );
                        let _ = w3.flush();
                    }
                }
            }
        });
    }

    if writeln!(
        w,
        "{}",
        json!({"id": 1, "method": "attach", "params": {"session_id": session_id}})
    )
    .is_err()
    {
        return 1;
    }
    let _ = w.flush();
    eprintln!("[attach] Ctrl-A t = prendre la main · Ctrl-A r = rendre · Ctrl-A d = détacher");
    let mut stdout = std::io::stdout().lock();
    line.clear();
    while reader.read_line(&mut line).unwrap_or(0) > 0 {
        let v: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
        line.clear();
        match v.get("type").and_then(|x| x.as_str()).unwrap_or("") {
            "output" | "screen" => {
                let key = if v.get("screen").is_some() {
                    "screen"
                } else {
                    "data"
                };
                if let Some(d) = v.get(key).and_then(|x| x.as_str()) {
                    let _ = write!(stdout, "{d}");
                    let _ = stdout.flush();
                }
            }
            "control" => {
                let mode = v.get("control_mode").and_then(|x| x.as_str()).unwrap_or("");
                in_control.store(mode == "HUMAN", Ordering::SeqCst);
                eprintln!("\r\n[attach] mode {mode}");
            }
            "error" => {
                eprintln!(
                    "\r\n[attach] {}: {}",
                    v.get("code").and_then(|x| x.as_str()).unwrap_or(""),
                    v.get("message").and_then(|x| x.as_str()).unwrap_or("")
                );
                return 1;
            }
            _ => {}
        }
        if detached.load(Ordering::SeqCst) {
            break;
        }
    }
    0
}
