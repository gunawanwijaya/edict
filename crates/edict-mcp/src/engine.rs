use crate::canon::{EdictStore, LawMode};
use crate::otel::{OtelClient, timestamp_ns};
use edict::{
    BareOps, Edge, EdictErr, EdictResult, GraphStore, IntVec, LawBook, MemStore, NodeRow,
    Validator, op_within,
};
use ignore::WalkBuilder;
use regex::Regex;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::process::Command;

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
    let norm_src = source_file.replace('\\', "/");
    let mut edges = vec![Edge {
        rel: String::from("defined_in"),
        target: format!("file:{norm_src}"),
        enabled: true,
    }];
    for (shard_file, shard_node) in file_to_shard {
        if *shard_file == norm_src {
            edges.push(Edge {
                rel: String::from("in_shard"),
                target: shard_node.clone(),
                enabled: true,
            });
        }
    }
    let hay = text.to_ascii_lowercase();
    for (node_id, needle) in known_ids {
        if node_id != self_id && needle.len() >= 3 && hay.contains(needle) {
            edges.push(Edge {
                rel: String::from("refs"),
                target: node_id.clone(),
                enabled: true,
            });
        }
    }
    edges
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

pub type RatchetSpec = (String, String, String, u64, String);
pub type CompiledGateBook = (CanonBook, Vec<String>, Vec<String>, Vec<RatchetSpec>);

impl EdictStore {
    pub fn build_canon_book(&self) -> Result<CanonBook, String> {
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
        let mut rows = Vec::new();
        let mut meta = BTreeMap::new();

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
                    enabled: true,
                });
            }
            let joined = files.join(", ");
            rows.push(make_row(
                shard_id.clone(),
                true,
                "canon.meta",
                CanonRule::Inactive,
                edges,
                synth_sparse_vec(name, &joined),
            ));
            meta.insert(
                shard_id,
                CanonMeta {
                    kind: "shard",
                    raw_id: name.clone(),
                    source_file: self.root_file.clone(),
                    mode: None,
                    title: format!("Shard {name}"),
                    spec: joined,
                },
            );
        }

        for law in &self.laws {
            let node_id = format!("law:{}", law.id);
            let enabled = law.toggle != 0;
            let (op, rule) = if !enabled || law.pattern.is_empty() {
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
            rows.push(make_row(
                node_id.clone(),
                enabled,
                op,
                rule,
                edges,
                synth_sparse_vec(&format!("{} {}", law.id, law.title), &law.spec),
            ));
            meta.insert(
                node_id,
                CanonMeta {
                    kind: "law",
                    raw_id: law.id.clone(),
                    source_file: law.source_file.clone(),
                    mode: Some(law.mode.clone()),
                    title: law.title.clone(),
                    spec: law.spec.clone(),
                },
            );
        }

        for (idx, r) in self.ratchets.iter().enumerate() {
            let node_id = format!("ratchet:{}:{}:{idx}", r.file, r.kind);
            let enabled = r.toggle != 0;
            let spec = format!("file={} kind={} max={}", r.file, r.kind, r.max);
            let mut edges =
                build_refs_edges(&node_id, &r.source_file, &spec, &known_ids, &file_to_shard);
            edges.push(Edge {
                rel: String::from("tracks_file"),
                target: format!("file:{}", r.file.replace('\\', "/")),
                enabled: true,
            });
            rows.push(make_row(
                node_id.clone(),
                enabled,
                "within",
                CanonRule::Bounds(0, r.max as i64),
                edges,
                synth_sparse_vec(&format!("ratchet {} {}", r.kind, r.file), &spec),
            ));
            meta.insert(
                node_id,
                CanonMeta {
                    kind: "ratchet",
                    raw_id: r.kind.clone(),
                    source_file: r.source_file.clone(),
                    mode: None,
                    title: r.file.clone(),
                    spec,
                },
            );
        }

        for g in &self.gates {
            let node_id = format!("gate:{}", g.id);
            let enabled = g.toggle != 0;
            let cmd_str = g.cmd.join(" ");
            let edges = build_refs_edges(
                &node_id,
                &g.source_file,
                &cmd_str,
                &known_ids,
                &file_to_shard,
            );
            rows.push(make_row(
                node_id.clone(),
                enabled,
                "canon.meta",
                CanonRule::Inactive,
                edges,
                synth_sparse_vec(&format!("gate {}", g.id), &cmd_str),
            ));
            meta.insert(
                node_id,
                CanonMeta {
                    kind: "gate",
                    raw_id: g.id.clone(),
                    source_file: g.source_file.clone(),
                    mode: None,
                    title: format!("Gate {}", g.id),
                    spec: format!("cmd=`{cmd_str}` timeout={}s", g.timeout_sec),
                },
            );
        }

        let mut store = MemStore::new();
        store
            .amend_batch(rows)
            .map_err(|e| format!("STORE_AMEND_ERR: {e:?}"))?;
        let book = store
            .compile_book()
            .map_err(|e| format!("BOOK_COMPILE_ERR: {e:?}"))?;
        Ok(CanonBook { store, book, meta })
    }

    /// Compiles active canon rows into a `CanonBook` while collecting all regex syntax errors.
    pub fn compile_gate_book(&self) -> CompiledGateBook {
        let mut errors = Vec::new();
        let mut law_keys = Vec::new();
        let mut ratchets = Vec::new();

        let canon = match self.build_canon_book() {
            Ok(c) => {
                for row in c.store.nodes() {
                    if row.enabled && row.op == "law.forbid_regex" {
                        law_keys.push(row.id.clone());
                    }
                }
                c
            }
            Err(_) => {
                let mut rows = Vec::new();
                let mut meta = BTreeMap::new();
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
                            rows.push(make_row(
                                key.clone(),
                                true,
                                "law.forbid_regex",
                                CanonRule::ForbidRegex { inc, exc, pat },
                                Vec::new(),
                                IntVec::Empty,
                            ));
                            meta.insert(
                                key,
                                CanonMeta {
                                    kind: "law",
                                    raw_id: law.id.clone(),
                                    source_file: law.source_file.clone(),
                                    mode: Some(law.mode.clone()),
                                    title: law.title.clone(),
                                    spec: law.spec.clone(),
                                },
                            );
                        }
                        _ => errors.push(format!(
                            "LAW_REGEX_INVALID [{}]: check include/exclude/pattern",
                            law.id
                        )),
                    }
                }
                for (idx, r) in self
                    .ratchets
                    .iter()
                    .enumerate()
                    .filter(|(_, r)| r.toggle != 0)
                {
                    let key = format!("ratchet:{}:{}:{idx}", r.file, r.kind);
                    rows.push(make_row(
                        key.clone(),
                        true,
                        "within",
                        CanonRule::Bounds(0, r.max as i64),
                        Vec::new(),
                        IntVec::Empty,
                    ));
                    meta.insert(
                        key,
                        CanonMeta {
                            kind: "ratchet",
                            raw_id: r.kind.clone(),
                            source_file: r.source_file.clone(),
                            mode: None,
                            title: r.file.clone(),
                            spec: String::new(),
                        },
                    );
                }
                let mut store = MemStore::new();
                let _ = store.amend_batch(rows);
                let book = store.compile_book().unwrap_or_default();
                CanonBook { store, book, meta }
            }
        };

        for (idx, r) in self
            .ratchets
            .iter()
            .enumerate()
            .filter(|(_, r)| r.toggle != 0)
        {
            ratchets.push((
                format!("ratchet:{}:{}:{idx}", r.file, r.kind),
                r.file.clone(),
                r.kind.clone(),
                r.max,
                r.source_file.clone(),
            ));
        }

        (canon, errors, law_keys, ratchets)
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
                    "description": "Optional starting node ID for k-hop subgraph traversal (e.g. 'law:sec/no-unsafe', 'gate:edict-core')."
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

fn node_to_json(row: &NodeRow<CanonRule>, meta: &CanonMeta, score: Option<i64>) -> Value {
    let edges: Vec<Value> = row
        .edges
        .iter()
        .filter(|e| e.enabled)
        .map(|e| json!({ "rel": e.rel, "target": e.target }))
        .collect();
    json!({
        "id": row.id,
        "kind": meta.kind,
        "op": row.op,
        "score": score,
        "title": meta.title,
        "spec": meta.spec,
        "source": meta.source_file,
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

    let canon = store.build_canon_book()?;

    if !root_id.is_empty() && query_str.is_empty() {
        let ids = canon.store.walk_ids(root_id, rel_opt, depth);
        let nodes: Vec<Value> = ids
            .into_iter()
            .filter_map(|id| {
                let row = canon.store.get_node(&id)?;
                let meta = canon.meta.get(&id)?;
                Some(node_to_json(row, meta, None))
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

    if !query_str.is_empty() {
        let qvec = synth_sparse_vec(query_str, query_str);
        let filter = (rel_opt.is_some() || target_opt.is_some())
            .then(|| (rel_opt.unwrap_or(""), target_opt));
        let hits = canon
            .store
            .top_k(&qvec, filter, top_k)
            .map_err(ToOwned::to_owned)?;
        let mut results = Vec::new();
        for (id, score) in hits.into_iter().filter(|(_, s)| *s > 0) {
            if let (Some(row), Some(meta)) = (canon.store.get_node(&id), canon.meta.get(&id)) {
                let neighbors: Vec<String> = if depth > 0 {
                    canon
                        .store
                        .walk_ids(&id, rel_opt, depth)
                        .into_iter()
                        .filter(|n| n != &id)
                        .collect()
                } else {
                    Vec::new()
                };
                let mut item = node_to_json(row, meta, Some(score));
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

    let active_total = canon.store.nodes().iter().filter(|n| n.enabled).count();
    let active_gates = canon
        .store
        .nodes()
        .iter()
        .filter(|n| n.enabled && n.id.starts_with("gate:"))
        .count();
    Ok(json!({
        "mode": "summary",
        "active_nodes": active_total,
        "core_gates_loaded": active_gates,
    }))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VcsKind {
    Git,
    Jj,
    Hg,
    Svn,
    None,
}

impl VcsKind {
    pub fn detect(project: &Path) -> Self {
        if project.join(".git").exists() {
            Self::Git
        } else if project.join(".jj").exists() {
            Self::Jj
        } else if project.join(".hg").exists() {
            Self::Hg
        } else if project.join(".svn").exists() {
            Self::Svn
        } else {
            Self::None
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Git => "git",
            Self::Jj => "jj",
            Self::Hg => "hg",
            Self::Svn => "svn",
            Self::None => "none",
        }
    }

    pub fn status_snapshot(self, project: &Path) -> String {
        let cmd: Option<(&str, &[&str])> = match self {
            Self::Git => Some(("git", &["status", "--porcelain"])),
            Self::Jj => Some(("jj", &["status"])),
            Self::Hg => Some(("hg", &["status"])),
            Self::Svn => Some(("svn", &["status"])),
            Self::None => None,
        };
        let Some((bin, args)) = cmd else {
            return String::new();
        };
        Command::new(bin)
            .args(args)
            .current_dir(project)
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default()
    }
}

pub struct Verdict {
    pub ok: bool,
    pub errors: Vec<String>,
    pub advisories: Vec<String>,
}

fn command_available(project: &Path, bin: &str) -> bool {
    if bin.contains('/') || bin.contains('\\') {
        return project.join(bin).is_file();
    }
    std::env::var_os("PATH")
        .is_some_and(|paths| std::env::split_paths(&paths).any(|d| d.join(bin).is_file()))
}

fn canon_skip_set(store: &EdictStore) -> BTreeSet<String> {
    let mut skip = BTreeSet::from([".edict.jsonl".to_string(), store.root_file.clone()]);
    for shard_ref in store.meta.shards.values() {
        for f in shard_ref.files() {
            skip.insert(f.replace('\\', "/"));
        }
    }
    skip
}

pub fn run_all_gates(project: &Path, store: &EdictStore, otel: &OtelClient) -> Verdict {
    let t0 = timestamp_ns();
    let mut advisories = Vec::new();
    let vcs = VcsKind::detect(project);

    let mut missing = Vec::new();
    for g in store.gates.iter().filter(|g| g.toggle != 0) {
        if !command_available(project, &g.cmd[0]) {
            missing.push(format!(
                "GATE_CMD_MISSING [{}]: '{}' not found in PATH or project",
                g.id, g.cmd[0]
            ));
        }
    }
    if !missing.is_empty() {
        otel.emit_span("edict.ci", t0, timestamp_ns(), false, json!([]));
        return Verdict {
            ok: false,
            errors: missing,
            advisories,
        };
    }

    let (book, mut errors, law_keys, ratchets) = store.compile_gate_book();
    let mux = CanonMux;

    if !law_keys.is_empty() {
        let skip_files = canon_skip_set(store);
        let walker = WalkBuilder::new(project)
            .hidden(false)
            .filter_entry(|e| {
                !matches!(
                    e.file_name().to_str(),
                    Some(".git" | ".jj" | ".hg" | ".svn" | ".cache" | "target")
                )
            })
            .build();
        for entry in walker.flatten() {
            if !entry.file_type().is_some_and(|ft| ft.is_file()) {
                continue;
            }
            let Ok(rel) = entry.path().strip_prefix(project) else {
                continue;
            };
            let rel_str = rel.to_string_lossy().replace('\\', "/");
            if (rel_str.starts_with(".edict/") && !rel_str.starts_with(".edict/mcp/"))
                || skip_files.contains(&rel_str)
                || rel_str.ends_with(".edict-tmp")
            {
                continue;
            }
            let Ok(text) = fs::read_to_string(entry.path()) else {
                continue;
            };
            let inp = CanonInput::File {
                rel: &rel_str,
                text: &text,
            };
            for key in &law_keys {
                if let Err(EdictErr {
                    resp: Some(CanonResp::RegexHit { line_no, snippet }),
                    ..
                }) = book.check(&mux, key, &inp)
                    && let Some(meta) = book.get_meta(key)
                {
                    let msg = format!(
                        "{rel_str}:{line_no} [law/{}] {} — {} ({})\n{snippet}",
                        meta.raw_id, meta.title, meta.spec, meta.source_file
                    );
                    if meta.mode == Some(LawMode::Gate) {
                        errors.push(msg);
                    } else {
                        advisories.push(msg);
                    }
                }
            }
        }
    }

    for (key, file, kind, max, source_file) in &ratchets {
        if let Ok(text) = fs::read_to_string(project.join(file)) {
            let count = text.matches(kind.as_str()).count() as i64;
            if book.check(&mux, key, &CanonInput::Count(count)).is_err() {
                errors.push(format!(
                    "{file}:1 [ratchet/{kind}] count {count} exceeds ceiling {max} (source: {source_file}) [+{} over]",
                    count - (*max as i64),
                ));
            }
        }
    }

    let before = vcs.status_snapshot(project);
    for g in store.gates.iter().filter(|g| g.toggle != 0) {
        let g0 = timestamp_ns();
        let ok = match Command::new(&g.cmd[0])
            .args(&g.cmd[1..])
            .current_dir(project)
            .output()
        {
            Ok(o) if o.status.success() => true,
            Ok(o) => {
                let elapsed_ms = timestamp_ns().saturating_sub(g0) / 1_000_000;
                let stderr = String::from_utf8_lossy(&o.stderr).trim().to_owned();
                let stdout = String::from_utf8_lossy(&o.stdout).trim().to_owned();
                let detail = match (stderr.is_empty(), stdout.is_empty()) {
                    (false, false) => format!("{stderr}\n{stdout}"),
                    (false, true) => stderr,
                    (true, false) => stdout,
                    (true, true) => String::from("(no output)"),
                };
                errors.push(format!(
                    "GATE_FAILED [{}] (cmd: `{}`, exit {:?}, {}ms):\n{}",
                    g.id,
                    g.cmd.join(" "),
                    o.status.code(),
                    elapsed_ms,
                    detail
                ));
                false
            }
            Err(e) => {
                errors.push(format!("GATE_EXEC_ERROR [{}]: {e}", g.id));
                false
            }
        };
        otel.emit_span(
            &format!("edict.gate.{}", g.id),
            g0,
            timestamp_ns(),
            ok,
            json!([
                { "key": "gate.id", "value": { "stringValue": g.id } },
                { "key": "gate.timeout_sec", "value": { "intValue": g.timeout_sec.to_string() } },
                { "key": "gate.source", "value": { "stringValue": g.source_file } }
            ]),
        );
    }

    if vcs != VcsKind::None && before != vcs.status_snapshot(project) {
        errors.push(
            "GATE_MUTATED_WORKTREE: a read-only gate modified files in the working tree"
                .to_string(),
        );
    }

    let ok = errors.is_empty();
    otel.emit_span("edict.ci", t0, timestamp_ns(), ok, json!([]));
    for adv in &advisories {
        otel.emit_log("WARN", adv);
    }
    if ok {
        otel.emit_log(
            "INFO",
            &format!(
                "PASS ({} laws, {} gates, {} ratchets)",
                store.laws.iter().filter(|l| l.toggle != 0).count(),
                store.gates.iter().filter(|g| g.toggle != 0).count(),
                store.ratchets.iter().filter(|r| r.toggle != 0).count()
            ),
        );
    } else {
        otel.emit_log("ERROR", &errors.join("\n"));
    }
    Verdict {
        ok,
        errors,
        advisories,
    }
}
