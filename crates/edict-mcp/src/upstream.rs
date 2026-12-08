use crate::canon::{EdictStore, UpstreamRow};
use crate::otel::timestamp_ns;
use crate::rpc::RpcEnv;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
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

struct LiveUpstream {
    cmd: Vec<String>,
    tools: Vec<Value>,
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
    fn status_json(&self) -> Value {
        json!({
            "state": "connected",
            "protocol_version": self.protocol_version,
            "conformance": conformance_tier(&self.protocol_version),
            "capabilities": self.capabilities,
            "schema_valid": self.schema_valid,
            "tool_count": self.tools.len()
        })
    }

    fn spawn(project: &Path, row: &UpstreamRow, next_id: &AtomicU64) -> Result<Self, String> {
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

    fn request(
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

pub(crate) fn is_allowed(allow: &[String], name: &str) -> bool {
    allow.iter().any(|p| {
        p == "*"
            || p == name
            || p.strip_suffix('*')
                .is_some_and(|prefix| name.starts_with(prefix))
    })
}

fn decode_upstream_reply(id: &str, resp: Result<Value, String>) -> (bool, Value) {
    match resp {
        Ok(v) if v.get("error").is_some() => (
            false,
            json!({ "isError": true, "content": [{ "type": "text", "text": v["error"].to_string() }] }),
        ),
        Ok(v) => {
            let result = v.get("result").cloned().unwrap_or_else(|| json!({}));
            let is_err = result
                .get("isError")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            (!is_err, result)
        }
        Err(e) => (
            false,
            json!({ "isError": true, "content": [{ "type": "text", "text": format!("UPSTREAM_ERROR [{id}]: {e}") }] }),
        ),
    }
}

pub(crate) struct UpstreamPool {
    live: Mutex<BTreeMap<String, Arc<Mutex<LiveUpstream>>>>,
    last_errors: Mutex<BTreeMap<String, String>>,
    next_id: AtomicU64,
}

impl Default for UpstreamPool {
    fn default() -> Self {
        Self {
            live: Mutex::new(BTreeMap::new()),
            last_errors: Mutex::new(BTreeMap::new()),
            next_id: AtomicU64::new(1),
        }
    }
}

impl UpstreamPool {
    pub(crate) fn reconcile(&self, store: &EdictStore) {
        let Ok(mut map) = self.live.lock() else {
            return;
        };
        map.retain(|id, handle| {
            store.upstreams.iter().any(|u| {
                u.toggle != 0 && u.id == *id && handle.lock().is_ok_and(|g| g.cmd == u.cmd)
            })
        });
    }

    pub(crate) fn shutdown(&self) {
        if let Ok(mut map) = self.live.lock() {
            map.clear();
        }
    }

    pub(crate) fn status_report(&self, store: &EdictStore) -> BTreeMap<String, Value> {
        let mut out = BTreeMap::new();
        let live = self.live.lock().ok();
        let errs = self.last_errors.lock().ok();
        for u in &store.upstreams {
            let status = if u.toggle == 0 {
                json!({ "state": "disabled", "conformance": "unknown" })
            } else if let Some(handle) = live.as_ref().and_then(|m| m.get(&u.id))
                && let Ok(g) = handle.lock()
            {
                g.status_json()
            } else if let Some(err) = errs.as_ref().and_then(|m| m.get(&u.id)) {
                json!({ "state": "error", "conformance": "unknown", "error": err })
            } else {
                json!({ "state": "idle", "conformance": "unknown" })
            };
            out.insert(u.id.clone(), status);
        }
        out
    }

    fn ensure(
        &self,
        project: &Path,
        row: &UpstreamRow,
    ) -> Result<Arc<Mutex<LiveUpstream>>, String> {
        let mut map = self.live.lock().map_err(|_| "upstream pool poisoned")?;
        if let Some(existing) = map.get(&row.id)
            && existing.lock().is_ok_and(|g| g.cmd == row.cmd)
        {
            return Ok(Arc::clone(existing));
        }
        match LiveUpstream::spawn(project, row, &self.next_id) {
            Ok(live) => {
                if let Ok(mut errs) = self.last_errors.lock() {
                    errs.remove(&row.id);
                }
                let spawned = Arc::new(Mutex::new(live));
                map.insert(row.id.clone(), Arc::clone(&spawned));
                Ok(spawned)
            }
            Err(e) => {
                if let Ok(mut errs) = self.last_errors.lock() {
                    errs.insert(row.id.clone(), e.clone());
                }
                Err(e)
            }
        }
    }

    fn drop_live(&self, id: &str) {
        if let Ok(mut map) = self.live.lock() {
            map.remove(id);
        }
    }

    pub(crate) fn list_tools(&self, project: &Path, store: &EdictStore) -> Vec<Value> {
        self.reconcile(store);
        let mut out = Vec::new();
        for row in store.upstreams.iter().filter(|u| u.toggle != 0) {
            if let Ok(handle) = self.ensure(project, row)
                && let Ok(guard) = handle.lock()
            {
                for tool in &guard.tools {
                    if tool
                        .get("name")
                        .and_then(Value::as_str)
                        .is_some_and(|n| is_allowed(&row.allow, n))
                    {
                        out.push(tool.clone());
                    }
                }
            }
        }
        out
    }

    fn find_owners<'a>(
        &self,
        project: &Path,
        store: &'a EdictStore,
        name: &str,
    ) -> Vec<&'a UpstreamRow> {
        store
            .upstreams
            .iter()
            .filter(|u| u.toggle != 0 && is_allowed(&u.allow, name))
            .filter(|row| {
                self.ensure(project, row)
                    .ok()
                    .and_then(|h| {
                        h.lock().ok().map(|g| {
                            g.tools
                                .iter()
                                .any(|t| t.get("name").and_then(Value::as_str) == Some(name))
                        })
                    })
                    .unwrap_or(false)
            })
            .collect()
    }

    pub(crate) fn call_tool(
        &self,
        env: &RpcEnv<'_>,
        name: &str,
        args: &Value,
        on_notify: &mut dyn FnMut(&Value),
    ) -> Option<Value> {
        self.reconcile(env.store);
        let owners = self.find_owners(env.project, env.store, name);
        if owners.is_empty() {
            return None;
        }
        if owners.len() > 1 {
            return Some(json!({
                "isError": true,
                "content": [{ "type": "text", "text": format!("UPSTREAM_COLLISION: '{name}' exported by multiple upstreams") }]
            }));
        }
        let row = owners[0];
        let t0 = timestamp_ns();
        let params = json!({ "name": name, "arguments": args });
        let mut resp = self.call_once(env.project, row, &params, on_notify);
        if resp.is_err() {
            self.drop_live(&row.id);
            resp = self.call_once(env.project, row, &params, on_notify);
        }
        let (ok, payload) = decode_upstream_reply(&row.id, resp);
        env.otel.emit_span(
            &format!("edict.tool.{}.{name}", row.id),
            t0,
            timestamp_ns(),
            ok,
            json!([
                { "key": "upstream.id", "value": { "stringValue": row.id } },
                { "key": "tool.name", "value": { "stringValue": name } }
            ]),
        );
        env.otel.emit_log(
            if ok { "INFO" } else { "ERROR" },
            &format!(
                "mcp upstream/{} {name} -> {}",
                row.id,
                if ok { "ok" } else { "error" }
            ),
        );
        Some(payload)
    }

    fn call_once(
        &self,
        project: &Path,
        row: &UpstreamRow,
        params: &Value,
        on_notify: &mut dyn FnMut(&Value),
    ) -> Result<Value, String> {
        let handle = self.ensure(project, row)?;
        let mut guard = handle.lock().map_err(|_| "upstream mutex poisoned")?;
        guard.request(&self.next_id, "tools/call", params.clone(), on_notify)
    }
}
