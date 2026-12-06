use crate::model::{EdictStore, LawMode};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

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
    let mut files = vec!["data.jsonl".to_string()];
    for shard_ref in store.meta.shards.values() {
        for f in shard_ref.files() {
            if !files.iter().any(|existing| existing == f) {
                files.push(f.to_string());
            }
        }
    }
    files
}

fn compute_fingerprint(edict_dir: &Path, store: &EdictStore) -> Result<String, String> {
    let files = shard_files(store);
    let mut loaded: Vec<(String, String)> = Vec::with_capacity(files.len());
    for f in files {
        let raw = fs::read_to_string(edict_dir.join(&f))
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
    edict_dir: &Path,
) -> BTreeMap<String, Vec<(usize, String)>> {
    let mut raw_text_by_file: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for f in shard_files(store) {
        if let Ok(content) = fs::read_to_string(edict_dir.join(&f)) {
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
            .and_then(|lines| lines.get(line_no.saturating_sub(1)))
            .cloned()
            .unwrap_or_else(|| val.to_string());
        by_kind
            .entry(kind.to_string())
            .or_default()
            .push((*line_no, raw_line));
    }
    by_kind
}

pub(super) fn edict_dirty(project: &Path, edict_dir: &Path) -> bool {
    let rel = edict_dir.strip_prefix(project).unwrap_or(edict_dir);
    Command::new("git")
        .args(["status", "--porcelain", "--"])
        .arg(rel)
        .current_dir(project)
        .output()
        .map(|o| o.status.success() && !o.stdout.is_empty())
        .unwrap_or(false)
}

pub(super) fn build_edict_payload(edict_dir: &Path) -> Value {
    let store = match EdictStore::load(edict_dir) {
        Ok(s) => s,
        Err(e) => return json!({ "error": e }),
    };
    let fingerprint = match compute_fingerprint(edict_dir, &store) {
        Ok(fp) => fp,
        Err(e) => return json!({ "error": e }),
    };
    let coords = collect_kind_coords(&store, edict_dir);
    let coord_at = |kind: &str, idx: usize| -> (usize, String) {
        coords
            .get(kind)
            .and_then(|v| v.get(idx))
            .cloned()
            .unwrap_or((0, String::new()))
    };

    let total_lines = store.raw_lines.len() + 1;

    json!({
        "schema": store.meta.schema,
        "shards": store.meta.shards,
        "fingerprint": fingerprint,
        "raw_lines": total_lines,
        "laws": store.laws.iter().enumerate().map(|(i, l)| {
            let (line, raw) = coord_at("law", i);
            let severity = match l.mode {
                LawMode::Gate => "gate",
                LawMode::Advisory => "advisory",
            };
            json!({
                "toggle": l.toggle, "id": l.id, "severity": severity, "include": l.include,
                "title": l.title, "remediation": l.spec, "source": l.source_file, "line": line, "raw": raw
            })
        }).collect::<Vec<_>>(),
        "gates": store.gates.iter().enumerate().map(|(i, g)| {
            let (line, raw) = coord_at("gate", i);
            json!({
                "toggle": g.toggle, "id": g.id, "cmd": g.cmd,
                "timeout_sec": g.timeout_sec, "source": g.source_file, "line": line, "raw": raw
            })
        }).collect::<Vec<_>>(),
        "ratchets": store.ratchets.iter().enumerate().map(|(i, r)| {
            let (line, raw) = coord_at("ratchet", i);
            json!({
                "toggle": r.toggle, "kind": r.kind, "file": r.file,
                "max": r.max, "source": r.source_file, "line": line, "raw": raw
            })
        }).collect::<Vec<_>>(),
        "tools": store.tools.iter().enumerate().map(|(i, t)| {
            let (line, raw) = coord_at("tool", i);
            json!({
                "toggle": t.toggle, "name": t.name, "description": t.description,
                "cmd": t.cmd, "source": t.source_file, "line": line, "raw": raw
            })
        }).collect::<Vec<_>>(),
        "decisions": store.decisions.iter().enumerate().map(|(i, d)| {
            let (line, raw) = coord_at("decision", i);
            json!({
                "toggle": d.toggle, "seq": d.seq, "summary": d.summary, "reason": d.reason,
                "tradeoffs": d.tradeoffs, "ts": d.ts, "source": d.source_file, "line": line, "raw": raw
            })
        }).collect::<Vec<_>>(),
        "upstreams": store.upstreams.iter().enumerate().map(|(i, u)| {
            let (line, raw) = coord_at("upstream", i);
            json!({
                "toggle": u.toggle, "id": u.id, "description": u.description,
                "cmd": u.cmd, "allow": u.allow, "source": u.source_file, "line": line, "raw": raw
            })
        }).collect::<Vec<_>>(),
    })
}

fn flip_line_toggle(line: &str, next_toggle: u8) -> Result<String, String> {
    let ws_len = line.len() - line.trim_start().len();
    let rest = &line[ws_len..];
    let Some(after_bracket) = rest.strip_prefix('[') else {
        return Err("Target line does not start with '['".to_string());
    };
    let inner_ws = after_bracket.len() - after_bracket.trim_start().len();
    let after_ws = &after_bracket[inner_ws..];
    let Some(tail) = after_ws
        .strip_prefix('0')
        .or_else(|| after_ws.strip_prefix('1'))
    else {
        return Err("Target line does not start with [0, or [1, toggle".to_string());
    };
    if !tail.trim_start().starts_with(',') {
        return Err("Target line is a header array, not a toggleable record".to_string());
    }
    Ok(format!(
        "{}[{}{}{}",
        &line[..ws_len],
        &after_bracket[..inner_ws],
        if next_toggle == 0 { '0' } else { '1' },
        tail
    ))
}

pub(super) fn handle_save(edict_dir: &Path, body: &str) -> (u16, Value) {
    let payload: Value = match serde_json::from_str(body) {
        Ok(v) => v,
        Err(e) => return (400, json!({ "error": format!("Invalid JSON: {e}") })),
    };
    let expected_fp = payload
        .get("fingerprint")
        .and_then(Value::as_str)
        .unwrap_or("");
    let Some(edits) = payload.get("edits").and_then(Value::as_array) else {
        return (400, json!({ "error": "Missing edits array" }));
    };
    if edits.is_empty() {
        return (400, json!({ "error": "No staged edits provided" }));
    }

    let store = match EdictStore::load(edict_dir) {
        Ok(s) => s,
        Err(e) => return (500, json!({ "error": e })),
    };
    let current_fp = match compute_fingerprint(edict_dir, &store) {
        Ok(fp) => fp,
        Err(e) => return (500, json!({ "error": e })),
    };
    if current_fp != expected_fp {
        return (
            409,
            json!({
                "error": "STALE_FINGERPRINT: .edict/ changed on disk since UI loaded. Reload before saving.",
                "fingerprint": current_fp
            }),
        );
    }

    let allowed = shard_files(&store);
    let mut per_file: BTreeMap<String, BTreeMap<usize, u8>> = BTreeMap::new();
    for item in edits {
        let src = item.get("source").and_then(Value::as_str).unwrap_or("");
        let line = item.get("line").and_then(Value::as_u64).unwrap_or(0) as usize;
        let toggle = item.get("toggle").and_then(Value::as_u64).unwrap_or(99);
        if !allowed.iter().any(|f| f == src) || src.contains("..") || src.starts_with('/') {
            return (
                403,
                json!({ "error": format!("Invalid shard source: {src}") }),
            );
        }
        if line < 1 || (toggle != 0 && toggle != 1) {
            return (
                400,
                json!({ "error": format!("Invalid edit coordinates {src}:{line} -> {toggle}") }),
            );
        }
        per_file
            .entry(src.to_string())
            .or_default()
            .insert(line, toggle as u8);
    }

    let mut originals: BTreeMap<PathBuf, String> = BTreeMap::new();
    let mut patched: BTreeMap<PathBuf, String> = BTreeMap::new();

    for (src, line_edits) in &per_file {
        let path = edict_dir.join(src);
        let Ok(raw) = fs::read_to_string(&path) else {
            return (500, json!({ "error": format!("Failed to read {src}") }));
        };
        let trailing_nl = raw.ends_with('\n');
        let mut lines: Vec<String> = raw.split('\n').map(String::from).collect();
        if trailing_nl && lines.last().is_some_and(String::is_empty) {
            lines.pop();
        }
        for (&line_no, &next_toggle) in line_edits {
            if line_no == 0 || line_no > lines.len() {
                return (
                    400,
                    json!({ "error": format!("Line {line_no} out of range in {src}") }),
                );
            }
            let cur = &lines[line_no - 1];
            let has_cr = cur.ends_with('\r');
            let clean = cur.strip_suffix('\r').unwrap_or(cur);
            match flip_line_toggle(clean, next_toggle) {
                Ok(mut updated) => {
                    if has_cr {
                        updated.push('\r');
                    }
                    lines[line_no - 1] = updated;
                }
                Err(msg) => return (400, json!({ "error": format!("{src}:{line_no}: {msg}") })),
            }
        }
        let mut out = lines.join("\n");
        if trailing_nl {
            out.push('\n');
        }
        originals.insert(path.clone(), raw);
        patched.insert(path, out);
    }

    for (path, content) in &patched {
        let tmp = path.with_extension("jsonl.edict-tmp");
        if let Err(e) = fs::write(&tmp, content).and_then(|()| fs::rename(&tmp, path)) {
            let _ = fs::remove_file(&tmp);
            return (500, json!({ "error": format!("Atomic write failed: {e}") }));
        }
    }

    if let Err(e) = EdictStore::load(edict_dir) {
        for (path, orig) in &originals {
            let _ = fs::write(path, orig);
        }
        return (
            422,
            json!({ "error": format!("Schema validation failed (rolled back): {e}") }),
        );
    }

    (200, build_edict_payload(edict_dir))
}
