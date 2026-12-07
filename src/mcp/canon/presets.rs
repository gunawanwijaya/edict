use serde_json::json;
use std::path::Path;

pub(crate) fn detect_preset_seeds(project: &Path) -> (Vec<String>, Vec<String>) {
    let mut signals = Vec::new();
    let mut rows = vec![
        json!([
            0,
            "law",
            "sec/no-private-keys",
            "gate",
            ".*",
            "^$",
            "-----BEGIN [A-Z ]*PRIVATE\x20KEY-----",
            "No committed private keys",
            "Move secrets to env or vault"
        ])
        .to_string(),
        json!([
            0,
            "tool",
            "verify",
            "Run edict governance gate",
            {},
            ["edict", "--ci"]
        ])
        .to_string(),
    ];
    if project.join("Cargo.toml").is_file() {
        signals.push("rust".to_string());
        rows.push(
            json!([
                0,
                "law",
                "rust/no-\x75nsafe",
                "gate",
                "^src/.*\\.rs$",
                "tests?\\.rs$",
                "\\b\x75nsafe\\b",
                "Forbid \x75nsafe Rust",
                "Confine FFI or use safe abstractions"
            ])
            .to_string(),
        );
        rows.push(json!([0, "gate", "cargo-test", ["cargo", "test", "--quiet"], 120]).to_string());
    }
    if project.join("package.json").is_file() {
        signals.push("node".to_string());
        rows.push(
            json!([
                0,
                "law",
                "sec/no-\x65val",
                "gate",
                "\\.(m?js|ts|tsx)$",
                "node_modules",
                "\\b\x65val\\s*\\(|new\\s+Function\\s*\\(",
                "No dynamic JS \x65val",
                "Use static code paths"
            ])
            .to_string(),
        );
        rows.push(
            json!([
                0,
                "law",
                "sec/no-innerhtml",
                "gate",
                "\\.(m?js|ts|tsx)$",
                "node_modules",
                "\\.inner\x48TML\\s*=",
                "No inner\x48TML assignment",
                "Use DOM createElement / textContent"
            ])
            .to_string(),
        );
    }
    if project.join("go.mod").is_file() {
        signals.push("go".to_string());
        rows.push(json!([0, "gate", "go-test", ["go", "test", "./..."], 120]).to_string());
    }
    if project.join("pyproject.toml").is_file() {
        signals.push("python".to_string());
        rows.push(
            json!([
                0,
                "law",
                "sec/no-py-\x65val",
                "gate",
                "\\.py$",
                "^tests/",
                "\\b(\x65val|\x65xec)\\s*\\(",
                "No Python \x65val/\x65xec",
                "Use safe parsers"
            ])
            .to_string(),
        );
    }
    if project.join("Makefile").is_file() {
        signals.push("make".to_string());
    }
    (signals, rows)
}
