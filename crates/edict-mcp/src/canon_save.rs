use crate::canon::{CanonLocation, EdictStore, shard_files};
use crate::canon_view::{build_edict_payload, compute_fingerprint};
use crate::upstream::UpstreamPool;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

type InsertOp = (Option<usize>, String);

#[derive(Clone)]
enum LineOp {
    Toggle(u8),
    Replace(String),
    Delete,
}

fn flip_line_toggle(line: &str, next_toggle: u8) -> Result<String, String> {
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

fn atomic_write(path: &Path, content: &str) -> Result<(), String> {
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

pub fn stage_disabled_rows(canon_target: &Path, rows: &[String]) -> Result<usize, String> {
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

fn apply_line_op(line: &str, op: &LineOp) -> Result<Option<String>, String> {
    let has_cr = line.ends_with('\r');
    let body = line.strip_suffix('\r').unwrap_or(line);
    match op {
        LineOp::Toggle(next) => {
            let mut u = flip_line_toggle(body, *next)?;
            if has_cr {
                u.push('\r');
            }
            Ok(Some(u))
        }
        LineOp::Replace(new_raw) => {
            let mut u = new_raw.clone();
            if has_cr {
                u.push('\r');
            }
            Ok(Some(u))
        }
        LineOp::Delete => Ok(None),
    }
}

fn patch_file_lines(
    raw: &str,
    existed: bool,
    ops: Option<&BTreeMap<usize, LineOp>>,
    inserts: Option<&[InsertOp]>,
) -> Result<String, String> {
    let trailing_nl = raw.ends_with('\n');
    let mut lines: Vec<String> = raw.split('\n').map(String::from).collect();
    if trailing_nl && lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }

    let mut pos_inserts: BTreeMap<usize, Vec<String>> = BTreeMap::new();
    let mut eof_inserts: Vec<String> = Vec::new();
    if let Some(list) = inserts {
        for (line_opt, row) in list {
            match line_opt {
                Some(line_no) => {
                    if *line_no < 2 || *line_no > lines.len() + 1 {
                        return Err(format!("Insert line {line_no} out of range"));
                    }
                    pos_inserts.entry(*line_no).or_default().push(row.clone());
                }
                None => eof_inserts.push(row.clone()),
            }
        }
    }

    let mut all_lines: Vec<usize> = ops.map(|m| m.keys().copied().collect()).unwrap_or_default();
    all_lines.extend(pos_inserts.keys().copied());
    all_lines.sort_unstable();
    all_lines.dedup();

    for line_no in all_lines.into_iter().rev() {
        if let Some(op) = ops.and_then(|m| m.get(&line_no)) {
            if line_no == 0 || line_no > lines.len() {
                return Err(format!("Line {line_no} out of range"));
            }
            match apply_line_op(&lines[line_no - 1], op)? {
                Some(updated) => lines[line_no - 1] = updated,
                None => {
                    lines.remove(line_no - 1);
                }
            }
        }
        if let Some(rows) = pos_inserts.get(&line_no) {
            let idx = (line_no - 1).min(lines.len());
            for row in rows.iter().rev() {
                lines.insert(idx, row.clone());
            }
        }
    }

    lines.extend(eof_inserts);
    let mut out = lines.join("\n");
    if trailing_nl || !existed {
        out.push('\n');
    }
    Ok(out)
}

fn rollback_files(originals: &BTreeMap<PathBuf, Option<String>>) {
    for (path, orig) in originals {
        match orig {
            Some(prev) => {
                let _ = fs::write(path, prev);
            }
            None => {
                let _ = fs::remove_file(path);
            }
        }
    }
}

fn read_canon_source(loc: &CanonLocation, src: &str) -> Result<(PathBuf, bool, String), Value> {
    let path = loc.dir.join(src);
    if path.is_file() {
        let raw = fs::read_to_string(&path)
            .map_err(|_| json!({"error": format!("Failed to read {src}")}))?;
        Ok((path, true, raw))
    } else if !loc.exists && src == loc.root_file {
        Ok((path, false, "[\"builtin:v0\"]\n".to_string()))
    } else {
        Err(json!({"error": format!("Failed to read {src}")}))
    }
}

fn write_and_validate(
    project: &Path,
    canon_target: &Path,
    loc: &mut CanonLocation,
    upstreams: &UpstreamPool,
    line_ops: &BTreeMap<String, BTreeMap<usize, LineOp>>,
    inserts: &BTreeMap<String, Vec<InsertOp>>,
) -> (u16, Value) {
    let mut targets: Vec<String> = line_ops.keys().chain(inserts.keys()).cloned().collect();
    targets.sort();
    targets.dedup();
    let mut originals = BTreeMap::<PathBuf, Option<String>>::new();
    let mut patched = BTreeMap::<PathBuf, String>::new();

    for src in targets {
        let (path, existed, raw) = match read_canon_source(loc, &src) {
            Ok(t) => t,
            Err(err_json) => return (500, err_json),
        };
        let out = match patch_file_lines(
            &raw,
            existed,
            line_ops.get(&src),
            inserts.get(&src).map(Vec::as_slice),
        ) {
            Ok(s) => s,
            Err(msg) => return (400, json!({"error": format!("{src}: {msg}")})),
        };
        originals.insert(path.clone(), existed.then_some(raw));
        patched.insert(path, out);
    }

    for (path, content) in &patched {
        if let Err(e) = atomic_write(path, content) {
            return (500, json!({"error": e}));
        }
    }
    loc.exists = loc.root_path().is_file();
    if let Err(e) = EdictStore::load_location(loc) {
        rollback_files(&originals);
        return (
            422,
            json!({"error": format!("Schema validation failed (rolled back): {e}")}),
        );
    }
    (200, build_edict_payload(project, canon_target, upstreams))
}

fn parse_line_mutation(
    op: &str,
    src: &str,
    line: usize,
    item: &Value,
) -> Result<LineOp, (u16, Value)> {
    match op {
        "toggle" => {
            let toggle = item.get("toggle").and_then(Value::as_u64).unwrap_or(99);
            if line < 1 || (toggle != 0 && toggle != 1) {
                return Err((
                    400,
                    json!({"error": format!("Invalid edit coordinates {src}:{line} -> {toggle}")}),
                ));
            }
            Ok(LineOp::Toggle(toggle as u8))
        }
        "replace" => {
            if line <= 1 {
                return Err((
                    400,
                    json!({"error": "Cannot replace header line 1; line must be >= 2"}),
                ));
            }
            let raw = item.get("raw").and_then(Value::as_str).unwrap_or("");
            EdictStore::validate_row_raw(raw)
                .map(LineOp::Replace)
                .map_err(|e| (400, json!({"error": e})))
        }
        "delete" => {
            if line <= 1 {
                return Err((
                    400,
                    json!({"error": "Cannot delete header line 1; line must be >= 2"}),
                ));
            }
            Ok(LineOp::Delete)
        }
        other => Err((400, json!({"error": format!("Unknown edit op: '{other}'")}))),
    }
}

fn parse_edit_item(
    item: &Value,
    default_insert_src: &str,
    allowed: &[String],
    line_ops: &mut BTreeMap<String, BTreeMap<usize, LineOp>>,
    inserts: &mut BTreeMap<String, Vec<InsertOp>>,
) -> Result<(), (u16, Value)> {
    let op = item.get("op").and_then(Value::as_str).unwrap_or("toggle");
    let fallback_src = if op == "insert" {
        default_insert_src
    } else {
        ""
    };
    let src = item
        .get("source")
        .and_then(Value::as_str)
        .unwrap_or(fallback_src);
    if !allowed.iter().any(|f| f == src) || src.contains("..") || src.starts_with('/') {
        return Err((
            403,
            json!({"error": format!("Invalid shard source: {src}")}),
        ));
    }
    if op == "insert" {
        let raw = item.get("raw").and_then(Value::as_str).unwrap_or("");
        let valid = EdictStore::validate_row_raw(raw).map_err(|e| (400, json!({"error": e})))?;
        let line_opt = item
            .get("line")
            .and_then(Value::as_u64)
            .filter(|&n| n > 0)
            .map(|n| n as usize);
        if let Some(1) = line_opt {
            return Err((
                400,
                json!({"error": "Cannot insert before header line 1; line must be >= 2"}),
            ));
        }
        inserts
            .entry(src.to_string())
            .or_default()
            .push((line_opt, valid));
        return Ok(());
    }
    let line = item.get("line").and_then(Value::as_u64).unwrap_or(0) as usize;
    let mutation = parse_line_mutation(op, src, line, item)?;
    line_ops
        .entry(src.to_string())
        .or_default()
        .insert(line, mutation);
    Ok(())
}

fn load_store_with_fp(loc: &CanonLocation) -> Result<(EdictStore, String), (u16, Value)> {
    if !loc.exists {
        return Ok((
            EdictStore::empty_builtin(&loc.root_file),
            "uninitialized".to_string(),
        ));
    }
    let store = EdictStore::load_location(loc).map_err(|e| (500, json!({"error": e})))?;
    let fp = compute_fingerprint(loc, &store).map_err(|e| (500, json!({"error": e})))?;
    Ok((store, fp))
}

pub fn handle_save(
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
    let (store, current_fp) = match load_store_with_fp(&loc) {
        Ok(pair) => pair,
        Err(err_resp) => return err_resp,
    };
    if current_fp != expected_fp {
        return (
            409,
            json!({"error": "STALE_FINGERPRINT: canon changed on disk since UI loaded. Reload before saving.", "fingerprint": current_fp}),
        );
    }

    let allowed = shard_files(&store);
    let mut line_ops = BTreeMap::new();
    let mut inserts = BTreeMap::new();
    for item in edits {
        if let Err(err_resp) = parse_edit_item(
            item,
            store.root_file.as_str(),
            &allowed,
            &mut line_ops,
            &mut inserts,
        ) {
            return err_resp;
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
