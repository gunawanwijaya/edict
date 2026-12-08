#![cfg(feature = "cli")]
#![forbid(unsafe_code)]

use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

fn temp_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("edict-cli-{tag}-{}-{nanos}", std::process::id()));
    fs::create_dir_all(&dir).expect("mkdir");
    dir
}

#[test]
fn bare_edict_cli_files_stdin_bom_and_exit_codes() {
    let bin = env!("CARGO_BIN_EXE_edict");
    let dir = temp_dir("e2e");

    // 1. Missing arguments -> exit code 2
    assert_eq!(Command::new(bin).status().expect("no args").code(), Some(2));

    // 2. UTF-16 BOM -> rejected fail-closed with exit code 2
    let utf16_rules = dir.join("utf16.csv");
    fs::write(&utf16_rules, b"\xFF\xFEid,on,op,args\n").expect("write utf16");
    let u16_out = Command::new(bin)
        .arg(&utf16_rules)
        .output()
        .expect("run utf16");
    assert_eq!(u16_out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&u16_out.stderr).contains("E_UTF16_UNSUPPORTED_USE_UTF8"));

    // 3. 6-column rules.csv + positional facts.csv -> exit code 0
    let rules = dir.join("rules.csv");
    let facts = dir.join("facts.csv");
    fs::write(
        &rules,
        "id,on,op,args,edges,vec\n\
         pos.currency,1,equal,IDR,requires:cafe.cap,\n\
         cafe.cap,1,within,0..500000,,3:10|7:20\n\
         legacy.rule,0,equal,OFF,,\n",
    )
    .expect("rules");
    fs::write(&facts, "# check\npos.currency,IDR\ncafe.cap,250000\n").expect("facts");

    let ok_out = Command::new(bin)
        .args([&rules, &facts])
        .output()
        .expect("run ok");
    assert!(ok_out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&ok_out.stdout),
        "0,,IDR\n0,,250000\n"
    );

    // 4. Stdin streaming: UTF-8 BOM + syntax error + exceeded bounds -> exit code 1
    let mut child = Command::new(bin)
        .arg(&rules)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn stdin");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all("\u{feff}bad_line_without_comma\ncafe.cap,10000000\n".as_bytes())
        .expect("write stdin");
    let fail_out = child.wait_with_output().expect("wait");
    assert_eq!(fail_out.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&fail_out.stdout);
    assert!(stdout.contains("12,E_FACT_SYNTAX,") && stdout.contains("3,E_WITHIN,10000000"));

    let _ = fs::remove_dir_all(&dir);
}
