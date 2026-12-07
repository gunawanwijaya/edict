// crates/edict/src/csv.rs
use crate::traits::ByteParser;
use crate::types::Law;
use crate::validate::{BareOps, op_equal, op_within};
use alloc::string::String;
use alloc::vec::Vec;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CsvArg {
    Text(String),
    Int(i64),
    Bounds(i64, i64),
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

pub struct CsvParser;

impl ByteParser<CsvArg> for CsvParser {
    type Error = &'static str;

    fn parse_bytes(&self, raw: &[u8]) -> Result<Vec<Law<CsvArg>>, Self::Error> {
        let raw = raw.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(raw);
        let text = core::str::from_utf8(raw).map_err(|_| "E_CSV_UTF8")?;
        let mut out = Vec::new();

        for (idx, line) in text.lines().enumerate() {
            let line = line.trim_end_matches('\r').trim();
            if line.is_empty() || line.starts_with('#') || (idx == 0 && line == "id,on,op,args") {
                continue;
            }
            let mut cols = line.splitn(4, ',');
            let id = String::from(cols.next().ok_or("E_CSV_ID")?.trim());
            let on = cols
                .next()
                .ok_or("E_CSV_ON")?
                .trim()
                .parse::<u8>()
                .map_err(|_| "E_CSV_ON")?;
            let op = String::from(cols.next().ok_or("E_CSV_OP")?.trim());
            let arg_s = unquote(cols.next().ok_or("E_CSV_ARGS")?.trim());

            let args = if let Some((lo, hi)) = arg_s.split_once("..") {
                CsvArg::Bounds(
                    lo.parse().map_err(|_| "E_CSV_BOUNDS")?,
                    hi.parse().map_err(|_| "E_CSV_BOUNDS")?,
                )
            } else if let Ok(n) = arg_s.parse::<i64>() {
                CsvArg::Int(n)
            } else {
                CsvArg::Text(String::from(arg_s))
            };
            out.push(Law { id, on, op, args });
        }
        Ok(out)
    }
}
