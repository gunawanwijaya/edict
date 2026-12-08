#![forbid(unsafe_code)]

use edict_mcp::canon::EdictStore;
use edict_mcp::conformant::{ConformanceExtension, ConformantMcp, LiveMcp};
use edict_mcp::otel::OtelClient;
use edict_mcp::rpc::{RpcEnv, handle_jsonrpc_ext};
use edict_mcp::upstream::{UpstreamPool, is_allowed};
use serde_json::{Value, json};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

fn temp_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let id = std::process::id();
    let dir = std::env::temp_dir().join(format!("edict-rpc-t-{tag}-{id}-{nanos}"));
    fs::create_dir_all(&dir).expect("mkdir");
    dir
}

fn run_stdio_batch(bin: &str, proj: &Path, lines: &[&str]) -> String {
    let mut child = Command::new(bin)
        .args(["serve", "--stdio"])
        .arg(proj)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn stdio");
    let payload = format!("{}\n", lines.join("\n"));
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(payload.as_bytes())
        .expect("write batch");
    let out = child.wait_with_output().expect("wait stdio");
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn live_mcp_and_allowlists() {
    assert!(is_allowed(&["*".into()], "anything"));
    assert!(is_allowed(&["git_*".into()], "git_status"));
    assert!(!is_allowed(&["git_*".into()], "fs_read"));

    let live = LiveMcp;
    assert!(live.extra_tools().is_empty());
    assert!(live.extra_resources().is_empty());
    assert!(live.extra_prompts().is_empty());
    assert!(live.read_extra_resource("test://static-text").is_none());

    let mut noop_notify = |_: &Value| {};
    let mut ok_client = |_: &str, _: Value| Ok(json!({"result":{"content":{"text":"hi"}}}));
    assert!(
        live.call_extra_tool("x", &json!({}), &mut noop_notify, &mut ok_client)
            .is_none()
    );
}

#[test]
fn conformant_mcp_fixtures() {
    let conf = ConformantMcp;
    assert_eq!(conf.extra_tools().len(), 14);
    assert_eq!(conf.extra_resources().len(), 3);
    assert_eq!(conf.extra_resource_templates().len(), 1);
    assert_eq!(conf.extra_prompts().len(), 4);
    assert!(
        conf.read_extra_resource("test://watched-resource")
            .is_some()
    );
    assert!(conf.get_extra_prompt("unknown", &json!({})).is_none());

    let mut ok_client = |_: &str, _: Value| Ok(json!({"result":{"content":{"text":"hi"}}}));
    let mut notes = Vec::new();
    let mut rec_notify = |v: &Value| notes.push(v.clone());
    let logged = conf.call_extra_tool(
        "test_tool_with_logging",
        &json!({}),
        &mut rec_notify,
        &mut ok_client,
    );
    assert!(logged.is_some());
    assert_eq!(notes.len(), 3);

    let mut noop_notify = |_: &Value| {};
    let mut err_client = |_: &str, _: Value| Err("no client".to_string());
    let samp_err = conf
        .call_extra_tool(
            "test_sampling",
            &json!({"arguments":{"prompt":"p"}}),
            &mut noop_notify,
            &mut err_client,
        )
        .expect("samp err");
    assert_eq!(samp_err["isError"], Value::Bool(true));
}

#[test]
fn rpc_resource_law_gating_and_tool_exec_errors() {
    let tmp = temp_dir("unit");
    let canon = tmp.join(".edict.jsonl");
    let mut store = EdictStore::empty_builtin(".edict.jsonl");
    store
        .ingest_line(
            ".edict.jsonl",
            2,
            r#"[1,"law","gate/res","gate","^secret\\.jsonl$","^$","x","Deny","No"]"#,
        )
        .expect("law");
    store
        .ingest_line(
            ".edict.jsonl",
            3,
            r#"[1,"tool","bad-bin","Fail",{},["./definitely-missing-bin-xyz"]]"#,
        )
        .expect("tool");

    let otel = OtelClient::from_env();
    let upstreams = UpstreamPool::default();
    let env = RpcEnv {
        project: &tmp,
        canon_target: &canon,
        store: &store,
        otel: &otel,
        upstreams: &upstreams,
    };
    let mut noop_notify = |_: &Value| {};
    let mut err_client = |_: &str, _: Value| Err("no client".to_string());

    let denied = handle_jsonrpc_ext(
        &json!({"jsonrpc":"2.0","id":1,"method":"resources/read","params":{"uri":"edict://secret.jsonl"}}),
        &env,
        &mut noop_notify,
        &mut err_client,
    )
    .expect("denied");
    assert_eq!(denied["error"]["code"], -32003);

    let exec_err = handle_jsonrpc_ext(
        &json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"bad-bin","arguments":{}}}),
        &env,
        &mut noop_notify,
        &mut err_client,
    )
    .expect("exec_err");
    assert_eq!(exec_err["result"]["isError"], Value::Bool(true));

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn stdio_builtin_tools_staging_and_dry_run() {
    let bin = env!("CARGO_BIN_EXE_edict-mcp");
    let tmp = temp_dir("stdio");
    let proj = tmp.join("proj");
    fs::create_dir_all(proj.join("src")).expect("mkdir src");
    fs::write(proj.join("Cargo.toml"), "# marker\n").expect("marker");
    fs::write(proj.join("src/demo.rs"), "fn d() { let bad_tok = 1; }\n").expect("rs");

    let stage_call = r#"{"jsonrpc":"2.0","id":12,"method":"tools/call","params":{"name":"edict_stage_rows","arguments":{"rows":["[1,\"law\",\"demo/tok\",\"gate\",\"^src/.*\",\"^$\",\"bad_tok\",\"No\",\"Fix\"]","[1,\"tool\",\"off-tool\",\"Off\",{},[\"echo\",\"hi\"]]"]}}}"#;
    let out1 = run_stdio_batch(
        bin,
        &proj,
        &[
            r#"{"jsonrpc":"2.0","id":1,"method":"server/discover"}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#,
            r#"{"jsonrpc":"2.0","id":3,"method":"logging/setLevel","params":{"level":"info"}}"#,
            r#"{"jsonrpc":"2.0","id":4,"method":"logging/setLevel","params":{"level":"bogus"}}"#,
            r#"{"jsonrpc":"2.0","id":5,"method":"completion/complete"}"#,
            r#"{"jsonrpc":"2.0","id":6,"method":"resources/list"}"#,
            r#"{"jsonrpc":"2.0","id":7,"method":"resources/read","params":{"uri":"edict://schema.json"}}"#,
            r#"{"jsonrpc":"2.0","id":8,"method":"resources/read","params":{"uri":"edict://../secret"}}"#,
            r#"{"jsonrpc":"2.0","id":9,"method":"resources/read","params":{"uri":"other://x"}}"#,
            r#"{"jsonrpc":"2.0","id":10,"method":"resources/read","params":{"uri":"edict://unrecorded.jsonl"}}"#,
            r#"{"jsonrpc":"2.0","id":11,"method":"tools/call","params":{"name":"edict_seed_guide","arguments":{}}}"#,
            stage_call,
        ],
    );
    for exp in [
        "\"protocolVersions\"",
        "Invalid log level",
        "403 Forbidden: illegal resource path",
        "404 Not Found: unsupported resource URI",
        "404 Not Found: unrecorded resource",
        "Staged 2 disabled",
    ] {
        assert!(out1.contains(exp), "out1 missing {exp}");
    }

    let dry_call = r#"{"jsonrpc":"2.0","id":23,"method":"tools/call","params":{"name":"edict_dry_run","arguments":{"rows":["[1,\"law\",\"sim/hit\",\"gate\",\"^src/.*\",\"^$\",\"bad_tok\",\"Hit\",\"Fix\"]"],"max_files":10}}}"#;
    let bad_ver = r#"{"jsonrpc":"2.0","id":27,"method":"ping","params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"1999-01-01"}}}"#;
    let out2 = run_stdio_batch(
        bin,
        &proj,
        &[
            r#"{"jsonrpc":"2.0","id":20,"method":"resources/read","params":{"uri":"edict://.edict.jsonl"}}"#,
            r#"{"jsonrpc":"2.0","id":21,"method":"tools/call","params":{"name":"off-tool","arguments":{}}}"#,
            r#"{"jsonrpc":"2.0","id":22,"method":"tools/call","params":{"name":"unknown-tool","arguments":{}}}"#,
            dry_call,
            r#"{"jsonrpc":"2.0","id":24,"method":"tools/call","params":{"name":"edict_dry_run","arguments":{"rows":["bad-json"]}}}"#,
            bad_ver,
            r#"{"jsonrpc":"2.0","id":28,"method":"unknown/method"}"#,
        ],
    );
    for exp in [
        "403 Forbidden: tool 'off-tool' is disabled",
        "404 Not Found: unknown tool",
        r#"\"would_pass\": false"#,
        "DRY_RUN_ROW_ERROR",
        "-32022",
    ] {
        assert!(out2.contains(exp), "out2 missing {exp}");
    }

    let _ = fs::remove_dir_all(&tmp);
}
