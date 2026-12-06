use crate::gate::VcsKind;
use crate::model::{EdictStore, ToolRow};
use crate::otel::{timestamp_ns, OtelClient};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use tiny_http::{Header, Method, Request, Response, Server, StatusCode};

fn tools_list_json(store: &EdictStore) -> Value {
    let list: Vec<Value> = store
        .tools
        .iter()
        .filter(|t| t.toggle != 0)
        .map(|t| {
            let mut props = serde_json::Map::new();
            for (k, ty) in &t.params {
                props.insert(k.clone(), json!({ "type": ty }));
            }
            json!({
                "name": t.name,
                "description": t.description,
                "inputSchema": { "type": "object", "properties": props }
            })
        })
        .collect();
    json!({ "tools": list })
}

fn invoke_tool(project: &Path, tool: &ToolRow, args: &Value, otel: &OtelClient) -> Value {
    let t0 = timestamp_ns();
    let arg_map: BTreeMap<String, String> = args
        .as_object()
        .map(|o| {
            o.iter()
                .map(|(k, v)| {
                    let s = v.as_str().map(String::from).unwrap_or_else(|| v.to_string());
                    (k.clone(), s)
                })
                .collect()
        })
        .unwrap_or_default();

    let resolved_args: Vec<String> = tool.cmd[1..]
        .iter()
        .map(|part| {
            let mut s = part.clone();
            for (k, v) in &arg_map {
                s = s.replace(&format!("{{{{{k}}}}}"), v);
            }
            s
        })
        .collect();

    let res = Command::new(&tool.cmd[0])
        .args(&resolved_args)
        .env("EDICT_ARGS", args.to_string())
        .current_dir(project)
        .output();

    match res {
        Ok(o) => {
            let ok = o.status.success();
            let text = format!(
                "{}{}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            );
            otel.emit_span(
                &format!("edict.tool.{}", tool.name),
                t0,
                timestamp_ns(),
                ok,
                json!([
                    { "key": "tool.name", "value": { "stringValue": tool.name } },
                    { "key": "tool.source", "value": { "stringValue": tool.source_file } }
                ]),
            );
            json!({ "isError": !ok, "content": [{ "type": "text", "text": text.trim() }] })
        }
        Err(e) => {
            otel.emit_span(&format!("edict.tool.{}", tool.name), t0, timestamp_ns(), false, json!([]));
            json!({ "isError": true, "content": [{ "type": "text", "text": format!("TOOL_EXEC_ERROR: {e}") }] })
        }
    }
}

pub(crate) fn handle_jsonrpc(req: &Value, project: &Path, store: &EdictStore, otel: &OtelClient) -> Option<Value> {
    let id = req.get("id")?.clone();
    let method = req.get("method").and_then(Value::as_str).unwrap_or("");
    let params = req.get("params").cloned().unwrap_or(Value::Null);

    let result = match method {
        "initialize" => json!({
            "protocolVersion": "2025-06-18",
            "capabilities": { "tools": {} },
            "serverInfo": { "name": "edict", "version": env!("CARGO_PKG_VERSION") }
        }),
        "ping" => json!({}),
        "tools/list" => tools_list_json(store),
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            if let Some(tool) = store.tools.iter().find(|t| t.toggle != 0 && t.name == name) {
                invoke_tool(project, tool, &args, otel)
            } else {
                return Some(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": { "code": -32601, "message": format!("Unknown or disabled tool: {name}") }
                }));
            }
        }
        _ => {
            return Some(json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32601, "message": format!("Method not found: {method}") }
            }));
        }
    };

    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

fn respond_with_ct<R: io::Read>(req: Request, mut resp: Response<R>, ct: &str) {
    if let Ok(h) = Header::from_bytes("Content-Type", ct) {
        resp = resp.with_header(h);
    }
    let _ = req.respond(resp);
}

fn serve_http_loop(project: PathBuf, edict_dir: PathBuf, stdio_mode: bool) {
    let server = Server::http("127.0.0.1:4317")
        .or_else(|_| Server::http("127.0.0.1:0"))
        .expect("failed to bind localhost HTTP server");
    let addr = server.server_addr();
    eprintln!(
        "[edict:mcp] UI listening on http://{addr}/ (POST /mcp: {})",
        if stdio_mode { "disabled" } else { "enabled" }
    );

    let ui_root = edict_dir.join("mcp");
    let otel = OtelClient::from_env();

    for mut req in server.incoming_requests() {
        let url = req.url().split('?').next().unwrap_or("/").to_string();
        let method = req.method().clone();

        if method == Method::Get && url == "/api/meta" {
            let body = json!({
                "mode": if stdio_mode { "stdio" } else { "http" },
                "mcp_http": !stdio_mode,
                "vcs": VcsKind::detect(&project).as_str()
            })
            .to_string();
            respond_with_ct(req, Response::from_string(body), "application/json");
            continue;
        }

        if method == Method::Get && url == "/api/edict" {
            let body = match EdictStore::load(&edict_dir) {
                Ok(s) => json!({
                    "schema": s.meta.schema,
                    "shards": s.meta.shards,
                    "decisions": s.decisions.iter().map(|d| json!({
                        "toggle": d.toggle,
                        "seq": d.seq,
                        "summary": d.summary,
                        "reason": d.reason,
                        "tradeoffs": d.tradeoffs,
                        "ts": d.ts,
                        "source": d.source_file
                    })).collect::<Vec<_>>(),
                    "tools": s.tools.iter().map(|t| json!({
                        "toggle": t.toggle,
                        "name": t.name,
                        "source": t.source_file
                    })).collect::<Vec<_>>(),
                    "raw_lines": s.raw_lines.len()
                })
                .to_string(),
                Err(e) => json!({ "error": e }).to_string(),
            };
            respond_with_ct(req, Response::from_string(body), "application/json");
            continue;
        }

        if method == Method::Post && url == "/mcp" {
            if stdio_mode {
                let _ = req.respond(
                    Response::from_string("POST /mcp disabled in --stdio mode")
                        .with_status_code(StatusCode(405)),
                );
                continue;
            }
            let mut body = String::new();
            let _ = req.as_reader().read_to_string(&mut body);
            let resp_val = match (serde_json::from_str::<Value>(&body), EdictStore::load(&edict_dir)) {
                (Ok(v), Ok(store)) => handle_jsonrpc(&v, &project, &store, &otel).unwrap_or_else(|| json!({})),
                (Err(e), _) => json!({ "error": format!("Invalid JSON: {e}") }),
                (_, Err(e)) => json!({ "error": e }),
            };
            let out_line = resp_val.to_string();
            println!("{out_line}");
            respond_with_ct(req, Response::from_string(out_line), "application/json");
            continue;
        }

        // Serve static files strictly inside .edict/mcp/
        let rel = if url == "/" { "index.html" } else { url.trim_start_matches('/') };
        if rel.contains("..") || rel.starts_with('.') {
            let _ = req.respond(Response::from_string("Forbidden").with_status_code(StatusCode(403)));
            continue;
        }
        let target = ui_root.join(rel);
        if let Ok(bytes) = fs::read(&target) {
            let ct = if rel.ends_with(".html") {
                "text/html; charset=utf-8"
            } else if rel.ends_with(".css") {
                "text/css; charset=utf-8"
            } else if rel.ends_with(".js") {
                "application/javascript; charset=utf-8"
            } else {
                "application/octet-stream"
            };
            respond_with_ct(req, Response::from_data(bytes), ct);
        } else {
            let _ = req.respond(
                Response::from_string("No .edict/mcp/index.html found. Run install.sh to bootstrap starter UI.")
                    .with_status_code(StatusCode(404)),
            );
        }
    }
}

pub fn run_mcp(project: &Path, edict_dir: &Path, stdio_mode: bool) -> Result<(), String> {
    if !stdio_mode {
        serve_http_loop(project.to_path_buf(), edict_dir.to_path_buf(), false);
        return Ok(());
    }

    let p_bg = project.to_path_buf();
    let e_bg = edict_dir.to_path_buf();
    thread::spawn(move || serve_http_loop(p_bg, e_bg, true));

    let otel = OtelClient::from_env();
    let stdin = io::stdin();
    let mut stdout = io::stdout();
    for line in stdin.lock().lines().map_while(Result::ok) {
        if line.trim().is_empty() {
            continue;
        }
        if let (Ok(req), Ok(store)) = (serde_json::from_str::<Value>(&line), EdictStore::load(edict_dir))
            && let Some(resp) = handle_jsonrpc(&req, project, &store, &otel)
        {
            let _ = writeln!(stdout, "{resp}");
            let _ = stdout.flush();
        }
    }
    Ok(())
}
