#![forbid(unsafe_code)]

use edict_mcp::canon::{CanonLocation, EdictStore};
use edict_mcp::gates::{VcsKind, dry_run_store, parse_stdin_facts, run_all_gates_with_facts};
use edict_mcp::otel::OtelClient;
use edict_mcp::query::execute_edict_query;
use serde_json::{Value, json};
use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

struct OtelSink {
    url: String,
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
}

impl OtelSink {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind otel");
        let addr = listener.local_addr().expect("otel addr");
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        thread::spawn(move || {
            for mut s in listener.incoming().flatten() {
                if stop_bg.load(Ordering::Relaxed) {
                    break;
                }
                let _ = s.set_read_timeout(Some(Duration::from_millis(50)));
                let mut buf = [0_u8; 2048];
                let _ = s.read(&mut buf);
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n");
            }
        });
        Self {
            url: format!("http://{addr}"),
            addr,
            stop,
        }
    }
}

impl Drop for OtelSink {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = TcpStream::connect_timeout(&self.addr, Duration::from_millis(25));
    }
}

fn temp_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let id = std::process::id();
    let dir = std::env::temp_dir().join(format!("edict-gates-t-{tag}-{id}-{nanos}"));
    fs::create_dir_all(&dir).expect("mkdir");
    dir
}

#[test]
fn vcs_detection_query_facts_and_in_process_gates() {
    let tmp = temp_dir("unit");
    for (marker, expected) in [(".jj", "jj"), (".hg", "hg"), (".svn", "svn")] {
        let sub = tmp.join(marker.trim_start_matches('.'));
        fs::create_dir_all(sub.join(marker)).expect("vcs dir");
        assert_eq!(VcsKind::detect(&sub).as_str(), expected);
    }
    assert_eq!(VcsKind::detect(&tmp).as_str(), "none");

    fs::create_dir_all(tmp.join("src")).expect("mkdir src");
    fs::write(tmp.join("src/lib.rs"), "pub fn clean() {}\n").expect("rs");
    let canon = tmp.join(".edict.jsonl");
    fs::write(
        &canon,
        "[\"builtin:v0\"]\n\
         [1,\"law\",\"sec/keys\",\"gate\",\".*\",\"^$\",\"PRIVATE_KEY\",\"No keys\",\"Vault\"]\n\
         [1,\"ratchet\",\"lines\",\"src/lib.rs\",10]\n\
         [1,\"ratchet\",\"bytes\",\"src\",1024]\n\
         [1,\"fact\",\"fmt.exit\",0,0]\n\
         [1,\"fact\",\"cov.lines_bps\",7000,10000]\n",
    )
    .expect("canon");

    let store = EdictStore::load_location(&CanonLocation::from_path(&canon)).expect("load");
    let ok_facts = parse_stdin_facts("fmt.exit,0\ncov.lines_bps=8800\n").expect("parse");
    let v_ok = run_all_gates_with_facts(&tmp, &store, &OtelClient::from_env(), Some(&ok_facts));
    assert!(
        v_ok.ok
            && v_ok
                .fact_lines
                .contains(&"cov.lines_bps,0,,8800".to_string())
    );

    let bad_facts = parse_stdin_facts("fmt.exit,1\n").expect("parse bad");
    let v_bad = run_all_gates_with_facts(&tmp, &store, &OtelClient::from_env(), Some(&bad_facts));
    assert!(
        !v_bad.ok
            && v_bad
                .fact_lines
                .iter()
                .any(|l| l.contains("E_FACT_MISSING"))
    );
    assert!(parse_stdin_facts("broken_line").is_err());

    assert_eq!(
        dry_run_store(&tmp, &store, 25)["would_pass"],
        Value::Bool(true)
    );
    assert_eq!(
        execute_edict_query(&store, &json!({"query": "keys", "depth": 1})).expect("q")["mode"],
        "vector_graph"
    );
    assert_eq!(
        execute_edict_query(&store, &json!({"root_id": "law:sec/keys", "depth": 2})).expect("s")["mode"],
        "subgraph"
    );
    assert_eq!(
        execute_edict_query(&store, &json!({})).expect("sum")["mode"],
        "summary"
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn cli_flags_shards_ratchets_and_otel_export() {
    let bin = env!("CARGO_BIN_EXE_edict-mcp");
    let otel = OtelSink::start();

    assert!(
        Command::new(bin)
            .arg("--version")
            .output()
            .expect("v")
            .status
            .success()
    );
    assert!(
        Command::new(bin)
            .arg("--help")
            .output()
            .expect("h")
            .status
            .success()
    );
    assert_eq!(
        Command::new(bin)
            .arg("--unknown-xyz")
            .output()
            .expect("b")
            .status
            .code(),
        Some(2)
    );

    let tmp = temp_dir("cli");
    let proj = tmp.join("proj");
    fs::create_dir_all(proj.join("src")).expect("mkdir src");
    fs::create_dir_all(proj.join("shards")).expect("mkdir shards");
    fs::write(proj.join("src/multi.txt"), "alpha\nbeta\ngamma\n").expect("multi");

    let shard_rows = [
        r#"[1,"decision",1,"Flat","Agent","Files","2026-12-09"]"#,
        r#"[1,"ratchet","lines","src/multi.txt",1]"#,
        r#"[1,"ratchet","bytes","src",5]"#,
        r#"[1,"law","bad/re","gate",".*","^$","[unclosed","Bad","Fix"]"#,
        r#"[1,"gate","fail-g",["rustc","--invalid-flag-edict"],5]"#,
    ];
    fs::write(proj.join("shards/core.jsonl"), shard_rows.join("\n")).expect("shard");
    let root_rows = [
        r#"["builtin:v0",{"core":"shards/core.jsonl"}]"#,
        r#"[1,"law","txt/m","gate","^src/.*\\.txt$","^$","alpha\\nbeta","M","S"]"#,
    ];
    fs::write(proj.join(".edict.jsonl"), root_rows.join("\n")).expect("root");

    let run = Command::new(bin)
        .arg("check")
        .arg(proj.join(".edict.jsonl"))
        .arg("--no-color")
        .env("OTEL_EXPORTER_OTLP_ENDPOINT", &otel.url)
        .env("EDICT_PYROSCOPE_ENDPOINT", &otel.url)
        .output()
        .expect("check run");
    assert!(!run.status.success());
    let stderr = String::from_utf8_lossy(&run.stderr);
    for expected in [
        "LAW_REGEX_INVALID",
        "multiline match",
        "[ratchet/lines]",
        "[ratchet/bytes]",
        "GATE_FAILED",
    ] {
        assert!(stderr.contains(expected), "missing {expected}");
    }

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn cli_piped_facts_and_missing_gate_cmd() {
    let bin = env!("CARGO_BIN_EXE_edict-mcp");
    let tmp = temp_dir("facts");
    let proj = tmp.join("proj");
    fs::create_dir_all(&proj).expect("mkdir proj");

    fs::write(
        proj.join(".edict.jsonl"),
        "[\"builtin:v0\"]\n[1,\"fact\",\"cov.lines_bps\",7000,10000]\n",
    )
    .expect("fact canon");
    let mut child = Command::new(bin)
        .arg(proj.join(".edict.jsonl"))
        .arg("--ci")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn fact check");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(b"cov.lines_bps,8500\n")
        .expect("write fact");
    let fact_out = child.wait_with_output().expect("wait fact");
    assert!(fact_out.status.success());
    assert!(String::from_utf8_lossy(&fact_out.stdout).contains("cov.lines_bps,0,,8500"));

    fs::write(
        proj.join(".edict.jsonl"),
        "[\"builtin:v0\"]\n[1,\"gate\",\"m\",[\"./no-bin\"],5]\n",
    )
    .expect("missing gate");
    let miss = Command::new(bin).arg(&proj).output().expect("miss");
    assert!(!miss.status.success());
    assert!(String::from_utf8_lossy(&miss.stderr).contains("GATE_CMD_MISSING"));

    let _ = fs::remove_dir_all(&tmp);
}
