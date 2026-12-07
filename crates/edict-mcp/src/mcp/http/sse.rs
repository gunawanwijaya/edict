use super::guards::{check_mcp_dns_rebinding, header_val, respond_mcp_json, respond_with_ct};
use super::sse_post::serve_mcp_sse_post;
use crate::mcp::rpc::handle_jsonrpc_ext;
use crate::mcp::upstream::UpstreamPool;
use crate::model::EdictStore;
use crate::otel::OtelClient;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{self, Write};
use std::path::Path;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU64, Ordering},
    mpsc,
};
use std::thread;
use std::time::Duration;
use tiny_http::{Method, Request, Response, StatusCode};

#[derive(Default)]
pub(super) struct SessionHub {
    seq: AtomicU64,
    pending_rpc: Mutex<BTreeMap<u64, mpsc::Sender<Value>>>,
    pending_resume: Mutex<BTreeMap<String, Value>>,
}

impl SessionHub {
    pub(super) fn next_session_id(&self) -> String {
        format!(
            "edict-session-{}",
            self.seq.fetch_add(1, Ordering::Relaxed) + 1
        )
    }

    pub(super) fn resolve_rpc(&self, msg: &Value) {
        if let Some(id) = msg.get("id").and_then(Value::as_u64)
            && let Ok(mut map) = self.pending_rpc.lock()
            && let Some(tx) = map.remove(&id)
        {
            let _ = tx.send(msg.clone());
        }
    }

    pub(super) fn call_over_sse(
        &self,
        writer: &mut dyn Write,
        method: &str,
        params: Value,
    ) -> Result<Value, String> {
        let req_id = self.seq.fetch_add(1, Ordering::Relaxed) + 50_000;
        let (tx, rx) = mpsc::channel();
        if let Ok(mut map) = self.pending_rpc.lock() {
            map.insert(req_id, tx);
        }
        let ev = format!(
            "event: message\nid: rpc-{req_id}\ndata: {}\n\n",
            json!({ "jsonrpc": "2.0", "id": req_id, "method": method, "params": params })
        );
        if let Err(e) = write_sse_chunk(writer, &ev) {
            if let Ok(mut map) = self.pending_rpc.lock() {
                map.remove(&req_id);
            }
            return Err(format!("SSE write failed: {e}"));
        }
        match rx.recv_timeout(Duration::from_secs(5)) {
            Ok(resp) => Ok(resp),
            Err(e) => {
                if let Ok(mut map) = self.pending_rpc.lock() {
                    map.remove(&req_id);
                }
                Err(format!("Client RPC timeout ({method}): {e}"))
            }
        }
    }

    pub(super) fn stage_resume(&self, resp: Value) -> String {
        let ev_id = format!("reconn-{}", self.seq.fetch_add(1, Ordering::Relaxed) + 1);
        if let Ok(mut map) = self.pending_resume.lock() {
            map.insert(ev_id.clone(), resp);
        }
        ev_id
    }

    pub(super) fn take_resume(&self, ev_id: &str) -> Option<Value> {
        self.pending_resume
            .lock()
            .ok()
            .and_then(|mut m| m.remove(ev_id))
    }
}

pub(super) fn write_sse_headers(w: &mut dyn Write, session_id: &str) -> io::Result<()> {
    write!(
        w,
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache, no-store\r\nConnection: keep-alive\r\nTransfer-Encoding: chunked\r\nmcp-session-id: {session_id}\r\nCross-Origin-Opener-Policy: same-origin\r\nCross-Origin-Embedder-Policy: require-corp\r\nCross-Origin-Resource-Policy: same-origin\r\nX-Content-Type-Options: nosniff\r\n\r\n"
    )?;
    w.flush()
}

pub(super) fn write_sse_chunk(w: &mut dyn Write, payload: &str) -> io::Result<()> {
    write!(w, "{:X}\r\n{payload}\r\n", payload.len())?;
    w.flush()
}

pub(super) fn finish_sse_stream(w: &mut dyn Write) -> io::Result<()> {
    w.write_all(b"0\r\n\r\n")?;
    w.flush()
}

#[allow(clippy::too_many_arguments)]
pub(super) fn dispatch_mcp_http(
    mut req: Request,
    method: Method,
    stdio_mode: bool,
    shutting_down: &AtomicBool,
    project: &Path,
    edict_dir: &Path,
    otel: &OtelClient,
    upstreams: &Arc<UpstreamPool>,
    hub: &Arc<SessionHub>,
) {
    if let Err(msg) = check_mcp_dns_rebinding(&req) {
        respond_with_ct(
            req,
            Response::from_string(json!({ "error": msg }).to_string())
                .with_status_code(StatusCode(403)),
            "application/json",
        );
        return;
    }
    if stdio_mode {
        respond_with_ct(
            req,
            Response::from_string("POST /mcp disabled in --stdio mode")
                .with_status_code(StatusCode(405)),
            "text/plain; charset=utf-8",
        );
        return;
    }
    if method == Method::Delete {
        respond_with_ct(
            req,
            Response::empty(StatusCode(200)),
            "text/plain; charset=utf-8",
        );
        return;
    }
    if method == Method::Get {
        let sess = header_val(&req, "mcp-session-id").unwrap_or_else(|| hub.next_session_id());
        if let Some(last_id) = header_val(&req, "Last-Event-ID")
            && let Some(resumed) = hub.take_resume(&last_id)
        {
            let mut w = req.into_writer();
            if write_sse_headers(&mut w, &sess).is_ok() {
                let _ = write_sse_chunk(
                    &mut w,
                    &format!("event: message\nid: resumed\ndata: {resumed}\n\n"),
                );
                let _ = finish_sse_stream(&mut w);
            }
            return;
        }
        respond_with_ct(
            req,
            Response::from_string("Method Not Allowed").with_status_code(StatusCode(405)),
            "text/plain; charset=utf-8",
        );
        return;
    }
    if method != Method::Post {
        respond_with_ct(
            req,
            Response::from_string("Method Not Allowed").with_status_code(StatusCode(405)),
            "text/plain; charset=utf-8",
        );
        return;
    }
    let session_id = header_val(&req, "mcp-session-id").unwrap_or_else(|| hub.next_session_id());
    let wants_sse = header_val(&req, "Accept").is_some_and(|a| a.contains("text/event-stream"));
    let mut body = String::new();
    let _ = req.as_reader().read_to_string(&mut body);
    let Ok(parsed) = serde_json::from_str::<Value>(&body) else {
        respond_mcp_json(
            req,
            json!({ "error": "Invalid JSON" }).to_string(),
            &session_id,
        );
        return;
    };
    if parsed.get("method").is_none() && parsed.get("id").is_some() {
        hub.resolve_rpc(&parsed);
        respond_with_ct(
            req,
            Response::empty(StatusCode(202)),
            "text/plain; charset=utf-8",
        );
        return;
    }
    if parsed.get("id").is_some()
        && wants_sse
        && parsed.get("method").and_then(Value::as_str) != Some("initialize")
        && !shutting_down.load(Ordering::SeqCst)
    {
        let (p_bg, e_bg, up_bg, hub_bg) = (
            project.to_path_buf(),
            edict_dir.to_path_buf(),
            Arc::clone(upstreams),
            Arc::clone(hub),
        );
        thread::spawn(move || {
            serve_mcp_sse_post(req, parsed, session_id, &p_bg, &e_bg, &up_bg, &hub_bg)
        });
        return;
    }
    let maybe_resp = match EdictStore::load_or_empty(edict_dir) {
        Ok(store) => {
            let mut log_notify = |n: &Value| otel.emit_log("INFO", &n.to_string());
            let mut no_client = |_: &str, _: Value| Err("Client RPC requires SSE".to_string());
            handle_jsonrpc_ext(
                &parsed,
                project,
                edict_dir,
                &store,
                otel,
                upstreams,
                &mut log_notify,
                &mut no_client,
            )
        }
        Err(e) => Some(json!({ "error": e })),
    };
    if let Some(resp_val) = maybe_resp {
        let out_line = resp_val.to_string();
        println!("{out_line}");
        let _ = io::stdout().flush();
        respond_mcp_json(req, out_line, &session_id);
    } else {
        respond_with_ct(
            req,
            Response::empty(StatusCode(202)),
            "text/plain; charset=utf-8",
        );
    }
}
