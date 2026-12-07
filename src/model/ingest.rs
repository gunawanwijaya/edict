use super::{
    DecisionRow, EdictStore, GateRow, LawMode, LawRow, RatchetRow, ToolRow, UpstreamRow, parse_str,
    parse_str_vec,
};
use serde_json::Value;
use std::collections::BTreeMap;

impl EdictStore {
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
}
