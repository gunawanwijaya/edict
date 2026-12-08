use crate::canon::{CanonLocation, EdictStore, ToolRow};
use crate::canon_save::stage_disabled_rows;
use crate::canon_view::detect_preset_seeds;
use crate::conformant::ConformanceExtension;
use crate::gates::dry_run_store;
use crate::otel::timestamp_ns;
use crate::query::{edict_query_tool_schema, execute_edict_query};
use crate::rpc::{ClientCaller, RpcEnv};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Command, Stdio};

fn dry_run_tool_schema() -> Value {
    json!({
        "name": "edict_dry_run",
        "description": "Dry-run candidate .edict.jsonl rows in memory against the current store and project files without modifying files on disk.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "rows": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Candidate JSONL row strings to evaluate in a transient store"
                },
                "max_files": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 500,
                    "description": "Maximum files to scan during dry-run (default: 100)"
                }
            },
            "additionalProperties": false
        }
    })
}

fn builtin_seed_tools() -> [Value; 4] {
    [
        json!({
            "name": "edict_seed_guide",
            "description": "Inspect project stack signals, candidate starter rows, and the .edict.jsonl v0 schema so AI can propose tailored governance laws, gates, and ratchets.",
            "inputSchema": { "type": "object", "properties": {} }
        }),
        edict_query_tool_schema(),
        dry_run_tool_schema(),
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

fn run_dry_run_tool(project: &Path, store: &EdictStore, args: &Value) -> Value {
    let mut sim_store = store.clone();
    let base_line = sim_store.raw_lines.len() + 2;
    let root_file = sim_store.root_file.clone();
    if let Some(arr) = args.get("rows").and_then(Value::as_array) {
        for (i, v) in arr.iter().enumerate() {
            let raw = v
                .as_str()
                .map(String::from)
                .unwrap_or_else(|| v.to_string());
            if let Err(e) = sim_store.ingest_line(&root_file, base_line + i, &raw) {
                return json!({
                    "isError": true,
                    "content": [{ "type": "text", "text": format!("DRY_RUN_ROW_ERROR: {e}") }]
                });
            }
        }
    }
    let max_files = args
        .get("max_files")
        .and_then(Value::as_u64)
        .unwrap_or(100)
        .clamp(1, 500) as usize;
    let report = dry_run_store(project, &sim_store, max_files);
    json!({
        "isError": false,
        "content": [{
            "type": "text",
            "text": serde_json::to_string_pretty(&report).unwrap_or_default()
        }]
    })
}

fn run_stage_rows_tool(canon_target: &Path, args: &Value) -> Value {
    let Some(arr) = args.get("rows").and_then(Value::as_array) else {
        return json!({
            "isError": true,
            "content": [{ "type": "text", "text": "Missing required 'rows' string[] argument" }]
        });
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
        Ok(n) => json!({
            "isError": false,
            "content": [{
                "type": "text",
                "text": format!("Staged {n} disabled (0-toggle) row(s). Review and enable them in the Edict workbench.")
            }]
        }),
        Err(e) => json!({
            "isError": true,
            "content": [{ "type": "text", "text": format!("STAGE_ERROR: {e}") }]
        }),
    }
}

fn call_builtin_tool(name: &str, args: &Value, env: &RpcEnv<'_>) -> Option<Value> {
    match name {
        "edict_seed_guide" => {
            let loc = CanonLocation::from_path(env.canon_target);
            let (stacks, candidates) = detect_preset_seeds(env.project);
            let guide = json!({
                "canon_path": loc.root_path(),
                "initialized": loc.exists,
                "detected_stacks": stacks,
                "preset_candidates": candidates,
                "instructions": "Audit the repository structure, languages, security boundaries, and CI commands. Propose tailored laws, read-only gates, ratchets, and CI facts via edict_stage_rows. Every staged row is forced to toggle=0 so a human can review and enable it in the Edict workbench.",
                "row_formats": {
                    "law": "[0, \"law\", \"domain/id\", \"gate|advisory\", \"include_regex\", \"exclude_regex\", \"forbidden_regex\", \"Short title\", \"Remediation\"]",
                    "gate": "[0, \"gate\", \"gate-id\", [\"cmd\", \"arg1\"], 120]",
                    "ratchet": "[0, \"ratchet\", \"bytes|lines|TOKEN\", \"relative/path\", 10]",
                    "fact": "[0, \"fact\", \"metric.id\", 0, 10000]",
                    "tool": "[0, \"tool\", \"tool-name\", \"Description\", {\"arg\":\"string\"}, [\"cmd\", \"{{arg}}\"]]",
                    "upstream": "[0, \"upstream\", \"id\", \"Description\", [\"cmd\"], [\"allow_prefix*\"]]",
                    "decision": "[0, \"decision\", 1, \"Summary\", \"Reason\", \"Tradeoffs\", \"YYYY-MM-DD\"]"
                }
            });
            Some(
                json!({ "isError": false, "content": [{ "type": "text", "text": guide.to_string() }] }),
            )
        }
        "edict_query" => Some(match execute_edict_query(env.store, args) {
            Ok(payload) => json!({
                "content": [{ "type": "text", "text": serde_json::to_string_pretty(&payload).unwrap_or_default() }],
                "isError": false
            }),
            Err(err) => json!({ "content": [{ "type": "text", "text": err }], "isError": true }),
        }),
        "edict_dry_run" => Some(run_dry_run_tool(env.project, env.store, args)),
        "edict_stage_rows" => Some(run_stage_rows_tool(env.canon_target, args)),
        _ => None,
    }
}

pub fn list_all_tools(env: &RpcEnv<'_>, ext: &dyn ConformanceExtension) -> Value {
    let mut seen = BTreeSet::new();
    let mut list: Vec<Value> = env
        .store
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

    for tool in env.upstreams.list_tools(env.project, env.store) {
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
    for tool in ext.extra_tools() {
        if let Some(name) = tool.get("name").and_then(Value::as_str)
            && seen.insert(name.to_string())
        {
            list.push(tool);
        }
    }
    json!({ "tools": list })
}

fn resolve_tool_cmd_args(tool: &ToolRow, args: &Value) -> Vec<String> {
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
    tool.cmd[1..]
        .iter()
        .map(|part| {
            let mut s = part.clone();
            for (k, v) in &arg_map {
                s = s.replace(&format!("{{{{{k}}}}}"), v);
            }
            s
        })
        .collect()
}

fn collect_child_output(
    mut child: std::process::Child,
    tool_name: &str,
    on_notify: &mut dyn FnMut(&Value),
) -> (bool, String) {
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
                    "params": { "level": "info", "logger": tool_name, "data": line }
                }));
                out.push_str(&line);
                out.push('\n');
            }
        }
        err_handle.and_then(|h| h.join().ok()).unwrap_or_default()
    });
    out.push_str(&err_buf);
    let ok = child.wait().is_ok_and(|s| s.success());
    (ok, out)
}

fn invoke_tool(
    env: &RpcEnv<'_>,
    tool: &ToolRow,
    args: &Value,
    on_notify: &mut dyn FnMut(&Value),
) -> Value {
    let t0 = timestamp_ns();
    let resolved_args = resolve_tool_cmd_args(tool, args);
    match Command::new(&tool.cmd[0])
        .args(&resolved_args)
        .env("EDICT_ARGS", args.to_string())
        .current_dir(env.project)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(child) => {
            let (ok, out) = collect_child_output(child, &tool.name, on_notify);
            env.otel.emit_span(
                &format!("edict.tool.{}", tool.name),
                t0,
                timestamp_ns(),
                ok,
                json!([
                    { "key": "tool.name", "value": { "stringValue": tool.name } },
                    { "key": "tool.source", "value": { "stringValue": tool.source_file } }
                ]),
            );
            env.otel.emit_log(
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
            env.otel.emit_span(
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

pub fn dispatch_tool_call(
    env: &RpcEnv<'_>,
    ext: &dyn ConformanceExtension,
    params: &Value,
    on_notify: &mut dyn FnMut(&Value),
    call_client: ClientCaller<'_>,
) -> Result<Value, String> {
    let name = params.get("name").and_then(Value::as_str).unwrap_or("");
    let args = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));
    if let Some(tool) = env.store.tools.iter().find(|t| t.name == name) {
        if tool.toggle == 0 {
            return Err(format!("403 Forbidden: tool '{name}' is disabled in canon"));
        }
        Ok(invoke_tool(env, tool, &args, on_notify))
    } else if let Some(res) = env.upstreams.call_tool(env, name, &args, on_notify) {
        Ok(res)
    } else if let Some(res) = call_builtin_tool(name, &args, env) {
        Ok(res)
    } else if let Some(res) = ext.call_extra_tool(name, params, on_notify, call_client) {
        Ok(res)
    } else {
        Err(format!("404 Not Found: unknown tool '{name}'"))
    }
}
