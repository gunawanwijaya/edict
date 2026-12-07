mod client;

use crate::model::{EdictStore, UpstreamRow};
use crate::otel::{OtelClient, timestamp_ns};
use client::LiveUpstream;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex};

pub(crate) fn is_allowed(allow: &[String], name: &str) -> bool {
    allow.iter().any(|p| {
        p == "*"
            || p == name
            || p.strip_suffix('*')
                .is_some_and(|prefix| name.starts_with(prefix))
    })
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

    pub(crate) fn call_tool(
        &self,
        project: &Path,
        store: &EdictStore,
        name: &str,
        args: &Value,
        otel: &OtelClient,
        on_notify: &mut dyn FnMut(&Value),
    ) -> Option<Value> {
        self.reconcile(store);
        let mut owners: Vec<&UpstreamRow> = Vec::new();
        for row in store
            .upstreams
            .iter()
            .filter(|u| u.toggle != 0 && is_allowed(&u.allow, name))
        {
            if let Ok(handle) = self.ensure(project, row)
                && let Ok(guard) = handle.lock()
                && guard
                    .tools
                    .iter()
                    .any(|t| t.get("name").and_then(Value::as_str) == Some(name))
            {
                owners.push(row);
            }
        }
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
        let mut resp = self.call_once(project, row, &params, on_notify);
        if resp.is_err() {
            self.drop_live(&row.id);
            resp = self.call_once(project, row, &params, on_notify);
        }
        let (ok, payload) = match resp {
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
                json!({ "isError": true, "content": [{ "type": "text", "text": format!("UPSTREAM_ERROR [{}]: {e}", row.id) }] }),
            ),
        };
        otel.emit_span(
            &format!("edict.tool.{}.{name}", row.id),
            t0,
            timestamp_ns(),
            ok,
            json!([
                { "key": "upstream.id", "value": { "stringValue": row.id } },
                { "key": "tool.name", "value": { "stringValue": name } }
            ]),
        );
        otel.emit_log(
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
