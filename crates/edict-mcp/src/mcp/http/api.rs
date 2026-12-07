use crate::gate::VcsKind;
use crate::mcp::canon::{build_edict_payload, edict_dirty, handle_save};
use crate::mcp::http::guards::{check_csrf, respond_with_ct};
use crate::mcp::upstream::UpstreamPool;
use crate::model::EdictStore;
use crate::otel::OtelClient;
use serde_json::{Value, json};
use std::fs;
use std::io::Read;
use std::path::Path;
use tiny_http::{Method, Request, Response, StatusCode};

#[allow(clippy::too_many_arguments)]
pub(super) fn handle_api_route(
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
