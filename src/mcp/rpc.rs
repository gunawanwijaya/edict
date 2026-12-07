mod resources;
mod seeds;

#[cfg(test)]
pub(crate) use resources::handle_jsonrpc;
pub(super) use resources::handle_jsonrpc_ext;

use super::fixtures::{self, ClientCaller};
use super::upstream::UpstreamPool;
use crate::model::{EdictStore, ToolRow};
use crate::otel::{OtelClient, timestamp_ns};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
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

pub(super) const VALID_LOG_LEVELS: &[&str] = &[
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

fn tools_list_json(project: &Path, store: &EdictStore, upstreams: &UpstreamPool) -> Value {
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
    for builtin in seeds::builtin_seed_tools() {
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
pub(super) fn dispatch_tool_call(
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
    } else if let Some(res) = seeds::call_builtin_tool(name, params, project, canon_target) {
        Ok(res)
    } else if fixtures::enabled(project)
        && let Some(res) = fixtures::call_tool(name, params, on_notify, call_client)
    {
        Ok(res)
    } else {
        Err(format!("Unknown or disabled tool: {name}"))
    }
}

pub(super) fn list_all_tools(
    project: &Path,
    store: &EdictStore,
    upstreams: &UpstreamPool,
) -> Value {
    tools_list_json(project, store, upstreams)
}
