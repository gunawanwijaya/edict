mod vcs;

pub use vcs::VcsKind;

use crate::model::{EdictStore, LawMode};
use crate::otel::{OtelClient, timestamp_ns};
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

fn compile_laws<'a>(
    store: &'a EdictStore,
    errors: &mut Vec<String>,
) -> Vec<(&'a crate::model::LawRow, Regex, Regex, Regex)> {
    let mut out = Vec::new();
    for law in store
        .laws
        .iter()
        .filter(|l| l.toggle != 0 && !l.pattern.is_empty())
    {
        match (
            Regex::new(&law.include),
            Regex::new(&law.exclude),
            Regex::new(&law.pattern),
        ) {
            (Ok(inc), Ok(exc), Ok(pat)) => out.push((law, inc, exc, pat)),
            _ => errors.push(format!(
                "LAW_REGEX_INVALID [{}]: check include/exclude/pattern",
                law.id
            )),
        }
    }
    out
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

    let compiled_laws = compile_laws(store, &mut errors);
    if !compiled_laws.is_empty() {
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
            for (law, inc, exc, pat) in &compiled_laws {
                if !inc.is_match(&rel_str)
                    || (!law.exclude.is_empty() && law.exclude != "^$" && exc.is_match(&rel_str))
                {
                    continue;
                }
                if let Some(m) = pat.find(&text) {
                    let line_no = text[..m.start()].bytes().filter(|&b| b == b'\n').count() + 1;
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

    for r in store.ratchets.iter().filter(|r| r.toggle != 0) {
        if let Ok(text) = fs::read_to_string(project.join(&r.file)) {
            let count = text.matches(&r.kind).count() as u64;
            if count > r.max {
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
