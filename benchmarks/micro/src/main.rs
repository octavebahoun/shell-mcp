//! Microbenchmarks des couches isolées : JSON serde réel, pipes stdio bruts,
//! socket Unix écho, et noyau PTY direct (sans MCP ni service shell-mcp).
use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::time::Instant;

fn med(mut v: Vec<f64>) -> f64 { v.sort_by(|a, b| a.partial_cmp(b).unwrap()); v[v.len() / 2] }
fn p95(mut v: Vec<f64>) -> f64 { v.sort_by(|a, b| a.partial_cmp(b).unwrap()); v[(v.len() as f64 * 0.95) as usize] }

fn json_bench(size: usize, iters: usize) -> (f64, f64, usize) {
    let base = serde_json::json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"shell_read","arguments":{"id":"s-1","cursor":0},"pad":""}});
    let base_len = serde_json::to_string(&base).unwrap().len();
    let mut v = base;
    v["params"]["pad"] = serde_json::Value::String("x".repeat(size.saturating_sub(base_len)));
    let encoded = serde_json::to_string(&v).unwrap();
    let mut ser = Vec::new();
    let mut de = Vec::new();
    for _ in 0..iters {
        let t = Instant::now(); let s = serde_json::to_string(&v).unwrap(); ser.push(t.elapsed().as_nanos() as f64);
        let t = Instant::now(); let _: serde_json::Value = serde_json::from_str(&s).unwrap(); de.push(t.elapsed().as_nanos() as f64);
    }
    (med(ser) / 1000.0, med(de) / 1000.0, encoded.len())
}

fn pipe_bench(size: usize, iters: usize) -> f64 {
    let mut child = std::process::Command::new("cat")
        .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped())
        .spawn().unwrap();
    let mut w = child.stdin.take().unwrap();
    let mut r = child.stdout.take().unwrap();
    let payload = vec![b'x'; size];
    let mut times = Vec::new();
    let mut buf = vec![0u8; size];
    for _ in 0..iters {
        let t = Instant::now();
        // morceaux de 8 Kio entrelacés : jamais de blocage sur un tampon plein
        for (chunk, out) in payload.chunks(8192).zip(buf.chunks_mut(8192)) {
            w.write_all(chunk).unwrap(); w.flush().unwrap();
            let mut got = 0;
            while got < chunk.len() { let n = r.read(&mut out[got..]).unwrap(); assert!(n > 0); got += n; }
        }
        times.push(t.elapsed().as_nanos() as f64);
    }
    let _ = child.kill();
    med(times) / 1000.0
}

fn unix_bench(size: usize, iters: usize) -> f64 {
    let path = format!("/tmp/micro-echo-{}.sock", std::process::id());
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path).unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            if let Ok(mut s) = stream {
                std::thread::spawn(move || {
                    let mut b = [0u8; 65536];
                    loop {
                        match s.read(&mut b) { Ok(0) | Err(_) => break, Ok(n) => if s.write_all(&b[..n]).is_err() { break; } }
                    }
                });
            }
        }
    });
    let mut c = UnixStream::connect(&path).unwrap();
    let payload = vec![b'y'; size];
    let mut buf = vec![0u8; size];
    let mut times = Vec::new();
    for _ in 0..iters {
        let t = Instant::now();
        for (chunk, out) in payload.chunks(8192).zip(buf.chunks_mut(8192)) {
            c.write_all(chunk).unwrap();
            let mut got = 0;
            while got < chunk.len() { match c.read(&mut out[got..]) { Ok(n) => got += n, Ok(0) | Err(_) => break } }
        }
        times.push(t.elapsed().as_nanos() as f64);
    }
    let _ = std::fs::remove_file(&path);
    med(times) / 1000.0
}

fn pty_bench(size: usize, iters: usize) -> f64 {
    unsafe {
        let mut master = 0; let mut slave = 0;
        assert_eq!(libc::openpty(&mut master, &mut slave, std::ptr::null_mut(), std::ptr::null(), std::ptr::null()), 0);
        // mode brut sur l'esclave : pas d'écho, aller-retour noyau seul
        let mut tio: libc::termios = std::mem::zeroed();
        libc::tcgetattr(slave, &mut tio);
        libc::cfmakeraw(&mut tio);
        libc::tcsetattr(slave, libc::TCSANOW, &tio);
        let pid = libc::fork();
        if pid == 0 {
            libc::close(master);
            libc::setsid(); libc::ioctl(slave, libc::TIOCSCTTY, 0);
            libc::dup2(slave, 0); libc::dup2(slave, 1); libc::dup2(slave, 2);
            let cat = b"/bin/cat\0".as_ptr() as *const libc::c_char;
            let argv: [*const libc::c_char; 2] = [cat, std::ptr::null()];
            libc::execvp(cat, argv.as_ptr());
            libc::_exit(127);
        }
        libc::close(slave);
        let payload = vec![b'z'; size];
        let mut buf = vec![0u8; size];
        let mut times = Vec::new();
        for _ in 0..iters {
            let t = Instant::now();
            for (chunk, out) in payload.chunks(8192).zip(buf.chunks_mut(8192)) {
                let mut off = 0;
                while off < chunk.len() {
                    let n = libc::write(master, chunk.as_ptr().add(off) as *const libc::c_void, chunk.len() - off);
                    assert!(n > 0); off += n as usize;
                }
                let mut got = 0;
                while got < chunk.len() {
                    let n = libc::read(master, out.as_mut_ptr().add(got) as *mut libc::c_void, chunk.len() - got);
                    assert!(n > 0); got += n as usize;
                }
            }
            times.push(t.elapsed().as_nanos() as f64);
        }
        libc::kill(pid, libc::SIGKILL);
        libc::close(master);
        med(times) / 1000.0
    }
}

fn main() {
    let iters = 2000usize;
    let mut out = serde_json::json!({});
    for size in [1024usize, 10240, 102400] {
        let (ser, de, real) = json_bench(size, 2000);
        out[format!("json_{size}")] = serde_json::json!({"taille_encodee_octets": real, "ser_us_median": ser, "de_us_median": de,
                                                          "pipes_us_median": pipe_bench(size, iters), "unix_echo_us_median": unix_bench(size, iters),
                                                          "pty_direct_us_median": pty_bench(size, iters)});
    }
    println!("{}", serde_json::to_string_pretty(&out).unwrap());
}
