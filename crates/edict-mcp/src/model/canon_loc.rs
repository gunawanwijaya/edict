use super::CanonLocation;
use std::path::{Path, PathBuf};

impl CanonLocation {
    pub fn resolve(project: &Path, explicit: Option<&str>) -> Self {
        if let Some(rel) = explicit {
            let candidate = project.join(rel);
            if candidate.is_file()
                || rel.ends_with(".jsonl")
                || candidate
                    .extension()
                    .and_then(|s| s.to_str())
                    .is_some_and(|e| e == "jsonl")
            {
                let dir = candidate
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .unwrap_or(project)
                    .to_path_buf();
                let root_file = candidate
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| ".edict.jsonl".to_string());
                return Self {
                    exists: candidate.is_file(),
                    dir,
                    root_file,
                };
            }
            return Self {
                exists: candidate.join("data.jsonl").is_file(),
                dir: candidate,
                root_file: "data.jsonl".to_string(),
            };
        }
        if project.join(".edict.jsonl").is_file() {
            return Self {
                dir: project.to_path_buf(),
                root_file: ".edict.jsonl".to_string(),
                exists: true,
            };
        }
        let legacy = project.join(".edict").join("data.jsonl");
        if legacy.is_file() {
            return Self {
                dir: project.join(".edict"),
                root_file: "data.jsonl".to_string(),
                exists: true,
            };
        }
        Self {
            dir: project.to_path_buf(),
            root_file: ".edict.jsonl".to_string(),
            exists: false,
        }
    }

    pub fn from_path(target: &Path) -> Self {
        if target.is_file()
            || target
                .extension()
                .and_then(|s| s.to_str())
                .is_some_and(|e| e == "jsonl")
        {
            let dir = target
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new("."))
                .to_path_buf();
            let root_file = target
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| ".edict.jsonl".to_string());
            Self {
                exists: target.is_file(),
                dir,
                root_file,
            }
        } else {
            Self {
                exists: target.join("data.jsonl").is_file(),
                dir: target.to_path_buf(),
                root_file: "data.jsonl".to_string(),
            }
        }
    }

    pub fn root_path(&self) -> PathBuf {
        self.dir.join(&self.root_file)
    }

    pub fn ui_root(&self, project: &Path) -> PathBuf {
        if self.root_file == "data.jsonl" {
            self.dir.join("mcp")
        } else {
            project.join(".edict").join("mcp")
        }
    }
}
