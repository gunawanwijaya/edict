use super::{CanonLocation, EdictStore, Metadata, ShardRef};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Component, Path, PathBuf};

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
}
