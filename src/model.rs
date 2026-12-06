use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Component, Path, PathBuf};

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
    pub laws: Vec<LawRow>,
    pub gates: Vec<GateRow>,
    pub tools: Vec<ToolRow>,
    pub upstreams: Vec<UpstreamRow>,
    pub ratchets: Vec<RatchetRow>,
    pub decisions: Vec<DecisionRow>,
    pub raw_lines: Vec<(String, usize, Value)>,
}

fn safe_shard_path(edict_dir: &Path, rel: &str) -> Result<PathBuf, String> {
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
    Ok(edict_dir.join(p))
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

fn parse_str(arr: &[Value], idx: usize, loc: &str) -> Result<String, String> {
    arr.get(idx)
        .and_then(Value::as_str)
        .map(String::from)
        .ok_or_else(|| format!("EDICT_SCHEMA_ERROR: {loc}[{idx}] must be string"))
}

fn parse_str_vec(arr: &[Value], idx: usize, loc: &str) -> Result<Vec<String>, String> {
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

impl EdictStore {
    pub fn load(edict_dir: &Path) -> Result<Self, String> {
        let data_path = edict_dir.join("data.jsonl");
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
            .map_err(|e| format!("EDICT_SCHEMA_ERROR: data.jsonl:1 invalid JSON: {e}"))?;
        let meta = parse_meta_line(&first_val, "data.jsonl")?;

        if meta.schema.starts_with('.') {
            let schema_path = edict_dir.join(&meta.schema);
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
            if let Ok(canon_edict) = fs::canonicalize(edict_dir)
                && let Some(project_root) = canon_edict.parent()
                && !canon_schema.starts_with(project_root)
            {
                return Err(format!(
                    "EDICT_SCHEMA_ERROR: schema path '{}' escapes project root",
                    meta.schema
                ));
            }
        }

        let mut store = EdictStore {
            meta: meta.clone(),
            laws: Vec::new(),
            gates: Vec::new(),
            tools: Vec::new(),
            upstreams: Vec::new(),
            ratchets: Vec::new(),
            decisions: Vec::new(),
            raw_lines: Vec::new(),
        };

        for (idx, line) in lines {
            store.ingest_line("data.jsonl", idx + 1, line)?;
        }

        for shard_ref in meta.shards.values() {
            for rel in shard_ref.files() {
                let p = safe_shard_path(edict_dir, rel)?;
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

    fn ingest_line(&mut self, file: &str, line_no: usize, line: &str) -> Result<(), String> {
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
}
