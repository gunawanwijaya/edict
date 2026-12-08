use crate::canon::{EdictStore, LawMode, LawRow};
use crate::query::{build_refs_edges, synth_sparse_vec};
use edict::{
    BareOps, Edge, EdictErr, EdictResult, GraphStore, IntVec, LawBook, MemStore, NodeRow,
    Validator, op_within,
};
use regex::Regex;
use std::collections::BTreeMap;

#[derive(Debug, Clone)]
pub struct CanonMeta {
    pub kind: &'static str,
    pub raw_id: String,
    pub source_file: String,
    pub mode: Option<LawMode>,
    pub title: String,
    pub spec: String,
}

#[derive(Debug, Clone)]
pub enum CanonRule {
    Bounds(i64, i64),
    ForbidRegex {
        inc: Regex,
        exc: Option<Regex>,
        pat: Regex,
    },
    Inactive,
}

#[derive(Clone)]
pub enum CanonInput<'a> {
    Count(i64),
    File { rel: &'a str, text: &'a str },
}

#[derive(Debug, Clone)]
pub enum CanonResp {
    Pass,
    RegexHit { line_no: usize, snippet: String },
}

impl From<&CanonInput<'_>> for CanonResp {
    fn from(_: &CanonInput<'_>) -> Self {
        Self::Pass
    }
}

impl BareOps<CanonInput<'_>> for CanonRule {
    fn eq_check(&self, _user: &CanonInput<'_>) -> Result<bool, &'static str> {
        Err("E_EQ_UNSUPPORTED")
    }

    fn within_check(&self, user: &CanonInput<'_>) -> Result<bool, &'static str> {
        match (self, user) {
            (Self::Bounds(lo, hi), CanonInput::Count(n)) => op_within(lo, hi, n),
            _ => Err("E_WITHIN_TYPE"),
        }
    }
}

pub struct CanonBook {
    pub store: MemStore<CanonRule>,
    pub book: LawBook<CanonRule>,
    pub meta: BTreeMap<String, CanonMeta>,
}

impl CanonBook {
    pub fn check(&self, mux: &CanonMux, id: &str, user: &CanonInput<'_>) -> EdictResult<CanonResp> {
        self.book.check(mux, id, user)
    }

    pub fn get_meta(&self, id: &str) -> Option<&CanonMeta> {
        self.meta.get(id)
    }
}

pub fn format_hit_snippet(text: &str, start: usize, end: usize) -> (usize, String) {
    let before = &text[..start];
    let line_start = before.rfind('\n').map_or(0, |i| i + 1);
    let line_no = before.bytes().filter(|&b| b == b'\n').count() + 1;
    let line_end = text[start..].find('\n').map_or(text.len(), |i| start + i);
    let raw_line = text[line_start..line_end].trim_end_matches('\r');
    let col_chars = text[line_start..start].chars().count();
    let col_no = col_chars + 1;
    let matched = &text[start..end];

    let win_start = col_chars.saturating_sub(40);
    let ellipsis = if win_start > 0 { "..." } else { "" };
    let visible_line: String = raw_line.chars().skip(win_start).take(100).collect();
    let pad = " ".repeat(ellipsis.len() + (col_chars - win_start));
    let gw = line_no.to_string().len().max(4);

    let summary = if matched.contains('\n') {
        let matched_lines = matched.bytes().filter(|&b| b == b'\n').count();
        let total_lines = text.lines().count();
        format!(
            "^ col {col_no}: multiline match ({matched_lines} lines matched, file has {total_lines} lines)"
        )
    } else {
        let carets = "^".repeat(matched.chars().count().clamp(1, 40));
        let preview: String = matched.chars().take(48).collect();
        format!("{carets} col {col_no}: matched {preview:?}")
    };

    let snippet = format!(
        "{line_no:>gw$} | {ellipsis}{visible_line}\n{:>gw$} | {pad}{summary}",
        ""
    );
    (line_no, snippet)
}

pub struct CanonMux;

impl Validator<CanonRule, CanonInput<'_>, CanonResp> for CanonMux {
    fn validate(
        &self,
        op: &str,
        args: &CanonRule,
        user: &CanonInput<'_>,
    ) -> EdictResult<CanonResp> {
        match (op, args, user) {
            (
                "law.forbid_regex",
                CanonRule::ForbidRegex { inc, exc, pat },
                CanonInput::File { rel, text },
            ) => {
                if !inc.is_match(rel) || exc.as_ref().is_some_and(|e| e.is_match(rel)) {
                    return Ok(CanonResp::Pass);
                }
                if let Some(m) = pat.find(text) {
                    let (line_no, snippet) = format_hit_snippet(text, m.start(), m.end());
                    return Err(EdictErr {
                        code: 10,
                        err: "E_LAW_REGEX",
                        resp: Some(CanonResp::RegexHit { line_no, snippet }),
                    });
                }
                Ok(CanonResp::Pass)
            }
            ("canon.meta", _, _) => Ok(CanonResp::Pass),
            _ => edict::validate(op, args, user),
        }
    }
}

fn make_row(
    id: String,
    enabled: bool,
    op: &str,
    args: CanonRule,
    edges: Vec<Edge>,
    vec: IntVec,
) -> NodeRow<CanonRule> {
    let mut row = NodeRow::guard(id, op, args);
    row.enabled = enabled;
    row.edges = edges;
    row.vec = vec;
    row
}

fn make_meta(
    kind: &'static str,
    raw_id: &str,
    src: &str,
    mode: Option<LawMode>,
    title: String,
    spec: String,
) -> CanonMeta {
    CanonMeta {
        kind,
        raw_id: raw_id.to_string(),
        source_file: src.to_string(),
        mode,
        title,
        spec,
    }
}

fn compile_law_regex(law: &LawRow) -> Result<CanonRule, String> {
    let err_fn = || {
        format!(
            "LAW_REGEX_INVALID [{}]: check include/exclude/pattern",
            law.id
        )
    };
    let exc = (!law.exclude.is_empty() && law.exclude != "^$")
        .then(|| Regex::new(&law.exclude))
        .transpose()
        .map_err(|_| err_fn())?;
    let inc = Regex::new(&law.include).map_err(|_| err_fn())?;
    let pat = Regex::new(&law.pattern).map_err(|_| err_fn())?;
    Ok(CanonRule::ForbidRegex { inc, exc, pat })
}

pub type RatchetSpec = (String, String, String, u64, String);
pub type CompiledGateBook = (CanonBook, Vec<String>, Vec<String>, Vec<RatchetSpec>);

struct BookBuilder<'a> {
    store: &'a EdictStore,
    known_ids: Vec<(String, String)>,
    file_to_shard: Vec<(String, String)>,
    rows: Vec<NodeRow<CanonRule>>,
    meta: BTreeMap<String, CanonMeta>,
}

impl<'a> BookBuilder<'a> {
    fn new(store: &'a EdictStore) -> Self {
        let mut known_ids = Vec::new();
        for l in &store.laws {
            known_ids.push((format!("law:{}", l.id), l.id.to_ascii_lowercase()));
        }
        for g in &store.gates {
            known_ids.push((format!("gate:{}", g.id), g.id.to_ascii_lowercase()));
        }
        for r in &store.ratchets {
            known_ids.push((
                format!("ratchet:{}:{}", r.file, r.kind),
                r.kind.to_ascii_lowercase(),
            ));
        }
        for f in &store.facts {
            known_ids.push((format!("fact:{}", f.id), f.id.to_ascii_lowercase()));
        }
        Self {
            store,
            known_ids,
            file_to_shard: Vec::new(),
            rows: Vec::new(),
            meta: BTreeMap::new(),
        }
    }

    fn push_node(&mut self, row: NodeRow<CanonRule>, meta: CanonMeta) {
        self.meta.insert(row.id.clone(), meta);
        self.rows.push(row);
    }

    fn refs(&self, self_id: &str, src: &str, text: &str) -> Vec<Edge> {
        build_refs_edges(self_id, src, text, &self.known_ids, &self.file_to_shard)
    }

    fn add_shards(&mut self) {
        for (name, shard_ref) in &self.store.meta.shards {
            let shard_id = format!("shard:{name}");
            let files: Vec<String> = shard_ref
                .files()
                .into_iter()
                .map(|f| f.replace('\\', "/"))
                .collect();
            let mut edges = Vec::new();
            for f in &files {
                self.file_to_shard.push((f.clone(), shard_id.clone()));
                edges.push(Edge {
                    rel: String::from("includes_file"),
                    target: format!("file:{f}"),
                    enabled: true,
                });
            }
            let joined = files.join(", ");
            self.push_node(
                make_row(
                    shard_id,
                    true,
                    "canon.meta",
                    CanonRule::Inactive,
                    edges,
                    synth_sparse_vec(name, &joined),
                ),
                make_meta(
                    "shard",
                    name,
                    &self.store.root_file,
                    None,
                    format!("Shard {name}"),
                    joined,
                ),
            );
        }
    }

    fn add_laws(&mut self, tolerant: bool, errors: &mut Vec<String>) -> Result<(), String> {
        for (idx, law) in self.store.laws.iter().enumerate() {
            let node_id = if tolerant {
                format!("law:{}:{idx}", law.id)
            } else {
                format!("law:{}", law.id)
            };
            let enabled = law.toggle != 0;
            let (op, rule) = if !enabled || law.pattern.is_empty() {
                ("canon.meta", CanonRule::Inactive)
            } else {
                match compile_law_regex(law) {
                    Ok(r) => ("law.forbid_regex", r),
                    Err(msg) if tolerant => {
                        errors.push(msg);
                        continue;
                    }
                    Err(msg) => return Err(msg),
                }
            };
            let body = format!("{} {} {}", law.title, law.spec, law.include);
            let edges = self.refs(&node_id, &law.source_file, &body);
            self.push_node(
                make_row(
                    node_id,
                    enabled,
                    op,
                    rule,
                    edges,
                    synth_sparse_vec(&format!("{} {}", law.id, law.title), &law.spec),
                ),
                make_meta(
                    "law",
                    &law.id,
                    &law.source_file,
                    Some(law.mode.clone()),
                    law.title.clone(),
                    law.spec.clone(),
                ),
            );
        }
        Ok(())
    }

    fn add_bounds_and_gates(&mut self) {
        for (idx, r) in self.store.ratchets.iter().enumerate() {
            let id = format!("ratchet:{}:{}:{idx}", r.file, r.kind);
            let spec = format!("file={} kind={} max={}", r.file, r.kind, r.max);
            let mut edges = self.refs(&id, &r.source_file, &spec);
            edges.push(Edge {
                rel: String::from("tracks_file"),
                target: format!("file:{}", r.file.replace('\\', "/")),
                enabled: true,
            });
            self.push_node(
                make_row(
                    id,
                    r.toggle != 0,
                    "within",
                    CanonRule::Bounds(0, r.max as i64),
                    edges,
                    synth_sparse_vec(&format!("ratchet {} {}", r.kind, r.file), &spec),
                ),
                make_meta(
                    "ratchet",
                    &r.kind,
                    &r.source_file,
                    None,
                    r.file.clone(),
                    spec,
                ),
            );
        }
        for f in &self.store.facts {
            let id = format!("fact:{}", f.id);
            let spec = format!("min={} max={}", f.min, f.max);
            let edges = self.refs(&id, &f.source_file, &spec);
            self.push_node(
                make_row(
                    id,
                    f.toggle != 0,
                    "within",
                    CanonRule::Bounds(f.min, f.max),
                    edges,
                    synth_sparse_vec(&format!("fact {}", f.id), &spec),
                ),
                make_meta(
                    "fact",
                    &f.id,
                    &f.source_file,
                    None,
                    format!("Fact {}", f.id),
                    spec,
                ),
            );
        }
        for g in &self.store.gates {
            let id = format!("gate:{}", g.id);
            let cmd_str = g.cmd.join(" ");
            let edges = self.refs(&id, &g.source_file, &cmd_str);
            self.push_node(
                make_row(
                    id,
                    g.toggle != 0,
                    "canon.meta",
                    CanonRule::Inactive,
                    edges,
                    synth_sparse_vec(&format!("gate {}", g.id), &cmd_str),
                ),
                make_meta(
                    "gate",
                    &g.id,
                    &g.source_file,
                    None,
                    format!("Gate {}", g.id),
                    format!("cmd=`{cmd_str}` timeout={}s", g.timeout_sec),
                ),
            );
        }
    }

    fn finish(self) -> Result<CanonBook, String> {
        let mut store = MemStore::new();
        store
            .amend_batch(self.rows)
            .map_err(|e| format!("STORE_AMEND_ERR: {e:?}"))?;
        let book = store
            .compile_book()
            .map_err(|e| format!("BOOK_COMPILE_ERR: {e:?}"))?;
        Ok(CanonBook {
            store,
            book,
            meta: self.meta,
        })
    }
}

impl EdictStore {
    pub fn build_canon_book(&self) -> Result<CanonBook, String> {
        let mut builder = BookBuilder::new(self);
        let mut unused = Vec::new();
        builder.add_shards();
        builder.add_laws(false, &mut unused)?;
        builder.add_bounds_and_gates();
        builder.finish()
    }

    pub fn compile_gate_book(&self) -> CompiledGateBook {
        let mut errors = Vec::new();
        let canon = match self.build_canon_book() {
            Ok(c) => c,
            Err(_) => {
                let mut fb = BookBuilder::new(self);
                fb.add_shards();
                let _ = fb.add_laws(true, &mut errors);
                fb.add_bounds_and_gates();
                fb.finish().unwrap_or_else(|_| CanonBook {
                    store: MemStore::new(),
                    book: LawBook::default(),
                    meta: BTreeMap::new(),
                })
            }
        };
        let mut law_keys: Vec<String> = canon
            .store
            .nodes()
            .iter()
            .filter(|row| row.enabled && row.op == "law.forbid_regex")
            .map(|row| row.id.clone())
            .collect();
        law_keys.sort();
        let ratchets = self
            .ratchets
            .iter()
            .enumerate()
            .filter(|(_, r)| r.toggle != 0)
            .map(|(idx, r)| {
                (
                    format!("ratchet:{}:{}:{idx}", r.file, r.kind),
                    r.file.clone(),
                    r.kind.clone(),
                    r.max,
                    r.source_file.clone(),
                )
            })
            .collect();
        (canon, errors, law_keys, ratchets)
    }
}
