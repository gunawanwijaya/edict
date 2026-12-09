use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Component, Path, PathBuf};

pub const BUILTIN_SCHEMA_V0: &str = include_str!("../schemas/v0.json");

#[derive(Debug, Clone)]
pub struct CanonLocation {
    pub dir: PathBuf,
    pub root_file: String,
    pub exists: bool,
}

fn is_jsonl_path(p: &Path, raw: &str) -> bool {
    p.is_file()
        || raw.ends_with(".jsonl")
        || p.extension().and_then(|s| s.to_str()) == Some("jsonl")
}

fn split_jsonl_loc(p: &Path, default_dir: &Path) -> CanonLocation {
    let dir = p
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(default_dir)
        .to_path_buf();
    let root_file = p
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| ".exert.jsonl".to_string());
    CanonLocation {
        exists: p.is_file(),
        dir,
        root_file,
    }
}

impl CanonLocation {
    pub fn resolve(project: &Path, explicit: Option<&str>) -> Self {
        if let Some(rel) = explicit {
            let candidate = project.join(rel);
            if is_jsonl_path(&candidate, rel) {
                return split_jsonl_loc(&candidate, project);
            }
            return Self {
                exists: candidate.join("data.jsonl").is_file(),
                dir: candidate,
                root_file: "data.jsonl".to_string(),
            };
        }
        for name in [".exert-mcp.jsonl", ".exert.jsonl"] {
            if project.join(name).is_file() {
                return Self {
                    dir: project.to_path_buf(),
                    root_file: name.to_string(),
                    exists: true,
                };
            }
        }
        if project.join(".exert").join("data.jsonl").is_file() {
            return Self {
                dir: project.join(".exert"),
                root_file: "data.jsonl".to_string(),
                exists: true,
            };
        }
        Self {
            dir: project.to_path_buf(),
            root_file: ".exert-mcp.jsonl".to_string(),
            exists: false,
        }
    }
    pub fn from_path(target: &Path) -> Self {
        if is_jsonl_path(target, "") {
            split_jsonl_loc(target, Path::new("."))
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
            project.join(".exert").join("mcp")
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
            Self::One(s) => vec![s.as_str()],
            Self::Many(v) => v.iter().map(String::as_str).collect(),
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
pub struct FactRow {
    pub toggle: i64,
    pub id: String,
    pub min: i64,
    pub max: i64,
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
pub struct ExertStore {
    pub meta: Metadata,
    pub root_file: String,
    pub laws: Vec<LawRow>,
    pub gates: Vec<GateRow>,
    pub tools: Vec<ToolRow>,
    pub upstreams: Vec<UpstreamRow>,
    pub ratchets: Vec<RatchetRow>,
    pub facts: Vec<FactRow>,
    pub decisions: Vec<DecisionRow>,
    pub raw_lines: Vec<(String, usize, Value)>,
}

enum TypedRow {
    Law(LawRow),
    Gate(GateRow),
    Tool(ToolRow),
    Upstream(UpstreamRow),
    Ratchet(RatchetRow),
    Fact(FactRow),
    Decision(DecisionRow),
}

pub fn shard_files(store: &ExertStore) -> Vec<String> {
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

fn schema_err<T>(loc: &str, msg: &str) -> Result<T, String> {
    Err(format!("EXERT_SCHEMA_ERROR: {loc} {msg}"))
}

fn require_cols(arr: &[Value], n: usize, kind: &str, loc: &str) -> Result<(), String> {
    if arr.len() == n {
        Ok(())
    } else {
        schema_err(loc, &format!("{kind} requires {n} columns"))
    }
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
        return Err(format!("EXERT_SCHEMA_ERROR: illegal shard path '{rel}'"));
    }
    Ok(base_dir.join(p))
}

fn parse_meta_line(val: &Value, file_label: &str) -> Result<Metadata, String> {
    let loc = format!("{file_label}:1");
    let arr = val
        .as_array()
        .ok_or_else(|| format!("EXERT_SCHEMA_ERROR: {loc} must be a JSON array"))?;
    if arr.is_empty() || arr.len() > 2 {
        return schema_err(&loc, "metadata must have 1 or 2 items");
    }
    let schema = arr[0]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("EXERT_SCHEMA_ERROR: {loc}[0] must be schema path/URI"))?
        .to_string();
    let shards = if arr.len() == 2 {
        serde_json::from_value(arr[1].clone())
            .map_err(|e| format!("EXERT_SCHEMA_ERROR: {loc}[1] shard map invalid: {e}"))?
    } else {
        BTreeMap::new()
    };
    Ok(Metadata { schema, shards })
}

fn parse_str(arr: &[Value], idx: usize, loc: &str) -> Result<String, String> {
    arr.get(idx)
        .and_then(Value::as_str)
        .map(String::from)
        .ok_or_else(|| format!("EXERT_SCHEMA_ERROR: {loc}[{idx}] must be string"))
}

fn parse_str_vec(arr: &[Value], idx: usize, loc: &str) -> Result<Vec<String>, String> {
    let list = arr
        .get(idx)
        .and_then(Value::as_array)
        .ok_or_else(|| format!("EXERT_SCHEMA_ERROR: {loc}[{idx}] must be string[]"))?;
    if list.is_empty() {
        return schema_err(loc, &format!("[{idx}] must be non-empty"));
    }
    list.iter()
        .enumerate()
        .map(|(i, v)| {
            v.as_str()
                .filter(|s| !s.is_empty())
                .map(String::from)
                .ok_or_else(|| {
                    format!("EXERT_SCHEMA_ERROR: {loc}[{idx}][{i}] must be non-empty string")
                })
        })
        .collect()
}

fn validate_local_schema(loc: &CanonLocation, schema: &str) -> Result<(), String> {
    if !schema.starts_with('.') {
        return Ok(());
    }
    let schema_path = loc.dir.join(schema);
    let canon_schema = fs::canonicalize(&schema_path).map_err(|_| {
        format!(
            "EXERT_SCHEMA_ERROR: referenced local schema {} not found",
            schema_path.display()
        )
    })?;
    if !canon_schema.is_file() {
        return Err(format!(
            "EXERT_SCHEMA_ERROR: referenced local schema {} is not a file",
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
                "EXERT_SCHEMA_ERROR: schema path '{schema}' escapes project root"
            ));
        }
    }
    Ok(())
}

fn parse_law_row(arr: &[Value], toggle: i64, file: &str, loc: &str) -> Result<LawRow, String> {
    require_cols(arr, 9, "law", loc)?;
    let mode = match parse_str(arr, 3, loc)?.as_str() {
        "gate" => LawMode::Gate,
        "advisory" => LawMode::Advisory,
        other => return schema_err(loc, &format!("[3] invalid law mode '{other}'")),
    };
    Ok(LawRow {
        toggle,
        id: parse_str(arr, 2, loc)?,
        mode,
        include: parse_str(arr, 4, loc)?,
        exclude: parse_str(arr, 5, loc)?,
        pattern: parse_str(arr, 6, loc)?,
        title: parse_str(arr, 7, loc)?,
        spec: parse_str(arr, 8, loc)?,
        source_file: file.to_string(),
    })
}

fn parse_five_col_row(
    arr: &[Value],
    toggle: i64,
    kind: &str,
    file: &str,
    loc: &str,
) -> Result<TypedRow, String> {
    require_cols(arr, 5, kind, loc)?;
    let source_file = file.to_string();
    match kind {
        "gate" => {
            let timeout_sec = arr[4]
                .as_u64()
                .filter(|&t| t >= 1)
                .ok_or_else(|| format!("EXERT_SCHEMA_ERROR: {loc}[4] timeout must be >= 1"))?;
            Ok(TypedRow::Gate(GateRow {
                toggle,
                id: parse_str(arr, 2, loc)?,
                cmd: parse_str_vec(arr, 3, loc)?,
                timeout_sec,
                source_file,
            }))
        }
        "ratchet" => Ok(TypedRow::Ratchet(RatchetRow {
            toggle,
            kind: parse_str(arr, 2, loc)?,
            file: parse_str(arr, 3, loc)?,
            max: arr[4]
                .as_u64()
                .ok_or_else(|| format!("EXERT_SCHEMA_ERROR: {loc}[4] max must be uint"))?,
            source_file,
        })),
        _ => {
            let id = parse_str(arr, 2, loc)?;
            if id.is_empty() {
                return schema_err(loc, "[2] id must be non-empty");
            }
            let min = arr[3]
                .as_i64()
                .ok_or_else(|| format!("EXERT_SCHEMA_ERROR: {loc}[3] min must be int"))?;
            let max = arr[4]
                .as_i64()
                .ok_or_else(|| format!("EXERT_SCHEMA_ERROR: {loc}[4] max must be int"))?;
            if min > max {
                return schema_err(loc, "fact min > max");
            }
            Ok(TypedRow::Fact(FactRow {
                toggle,
                id,
                min,
                max,
                source_file,
            }))
        }
    }
}

fn parse_tool_or_upstream(
    arr: &[Value],
    toggle: i64,
    kind: &str,
    file: &str,
    loc: &str,
) -> Result<TypedRow, String> {
    require_cols(arr, 6, kind, loc)?;
    let source_file = file.to_string();
    if kind == "tool" {
        let params = serde_json::from_value(arr[4].clone())
            .map_err(|e| format!("EXERT_SCHEMA_ERROR: {loc}[4] params invalid: {e}"))?;
        Ok(TypedRow::Tool(ToolRow {
            toggle,
            name: parse_str(arr, 2, loc)?,
            description: parse_str(arr, 3, loc)?,
            params,
            cmd: parse_str_vec(arr, 5, loc)?,
            source_file,
        }))
    } else {
        Ok(TypedRow::Upstream(UpstreamRow {
            toggle,
            id: parse_str(arr, 2, loc)?,
            description: parse_str(arr, 3, loc)?,
            cmd: parse_str_vec(arr, 4, loc)?,
            allow: parse_str_vec(arr, 5, loc)?,
            source_file,
        }))
    }
}

fn parse_decision_row(
    arr: &[Value],
    toggle: i64,
    file: &str,
    loc: &str,
) -> Result<DecisionRow, String> {
    require_cols(arr, 7, "decision", loc)?;
    let seq = arr[2]
        .as_u64()
        .filter(|&s| s >= 1)
        .ok_or_else(|| format!("EXERT_SCHEMA_ERROR: {loc}[2] seq must be >= 1"))?;
    Ok(DecisionRow {
        toggle,
        seq,
        summary: parse_str(arr, 3, loc)?,
        reason: parse_str(arr, 4, loc)?,
        tradeoffs: parse_str(arr, 5, loc)?,
        ts: parse_str(arr, 6, loc)?,
        source_file: file.to_string(),
    })
}

fn parse_typed_row(
    arr: &[Value],
    toggle: i64,
    kind: &str,
    file: &str,
    loc: &str,
) -> Result<TypedRow, String> {
    match kind {
        "law" => Ok(TypedRow::Law(parse_law_row(arr, toggle, file, loc)?)),
        "gate" | "ratchet" | "fact" => parse_five_col_row(arr, toggle, kind, file, loc),
        "tool" | "upstream" => parse_tool_or_upstream(arr, toggle, kind, file, loc),
        "decision" => Ok(TypedRow::Decision(parse_decision_row(
            arr, toggle, file, loc,
        )?)),
        other => schema_err(loc, &format!("unknown row kind '{other}'")),
    }
}

impl ExertStore {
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
            facts: Vec::new(),
            decisions: Vec::new(),
            raw_lines: Vec::new(),
        }
    }

    pub fn load_or_empty(target: &Path) -> Result<Self, String> {
        let loc = CanonLocation::from_path(target);
        if loc.exists {
            Self::load_location(&loc)
        } else {
            Ok(Self::empty_builtin(&loc.root_file))
        }
    }

    pub fn load_location(loc: &CanonLocation) -> Result<Self, String> {
        let data_path = loc.root_path();
        let raw = fs::read_to_string(&data_path)
            .map_err(|e| format!("EXERT_IO_ERROR: cannot read {}: {e}", data_path.display()))?;
        let mut lines = raw
            .lines()
            .enumerate()
            .filter(|(_, l)| !l.trim().is_empty());
        let (_, first_line) = lines
            .next()
            .ok_or_else(|| format!("EXERT_SCHEMA_ERROR: {} is empty", data_path.display()))?;
        let first_val: Value = serde_json::from_str(first_line)
            .map_err(|e| format!("EXERT_SCHEMA_ERROR: {}:1 invalid JSON: {e}", loc.root_file))?;
        let meta = parse_meta_line(&first_val, &loc.root_file)?;
        validate_local_schema(loc, &meta.schema)?;

        let mut store = Self::empty_builtin(&loc.root_file);
        store.meta = meta.clone();
        for (idx, line) in lines {
            store.ingest_line(&loc.root_file, idx + 1, line)?;
        }
        for shard_ref in meta.shards.values() {
            for rel in shard_ref.files() {
                let p = safe_shard_path(&loc.dir, rel)?;
                let content = fs::read_to_string(&p).map_err(|e| {
                    format!("EXERT_IO_ERROR: cannot read shard {}: {e}", p.display())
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

    pub fn ingest_line(&mut self, file: &str, line_no: usize, line: &str) -> Result<(), String> {
        let loc = format!("{file}:{line_no}");
        let val: Value = serde_json::from_str(line)
            .map_err(|e| format!("EXERT_SCHEMA_ERROR: {loc} invalid JSON: {e}"))?;
        let arr = val
            .as_array()
            .ok_or_else(|| format!("EXERT_SCHEMA_ERROR: {loc} must be a JSON array"))?;
        if arr.len() < 3 {
            return schema_err(&loc, "too few columns");
        }
        let toggle = arr[0].as_i64().ok_or_else(|| {
            format!("EXERT_SCHEMA_ERROR: {loc}[0] toggle must be integer (0=off)")
        })?;
        let kind = parse_str(arr, 1, &loc)?;
        match parse_typed_row(arr, toggle, &kind, file, &loc)? {
            TypedRow::Law(r) => self.laws.push(r),
            TypedRow::Gate(r) => self.gates.push(r),
            TypedRow::Tool(r) => self.tools.push(r),
            TypedRow::Upstream(r) => self.upstreams.push(r),
            TypedRow::Ratchet(r) => self.ratchets.push(r),
            TypedRow::Fact(r) => self.facts.push(r),
            TypedRow::Decision(r) => self.decisions.push(r),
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
        Self::empty_builtin(".exert.jsonl").ingest_line("staged", 1, &normalized)?;
        Ok(normalized)
    }

    pub fn validate_row_raw(line: &str) -> Result<String, String> {
        let trimmed = line.trim();
        Self::empty_builtin(".exert.jsonl").ingest_line("staged", 1, trimmed)?;
        Ok(trimmed.to_string())
    }
}
