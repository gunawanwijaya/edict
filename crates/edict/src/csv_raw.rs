use crate::model::DEFAULT_MAX_LOOPS;
use crate::store::{GraphStore, NodeKind};
use crate::validate::{BareOps, op_equal, op_within};
use crate::vec::format_int_vec;
use alloc::borrow::Cow;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CsvErr {
    pub line: usize,
    pub code: &'static str,
}

impl fmt::Display for CsvErr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.code)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CsvArg {
    Text(String),
    Int(i64),
    Bounds(i64, i64),
}

impl Default for CsvArg {
    fn default() -> Self {
        Self::Text(String::new())
    }
}

impl CsvArg {
    pub fn format_raw(&self) -> String {
        match self {
            Self::Text(s) => s.clone(),
            Self::Int(n) => n.to_string(),
            Self::Bounds(lo, hi) => format!("{lo}..{hi}"),
        }
    }
}

impl BareOps<str> for CsvArg {
    fn eq_check(&self, user: &str) -> Result<bool, &'static str> {
        match self {
            Self::Text(s) => Ok(op_equal(s.as_str(), user)),
            Self::Int(n) => Ok(op_equal(
                n,
                &user.parse::<i64>().map_err(|_| "E_INT_PARSE")?,
            )),
            Self::Bounds(_, _) => Err("E_EQ_ON_BOUNDS"),
        }
    }

    fn within_check(&self, user: &str) -> Result<bool, &'static str> {
        match self {
            Self::Bounds(lo, hi) => {
                op_within(lo, hi, &user.parse::<i64>().map_err(|_| "E_INT_PARSE")?)
            }
            _ => Err("E_WITHIN_NEEDS_BOUNDS"),
        }
    }
}

pub fn parse_arg(s: &str) -> Result<CsvArg, &'static str> {
    if let Some((lo, hi)) = s.split_once("..") {
        Ok(CsvArg::Bounds(
            lo.parse().map_err(|_| "E_CSV_BOUNDS")?,
            hi.parse().map_err(|_| "E_CSV_BOUNDS")?,
        ))
    } else if let Ok(n) = s.parse::<i64>() {
        Ok(CsvArg::Int(n))
    } else {
        Ok(CsvArg::Text(String::from(s)))
    }
}

pub fn unquote(s: &str) -> &str {
    s.strip_prefix('"')
        .and_then(|r| r.strip_suffix('"'))
        .unwrap_or(s)
}

pub fn parse_fact_line(line: &str) -> Option<(&str, Cow<'_, str>)> {
    let (id, val) = line.split_once(',')?;
    let id = id.trim();
    if id.is_empty() {
        return None;
    }
    let v = val.trim();
    let parsed = match v.strip_prefix('"').and_then(|r| r.strip_suffix('"')) {
        Some(inner) if inner.contains("\"\"") => Cow::Owned(inner.replace("\"\"", "\"")),
        Some(inner) => Cow::Borrowed(inner),
        None => Cow::Borrowed(v),
    };
    Some((id, parsed))
}

pub fn split_csv_row(line: &str) -> Result<Vec<String>, &'static str> {
    let (mut cols, mut cur) = (Vec::new(), String::new());
    let mut chars = line.chars().peekable();
    let (mut in_q, mut start, mut closed_q) = (false, true, false);
    while let Some(ch) = chars.next() {
        if in_q {
            if ch == '"' && chars.peek() == Some(&'"') {
                chars.next();
                cur.push('"');
            } else if ch == '"' {
                in_q = false;
                closed_q = true;
            } else {
                cur.push(ch);
            }
        } else if closed_q {
            match ch {
                ',' => {
                    cols.push(core::mem::take(&mut cur));
                    start = true;
                    closed_q = false;
                }
                ' ' | '\t' => {}
                _ => return Err("E_CSV_QUOTE_SYNTAX"),
            }
        } else if start && ch == '"' {
            in_q = true;
            start = false;
        } else if start && (ch == ' ' || ch == '\t') {
        } else if ch == ',' {
            cols.push(String::from(cur.trim_end()));
            cur.clear();
            start = true;
        } else {
            cur.push(ch);
            start = false;
        }
    }
    if in_q {
        return Err("E_CSV_UNCLOSED_QUOTE");
    }
    cols.push(if closed_q {
        cur
    } else {
        String::from(cur.trim_end())
    });
    Ok(cols)
}

fn csv_escape(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        String::from(s)
    }
}

pub fn format_csv<S: GraphStore<CsvArg>>(store: &S) -> String {
    let mut out = String::from("kind,id,on,op,args,edges,meta,vec,ts,decision\n");
    for r in store.nodes() {
        let args = if r.kind == NodeKind::State {
            r.guards.join("|")
        } else {
            r.args.format_raw()
        };
        let edges: Vec<String> = r
            .edges
            .iter()
            .map(|e| format!("{}{}:{}", if e.enabled { "" } else { "~" }, e.rel, e.target))
            .collect();
        let mut meta = Vec::new();
        if r.max_loops != DEFAULT_MAX_LOOPS {
            meta.push(format!("max_loops={}", r.max_loops));
        }
        if !r.read_only {
            meta.push(String::from("ro=0"));
        }
        if r.is_start {
            meta.push(String::from("start=1"));
        }
        let ts_s = if r.ts == 0 {
            String::new()
        } else {
            r.ts.to_string()
        };
        out.push_str(&format!(
            "{},{},{},{},{},{},{},{},{},{}\n",
            r.kind.as_str(),
            csv_escape(&r.id),
            u8::from(r.enabled),
            csv_escape(&r.op),
            csv_escape(&args),
            csv_escape(&edges.join("|")),
            csv_escape(&meta.join(";")),
            csv_escape(&format_int_vec(&r.vec)),
            ts_s,
            csv_escape(&r.decision),
        ));
    }
    out
}
