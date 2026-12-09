use crate::canon::{CanonLocation, ExertStore};
use crate::canon_save::handle_save;
use crate::canon_view::{build_exert_payload, exert_dirty};
use crate::gates::VcsKind;
use crate::otel::OtelClient;
use crate::rpc::{RpcEnv, handle_jsonrpc_ext};
use crate::sse::{SessionHub, dispatch_mcp_http};
use crate::upstream::UpstreamPool;
use serde_json::{Value, json};
use std::fs;
use std::io::{self, BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::thread;
use tiny_http::{Header, Method, Request, Response, Server, StatusCode};

const MCP_PORT_START: u16 = 4200;
const MCP_PORT_END: u16 = 4299;

pub struct HttpContext<'a> {
    pub stdio_mode: bool,
    pub shutting_down: &'a AtomicBool,
    pub project: &'a Path,
    pub exert_dir: &'a Path,
    pub otel: &'a OtelClient,
    pub upstreams: &'a Arc<UpstreamPool>,
    pub hub: &'a Arc<SessionHub>,
}

fn emit_mcp_event(stdio_mode: bool, payload: Value) {
    let line = payload.to_string();
    if stdio_mode {
        let mut err = io::stderr();
        let _ = writeln!(err, "{line}");
        let _ = err.flush();
    } else {
        let mut out = io::stdout();
        let _ = writeln!(out, "{line}");
        let _ = out.flush();
    }
}

#[cfg(any(unix, windows))]
fn install_signal_handler(server: &Arc<Server>, shutting_down: &Arc<AtomicBool>, stdio_mode: bool) {
    let srv = Arc::clone(server);
    let flag = Arc::clone(shutting_down);
    let _ = ctrlc::set_handler(move || {
        if !flag.swap(true, Ordering::SeqCst) {
            emit_mcp_event(
                stdio_mode,
                json!({
                    "event": "exert.mcp.draining",
                    "mode": if stdio_mode { "stdio" } else { "http" }
                }),
            );
            srv.unblock();
        }
    });
}

#[cfg(not(any(unix, windows)))]
fn install_signal_handler(
    _server: &Arc<Server>,
    _shutting_down: &Arc<AtomicBool>,
    _stdio_mode: bool,
) {
}

fn resolve_dashboard_path() -> Option<PathBuf> {
    if let Ok(raw) = std::env::var("EXERT_MCP_DASHBOARD_FILE") {
        let p = PathBuf::from(raw.trim());
        if p.is_file() {
            return Some(p);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        let sibling = exe.with_file_name("exert-mcp.html");
        if sibling.is_file() {
            return Some(sibling);
        }
    }
    let repo_cache = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.cache/ui");
    [
        repo_cache.join("exert-mcp.html"),
        repo_cache.join("ui.min.html"),
        repo_cache.join("exert-mcp-dashboard.html"),
    ]
    .into_iter()
    .find(|candidate| candidate.is_file())
}

fn extract_meta_csp(html: &str) -> Option<&str> {
    let start = html.find("http-equiv=\"Content-Security-Policy\"")?;
    let end = html[start..].find('>')? + start;
    let val = html[start..end]
        .split_once("content=\"")?
        .1
        .split('"')
        .next()?
        .trim();
    (!val.is_empty()).then_some(val)
}

pub fn respond_with_ct<R: Read>(req: Request, mut resp: Response<R>, ct: &str, csp: Option<&str>) {
    let headers = [
        ("Content-Type", ct),
        ("Cross-Origin-Opener-Policy", "same-origin"),
        ("Cross-Origin-Embedder-Policy", "require-corp"),
        ("Cross-Origin-Resource-Policy", "same-origin"),
        ("X-Content-Type-Options", "nosniff"),
        ("Cache-Control", "no-store"),
    ];
    for (k, v) in headers {
        if let Ok(h) = Header::from_bytes(k, v) {
            resp = resp.with_header(h);
        }
    }
    if let Some(policy) = csp
        && let Ok(h) = Header::from_bytes("Content-Security-Policy", policy)
    {
        resp = resp.with_header(h);
    }
    let _ = req.respond(resp);
}

pub fn respond_mcp_json(req: Request, body: String, session_id: &str) {
    let mut resp = Response::from_string(body);
    if let Ok(h) = Header::from_bytes("mcp-session-id", session_id) {
        resp = resp.with_header(h);
    }
    respond_with_ct(req, resp, "application/json", None);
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

pub fn check_mcp_dns_rebinding(req: &Request) -> Result<(), &'static str> {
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
        if h.field.equiv("X-Exert-CSRF") && h.value.as_str() == "1" {
            has_token = true;
        }
    }
    if has_token {
        Ok(())
    } else {
        Err("CSRF_REJECTED: missing X-Exert-CSRF: 1 header")
    }
}

pub fn header_val(req: &Request, name: &'static str) -> Option<String> {
    req.headers()
        .iter()
        .find(|h| h.field.equiv(name))
        .map(|h| h.value.as_str().trim().to_string())
}

fn bind_http_server() -> Result<Arc<Server>, String> {
    if let Ok(raw) = std::env::var("EXERT_MCP_PORT")
        && let Ok(port) = raw.trim().parse::<u16>()
    {
        return Server::http(("127.0.0.1", port))
            .map(Arc::new)
            .map_err(|e| format!("EXERT_IO_ERROR: failed to bind 127.0.0.1:{port}: {e}"));
    }
    let mut last_err = String::new();
    for port in MCP_PORT_START..=MCP_PORT_END {
        match Server::http(("127.0.0.1", port)) {
            Ok(srv) => return Ok(Arc::new(srv)),
            Err(e) => last_err = e.to_string(),
        }
    }
    Err(format!(
        "EXERT_IO_ERROR: all MCP ports 127.0.0.1:{MCP_PORT_START}..={MCP_PORT_END} exhausted (last error: {last_err})"
    ))
}

fn handle_api_save(ctx: &HttpContext<'_>, mut req: Request) {
    if let Err(msg) = check_csrf(&req) {
        respond_with_ct(
            req,
            Response::from_string(json!({ "error": msg }).to_string())
                .with_status_code(StatusCode(403)),
            "application/json",
            None,
        );
        return;
    }
    let mut body = String::new();
    let _ = req.as_reader().read_to_string(&mut body);
    let (status, payload) = handle_save(ctx.project, ctx.exert_dir, &body, ctx.upstreams);
    if status == 200
        && let Ok(store) = ExertStore::load_or_empty(ctx.exert_dir)
    {
        ctx.upstreams.reconcile(&store);
    }
    respond_with_ct(
        req,
        Response::from_string(payload.to_string()).with_status_code(StatusCode(status)),
        "application/json",
        None,
    );
}

fn handle_api_route(
    ctx: &HttpContext<'_>,
    mut req: Request,
    method: &Method,
    url: &str,
) -> Result<(), Box<Request>> {
    if *method == Method::Get && url == "/api/meta" {
        let project_name = fs::canonicalize(ctx.project)
            .ok()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
            .or_else(|| {
                ctx.project
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
            })
            .unwrap_or_else(|| ctx.project.display().to_string());
        let body = json!({
            "project": project_name,
            "mode": if ctx.stdio_mode { "stdio" } else { "http" },
            "mcp_http": !ctx.stdio_mode,
            "vcs": VcsKind::detect(ctx.project).as_str(),
            "dirty": exert_dirty(ctx.project, ctx.exert_dir),
            "version": env!("CARGO_PKG_VERSION"),
            "git_sha": std::process::Command::new("git").args(["rev-parse", "--short", "HEAD"]).current_dir(ctx.project).output().ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default()
        })
        .to_string();
        respond_with_ct(req, Response::from_string(body), "application/json", None);
        return Ok(());
    }
    if *method == Method::Get && url == "/api/exert" {
        let body = build_exert_payload(ctx.project, ctx.exert_dir, ctx.upstreams).to_string();
        respond_with_ct(req, Response::from_string(body), "application/json", None);
        return Ok(());
    }
    if *method == Method::Post && url == "/api/save" {
        handle_api_save(ctx, req);
        return Ok(());
    }
    if *method == Method::Post && url == "/api/rum" {
        let mut body = String::new();
        let _ = req.as_reader().take(4096).read_to_string(&mut body);
        if let Ok(v) = serde_json::from_str::<Value>(&body) {
            ctx.otel.emit_web_event(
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
            None,
        );
        return Ok(());
    }
    Err(Box::new(req))
}

fn content_type_for(rel: &str) -> &'static str {
    if rel.ends_with(".html") {
        "text/html; charset=utf-8"
    } else if rel.ends_with(".css") {
        "text/css; charset=utf-8"
    } else if rel.ends_with(".js") {
        "application/javascript; charset=utf-8"
    } else if rel.ends_with(".svg") {
        "image/svg+xml"
    } else {
        "application/octet-stream"
    }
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
            None,
        );
        return;
    }
    if let Ok(bytes) = fs::read(ui_root.join(rel)) {
        let ct = content_type_for(rel);
        let csp = rel
            .ends_with(".html")
            .then(|| std::str::from_utf8(&bytes).ok().and_then(extract_meta_csp))
            .flatten()
            .map(str::to_owned);
        respond_with_ct(req, Response::from_data(bytes), ct, csp.as_deref());
    } else if rel == "index.html" {
        if let Some(path) = resolve_dashboard_path()
            && let Ok(bytes) = fs::read(path)
        {
            let csp = std::str::from_utf8(&bytes)
                .ok()
                .and_then(extract_meta_csp)
                .map(str::to_owned);
            respond_with_ct(
                req,
                Response::from_data(bytes),
                "text/html; charset=utf-8",
                csp.as_deref(),
            );
        } else {
            respond_with_ct(
                req,
                Response::from_string(
                    "UI disabled: place exert-mcp.html next to binary or set EXERT_MCP_DASHBOARD_FILE",
                )
                .with_status_code(StatusCode(404)),
                "text/plain; charset=utf-8",
                None,
            );
        }
    } else {
        respond_with_ct(
            req,
            Response::from_string("Not Found").with_status_code(StatusCode(404)),
            "text/plain; charset=utf-8",
            None,
        );
    }
}

pub fn serve_http_loop(
    server: Arc<Server>,
    shutting_down: Arc<AtomicBool>,
    project: PathBuf,
    exert_dir: PathBuf,
    stdio_mode: bool,
    upstreams: Arc<UpstreamPool>,
) {
    let addr = server.server_addr().to_string();
    emit_mcp_event(
        stdio_mode,
        json!({
            "event": "exert.mcp.listening",
            "addr": addr,
            "url": format!("http://{addr}/"),
            "mode": if stdio_mode { "stdio" } else { "http" },
            "mcp_http": !stdio_mode
        }),
    );

    let ui_root = CanonLocation::from_path(&exert_dir).ui_root(&project);
    let otel = OtelClient::from_env();
    let hub = Arc::new(SessionHub::default());
    let ctx = HttpContext {
        stdio_mode,
        shutting_down: shutting_down.as_ref(),
        project: &project,
        exert_dir: &exert_dir,
        otel: &otel,
        upstreams: &upstreams,
        hub: &hub,
    };

    for mut req in server.incoming_requests() {
        let url = req.url().split('?').next().unwrap_or("/").to_string();
        let method = req.method().clone();
        match handle_api_route(&ctx, req, &method, &url) {
            Ok(()) => {
                if shutting_down.load(Ordering::SeqCst) {
                    break;
                }
                continue;
            }
            Err(returned_req) => req = *returned_req,
        }
        if url == "/mcp" {
            dispatch_mcp_http(&ctx, req, method);
        } else {
            serve_ui_asset(req, &url, &ui_root);
        }
        if shutting_down.load(Ordering::SeqCst) {
            break;
        }
    }
}

fn run_stdio_loop(
    project: &Path,
    exert_dir: &Path,
    shutting_down: &AtomicBool,
    upstreams: &UpstreamPool,
) {
    let otel = OtelClient::from_env();
    let stdin = io::stdin();
    let mut stdout = io::stdout();
    for line in stdin.lock().lines().map_while(Result::ok) {
        if shutting_down.load(Ordering::SeqCst) {
            break;
        }
        if line.trim().is_empty() {
            continue;
        }
        if let (Ok(req), Ok(store)) = (
            serde_json::from_str::<Value>(&line),
            ExertStore::load_or_empty(exert_dir),
        ) {
            let mut emit_notify = |n: &Value| {
                let _ = writeln!(stdout, "{n}");
                let _ = stdout.flush();
            };
            let mut no_client = |_: &str, _: Value| Err("Client RPC requires SSE".to_string());
            let env = RpcEnv {
                project,
                canon_target: exert_dir,
                store: &store,
                otel: &otel,
                upstreams,
            };
            if let Some(resp) = handle_jsonrpc_ext(&req, &env, &mut emit_notify, &mut no_client) {
                let _ = writeln!(stdout, "{resp}");
                let _ = stdout.flush();
            }
        }
        if shutting_down.load(Ordering::SeqCst) {
            break;
        }
    }
    let _ = stdout.flush();
}

pub fn run_mcp(project: &Path, exert_dir: &Path, stdio_mode: bool) -> Result<(), String> {
    let server = bind_http_server()?;
    let shutting_down = Arc::new(AtomicBool::new(false));
    let upstreams = Arc::new(UpstreamPool::default());
    install_signal_handler(&server, &shutting_down, stdio_mode);

    if !stdio_mode {
        serve_http_loop(
            server,
            shutting_down,
            project.to_path_buf(),
            exert_dir.to_path_buf(),
            false,
            Arc::clone(&upstreams),
        );
        upstreams.shutdown();
        emit_mcp_event(
            false,
            json!({ "event": "exert.mcp.stopped", "mode": "http" }),
        );
        return Ok(());
    }

    let srv_bg = Arc::clone(&server);
    let flag_bg = Arc::clone(&shutting_down);
    let p_bg = project.to_path_buf();
    let e_bg = exert_dir.to_path_buf();
    let up_bg = Arc::clone(&upstreams);
    let http_handle =
        thread::spawn(move || serve_http_loop(srv_bg, flag_bg, p_bg, e_bg, true, up_bg));

    run_stdio_loop(project, exert_dir, &shutting_down, &upstreams);

    shutting_down.store(true, Ordering::SeqCst);
    server.unblock();
    let _ = http_handle.join();
    upstreams.shutdown();
    emit_mcp_event(
        true,
        json!({ "event": "exert.mcp.stopped", "mode": "stdio" }),
    );
    Ok(())
}
