mod apply;
mod presets;
mod save;

pub(crate) use apply::write_and_validate;
pub(crate) use presets::detect_preset_seeds;
pub(crate) use save::{handle_save, stage_disabled_rows};

use super::upstream::UpstreamPool;
use crate::model::{CanonLocation, EdictStore, LawMode};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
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

pub(super) fn shard_files(store: &EdictStore) -> Vec<String> {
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

pub(super) fn compute_fingerprint(
    loc: &CanonLocation,
    store: &EdictStore,
) -> Result<String, String> {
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
