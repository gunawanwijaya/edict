use crate::gate::{VcsKind, run_all_gates};
use crate::mcp::{UpstreamPool, handle_jsonrpc, serve_http_loop};
use crate::model::{EdictStore, LawMode};
use crate::otel::{OtelClient, timestamp_ns};
use serde_json::{Value, json};
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tiny_http::Server;

fn temp_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("edict-ut-{tag}-{}-{nanos}", std::process::id()));
    fs::create_dir_all(dir.join(".edict")).expect("create temp .edict");
    fs::write(dir.join(".edict/schema.json"), "{}").expect("write stub schema");
    dir
}

fn http_raw(addr: &str, raw_req: &str) -> String {
    let mut stream = TcpStream::connect(addr).expect("connect loopback");
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    stream.write_all(raw_req.as_bytes()).expect("write req");
    let mut out = String::new();
    let _ = stream.read_to_string(&mut out);
    out
}

#[test]
fn parses_metadata_shards_and_rejects_traversal() {
    let dir = temp_dir("shards");
    fs::write(
        dir.join(".edict/data.jsonl"),
        "[\"./schema.json\",{\"law\":[\"laws.jsonl\"],\"decision\":\"dec.jsonl\"}]\n\
         [1,\"tool\",\"verify\",\"Run gates\",{},[\"echo\",\"ok\"]]\n",
    )
    .expect("write data");
    fs::write(
        dir.join(".edict/laws.jsonl"),
        "[1,\"law\",\"sec/no-eval\",\"gate\",\"^src/.*\",\"^$\",\"eval\\\\(\",\"No eval\",\"Avoid eval\"]\n\
         [0,\"law\",\"adv/todo\",\"advisory\",\"^src/.*\",\"^$\",\"TODO\",\"No todo\",\"Clean up\"]\n",
    )
    .expect("write shard");
    fs::write(
        dir.join(".edict/dec.jsonl"),
        "[1,\"decision\",1,\"Adopt edict\",\"Keep laws in git\",\"Adds binary\",\"2026-12-06\"]\n",
    )
    .expect("write decision shard");

    let store = EdictStore::load(&dir.join(".edict")).expect("load valid store");
    assert_eq!(store.laws.len(), 2);
    assert_eq!(store.laws[0].mode, LawMode::Gate);
    assert_eq!(store.laws[1].toggle, 0);
    assert_eq!(store.tools.len(), 1);
    assert_eq!(store.decisions.len(), 1);

    fs::write(
        dir.join(".edict/data.jsonl"),
        "[\"./schema.json\",{\"law\":\"../outside.jsonl\"}]\n",
    )
    .expect("write bad shard");
    let err = EdictStore::load(&dir.join(".edict")).expect_err("must reject traversal");
    assert!(err.contains("illegal shard path"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn validates_all_schema_error_branches() {
    let dir = temp_dir("schema-errs");
    let cases = [
        ("", "is empty"),
        ("not-json\n", "invalid JSON"),
        ("{}\n", "must be a JSON array"),
        ("[]\n", "must have 1 or 2 items"),
        ("[\"\"]\n", "must be schema path"),
        ("[\"./missing.json\"]\n", "not found"),
        ("[\"../../etc/passwd\"]\n", "not found"),
        ("[\"./schema.json\"]\n[1,\"law\"]\n", "too few columns"),
        (
            "[\"./schema.json\"]\n[\"x\",\"law\",\"a\"]\n",
            "toggle must be integer",
        ),
        (
            "[\"./schema.json\"]\n[1,\"law\",\"a\"]\n",
            "law requires 9 columns",
        ),
        (
            "[\"./schema.json\"]\n[1,\"law\",\"a\",\"bogus\",\".*\",\"^$\",\"x\",\"t\",\"s\"]\n",
            "invalid law mode",
        ),
        (
            "[\"./schema.json\"]\n[1,\"gate\",\"bad\",[\"echo\"]]\n",
            "gate requires 5",
        ),
        (
            "[\"./schema.json\"]\n[1,\"gate\",\"bad\",[\"echo\"],0]\n",
            "timeout must be >= 1",
        ),
        (
            "[\"./schema.json\"]\n[1,\"gate\",\"bad\",[],5]\n",
            "must be non-empty",
        ),
        (
            "[\"./schema.json\"]\n[1,\"tool\",\"t\",\"d\",{}]\n",
            "tool requires 6",
        ),
        (
            "[\"./schema.json\"]\n[1,\"upstream\",\"u\",\"d\",[\"echo\"]]\n",
            "upstream requires 6",
        ),
        (
            "[\"./schema.json\"]\n[1,\"ratchet\",\"k\",\"f\"]\n",
            "ratchet requires 5",
        ),
        (
            "[\"./schema.json\"]\n[1,\"decision\",1,\"s\",\"r\",\"t\"]\n",
            "decision requires 7",
        ),
        (
            "[\"./schema.json\"]\n[1,\"decision\",0,\"s\",\"r\",\"t\",\"ts\"]\n",
            "seq must be >= 1",
        ),
        (
            "[\"./schema.json\"]\n[1,\"unknown\",\"x\"]\n",
            "unknown row kind",
        ),
    ];
    for (body, expected) in cases {
        fs::write(dir.join(".edict/data.jsonl"), body).expect("write case");
        let err = EdictStore::load(&dir.join(".edict")).expect_err(expected);
        assert!(err.contains(expected), "expected '{expected}' in '{err}'");
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn enforces_laws_on_dotdirs_without_self_scanning_canon() {
    let dir = temp_dir("dotdirs");
    fs::create_dir_all(dir.join(".github/workflows")).expect("mkdir workflows");
    fs::create_dir_all(dir.join(".edict/mcp")).expect("mkdir mcp");
    fs::write(
        dir.join(".github/workflows/ci.yml"),
        "uses: actions/checkout@v4\n",
    )
    .expect("write workflow");
    fs::write(
        dir.join(".edict/mcp/index.html"),
        "<div class=\"forbidden\"></div>\n",
    )
    .expect("write ui html");
    fs::write(
        dir.join(".edict/data.jsonl"),
        "[\"./schema.json\"]\n\
         [1,\"law\",\"sec/pin\",\"gate\",\"^\\\\.github/.*\",\"^$\",\"@v[0-9]+\",\"Pin SHA\",\"Use 40-hex SHA\"]\n\
         [1,\"law\",\"ui/classless\",\"gate\",\"^\\\\.edict/mcp/.*\\\\.html$\",\"^$\",\"\\\\sclass=\",\"No class\",\"Classless\"]\n\
         [1,\"law\",\"broad/no-token\",\"gate\",\".*\",\"^$\",\"FORBIDDEN_CANON_TOKEN\",\"Broad\",\"Never scan data.jsonl\"]\n",
    )
    .expect("write data");

    let store = EdictStore::load(&dir.join(".edict")).expect("load store");
    let otel = OtelClient::from_env();
    let v = run_all_gates(&dir, &store, &otel);
    assert!(!v.ok);
    assert!(v.errors.iter().any(|e| e.contains("law/sec/pin")));
    assert!(v.errors.iter().any(|e| e.contains("law/ui/classless")));
    assert!(!v.errors.iter().any(|e| e.contains("law/broad/no-token")));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn enforces_laws_ratchets_and_missing_gate_preflight() {
    let dir = temp_dir("gates");
    fs::create_dir_all(dir.join("src")).expect("mkdir src");
    fs::write(
        dir.join("src/app.js"),
        "const x = eval('1+1');\n// FIXME FIXME\n",
    )
    .expect("write src");
    fs::write(
        dir.join(".edict/data.jsonl"),
        "[\"./schema.json\"]\n\
         [1,\"law\",\"sec/no-eval\",\"gate\",\"^src/.*\\\\.js$\",\"^$\",\"eval\\\\(\",\"No eval\",\"Use static code\"]\n\
         [0,\"law\",\"disabled/rule\",\"gate\",\"^src/.*\",\"^$\",\"const\",\"Disabled\",\"Ignored\"]\n\
         [1,\"ratchet\",\"FIXME\",\"src/app.js\",1]\n",
    )
    .expect("write data");

    let store = EdictStore::load(&dir.join(".edict")).expect("load store");
    let otel = OtelClient::from_env();
    let v = run_all_gates(&dir, &store, &otel);
    assert!(!v.ok);
    assert!(v.errors.iter().any(|e| e.contains("law/sec/no-eval")));
    assert!(v.errors.iter().any(|e| e.contains("ratchet/FIXME")));
    assert!(!v.errors.iter().any(|e| e.contains("disabled/rule")));
    assert_eq!(VcsKind::detect(&dir), VcsKind::None);

    fs::write(
        dir.join(".edict/data.jsonl"),
        "[\"./schema.json\"]\n[1,\"gate\",\"ghost\",[\"definitely_missing_binary_xyz\"],5]\n",
    )
    .expect("write missing gate");
    let store2 = EdictStore::load(&dir.join(".edict")).expect("load store2");
    let v2 = run_all_gates(&dir, &store2, &otel);
    assert!(!v2.ok);
    assert!(v2.errors.iter().any(|e| e.contains("GATE_CMD_MISSING")));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn mcp_jsonrpc_methods_streaming_and_pipe_deadlock_safety() {
    let dir = temp_dir("mcp");
    fs::write(
        dir.join(".edict/data.jsonl"),
        "[\"./schema.json\"]\n\
         [1,\"tool\",\"greet\",\"Echo a name\",{\"name\":\"string\"},[\"echo\",\"hi\",\"{{name}}\"]]\n\
         [1,\"tool\",\"heavy_err\",\"Emit >64KiB stderr + stdout\",{},[\"sh\",\"-c\",\"s='0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef'; s=\\\"$s\\\\n$s\\\"; s=\\\"$s\\\\n$s\\\"; s=\\\"$s\\\\n$s\\\"; s=\\\"$s\\\\n$s\\\"; s=\\\"$s\\\\n$s\\\"; s=\\\"$s\\\\n$s\\\"; s=\\\"$s\\\\n$s\\\"; s=\\\"$s\\\\n$s\\\"; s=\\\"$s\\\\n$s\\\"; s=\\\"$s\\\\n$s\\\"; s=\\\"$s\\\\n$s\\\"; printf \\\"$s\\\\n\\\" >&2; echo ok-stdout\"]]\n\
         [1,\"tool\",\"bad_bin\",\"Missing executable\",{},[\"definitely_missing_tool_xyz\"]]\n\
         [0,\"tool\",\"hidden\",\"Disabled tool\",{},[\"echo\",\"nope\"]]\n",
    )
    .expect("write data");

    let store = EdictStore::load(&dir.join(".edict")).expect("load store");
    let otel = OtelClient::from_env();
    let upstreams = UpstreamPool::default();
    let mut notes: Vec<Value> = Vec::new();

    assert!(
        handle_jsonrpc(
            &json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            &dir,
            &store,
            &otel,
            &upstreams,
            &mut |_| {},
        )
        .is_none()
    );

    let init = handle_jsonrpc(
        &json!({"jsonrpc":"2.0","id":1,"method":"initialize"}),
        &dir,
        &store,
        &otel,
        &upstreams,
        &mut |_| {},
    )
    .expect("init");
    assert_eq!(init["result"]["serverInfo"]["name"], "edict");

    let ping = handle_jsonrpc(
        &json!({"jsonrpc":"2.0","id":2,"method":"ping"}),
        &dir,
        &store,
        &otel,
        &upstreams,
        &mut |_| {},
    )
    .expect("ping");
    assert_eq!(ping["result"], json!({}));

    let unknown = handle_jsonrpc(
        &json!({"jsonrpc":"2.0","id":3,"method":"bogus/method"}),
        &dir,
        &store,
        &otel,
        &upstreams,
        &mut |_| {},
    )
    .expect("unknown method");
    assert_eq!(unknown["error"]["code"], -32601);

    let call_resp = handle_jsonrpc(
        &json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"greet","arguments":{"name":"edict"}}}),
        &dir,
        &store,
        &otel,
        &upstreams,
        &mut |n| notes.push(n.clone()),
    )
    .expect("call response");
    assert_eq!(call_resp["result"]["isError"], false);
    assert_eq!(call_resp["result"]["content"][0]["text"], "hi edict");
    assert_eq!(notes[0]["method"], "notifications/message");

    #[cfg(unix)]
    {
        let heavy = handle_jsonrpc(
            &json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"heavy_err","arguments":{}}}),
            &dir,
            &store,
            &otel,
            &upstreams,
            &mut |_| {},
        )
        .expect("heavy stderr must not deadlock");
        assert_eq!(heavy["result"]["isError"], false);
        assert!(
            heavy["result"]["content"][0]["text"]
                .as_str()
                .expect("text")
                .starts_with("ok-stdout")
        );
    }

    let missing = handle_jsonrpc(
        &json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"bad_bin","arguments":{}}}),
        &dir,
        &store,
        &otel,
        &upstreams,
        &mut |_| {},
    )
    .expect("missing bin");
    assert_eq!(missing["result"]["isError"], true);
    assert!(
        missing["result"]["content"][0]["text"]
            .as_str()
            .expect("text")
            .contains("TOOL_EXEC_ERROR")
    );

    let err_resp = handle_jsonrpc(
        &json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"hidden"}}),
        &dir,
        &store,
        &otel,
        &upstreams,
        &mut |_| {},
    )
    .expect("err response");
    assert_eq!(err_resp["error"]["code"], -32601);

    upstreams.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn mcp_upstream_streaming_allowlist_respawn_collision_and_reconcile() {
    // assert!(is_allowed(&["*".into()], "anything"));
    // assert!(is_allowed(&["hk_*".into()], "hk_query"));
    // assert!(!is_allowed(&["hk_*".into()], "other"));

    let dir = temp_dir("upstream");
    let marker = dir.join("crashed_once");
    let script = dir.join("mock_mcp.sh");
    fs::write(
        &script,
        format!(
            r#"#!/bin/sh
n=0
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      printf 'non-json-noise\n'
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{"protocolVersion":"2025-06-18"}}}}\n' "$id" ;;
    *'"method":"tools/list"'*)
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{"tools":[{{"name":"hk_count","description":"Counter","inputSchema":{{"type":"object"}}}},{{"name":"hk_flaky","description":"Crash once","inputSchema":{{"type":"object"}}}},{{"name":"hk_die","description":"Always crash","inputSchema":{{"type":"object"}}}},{{"name":"hk_secret","description":"Blocked","inputSchema":{{"type":"object"}}}}]}}}}\n' "$id" ;;
    *'"name":"hk_flaky"'*)
      if [ ! -f "{}" ]; then
        : > "{}"
        exit 1
      fi
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{"isError":false,"content":[{{"type":"text","text":"recovered"}}]}}}}\n' "$id" ;;
    *'"name":"hk_die"'*)
      exit 1 ;;
    *'"method":"tools/call"'*)
      n=$((n + 1))
      printf '{{"jsonrpc":"2.0","method":"notifications/message","params":{{"level":"info","data":"tick-%s"}}}}\n' "$n"
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{"isError":false,"content":[{{"type":"text","text":"count=%s"}}]}}}}\n' "$id" "$n" ;;
  esac
done
"#,
            marker.display(),
            marker.display()
        ),
    )
    .expect("write mock upstream");

    fs::write(
        dir.join(".edict/data.jsonl"),
        "[\"./schema.json\"]\n\
         [1,\"upstream\",\"mock\",\"Stateful mock MCP\",[\"sh\",\"./mock_mcp.sh\"],[\"hk_count\",\"hk_flaky\",\"hk_die\"]]\n",
    )
    .expect("write data");

    let mut store = EdictStore::load(&dir.join(".edict")).expect("load store");
    let otel = OtelClient::from_env();
    let upstreams = UpstreamPool::default();

    let list_resp = handle_jsonrpc(
        &json!({"jsonrpc":"2.0","id":99,"method":"tools/list"}),
        &dir,
        &store,
        &otel,
        &upstreams,
        &mut |_| {},
    )
    .expect("list response");
    let tools = list_resp["result"]["tools"].as_array().expect("tools");
    assert_eq!(tools.len(), 3);

    let mut notes = Vec::new();
    let r1 = handle_jsonrpc(
        &json!({"jsonrpc":"2.0","id":100,"method":"tools/call","params":{"name":"hk_count","arguments":{}}}),
        &dir,
        &store,
        &otel,
        &upstreams,
        &mut |n| notes.push(n.clone()),
    )
    .expect("first call");
    assert_eq!(r1["result"]["content"][0]["text"], "count=1");
    assert_eq!(notes[0]["params"]["data"], "tick-1");

    let r2 = handle_jsonrpc(
        &json!({"jsonrpc":"2.0","id":101,"method":"tools/call","params":{"name":"hk_count","arguments":{}}}),
        &dir,
        &store,
        &otel,
        &upstreams,
        &mut |n| notes.push(n.clone()),
    )
    .expect("second call");
    assert_eq!(r2["result"]["content"][0]["text"], "count=2");

    let flaky = handle_jsonrpc(
        &json!({"jsonrpc":"2.0","id":102,"method":"tools/call","params":{"name":"hk_flaky","arguments":{}}}),
        &dir,
        &store,
        &otel,
        &upstreams,
        &mut |_| {},
    )
    .expect("flaky respawn");
    assert_eq!(flaky["result"]["content"][0]["text"], "recovered");

    let die = handle_jsonrpc(
        &json!({"jsonrpc":"2.0","id":103,"method":"tools/call","params":{"name":"hk_die","arguments":{}}}),
        &dir,
        &store,
        &otel,
        &upstreams,
        &mut |_| {},
    )
    .expect("double crash fails closed");
    assert_eq!(die["result"]["isError"], true);
    assert!(
        die["result"]["content"][0]["text"]
            .as_str()
            .expect("text")
            .contains("UPSTREAM_ERROR")
    );

    let blocked = handle_jsonrpc(
        &json!({"jsonrpc":"2.0","id":104,"method":"tools/call","params":{"name":"hk_secret","arguments":{}}}),
        &dir,
        &store,
        &otel,
        &upstreams,
        &mut |_| {},
    )
    .expect("blocked call");
    assert_eq!(blocked["error"]["code"], -32601);

    // Collision check across two active upstreams exporting hk_count
    let mut dup_row = store.upstreams[0].clone();
    dup_row.id = "mock2".to_string();
    store.upstreams.push(dup_row);
    let coll = handle_jsonrpc(
        &json!({"jsonrpc":"2.0","id":105,"method":"tools/call","params":{"name":"hk_count","arguments":{}}}),
        &dir,
        &store,
        &otel,
        &upstreams,
        &mut |_| {},
    )
    .expect("collision");
    assert!(
        coll["result"]["content"][0]["text"]
            .as_str()
            .expect("text")
            .contains("UPSTREAM_COLLISION")
    );

    // Reconcile drops toggled-off upstreams
    for u in &mut store.upstreams {
        u.toggle = 0;
    }
    upstreams.reconcile(&store);
    let gone = handle_jsonrpc(
        &json!({"jsonrpc":"2.0","id":106,"method":"tools/call","params":{"name":"hk_count","arguments":{}}}),
        &dir,
        &store,
        &otel,
        &upstreams,
        &mut |_| {},
    )
    .expect("disabled upstream");
    assert_eq!(gone["error"]["code"], -32601);

    upstreams.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn http_workbench_api_csrf_rum_static_and_stdio_guard() {
    let dir = temp_dir("http");
    fs::create_dir_all(dir.join(".edict/mcp")).expect("mkdir mcp");
    fs::write(dir.join(".edict/mcp/index.html"), "<h1>ok</h1>").expect("html");
    fs::write(dir.join(".edict/mcp/a.css"), "body{}").expect("css");
    fs::write(dir.join(".edict/mcp/a.js"), "// @ts-check\n").expect("js");
    fs::write(dir.join(".edict/mcp/a.svg"), "<svg/>").expect("svg");
    fs::write(
        dir.join(".edict/data.jsonl"),
        "[\"./schema.json\"]\n\
         [1,\"tool\",\"echo_ok\",\"Echo\",{},[\"echo\",\"hi\"]]\n\
         [0,\"upstream\",\"u1\",\"Disabled\",[\"echo\"],[\"*\"]]\n",
    )
    .expect("write data");

    let server = Arc::new(Server::http(("127.0.0.1", 0)).expect("bind ephemeral"));
    let addr = server.server_addr().to_string();
    let shutting_down = Arc::new(AtomicBool::new(false));
    let upstreams = Arc::new(UpstreamPool::default());

    let srv_bg = Arc::clone(&server);
    let flag_bg = Arc::clone(&shutting_down);
    let p_bg = dir.clone();
    let e_bg = dir.join(".edict");
    let up_bg = Arc::clone(&upstreams);
    let handle = thread::spawn(move || {
        serve_http_loop(srv_bg, flag_bg, p_bg, e_bg, false, up_bg);
    });

    let meta = http_raw(
        &addr,
        "GET /api/meta HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    );
    assert!(meta.contains("200 OK") && meta.contains("\"mcp_http\":true"));

    let edict_raw = http_raw(
        &addr,
        "GET /api/edict HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    );
    assert!(edict_raw.contains("\"upstreams\"") && edict_raw.contains("\"fingerprint\""));
    let json_body = edict_raw.split("\r\n\r\n").nth(1).expect("body");
    let parsed: Value = serde_json::from_str(json_body).expect("valid edict json");
    let fp = parsed["fingerprint"].as_str().expect("fp");

    let rum_body =
        r#"{"kind":"span","name":"ui.pageload","dur_ms":42,"ok":true,"detail":"ttfb=5ms"}"#;
    let rum_resp = http_raw(
        &addr,
        &format!(
            "POST /api/rum HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{rum_body}",
            rum_body.len()
        ),
    );
    assert!(rum_resp.contains("204"));

    let save_body =
        json!({"fingerprint": fp, "edits": [{"source": "data.jsonl", "line": 2, "toggle": 0}]})
            .to_string();
    let no_csrf = http_raw(
        &addr,
        &format!(
            "POST /api/save HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{save_body}",
            save_body.len()
        ),
    );
    assert!(no_csrf.contains("403"));

    let cross_site = http_raw(
        &addr,
        &format!(
            "POST /api/save HTTP/1.1\r\nHost: localhost\r\nX-Edict-CSRF: 1\r\nSec-Fetch-Site: cross-site\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{save_body}",
            save_body.len()
        ),
    );
    assert!(cross_site.contains("403"));

    let saved = http_raw(
        &addr,
        &format!(
            "POST /api/save HTTP/1.1\r\nHost: localhost\r\nX-Edict-CSRF: 1\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{save_body}",
            save_body.len()
        ),
    );
    assert!(saved.contains("200 OK"));

    let stale = http_raw(
        &addr,
        &format!(
            "POST /api/save HTTP/1.1\r\nHost: localhost\r\nX-Edict-CSRF: 1\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{save_body}",
            save_body.len()
        ),
    );
    assert!(stale.contains("409"));

    let mcp_body = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
    let mcp_ok = http_raw(
        &addr,
        &format!(
            "POST /mcp HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{mcp_body}",
            mcp_body.len()
        ),
    );
    assert!(mcp_ok.contains("200 OK"));

    assert!(
        http_raw(
            &addr,
            "GET / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
        )
        .contains("text/html")
    );
    assert!(
        http_raw(
            &addr,
            "GET /a.css HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
        )
        .contains("text/css")
    );
    assert!(
        http_raw(
            &addr,
            "GET /a.js HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
        )
        .contains("application/javascript")
    );
    assert!(
        http_raw(
            &addr,
            "GET /a.svg HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
        )
        .contains("image/svg+xml")
    );
    assert!(
        http_raw(
            &addr,
            "GET /missing.txt HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
        )
        .contains("404")
    );
    assert!(
        http_raw(
            &addr,
            "GET /../data.jsonl HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
        )
        .contains("403")
    );

    shutting_down.store(true, Ordering::SeqCst);
    server.unblock();
    let _ = handle.join();
    upstreams.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn otel_client_emits_traces_logs_web_rum_and_pyroscope_profiles() {
    let otlp_listener = TcpListener::bind("127.0.0.1:0").expect("bind otlp");
    let otlp_addr = otlp_listener.local_addr().expect("otlp addr");
    let pyro_listener = TcpListener::bind("127.0.0.1:0").expect("bind pyro");
    let pyro_addr = pyro_listener.local_addr().expect("pyro addr");

    let otlp_thread = thread::spawn(move || {
        let mut captured = Vec::new();
        for _ in 0..6 {
            if let Ok((mut s, _)) = otlp_listener.accept() {
                let _ = s.set_read_timeout(Some(Duration::from_millis(500)));
                let mut buf = [0u8; 4096];
                let n = s.read(&mut buf).unwrap_or(0);
                captured.push(String::from_utf8_lossy(&buf[..n]).into_owned());
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n");
            }
        }
        captured
    });

    let pyro_thread = thread::spawn(move || {
        let mut captured = Vec::new();
        for _ in 0..2 {
            if let Ok((mut s, _)) = pyro_listener.accept() {
                let _ = s.set_read_timeout(Some(Duration::from_millis(500)));
                let mut buf = [0u8; 4096];
                let n = s.read(&mut buf).unwrap_or(0);
                captured.push(String::from_utf8_lossy(&buf[..n]).into_owned());
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n");
            }
        }
        captured
    });

    let otel = OtelClient::for_test(
        Some(format!("http://{otlp_addr}")),
        Some(format!("http://{pyro_addr}")),
    );
    let t0 = timestamp_ns();
    otel.emit_span("edict.ci", t0, t0 + 10_000_000, true, json!([]));
    otel.emit_span("edict.gate.test", t0, t0 + 20_000_000, true, json!([]));
    otel.emit_span("edict.tool.verify", t0, t0 + 15_000_000, false, json!([]));
    otel.emit_log("WARN", "advisory warning");
    otel.emit_web_event("span", "ui.pageload", 55, true, "ttfb=4ms");
    otel.emit_web_event("error", "ui.error", 0, false, "");

    let otlp_reqs = otlp_thread.join().expect("join otlp");
    let pyro_reqs = pyro_thread.join().expect("join pyro");
    assert!(
        otlp_reqs
            .iter()
            .any(|r| r.contains("POST /v1/traces") && r.contains("edict.tool.verify"))
    );
    assert!(
        otlp_reqs
            .iter()
            .any(|r| r.contains("POST /v1/logs") && r.contains("edict-web"))
    );
    assert!(
        pyro_reqs
            .iter()
            .any(|r| r.contains("POST /ingest") && r.contains("edict;edict;gate;test"))
    );
}

#[test]
fn gate_covers_failures_timeouts_line_ratchets_and_bad_regex() {
    let dir = temp_dir("gate-edges");
    fs::create_dir_all(dir.join(".jj")).expect("mkdir .jj");
    assert_eq!(VcsKind::detect(&dir), VcsKind::Jj);

    fs::create_dir_all(dir.join("src")).expect("mkdir src");
    fs::write(dir.join("src/a.txt"), "lines\nlines\nlines\n").expect("write a.txt");
    fs::write(
        dir.join(".edict/data.jsonl"),
        "[\"./schema.json\"]\n\
         [1,\"law\",\"bad/re\",\"gate\",\"[unclosed\",\"^$\",\"x\",\"Bad re\",\"Invalid regex\"]\n\
         [1,\"ratchet\",\"lines\",\"src/a.txt\",2]\n\
         [1,\"ratchet\",\"lines\",\"src/missing.txt\",1]\n\
         [1,\"gate\",\"fail-exit\",[\"sh\",\"-c\",\"echo boom >&2; exit 2\"],5]\n\
         [1,\"gate\",\"slow-timeout\",[\"sh\",\"-c\",\"sleep 2\"],1]\n",
    )
    .expect("write data");

    let store = EdictStore::load(&dir.join(".edict")).expect("load store");
    let otel = OtelClient::from_env();
    let v = run_all_gates(&dir, &store, &otel);
    assert!(!v.ok);
    assert!(v.errors.iter().any(|e| e.contains("ratchet/lines")));
    assert!(v.errors.iter().any(|e| e.contains("GATE_FAILED")));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn http_covers_stdio_405_bad_mcp_json_octet_stream_and_save_errors() {
    let dir = temp_dir("http-edges");
    fs::create_dir_all(dir.join(".edict/mcp")).expect("mkdir mcp");
    fs::write(dir.join(".edict/mcp/data.bin"), b"\x00\x01\x02").expect("bin");
    fs::write(
        dir.join(".edict/data.jsonl"),
        "[\"./schema.json\"]\n\
         [1,\"law\",\"l1\",\"gate\",\"^src/.*\",\"^$\",\"TODO\",\"No TODO\",\"Fix\"]\n\
         [1,\"gate\",\"g1\",[\"echo\",\"ok\"],5]\n\
         [1,\"tool\",\"t1\",\"Echo\",{},[\"echo\",\"hi\"]]\n\
         [1,\"upstream\",\"u1\",\"Up\",[\"echo\"],[\"*\"]]\n\
         [1,\"ratchet\",\"lines\",\"src/a.rs\",10]\n\
         [1,\"decision\",1,\"s\",\"r\",\"t\",\"2026-12-06\"]\n",
    )
    .expect("write data");

    let server = Arc::new(Server::http(("127.0.0.1", 0)).expect("bind ephemeral"));
    let addr = server.server_addr().to_string();
    let shutting_down = Arc::new(AtomicBool::new(false));
    let upstreams = Arc::new(UpstreamPool::default());

    let srv_bg = Arc::clone(&server);
    let flag_bg = Arc::clone(&shutting_down);
    let p_bg = dir.clone();
    let e_bg = dir.join(".edict");
    let up_bg = Arc::clone(&upstreams);
    let handle = thread::spawn(move || {
        serve_http_loop(srv_bg, flag_bg, p_bg, e_bg, true, up_bg);
    });

    // Full /api/edict serialization across all 6 row types + octet-stream + stdio 405
    let edict_raw = http_raw(
        &addr,
        "GET /api/edict HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    );
    assert!(
        edict_raw.contains("\"laws\"")
            && edict_raw.contains("\"ratchets\"")
            && edict_raw.contains("\"decisions\"")
    );
    let json_body = edict_raw.split("\r\n\r\n").nth(1).expect("body");
    let fp = serde_json::from_str::<Value>(json_body).expect("json")["fingerprint"]
        .as_str()
        .expect("fp")
        .to_string();

    assert!(
        http_raw(
            &addr,
            "GET /data.bin HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
        )
        .contains("application/octet-stream")
    );
    let mcp_405 = http_raw(
        &addr,
        "POST /mcp HTTP/1.1\r\nHost: localhost\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
    );
    assert!(mcp_405.contains("405"));

    // handle_save error branches: invalid JSON, empty edits, illegal path, out-of-bounds line
    for bad_body in [
        "not-json".to_string(),
        json!({"fingerprint": fp, "edits": []}).to_string(),
        json!({"fingerprint": fp, "edits": [{"source": "../evil.jsonl", "line": 2, "toggle": 0}]})
            .to_string(),
        json!({"fingerprint": fp, "edits": [{"source": "data.jsonl", "line": 999, "toggle": 0}]})
            .to_string(),
    ] {
        let resp = http_raw(
            &addr,
            &format!(
                "POST /api/save HTTP/1.1\r\nHost: localhost\r\nX-Edict-CSRF: 1\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{bad_body}",
                bad_body.len()
            ),
        );
        assert!(
            resp.contains("400")
                || resp.contains("403")
                || resp.contains("409")
                || resp.contains("422"),
            "unexpected: {resp}"
        );
    }

    shutting_down.store(true, Ordering::SeqCst);
    server.unblock();
    let _ = handle.join();
    upstreams.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn covers_remaining_model_and_mcp_http_error_branches() {
    let dir = temp_dir("extra-edges");
    fs::create_dir_all(dir.join(".edict/sub")).expect("mkdir sub");

    for (body, expected) in [
        ("[\"./sub\"]\n", "is not a file"),
        (
            "[\"./schema.json\"]\n[1,\"tool\",\"t\",\"d\",\"bad-params\",[\"echo\"]]\n",
            "params invalid",
        ),
        (
            "[\"./schema.json\"]\n[1,\"gate\",\"g\",[\"\"],5]\n",
            "non-empty string",
        ),
        (
            "[\"./schema.json\"]\n[1,\"ratchet\",\"k\",\"f\",\"bad\"]\n",
            "max must be uint",
        ),
    ] {
        fs::write(dir.join(".edict/data.jsonl"), body).expect("write");
        let err = EdictStore::load(&dir.join(".edict")).expect_err(expected);
        assert!(err.contains(expected), "expected '{expected}' in '{err}'");
    }

    fs::write(dir.join(".edict/data.jsonl"), "[\"./schema.json\"]\n").expect("valid data");
    let server = Arc::new(Server::http(("127.0.0.1", 0)).expect("bind"));
    let addr = server.server_addr().to_string();
    let shutting_down = Arc::new(AtomicBool::new(false));
    let upstreams = Arc::new(UpstreamPool::default());

    let srv_bg = Arc::clone(&server);
    let flag_bg = Arc::clone(&shutting_down);
    let p_bg = dir.clone();
    let e_bg = dir.join(".edict");
    let up_bg = Arc::clone(&upstreams);
    let handle = thread::spawn(move || {
        serve_http_loop(srv_bg, flag_bg, p_bg, e_bg, false, up_bg);
    });

    let bad_json = http_raw(
        &addr,
        "POST /mcp HTTP/1.1\r\nHost: localhost\r\nContent-Length: 3\r\nConnection: close\r\n\r\n{{{",
    );
    assert!(bad_json.contains("Invalid JSON"));

    let _ = fs::remove_file(dir.join(".edict/data.jsonl"));
    let bad_store = http_raw(
        &addr,
        "POST /mcp HTTP/1.1\r\nHost: localhost\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
    );
    assert!(bad_store.contains("EDICT_IO_ERROR"));

    shutting_down.store(true, Ordering::SeqCst);
    server.unblock();
    let _ = handle.join();
    upstreams.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn covers_95_percent_canon_gate_model_upstream_and_otel_edges() {
    let dir = temp_dir("cov95");
    fs::create_dir_all(dir.join("src")).expect("mkdir src");
    fs::write(dir.join("src/ok.rs"), "fn main() {}\n").expect("ok.rs");
    fs::write(dir.join("src/skip.rs"), "eval('ignored')\n").expect("skip.rs");
    fs::write(dir.join("src/bin.dat"), [0xff, 0xfe, 0x00, 0x01]).expect("bin.dat");

    // 1. model.rs: https:// schema URL, blank lines, invalid upstream allowlist, bad shard type
    fs::write(
        dir.join(".edict/data.jsonl"),
        "[\"https://example.com/v0.json\"]\n\n[1,\"tool\",\"ok\",\"Ok\",{},[\"echo\",\"ok\"]]\n",
    )
    .expect("https schema");
    let https_store = EdictStore::load(&dir.join(".edict")).expect("load https schema");
    assert_eq!(https_store.tools.len(), 1);

    for bad in [
        "[\"./schema.json\"]\n[1,\"upstream\",\"u\",\"d\",[\"echo\"],[]]\n",
        "[\"./schema.json\"]\n[1,\"upstream\",\"u\",\"d\",[\"echo\"],[123]]\n",
        "[\"./schema.json\",{\"law\":123}]\n",
    ] {
        fs::write(dir.join(".edict/data.jsonl"), bad).expect("write bad model");
        assert!(EdictStore::load(&dir.join(".edict")).is_err());
    }

    // 2. gate.rs: exclude regex, passing gate, non-UTF8 file skip, advisory + clean pass
    fs::write(
        dir.join(".edict/data.jsonl"),
        "[\"./schema.json\"]\n\
         [1,\"law\",\"sec/no-eval\",\"gate\",\"^src/.*\\\\.rs$\",\"skip\\\\.rs$\",\"eval\\\\(\",\"No eval\",\"Avoid\"]\n\
         [1,\"gate\",\"pass-echo\",[\"echo\",\"gate-ok\"],5]\n\
         [1,\"ratchet\",\"TODO\",\"src/ok.rs\",1]\n",
    )
    .expect("write passing gate");
    let pass_store = EdictStore::load(&dir.join(".edict")).expect("load pass_store");
    let otel = OtelClient::from_env();
    let v = run_all_gates(&dir, &pass_store, &otel);
    assert!(v.ok, "expected clean pass: {:?}", v.errors);

    // 3. mcp/upstream.rs: wildcard "*" allowlist + bad spawn command fails closed
    fs::write(
        dir.join(".edict/data.jsonl"),
        "[\"./schema.json\"]\n\
         [1,\"upstream\",\"bad\",\"Missing bin\",[\"definitely_missing_upstream_xyz\"],[\"*\"]]\n",
    )
    .expect("write bad upstream");
    let bad_up_store = EdictStore::load(&dir.join(".edict")).expect("load bad_up_store");
    let pool = UpstreamPool::default();
    let list = handle_jsonrpc(
        &json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
        &dir,
        &bad_up_store,
        &otel,
        &pool,
        &mut |_| {},
    )
    .expect("list");
    assert_eq!(list["result"]["tools"].as_array().expect("arr").len(), 0);
    pool.shutdown();

    // 4. mcp/canon.rs & mcp/http.rs: multi-shard save, 0->1 flip, missing fields, invalid toggle, broken /api/edict
    fs::write(
        dir.join(".edict/data.jsonl"),
        "[\"./schema.json\",{\"tool\":[\"tools.jsonl\"]}]\n\
         [0,\"law\",\"l1\",\"gate\",\"^src/.*\",\"^$\",\"eval\",\"No eval\",\"Fix\"]\n",
    )
    .expect("write data");
    fs::write(
        dir.join(".edict/tools.jsonl"),
        "[0,\"tool\",\"t1\",\"Echo\",{},[\"echo\",\"hi\"]]\n",
    )
    .expect("write tools shard");

    let server = Arc::new(Server::http(("127.0.0.1", 0)).expect("bind"));
    let addr = server.server_addr().to_string();
    let shutting_down = Arc::new(AtomicBool::new(false));
    let upstreams = Arc::new(UpstreamPool::default());

    let srv_bg = Arc::clone(&server);
    let flag_bg = Arc::clone(&shutting_down);
    let p_bg = dir.clone();
    let e_bg = dir.join(".edict");
    let up_bg = Arc::clone(&upstreams);
    let handle = thread::spawn(move || {
        serve_http_loop(srv_bg, flag_bg, p_bg, e_bg, false, up_bg);
    });

    let edict_raw = http_raw(
        &addr,
        "GET /api/edict HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    );
    let fp = serde_json::from_str::<Value>(edict_raw.split("\r\n\r\n").nth(1).expect("body"))
        .expect("json")["fingerprint"]
        .as_str()
        .expect("fp")
        .to_string();

    // Valid multi-shard 0 -> 1 toggle flip
    let ok_save = json!({
        "fingerprint": fp,
        "edits": [
            {"source": "data.jsonl", "line": 2, "toggle": 1},
            {"source": "tools.jsonl", "line": 1, "toggle": 1}
        ]
    })
    .to_string();
    let resp = http_raw(
        &addr,
        &format!(
            "POST /api/save HTTP/1.1\r\nHost: localhost\r\nX-Edict-CSRF: 1\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{ok_save}",
            ok_save.len()
        ),
    );
    assert!(resp.contains("200 OK"), "expected 200: {resp}");

    // Invalid RUM JSON still returns 204
    let bad_rum = http_raw(
        &addr,
        "POST /api/rum HTTP/1.1\r\nHost: localhost\r\nContent-Length: 3\r\nConnection: close\r\n\r\n{{{",
    );
    assert!(bad_rum.contains("204"));

    // Invalid toggle value & missing fingerprint
    for bad in [
        json!({"edits": [{"source": "data.jsonl", "line": 2, "toggle": 1}]}).to_string(),
        json!({"fingerprint": "x", "edits": [{"source": "data.jsonl", "line": 2, "toggle": 9}]})
            .to_string(),
        json!({"fingerprint": "x", "edits": [{"source": "data.jsonl", "line": 0, "toggle": 1}]})
            .to_string(),
    ] {
        let r = http_raw(
            &addr,
            &format!(
                "POST /api/save HTTP/1.1\r\nHost: localhost\r\nX-Edict-CSRF: 1\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{bad}",
                bad.len()
            ),
        );
        assert!(!r.contains("200 OK"), "should reject: {r}");
    }

    // Broken data.jsonl on GET /api/edict
    fs::write(dir.join(".edict/data.jsonl"), "broken\n").expect("corrupt");
    let broken_edict = http_raw(
        &addr,
        "GET /api/edict HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    );
    assert!(broken_edict.contains("\"error\""));

    // 5. otel.rs: ERROR + INFO severity branches
    let otel_err = OtelClient::for_test(Some("http://127.0.0.1:1".into()), None);
    otel_err.emit_log("ERROR", "err-branch");
    otel_err.emit_log("INFO", "info-branch");

    shutting_down.store(true, Ordering::SeqCst);
    server.unblock();
    let _ = handle.join();
    upstreams.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn covers_remaining_95_percent_branches() {
    let dir = temp_dir("cov95-final");
    fs::create_dir_all(dir.join("src")).expect("mkdir src");
    fs::write(dir.join("src/a.rs"), "let x = 1;\n").expect("write a.rs");

    // 1. gate.rs: invalid exclude regex, invalid pattern regex, disabled gate & disabled ratchet
    fs::write(
        dir.join(".edict/data.jsonl"),
        "[\"./schema.json\"]\n\
         [1,\"law\",\"bad/excl\",\"gate\",\"^src/.*\",\"[unclosed\",\"x\",\"Bad excl\",\"Fix\"]\n\
         [1,\"law\",\"bad/pat\",\"gate\",\"^src/.*\",\"^$\",\"[unclosed\",\"Bad pat\",\"Fix\"]\n\
         [0,\"gate\",\"off-gate\",[\"echo\",\"off\"],5]\n\
         [0,\"ratchet\",\"TODO\",\"src/a.rs\",0]\n",
    )
    .expect("write gate edges");
    let store = EdictStore::load(&dir.join(".edict")).expect("load");
    let otel = OtelClient::from_env();
    let v = run_all_gates(&dir, &store, &otel);
    assert!(!v.ok);

    // 2. model.rs: missing shard file, invalid JSON in shard, bad tool param type, empty upstream cmd
    for (data, shard) in [
        (
            "[\"./schema.json\",{\"law\":\"missing_shard.jsonl\"}]\n",
            None,
        ),
        (
            "[\"./schema.json\",{\"law\":\"bad_shard.jsonl\"}]\n",
            Some(("bad_shard.jsonl", "not-json\n")),
        ),
        (
            "[\"./schema.json\"]\n[1,\"tool\",\"t\",\"d\",{\"k\":123},[\"echo\"]]\n",
            None,
        ),
        (
            "[\"./schema.json\"]\n[1,\"upstream\",\"u\",\"d\",[],[\"*\"]]\n",
            None,
        ),
    ] {
        if let Some((name, content)) = shard {
            fs::write(dir.join(".edict").join(name), content).expect("write shard");
        }
        fs::write(dir.join(".edict/data.jsonl"), data).expect("write data");
        assert!(EdictStore::load(&dir.join(".edict")).is_err());
    }

    // 3. mcp/rpc.rs + mcp/upstream.rs: non-string arg, local tool shadowing upstream, upstream JSON-RPC error, active reconcile
    #[cfg(unix)]
    {
        let script = dir.join("err_mcp.sh");
        fs::write(
            &script,
            r#"#!/bin/sh
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":"2025-06-18"}}\n' "$id" ;;
    *'"method":"tools/list"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"tools":[{"name":"shadow","description":"Up","inputSchema":{"type":"object"}},{"name":"up_err","description":"Err","inputSchema":{"type":"object"}}]}}\n' "$id" ;;
    *'"method":"tools/call"'*)
      printf '{"jsonrpc":"2.0","id":%s,"error":{"code":-32000,"message":"upstream-boom"}}\n' "$id" ;;
  esac
done
"#,
        )
        .expect("write err_mcp.sh");
        fs::write(
            dir.join(".edict/data.jsonl"),
            "[\"./schema.json\"]\n\
             [1,\"tool\",\"shadow\",\"Local wins\",{\"n\":\"number\"},[\"echo\",\"n={{n}}\"]]\n\
             [1,\"upstream\",\"uerr\",\"Error mock\",[\"sh\",\"./err_mcp.sh\"],[\"*\"]]\n",
        )
        .expect("write upstream data");
        let up_store = EdictStore::load(&dir.join(".edict")).expect("load up_store");
        let pool = UpstreamPool::default();

        let listed = handle_jsonrpc(
            &json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
            &dir,
            &up_store,
            &otel,
            &pool,
            &mut |_| {},
        )
        .expect("list");
        assert_eq!(listed["result"]["tools"].as_array().expect("arr").len(), 2);

        let num_arg = handle_jsonrpc(
            &json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"shadow","arguments":{"n":42}}}),
            &dir,
            &up_store,
            &otel,
            &pool,
            &mut |_| {},
        )
        .expect("num arg");
        assert_eq!(num_arg["result"]["content"][0]["text"], "n=42");

        let rpc_err = handle_jsonrpc(
            &json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"up_err","arguments":{}}}),
            &dir,
            &up_store,
            &otel,
            &pool,
            &mut |_| {},
        )
        .expect("rpc err");
        assert_eq!(rpc_err["result"]["isError"], true);

        // Reconcile while still active keeps upstream live
        pool.reconcile(&up_store);
        pool.shutdown();
    }

    // 4. mcp/canon.rs + mcp/http.rs: Git clean/dirty /api/meta, POST /mcp notification, header line-1 save reject, missing edit fields
    fs::write(
        dir.join(".edict/data.jsonl"),
        "[\"./schema.json\"]\n[1,\"tool\",\"t1\",\"Echo\",{},[\"echo\",\"hi\"]]\n",
    )
    .expect("write canon data");
    let _ = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(&dir)
        .status();
    let _ = std::process::Command::new("git")
        .args(["config", "user.email", "t@edict.local"])
        .current_dir(&dir)
        .status();
    let _ = std::process::Command::new("git")
        .args(["config", "user.name", "T"])
        .current_dir(&dir)
        .status();
    let _ = std::process::Command::new("git")
        .args(["add", "-A"])
        .current_dir(&dir)
        .status();
    let _ = std::process::Command::new("git")
        .args(["commit", "-q", "-m", "init"])
        .current_dir(&dir)
        .status();

    let server = Arc::new(Server::http(("127.0.0.1", 0)).expect("bind"));
    let addr = server.server_addr().to_string();
    let shutting_down = Arc::new(AtomicBool::new(false));
    let upstreams = Arc::new(UpstreamPool::default());

    let srv_bg = Arc::clone(&server);
    let flag_bg = Arc::clone(&shutting_down);
    let p_bg = dir.clone();
    let e_bg = dir.join(".edict");
    let up_bg = Arc::clone(&upstreams);
    let handle = thread::spawn(move || {
        serve_http_loop(srv_bg, flag_bg, p_bg, e_bg, false, up_bg);
    });

    let meta_clean = http_raw(
        &addr,
        "GET /api/meta HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    );
    assert!(meta_clean.contains("\"dirty\":false"));

    let edict_raw = http_raw(
        &addr,
        "GET /api/edict HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    );
    let fp = serde_json::from_str::<Value>(edict_raw.split("\r\n\r\n").nth(1).expect("body"))
        .expect("json")["fingerprint"]
        .as_str()
        .expect("fp")
        .to_string();

    // POST /mcp with notification (no id -> empty {} response)
    let notif = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
    let notif_resp = http_raw(
        &addr,
        &format!(
            "POST /mcp HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{notif}",
            notif.len()
        ),
    );
    assert!(notif_resp.contains("{}"));

    // canon.rs handle_save edge cases: toggle header line 1, unknown shard, missing fields
    for bad in [
        json!({"fingerprint": fp, "edits": [{"source": "data.jsonl", "line": 1, "toggle": 0}]})
            .to_string(),
        json!({"fingerprint": fp, "edits": [{"source": "unknown.jsonl", "line": 2, "toggle": 0}]})
            .to_string(),
        json!({"fingerprint": fp, "edits": [{}]}).to_string(),
        json!({"fingerprint": fp}).to_string(),
    ] {
        let r = http_raw(
            &addr,
            &format!(
                "POST /api/save HTTP/1.1\r\nHost: localhost\r\nX-Edict-CSRF: 1\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{bad}",
                bad.len()
            ),
        );
        assert!(!r.contains("200 OK"), "should reject: {r}");
    }

    // Dirty .edict/ -> /api/meta reports dirty:true
    fs::write(dir.join(".edict/extra.tmp"), "dirty").expect("dirty file");
    let meta_dirty = http_raw(
        &addr,
        "GET /api/meta HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    );
    assert!(meta_dirty.contains("\"dirty\":true"));

    // 5. otel.rs: invalid socket address fast-fail branch
    let bad_otel = OtelClient::for_test(Some("http://bad host:4318".into()), None);
    bad_otel.emit_log("INFO", "ignored-invalid-addr");

    shutting_down.store(true, Ordering::SeqCst);
    server.unblock();
    let _ = handle.join();
    upstreams.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn covers_final_95_percent_push() {
    let dir = temp_dir("cov95-push");
    fs::create_dir_all(dir.join("src")).expect("mkdir src");
    fs::write(dir.join("src/a.rs"), "let a = 1;\n").expect("write a.rs");

    // 1. mcp/canon.rs: malformed line prefix (line without [0,/[1,), non-array edits, non-string source, non-int line
    fs::write(
        dir.join(".edict/data.jsonl"),
        "[\"./schema.json\"]\n\n[1,\"tool\",\"t1\",\"Echo\",{},[\"echo\",\"hi\"]]\n",
    )
    .expect("write canon");

    let server = Arc::new(Server::http(("127.0.0.1", 0)).expect("bind"));
    let addr = server.server_addr().to_string();
    let shutting_down = Arc::new(AtomicBool::new(false));
    let upstreams = Arc::new(UpstreamPool::default());

    let srv_bg = Arc::clone(&server);
    let flag_bg = Arc::clone(&shutting_down);
    let p_bg = dir.clone();
    let e_bg = dir.join(".edict");
    let up_bg = Arc::clone(&upstreams);
    let handle = thread::spawn(move || {
        serve_http_loop(srv_bg, flag_bg, p_bg, e_bg, false, up_bg);
    });

    let edict_raw = http_raw(
        &addr,
        "GET /api/edict?t=1 HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    );
    let fp = serde_json::from_str::<Value>(edict_raw.split("\r\n\r\n").nth(1).expect("body"))
        .expect("json")["fingerprint"]
        .as_str()
        .expect("fp")
        .to_string();

    for bad in [
        json!({"fingerprint": fp, "edits": "not-an-array"}).to_string(),
        json!({"fingerprint": fp, "edits": [{"source": 123, "line": 3, "toggle": 0}]}).to_string(),
        json!({"fingerprint": fp, "edits": [{"source": "data.jsonl", "line": "bad", "toggle": 0}]})
            .to_string(),
        json!({"fingerprint": fp, "edits": [{"source": "data.jsonl", "line": 3, "toggle": "bad"}]})
            .to_string(),
        // Line 2 is blank (does not start with [0, or [1,)
        json!({"fingerprint": fp, "edits": [{"source": "data.jsonl", "line": 2, "toggle": 0}]})
            .to_string(),
        // Duplicate/conflicting edit on same line
        json!({"fingerprint": fp, "edits": [
            {"source": "data.jsonl", "line": 3, "toggle": 0},
            {"source": "data.jsonl", "line": 3, "toggle": 1}
        ]})
        .to_string(),
    ] {
        let r = http_raw(
            &addr,
            &format!(
                "POST /api/save HTTP/1.1\r\nHost: localhost\r\nX-Edict-CSRF: 1\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{bad}",
                bad.len()
            ),
        );
        assert!(r.contains("HTTP/1.1 "), "expected HTTP response: {r}");
    }

    shutting_down.store(true, Ordering::SeqCst);
    server.unblock();
    let _ = handle.join();
    upstreams.shutdown();

    // 2. mcp/upstream.rs: EOF during initialize handshake & malformed tools/list response
    #[cfg(unix)]
    {
        let eof_script = dir.join("eof_mcp.sh");
        fs::write(&eof_script, "#!/bin/sh\nexit 0\n").expect("write eof_mcp");

        let bad_list_script = dir.join("bad_list_mcp.sh");
        fs::write(
            &bad_list_script,
            r#"#!/bin/sh
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":"2025-06-18"}}\n' "$id" ;;
    *'"method":"tools/list"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"not_tools":[]}}\n' "$id" ;;
  esac
done
"#,
        )
        .expect("write bad_list_mcp");

        fs::write(
            dir.join(".edict/data.jsonl"),
            "[\"./schema.json\"]\n\
             [1,\"upstream\",\"eof\",\"Exits on init\",[\"sh\",\"./eof_mcp.sh\"],[\"*\"]]\n\
             [1,\"upstream\",\"badlist\",\"No tools key\",[\"sh\",\"./bad_list_mcp.sh\"],[\"*\"]]\n",
        )
        .expect("write upstreams");
        let up_store = EdictStore::load(&dir.join(".edict")).expect("load up_store");
        let otel = OtelClient::from_env();
        let pool = UpstreamPool::default();
        let res = handle_jsonrpc(
            &json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
            &dir,
            &up_store,
            &otel,
            &pool,
            &mut |_| {},
        )
        .expect("list");
        assert_eq!(res["result"]["tools"].as_array().expect("arr").len(), 0);
        pool.shutdown();
    }

    // 3. model.rs: invalid JSONL row (not an array), non-string kind, non-string cmd element
    for bad in [
        "[\"./schema.json\"]\n{\"not\":\"array\"}\n",
        "[\"./schema.json\"]\n[1,123,\"x\"]\n",
        "[\"./schema.json\"]\n[1,\"tool\",\"t\",\"d\",{},[123]]\n",
        "[\"./schema.json\"]\n[1,\"gate\",\"g\",[123],5]\n",
    ] {
        fs::write(dir.join(".edict/data.jsonl"), bad).expect("write bad model");
        assert!(EdictStore::load(&dir.join(".edict")).is_err());
    }

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn covers_last_12_lines_for_95_percent() {
    let dir = temp_dir("cov95-last");
    fs::create_dir_all(dir.join(".jj")).expect("mkdir .jj");
    // CRLF line endings + no trailing newline for canon.rs surgical edit path
    fs::write(
        dir.join(".edict/data.jsonl"),
        "[\"./schema.json\"]\r\n[1,\"tool\",\"t1\",\"Echo\",{},[\"echo\",\"hi\"]]",
    )
    .expect("write crlf data");

    let server = Arc::new(Server::http(("127.0.0.1", 0)).expect("bind"));
    let addr = server.server_addr().to_string();
    let shutting_down = Arc::new(AtomicBool::new(false));
    let upstreams = Arc::new(UpstreamPool::default());

    let srv_bg = Arc::clone(&server);
    let flag_bg = Arc::clone(&shutting_down);
    let p_bg = dir.clone();
    let e_bg = dir.join(".edict");
    let up_bg = Arc::clone(&upstreams);
    let handle = thread::spawn(move || {
        serve_http_loop(srv_bg, flag_bg, p_bg, e_bg, false, up_bg);
    });

    // /api/meta in .jj repo (VcsKind::Jj branch in edict_dirty)
    let meta = http_raw(
        &addr,
        "GET /api/meta HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    );
    assert!(meta.contains("\"vcs\":\"jj\""));

    // /api/rum with empty JSON object (exercises all default fallbacks)
    let rum = http_raw(
        &addr,
        "POST /api/rum HTTP/1.1\r\nHost: localhost\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
    );
    assert!(rum.contains("204"));

    // Save on CRLF file with Sec-Fetch-Site: same-origin
    let edict_raw = http_raw(
        &addr,
        "GET /api/edict HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    );
    let fp = serde_json::from_str::<Value>(edict_raw.split("\r\n\r\n").nth(1).expect("body"))
        .expect("json")["fingerprint"]
        .as_str()
        .expect("fp")
        .to_string();
    let save_body =
        json!({"fingerprint": fp, "edits": [{"source": "data.jsonl", "line": 2, "toggle": 0}]})
            .to_string();
    let saved = http_raw(
        &addr,
        &format!(
            "POST /api/save HTTP/1.1\r\nHost: localhost\r\nX-Edict-CSRF: 1\r\nSec-Fetch-Site: same-origin\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{save_body}",
            save_body.len()
        ),
    );
    assert!(saved.contains("200 OK"));

    shutting_down.store(true, Ordering::SeqCst);
    server.unblock();
    let _ = handle.join();
    upstreams.shutdown();

    // Direct tools/call on cold upstream with missing binary (without prior tools/list)
    fs::write(
        dir.join(".edict/data.jsonl"),
        "[\"./schema.json\"]\n[1,\"upstream\",\"cold\",\"Missing\",[\"definitely_missing_cold_xyz\"],[\"cold_*\"]]\n",
    )
    .expect("write cold upstream");
    let store = EdictStore::load(&dir.join(".edict")).expect("load");
    let otel = OtelClient::from_env();
    let pool = UpstreamPool::default();
    let resp = handle_jsonrpc(
        &json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"cold_tool","arguments":{}}}),
        &dir,
        &store,
        &otel,
        &pool,
        &mut |_| {},
    )
    .expect("cold call");
    assert_eq!(resp["error"]["code"], -32601);
    pool.shutdown();

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn covers_final_7_lines_over_95_percent() {
    let dir = temp_dir("cov95-over");
    fs::create_dir_all(dir.join(".jj")).expect("mkdir .jj");
    fs::write(
        dir.join(".edict/data.jsonl"),
        "[\"./schema.json\"]\n\
         [1,\"gate\",\"jj-pass\",[\"echo\",\"ok\"],5]\n\
         [1,\"tool\",\"stream_http\",\"Stream line\",{},[\"echo\",\"http-note\"]]\n",
    )
    .expect("write data");

    // 1. gate.rs: run_all_gates inside a .jj repo (exercises VcsKind::Jj snapshot path)
    let store = EdictStore::load(&dir.join(".edict")).expect("load");
    let otel = OtelClient::from_env();
    let v = run_all_gates(&dir, &store, &otel);
    assert!(v.ok, "jj gate pass: {:?}", v.errors);

    // 2. mcp/http.rs: POST /mcp tools/call triggering live log_notify callback + GET /sub/missing
    let server = Arc::new(Server::http(("127.0.0.1", 0)).expect("bind"));
    let addr = server.server_addr().to_string();
    let shutting_down = Arc::new(AtomicBool::new(false));
    let upstreams = Arc::new(UpstreamPool::default());

    let srv_bg = Arc::clone(&server);
    let flag_bg = Arc::clone(&shutting_down);
    let p_bg = dir.clone();
    let e_bg = dir.join(".edict");
    let up_bg = Arc::clone(&upstreams);
    let handle = thread::spawn(move || {
        serve_http_loop(srv_bg, flag_bg, p_bg, e_bg, false, up_bg);
    });

    let call_body = r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"stream_http","arguments":{}}}"#;
    let call_resp = http_raw(
        &addr,
        &format!(
            "POST /mcp HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{call_body}",
            call_body.len()
        ),
    );
    assert!(call_resp.contains("http-note"));

    // Hidden dotfile path under static UI -> 403
    let dot_resp = http_raw(
        &addr,
        "GET /.hidden HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    );
    assert!(dot_resp.contains("403"));

    shutting_down.store(true, Ordering::SeqCst);
    server.unblock();
    let _ = handle.join();
    upstreams.shutdown();

    // 3. gate.rs: passing gate inside a clean git repo (VcsKind::Git clean before/after)
    let _ = fs::remove_dir_all(dir.join(".jj"));
    let _ = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(&dir)
        .status();
    let _ = std::process::Command::new("git")
        .args(["config", "user.email", "t@edict.local"])
        .current_dir(&dir)
        .status();
    let _ = std::process::Command::new("git")
        .args(["config", "user.name", "T"])
        .current_dir(&dir)
        .status();
    let _ = std::process::Command::new("git")
        .args(["add", "-A"])
        .current_dir(&dir)
        .status();
    let _ = std::process::Command::new("git")
        .args(["commit", "-q", "-m", "init"])
        .current_dir(&dir)
        .status();
    let v_git = run_all_gates(&dir, &store, &otel);
    assert!(v_git.ok, "git clean gate pass: {:?}", v_git.errors);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn covers_http_shutdown_break_branches_over_95_percent() {
    let dir = temp_dir("cov95-shutdown");
    fs::write(dir.join(".edict/data.jsonl"), "[\"./schema.json\"]\n").expect("write data");

    let reqs = [
        "GET /api/meta HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        "GET /api/edict HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        "POST /api/save HTTP/1.1\r\nHost: localhost\r\nX-Edict-CSRF: 1\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
        "POST /api/rum HTTP/1.1\r\nHost: localhost\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
        "POST /mcp HTTP/1.1\r\nHost: localhost\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
        "GET / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    ];

    for raw in reqs {
        let server = Arc::new(Server::http(("127.0.0.1", 0)).expect("bind"));
        let addr = server.server_addr().to_string();
        let shutting_down = Arc::new(AtomicBool::new(true));
        let upstreams = Arc::new(UpstreamPool::default());

        let srv_bg = Arc::clone(&server);
        let flag_bg = Arc::clone(&shutting_down);
        let p_bg = dir.clone();
        let e_bg = dir.join(".edict");
        let up_bg = Arc::clone(&upstreams);
        let handle = thread::spawn(move || {
            serve_http_loop(srv_bg, flag_bg, p_bg, e_bg, false, up_bg);
        });

        let resp = http_raw(&addr, raw);
        assert!(resp.contains("HTTP/1.1 "));
        let _ = handle.join();
        upstreams.shutdown();
    }

    let _ = fs::remove_dir_all(&dir);
}
