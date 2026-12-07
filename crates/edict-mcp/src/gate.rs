mod vcs;

pub use vcs::VcsKind;

use crate::model::{EdictStore, LawMode};
use crate::otel::{OtelClient, timestamp_ns};
use edict::{BareOps, EdictErr, EdictResult, Law, LawBook, Validator, op_equal, op_within};
use ignore::WalkBuilder;
use regex::Regex;
use serde_json::json;
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::process::Command;

pub struct Verdict {
    pub ok: bool,
    pub errors: Vec<String>,
    pub advisories: Vec<String>,
}

enum McpRule {
    Bounds(i64, i64),
    ForbidRegex {
        inc: Regex,
        exc: Option<Regex>,
        pat: Regex,
    },
}

#[derive(Clone)]
enum McpInput<'a> {
    Count(i64),
    File { rel: &'a str, text: &'a str },
}

#[derive(Debug, Clone)]
enum McpResp {
    Pass,
    RegexHit { line_no: usize },
}

impl From<&McpInput<'_>> for McpResp {
    fn from(_: &McpInput<'_>) -> Self {
        Self::Pass
    }
}

impl BareOps<McpInput<'_>> for McpRule {
    fn eq_check(&self, user: &McpInput<'_>) -> Result<bool, &'static str> {
        match (self, user) {
            (Self::Bounds(lo, hi), McpInput::Count(n)) => Ok(op_equal(lo, hi) && op_equal(lo, n)),
            _ => Err("E_EQ_TYPE"),
        }
    }

    fn within_check(&self, user: &McpInput<'_>) -> Result<bool, &'static str> {
        match (self, user) {
            (Self::Bounds(lo, hi), McpInput::Count(n)) => op_within(lo, hi, n),
            _ => Err("E_WITHIN_TYPE"),
        }
    }
}

struct McpMux;

impl Validator<McpRule, McpInput<'_>, McpResp> for McpMux {
    fn validate(&self, op: &str, args: &McpRule, user: &McpInput<'_>) -> EdictResult<McpResp> {
        match (op, args, user) {
            (
                "law.forbid_regex",
                McpRule::ForbidRegex { inc, exc, pat },
                McpInput::File { rel, text },
            ) => {
                if !inc.is_match(rel) || exc.as_ref().is_some_and(|e| e.is_match(rel)) {
                    return Ok(McpResp::Pass);
                }
                if let Some(m) = pat.find(text) {
                    let line_no = text[..m.start()].bytes().filter(|&b| b == b'\n').count() + 1;
                    return Err(EdictErr {
                        code: 10,
                        err: "E_LAW_REGEX",
                        resp: Some(McpResp::RegexHit { line_no }),
                    });
                }
                Ok(McpResp::Pass)
            }
            _ => edict::validate(op, args, user),
        }
    }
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
    let (mut errors, mut advisories) = (Vec::new(), Vec::new());
    let vcs = VcsKind::detect(project);

    for g in store.gates.iter().filter(|g| g.toggle != 0) {
        if !command_available(project, &g.cmd[0]) {
            errors.push(format!(
                "GATE_CMD_MISSING [{}]: '{}' not found in PATH or project",
                g.id, g.cmd[0]
            ));
        }
    }
    if !errors.is_empty() {
        otel.emit_span("edict.ci", t0, timestamp_ns(), false, json!([]));
        return Verdict {
            ok: false,
            errors,
            advisories,
        };
    }

    let mut book = LawBook::new();
    let mux = McpMux;
    let mut active_laws = Vec::new();

    for (idx, law) in store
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
                let key = format!("law:{idx}");
                let _ = book.amend([Law {
                    id: key.clone(),
                    on: 1,
                    op: "law.forbid_regex".into(),
                    args: McpRule::ForbidRegex { inc, exc, pat },
                }]);
                active_laws.push((key, law));
            }
            _ => errors.push(format!(
                "LAW_REGEX_INVALID [{}]: check include/exclude/pattern",
                law.id
            )),
        }
    }

    if !active_laws.is_empty() {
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
            let inp = McpInput::File {
                rel: &rel_str,
                text: &text,
            };
            for (key, law) in &active_laws {
                if let Err(EdictErr {
                    resp: Some(McpResp::RegexHit { line_no }),
                    ..
                }) = book.check(&mux, key, &inp)
                {
                    let msg = format!(
                        "{rel_str}:{line_no} [law/{}] {} — {} ({})",
                        law.id, law.title, law.spec, law.source_file
                    );
                    if law.mode == LawMode::Gate {
                        errors.push(msg);
                    } else {
                        advisories.push(msg);
                    }
                }
            }
        }
    }

    for (idx, r) in store
        .ratchets
        .iter()
        .enumerate()
        .filter(|(_, r)| r.toggle != 0)
    {
        let key = format!("ratchet:{idx}");
        let _ = book.amend([Law {
            id: key.clone(),
            on: 1,
            op: "within".into(),
            args: McpRule::Bounds(0, r.max as i64),
        }]);
        if let Ok(text) = fs::read_to_string(project.join(&r.file)) {
            let count = text.matches(&r.kind).count() as i64;
            if book.check(&mux, &key, &McpInput::Count(count)).is_err() {
                errors.push(format!(
                    "{}:1 [ratchet/{}] count {} exceeds ceiling {} (source: {})",
                    r.file, r.kind, count, r.max, r.source_file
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
                errors.push(format!(
                    "GATE_FAILED [{}] (exit {:?}): {}{}",
                    g.id,
                    o.status.code(),
                    String::from_utf8_lossy(&o.stderr).trim(),
                    String::from_utf8_lossy(&o.stdout).trim()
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
