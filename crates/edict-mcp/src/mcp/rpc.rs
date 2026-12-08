use super::canon::{detect_preset_seeds, stage_disabled_rows};
use super::fixtures::{self, ClientCaller};
use super::upstream::UpstreamPool;
use crate::model::{BUILTIN_SCHEMA_V0, CanonLocation, EdictStore, ToolRow};
use crate::otel::{OtelClient, timestamp_ns};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Command, Stdio};

pub(crate) const SUPPORTED_MCP_VERSIONS: &[&str] = &[
    "2026-07-28",
    "2025-11-25",
    "2025-06-18",
    "2025-03-26",
    "2024-11-05",
];

const VALID_LOG_LEVELS: &[&str] = &[
    "debug",
    "info",
    "notice",
    "warning",
    "error",
    "critical",
    "alert",
    "emergency",
];

pub(super) fn negotiate_version(requested: Option<&str>) -> &'static str {
    if let Some(req) = requested
        && let Some(&matched) = SUPPORTED_MCP_VERSIONS.iter().find(|&&v| v == req)
    {
        return matched;
    }
    "2025-11-25"
}

fn builtin_seed_tools() -> [Value; 3] {
    [
        json!({
            "name": "edict_seed_guide",
            "description": "Inspect project stack signals, candidate starter rows, and the .edict.jsonl v0 schema so AI can propose tailored governance laws, gates, and ratchets.",
            "inputSchema": { "type": "object", "properties": {} }
        }),
        crate::book_store::edict_query_tool_schema(),
        json!({
            "name": "edict_stage_rows",
            "description": "Validate and stage proposed .edict.jsonl governance rows into the project canon with toggle forced to 0 (disabled) for human review.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "rows": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Compact JSONL row strings (e.g. '[0,\"law\",...]')"
                    }
                },
                "required": ["rows"]
            }
        }),
    ]
}

fn call_builtin_tool(
    name: &str,
    params: &Value,
    project: &Path,
    canon_target: &Path,
    store: &EdictStore,
) -> Option<Value> {
    let args = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));
    match name {
        "edict_seed_guide" => {
            let loc = CanonLocation::from_path(canon_target);
            let (stacks, candidates) = detect_preset_seeds(project);
            let guide = json!({
                "canon_path": loc.root_path(),
                "initialized": loc.exists,
                "detected_stacks": stacks,
                "preset_candidates": candidates,
                "instructions": "Audit the repository structure, languages, security boundaries, and CI commands. Propose tailored laws, read-only gates, and ratchets via edict_stage_rows. Every staged row is forced to toggle=0 so a human can review and enable it in the Edict workbench.",
                "row_formats": {
                    "law": "[0, \"law\", \"domain/id\", \"gate|advisory\", \"include_regex\", \"exclude_regex\", \"forbidden_regex\", \"Short title\", \"Remediation\"]",
                    "gate": "[0, \"gate\", \"gate-id\", [\"cmd\", \"arg1\"], 120]",
                    "ratchet": "[0, \"ratchet\", \"TOKEN_OR_lines\", \"relative/file\", 10]",
                    "tool": "[0, \"tool\", \"tool-name\", \"Description\", {\"arg\":\"string\"}, [\"cmd\", \"{{arg}}\"]]",
                    "upstream": "[0, \"upstream\", \"id\", \"Description\", [\"cmd\"], [\"allow_prefix*\"]]",
                    "decision": "[0, \"decision\", 1, \"Summary\", \"Reason\", \"Tradeoffs\", \"YYYY-MM-DD\"]"
                }
            });
            Some(json!({
                "isError": false,
                "content": [{ "type": "text", "text": guide.to_string() }]
            }))
        }
        "edict_query" => Some(match crate::book_store::execute_edict_query(store, &args) {
            Ok(payload) => json!({
                "content": [{
                    "type": "text",
                    "text": serde_json::to_string_pretty(&payload).unwrap_or_default()
                }],
                "isError": false
            }),
            Err(err) => json!({
                "content": [{ "type": "text", "text": err }],
                "isError": true
            }),
        }),
        "edict_stage_rows" => {
            let Some(arr) = args.get("rows").and_then(Value::as_array) else {
                return Some(json!({
                    "isError": true,
                    "content": [{ "type": "text", "text": "Missing required 'rows' string[] argument" }]
                }));
            };
            let rows: Vec<String> = arr
                .iter()
                .map(|v| {
                    v.as_str()
                        .map(String::from)
                        .unwrap_or_else(|| v.to_string())
                })
                .collect();
            match stage_disabled_rows(canon_target, &rows) {
                Ok(n) => Some(json!({
                    "isError": false,
                    "content": [{
                        "type": "text",
                        "text": format!("Staged {n} disabled (0-toggle) row(s). Review and enable them in the Edict workbench.")
                    }]
                })),
                Err(e) => Some(json!({
                    "isError": true,
                    "content": [{ "type": "text", "text": format!("STAGE_ERROR: {e}") }]
                })),
            }
        }
        _ => None,
    }
}

fn list_all_tools(project: &Path, store: &EdictStore, upstreams: &UpstreamPool) -> Value {
    let mut seen = BTreeSet::new();
    let mut list: Vec<Value> = store
        .tools
        .iter()
        .filter(|t| t.toggle != 0)
        .map(|t| {
            seen.insert(t.name.clone());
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

    for tool in upstreams.list_tools(project, store) {
        if let Some(name) = tool.get("name").and_then(Value::as_str)
            && seen.insert(name.to_string())
        {
            list.push(tool);
        }
    }
    for builtin in builtin_seed_tools() {
        if let Some(name) = builtin.get("name").and_then(Value::as_str)
            && seen.insert(name.to_string())
        {
            list.push(builtin);
        }
    }
    if fixtures::enabled(project) {
        for tool in fixtures::tool_definitions() {
            if let Some(name) = tool.get("name").and_then(Value::as_str)
                && seen.insert(name.to_string())
            {
                list.push(tool);
            }
        }
    }
    json!({ "tools": list })
}

fn invoke_tool(
    project: &Path,
    tool: &ToolRow,
    args: &Value,
    otel: &OtelClient,
    on_notify: &mut dyn FnMut(&Value),
) -> Value {
    let t0 = timestamp_ns();
    let arg_map: BTreeMap<String, String> = args
        .as_object()
        .map(|o| {
            o.iter()
                .map(|(k, v)| {
                    let s = v
                        .as_str()
                        .map(String::from)
                        .unwrap_or_else(|| v.to_string());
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

    let spawned = Command::new(&tool.cmd[0])
        .args(&resolved_args)
        .env("EDICT_ARGS", args.to_string())
        .current_dir(project)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();

    match spawned {
        Ok(mut child) => {
            let mut out = String::new();
            let stdout = child.stdout.take();
            let stderr = child.stderr.take();
            let err_buf = std::thread::scope(|s| {
                let err_handle = stderr.map(|se| {
                    s.spawn(move || {
                        let mut buf = String::new();
                        for line in BufReader::new(se).lines().map_while(Result::ok) {
                            buf.push_str(&line);
                            buf.push('\n');
                        }
                        buf
                    })
                });
                if let Some(so) = stdout {
                    for line in BufReader::new(so).lines().map_while(Result::ok) {
                        on_notify(&json!({
                            "jsonrpc": "2.0",
                            "method": "notifications/message",
                            "params": { "level": "info", "logger": tool.name, "data": line }
                        }));
                        out.push_str(&line);
                        out.push('\n');
                    }
                }
                err_handle.and_then(|h| h.join().ok()).unwrap_or_default()
            });
            out.push_str(&err_buf);
            let ok = child.wait().is_ok_and(|s| s.success());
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
            otel.emit_log(
                if ok { "INFO" } else { "ERROR" },
                &format!(
                    "mcp tools/call {} -> {}",
                    tool.name,
                    if ok { "ok" } else { "error" }
                ),
            );
            json!({ "isError": !ok, "content": [{ "type": "text", "text": out.trim() }] })
        }
        Err(e) => {
            otel.emit_span(
                &format!("edict.tool.{}", tool.name),
                t0,
                timestamp_ns(),
                false,
                json!([]),
            );
            json!({ "isError": true, "content": [{ "type": "text", "text": format!("TOOL_EXEC_ERROR: {e}") }] })
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn dispatch_tool_call(
    project: &Path,
    canon_target: &Path,
    store: &EdictStore,
    params: &Value,
    otel: &OtelClient,
    upstreams: &UpstreamPool,
    on_notify: &mut dyn FnMut(&Value),
    call_client: ClientCaller<'_>,
) -> Result<Value, String> {
    let name = params.get("name").and_then(Value::as_str).unwrap_or("");
    let args = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));
    if let Some(tool) = store.tools.iter().find(|t| t.toggle != 0 && t.name == name) {
        Ok(invoke_tool(project, tool, &args, otel, on_notify))
    } else if let Some(res) = upstreams.call_tool(project, store, name, &args, otel, on_notify) {
        Ok(res)
    } else if let Some(res) = call_builtin_tool(name, params, project, canon_target, store) {
        Ok(res)
    } else if fixtures::enabled(project)
        && let Some(res) = fixtures::call_tool(name, params, on_notify, call_client)
    {
        Ok(res)
    } else {
        Err(format!("Unknown or disabled tool: {name}"))
    }
}

fn resources_list_json(project: &Path, store: &EdictStore) -> Value {
    let mut resources = vec![
        json!({
            "uri": format!("edict://{}", store.root_file),
            "name": store.root_file,
            "description": "Primary edict governance canon",
            "mimeType": "application/x-ndjson"
        }),
        json!({
            "uri": "edict://schema.json",
            "name": "schema.json",
            "description": "Edict JSONL schema",
            "mimeType": "application/json"
        }),
    ];
    let mut seen = BTreeSet::new();
    for shard_ref in store.meta.shards.values() {
        for f in shard_ref.files() {
            if seen.insert(f) {
                resources.push(json!({
                    "uri": format!("edict://{f}"),
                    "name": f,
                    "description": "Edict canon shard",
                    "mimeType": "application/x-ndjson"
                }));
            }
        }
    }
    if fixtures::enabled(project) {
        resources.extend(fixtures::resource_definitions());
    }
    json!({ "resources": resources })
}

fn read_resource(
    project: &Path,
    canon_target: &Path,
    store: &EdictStore,
    uri: &str,
) -> Result<Value, String> {
    if fixtures::enabled(project)
        && let Some(res) = fixtures::read_resource(uri)
    {
        return Ok(res);
    }
    let Some(rel) = uri.strip_prefix("edict://") else {
        return Err(format!("Unsupported resource URI: {uri}"));
    };
    if rel.contains("..") || rel.starts_with('/') {
        return Err(format!("Unknown resource: {uri}"));
    }
    let loc = CanonLocation::from_path(canon_target);
    if rel == "schema.json" {
        let local_schema = loc.dir.join("schema.json");
        let text =
            fs::read_to_string(&local_schema).unwrap_or_else(|_| BUILTIN_SCHEMA_V0.to_string());
        return Ok(json!({
            "contents": [{ "uri": uri, "mimeType": "application/json", "text": text }]
        }));
    }
    let mut allowed = vec![store.root_file.as_str(), "data.jsonl", ".edict.jsonl"];
    for shard_ref in store.meta.shards.values() {
        allowed.extend(shard_ref.files());
    }
    if !allowed.contains(&rel) {
        return Err(format!("Unknown resource: {uri}"));
    }
    let path = if rel == "data.jsonl" || rel == ".edict.jsonl" {
        loc.root_path()
    } else {
        loc.dir.join(rel)
    };
    let text = fs::read_to_string(&path).map_err(|e| format!("Cannot read {uri}: {e}"))?;
    Ok(json!({
        "contents": [{ "uri": uri, "mimeType": "application/x-ndjson", "text": text }]
    }))
}

#[cfg(test)]
fn resolve_canon_for_project(project: &Path, store: &EdictStore) -> CanonLocation {
    if store.root_file == "data.jsonl" {
        CanonLocation::from_path(&project.join(".edict"))
    } else {
        CanonLocation::from_path(&project.join(&store.root_file))
    }
}

#[cfg(test)]
pub(crate) fn handle_jsonrpc(
    req: &Value,
    project: &Path,
    store: &EdictStore,
    otel: &OtelClient,
    upstreams: &UpstreamPool,
    on_notify: &mut dyn FnMut(&Value),
) -> Option<Value> {
    let loc = resolve_canon_for_project(project, store);
    let canon_target = if loc.root_file == "data.jsonl" {
        loc.dir
    } else {
        loc.root_path()
    };
    let mut no_client = |_: &str, _: Value| Err("Client RPC requires SSE session".to_string());
    handle_jsonrpc_ext(
        req,
        project,
        &canon_target,
        store,
        otel,
        upstreams,
        on_notify,
        &mut no_client,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn handle_jsonrpc_ext(
    req: &Value,
    project: &Path,
    canon_target: &Path,
    store: &EdictStore,
    otel: &OtelClient,
    upstreams: &UpstreamPool,
    on_notify: &mut dyn FnMut(&Value),
    call_client: ClientCaller<'_>,
) -> Option<Value> {
    let id = req.get("id")?.clone();
    let method = req.get("method").and_then(Value::as_str).unwrap_or("");
    let params = req.get("params").cloned().unwrap_or(Value::Null);

    if let Some(pv) = params
        .pointer("/_meta/io.modelcontextprotocol~1protocolVersion")
        .and_then(Value::as_str)
        && !SUPPORTED_MCP_VERSIONS.contains(&pv)
    {
        return Some(json!({
            "jsonrpc": "2.0", "id": id,
            "error": { "code": -32022, "message": format!("Unsupported protocol version: {pv}"), "data": { "supportedVersions": SUPPORTED_MCP_VERSIONS } }
        }));
    }

    let caps = json!({ "tools": {}, "resources": { "subscribe": true }, "prompts": {}, "logging": {}, "completions": {} });
    let info = json!({ "name": "edict", "version": env!("CARGO_PKG_VERSION") });

    let result = match method {
        "initialize" => {
            json!({ "protocolVersion": negotiate_version(params.get("protocolVersion").and_then(Value::as_str)), "capabilities": caps, "serverInfo": info })
        }
        "server/discover" => {
            json!({ "protocolVersions": SUPPORTED_MCP_VERSIONS, "capabilities": caps, "serverInfo": info })
        }
        "ping" | "resources/subscribe" | "resources/unsubscribe" => json!({}),
        "logging/setLevel" => {
            let lvl = params.get("level").and_then(Value::as_str).unwrap_or("");
            if !VALID_LOG_LEVELS.contains(&lvl) {
                return Some(
                    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32602, "message": format!("Invalid log level: {lvl}") } }),
                );
            }
            json!({})
        }
        "completion/complete" => {
            json!({ "completion": { "values": [], "total": 0, "hasMore": false } })
        }
        "tools/list" => list_all_tools(project, store, upstreams),
        "tools/call" => match dispatch_tool_call(
            project,
            canon_target,
            store,
            &params,
            otel,
            upstreams,
            on_notify,
            call_client,
        ) {
            Ok(res) => res,
            Err(msg) => {
                return Some(
                    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": msg } }),
                );
            }
        },
        "resources/list" => resources_list_json(project, store),
        "resources/templates/list" => {
            json!({ "resourceTemplates": if fixtures::enabled(project) { fixtures::resource_templates() } else { Vec::new() } })
        }
        "resources/read" => match read_resource(
            project,
            canon_target,
            store,
            params.get("uri").and_then(Value::as_str).unwrap_or(""),
        ) {
            Ok(res) => res,
            Err(msg) => {
                return Some(
                    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32002, "message": msg } }),
                );
            }
        },
        "prompts/list" => {
            json!({ "prompts": if fixtures::enabled(project) { fixtures::prompt_definitions() } else { Vec::new() } })
        }
        "prompts/get" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            if fixtures::enabled(project)
                && let Some(res) = fixtures::get_prompt(name, &args)
            {
                res
            } else {
                return Some(
                    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32602, "message": format!("Unknown prompt: {name}") } }),
                );
            }
        }
        _ => {
            return Some(
                json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": format!("Method not found: {method}") } }),
            );
        }
    };

    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}
