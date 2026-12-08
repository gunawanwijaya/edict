use super::upstream::UpstreamPool;
use crate::model::{CanonLocation, EdictStore, LawMode};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Clone)]
enum LineOp {
    Toggle(u8),
    Replace(String),
    Delete,
}

fn fnv1a_hex(parts: &[(&str, &str)]) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for (name, content) in parts {
        for b in name
            .as_bytes()
            .iter()
            .chain(b":".iter())
            .chain(content.as_bytes().iter())
        {
            hash ^= u64::from(*b);
            hash = hash.wrapping_mul(0x100000001b3);
        }
    }
    format!("{hash:016x}")
}

fn shard_files(store: &EdictStore) -> Vec<String> {
    let mut files = vec![store.root_file.clone()];
    for shard_ref in store.meta.shards.values() {
        for f in shard_ref.files() {
            if !files.iter().any(|existing| existing == f) {
                files.push(f.to_string());
            }
        }
    }
    files
}

fn compute_fingerprint(loc: &CanonLocation, store: &EdictStore) -> Result<String, String> {
    let files = shard_files(store);
    let mut loaded: Vec<(String, String)> = Vec::with_capacity(files.len());
    for f in files {
        let raw = fs::read_to_string(loc.dir.join(&f))
            .map_err(|e| format!("EDICT_IO_ERROR: cannot read {f}: {e}"))?;
        loaded.push((f, raw));
    }
    let refs: Vec<(&str, &str)> = loaded
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    Ok(fnv1a_hex(&refs))
}

fn collect_kind_coords(
    store: &EdictStore,
    loc: &CanonLocation,
) -> BTreeMap<String, Vec<(usize, String)>> {
    let mut raw_text_by_file: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for f in shard_files(store) {
        if let Ok(content) = fs::read_to_string(loc.dir.join(&f)) {
            raw_text_by_file.insert(f, content.lines().map(|l| l.trim().to_string()).collect());
        }
    }
    let mut by_kind: BTreeMap<String, Vec<(usize, String)>> = BTreeMap::new();
    for (file, line_no, val) in &store.raw_lines {
        let Some(kind) = val.get(1).and_then(Value::as_str) else {
            continue;
        };
        let raw_line = raw_text_by_file
            .get(file)
            .and_then(|ls| ls.get(line_no.saturating_sub(1)))
            .cloned()
            .unwrap_or_else(|| val.to_string());
        by_kind
            .entry(kind.to_string())
            .or_default()
            .push((*line_no, raw_line));
    }
    by_kind
}

pub(super) fn edict_dirty(project: &Path, canon_target: &Path) -> bool {
    let loc = CanonLocation::from_path(canon_target);
    if !loc.exists {
        return false;
    }
    let check_path = if loc.root_file == "data.jsonl" {
        loc.dir.clone()
    } else {
        loc.root_path()
    };
    let rel = check_path.strip_prefix(project).unwrap_or(&check_path);
    Command::new("git")
        .args(["status", "--porcelain", "--"])
        .arg(rel)
        .current_dir(project)
        .output()
        .map(|o| o.status.success() && !o.stdout.is_empty())
        .unwrap_or(false)
}

pub(crate) fn detect_preset_seeds(project: &Path) -> (Vec<String>, Vec<String>) {
    let mut signals = Vec::new();
    let mut rows = vec![
        json!([
            0,
            "law",
            "sec/no-private-keys",
            "gate",
            ".*",
            "^$",
            "-----BEGIN [A-Z ]*PRIVATE\x20KEY-----",
            "No committed private keys",
            "Move secrets to env or vault"
        ])
        .to_string(),
        json!([
            0,
            "tool",
            "verify",
            "Run edict governance gate",
            {},
            ["edict", "--ci"]
        ])
        .to_string(),
    ];
    if project.join("Cargo.toml").is_file() {
        signals.push("rust".to_string());
        rows.push(
            json!([
                0,
                "law",
                "rust/no-\x75nsafe",
                "gate",
                "^src/.*\\.rs$",
                "tests?\\.rs$",
                "\\b\x75nsafe\\b",
                "Forbid \x75nsafe Rust",
                "Confine FFI or use safe abstractions"
            ])
            .to_string(),
        );
        rows.push(json!([0, "gate", "cargo-test", ["cargo", "test", "--quiet"], 120]).to_string());
    }
    if project.join("package.json").is_file() {
        signals.push("node".to_string());
        rows.push(
            json!([
                0,
                "law",
                "sec/no-\x65val",
                "gate",
                "\\.(m?js|ts|tsx)$",
                "node_modules",
                "\\b\x65val\\s*\\(|new\\s+Function\\s*\\(",
                "No dynamic JS \x65val",
                "Use static code paths"
            ])
            .to_string(),
        );
        rows.push(
            json!([
                0,
                "law",
                "sec/no-innerhtml",
                "gate",
                "\\.(m?js|ts|tsx)$",
                "node_modules",
                "\\.inner\x48TML\\s*=",
                "No inner\x48TML assignment",
                "Use DOM createElement / textContent"
            ])
            .to_string(),
        );
    }
    if project.join("go.mod").is_file() {
        signals.push("go".to_string());
        rows.push(json!([0, "gate", "go-test", ["go", "test", "./..."], 120]).to_string());
    }
    if project.join("pyproject.toml").is_file() {
        signals.push("python".to_string());
        rows.push(
            json!([
                0,
                "law",
                "sec/no-py-\x65val",
                "gate",
                "\\.py$",
                "^tests/",
                "\\b(\x65val|\x65xec)\\s*\\(",
                "No Python \x65val/\x65xec",
                "Use safe parsers"
            ])
            .to_string(),
        );
    }
    if project.join("Makefile").is_file() {
        signals.push("make".to_string());
    }
    (signals, rows)
}

fn serialize_store(
    store: &EdictStore,
    fp: &str,
    uninit: bool,
    sigs: Vec<String>,
    coords: &BTreeMap<String, Vec<(usize, String)>>,
    upstreams: &UpstreamPool,
) -> Value {
    let at = |k: &str, i: usize| {
        coords
            .get(k)
            .and_then(|v| v.get(i))
            .cloned()
            .unwrap_or((0, String::new()))
    };
    let smap = upstreams.status_report(store);
    json!({
        "schema": store.meta.schema, "root_file": store.root_file, "uninitialized": uninit,
        "detected_stacks": sigs, "shards": store.meta.shards, "fingerprint": fp,
        "raw_lines": if uninit { 0 } else { store.raw_lines.len() + 1 },
        "laws": store.laws.iter().enumerate().map(|(i, l)| { let (line, raw) = at("law", i); json!({"toggle": l.toggle, "id": l.id, "severity": if l.mode == LawMode::Gate { "gate" } else { "advisory" }, "include": l.include, "title": l.title, "remediation": l.spec, "source": l.source_file, "line": line, "raw": raw}) }).collect::<Vec<_>>(),
        "gates": store.gates.iter().enumerate().map(|(i, g)| { let (line, raw) = at("gate", i); json!({"toggle": g.toggle, "id": g.id, "cmd": g.cmd, "timeout_sec": g.timeout_sec, "source": g.source_file, "line": line, "raw": raw}) }).collect::<Vec<_>>(),
        "ratchets": store.ratchets.iter().enumerate().map(|(i, r)| { let (line, raw) = at("ratchet", i); json!({"toggle": r.toggle, "kind": r.kind, "file": r.file, "max": r.max, "source": r.source_file, "line": line, "raw": raw}) }).collect::<Vec<_>>(),
        "tools": store.tools.iter().enumerate().map(|(i, t)| { let (line, raw) = at("tool", i); json!({"toggle": t.toggle, "name": t.name, "description": t.description, "cmd": t.cmd, "source": t.source_file, "line": line, "raw": raw}) }).collect::<Vec<_>>(),
        "decisions": store.decisions.iter().enumerate().map(|(i, d)| { let (line, raw) = at("decision", i); json!({"toggle": d.toggle, "seq": d.seq, "summary": d.summary, "reason": d.reason, "tradeoffs": d.tradeoffs, "ts": d.ts, "source": d.source_file, "line": line, "raw": raw}) }).collect::<Vec<_>>(),
        "upstreams": store.upstreams.iter().enumerate().map(|(i, u)| { let (line, raw) = at("upstream", i); json!({"toggle": u.toggle, "id": u.id, "description": u.description, "cmd": u.cmd, "allow": u.allow, "status": smap.get(&u.id).cloned().unwrap_or_else(|| json!({"state":"idle","conformance":"unknown"})), "source": u.source_file, "line": line, "raw": raw}) }).collect::<Vec<_>>(),
    })
}

pub(super) fn build_edict_payload(
    project: &Path,
    canon_target: &Path,
    upstreams: &UpstreamPool,
) -> Value {
    let loc = CanonLocation::from_path(canon_target);
    let (signals, seed_rows) = detect_preset_seeds(project);
    if !loc.exists {
        let mut store = EdictStore::empty_builtin(&loc.root_file);
        let mut coords: BTreeMap<String, Vec<(usize, String)>> = BTreeMap::new();
        for raw in seed_rows {
            if store.ingest_line(&loc.root_file, 0, &raw).is_ok()
                && let Some((_, _, val)) = store.raw_lines.last()
                && let Some(kind) = val.get(1).and_then(Value::as_str)
            {
                coords.entry(kind.to_string()).or_default().push((0, raw));
            }
        }
        return serialize_store(&store, "uninitialized", true, signals, &coords, upstreams);
    }
    let store = match EdictStore::load_location(&loc) {
        Ok(s) => s,
        Err(e) => return json!({"error": e}),
    };
    let fp = match compute_fingerprint(&loc, &store) {
        Ok(f) => f,
        Err(e) => return json!({"error": e}),
    };
    serialize_store(
        &store,
        &fp,
        false,
        signals,
        &collect_kind_coords(&store, &loc),
        upstreams,
    )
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

fn write_and_validate(
    project: &Path,
    canon_target: &Path,
    loc: &mut CanonLocation,
    upstreams: &UpstreamPool,
    line_ops: &BTreeMap<String, BTreeMap<usize, LineOp>>,
    inserts: &BTreeMap<String, Vec<String>>,
) -> (u16, Value) {
    let mut targets: Vec<String> = line_ops.keys().chain(inserts.keys()).cloned().collect();
    targets.sort();
    targets.dedup();
    let (mut originals, mut patched) = (
        BTreeMap::<PathBuf, Option<String>>::new(),
        BTreeMap::<PathBuf, String>::new(),
    );
    for src in targets {
        let path = loc.dir.join(&src);
        let existed = path.is_file();
        let raw = if existed {
            match fs::read_to_string(&path) {
                Ok(r) => r,
                Err(_) => return (500, json!({"error": format!("Failed to read {src}")})),
            }
        } else if !loc.exists && src == loc.root_file {
            "[\"builtin:v0\"]\n".to_string()
        } else {
            return (500, json!({"error": format!("Failed to read {src}")}));
        };
        let trailing_nl = raw.ends_with('\n');
        let mut lines: Vec<String> = raw.split('\n').map(String::from).collect();
        if trailing_nl && lines.last().is_some_and(String::is_empty) {
            lines.pop();
        }
        if let Some(ops) = line_ops.get(&src) {
            for (&line_no, op) in ops.iter().rev() {
                if line_no == 0 || line_no > lines.len() {
                    return (
                        400,
                        json!({"error": format!("Line {line_no} out of range in {src}")}),
                    );
                }
                match op {
                    LineOp::Toggle(next) => {
                        let cur = &lines[line_no - 1];
                        let has_cr = cur.ends_with('\r');
                        match flip_line_toggle(cur.strip_suffix('\r').unwrap_or(cur), *next) {
                            Ok(mut u) => {
                                if has_cr {
                                    u.push('\r');
                                }
                                lines[line_no - 1] = u;
                            }
                            Err(msg) => {
                                return (400, json!({"error": format!("{src}:{line_no}: {msg}")}));
                            }
                        }
                    }
                    LineOp::Replace(new_raw) => {
                        let has_cr = lines[line_no - 1].ends_with('\r');
                        let mut u = new_raw.clone();
                        if has_cr {
                            u.push('\r');
                        }
                        lines[line_no - 1] = u;
                    }
                    LineOp::Delete => {
                        lines.remove(line_no - 1);
                    }
                }
            }
        }
        if let Some(to_append) = inserts.get(&src) {
            lines.extend(to_append.iter().cloned());
        }
        let mut out = lines.join("\n");
        if trailing_nl || !existed {
            out.push('\n');
        }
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
        for (path, orig) in &originals {
            match orig {
                Some(prev) => {
                    let _ = fs::write(path, prev);
                }
                None => {
                    let _ = fs::remove_file(path);
                }
            }
        }
        return (
            422,
            json!({"error": format!("Schema validation failed (rolled back): {e}")}),
        );
    }
    (200, build_edict_payload(project, canon_target, upstreams))
}

pub(super) fn handle_save(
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
