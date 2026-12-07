use crate::mcp::canon::{detect_preset_seeds, stage_disabled_rows};
use crate::model::CanonLocation;
use serde_json::{Value, json};
use std::path::Path;

pub(super) fn builtin_seed_tools() -> [Value; 2] {
    [
        json!({
            "name": "edict_seed_guide",
            "description": "Inspect project stack signals, candidate starter rows, and the .edict.jsonl v0 schema so AI can propose tailored governance laws, gates, and ratchets.",
            "inputSchema": { "type": "object", "properties": {} }
        }),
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

pub(super) fn call_builtin_tool(
    name: &str,
    params: &Value,
    project: &Path,
    canon_target: &Path,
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
