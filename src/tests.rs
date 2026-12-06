use crate::gate::{VcsKind, run_all_gates};
use crate::mcp::handle_jsonrpc;
use crate::model::{EdictStore, LawMode};
use crate::otel::OtelClient;
use serde_json::json;
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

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

#[test]
fn parses_metadata_shards_and_rejects_traversal() {
    let dir = temp_dir("shards");
    fs::write(
        dir.join(".edict/data.jsonl"),
        "[\"./schema.json\",{\"law\":\"laws.jsonl\"}]\n\
         [1,\"tool\",\"verify\",\"Run gates\",{},[\"echo\",\"ok\"]]\n",
    )
    .expect("write data");
    fs::write(
        dir.join(".edict/laws.jsonl"),
        "[1,\"law\",\"sec/no-eval\",\"gate\",\"^src/.*\",\"^$\",\"eval\\\\(\",\"No eval\",\"Avoid eval\"]\n\
         [0,\"law\",\"adv/todo\",\"advisory\",\"^src/.*\",\"^$\",\"TODO\",\"No todo\",\"Clean up\"]\n",
    )
    .expect("write shard");

    let store = EdictStore::load(&dir.join(".edict")).expect("load valid store");
    assert_eq!(store.laws.len(), 2);
    assert_eq!(store.laws[0].mode, LawMode::Gate);
    assert_eq!(store.laws[1].toggle, 0);
    assert_eq!(store.tools.len(), 1);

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
fn rejects_invalid_arity_and_zero_timeout() {
    let dir = temp_dir("arity");
    fs::write(
        dir.join(".edict/data.jsonl"),
        "[\"./schema.json\"]\n[1,\"gate\",\"bad\",[\"echo\"],0]\n",
    )
    .expect("write bad gate");
    let err = EdictStore::load(&dir.join(".edict")).expect_err("must reject timeout=0");
    assert!(err.contains("timeout must be >= 1"));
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
fn mcp_jsonrpc_filters_disabled_tools_and_substitutes_args() {
    let dir = temp_dir("mcp");
    fs::write(
        dir.join(".edict/data.jsonl"),
        "[\"./schema.json\"]\n\
         [1,\"tool\",\"greet\",\"Echo a name\",{\"name\":\"string\"},[\"echo\",\"hi\",\"{{name}}\"]]\n\
         [0,\"tool\",\"hidden\",\"Disabled tool\",{},[\"echo\",\"nope\"]]\n",
    )
    .expect("write data");

    let store = EdictStore::load(&dir.join(".edict")).expect("load store");
    let otel = OtelClient::from_env();

    let list_resp = handle_jsonrpc(
        &json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
        &dir,
        &store,
        &otel,
    )
    .expect("list response");
    let tools = list_resp["result"]["tools"]
        .as_array()
        .expect("tools array");
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0]["name"], "greet");

    let call_resp = handle_jsonrpc(
        &json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"greet","arguments":{"name":"edict"}}}),
        &dir,
        &store,
        &otel,
    )
    .expect("call response");
    assert_eq!(call_resp["result"]["isError"], false);
    assert_eq!(call_resp["result"]["content"][0]["text"], "hi edict");

    let err_resp = handle_jsonrpc(
        &json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"hidden"}}),
        &dir,
        &store,
        &otel,
    )
    .expect("err response");
    assert_eq!(err_resp["error"]["code"], -32601);
    let _ = fs::remove_dir_all(&dir);
}
