mod attach;
mod client;
mod mcp;
mod pty;
mod ring;
mod service;
mod term;

use std::process::exit;

fn usage() -> ! {
    eprintln!("usage:\n  shell-mcp serve            service propriétaire des PTY (socket Unix privé)\n  shell-mcp mcp              adaptateur MCP sur stdio (env SHELL_MCP_AGENT_ID)\n  shell-mcp attach <id>      client humain (Ctrl-A t/r/d)");
    exit(2);
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let code = match args.get(1).map(|s| s.as_str()) {
        Some("serve") => match service::serve() {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("[shell-mcp] {e}");
                1
            }
        },
        Some("mcp") => mcp::run(),
        Some("attach") => match args.get(2) {
            Some(id) => attach::run(id),
            None => usage(),
        },
        _ => usage(),
    };
    exit(code);
}
