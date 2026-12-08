use crate::traits::ByteParser;
use crate::types::{Edge, Law, NodeExt};
use crate::validate::{BareOps, op_equal, op_within};
use crate::vec::parse_int_vec;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CsvArg {
    Text(String),
    Int(i64),
    Bounds(i64, i64),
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
            Self::Int(n) => {
                let actual = user.parse::<i64>().map_err(|_| "E_INT_PARSE")?;
                Ok(op_equal(n, &actual))
            }
            Self::Bounds(_, _) => Err("E_EQ_ON_BOUNDS"),
        }
    }

    fn within_check(&self, user: &str) -> Result<bool, &'static str> {
        match self {
            Self::Bounds(lo, hi) => {
                let actual = user.parse::<i64>().map_err(|_| "E_INT_PARSE")?;
                op_within(lo, hi, &actual)
            }
            _ => Err("E_WITHIN_NEEDS_BOUNDS"),
        }
    }
}

pub fn unquote(s: &str) -> &str {
    s.strip_prefix('"')
        .and_then(|r| r.strip_suffix('"'))
        .unwrap_or(s)
}

pub fn parse_fact_line(line: &str) -> Option<(&str, &str)> {
    let (id, val) = line.split_once(',')?;
    let id = id.trim();
    if id.is_empty() {
        return None;
    }
    Some((id, unquote(val.trim())))
}

pub fn parse_edges(raw: &str) -> Vec<Edge> {
    let s = raw.trim();
    if s.is_empty() {
        return Vec::new();
    }
    s.split('|')
        .filter_map(|item| {
            let item = item.trim();
            if item.is_empty() {
                return None;
            }
            let (rel, target) = item.split_once(':').unwrap_or(("", item));
            Some(Edge {
                rel: String::from(rel.trim()),
                target: String::from(target.trim()),
            })
        })
        .collect()
}

fn parse_arg(arg_s: &str) -> Result<CsvArg, &'static str> {
    if let Some((lo, hi)) = arg_s.split_once("..") {
        Ok(CsvArg::Bounds(
            lo.parse().map_err(|_| "E_CSV_BOUNDS")?,
            hi.parse().map_err(|_| "E_CSV_BOUNDS")?,
        ))
    } else if let Ok(n) = arg_s.parse::<i64>() {
        Ok(CsvArg::Int(n))
    } else {
        Ok(CsvArg::Text(String::from(arg_s)))
    }
}

pub struct CsvParser;

impl ByteParser<CsvArg, ()> for CsvParser {
    type Error = &'static str;

    fn parse_bytes(&self, raw: &[u8]) -> Result<Vec<Law<CsvArg, ()>>, Self::Error> {
        let graph_rows = CsvGraphParser.parse_bytes(raw)?;
        Ok(graph_rows
            .into_iter()
            .map(|l| Law::bare(l.id, l.on, l.op, l.args))
            .collect())
    }
}

/// Parses 4-to-6 column CSV: `id,on,op,args[,edges[,vec]]`.
pub struct CsvGraphParser;

impl ByteParser<CsvArg, NodeExt<()>> for CsvGraphParser {
    type Error = &'static str;

    fn parse_bytes(&self, raw: &[u8]) -> Result<Vec<Law<CsvArg, NodeExt<()>>>, Self::Error> {
        let raw = raw.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(raw);
        let text = core::str::from_utf8(raw).map_err(|_| "E_CSV_UTF8")?;
        let mut out = Vec::new();

        for (idx, line) in text.lines().enumerate() {
            let line = line.trim_end_matches('\r').trim();
            if line.is_empty()
                || line.starts_with('#')
                || (idx == 0 && line.starts_with("id,on,op,args"))
            {
                continue;
            }
            let mut cols = line.splitn(6, ',');
            let id = String::from(cols.next().ok_or("E_CSV_ID")?.trim());
            let on = cols
                .next()
                .ok_or("E_CSV_ON")?
                .trim()
                .parse::<u8>()
                .map_err(|_| "E_CSV_ON")?;
            let op = String::from(cols.next().ok_or("E_CSV_OP")?.trim());
            let args = parse_arg(unquote(cols.next().ok_or("E_CSV_ARGS")?.trim()))?;
            let edges = cols
                .next()
                .map(|c| parse_edges(unquote(c)))
                .unwrap_or_default();
            let vec = match cols.next() {
                Some(c) => parse_int_vec(unquote(c))?,
                None => Default::default(),
            };
            out.push(Law::with_ext(
                id,
                on,
                op,
                args,
                NodeExt {
                    edges,
                    vec,
                    meta: (),
                },
            ));
        }
        Ok(out)
    }
}
