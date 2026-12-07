use super::save::{LineOp, atomic_write, flip_line_toggle};
use super::{build_edict_payload, shard_files};
use crate::mcp::upstream::UpstreamPool;
use crate::model::{CanonLocation, EdictStore};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

pub(crate) fn write_and_validate(
    project: &Path,
    canon_target: &Path,
    loc: &mut CanonLocation,
    upstreams: &UpstreamPool,
    line_ops: &BTreeMap<String, BTreeMap<usize, LineOp>>,
    inserts: &BTreeMap<String, Vec<String>>,
) -> (u16, Value) {
    let _ = shard_files;
    let mut targets: Vec<String> = line_ops.keys().chain(inserts.keys()).cloned().collect();
    targets.sort();
    targets.dedup();
    let (mut originals, mut patched) = (
        BTreeMap::<PathBuf, Option<String>>::new(),
        BTreeMap::<PathBuf, String>::new(),
    );
    for src in targets {
        let path = loc.dir.join(&src);
        let existed = path.is_file();
        let raw = if existed {
            match fs::read_to_string(&path) {
                Ok(r) => r,
                Err(_) => return (500, json!({"error": format!("Failed to read {src}")})),
            }
        } else if !loc.exists && src == loc.root_file {
            "[\"builtin:v0\"]\n".to_string()
        } else {
            return (500, json!({"error": format!("Failed to read {src}")}));
        };
        let trailing_nl = raw.ends_with('\n');
        let mut lines: Vec<String> = raw.split('\n').map(String::from).collect();
        if trailing_nl && lines.last().is_some_and(String::is_empty) {
            lines.pop();
        }
        if let Some(ops) = line_ops.get(&src) {
            for (&line_no, op) in ops.iter().rev() {
                if line_no == 0 || line_no > lines.len() {
                    return (
                        400,
                        json!({"error": format!("Line {line_no} out of range in {src}")}),
                    );
                }
                match op {
                    LineOp::Toggle(next) => {
                        let cur = &lines[line_no - 1];
                        let has_cr = cur.ends_with('\r');
                        match flip_line_toggle(cur.strip_suffix('\r').unwrap_or(cur), *next) {
                            Ok(mut u) => {
                                if has_cr {
                                    u.push('\r');
                                }
                                lines[line_no - 1] = u;
                            }
                            Err(msg) => {
                                return (400, json!({"error": format!("{src}:{line_no}: {msg}")}));
                            }
                        }
                    }
                    LineOp::Replace(new_raw) => {
                        let has_cr = lines[line_no - 1].ends_with('\r');
                        let mut u = new_raw.clone();
                        if has_cr {
                            u.push('\r');
                        }
                        lines[line_no - 1] = u;
                    }
                    LineOp::Delete => {
                        lines.remove(line_no - 1);
                    }
                }
            }
        }
        if let Some(to_append) = inserts.get(&src) {
            lines.extend(to_append.iter().cloned());
        }
        let mut out = lines.join("\n");
        if trailing_nl || !existed {
            out.push('\n');
        }
        originals.insert(path.clone(), existed.then_some(raw));
        patched.insert(path, out);
    }

    for (path, content) in &patched {
        if let Err(e) = atomic_write(path, content) {
            return (500, json!({"error": e}));
        }
    }
    loc.exists = loc.root_path().is_file();
    if let Err(e) = EdictStore::load_location(loc) {
        for (path, orig) in &originals {
            match orig {
                Some(prev) => {
                    let _ = fs::write(path, prev);
                }
                None => {
                    let _ = fs::remove_file(path);
                }
            }
        }
        return (
            422,
            json!({"error": format!("Schema validation failed (rolled back): {e}")}),
        );
    }
    (200, build_edict_payload(project, canon_target, upstreams))
}
