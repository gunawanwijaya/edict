use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::cmp::Ordering;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum IntVec {
    #[default]
    Empty,
    DenseI8(Vec<i8>),
    SparseI16(Vec<(u16, i16)>),
}

impl IntVec {
    /// Normalizes unsorted `(dim, weight)` pairs by sorting dims and summing duplicates.
    pub fn from_sparse(mut pairs: Vec<(u16, i16)>) -> Self {
        if pairs.is_empty() {
            return Self::Empty;
        }
        pairs.sort_unstable_by_key(|p| p.0);
        let mut merged: Vec<(u16, i16)> = Vec::with_capacity(pairs.len());
        for (dim, w) in pairs {
            if w == 0 {
                continue;
            }
            if let Some(last) = merged.last_mut()
                && last.0 == dim
            {
                last.1 = last.1.saturating_add(w);
                continue;
            }
            merged.push((dim, w));
        }
        merged.retain(|p| p.1 != 0);
        if merged.is_empty() {
            Self::Empty
        } else {
            Self::SparseI16(merged)
        }
    }

    pub fn is_empty(&self) -> bool {
        matches!(self, Self::Empty)
    }
}

/// Deterministic zero-float integer dot product across x86_64, aarch64, and wasm32.
pub fn dot_int(a: &IntVec, b: &IntVec) -> Result<i64, &'static str> {
    match (a, b) {
        (IntVec::DenseI8(x), IntVec::DenseI8(y)) if x.len() == y.len() => Ok(x
            .iter()
            .zip(y.iter())
            .map(|(&u, &v)| i64::from(u) * i64::from(v))
            .sum()),
        (IntVec::SparseI16(x), IntVec::SparseI16(y)) => {
            let (mut i, mut j, mut acc) = (0, 0, 0_i64);
            while i < x.len() && j < y.len() {
                match x[i].0.cmp(&y[j].0) {
                    Ordering::Less => i += 1,
                    Ordering::Greater => j += 1,
                    Ordering::Equal => {
                        acc += i64::from(x[i].1) * i64::from(y[j].1);
                        i += 1;
                        j += 1;
                    }
                }
            }
            Ok(acc)
        }
        _ => Err("E_VEC_MISMATCH"),
    }
}

/// Parses `""` -> Empty, `"3:40|19:-12"` -> SparseI16, or `"12,-4,8"` / `"12|-4|8"` -> DenseI8.
pub fn parse_int_vec(raw: &str) -> Result<IntVec, &'static str> {
    let s = raw.trim();
    if s.is_empty() {
        return Ok(IntVec::Empty);
    }
    if s.contains(':') {
        let mut pairs = Vec::new();
        for tok in s.split('|') {
            let (d, w) = tok.trim().split_once(':').ok_or("E_VEC_SPARSE")?;
            let dim = d.trim().parse::<u16>().map_err(|_| "E_VEC_DIM")?;
            let weight = w.trim().parse::<i16>().map_err(|_| "E_VEC_WEIGHT")?;
            pairs.push((dim, weight));
        }
        Ok(IntVec::from_sparse(pairs))
    } else {
        let sep = if s.contains('|') { '|' } else { ',' };
        let mut dense = Vec::new();
        for tok in s.split(sep) {
            dense.push(tok.trim().parse::<i8>().map_err(|_| "E_VEC_DENSE")?);
        }
        Ok(IntVec::DenseI8(dense))
    }
}

pub fn format_int_vec(v: &IntVec) -> String {
    match v {
        IntVec::Empty => String::new(),
        IntVec::DenseI8(xs) => xs
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("|"),
        IntVec::SparseI16(ps) => ps
            .iter()
            .map(|(d, w)| format!("{d}:{w}"))
            .collect::<Vec<_>>()
            .join("|"),
    }
}

pub fn rank_vecs<'a>(
    query: &IntVec,
    candidates: impl IntoIterator<Item = (&'a str, &'a IntVec)>,
    k: usize,
) -> Result<Vec<(String, i64)>, &'static str> {
    if k == 0 || query.is_empty() {
        return Ok(Vec::new());
    }
    let mut hits = Vec::new();
    for (id, v) in candidates {
        if !v.is_empty() {
            hits.push((String::from(id), dot_int(query, v)?));
        }
    }
    hits.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    hits.truncate(k);
    Ok(hits)
}
