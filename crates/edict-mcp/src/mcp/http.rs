use super::canon::{build_edict_payload, edict_dirty, handle_save};
use super::emit_mcp_event;
use super::fixtures;
use super::rpc::handle_jsonrpc_ext;
use super::upstream::UpstreamPool;
use crate::gate::VcsKind;
use crate::model::{CanonLocation, EdictStore};
use crate::otel::OtelClient;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU64, Ordering},
    mpsc,
};
use std::thread;
use std::time::Duration;
use tiny_http::{Header, Method, Request, Response, Server, StatusCode};

const MCP_PORT_START: u16 = 4200;
const MCP_PORT_END: u16 = 4299;

const UI_CSP: &str = include_str!("../../../../.cache/ui/csp.txt");
const EMBEDDED_UI_HTML: &[u8] = include_bytes!("../../../../.cache/ui/index.min.html");

fn respond_with_ct<R: Read>(req: Request, mut resp: Response<R>, ct: &str) {
    let headers = [
        ("Content-Type", ct),
        ("Cross-Origin-Opener-Policy", "same-origin"),
        ("Cross-Origin-Embedder-Policy", "require-corp"),
        ("Cross-Origin-Resource-Policy", "same-origin"),
        ("X-Content-Type-Options", "nosniff"),
        ("Cache-Control", "no-store"),
        ("Content-Security-Policy", UI_CSP),
    ];
    for (k, v) in headers {
        if let Ok(h) = Header::from_bytes(k, v) {
            resp = resp.with_header(h);
        }
    }
    let _ = req.respond(resp);
}

fn respond_mcp_json(req: Request, body: String, session_id: &str) {
    let mut resp = Response::from_string(body);
    if let Ok(h) = Header::from_bytes("mcp-session-id", session_id) {
        resp = resp.with_header(h);
    }
    respond_with_ct(req, resp, "application/json");
}

fn is_loopback_authority(val: &str) -> bool {
    let trimmed = val.trim();
    let host = if let Some(rest) = trimmed.strip_prefix('[') {
        rest.split(']').next().unwrap_or("")
    } else {
        trimmed.split(':').next().unwrap_or("")
    };
    matches!(host, "127.0.0.1" | "localhost" | "::1")
}

fn check_mcp_dns_rebinding(req: &Request) -> Result<(), &'static str> {
    let mut saw_host = false;
    for h in req.headers() {
        if h.field.equiv("Host") {
            saw_host = true;
            if !is_loopback_authority(h.value.as_str()) {
                return Err("DNS_REBINDING_BLOCKED: non-loopback Host header rejected");
            }
        }
        if h.field.equiv("Origin") {
            let origin = h.value.as_str().trim();
            let authority = origin
                .strip_prefix("http://")
                .or_else(|| origin.strip_prefix("https://"))
                .unwrap_or("");
            if authority.is_empty() || !is_loopback_authority(authority) {
                return Err("DNS_REBINDING_BLOCKED: non-loopback Origin header rejected");
            }
        }
    }
    if !saw_host {
        return Err("DNS_REBINDING_BLOCKED: missing Host header");
    }
    Ok(())
}

fn check_csrf(req: &Request) -> Result<(), &'static str> {
    let mut has_token = false;
    for h in req.headers() {
        if h.field.equiv("Sec-Fetch-Site") && h.value.as_str() == "cross-site" {
            return Err("CSRF_REJECTED: cross-site request blocked");
        }
        if h.field.equiv("X-Edict-CSRF") && h.value.as_str() == "1" {
            has_token = true;
        }
    }
    if has_token {
        Ok(())
    } else {
        Err("CSRF_REJECTED: missing X-Edict-CSRF: 1 header")
    }
}

fn header_val(req: &Request, name: &'static str) -> Option<String> {
    req.headers()
        .iter()
        .find(|h| h.field.equiv(name))
        .map(|h| h.value.as_str().trim().to_string())
}

pub(super) fn bind_http_server() -> Result<Arc<Server>, String> {
    if let Ok(raw) = std::env::var("EDICT_MCP_PORT")
        && let Ok(port) = raw.trim().parse::<u16>()
    {
        return Server::http(("127.0.0.1", port))
            .map(Arc::new)
            .map_err(|e| format!("EDICT_IO_ERROR: failed to bind 127.0.0.1:{port}: {e}"));
    }

    let mut last_err = String::new();
    for port in MCP_PORT_START..=MCP_PORT_END {
        match Server::http(("127.0.0.1", port)) {
            Ok(srv) => return Ok(Arc::new(srv)),
            Err(e) => last_err = e.to_string(),
        }
    }

    Err(format!(
        "EDICT_IO_ERROR: all MCP ports 127.0.0.1:{MCP_PORT_START}..={MCP_PORT_END} exhausted (last error: {last_err})"
    ))
}

#[derive(Default)]
struct SessionHub {
    seq: AtomicU64,
    pending_rpc: Mutex<BTreeMap<u64, mpsc::Sender<Value>>>,
    pending_resume: Mutex<BTreeMap<String, Value>>,
}

impl SessionHub {
    fn next_session_id(&self) -> String {
        format!(
            "edict-session-{}",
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

fn serve_mcp_sse_post(
    req: Request,
    parsed: Value,
    session_id: String,
    project: &Path,
    edict_dir: &Path,
    upstreams: &UpstreamPool,
    hub: &SessionHub,
) {
    let mut writer = req.into_writer();
    if write_sse_headers(&mut writer, &session_id).is_err() {
        return;
    }
    if fixtures::enabled(project)
        && parsed.get("method").and_then(Value::as_str) == Some("tools/call")
        && parsed.pointer("/params/name").and_then(Value::as_str) == Some("test_reconnection")
    {
        let resumed = json!({
            "jsonrpc": "2.0",
            "id": parsed.get("id").cloned().unwrap_or(Value::Null),
            "result": { "content": [{ "type": "text", "text": "Reconnection test completed successfully" }] }
        });
        let ev_id = hub.stage_resume(resumed);
        let _ = write_sse_chunk(&mut writer, &format!("id: {ev_id}\nretry: 500\ndata: \n\n"));
        let _ = finish_sse_stream(&mut writer);
        return;
    }
    let otel = OtelClient::from_env();
    let maybe_resp = match EdictStore::load_or_empty(edict_dir) {
        Ok(store) => {
            let mut seq = 0_u64;
            let writer_cell = Mutex::new(&mut writer);
            let mut on_notify = |n: &Value| {
                let s = n.to_string();
                otel.emit_log("INFO", &s);
                seq += 1;
                if let Ok(mut w) = writer_cell.lock() {
                    let _ =
                        write_sse_chunk(*w, &format!("event: message\nid: n-{seq}\ndata: {s}\n\n"));
                }
            };
            let mut call_client = |m: &str, p: Value| {
                let mut w = writer_cell
                    .lock()
                    .map_err(|_| "writer poisoned".to_string())?;
                hub.call_over_sse(*w, m, p)
            };
            handle_jsonrpc_ext(
                &parsed,
                project,
                edict_dir,
                &store,
                &otel,
                upstreams,
                &mut on_notify,
                &mut call_client,
            )
        }
        Err(e) => Some(json!({ "error": e })),
    };
    if let Some(resp_val) = maybe_resp {
        let out_line = resp_val.to_string();
        println!("{out_line}");
        let _ = io::stdout().flush();
        let _ = write_sse_chunk(
            &mut writer,
            &format!("event: message\nid: final\ndata: {out_line}\n\n"),
        );
    }
    let _ = finish_sse_stream(&mut writer);
}

#[allow(clippy::too_many_arguments)]
fn dispatch_mcp_http(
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

#[allow(clippy::too_many_arguments)]
fn handle_api_route(
    mut req: Request,
    method: &Method,
    url: &str,
    project: &Path,
    edict_dir: &Path,
    stdio_mode: bool,
    otel: &OtelClient,
    upstreams: &UpstreamPool,
) -> Result<(), Box<Request>> {
    if *method == Method::Get && url == "/api/meta" {
        let project_name = fs::canonicalize(project)
            .ok()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
            .or_else(|| {
                project
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
            })
            .unwrap_or_else(|| project.display().to_string());
        let body = json!({
            "project": project_name,
            "mode": if stdio_mode { "stdio" } else { "http" },
            "mcp_http": !stdio_mode,
            "vcs": VcsKind::detect(project).as_str(),
            "dirty": edict_dirty(project, edict_dir)
        })
        .to_string();
        respond_with_ct(req, Response::from_string(body), "application/json");
        return Ok(());
    }
    if *method == Method::Get && url == "/api/edict" {
        respond_with_ct(
            req,
            Response::from_string(build_edict_payload(project, edict_dir, upstreams).to_string()),
            "application/json",
        );
        return Ok(());
    }
    if *method == Method::Post && url == "/api/save" {
        if let Err(msg) = check_csrf(&req) {
            respond_with_ct(
                req,
                Response::from_string(json!({ "error": msg }).to_string())
                    .with_status_code(StatusCode(403)),
                "application/json",
            );
            return Ok(());
        }
        let mut body = String::new();
        let _ = req.as_reader().read_to_string(&mut body);
        let (status, payload) = handle_save(project, edict_dir, &body, upstreams);
        if status == 200
            && let Ok(store) = EdictStore::load_or_empty(edict_dir)
        {
            upstreams.reconcile(&store);
        }
        respond_with_ct(
            req,
            Response::from_string(payload.to_string()).with_status_code(StatusCode(status)),
            "application/json",
        );
        return Ok(());
    }
    if *method == Method::Post && url == "/api/rum" {
        let mut body = String::new();
        let _ = req.as_reader().take(4096).read_to_string(&mut body);
        if let Ok(v) = serde_json::from_str::<Value>(&body) {
            otel.emit_web_event(
                v.get("kind").and_then(Value::as_str).unwrap_or("span"),
                v.get("name").and_then(Value::as_str).unwrap_or("ui.event"),
                v.get("dur_ms").and_then(Value::as_u64).unwrap_or(0),
                v.get("ok").and_then(Value::as_bool).unwrap_or(true),
                v.get("detail").and_then(Value::as_str).unwrap_or(""),
            );
        }
        respond_with_ct(
            req,
            Response::empty(StatusCode(204)),
            "text/plain; charset=utf-8",
        );
        return Ok(());
    }
    Err(Box::new(req))
}

fn serve_ui_asset(req: Request, url: &str, ui_root: &Path) {
    let rel = if url == "/" {
        "index.html"
    } else {
        url.trim_start_matches('/')
    };
    if rel
        .split('/')
        .any(|seg| seg.is_empty() || seg == ".." || seg.starts_with('.'))
    {
        respond_with_ct(
            req,
            Response::from_string("Forbidden").with_status_code(StatusCode(403)),
            "text/plain; charset=utf-8",
        );
        return;
    }
    if let Ok(bytes) = fs::read(ui_root.join(rel)) {
        let ct = if rel.ends_with(".html") {
            "text/html; charset=utf-8"
        } else if rel.ends_with(".css") {
            "text/css; charset=utf-8"
        } else if rel.ends_with(".js") {
            "application/javascript; charset=utf-8"
        } else if rel.ends_with(".svg") {
            "image/svg+xml"
        } else {
            "application/octet-stream"
        };
        respond_with_ct(req, Response::from_data(bytes), ct);
    } else if rel == "index.html" {
        respond_with_ct(
            req,
            Response::from_data(EMBEDDED_UI_HTML),
            "text/html; charset=utf-8",
        );
    } else {
        respond_with_ct(
            req,
            Response::from_string("Not Found").with_status_code(StatusCode(404)),
            "text/plain; charset=utf-8",
        );
    }
}

pub(crate) fn serve_http_loop(
    server: Arc<Server>,
    shutting_down: Arc<AtomicBool>,
    project: PathBuf,
    edict_dir: PathBuf,
    stdio_mode: bool,
    upstreams: Arc<UpstreamPool>,
) {
    let addr = server.server_addr().to_string();
    emit_mcp_event(
        stdio_mode,
        json!({
            "event": "edict.mcp.listening",
            "addr": addr,
            "url": format!("http://{addr}/"),
            "mode": if stdio_mode { "stdio" } else { "http" },
            "mcp_http": !stdio_mode
        }),
    );

    let ui_root = CanonLocation::from_path(&edict_dir).ui_root(&project);
    let otel = OtelClient::from_env();
    let hub = Arc::new(SessionHub::default());

    for mut req in server.incoming_requests() {
        let url = req.url().split('?').next().unwrap_or("/").to_string();
        let method = req.method().clone();

        match handle_api_route(
            req, &method, &url, &project, &edict_dir, stdio_mode, &otel, &upstreams,
        ) {
            Ok(()) => {
                if shutting_down.load(Ordering::SeqCst) {
                    break;
                }
                continue;
            }
            Err(returned_req) => req = *returned_req,
        }

        if url == "/mcp" {
            dispatch_mcp_http(
                req,
                method,
                stdio_mode,
                &shutting_down,
                &project,
                &edict_dir,
                &otel,
                &upstreams,
                &hub,
            );
        } else {
            serve_ui_asset(req, &url, &ui_root);
        }

        if shutting_down.load(Ordering::SeqCst) {
            break;
        }
    }
}
