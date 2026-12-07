use crate::model::UpstreamRow;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::Duration;

fn conformance_tier(ver: &str) -> &'static str {
    match ver {
        "2026-07-28" => "modern",
        "2025-11-25" | "2025-06-18" => "current",
        "2025-03-26" | "2024-11-05" => "legacy",
        _ => "unknown",
    }
}

pub(super) struct LiveUpstream {
    pub(super) cmd: Vec<String>,
    pub(super) tools: Vec<Value>,
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
    protocol_version: String,
    capabilities: Vec<String>,
    schema_valid: bool,
}

impl Drop for LiveUpstream {
    fn drop(&mut self) {
        self.stdin.take();
        for _ in 0..20 {
            if let Ok(Some(_)) = self.child.try_wait() {
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl LiveUpstream {
    pub(super) fn status_json(&self) -> Value {
        json!({
            "state": "connected",
            "protocol_version": self.protocol_version,
            "conformance": conformance_tier(&self.protocol_version),
            "capabilities": self.capabilities,
            "schema_valid": self.schema_valid,
            "tool_count": self.tools.len()
        })
    }

    pub(super) fn spawn(
        project: &Path,
        row: &UpstreamRow,
        next_id: &AtomicU64,
    ) -> Result<Self, String> {
        let mut child = Command::new(&row.cmd[0])
            .args(&row.cmd[1..])
            .current_dir(project)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|e| format!("spawn '{}' failed: {e}", row.cmd[0]))?;
        let stdin = child.stdin.take().ok_or("missing child stdin")?;
        let stdout = BufReader::new(child.stdout.take().ok_or("missing child stdout")?);
        let mut live = Self {
            cmd: row.cmd.clone(),
            tools: Vec::new(),
            child,
            stdin: Some(stdin),
            stdout,
            protocol_version: "unknown".to_string(),
            capabilities: Vec::new(),
            schema_valid: true,
        };
        let mut ignore = |_: &Value| {};
        let init_resp = live.request(
            next_id,
            "initialize",
            json!({
                "protocolVersion": "2025-11-25",
                "capabilities": {},
                "clientInfo": { "name": "edict", "version": env!("CARGO_PKG_VERSION") }
            }),
            &mut ignore,
        )?;
        live.protocol_version = init_resp
            .pointer("/result/protocolVersion")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string();
        live.capabilities = init_resp
            .pointer("/result/capabilities")
            .and_then(Value::as_object)
            .map(|m| m.keys().cloned().collect())
            .unwrap_or_default();
        live.send_line(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))?;
        let list = live.request(next_id, "tools/list", json!({}), &mut ignore)?;
        live.tools = list
            .pointer("/result/tools")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        live.schema_valid = live.tools.iter().all(|t| {
            t.get("name").and_then(Value::as_str).is_some()
                && t.get("inputSchema").and_then(Value::as_object).is_some()
        });
        Ok(live)
    }

    fn send_line(&mut self, msg: &Value) -> Result<(), String> {
        let stdin = self.stdin.as_mut().ok_or("upstream stdin closed")?;
        writeln!(stdin, "{msg}").map_err(|e| format!("write failed: {e}"))?;
        stdin.flush().map_err(|e| format!("flush failed: {e}"))
    }

    pub(super) fn request(
        &mut self,
        next_id: &AtomicU64,
        method: &str,
        params: Value,
        on_notify: &mut dyn FnMut(&Value),
    ) -> Result<Value, String> {
        let req_id = next_id.fetch_add(1, Ordering::Relaxed);
        self.send_line(
            &json!({ "jsonrpc": "2.0", "id": req_id, "method": method, "params": params }),
        )?;
        let mut line = String::new();
        loop {
            line.clear();
            let n = self
                .stdout
                .read_line(&mut line)
                .map_err(|e| format!("read failed: {e}"))?;
            if n == 0 {
                return Err("upstream closed stdout (EOF)".to_string());
            }
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
                continue;
            };
            if val.get("id").is_none() && val.get("method").is_some() {
                on_notify(&val);
                continue;
            }
            if val.get("id").and_then(Value::as_u64) == Some(req_id) {
                return Ok(val);
            }
        }
    }
}
