use crate::client::Client;
use serde_json::{json, Value};
use std::io::{BufRead, Write};

fn tool(name: &str, desc: &str, props: Value, required: &[&str]) -> Value {
    json!({"name": name, "description": desc,
           "inputSchema": {"type": "object", "properties": props, "required": required},
           "outputSchema": {"type": "object"}})
}

pub fn tools_list() -> Value {
    let id = json!({"type": "string", "description": "session_id"});
    json!({"tools": [
        tool("shell_open", "Ouvre ou retrouve la session de cet agent. Exemple: {\"cwd\":\"/tmp\",\"rows\":24,\"cols\":80}",
             json!({"cwd": {"type": "string"}, "rows": {"type": "integer"}, "cols": {"type": "integer"}}), &[]),
        tool("shell_list", "Liste uniquement les sessions accessibles à l'agent. Exemple: {}", json!({}), &[]),
        tool("shell_status", "État, mode AGENT/HUMAN, dimensions, cwd et processus local au premier plan (nom seul). Exemple: {\"id\":\"s-1\"}",
             json!({"id": id}), &["id"]),
        tool("shell_resize", "Redimensionne le PTY (mode AGENT). Exemple: {\"id\":\"s-1\",\"rows\":40,\"cols\":120}",
             json!({"id": id, "rows": {"type": "integer"}, "cols": {"type": "integer"}}), &["id", "rows", "cols"]),
        tool("shell_execute", "Soumet une commande au Bash local libre; attend au plus wait_ms sans tuer. Exemple: {\"id\":\"s-1\",\"command\":\"pwd\",\"wait_ms\":2000}",
             json!({"id": id, "command": {"type": "string"}, "wait_ms": {"type": "integer"}}), &["id", "command"]),
        tool("shell_read", "Lit la suite du flux depuis cursor. Exemple: {\"id\":\"s-1\",\"cursor\":0,\"max_bytes\":8192,\"wait_ms\":1000}",
             json!({"id": id, "cursor": {"type": "integer"}, "max_bytes": {"type": "integer"}, "wait_ms": {"type": "integer"}}), &["id", "cursor"]),
        tool("shell_write", "Envoie du texte sans Entrée implicite, ou des touches (Enter, Esc, Up…). Pour SSH/Vim/REPL. Exemple: {\"id\":\"s-1\",\"keys\":\"Enter\"}",
             json!({"id": id, "text": {"type": "string"}, "keys": {"type": "string"}}), &["id"]),
        tool("shell_screen", "Écran visible en texte, curseur, dimensions, mode normal/alternatif. Exemple: {\"id\":\"s-1\"}",
             json!({"id": id}), &["id"]),
        tool("shell_interrupt", "Envoie Ctrl+C dans le PTY sans tuer Bash. Exemple: {\"id\":\"s-1\"}", json!({"id": id}), &["id"]),
        tool("shell_kill", "Tue (SIGKILL) le processus au premier plan qui ignore Ctrl+C, sans toucher Bash. Rend killed:false si rien ne tourne. Exemple: {\"id\":\"s-1\"}", json!({"id": id}), &["id"]),
        tool("shell_close", "Ferme la session et libère les ressources. Exemple: {\"id\":\"s-1\"}", json!({"id": id}), &["id"]),
    ]})
}

fn map_tool(name: &str, args: &Value) -> Option<(&'static str, Value)> {
    let id = args.get("id").and_then(|v| v.as_str()).unwrap_or("");
    let sid = json!({"session_id": id});
    let with = |extra: Value| {
        let mut m = sid.clone();
        if let (Some(a), Some(b)) = (m.as_object_mut(), extra.as_object()) {
            for (k, v) in b {
                a.insert(k.clone(), v.clone());
            }
        }
        m
    };
    Some(match name {
        "shell_open" => (
            "open",
            json!({"cwd": args.get("cwd"), "rows": args.get("rows").and_then(|v| v.as_u64()).unwrap_or(24),
                                        "cols": args.get("cols").and_then(|v| v.as_u64()).unwrap_or(80)}),
        ),
        "shell_list" => ("list", json!({})),
        "shell_status" => ("status", sid),
        "shell_resize" => (
            "resize",
            with(json!({"rows": args.get("rows"), "cols": args.get("cols")})),
        ),
        "shell_execute" => (
            "execute",
            with(
                json!({"command": args.get("command").and_then(|v| v.as_str()).unwrap_or(""),
                                                  "wait_ms": args.get("wait_ms").and_then(|v| v.as_u64()).unwrap_or(0)}),
            ),
        ),
        "shell_read" => (
            "read",
            with(
                json!({"cursor": args.get("cursor").and_then(|v| v.as_u64()).unwrap_or(0),
                                             "max_bytes": args.get("max_bytes").and_then(|v| v.as_u64()).unwrap_or(8192),
                                             "wait_ms": args.get("wait_ms").and_then(|v| v.as_u64()).unwrap_or(0)}),
            ),
        ),
        "shell_write" => (
            "write",
            with(json!({"text": args.get("text"), "keys": args.get("keys")})),
        ),
        "shell_screen" => ("screen", sid),
        "shell_interrupt" => ("interrupt", sid),
        "shell_kill" => ("kill", sid),
        "shell_close" => ("close", sid),
        _ => return None,
    })
}

/// Adaptateur MCP sur stdio : stdout = MCP uniquement, stderr = diagnostics expurgés.
pub fn run() -> i32 {
    let agent_id = std::env::var("SHELL_MCP_AGENT_ID").unwrap_or_else(|_| {
        eprintln!("[shell-mcp] SHELL_MCP_AGENT_ID absent: identité par défaut (le lanceur de confiance doit le fournir)");
        format!("agent-{}", std::process::id())
    });
    let mut client = match Client::connect("agent", &agent_id) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("[shell-mcp] connexion au service impossible: {e}");
            return 1;
        }
    };
    let stdin = std::io::stdin();
    let mut out = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let line = match line {
            Ok(l) => l,
            Err(_) => break,
        };
        if line.trim().is_empty() {
            continue;
        }
        let req: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(_) => continue,
        };
        let id = req.get("id").cloned().unwrap_or(Value::Null);
        let method = req.get("method").and_then(|v| v.as_str()).unwrap_or("");
        let resp: Option<Value> = match method {
            "initialize" => Some(json!({"jsonrpc": "2.0", "id": id, "result": {
                "protocolVersion": req.get("params").and_then(|p| p.get("protocolVersion")).and_then(|v| v.as_str()).unwrap_or("2025-03-26"),
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "shell-mcp", "version": env!("CARGO_PKG_VERSION")}}})),
            "ping" => Some(json!({"jsonrpc": "2.0", "id": id, "result": {}})),
            "tools/list" => Some(json!({"jsonrpc": "2.0", "id": id, "result": tools_list()})),
            "tools/call" => {
                let params = req.get("params").cloned().unwrap_or(Value::Null);
                let name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
                let args = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                let result = match map_tool(name, &args) {
                    Some((m, p)) => client.call(m, p),
                    None => Err(("UNKNOWN_TOOL".into(), format!("outil inconnu: {name}"))),
                };
                Some(match result {
                    Ok(v) => json!({"jsonrpc": "2.0", "id": id, "result": {
                        "content": [{"type": "text", "text": v.to_string()}], "structuredContent": v, "isError": false}}),
                    Err((code, msg)) => json!({"jsonrpc": "2.0", "id": id, "result": {
                        "content": [{"type": "text", "text": format!("{code}: {msg}")}], "isError": true}}),
                })
            }
            _ if id == Value::Null => None, // notification
            _ => Some(
                json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "méthode inconnue"}}),
            ),
        };
        if let Some(r) = resp {
            let _ = writeln!(out, "{r}");
            let _ = out.flush();
        }
    }
    0
}
