use super::{compute_fingerprint, shard_files, write_and_validate};
use crate::mcp::upstream::UpstreamPool;
use crate::model::{CanonLocation, EdictStore};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

#[derive(Clone)]
pub(crate) enum LineOp {
    Toggle(u8),
    Replace(String),
    Delete,
}

pub(crate) fn flip_line_toggle(line: &str, next_toggle: u8) -> Result<String, String> {
    let ws_len = line.len() - line.trim_start().len();
    let rest = &line[ws_len..];
    let Some(after_bracket) = rest.strip_prefix('[') else {
        return Err("Target line does not start with '['".into());
    };
    let inner_ws = after_bracket.len() - after_bracket.trim_start().len();
    let after_ws = &after_bracket[inner_ws..];
    let Some(tail) = after_ws
        .strip_prefix('0')
        .or_else(|| after_ws.strip_prefix('1'))
    else {
        return Err("Target line does not start with [0, or [1, toggle".into());
    };
    if !tail.trim_start().starts_with(',') {
        return Err("Header array is not toggleable".into());
    }
    Ok(format!(
        "{}[{}{}{}",
        &line[..ws_len],
        &after_bracket[..inner_ws],
        if next_toggle == 0 { '0' } else { '1' },
        tail
    ))
}

pub(crate) fn atomic_write(path: &Path, content: &str) -> Result<(), String> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        let _ = fs::create_dir_all(parent);
    }
    let tmp = path.with_extension("jsonl.edict-tmp");
    fs::write(&tmp, content)
        .and_then(|()| fs::rename(&tmp, path))
        .map_err(|e| {
            let _ = fs::remove_file(&tmp);
            format!("Atomic write failed: {e}")
        })
}

pub(crate) fn stage_disabled_rows(canon_target: &Path, rows: &[String]) -> Result<usize, String> {
    if rows.is_empty() {
        return Err("rows must be a non-empty array of JSONL strings".into());
    }
    let mut normalized = Vec::with_capacity(rows.len());
    for r in rows {
        normalized.push(EdictStore::validate_and_force_disabled_row(r)?);
    }
    let loc = CanonLocation::from_path(canon_target);
    let root_path = loc.root_path();
    let mut content = if root_path.is_file() {
        fs::read_to_string(&root_path)
            .map_err(|e| format!("Failed to read {}: {e}", root_path.display()))?
    } else {
        "[\"builtin:v0\"]\n".to_string()
    };
    if !content.ends_with('\n') {
        content.push('\n');
    }
    for row in &normalized {
        content.push_str(row);
        content.push('\n');
    }
    atomic_write(&root_path, &content)?;
    Ok(normalized.len())
}

pub(crate) fn handle_save(
    project: &Path,
    canon_target: &Path,
    body: &str,
    upstreams: &UpstreamPool,
) -> (u16, Value) {
    let payload: Value = match serde_json::from_str(body) {
        Ok(v) => v,
        Err(e) => return (400, json!({"error": format!("Invalid JSON: {e}")})),
    };
    let expected_fp = payload
        .get("fingerprint")
        .and_then(Value::as_str)
        .unwrap_or("");
    let Some(edits) = payload.get("edits").and_then(Value::as_array) else {
        return (400, json!({"error": "Missing edits array"}));
    };
    if edits.is_empty() {
        return (400, json!({"error": "No staged edits provided"}));
    }

    let mut loc = CanonLocation::from_path(canon_target);
    let (store, current_fp) = if !loc.exists {
        (
            EdictStore::empty_builtin(&loc.root_file),
            "uninitialized".to_string(),
        )
    } else {
        let s = match EdictStore::load_location(&loc) {
            Ok(s) => s,
            Err(e) => return (500, json!({"error": e})),
        };
        let fp = match compute_fingerprint(&loc, &s) {
            Ok(f) => f,
            Err(e) => return (500, json!({"error": e})),
        };
        (s, fp)
    };
    if current_fp != expected_fp {
        return (
            409,
            json!({"error": "STALE_FINGERPRINT: canon changed on disk since UI loaded. Reload before saving.", "fingerprint": current_fp}),
        );
    }

    let allowed = shard_files(&store);
    let mut line_ops: BTreeMap<String, BTreeMap<usize, LineOp>> = BTreeMap::new();
    let mut inserts: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for item in edits {
        let op = item.get("op").and_then(Value::as_str).unwrap_or("toggle");
        let src = item
            .get("source")
            .and_then(Value::as_str)
            .unwrap_or(if op == "insert" {
                store.root_file.as_str()
            } else {
                ""
            });
        if !allowed.iter().any(|f| f == src) || src.contains("..") || src.starts_with('/') {
            return (
                403,
                json!({"error": format!("Invalid shard source: {src}")}),
            );
        }
        let line = item.get("line").and_then(Value::as_u64).unwrap_or(0) as usize;
        match op {
            "toggle" => {
                let toggle = item.get("toggle").and_then(Value::as_u64).unwrap_or(99);
                if line < 1 || (toggle != 0 && toggle != 1) {
                    return (
                        400,
                        json!({"error": format!("Invalid edit coordinates {src}:{line} -> {toggle}")}),
                    );
                }
                line_ops
                    .entry(src.to_string())
                    .or_default()
                    .insert(line, LineOp::Toggle(toggle as u8));
            }
            "replace" => {
                if line <= 1 {
                    return (
                        400,
                        json!({"error": "Cannot replace header line 1; line must be >= 2"}),
                    );
                }
                let valid = match EdictStore::validate_row_raw(
                    item.get("raw").and_then(Value::as_str).unwrap_or(""),
                ) {
                    Ok(r) => r,
                    Err(e) => return (400, json!({"error": e})),
                };
                line_ops
                    .entry(src.to_string())
                    .or_default()
                    .insert(line, LineOp::Replace(valid));
            }
            "delete" => {
                if line <= 1 {
                    return (
                        400,
                        json!({"error": "Cannot delete header line 1; line must be >= 2"}),
                    );
                }
                line_ops
                    .entry(src.to_string())
                    .or_default()
                    .insert(line, LineOp::Delete);
            }
            "insert" => {
                let valid = match EdictStore::validate_row_raw(
                    item.get("raw").and_then(Value::as_str).unwrap_or(""),
                ) {
                    Ok(r) => r,
                    Err(e) => return (400, json!({"error": e})),
                };
                inserts.entry(src.to_string()).or_default().push(valid);
            }
            other => return (400, json!({"error": format!("Unknown edit op: '{other}'")})),
        }
    }

    write_and_validate(
        project,
        canon_target,
        &mut loc,
        upstreams,
        &line_ops,
        &inserts,
    )
}
