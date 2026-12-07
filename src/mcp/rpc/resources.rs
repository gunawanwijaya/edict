use super::{
    SUPPORTED_MCP_VERSIONS, VALID_LOG_LEVELS, dispatch_tool_call, list_all_tools, negotiate_version,
};
use crate::mcp::fixtures::{self, ClientCaller};
use crate::mcp::upstream::UpstreamPool;
use crate::model::{BUILTIN_SCHEMA_V0, CanonLocation, EdictStore};
use crate::otel::OtelClient;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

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
pub(in crate::mcp) fn handle_jsonrpc_ext(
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
