mod api;
mod guards;
mod sse;
mod sse_post;

use api::handle_api_route;
pub(super) use guards::bind_http_server;
use guards::respond_with_ct;
use sse::{SessionHub, dispatch_mcp_http};

use super::emit_mcp_event;
use super::upstream::UpstreamPool;
use crate::model::CanonLocation;
use crate::otel::OtelClient;
use serde_json::json;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use tiny_http::{Request, Response, Server, StatusCode};

const EMBEDDED_UI_HTML: &[u8] = include_bytes!("../../.cache/ui/ui.min.html");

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
