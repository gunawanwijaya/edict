use crate::book_store::{CanonInput, CanonMux, CanonResp};
use crate::model::{EdictStore, LawMode};
use crate::otel::{OtelClient, timestamp_ns};
use edict::EdictErr;
use ignore::WalkBuilder;
use serde_json::json;
use std::collections::BTreeSet;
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
                    && let Some((_, _, ext)) = book.get_node(key)
                {
                    let msg = format!(
                        "{rel_str}:{line_no} [law/{}] {} — {} ({})\n{snippet}",
                        ext.meta.raw_id, ext.meta.title, ext.meta.spec, ext.meta.source_file
                    );
                    if ext.meta.mode == Some(LawMode::Gate) {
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
