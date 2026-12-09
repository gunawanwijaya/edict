pub use crate::csv_raw::{
    CsvArg, CsvErr, format_csv, parse_arg, parse_fact_line, split_csv_row, unquote,
};
use crate::model::DEFAULT_MAX_LOOPS;
use crate::store::{Edge, MemStore, NodeKind, NodeRow};
use crate::vec::{IntVec, parse_int_vec};
use alloc::string::String;
use alloc::vec::Vec;

#[derive(Default)]
struct ColMap {
    kind: Option<usize>,
    id: Option<usize>,
    on: Option<usize>,
    op: Option<usize>,
    args: Option<usize>,
    edges: Option<usize>,
    meta: Option<usize>,
    vec: Option<usize>,
    ts: Option<usize>,
    decision: Option<usize>,
    width: usize,
}

impl ColMap {
    fn from_header(cols: &[String], line: usize) -> Result<Self, CsvErr> {
        let mut m = Self {
            width: cols.len(),
            ..Self::default()
        };
        for (i, raw) in cols.iter().enumerate() {
            let slot = match raw.trim() {
                "kind" => &mut m.kind,
                "id" => &mut m.id,
                "on" => &mut m.on,
                "op" | "op_or_action" => &mut m.op,
                "args" | "args_or_guards" => &mut m.args,
                "edges" | "transitions" => &mut m.edges,
                "meta" => &mut m.meta,
                "vec" => &mut m.vec,
                "ts" => &mut m.ts,
                "decision" => &mut m.decision,
                _ => {
                    return Err(CsvErr {
                        line,
                        code: "E_CSV_UNKNOWN_COL",
                    });
                }
            };
            if slot.replace(i).is_some() {
                return Err(CsvErr {
                    line,
                    code: "E_CSV_DUP_COL",
                });
            }
        }
        if m.id.is_none() || m.op.is_none() {
            return Err(CsvErr {
                line,
                code: "E_CSV_MISSING_REQUIRED_COL",
            });
        }
        Ok(m)
    }

    fn cell<'a>(&self, cols: &'a [String], idx: Option<usize>) -> &'a str {
        idx.and_then(|i| cols.get(i)).map_or("", |s| s.trim())
    }
}

fn parse_edges(raw: &str, line: usize) -> Result<Vec<Edge>, CsvErr> {
    let mut out = Vec::new();
    for item in raw.split('|').map(str::trim).filter(|s| !s.is_empty()) {
        let (enabled, body) = match item.strip_prefix('~') {
            Some(r) => (false, r.trim()),
            None => (true, item),
        };
        let (rel, tgt) = body.split_once(':').ok_or(CsvErr {
            line,
            code: "E_CSV_EDGE",
        })?;
        let (rel, tgt) = (rel.trim(), tgt.trim());
        if rel.is_empty() || tgt.is_empty() {
            return Err(CsvErr {
                line,
                code: "E_CSV_EDGE",
            });
        }
        out.push(Edge {
            rel: String::from(rel),
            target: String::from(tgt),
            enabled,
        });
    }
    Ok(out)
}

fn parse_bool(s: &str) -> Option<bool> {
    match s {
        "1" | "true" => Some(true),
        "0" | "false" => Some(false),
        _ => None,
    }
}

fn apply_meta(
    raw: &str,
    line: usize,
    ro: &mut bool,
    loops: &mut u16,
    start: &mut bool,
) -> Result<(), CsvErr> {
    for pair in raw.split(';').map(str::trim).filter(|s| !s.is_empty()) {
        let (k, v) = pair.split_once('=').ok_or(CsvErr {
            line,
            code: "E_META_PAIR",
        })?;
        let val = v.trim();
        match k.trim() {
            "max_loops" | "loops" => {
                *loops = val.parse().map_err(|_| CsvErr {
                    line,
                    code: "E_META_LOOPS",
                })?
            }
            "read_only" | "ro" => {
                *ro = parse_bool(val).ok_or(CsvErr {
                    line,
                    code: "E_META_RO",
                })?
            }
            "start" => {
                *start = parse_bool(val).ok_or(CsvErr {
                    line,
                    code: "E_META_START",
                })?
            }
            _ => {
                return Err(CsvErr {
                    line,
                    code: "E_META_KEY",
                });
            }
        }
    }
    Ok(())
}

fn parse_payload(
    kind: NodeKind,
    raw_args: &str,
    line: usize,
) -> Result<(CsvArg, Vec<String>), CsvErr> {
    if kind == NodeKind::State {
        let gs = raw_args
            .split('|')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect();
        Ok((CsvArg::default(), gs))
    } else {
        let arg = parse_arg(raw_args).map_err(|code| CsvErr { line, code })?;
        Ok((arg, Vec::new()))
    }
}

fn parse_row(cols: &[String], map: &ColMap, line: usize) -> Result<NodeRow<CsvArg>, CsvErr> {
    if cols.len() != map.width {
        return Err(CsvErr {
            line,
            code: "E_CSV_ARITY",
        });
    }
    let kind = match map.cell(cols, map.kind) {
        "" => NodeKind::Guard,
        k => NodeKind::parse(k).ok_or(CsvErr {
            line,
            code: "E_CSV_KIND",
        })?,
    };
    let id = map.cell(cols, map.id);
    if id.is_empty() {
        return Err(CsvErr {
            line,
            code: "E_CSV_ID",
        });
    }
    let enabled = match map.cell(cols, map.on) {
        "" | "1" => kind != NodeKind::History,
        "0" => false,
        _ => {
            return Err(CsvErr {
                line,
                code: "E_CSV_ON",
            });
        }
    };
    let op = map.cell(cols, map.op);
    if kind == NodeKind::Guard && op.is_empty() {
        return Err(CsvErr {
            line,
            code: "E_CSV_OP",
        });
    }
    let (args, guards) = parse_payload(kind, map.cell(cols, map.args), line)?;
    let (mut read_only, mut max_loops, mut is_start) = (true, DEFAULT_MAX_LOOPS, false);
    apply_meta(
        map.cell(cols, map.meta),
        line,
        &mut read_only,
        &mut max_loops,
        &mut is_start,
    )?;
    let vec = match map.cell(cols, map.vec) {
        "" => IntVec::Empty,
        v => parse_int_vec(v).map_err(|code| CsvErr { line, code })?,
    };
    let ts = match map.cell(cols, map.ts) {
        "" => 0,
        t => t.parse::<u64>().map_err(|_| CsvErr {
            line,
            code: "E_CSV_TS",
        })?,
    };
    Ok(NodeRow {
        kind,
        id: String::from(id),
        enabled,
        op: String::from(op),
        args,
        guards,
        edges: parse_edges(map.cell(cols, map.edges), line)?,
        read_only,
        max_loops,
        is_start,
        vec,
        ts,
        decision: String::from(map.cell(cols, map.decision)),
    })
}

pub fn parse_rows_csv(raw: &[u8]) -> Result<Vec<NodeRow<CsvArg>>, CsvErr> {
    let raw = raw.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(raw);
    let text = core::str::from_utf8(raw).map_err(|_| CsvErr {
        line: 1,
        code: "E_CSV_UTF8",
    })?;
    let mut map: Option<ColMap> = None;
    let mut rows = Vec::new();
    for (idx, line) in text.lines().enumerate() {
        let line_no = idx + 1;
        let trimmed = line.trim_end_matches('\r').trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let cols = split_csv_row(trimmed).map_err(|code| CsvErr {
            line: line_no,
            code,
        })?;
        if let Some(ref m) = map {
            rows.push(parse_row(&cols, m, line_no)?);
        } else {
            map = Some(ColMap::from_header(&cols, line_no)?);
        }
    }
    if map.is_none() {
        return Err(CsvErr {
            line: 1,
            code: "E_CSV_EMPTY",
        });
    }
    Ok(rows)
}

pub fn parse_csv(raw: &[u8]) -> Result<MemStore<CsvArg>, CsvErr> {
    let rows = parse_rows_csv(raw)?;
    let mut store = MemStore::new();
    store.amend_batch(rows).map_err(|_| CsvErr {
        line: 1,
        code: "E_CSV_AMEND",
    })?;
    Ok(store)
}
