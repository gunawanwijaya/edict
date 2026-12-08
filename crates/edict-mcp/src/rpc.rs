use crate::canon::{BUILTIN_SCHEMA_V0, CanonLocation, EdictStore, LawMode};
use crate::conformant::{ConformanceExtension, select_conformance};
use crate::otel::OtelClient;
use crate::tools::{dispatch_tool_call, list_all_tools};
use crate::upstream::UpstreamPool;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

pub type ClientCaller<'a> = &'a mut dyn FnMut(&str, Value) -> Result<Value, String>;

pub struct RpcEnv<'a> {
    pub project: &'a Path,
    pub canon_target: &'a Path,
    pub store: &'a EdictStore,
    pub otel: &'a OtelClient,
    pub upstreams: &'a UpstreamPool,
}

pub const SUPPORTED_MCP_VERSIONS: &[&str] = &[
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

fn negotiate_version(requested: Option<&str>) -> &'static str {
    if let Some(req) = requested
        && let Some(&matched) = SUPPORTED_MCP_VERSIONS.iter().find(|&&v| v == req)
    {
        return matched;
    }
    "2025-11-25"
}

fn resources_list_json(store: &EdictStore, ext: &dyn ConformanceExtension) -> Value {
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
    resources.extend(ext.extra_resources());
    json!({ "resources": resources })
}

fn is_resource_denied_by_law(store: &EdictStore, rel: &str) -> bool {
    store.laws.iter().any(|law| {
        law.toggle != 0
            && law.mode == LawMode::Gate
            && !law.include.is_empty()
            && regex::Regex::new(&law.include).is_ok_and(|inc| inc.is_match(rel))
            && !(law.exclude != "^$"
                && !law.exclude.is_empty()
                && regex::Regex::new(&law.exclude).is_ok_and(|exc| exc.is_match(rel)))
    })
}

fn read_resource(
    canon_target: &Path,
    store: &EdictStore,
    ext: &dyn ConformanceExtension,
    uri: &str,
) -> Result<Value, String> {
    if let Some(res) = ext.read_extra_resource(uri) {
        return Ok(res);
    }
    let Some(rel) = uri.strip_prefix("edict://") else {
        return Err(format!("404 Not Found: unsupported resource URI '{uri}'"));
    };
    if rel.contains("..") || rel.starts_with('/') {
        return Err(format!("403 Forbidden: illegal resource path '{uri}'"));
    }
    if is_resource_denied_by_law(store, rel) {
        return Err(format!("403 Forbidden: resource '{uri}' is gated by law"));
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
        return Err(format!("404 Not Found: unrecorded resource '{uri}'"));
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

fn rpc_err(id: &Value, code: i64, msg: String) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": msg } })
}

fn dispatch_method(
    env: &RpcEnv<'_>,
    ext: &dyn ConformanceExtension,
    id: &Value,
    method: &str,
    params: &Value,
    io: (&mut dyn FnMut(&Value), ClientCaller<'_>),
) -> Result<Value, Value> {
    let (on_notify, call_client) = io;
    let caps = json!({ "tools": {}, "resources": { "subscribe": true }, "prompts": {}, "logging": {}, "completions": {} });
    let info = json!({ "name": "edict", "version": env!("CARGO_PKG_VERSION") });
    match method {
        "initialize" => Ok(json!({
            "protocolVersion": negotiate_version(params.get("protocolVersion").and_then(Value::as_str)),
            "capabilities": caps,
            "serverInfo": info
        })),
        "server/discover" => Ok(json!({
            "protocolVersions": SUPPORTED_MCP_VERSIONS,
            "capabilities": caps,
            "serverInfo": info
        })),
        "ping" | "resources/subscribe" | "resources/unsubscribe" => Ok(json!({})),
        "logging/setLevel" => {
            let lvl = params.get("level").and_then(Value::as_str).unwrap_or("");
            if !VALID_LOG_LEVELS.contains(&lvl) {
                return Err(rpc_err(id, -32602, format!("Invalid log level: {lvl}")));
            }
            Ok(json!({}))
        }
        "completion/complete" => {
            Ok(json!({ "completion": { "values": [], "total": 0, "hasMore": false } }))
        }
        "tools/list" => Ok(list_all_tools(env, ext)),
        "tools/call" => dispatch_tool_call(env, ext, params, on_notify, call_client)
            .map_err(|m| rpc_err(id, if m.starts_with("403") { -32003 } else { -32601 }, m)),
        "resources/list" => Ok(resources_list_json(env.store, ext)),
        "resources/templates/list" => {
            Ok(json!({ "resourceTemplates": ext.extra_resource_templates() }))
        }
        "resources/read" => {
            let uri = params.get("uri").and_then(Value::as_str).unwrap_or("");
            read_resource(env.canon_target, env.store, ext, uri)
                .map_err(|m| rpc_err(id, if m.starts_with("403") { -32003 } else { -32002 }, m))
        }
        "prompts/list" => Ok(json!({ "prompts": ext.extra_prompts() })),
        "prompts/get" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            ext.get_extra_prompt(name, &args)
                .ok_or_else(|| rpc_err(id, -32602, format!("Unknown prompt: {name}")))
        }
        _ => Err(rpc_err(id, -32601, format!("Method not found: {method}"))),
    }
}

pub fn handle_jsonrpc_ext(
    req: &Value,
    env: &RpcEnv<'_>,
    on_notify: &mut dyn FnMut(&Value),
    call_client: ClientCaller<'_>,
) -> Option<Value> {
    let id = req.get("id")?.clone();
    let method = req.get("method").and_then(Value::as_str).unwrap_or("");
    let params = req.get("params").cloned().unwrap_or(Value::Null);
    let ext = select_conformance(env.project);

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

    match dispatch_method(
        env,
        ext.as_ref(),
        &id,
        method,
        &params,
        (on_notify, call_client),
    ) {
        Ok(result) => Some(json!({ "jsonrpc": "2.0", "id": id, "result": result })),
        Err(err_val) => Some(err_val),
    }
}
