use crate::upstream::UpstreamPool;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

pub const BUILTIN_SCHEMA_V0: &str = include_str!("../schemas/v0.json");

#[derive(Debug, Clone)]
pub struct CanonLocation {
    pub dir: PathBuf,
    pub root_file: String,
    pub exists: bool,
}

impl CanonLocation {
    pub fn resolve(project: &Path, explicit: Option<&str>) -> Self {
        if let Some(rel) = explicit {
            let candidate = project.join(rel);
            if candidate.is_file()
                || rel.ends_with(".jsonl")
                || candidate
                    .extension()
                    .and_then(|s| s.to_str())
                    .is_some_and(|e| e == "jsonl")
            {
                let dir = candidate
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .unwrap_or(project)
                    .to_path_buf();
                let root_file = candidate
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| ".edict.jsonl".to_string());
                return Self {
                    exists: candidate.is_file(),
                    dir,
                    root_file,
                };
            }
            return Self {
                exists: candidate.join("data.jsonl").is_file(),
                dir: candidate,
                root_file: "data.jsonl".to_string(),
            };
        }
        if project.join(".edict.jsonl").is_file() {
            return Self {
                dir: project.to_path_buf(),
                root_file: ".edict.jsonl".to_string(),
                exists: true,
            };
        }
        let legacy = project.join(".edict").join("data.jsonl");
        if legacy.is_file() {
            return Self {
                dir: project.join(".edict"),
                root_file: "data.jsonl".to_string(),
                exists: true,
            };
        }
        Self {
            dir: project.to_path_buf(),
            root_file: ".edict.jsonl".to_string(),
            exists: false,
        }
    }

    pub fn from_path(target: &Path) -> Self {
        if target.is_file()
            || target
                .extension()
                .and_then(|s| s.to_str())
                .is_some_and(|e| e == "jsonl")
        {
            let dir = target
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new("."))
                .to_path_buf();
            let root_file = target
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| ".edict.jsonl".to_string());
            Self {
                exists: target.is_file(),
                dir,
                root_file,
            }
        } else {
            Self {
                exists: target.join("data.jsonl").is_file(),
                dir: target.to_path_buf(),
                root_file: "data.jsonl".to_string(),
            }
        }
    }

    pub fn root_path(&self) -> PathBuf {
        self.dir.join(&self.root_file)
    }

    pub fn ui_root(&self, project: &Path) -> PathBuf {
        if self.root_file == "data.jsonl" {
            self.dir.join("mcp")
        } else {
            project.join(".edict").join("mcp")
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ShardRef {
    One(String),
    Many(Vec<String>),
}

impl ShardRef {
    pub fn files(&self) -> Vec<&str> {
        match self {
            ShardRef::One(s) => vec![s.as_str()],
            ShardRef::Many(v) => v.iter().map(String::as_str).collect(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Metadata {
    pub schema: String,
    pub shards: BTreeMap<String, ShardRef>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LawMode {
    Gate,
    Advisory,
}

#[derive(Debug, Clone)]
pub struct LawRow {
    pub toggle: i64,
    pub id: String,
    pub mode: LawMode,
    pub include: String,
    pub exclude: String,
    pub pattern: String,
    pub title: String,
    pub spec: String,
    pub source_file: String,
}

#[derive(Debug, Clone)]
pub struct GateRow {
    pub toggle: i64,
    pub id: String,
    pub cmd: Vec<String>,
    pub timeout_sec: u64,
    pub source_file: String,
}

#[derive(Debug, Clone)]
pub struct ToolRow {
    pub toggle: i64,
    pub name: String,
    pub description: String,
    pub params: BTreeMap<String, String>,
    pub cmd: Vec<String>,
    pub source_file: String,
}

#[derive(Debug, Clone)]
pub struct UpstreamRow {
    pub toggle: i64,
    pub id: String,
    pub description: String,
    pub cmd: Vec<String>,
    pub allow: Vec<String>,
    pub source_file: String,
}

#[derive(Debug, Clone)]
pub struct RatchetRow {
    pub toggle: i64,
    pub kind: String,
    pub file: String,
    pub max: u64,
    pub source_file: String,
}

#[derive(Debug, Clone)]
pub struct DecisionRow {
    pub toggle: i64,
    pub seq: u64,
    pub summary: String,
    pub reason: String,
    pub tradeoffs: String,
    pub ts: String,
    pub source_file: String,
}

#[derive(Debug, Clone)]
pub struct EdictStore {
    pub meta: Metadata,
    pub root_file: String,
    pub laws: Vec<LawRow>,
    pub gates: Vec<GateRow>,
    pub tools: Vec<ToolRow>,
    pub upstreams: Vec<UpstreamRow>,
    pub ratchets: Vec<RatchetRow>,
    pub decisions: Vec<DecisionRow>,
    pub raw_lines: Vec<(String, usize, Value)>,
}

fn safe_shard_path(base_dir: &Path, rel: &str) -> Result<PathBuf, String> {
    let p = Path::new(rel);
    if p.is_absolute()
        || p.components().any(|c| {
            matches!(
                c,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        return Err(format!("EDICT_SCHEMA_ERROR: illegal shard path '{rel}'"));
    }
    Ok(base_dir.join(p))
}

fn parse_meta_line(val: &Value, file_label: &str) -> Result<Metadata, String> {
    let arr = val
        .as_array()
        .ok_or_else(|| format!("EDICT_SCHEMA_ERROR: {file_label}:1 must be a JSON array"))?;
    if arr.is_empty() || arr.len() > 2 {
        return Err(format!(
            "EDICT_SCHEMA_ERROR: {file_label}:1 metadata must have 1 or 2 items"
        ));
    }
    let schema = arr[0]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("EDICT_SCHEMA_ERROR: {file_label}:1[0] must be schema path/URI"))?
        .to_string();
    let shards = if arr.len() == 2 {
        serde_json::from_value::<BTreeMap<String, ShardRef>>(arr[1].clone())
            .map_err(|e| format!("EDICT_SCHEMA_ERROR: {file_label}:1[1] shard map invalid: {e}"))?
    } else {
        BTreeMap::new()
    };
    Ok(Metadata { schema, shards })
}

pub(crate) fn parse_str(arr: &[Value], idx: usize, loc: &str) -> Result<String, String> {
    arr.get(idx)
        .and_then(Value::as_str)
        .map(String::from)
        .ok_or_else(|| format!("EDICT_SCHEMA_ERROR: {loc}[{idx}] must be string"))
}

pub(crate) fn parse_str_vec(arr: &[Value], idx: usize, loc: &str) -> Result<Vec<String>, String> {
    let list = arr
        .get(idx)
        .and_then(Value::as_array)
        .ok_or_else(|| format!("EDICT_SCHEMA_ERROR: {loc}[{idx}] must be string[]"))?;
    if list.is_empty() {
        return Err(format!(
            "EDICT_SCHEMA_ERROR: {loc}[{idx}] must be non-empty"
        ));
    }
    let mut out = Vec::with_capacity(list.len());
    for (i, v) in list.iter().enumerate() {
        let s = v.as_str().filter(|s| !s.is_empty()).ok_or_else(|| {
            format!("EDICT_SCHEMA_ERROR: {loc}[{idx}][{i}] must be non-empty string")
        })?;
        out.push(s.to_string());
    }
    Ok(out)
}

fn validate_local_schema(loc: &CanonLocation, schema: &str) -> Result<(), String> {
    if !schema.starts_with('.') {
        return Ok(());
    }
    let schema_path = loc.dir.join(schema);
    let canon_schema = fs::canonicalize(&schema_path).map_err(|_| {
        format!(
            "EDICT_SCHEMA_ERROR: referenced local schema {} not found",
            schema_path.display()
        )
    })?;
    if !canon_schema.is_file() {
        return Err(format!(
            "EDICT_SCHEMA_ERROR: referenced local schema {} is not a file",
            schema_path.display()
        ));
    }
    if let Ok(canon_base) = fs::canonicalize(&loc.dir) {
        let bound_root = if loc.root_file == "data.jsonl" {
            canon_base.parent().unwrap_or(&canon_base)
        } else {
            canon_base.as_path()
        };
        if !canon_schema.starts_with(bound_root) {
            return Err(format!(
                "EDICT_SCHEMA_ERROR: schema path '{schema}' escapes project root"
            ));
        }
    }
    Ok(())
}

impl EdictStore {
    pub fn empty_builtin(root_file: &str) -> Self {
        Self {
            meta: Metadata {
                schema: "builtin:v0".to_string(),
                shards: BTreeMap::new(),
            },
            root_file: root_file.to_string(),
            laws: Vec::new(),
            gates: Vec::new(),
            tools: Vec::new(),
            upstreams: Vec::new(),
            ratchets: Vec::new(),
            decisions: Vec::new(),
            raw_lines: Vec::new(),
        }
    }

    pub fn load_or_empty(target: &Path) -> Result<Self, String> {
        let loc = CanonLocation::from_path(target);
        if !loc.exists {
            return Ok(Self::empty_builtin(&loc.root_file));
        }
        Self::load_location(&loc)
    }

    pub fn load_location(loc: &CanonLocation) -> Result<Self, String> {
        let data_path = loc.root_path();
        let raw = fs::read_to_string(&data_path)
            .map_err(|e| format!("EDICT_IO_ERROR: cannot read {}: {e}", data_path.display()))?;
        let mut lines = raw
            .lines()
            .enumerate()
            .filter(|(_, l)| !l.trim().is_empty());
        let (_, first_line) = lines
            .next()
            .ok_or_else(|| format!("EDICT_SCHEMA_ERROR: {} is empty", data_path.display()))?;
        let first_val: Value = serde_json::from_str(first_line)
            .map_err(|e| format!("EDICT_SCHEMA_ERROR: {}:1 invalid JSON: {e}", loc.root_file))?;
        let meta = parse_meta_line(&first_val, &loc.root_file)?;
        validate_local_schema(loc, &meta.schema)?;

        let mut store = EdictStore::empty_builtin(&loc.root_file);
        store.meta = meta.clone();
        for (idx, line) in lines {
            store.ingest_line(&loc.root_file, idx + 1, line)?;
        }
        for shard_ref in meta.shards.values() {
            for rel in shard_ref.files() {
                let p = safe_shard_path(&loc.dir, rel)?;
                let content = fs::read_to_string(&p).map_err(|e| {
                    format!("EDICT_IO_ERROR: cannot read shard {}: {e}", p.display())
                })?;
                for (idx, line) in content.lines().enumerate() {
                    if !line.trim().is_empty() {
                        store.ingest_line(rel, idx + 1, line)?;
                    }
                }
            }
        }
        Ok(store)
    }

    pub(crate) fn ingest_line(
        &mut self,
        file: &str,
        line_no: usize,
        line: &str,
    ) -> Result<(), String> {
        let loc = format!("{file}:{line_no}");
        let val: Value = serde_json::from_str(line)
            .map_err(|e| format!("EDICT_SCHEMA_ERROR: {loc} invalid JSON: {e}"))?;
        let arr = val
            .as_array()
            .ok_or_else(|| format!("EDICT_SCHEMA_ERROR: {loc} must be a JSON array"))?;
        if arr.len() < 3 {
            return Err(format!("EDICT_SCHEMA_ERROR: {loc} too few columns"));
        }
        let toggle = arr[0].as_i64().ok_or_else(|| {
            format!("EDICT_SCHEMA_ERROR: {loc}[0] toggle must be integer (0=off)")
        })?;
        let kind = parse_str(arr, 1, &loc)?;

        match kind.as_str() {
            "law" => {
                if arr.len() != 9 {
                    return Err(format!("EDICT_SCHEMA_ERROR: {loc} law requires 9 columns"));
                }
                let mode = match parse_str(arr, 3, &loc)?.as_str() {
                    "gate" => LawMode::Gate,
                    "advisory" => LawMode::Advisory,
                    other => {
                        return Err(format!(
                            "EDICT_SCHEMA_ERROR: {loc}[3] invalid law mode '{other}'"
                        ));
                    }
                };
                self.laws.push(LawRow {
                    toggle,
                    id: parse_str(arr, 2, &loc)?,
                    mode,
                    include: parse_str(arr, 4, &loc)?,
                    exclude: parse_str(arr, 5, &loc)?,
                    pattern: parse_str(arr, 6, &loc)?,
                    title: parse_str(arr, 7, &loc)?,
                    spec: parse_str(arr, 8, &loc)?,
                    source_file: file.to_string(),
                });
            }
            "gate" => {
                if arr.len() != 5 {
                    return Err(format!("EDICT_SCHEMA_ERROR: {loc} gate requires 5 columns"));
                }
                let timeout_sec = arr[4]
                    .as_u64()
                    .filter(|&t| t >= 1)
                    .ok_or_else(|| format!("EDICT_SCHEMA_ERROR: {loc}[4] timeout must be >= 1"))?;
                self.gates.push(GateRow {
                    toggle,
                    id: parse_str(arr, 2, &loc)?,
                    cmd: parse_str_vec(arr, 3, &loc)?,
                    timeout_sec,
                    source_file: file.to_string(),
                });
            }
            "tool" => {
                if arr.len() != 6 {
                    return Err(format!("EDICT_SCHEMA_ERROR: {loc} tool requires 6 columns"));
                }
                let params: BTreeMap<String, String> = serde_json::from_value(arr[4].clone())
                    .map_err(|e| format!("EDICT_SCHEMA_ERROR: {loc}[4] params invalid: {e}"))?;
                self.tools.push(ToolRow {
                    toggle,
                    name: parse_str(arr, 2, &loc)?,
                    description: parse_str(arr, 3, &loc)?,
                    params,
                    cmd: parse_str_vec(arr, 5, &loc)?,
                    source_file: file.to_string(),
                });
            }
            "upstream" => {
                if arr.len() != 6 {
                    return Err(format!(
                        "EDICT_SCHEMA_ERROR: {loc} upstream requires 6 columns"
                    ));
                }
                self.upstreams.push(UpstreamRow {
                    toggle,
                    id: parse_str(arr, 2, &loc)?,
                    description: parse_str(arr, 3, &loc)?,
                    cmd: parse_str_vec(arr, 4, &loc)?,
                    allow: parse_str_vec(arr, 5, &loc)?,
                    source_file: file.to_string(),
                });
            }
            "ratchet" => {
                if arr.len() != 5 {
                    return Err(format!(
                        "EDICT_SCHEMA_ERROR: {loc} ratchet requires 5 columns"
                    ));
                }
                let max = arr[4]
                    .as_u64()
                    .ok_or_else(|| format!("EDICT_SCHEMA_ERROR: {loc}[4] max must be uint"))?;
                self.ratchets.push(RatchetRow {
                    toggle,
                    kind: parse_str(arr, 2, &loc)?,
                    file: parse_str(arr, 3, &loc)?,
                    max,
                    source_file: file.to_string(),
                });
            }
            "decision" => {
                if arr.len() != 7 {
                    return Err(format!(
                        "EDICT_SCHEMA_ERROR: {loc} decision requires 7 columns"
                    ));
                }
                let seq = arr[2]
                    .as_u64()
                    .filter(|&s| s >= 1)
                    .ok_or_else(|| format!("EDICT_SCHEMA_ERROR: {loc}[2] seq must be >= 1"))?;
                self.decisions.push(DecisionRow {
                    toggle,
                    seq,
                    summary: parse_str(arr, 3, &loc)?,
                    reason: parse_str(arr, 4, &loc)?,
                    tradeoffs: parse_str(arr, 5, &loc)?,
                    ts: parse_str(arr, 6, &loc)?,
                    source_file: file.to_string(),
                });
            }
            other => {
                return Err(format!(
                    "EDICT_SCHEMA_ERROR: {loc} unknown row kind '{other}'"
                ));
            }
        }

        self.raw_lines.push((file.to_string(), line_no, val));
        Ok(())
    }

    pub fn validate_and_force_disabled_row(line: &str) -> Result<String, String> {
        let trimmed = line.trim();
        let mut val: Value = serde_json::from_str(trimmed)
            .map_err(|e| format!("Invalid JSONL row '{trimmed}': {e}"))?;
        let arr = val
            .as_array_mut()
            .ok_or_else(|| "Row must be a JSON array".to_string())?;
        if arr.is_empty() {
            return Err("Row array must not be empty".to_string());
        }
        arr[0] = Value::from(0);
        let normalized =
            serde_json::to_string(&val).map_err(|e| format!("Failed to serialize row: {e}"))?;
        let mut scratch = EdictStore::empty_builtin(".edict.jsonl");
        scratch.ingest_line("staged", 1, &normalized)?;
        Ok(normalized)
    }

    pub fn validate_row_raw(line: &str) -> Result<String, String> {
        let trimmed = line.trim();
        let mut scratch = EdictStore::empty_builtin(".edict.jsonl");
        scratch.ingest_line("staged", 1, trimmed)?;
        Ok(trimmed.to_string())
    }
}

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

pub(crate) fn edict_dirty(project: &Path, canon_target: &Path) -> bool {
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
            ["edict-mcp", "--ci"]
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

pub(crate) fn build_edict_payload(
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
