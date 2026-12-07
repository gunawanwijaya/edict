mod canon_loc;
mod ingest;
mod loader;

pub(crate) use loader::{parse_str, parse_str_vec};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::PathBuf;

pub const BUILTIN_SCHEMA_V0: &str = include_str!("../schemas/v0.json");

#[derive(Debug, Clone)]
pub struct CanonLocation {
    pub dir: PathBuf,
    pub root_file: String,
    pub exists: bool,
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

    pub fn load_or_empty(target: &std::path::Path) -> Result<Self, String> {
        let loc = CanonLocation::from_path(target);
        if !loc.exists {
            return Ok(Self::empty_builtin(&loc.root_file));
        }
        Self::load_location(&loc)
    }

    #[cfg(test)]
    pub fn load(target: &std::path::Path) -> Result<Self, String> {
        Self::load_location(&CanonLocation::from_path(target))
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
