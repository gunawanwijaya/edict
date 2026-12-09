use crate::canon::{ExertStore, LawMode};
use crate::engine::{CanonBook, CanonInput, CanonMux, CanonResp, RatchetSpec};
use crate::otel::{OtelClient, timestamp_ns};
use exert::ExertErr;
use ignore::WalkBuilder;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::process::Command;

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
    pub fact_lines: Vec<String>,
}

fn command_available(project: &Path, bin: &str) -> bool {
    if bin.contains('/') || bin.contains('\\') {
        return project.join(bin).is_file();
    }
    std::env::var_os("PATH")
        .is_some_and(|paths| std::env::split_paths(&paths).any(|d| d.join(bin).is_file()))
}

fn canon_skip_set(store: &ExertStore) -> BTreeSet<String> {
    let mut skip = BTreeSet::from([".exert.jsonl".to_string(), store.root_file.clone()]);
    for shard_ref in store.meta.shards.values() {
        for f in shard_ref.files() {
            skip.insert(f.replace('\\', "/"));
        }
    }
    skip
}

fn repo_walker(root: &Path) -> ignore::Walk {
    WalkBuilder::new(root)
        .hidden(false)
        .filter_entry(|e| {
            !matches!(
                e.file_name().to_str(),
                Some(".git" | ".jj" | ".hg" | ".svn" | ".cache" | "target")
            )
        })
        .build()
}

fn check_file_laws(
    book: &CanonBook,
    law_keys: &[String],
    rel_str: &str,
    text: &str,
    violations: &mut Vec<Value>,
    advisories: &mut Vec<Value>,
) {
    let mux = CanonMux;
    let inp = CanonInput::File { rel: rel_str, text };
    for key in law_keys {
        if let Err(ExertErr {
            resp: Some(CanonResp::RegexHit { line_no, snippet }),
            ..
        }) = book.check(&mux, key, &inp)
            && let Some(meta) = book.get_meta(key)
        {
            let item = json!({
                "file": rel_str,
                "line": line_no,
                "law_id": meta.raw_id,
                "title": meta.title,
                "spec": meta.spec,
                "source": meta.source_file,
                "snippet": snippet,
            });
            if meta.mode == Some(LawMode::Gate) {
                violations.push(item);
            } else {
                advisories.push(item);
            }
        }
    }
}

fn scan_project_laws(
    project: &Path,
    store: &ExertStore,
    book: &CanonBook,
    law_keys: &[String],
    max_files: Option<usize>,
) -> (usize, Vec<Value>, Vec<Value>) {
    if law_keys.is_empty() {
        return (0, Vec::new(), Vec::new());
    }
    let mut violations = Vec::new();
    let mut advisories = Vec::new();
    let mut scanned = 0_usize;
    let skip_files = canon_skip_set(store);

    for entry in repo_walker(project).flatten() {
        if max_files.is_some_and(|m| scanned >= m) {
            break;
        }
        if !entry.file_type().is_some_and(|ft| ft.is_file()) {
            continue;
        }
        let Ok(rel) = entry.path().strip_prefix(project) else {
            continue;
        };
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        if (rel_str.starts_with(".exert/") && !rel_str.starts_with(".exert/mcp/"))
            || skip_files.contains(&rel_str)
            || rel_str.ends_with(".exert-tmp")
        {
            continue;
        }
        if let Ok(text) = fs::read_to_string(entry.path()) {
            scanned += 1;
            check_file_laws(
                book,
                law_keys,
                &rel_str,
                &text,
                &mut violations,
                &mut advisories,
            );
        }
    }
    (scanned, violations, advisories)
}

fn ratchet_metric_count(text: &str, kind: &str) -> i64 {
    match kind {
        "bytes" => text.len() as i64,
        "lines" => text.lines().count() as i64,
        _ => text.matches(kind).count() as i64,
    }
}

fn eval_ratchet_path(
    book: &CanonBook,
    spec: &RatchetSpec,
    full_path: &Path,
    display_rel: &str,
    breaches: &mut Vec<Value>,
) {
    let (key, _, kind, max, source_file) = spec;
    if let Ok(text) = fs::read_to_string(full_path) {
        let count = ratchet_metric_count(&text, kind);
        if book
            .check(&CanonMux, key, &CanonInput::Count(count))
            .is_err()
        {
            breaches.push(json!({
                "file": display_rel,
                "kind": kind,
                "count": count,
                "max": max,
                "over": count - (*max as i64),
                "source": source_file,
            }));
        }
    }
}

fn scan_project_ratchets(project: &Path, book: &CanonBook, ratchets: &[RatchetSpec]) -> Vec<Value> {
    let mut breaches = Vec::new();
    for spec in ratchets {
        let target = project.join(&spec.1);
        if target.is_file() {
            eval_ratchet_path(book, spec, &target, &spec.1, &mut breaches);
        } else if target.is_dir() {
            for entry in repo_walker(&target).flatten() {
                if entry.file_type().is_some_and(|ft| ft.is_file())
                    && let Ok(rel) = entry.path().strip_prefix(project)
                {
                    let rel_str = rel.to_string_lossy().replace('\\', "/");
                    if !rel_str.ends_with(".exert-tmp") {
                        eval_ratchet_path(book, spec, entry.path(), &rel_str, &mut breaches);
                    }
                }
            }
        }
    }
    breaches
}

pub fn parse_stdin_facts(raw: &str) -> Result<BTreeMap<String, i64>, String> {
    let mut out = BTreeMap::new();
    for (idx, line) in raw.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some((k, v)) = trimmed.split_once(',').or_else(|| trimmed.split_once('=')) else {
            return Err(format!("FACT_PARSE_ERROR line {}: '{trimmed}'", idx + 1));
        };
        let key = k.trim();
        let val = v.trim().parse::<i64>().map_err(|_| {
            format!(
                "FACT_PARSE_ERROR line {}: '{key}' value '{}' must be int",
                idx + 1,
                v.trim()
            )
        })?;
        out.insert(key.to_string(), val);
    }
    Ok(out)
}

pub fn evaluate_stdin_facts(
    store: &ExertStore,
    book: &CanonBook,
    provided: &BTreeMap<String, i64>,
) -> (Vec<String>, Vec<String>) {
    let mut lines = Vec::new();
    let mut errors = Vec::new();
    let mux = CanonMux;
    for f in store.facts.iter().filter(|f| f.toggle != 0) {
        let Some(&val) = provided.get(&f.id) else {
            lines.push(format!("{},404,E_FACT_MISSING,", f.id));
            errors.push(format!(
                "FACT_MISSING [{}] (expected in [{}..={}], source: {})",
                f.id, f.min, f.max, f.source_file
            ));
            continue;
        };
        let key = format!("fact:{}", f.id);
        match book.check(&mux, &key, &CanonInput::Count(val)) {
            Ok(_) => lines.push(format!("{},0,,{val}", f.id)),
            Err(e) => {
                lines.push(format!("{},{},{},{val}", f.id, e.code, e.err));
                errors.push(format!(
                    "FACT_FAILED [{}] value {val} outside [{}..={}] (source: {})",
                    f.id, f.min, f.max, f.source_file
                ));
            }
        }
    }
    (lines, errors)
}

fn execute_shell_gates(
    project: &Path,
    store: &ExertStore,
    otel: &OtelClient,
    errors: &mut Vec<String>,
) {
    let vcs = VcsKind::detect(project);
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
            &format!("exert.gate.{}", g.id),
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
}

fn format_law_diag(v: &Value) -> String {
    format!(
        "{}:{} [law/{}] {} — {} ({})\n{}",
        v["file"].as_str().unwrap_or(""),
        v["line"].as_u64().unwrap_or(0),
        v["law_id"].as_str().unwrap_or(""),
        v["title"].as_str().unwrap_or(""),
        v["spec"].as_str().unwrap_or(""),
        v["source"].as_str().unwrap_or(""),
        v["snippet"].as_str().unwrap_or(""),
    )
}

pub fn run_all_gates(project: &Path, store: &ExertStore, otel: &OtelClient) -> Verdict {
    run_all_gates_with_facts(project, store, otel, None)
}

pub fn run_all_gates_with_facts(
    project: &Path,
    store: &ExertStore,
    otel: &OtelClient,
    stdin_facts: Option<&BTreeMap<String, i64>>,
) -> Verdict {
    let t0 = timestamp_ns();
    let missing: Vec<String> = store
        .gates
        .iter()
        .filter(|g| g.toggle != 0 && !command_available(project, &g.cmd[0]))
        .map(|g| {
            format!(
                "GATE_CMD_MISSING [{}]: '{}' not found in PATH or project",
                g.id, g.cmd[0]
            )
        })
        .collect();
    if !missing.is_empty() {
        otel.emit_span("exert.ci", t0, timestamp_ns(), false, json!([]));
        return Verdict {
            ok: false,
            errors: missing,
            advisories: Vec::new(),
            fact_lines: Vec::new(),
        };
    }

    let (book, mut errors, law_keys, ratchets) = store.compile_gate_book();
    let mut fact_lines = Vec::new();
    if let Some(provided) = stdin_facts {
        let (fl, ferrs) = evaluate_stdin_facts(store, &book, provided);
        fact_lines = fl;
        errors.extend(ferrs);
    }

    let (_, viols, advs) = scan_project_laws(project, store, &book, &law_keys, None);
    errors.extend(viols.iter().map(format_law_diag));
    let advisories: Vec<String> = advs.iter().map(format_law_diag).collect();
    for b in scan_project_ratchets(project, &book, &ratchets) {
        errors.push(format!(
            "{}:1 [ratchet/{}] count {} exceeds ceiling {} (source: {}) [+{} over]",
            b["file"].as_str().unwrap_or(""),
            b["kind"].as_str().unwrap_or(""),
            b["count"].as_i64().unwrap_or(0),
            b["max"].as_u64().unwrap_or(0),
            b["source"].as_str().unwrap_or(""),
            b["over"].as_i64().unwrap_or(0),
        ));
    }

    execute_shell_gates(project, store, otel, &mut errors);
    let ok = errors.is_empty();
    otel.emit_span("exert.ci", t0, timestamp_ns(), ok, json!([]));
    for adv in &advisories {
        otel.emit_log("WARN", adv);
    }
    if !ok {
        otel.emit_log("ERROR", &errors.join("\n"));
    }
    Verdict {
        ok,
        errors,
        advisories,
        fact_lines,
    }
}

pub fn dry_run_store(project: &Path, store: &ExertStore, max_files: usize) -> Value {
    let (book, compile_errors, law_keys, ratchets) = store.compile_gate_book();
    let (scanned_files, violations, advisories) =
        scan_project_laws(project, store, &book, &law_keys, Some(max_files));
    let ratchet_breaches = scan_project_ratchets(project, &book, &ratchets);
    json!({
        "dry_run": true,
        "staged_to_disk": false,
        "scanned_files": scanned_files,
        "compile_errors": compile_errors,
        "gate_violations": violations,
        "advisories": advisories,
        "ratchet_breaches": ratchet_breaches,
        "would_pass": compile_errors.is_empty() && violations.is_empty() && ratchet_breaches.is_empty(),
    })
}
