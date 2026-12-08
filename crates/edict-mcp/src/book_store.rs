use crate::model::{EdictStore, LawMode};
use edict::{
    BareOps, Edge, EdgeFilter, EdictErr, EdictResult, HasGraphVec, IntVec, Law, LawBook, NodeExt,
    QueryStore, Store, Validator, op_equal, op_within,
};
use regex::Regex;
use serde_json::{Value, json};
use std::collections::BTreeSet;

pub type CanonExt = NodeExt<CanonMeta>;
pub type CanonLaw = Law<CanonRule, CanonExt>;
pub type CanonBook = LawBook<CanonRule, CanonExt>;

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
    ExactText(String),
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
    Text(&'a str),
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
    fn eq_check(&self, user: &CanonInput<'_>) -> Result<bool, &'static str> {
        match (self, user) {
            (Self::Bounds(lo, hi), CanonInput::Count(n)) => Ok(op_equal(lo, hi) && op_equal(lo, n)),
            (Self::ExactText(expected), CanonInput::Text(actual)) => {
                Ok(op_equal(expected.as_str(), *actual))
            }
            (Self::Inactive, _) => Ok(true),
            _ => Err("E_EQ_TYPE"),
        }
    }

    fn within_check(&self, user: &CanonInput<'_>) -> Result<bool, &'static str> {
        match (self, user) {
            (Self::Bounds(lo, hi), CanonInput::Count(n)) => op_within(lo, hi, n),
            _ => Err("E_WITHIN_TYPE"),
        }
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

fn hash_dim(seed: u32, bytes: &[u8]) -> u16 {
    let mut h = seed ^ 0x811c_9dc5;
    for &b in bytes {
        h ^= u32::from(b.to_ascii_lowercase());
        h = h.wrapping_mul(0x0100_0193);
    }
    (h as u16) & 0x0fff
}

/// Deterministic zero-float sparse feature synthesizer (tokens + character 3-grams in 4096 dims).
pub fn synth_sparse_vec(head: &str, body: &str) -> IntVec {
    let mut pairs = Vec::new();
    for (text, tok_w, tri_w) in [(head, 40_i16, 10_i16), (body, 16_i16, 4_i16)] {
        for tok in text
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '/' && c != '-' && c != '_')
            .filter(|t| t.len() >= 2)
        {
            pairs.push((hash_dim(0x11, tok.as_bytes()), tok_w));
            for sub in tok.split(['/', '-', '_']).filter(|s| s.len() >= 2) {
                pairs.push((hash_dim(0x22, sub.as_bytes()), tok_w / 2));
            }
            let bytes = tok.as_bytes();
            if bytes.len() >= 3 {
                for win in bytes.windows(3) {
                    pairs.push((hash_dim(0x33, win), tri_w));
                }
            }
        }
    }
    IntVec::from_sparse(pairs)
}

fn build_refs_edges(
    self_id: &str,
    source_file: &str,
    text: &str,
    known_ids: &[(String, String)],
    file_to_shard: &[(String, String)],
) -> Vec<Edge> {
    let mut edges = vec![Edge {
        rel: String::from("defined_in"),
        target: format!("file:{}", source_file.replace('\\', "/")),
    }];
    let norm_src = source_file.replace('\\', "/");
    for (shard_file, shard_node) in file_to_shard {
        if *shard_file == norm_src {
            edges.push(Edge {
                rel: String::from("in_shard"),
                target: shard_node.clone(),
            });
        }
    }
    let hay = text.to_ascii_lowercase();
    for (node_id, needle) in known_ids {
        if node_id != self_id && needle.len() >= 3 && hay.contains(needle) {
            edges.push(Edge {
                rel: String::from("refs"),
                target: node_id.clone(),
            });
        }
    }
    edges
}

impl Store<CanonRule, CanonExt> for EdictStore {
    type Error = String;

    fn load(&self) -> Result<Vec<CanonLaw>, Self::Error> {
        let mut known_ids = Vec::new();
        for l in &self.laws {
            known_ids.push((format!("law:{}", l.id), l.id.to_ascii_lowercase()));
        }
        for g in &self.gates {
            known_ids.push((format!("gate:{}", g.id), g.id.to_ascii_lowercase()));
        }
        for r in &self.ratchets {
            known_ids.push((
                format!("ratchet:{}:{}", r.file, r.kind),
                r.kind.to_ascii_lowercase(),
            ));
        }

        let mut file_to_shard = Vec::new();
        let mut out = Vec::new();

        for (name, shard_ref) in &self.meta.shards {
            let shard_id = format!("shard:{name}");
            let files: Vec<String> = shard_ref
                .files()
                .into_iter()
                .map(|f| f.replace('\\', "/"))
                .collect();
            let mut edges = Vec::new();
            for f in &files {
                file_to_shard.push((f.clone(), shard_id.clone()));
                edges.push(Edge {
                    rel: String::from("includes_file"),
                    target: format!("file:{f}"),
                });
            }
            let joined = files.join(", ");
            out.push(Law::with_ext(
                shard_id,
                1,
                "equal",
                CanonRule::ExactText(joined.clone()),
                NodeExt {
                    edges,
                    vec: synth_sparse_vec(name, &joined),
                    meta: CanonMeta {
                        kind: "shard",
                        raw_id: name.clone(),
                        source_file: self.root_file.clone(),
                        mode: None,
                        title: format!("Shard {name}"),
                        spec: joined,
                    },
                },
            ));
        }

        for law in &self.laws {
            let node_id = format!("law:{}", law.id);
            let on = u8::from(law.toggle != 0);
            let (op, rule) = if on == 0 || law.pattern.is_empty() {
                ("canon.meta", CanonRule::Inactive)
            } else {
                let exc = (!law.exclude.is_empty() && law.exclude != "^$")
                    .then(|| Regex::new(&law.exclude))
                    .transpose()
                    .map_err(|_| {
                        format!(
                            "LAW_REGEX_INVALID [{}]: check include/exclude/pattern",
                            law.id
                        )
                    })?;
                let inc = Regex::new(&law.include).map_err(|_| {
                    format!(
                        "LAW_REGEX_INVALID [{}]: check include/exclude/pattern",
                        law.id
                    )
                })?;
                let pat = Regex::new(&law.pattern).map_err(|_| {
                    format!(
                        "LAW_REGEX_INVALID [{}]: check include/exclude/pattern",
                        law.id
                    )
                })?;
                ("law.forbid_regex", CanonRule::ForbidRegex { inc, exc, pat })
            };

            let body = format!("{} {} {}", law.title, law.spec, law.include);
            let edges = build_refs_edges(
                &node_id,
                &law.source_file,
                &body,
                &known_ids,
                &file_to_shard,
            );
            out.push(Law::with_ext(
                node_id,
                on,
                op,
                rule,
                NodeExt {
                    edges,
                    vec: synth_sparse_vec(&format!("{} {}", law.id, law.title), &law.spec),
                    meta: CanonMeta {
                        kind: "law",
                        raw_id: law.id.clone(),
                        source_file: law.source_file.clone(),
                        mode: Some(law.mode.clone()),
                        title: law.title.clone(),
                        spec: law.spec.clone(),
                    },
                },
            ));
        }

        for (idx, r) in self.ratchets.iter().enumerate() {
            let node_id = format!("ratchet:{}:{}:{idx}", r.file, r.kind);
            let on = u8::from(r.toggle != 0);
            let spec = format!("file={} kind={} max={}", r.file, r.kind, r.max);
            let mut edges =
                build_refs_edges(&node_id, &r.source_file, &spec, &known_ids, &file_to_shard);
            edges.push(Edge {
                rel: String::from("tracks_file"),
                target: format!("file:{}", r.file.replace('\\', "/")),
            });
            out.push(Law::with_ext(
                node_id,
                on,
                "within",
                CanonRule::Bounds(0, r.max as i64),
                NodeExt {
                    edges,
                    vec: synth_sparse_vec(&format!("ratchet {} {}", r.kind, r.file), &spec),
                    meta: CanonMeta {
                        kind: "ratchet",
                        raw_id: r.kind.clone(),
                        source_file: r.source_file.clone(),
                        mode: None,
                        title: r.file.clone(),
                        spec,
                    },
                },
            ));
        }

        for g in &self.gates {
            let node_id = format!("gate:{}", g.id);
            let on = u8::from(g.toggle != 0);
            let cmd_str = g.cmd.join(" ");
            let edges = build_refs_edges(
                &node_id,
                &g.source_file,
                &cmd_str,
                &known_ids,
                &file_to_shard,
            );
            out.push(Law::with_ext(
                node_id,
                on,
                "equal",
                CanonRule::ExactText(cmd_str.clone()),
                NodeExt {
                    edges,
                    vec: synth_sparse_vec(&format!("gate {}", g.id), &cmd_str),
                    meta: CanonMeta {
                        kind: "gate",
                        raw_id: g.id.clone(),
                        source_file: g.source_file.clone(),
                        mode: None,
                        title: format!("Gate {}", g.id),
                        spec: format!("cmd=`{cmd_str}` timeout={}s", g.timeout_sec),
                    },
                },
            ));
        }

        Ok(out)
    }
}

impl QueryStore<CanonRule, CanonExt> for EdictStore {
    fn load_ids(&self, ids: &[&str]) -> Result<Vec<CanonLaw>, Self::Error> {
        let wanted: BTreeSet<&str> = ids.iter().copied().collect();
        Ok(self
            .load()?
            .into_iter()
            .filter(|l| l.on != 0 && wanted.contains(l.id.as_str()))
            .collect())
    }

    fn load_subgraph(
        &self,
        root_id: &str,
        rel: Option<&str>,
        max_depth: u8,
    ) -> Result<Vec<CanonLaw>, Self::Error> {
        let all = self.load()?;
        let mut book = CanonBook::new();
        book.amend(all.clone())
            .map_err(|e| format!("BOOK_AMEND_ERR: {}", e.err))?;
        let reachable: BTreeSet<String> =
            book.walk_ids(root_id, rel, max_depth).into_iter().collect();
        Ok(all
            .into_iter()
            .filter(|l| l.on != 0 && reachable.contains(&l.id))
            .collect())
    }
}

pub type RatchetSpec = (String, String, String, u64, String);
pub type CompiledGateBook = (CanonBook, Vec<String>, Vec<String>, Vec<RatchetSpec>);

impl EdictStore {
    /// Compiles active canon rows into a `CanonBook` while collecting all regex syntax errors.
    pub fn compile_gate_book(&self) -> CompiledGateBook {
        let mut book = CanonBook::new();
        let mut errors = Vec::new();
        let mut law_keys = Vec::new();
        let mut ratchets = Vec::new();

        match self.load() {
            Ok(rows) => {
                for row in rows {
                    if row.on != 0 && row.op == "law.forbid_regex" {
                        law_keys.push(row.id.clone());
                    }
                    let _ = book.amend([row]);
                }
            }
            Err(_) => {
                for (idx, law) in self
                    .laws
                    .iter()
                    .enumerate()
                    .filter(|(_, l)| l.toggle != 0 && !l.pattern.is_empty())
                {
                    let exc = (!law.exclude.is_empty() && law.exclude != "^$")
                        .then(|| Regex::new(&law.exclude))
                        .transpose();
                    match (Regex::new(&law.include), exc, Regex::new(&law.pattern)) {
                        (Ok(inc), Ok(exc), Ok(pat)) => {
                            let key = format!("law:{}:{idx}", law.id);
                            law_keys.push(key.clone());
                            let _ = book.amend([Law::with_ext(
                                key,
                                1,
                                "law.forbid_regex",
                                CanonRule::ForbidRegex { inc, exc, pat },
                                NodeExt {
                                    edges: Vec::new(),
                                    vec: IntVec::Empty,
                                    meta: CanonMeta {
                                        kind: "law",
                                        raw_id: law.id.clone(),
                                        source_file: law.source_file.clone(),
                                        mode: Some(law.mode.clone()),
                                        title: law.title.clone(),
                                        spec: law.spec.clone(),
                                    },
                                },
                            )]);
                        }
                        _ => errors.push(format!(
                            "LAW_REGEX_INVALID [{}]: check include/exclude/pattern",
                            law.id
                        )),
                    }
                }
            }
        }

        for (idx, r) in self
            .ratchets
            .iter()
            .enumerate()
            .filter(|(_, r)| r.toggle != 0)
        {
            let key = format!("ratchet:{}:{}:{idx}", r.file, r.kind);
            if book.get_node(&key).is_none() {
                let _ = book.amend([Law::with_ext(
                    key.clone(),
                    1,
                    "within",
                    CanonRule::Bounds(0, r.max as i64),
                    NodeExt {
                        edges: Vec::new(),
                        vec: IntVec::Empty,
                        meta: CanonMeta {
                            kind: "ratchet",
                            raw_id: r.kind.clone(),
                            source_file: r.source_file.clone(),
                            mode: None,
                            title: r.file.clone(),
                            spec: String::new(),
                        },
                    },
                )]);
            }
            ratchets.push((
                key,
                r.file.clone(),
                r.kind.clone(),
                r.max,
                r.source_file.clone(),
            ));
        }

        (book, errors, law_keys, ratchets)
    }
}

pub fn edict_query_tool_schema() -> Value {
    json!({
        "name": "edict_query",
        "description": "Hybrid sparse-vector recall and multi-hop governance graph traversal over active edict laws, gates, ratchets, and shards.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "query": {
                    "type": "string",
                    "description": "Keywords or phrase for deterministic integer sparse-vector recall (e.g. 'unsafe wasm boundary')."
                },
                "root_id": {
                    "type": "string",
                    "description": "Optional starting node ID for k-hop subgraph traversal (e.g. 'law:sec/no-unsafe', 'gate:rust-check')."
                },
                "rel": {
                    "type": "string",
                    "description": "Optional edge relation filter ('refs', 'defined_in', 'in_shard', 'tracks_file')."
                },
                "target": {
                    "type": "string",
                    "description": "Optional edge target filter for vector search (e.g. 'file:.edict.jsonl')."
                },
                "depth": {
                    "type": "integer",
                    "minimum": 0,
                    "maximum": 4,
                    "description": "Graph hops to expand from root_id or each vector hit (default: 1)."
                },
                "top_k": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 25,
                    "description": "Maximum sparse-vector matches to return (default: 5)."
                }
            },
            "additionalProperties": false
        }
    })
}

fn node_to_json(id: &str, op: &str, ext: &CanonExt, score: Option<i64>) -> Value {
    let edges: Vec<Value> = ext
        .edges()
        .iter()
        .map(|e| json!({ "rel": e.rel, "target": e.target }))
        .collect();
    json!({
        "id": id,
        "kind": ext.meta.kind,
        "op": op,
        "score": score,
        "title": ext.meta.title,
        "spec": ext.meta.spec,
        "source": ext.meta.source_file,
        "edges": edges,
    })
}

pub fn execute_edict_query(store: &EdictStore, args: &Value) -> Result<Value, String> {
    let query_str = args
        .get("query")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let root_id = args
        .get("root_id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let rel_opt = args
        .get("rel")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let target_opt = args
        .get("target")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let depth = args
        .get("depth")
        .and_then(Value::as_u64)
        .unwrap_or(1)
        .min(4) as u8;
    let top_k = args
        .get("top_k")
        .and_then(Value::as_u64)
        .unwrap_or(5)
        .clamp(1, 25) as usize;

    if !root_id.is_empty() && query_str.is_empty() {
        let sub_laws = store.load_subgraph(root_id, rel_opt, depth)?;
        let mut sub_book = CanonBook::new();
        sub_book
            .amend(sub_laws)
            .map_err(|e| format!("BOOK_AMEND_ERR: {}", e.err))?;
        let checks = sub_book.walk_check(
            &CanonMux,
            root_id,
            rel_opt,
            depth,
            &CanonInput::Text("active"),
        );
        let nodes: Vec<Value> = checks
            .into_iter()
            .filter_map(|(id, _)| {
                sub_book
                    .get_node(&id)
                    .map(|(op, _, ext)| node_to_json(&id, op, ext, None))
            })
            .collect();
        return Ok(json!({
            "mode": "subgraph",
            "root_id": root_id,
            "depth": depth,
            "count": nodes.len(),
            "nodes": nodes,
        }));
    }

    let mut book = CanonBook::new();
    book.amend(store.load()?)
        .map_err(|e| format!("BOOK_AMEND_ERR: {}", e.err))?;

    if !query_str.is_empty() {
        let qvec = synth_sparse_vec(query_str, query_str);
        let filter = (rel_opt.is_some() || target_opt.is_some()).then(|| EdgeFilter {
            rel: rel_opt.unwrap_or(""),
            target: target_opt,
        });
        let hits = book
            .top_k(&qvec, filter, top_k)
            .map_err(ToOwned::to_owned)?;
        let mut results = Vec::new();
        for (id, score) in hits.into_iter().filter(|(_, s)| *s > 0) {
            if let Some((op, _, ext)) = book.get_node(&id) {
                let neighbors: Vec<String> = if depth > 0 {
                    book.walk_ids(&id, rel_opt, depth)
                        .into_iter()
                        .filter(|n| n != &id)
                        .collect()
                } else {
                    Vec::new()
                };
                let mut item = node_to_json(&id, op, ext, Some(score));
                item["neighbors"] = json!(neighbors);
                results.push(item);
            }
        }
        return Ok(json!({
            "mode": "vector_graph",
            "query": query_str,
            "count": results.len(),
            "hits": results,
        }));
    }

    let ids = store.load_ids(&["gate:rust-check", "gate:e2e-suite"])?;
    let all_laws = store.load()?;
    let active_total = all_laws.iter().filter(|l| l.on != 0).count();
    Ok(json!({
        "mode": "summary",
        "active_nodes": active_total,
        "core_gates_loaded": ids.len(),
    }))
}
