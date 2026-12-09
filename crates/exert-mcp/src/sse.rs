use crate::canon::ExertStore;
use crate::conformant::fixtures_enabled;
use crate::otel::OtelClient;
use crate::rpc::{RpcEnv, handle_jsonrpc_ext};
use crate::server::{
    HttpContext, check_mcp_dns_rebinding, header_val, respond_mcp_json, respond_with_ct,
};
use crate::upstream::UpstreamPool;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, Ordering},
    mpsc,
};
use std::thread;
use std::time::Duration;
use tiny_http::{Method, Request, Response, StatusCode};

struct SseJob {
    parsed: Value,
    session_id: String,
    project: PathBuf,
    exert_dir: PathBuf,
    upstreams: Arc<UpstreamPool>,
    hub: Arc<SessionHub>,
}

#[derive(Default)]
pub struct SessionHub {
    seq: AtomicU64,
    pending_rpc: Mutex<BTreeMap<u64, mpsc::Sender<Value>>>,
    pending_resume: Mutex<BTreeMap<String, Value>>,
}

impl SessionHub {
    fn next_session_id(&self) -> String {
        format!(
            "exert-session-{}",
            self.seq.fetch_add(1, Ordering::Relaxed) + 1
        )
    }

    fn resolve_rpc(&self, msg: &Value) {
        if let Some(id) = msg.get("id").and_then(Value::as_u64)
            && let Ok(mut map) = self.pending_rpc.lock()
            && let Some(tx) = map.remove(&id)
        {
            let _ = tx.send(msg.clone());
        }
    }

    fn call_over_sse(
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

    fn stage_resume(&self, resp: Value) -> String {
        let ev_id = format!("reconn-{}", self.seq.fetch_add(1, Ordering::Relaxed) + 1);
        if let Ok(mut map) = self.pending_resume.lock() {
            map.insert(ev_id.clone(), resp);
        }
        ev_id
    }

    fn take_resume(&self, ev_id: &str) -> Option<Value> {
        self.pending_resume
            .lock()
            .ok()
            .and_then(|mut m| m.remove(ev_id))
    }
}

fn write_sse_headers(w: &mut dyn Write, session_id: &str) -> io::Result<()> {
    write!(
        w,
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache, no-store\r\nConnection: keep-alive\r\nTransfer-Encoding: chunked\r\nmcp-session-id: {session_id}\r\nCross-Origin-Opener-Policy: same-origin\r\nCross-Origin-Embedder-Policy: require-corp\r\nCross-Origin-Resource-Policy: same-origin\r\nX-Content-Type-Options: nosniff\r\n\r\n"
    )?;
    w.flush()
}

fn write_sse_chunk(w: &mut dyn Write, payload: &str) -> io::Result<()> {
    write!(w, "{:X}\r\n{payload}\r\n", payload.len())?;
    w.flush()
}

fn finish_sse_stream(w: &mut dyn Write) -> io::Result<()> {
    w.write_all(b"0\r\n\r\n")?;
    w.flush()
}

fn eval_sse_jsonrpc(job: &SseJob, writer: &mut dyn Write) -> Option<Value> {
    let otel = OtelClient::from_env();
    match ExertStore::load_or_empty(&job.exert_dir) {
        Ok(store) => {
            let mut seq = 0_u64;
            let writer_cell = Mutex::new(writer);
            let mut on_notify = |n: &Value| {
                let s = n.to_string();
                otel.emit_log("INFO", &s);
                seq += 1;
                if let Ok(mut w) = writer_cell.lock() {
                    let _ = write_sse_chunk(
                        &mut **w,
                        &format!("event: message\nid: n-{seq}\ndata: {s}\n\n"),
                    );
                }
            };
            let mut call_client = |m: &str, p: Value| {
                let mut w = writer_cell
                    .lock()
                    .map_err(|_| "writer poisoned".to_string())?;
                job.hub.call_over_sse(&mut **w, m, p)
            };
            let env = RpcEnv {
                project: &job.project,
                canon_target: &job.exert_dir,
                store: &store,
                otel: &otel,
                upstreams: &job.upstreams,
            };
            handle_jsonrpc_ext(&job.parsed, &env, &mut on_notify, &mut call_client)
        }
        Err(e) => Some(json!({ "error": e })),
    }
}

fn serve_mcp_sse_post(req: Request, job: SseJob) {
    let mut writer = req.into_writer();
    if write_sse_headers(&mut *writer, &job.session_id).is_err() {
        return;
    }
    if fixtures_enabled(&job.project)
        && job.parsed.get("method").and_then(Value::as_str) == Some("tools/call")
        && job.parsed.pointer("/params/name").and_then(Value::as_str) == Some("test_reconnection")
    {
        let resumed = json!({
            "jsonrpc": "2.0",
            "id": job.parsed.get("id").cloned().unwrap_or(Value::Null),
            "result": { "content": [{ "type": "text", "text": "Reconnection test completed successfully" }] }
        });
        let ev_id = job.hub.stage_resume(resumed);
        let _ = write_sse_chunk(
            &mut *writer,
            &format!("id: {ev_id}\nretry: 500\ndata: \n\n"),
        );
        let _ = finish_sse_stream(&mut *writer);
        return;
    }
    if let Some(resp_val) = eval_sse_jsonrpc(&job, &mut *writer) {
        let out_line = resp_val.to_string();
        println!("{out_line}");
        let _ = io::stdout().flush();
        let _ = write_sse_chunk(
            &mut *writer,
            &format!("event: message\nid: final\ndata: {out_line}\n\n"),
        );
    }
    let _ = finish_sse_stream(&mut *writer);
}

fn handle_mcp_post(ctx: &HttpContext<'_>, mut req: Request, session_id: String, wants_sse: bool) {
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
        ctx.hub.resolve_rpc(&parsed);
        respond_with_ct(
            req,
            Response::empty(StatusCode(202)),
            "text/plain; charset=utf-8",
            None,
        );
        return;
    }
    if parsed.get("id").is_some()
        && wants_sse
        && parsed.get("method").and_then(Value::as_str) != Some("initialize")
        && !ctx.shutting_down.load(Ordering::SeqCst)
    {
        let job = SseJob {
            parsed,
            session_id,
            project: ctx.project.to_path_buf(),
            exert_dir: ctx.exert_dir.to_path_buf(),
            upstreams: Arc::clone(ctx.upstreams),
            hub: Arc::clone(ctx.hub),
        };
        thread::spawn(move || serve_mcp_sse_post(req, job));
        return;
    }
    let maybe_resp = match ExertStore::load_or_empty(ctx.exert_dir) {
        Ok(store) => {
            let mut log_notify = |n: &Value| ctx.otel.emit_log("INFO", &n.to_string());
            let mut no_client = |_: &str, _: Value| Err("Client RPC requires SSE".to_string());
            let env = RpcEnv {
                project: ctx.project,
                canon_target: ctx.exert_dir,
                store: &store,
                otel: ctx.otel,
                upstreams: ctx.upstreams,
            };
            handle_jsonrpc_ext(&parsed, &env, &mut log_notify, &mut no_client)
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
            None,
        );
    }
}

pub fn dispatch_mcp_http(ctx: &HttpContext<'_>, req: Request, method: Method) {
    if let Err(msg) = check_mcp_dns_rebinding(&req) {
        respond_with_ct(
            req,
            Response::from_string(json!({ "error": msg }).to_string())
                .with_status_code(StatusCode(403)),
            "application/json",
            None,
        );
        return;
    }
    if ctx.stdio_mode {
        respond_with_ct(
            req,
            Response::from_string("POST /mcp disabled in --stdio mode")
                .with_status_code(StatusCode(405)),
            "text/plain; charset=utf-8",
            None,
        );
        return;
    }
    if method == Method::Delete {
        respond_with_ct(
            req,
            Response::empty(StatusCode(200)),
            "text/plain; charset=utf-8",
            None,
        );
        return;
    }
    if method == Method::Get {
        let sess = header_val(&req, "mcp-session-id").unwrap_or_else(|| ctx.hub.next_session_id());
        if let Some(last_id) = header_val(&req, "Last-Event-ID")
            && let Some(resumed) = ctx.hub.take_resume(&last_id)
        {
            let mut w = req.into_writer();
            if write_sse_headers(&mut *w, &sess).is_ok() {
                let _ = write_sse_chunk(
                    &mut *w,
                    &format!("event: message\nid: resumed\ndata: {resumed}\n\n"),
                );
                let _ = finish_sse_stream(&mut *w);
            }
            return;
        }
        respond_with_ct(
            req,
            Response::from_string("Method Not Allowed").with_status_code(StatusCode(405)),
            "text/plain; charset=utf-8",
            None,
        );
        return;
    }
    if method != Method::Post {
        respond_with_ct(
            req,
            Response::from_string("Method Not Allowed").with_status_code(StatusCode(405)),
            "text/plain; charset=utf-8",
            None,
        );
        return;
    }
    let session_id =
        header_val(&req, "mcp-session-id").unwrap_or_else(|| ctx.hub.next_session_id());
    let wants_sse = header_val(&req, "Accept").is_some_and(|a| a.contains("text/event-stream"));
    handle_mcp_post(ctx, req, session_id, wants_sse);
}
