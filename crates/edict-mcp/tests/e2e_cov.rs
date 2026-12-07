#![forbid(unsafe_code)]

use std::path::Path;
use std::process::Command;

#[test]
#[ignore]
fn e2e_suite_for_coverage() {
    let bin = env!("CARGO_BIN_EXE_edict-mcp");
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("workspace root");

    let status = Command::new("sh")
        .arg("./tests/e2e.sh")
        .current_dir(repo_root)
        .env("EDICT_BIN", bin)
        .status()
        .expect("failed to spawn tests/e2e.sh");

    assert!(status.success(), "tests/e2e.sh exited with {status}");
}
