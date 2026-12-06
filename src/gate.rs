use crate::model::{EdictStore, LawMode};
use crate::otel::{OtelClient, timestamp_ns};
use ignore::WalkBuilder;
use regex::Regex;
use serde_json::json;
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
    let Some(paths) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&paths).any(|dir| dir.join(bin).is_file())
}

pub fn run_all_gates(project: &Path, store: &EdictStore, otel: &OtelClient) -> Verdict {
    let t0 = timestamp_ns();
    let mut errors = Vec::new();
    let mut advisories = Vec::new();
    let vcs = VcsKind::detect(project);

    // 1. Pre-flight: verify every active gate command exists before running anything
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

    // 2. Compile & run active laws (including .github/ and .edict/mcp/, excluding VCS & .edict canon/cache)
    let mut compiled_laws = Vec::new();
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
            (Ok(inc), Ok(exc), Ok(pat)) => compiled_laws.push((law, inc, exc, pat)),
            _ => errors.push(format!(
                "LAW_REGEX_INVALID [{}]: check include/exclude/pattern",
                law.id
            )),
        }
    }

    if !compiled_laws.is_empty() {
        let walker = WalkBuilder::new(project)
            .hidden(false)
            .filter_entry(|e| {
                !matches!(
                    e.file_name().to_str(),
                    Some(".git" | ".jj" | ".hg" | ".svn")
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
            if rel_str.starts_with(".edict/") && !rel_str.starts_with(".edict/mcp/") {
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

    // 3. Enforce active ratchets
    for r in store.ratchets.iter().filter(|r| r.toggle != 0) {
        let p = project.join(&r.file);
        if let Ok(text) = fs::read_to_string(&p) {
            let count = text.matches(&r.kind).count() as u64;
            if count > r.max {
                errors.push(format!(
                    "{}:1 [ratchet/{}] count {} exceeds ceiling {} (source: {})",
                    r.file, r.kind, count, r.max, r.source_file
                ));
            }
        }
    }

    // 4. Run active read-only gates with before/after worktree snapshot
    let before = vcs.status_snapshot(project);
    for g in store.gates.iter().filter(|g| g.toggle != 0) {
        let g0 = timestamp_ns();
        let out = Command::new(&g.cmd[0])
            .args(&g.cmd[1..])
            .current_dir(project)
            .output();
        let ok = match out {
            Ok(o) if o.status.success() => true,
            Ok(o) => {
                let stderr = String::from_utf8_lossy(&o.stderr);
                let stdout = String::from_utf8_lossy(&o.stdout);
                errors.push(format!(
                    "GATE_FAILED [{}] (exit {:?}): {}{}",
                    g.id,
                    o.status.code(),
                    stdout.trim(),
                    stderr.trim()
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

    let after = vcs.status_snapshot(project);
    if vcs != VcsKind::None && before != after {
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
