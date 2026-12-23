use crate::service::{read_token, socket_path};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;

pub struct Client {
    stream: UnixStream,
    reader: BufReader<UnixStream>,
    next_id: u64,
}

impl Client {
    pub fn connect(role: &str, agent_id: &str) -> std::io::Result<Self> {
        let token = read_token().map_err(|e| {
            std::io::Error::new(e.kind(), format!("jeton illisible (service lancé ?): {e}"))
        })?;
        let stream = UnixStream::connect(socket_path())?;
        let mut w = stream.try_clone()?;
        writeln!(
            w,
            "{}",
            json!({"type": "hello", "role": role, "agent_id": agent_id, "token": token})
        )?;
        w.flush()?;
        let mut reader = BufReader::new(stream.try_clone()?);
        let mut line = String::new();
        reader.read_line(&mut line)?;
        let v: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
        if v.get("ok").and_then(|x| x.as_bool()) != Some(true) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                format!("authentification refusée: {line}"),
            ));
        }
        Ok(Self {
            stream,
            reader,
            next_id: 1,
        })
    }

    pub fn call(&mut self, method: &str, params: Value) -> Result<Value, (String, String)> {
        let id = self.next_id;
        self.next_id += 1;
        let mut w = self.stream.try_clone().map_err(io_err)?;
        writeln!(
            w,
            "{}",
            json!({"id": id, "method": method, "params": params})
        )
        .map_err(io_err)?;
        w.flush().map_err(io_err)?;
        let mut line = String::new();
        self.reader.read_line(&mut line).map_err(io_err)?;
        let v: Value =
            serde_json::from_str(&line).map_err(|e| ("IO_ERROR".to_string(), e.to_string()))?;
        if v.get("ok").and_then(|x| x.as_bool()) == Some(true) {
            Ok(v.get("result").cloned().unwrap_or(Value::Null))
        } else {
            let e = v.get("error").cloned().unwrap_or(Value::Null);
            Err((
                e.get("code")
                    .and_then(|x| x.as_str())
                    .unwrap_or("ERROR")
                    .to_string(),
                e.get("message")
                    .and_then(|x| x.as_str())
                    .unwrap_or("erreur")
                    .to_string(),
            ))
        }
    }
}

fn io_err(e: std::io::Error) -> (String, String) {
    ("IO_ERROR".into(), e.to_string())
}
