use super::canon::{build_edict_payload, edict_dirty, handle_save};
use super::emit_mcp_event;
use super::rpc::handle_jsonrpc;
use super::upstream::UpstreamPool;
use crate::gate::VcsKind;
use crate::model::EdictStore;
use crate::otel::OtelClient;
use serde_json::{Value, json};
use std::fs;
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use tiny_http::{Header, Method, Request, Response, Server, StatusCode};

const MCP_PORT_START: u16 = 4200;
const MCP_PORT_END: u16 = 4299;

fn respond_with_ct<R: Read>(req: Request, mut resp: Response<R>, ct: &str) {
    let headers = [
        ("Content-Type", ct),
        ("Cross-Origin-Opener-Policy", "same-origin"),
        ("Cross-Origin-Embedder-Policy", "require-corp"),
        ("Cross-Origin-Resource-Policy", "same-origin"),
        ("X-Content-Type-Options", "nosniff"),
        ("Cache-Control", "no-store"),
        (
            "Content-Security-Policy",
            "default-src 'self'; img-src 'self' data:; style-src 'self'; script-src 'self'; connect-src 'self'; object-src 'none'; base-uri 'none'; frame-ancestors 'none'",
        ),
    ];
    for (k, v) in headers {
        if let Ok(h) = Header::from_bytes(k, v) {
            resp = resp.with_header(h);
        }
    }
    let _ = req.respond(resp);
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

    let ui_root = edict_dir.join("mcp");
    let otel = OtelClient::from_env();

    for mut req in server.incoming_requests() {
        let url = req.url().split('?').next().unwrap_or("/").to_string();
        let method = req.method().clone();

        if method == Method::Get && url == "/api/meta" {
            let project_name = fs::canonicalize(&project)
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
                "vcs": VcsKind::detect(&project).as_str(),
                "dirty": edict_dirty(&project, &edict_dir)
            })
            .to_string();
            respond_with_ct(req, Response::from_string(body), "application/json");
            if shutting_down.load(Ordering::SeqCst) {
                break;
            }
            continue;
        }

        if method == Method::Get && url == "/api/edict" {
            respond_with_ct(
                req,
                Response::from_string(build_edict_payload(&edict_dir).to_string()),
                "application/json",
            );
            if shutting_down.load(Ordering::SeqCst) {
                break;
            }
            continue;
        }

        if method == Method::Post && url == "/api/save" {
            if let Err(msg) = check_csrf(&req) {
                let resp = Response::from_string(json!({ "error": msg }).to_string())
                    .with_status_code(StatusCode(403));
                respond_with_ct(req, resp, "application/json");
                continue;
            }
            let mut body = String::new();
            let _ = req.as_reader().read_to_string(&mut body);
            let (status, payload) = handle_save(&edict_dir, &body);
            if status == 200
                && let Ok(store) = EdictStore::load(&edict_dir)
            {
                upstreams.reconcile(&store);
            }
            let resp =
                Response::from_string(payload.to_string()).with_status_code(StatusCode(status));
            respond_with_ct(req, resp, "application/json");
            if shutting_down.load(Ordering::SeqCst) {
                break;
            }
            continue;
        }

        if method == Method::Post && url == "/api/rum" {
            let mut body = String::new();
            let _ = req.as_reader().take(4096).read_to_string(&mut body);
            if let Ok(v) = serde_json::from_str::<Value>(&body) {
                let kind = v.get("kind").and_then(Value::as_str).unwrap_or("span");
                let name = v.get("name").and_then(Value::as_str).unwrap_or("ui.event");
                let dur_ms = v.get("dur_ms").and_then(Value::as_u64).unwrap_or(0);
                let ok = v.get("ok").and_then(Value::as_bool).unwrap_or(true);
                let detail = v.get("detail").and_then(Value::as_str).unwrap_or("");
                otel.emit_web_event(kind, name, dur_ms, ok, detail);
            }
            respond_with_ct(
                req,
                Response::empty(StatusCode(204)),
                "text/plain; charset=utf-8",
            );
            if shutting_down.load(Ordering::SeqCst) {
                break;
            }
            continue;
        }

        if method == Method::Post && url == "/mcp" {
            if stdio_mode {
                respond_with_ct(
                    req,
                    Response::from_string("POST /mcp disabled in --stdio mode")
                        .with_status_code(StatusCode(405)),
                    "text/plain; charset=utf-8",
                );
                continue;
            }
            let mut body = String::new();
            let _ = req.as_reader().read_to_string(&mut body);
            let resp_val = match (
                serde_json::from_str::<Value>(&body),
                EdictStore::load(&edict_dir),
            ) {
                (Ok(v), Ok(store)) => {
                    let mut log_notify = |n: &Value| otel.emit_log("INFO", &n.to_string());
                    handle_jsonrpc(&v, &project, &store, &otel, &upstreams, &mut log_notify)
                        .unwrap_or_else(|| json!({}))
                }
                (Err(e), _) => json!({ "error": format!("Invalid JSON: {e}") }),
                (_, Err(e)) => json!({ "error": e }),
            };
            let out_line = resp_val.to_string();
            println!("{out_line}");
            let _ = io::stdout().flush();
            respond_with_ct(req, Response::from_string(out_line), "application/json");
            if shutting_down.load(Ordering::SeqCst) {
                break;
            }
            continue;
        }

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
            continue;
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
        } else {
            respond_with_ct(
                req,
                Response::from_string(
                    "No .edict/mcp/index.html found. Run install.sh to bootstrap starter UI.",
                )
                .with_status_code(StatusCode(404)),
                "text/plain; charset=utf-8",
            );
        }

        if shutting_down.load(Ordering::SeqCst) {
            break;
        }
    }
}
