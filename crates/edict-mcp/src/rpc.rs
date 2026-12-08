use crate::canon::{
    BUILTIN_SCHEMA_V0, CanonLocation, EdictStore, ToolRow, detect_preset_seeds, stage_disabled_rows,
};
use crate::engine::{edict_query_tool_schema, execute_edict_query};
use crate::otel::{OtelClient, timestamp_ns};
use crate::upstream::UpstreamPool;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

pub(crate) type ClientCaller<'a> = &'a mut dyn FnMut(&str, Value) -> Result<Value, String>;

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

const PNG_1X1_B64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8DwHwAFBQIAX8jx0gAAAABJRU5ErkJggg==";
const WAV_MIN_B64: &str = "UklGRiQAAABXQVZFZm10IBAAAAABAAEARKwAAIhYAQACABAAZGF0YQAAAAA=";

pub(crate) fn fixtures_enabled(project: &Path) -> bool {
    std::env::var("EDICT_CONFORMANCE_FIXTURES").is_ok_and(|v| v == "1")
        || project.join(".edict/.fixtures").exists()
}

fn fixture_resources() -> Vec<Value> {
    vec![
        json!({ "uri": "test://static-text", "name": "static-text", "description": "Static text fixture", "mimeType": "text/plain" }),
        json!({ "uri": "test://static-binary", "name": "static-binary", "description": "Static binary fixture", "mimeType": "image/png" }),
        json!({ "uri": "test://watched-resource", "name": "watched-resource", "description": "Subscribable fixture", "mimeType": "text/plain" }),
    ]
}

fn fixture_resource_templates() -> Vec<Value> {
    vec![json!({
        "uriTemplate": "test://template/{id}/data",
        "name": "template-data",
        "description": "Parameterized fixture template",
        "mimeType": "application/json"
    })]
}

fn fixture_read_resource(uri: &str) -> Option<Value> {
    match uri {
        "test://static-text" | "test://watched-resource" => Some(json!({
            "contents": [{ "uri": uri, "mimeType": "text/plain", "text": "This is the content of the static text resource." }]
        })),
        "test://static-binary" => Some(json!({
            "contents": [{ "uri": uri, "mimeType": "image/png", "blob": PNG_1X1_B64 }]
        })),
        _ => {
            let id = uri
                .strip_prefix("test://template/")?
                .strip_suffix("/data")?;
            let body =
                json!({ "id": id, "templateTest": true, "data": format!("Data for ID: {id}") });
            Some(
                json!({ "contents": [{ "uri": uri, "mimeType": "application/json", "text": body.to_string() }] }),
            )
        }
    }
}

fn fixture_prompts() -> Vec<Value> {
    vec![
        json!({ "name": "test_simple_prompt", "description": "Simple prompt fixture" }),
        json!({
            "name": "test_prompt_with_arguments",
            "description": "Parameterized prompt fixture",
            "arguments": [
                { "name": "arg1", "description": "First argument", "required": true },
                { "name": "arg2", "description": "Second argument", "required": true }
            ]
        }),
        json!({
            "name": "test_prompt_with_embedded_resource",
            "description": "Embedded resource prompt fixture",
            "arguments": [{ "name": "resourceUri", "description": "Resource URI", "required": true }]
        }),
        json!({ "name": "test_prompt_with_image", "description": "Image prompt fixture" }),
    ]
}

fn fixture_get_prompt(name: &str, args: &Value) -> Option<Value> {
    match name {
        "test_simple_prompt" => Some(json!({
            "messages": [{ "role": "user", "content": { "type": "text", "text": "This is a simple prompt for testing." } }]
        })),
        "test_prompt_with_arguments" => {
            let a1 = args.get("arg1").and_then(Value::as_str).unwrap_or("");
            let a2 = args.get("arg2").and_then(Value::as_str).unwrap_or("");
            Some(json!({
                "messages": [{ "role": "user", "content": { "type": "text", "text": format!("Prompt with arguments: arg1='{a1}', arg2='{a2}'") } }]
            }))
        }
        "test_prompt_with_embedded_resource" => {
            let uri = args
                .get("resourceUri")
                .and_then(Value::as_str)
                .unwrap_or("test://example-resource");
            Some(json!({
                "messages": [
                    { "role": "user", "content": { "type": "resource", "resource": { "uri": uri, "mimeType": "text/plain", "text": "Embedded resource content for testing." } } },
                    { "role": "user", "content": { "type": "text", "text": "Please process the embedded resource above." } }
                ]
            }))
        }
        "test_prompt_with_image" => Some(json!({
            "messages": [
                { "role": "user", "content": { "type": "image", "data": PNG_1X1_B64, "mimeType": "image/png" } },
                { "role": "user", "content": { "type": "text", "text": "Please analyze the image above." } }
            ]
        })),
        _ => None,
    }
}

fn fixture_tools() -> Vec<Value> {
    let empty = json!({ "type": "object", "properties": {} });
    vec![
        json!({ "name": "test_simple_text", "description": "Simple text fixture", "inputSchema": empty }),
        json!({ "name": "test_image_content", "description": "Image content fixture", "inputSchema": empty }),
        json!({ "name": "test_audio_content", "description": "Audio content fixture", "inputSchema": empty }),
        json!({ "name": "test_embedded_resource", "description": "Embedded resource fixture", "inputSchema": empty }),
        json!({ "name": "test_multiple_content_types", "description": "Mixed content fixture", "inputSchema": empty }),
        json!({ "name": "test_tool_with_logging", "description": "Logging stream fixture", "inputSchema": empty }),
        json!({ "name": "test_error_handling", "description": "Error reporting fixture", "inputSchema": empty }),
        json!({ "name": "test_tool_with_progress", "description": "Progress stream fixture", "inputSchema": empty }),
        json!({ "name": "test_reconnection", "description": "SSE disconnect/resume fixture", "inputSchema": empty }),
        json!({ "name": "test_sampling", "description": "Client LLM sampling fixture", "inputSchema": { "type": "object", "properties": { "prompt": { "type": "string" } }, "required": ["prompt"] } }),
        json!({ "name": "test_elicitation", "description": "Client elicitation fixture", "inputSchema": { "type": "object", "properties": { "message": { "type": "string" } }, "required": ["message"] } }),
        json!({ "name": "test_elicitation_sep1034_defaults", "description": "SEP-1034 defaults fixture", "inputSchema": empty }),
        json!({ "name": "test_elicitation_sep1330_enums", "description": "SEP-1330 enums fixture", "inputSchema": empty }),
        json!({
            "name": "json_schema_2020_12_tool",
            "description": "Tool with JSON Schema 2020-12 features",
            "inputSchema": {
                "$schema": "https://json-schema.org/draft/2020-12/schema",
                "type": "object",
                "$defs": { "address": { "type": "object", "properties": { "street": { "type": "string" }, "city": { "type": "string" } } } },
                "properties": { "name": { "type": "string" }, "address": { "$ref": "#/$defs/address" } },
                "additionalProperties": false
            }
        }),
    ]
}

fn fixture_elicit(call_client: ClientCaller<'_>, message: &str, schema: Value) -> Value {
    match call_client(
        "elicitation/create",
        json!({ "message": message, "requestedSchema": schema }),
    ) {
        Ok(v) => {
            json!({ "content": [{ "type": "text", "text": format!("Elicitation completed: {}", v["result"]) }] })
        }
        Err(e) => json!({ "isError": true, "content": [{ "type": "text", "text": e }] }),
    }
}

fn fixture_call_tool(
    name: &str,
    params: &Value,
    on_notify: &mut dyn FnMut(&Value),
    call_client: ClientCaller<'_>,
) -> Option<Value> {
    let args = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));
    match name {
        "test_simple_text" | "json_schema_2020_12_tool" => Some(
            json!({ "content": [{ "type": "text", "text": "This is a simple text response for testing." }] }),
        ),
        "test_image_content" => Some(
            json!({ "content": [{ "type": "image", "data": PNG_1X1_B64, "mimeType": "image/png" }] }),
        ),
        "test_audio_content" => Some(
            json!({ "content": [{ "type": "audio", "data": WAV_MIN_B64, "mimeType": "audio/wav" }] }),
        ),
        "test_embedded_resource" => Some(
            json!({ "content": [{ "type": "resource", "resource": { "uri": "test://embedded-resource", "mimeType": "text/plain", "text": "This is an embedded resource content." } }] }),
        ),
        "test_multiple_content_types" => Some(json!({
            "content": [
                { "type": "text", "text": "Multiple content types test:" },
                { "type": "image", "data": PNG_1X1_B64, "mimeType": "image/png" },
                { "type": "resource", "resource": { "uri": "test://mixed-content-resource", "mimeType": "application/json", "text": "{\"test\":\"data\",\"value\":123}" } }
            ]
        })),
        "test_tool_with_logging" => {
            for (i, msg) in [
                "Tool execution started",
                "Tool processing data",
                "Tool execution completed",
            ]
            .iter()
            .enumerate()
            {
                if i > 0 {
                    thread::sleep(Duration::from_millis(25));
                }
                on_notify(
                    &json!({ "jsonrpc": "2.0", "method": "notifications/message", "params": { "level": "info", "logger": "conformance", "data": msg } }),
                );
            }
            Some(json!({ "content": [{ "type": "text", "text": "Logging tool finished" }] }))
        }
        "test_error_handling" => Some(
            json!({ "isError": true, "content": [{ "type": "text", "text": "This tool intentionally returns an error for testing" }] }),
        ),
        "test_tool_with_progress" => {
            if let Some(tok) = params.pointer("/_meta/progressToken") {
                for (i, p) in [0_u64, 50, 100].iter().enumerate() {
                    if i > 0 {
                        thread::sleep(Duration::from_millis(25));
                    }
                    on_notify(
                        &json!({ "jsonrpc": "2.0", "method": "notifications/progress", "params": { "progressToken": tok, "progress": p, "total": 100 } }),
                    );
                }
            }
            Some(json!({ "content": [{ "type": "text", "text": "Progress tool finished" }] }))
        }
        "test_reconnection" => Some(
            json!({ "content": [{ "type": "text", "text": "Reconnection test completed successfully" }] }),
        ),
        "test_sampling" => {
            let prompt = args.get("prompt").and_then(Value::as_str).unwrap_or("");
            Some(
                match call_client(
                    "sampling/createMessage",
                    json!({ "messages": [{ "role": "user", "content": { "type": "text", "text": prompt } }], "maxTokens": 100 }),
                ) {
                    Ok(v) => {
                        json!({ "content": [{ "type": "text", "text": format!("LLM response: {}", v.pointer("/result/content/text").and_then(Value::as_str).unwrap_or("ok")) }] })
                    }
                    Err(e) => {
                        json!({ "isError": true, "content": [{ "type": "text", "text": e }] })
                    }
                },
            )
        }
        "test_elicitation" => Some(fixture_elicit(
            call_client,
            args.get("message").and_then(Value::as_str).unwrap_or(""),
            json!({
                "type": "object",
                "properties": { "username": { "type": "string", "description": "User's response" }, "email": { "type": "string", "description": "User's email address" } },
                "required": ["username", "email"]
            }),
        )),
        "test_elicitation_sep1034_defaults" => Some(fixture_elicit(
            call_client,
            "Confirm defaults",
            json!({
                "type": "object",
                "properties": {
                    "name": { "type": "string", "default": "John Doe" },
                    "age": { "type": "integer", "default": 30 },
                    "score": { "type": "number", "default": 95.5 },
                    "status": { "type": "string", "enum": ["active", "inactive", "pending"], "default": "active" },
                    "verified": { "type": "boolean", "default": true }
                }
            }),
        )),
        "test_elicitation_sep1330_enums" => Some(fixture_elicit(
            call_client,
            "Select enum options",
            json!({
                "type": "object",
                "properties": {
                    "untitledSingle": { "type": "string", "enum": ["option1", "option2", "option3"] },
                    "titledSingle": { "type": "string", "oneOf": [{ "const": "value1", "title": "First Option" }, { "const": "value2", "title": "Second Option" }] },
                    "legacyEnum": { "type": "string", "enum": ["opt1", "opt2", "opt3"], "enumNames": ["Option One", "Option Two", "Option Three"] },
                    "untitledMulti": { "type": "array", "items": { "type": "string", "enum": ["option1", "option2", "option3"] } },
                    "titledMulti": { "type": "array", "items": { "anyOf": [{ "const": "value1", "title": "First Choice" }, { "const": "value2", "title": "Second Choice" }] } }
                }
            }),
        )),
        _ => None,
    }
}

fn negotiate_version(requested: Option<&str>) -> &'static str {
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
        edict_query_tool_schema(),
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
        "edict_query" => Some(match execute_edict_query(store, &args) {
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
    if fixtures_enabled(project) {
        for tool in fixture_tools() {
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
    } else if fixtures_enabled(project)
        && let Some(res) = fixture_call_tool(name, params, on_notify, call_client)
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
    if fixtures_enabled(project) {
        resources.extend(fixture_resources());
    }
    json!({ "resources": resources })
}

fn read_resource(
    project: &Path,
    canon_target: &Path,
    store: &EdictStore,
    uri: &str,
) -> Result<Value, String> {
    if fixtures_enabled(project)
        && let Some(res) = fixture_read_resource(uri)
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

#[allow(clippy::too_many_arguments)]
pub(crate) fn handle_jsonrpc_ext(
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
            json!({ "resourceTemplates": if fixtures_enabled(project) { fixture_resource_templates() } else { Vec::new() } })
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
            json!({ "prompts": if fixtures_enabled(project) { fixture_prompts() } else { Vec::new() } })
        }
        "prompts/get" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            if fixtures_enabled(project)
                && let Some(res) = fixture_get_prompt(name, &args)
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
