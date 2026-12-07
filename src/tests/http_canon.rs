use super::{TestServer, git_commit_all, temp_dir};
use crate::model::CanonLocation;
use serde_json::{Value, json};
use std::fs;

#[test]
fn http_static_csrf_rum_vcs_and_save_edges() {
    let dir = temp_dir("http-canon");
    fs::create_dir_all(dir.join(".edict/mcp")).expect("mkdir mcp");
    for (f, body) in [
        ("index.html", &b"<h1>ok</h1>"[..]),
        ("a.css", b"body{}"),
        ("a.js", b"1;"),
        ("a.svg", b"<svg/>"),
        ("a.bin", b"\x00\x01"),
    ] {
        fs::write(dir.join(".edict/mcp").join(f), body).expect("asset");
    }
    fs::write(
        dir.join(".edict/tools.jsonl"),
        "[0,\"tool\",\"t2\",\"T\",{},[\"echo\"]]\r\n",
    )
    .expect("shard");
    fs::write(
        dir.join(".edict/data.jsonl"),
        "[\"./schema.json\",{\"tool\":[\"tools.jsonl\"]}]\r\n\n\
         [1,\"law\",\"l1\",\"gate\",\"^src/.*\",\"^$\",\"TODO\",\"No\",\"Fix\"]\r\n\
         [1,\"gate\",\"g1\",[\"echo\"],5]\r\n\
         [1,\"tool\",\"t1\",\"Echo\",{},[\"echo\",\"http-note\"]]\r\n\
         [0,\"upstream\",\"u1\",\"U\",[\"echo\"],[\"*\"]]\r\n\
         [1,\"ratchet\",\"lines\",\"src/a.rs\",10]\r\n\
         [1,\"decision\",1,\"s\",\"r\",\"t\",\"2026-12-06\"]",
    )
    .expect("crlf data");
    git_commit_all(&dir);

    let srv = TestServer::start(&dir, dir.join(".edict"), false, false);
    assert!(srv.get("/api/meta").contains("\"dirty\":false"));
    assert!(srv.get("/").contains("text/html"));
    assert!(srv.get("/a.css").contains("text/css"));
    assert!(srv.get("/a.js").contains("application/javascript"));
    assert!(srv.get("/a.svg").contains("image/svg+xml"));
    assert!(srv.get("/a.bin").contains("application/octet-stream"));
    assert!(srv.get("/missing.txt").contains("404"));
    assert!(srv.get("/../data.jsonl").contains("403"));
    assert!(srv.get("/.hidden").contains("403"));
    assert!(
        srv.post(
            "/api/rum",
            "",
            r#"{"kind":"span","name":"ui","dur_ms":5,"ok":true}"#
        )
        .contains("204")
    );
    assert!(srv.post("/api/rum", "", "{}").contains("204"));
    assert!(srv.post("/api/rum", "", "{{{").contains("204"));
    assert!(
        srv.post(
            "/mcp",
            "",
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"t1"}}"#
        )
        .contains("http-note")
    );

    let edict_raw = srv.get("/api/edict?t=1");
    let fp = serde_json::from_str::<Value>(edict_raw.split("\r\n\r\n").nth(1).expect("b"))
        .expect("j")["fingerprint"]
        .as_str()
        .expect("fp")
        .to_string();

    let ok_save = json!({
        "fingerprint": fp,
        "edits": [
            {"source": "data.jsonl", "line": 3, "toggle": 0},
            {"source": "tools.jsonl", "line": 1, "toggle": 1}
        ]
    })
    .to_string();
    assert!(srv.post("/api/save", "", &ok_save).contains("403"));
    assert!(
        srv.post(
            "/api/save",
            "X-Edict-CSRF: 1\r\nSec-Fetch-Site: cross-site\r\n",
            &ok_save
        )
        .contains("403")
    );
    assert!(
        srv.post(
            "/api/save",
            "X-Edict-CSRF: 1\r\nSec-Fetch-Site: same-origin\r\n",
            &ok_save
        )
        .contains("200 OK")
    );
    assert!(
        srv.post("/api/save", "X-Edict-CSRF: 1\r\n", &ok_save)
            .contains("409")
    );
    assert!(srv.get("/api/meta").contains("\"dirty\":true"));

    let fp2 =
        serde_json::from_str::<Value>(srv.get("/api/edict").split("\r\n\r\n").nth(1).expect("b"))
            .expect("j")["fingerprint"]
            .as_str()
            .expect("fp2")
            .to_string();
    for bad in [
        "not-json".to_string(),
        json!({"fingerprint": fp2}).to_string(),
        json!({"fingerprint": fp2, "edits": []}).to_string(),
        json!({"fingerprint": fp2, "edits": "bad"}).to_string(),
        json!({"fingerprint": fp2, "edits": [{}]}).to_string(),
        json!({"fingerprint": fp2, "edits": [{"source": "../x.jsonl", "line": 3, "toggle": 0}]}).to_string(),
        json!({"fingerprint": fp2, "edits": [{"source": "unknown.jsonl", "line": 3, "toggle": 0}]}).to_string(),
        json!({"fingerprint": fp2, "edits": [{"source": "data.jsonl", "line": 0, "toggle": 0}]}).to_string(),
        json!({"fingerprint": fp2, "edits": [{"source": "data.jsonl", "line": 3, "toggle": 9}]}).to_string(),
        json!({"fingerprint": fp2, "edits": [{"source": "data.jsonl", "line": 99, "toggle": 0}]}).to_string(),
        json!({"fingerprint": fp2, "edits": [{"source": "data.jsonl", "line": 1, "toggle": 0}]}).to_string(),
        json!({"fingerprint": fp2, "edits": [{"source": "data.jsonl", "line": 2, "toggle": 0}]}).to_string(),
        json!({"fingerprint": fp2, "edits": [{"op": "replace", "source": "data.jsonl", "line": 1, "raw": "[]"}]}).to_string(),
        json!({"fingerprint": fp2, "edits": [{"op": "delete", "source": "data.jsonl", "line": 1}]}).to_string(),
        json!({"fingerprint": fp2, "edits": [{"op": "bogus", "source": "data.jsonl"}]}).to_string(),
    ] {
        assert!(!srv.post("/api/save", "X-Edict-CSRF: 1\r\n", &bad).contains("200 OK"));
    }

    fs::write(dir.join(".edict/data.jsonl"), "broken\n").expect("corrupt");
    assert!(srv.get("/api/edict").contains("\"error\""));
    drop(srv);

    let stdio_srv = TestServer::start(&dir, dir.join(".edict"), true, false);
    assert!(stdio_srv.post("/mcp", "", "{}").contains("405"));
    drop(stdio_srv);

    for ep in ["/api/meta", "/api/edict", "/"] {
        let s = TestServer::start(&dir, dir.join(".edict"), false, true);
        assert!(s.get(ep).contains("HTTP/1.1 "));
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn single_file_edict_jsonl_presets_4op_save_and_ai_staging() {
    let dir = temp_dir("v030-canon");
    let _ = fs::remove_dir_all(dir.join(".edict"));
    for (f, c) in [
        ("Cargo.toml", "[package]\nname=\"x\"\n"),
        ("package.json", "{}"),
        ("go.mod", "module x\n"),
        ("pyproject.toml", "[project]\n"),
        ("Makefile", "all:\n\t@true\n"),
    ] {
        fs::write(dir.join(f), c).expect("marker");
    }

    let canon = dir.join(".edict.jsonl");
    let loc = CanonLocation::resolve(&dir, None);
    assert!(!loc.exists && loc.root_file == ".edict.jsonl");
    let srv = TestServer::start(&dir, canon.clone(), false, false);

    let v1: Value =
        serde_json::from_str(srv.get("/api/edict").split("\r\n\r\n").nth(1).expect("b"))
            .expect("j");
    assert!(v1["uninitialized"] == true && v1["fingerprint"] == "uninitialized");

    let s1 = json!({
        "fingerprint": "uninitialized",
        "edits": [
            { "op": "insert", "raw": "[0,\"tool\",\"t1\",\"E1\",{},[\"echo\",\"1\"]]" },
            { "op": "insert", "raw": "[1,\"tool\",\"t2\",\"E2\",{},[\"echo\",\"2\"]]" }
        ]
    })
    .to_string();
    let r1 = srv.post("/api/save", "X-Edict-CSRF: 1\r\n", &s1);
    assert!(r1.contains("200 OK") && canon.is_file());
    let fp2 = serde_json::from_str::<Value>(r1.split("\r\n\r\n").nth(1).expect("b")).expect("j")["fingerprint"]
        .as_str()
        .expect("fp2")
        .to_string();

    let s2 = json!({
        "fingerprint": fp2,
        "edits": [
            { "op": "replace", "source": ".edict.jsonl", "line": 2, "raw": "[1,\"tool\",\"t1\",\"Up\",{},[\"echo\",\"1b\"]]" },
            { "op": "delete", "source": ".edict.jsonl", "line": 3 },
            { "op": "insert", "source": ".edict.jsonl", "raw": "[0,\"gate\",\"g1\",[\"echo\",\"ok\"],10]" }
        ]
    })
    .to_string();
    assert!(
        srv.post("/api/save", "X-Edict-CSRF: 1\r\n", &s2)
            .contains("200 OK")
    );

    assert!(
        srv.post(
            "/mcp",
            "",
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"edict_seed_guide"}}"#
        )
        .contains("preset_candidates")
    );
    let stg = json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"edict_stage_rows","arguments":{"rows":["[1,\"gate\",\"ai-g\",[\"echo\"],30]"]}}}).to_string();
    assert!(srv.post("/mcp", "", &stg).contains("Staged 1 disabled"));
    assert!(srv.post("/mcp", "", r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"edict_stage_rows","arguments":{}}}"#).contains("Missing required"));
    assert!(srv.post("/mcp", "", r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"edict_stage_rows","arguments":{"rows":["bad"]}}}"#).contains("STAGE_ERROR"));
    assert!(
        fs::read_to_string(&canon)
            .expect("canon")
            .contains("[0,\"gate\",\"ai-g\"")
    );
    drop(srv);
    let _ = fs::remove_dir_all(&dir);
}
