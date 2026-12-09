use crate::canon::{CanonLocation, ExertStore, LawMode, shard_files};
use crate::upstream::UpstreamPool;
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

pub fn compute_fingerprint(loc: &CanonLocation, store: &ExertStore) -> Result<String, String> {
    let files = shard_files(store);
    let mut loaded: Vec<(String, String)> = Vec::with_capacity(files.len());
    for f in files {
        let raw = fs::read_to_string(loc.dir.join(&f))
            .map_err(|e| format!("EXERT_IO_ERROR: cannot read {f}: {e}"))?;
        loaded.push((f, raw));
    }
    let refs: Vec<(&str, &str)> = loaded
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    Ok(fnv1a_hex(&refs))
}

fn collect_kind_coords(
    store: &ExertStore,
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

pub fn exert_dirty(project: &Path, canon_target: &Path) -> bool {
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

fn seed_law(id: &str, inc: &str, exc: &str, pat: &str, title: &str, spec: &str) -> String {
    json!([0, "law", id, "gate", inc, exc, pat, title, spec]).to_string()
}

pub fn detect_preset_seeds(project: &Path) -> (Vec<String>, Vec<String>) {
    let mut signals = Vec::new();
    let mut rows = vec![
        seed_law(
            "sec/no-private-keys",
            ".*",
            "^$",
            "-----BEGIN [A-Z ]*PRIVATE\x20KEY-----",
            "No committed private keys",
            "Move secrets to env or vault",
        ),
        json!([
            0,
            "tool",
            "verify",
            "Run exert governance gate",
            {},
            ["exert-mcp", "--ci"]
        ])
        .to_string(),
    ];
    if project.join("Cargo.toml").is_file() {
        signals.push("rust".to_string());
        rows.push(seed_law(
            "rust/no-\x75nsafe",
            "^src/.*\\.rs$",
            "tests?\\.rs$",
            "\\b\x75nsafe\\b",
            "Forbid \x75nsafe Rust",
            "Confine FFI or use safe abstractions",
        ));
        rows.push(json!([0, "gate", "cargo-test", ["cargo", "test", "--quiet"], 120]).to_string());
    }
    if project.join("package.json").is_file() {
        signals.push("node".to_string());
        rows.push(seed_law(
            "sec/no-\x65val",
            "\\.(m?js|ts|tsx)$",
            "node_modules",
            "\\b\x65val\\s*\\(|new\\s+Function\\s*\\(",
            "No dynamic JS \x65val",
            "Use static code paths",
        ));
        rows.push(seed_law(
            "sec/no-innerhtml",
            "\\.(m?js|ts|tsx)$",
            "node_modules",
            "\\.inner\x48TML\\s*=",
            "No inner\x48TML assignment",
            "Use DOM createElement / textContent",
        ));
    }
    if project.join("go.mod").is_file() {
        signals.push("go".to_string());
        rows.push(json!([0, "gate", "go-test", ["go", "test", "./..."], 120]).to_string());
    }
    if project.join("pyproject.toml").is_file() {
        signals.push("python".to_string());
        rows.push(seed_law(
            "sec/no-py-\x65val",
            "\\.py$",
            "^tests/",
            "\\b(\x65val|\x65xec)\\s*\\(",
            "No Python \x65val/\x65xec",
            "Use safe parsers",
        ));
    }
    if project.join("Makefile").is_file() {
        signals.push("make".to_string());
    }
    (signals, rows)
}

fn serialize_store(
    store: &ExertStore,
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
        "facts": store.facts.iter().enumerate().map(|(i, f)| { let (line, raw) = at("fact", i); json!({"toggle": f.toggle, "id": f.id, "min": f.min, "max": f.max, "source": f.source_file, "line": line, "raw": raw}) }).collect::<Vec<_>>(),
        "tools": store.tools.iter().enumerate().map(|(i, t)| { let (line, raw) = at("tool", i); json!({"toggle": t.toggle, "name": t.name, "description": t.description, "cmd": t.cmd, "source": t.source_file, "line": line, "raw": raw}) }).collect::<Vec<_>>(),
        "decisions": store.decisions.iter().enumerate().map(|(i, d)| { let (line, raw) = at("decision", i); json!({"toggle": d.toggle, "seq": d.seq, "summary": d.summary, "reason": d.reason, "tradeoffs": d.tradeoffs, "ts": d.ts, "source": d.source_file, "line": line, "raw": raw}) }).collect::<Vec<_>>(),
        "upstreams": store.upstreams.iter().enumerate().map(|(i, u)| { let (line, raw) = at("upstream", i); json!({"toggle": u.toggle, "id": u.id, "description": u.description, "cmd": u.cmd, "allow": u.allow, "status": smap.get(&u.id).cloned().unwrap_or_else(|| json!({"state":"idle","conformance":"unknown"})), "source": u.source_file, "line": line, "raw": raw}) }).collect::<Vec<_>>(),
    })
}

pub fn build_exert_payload(project: &Path, canon_target: &Path, upstreams: &UpstreamPool) -> Value {
    let loc = CanonLocation::from_path(canon_target);
    let (signals, seed_rows) = detect_preset_seeds(project);
    if !loc.exists {
        let mut store = ExertStore::empty_builtin(&loc.root_file);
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
    let store = match ExertStore::load_location(&loc) {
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
