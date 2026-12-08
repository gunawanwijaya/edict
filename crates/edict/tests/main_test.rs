use std::fs;
use std::io::Write;
use std::process::{Command, Stdio};

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_edict")
}

#[test]
fn bare_edict_cli_files_stdin_bom_and_exit_codes() {
    let dir = std::env::temp_dir().join("edict_v04_cli_test");
    let _ = fs::create_dir_all(&dir);
    let rules = dir.join("rules.csv");
    let facts = dir.join("facts.csv");
    let utf16 = dir.join("utf16.csv");
    let bad_csv = dir.join("bad.csv");

    fs::write(&rules, "id,on,op,args\ncap,1,within,1..10\n").unwrap();
    fs::write(&facts, "\u{feff}# comment\ncap,5\n").unwrap();
    fs::write(&utf16, [0xFF, 0xFE, b'i', 0x00]).unwrap();
    fs::write(&bad_csv, "id,unknown\na,1\n").unwrap();

    // No args -> exit 2
    assert_eq!(Command::new(bin()).status().unwrap().code(), Some(2));
    // UTF-16 -> exit 2
    assert_eq!(
        Command::new(bin()).arg(&utf16).status().unwrap().code(),
        Some(2)
    );
    // Bad CSV -> exit 2
    assert_eq!(
        Command::new(bin()).arg(&bad_csv).status().unwrap().code(),
        Some(2)
    );
    // Missing rules -> exit 2
    assert_eq!(
        Command::new(bin())
            .arg(dir.join("nope.csv"))
            .status()
            .unwrap()
            .code(),
        Some(2)
    );
    // File facts pass -> exit 0
    assert_eq!(
        Command::new(bin())
            .args([&rules, &facts])
            .status()
            .unwrap()
            .code(),
        Some(0)
    );

    // Stdin fail + syntax error -> exit 1
    let mut child = Command::new(bin())
        .arg(&rules)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"bad_line\ncap,99\n")
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains(",12,E_FACT_SYNTAX,"));
    assert!(stdout.contains("cap,3,E_WITHIN,99"));
}
