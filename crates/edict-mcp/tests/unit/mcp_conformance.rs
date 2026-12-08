use super::{TestServer, http_raw, temp_dir};
use crate::mcp::{UpstreamPool, handle_jsonrpc};
use crate::model::EdictStore;
use crate::otel::OtelClient;
use serde_json::{Value, json};
use std::fs;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

#[test]
fn conformance_32_fixtures_and_sse_duplex() {
    let dir = temp_dir("conf32");
    fs::write(dir.join(".edict/.fixtures"), "").expect("fixtures");
    fs::write(
        dir.join(".edict/laws.jsonl"),
        "[1,\"law\",\"l1\",\"gate\",\"^src/.*\",\"^$\",\"eval\",\"No\",\"Fix\"]\n",
    )
    .expect("shard");
    fs::write(
        dir.join(".edict/data.jsonl"),
        "[\"./schema.json\",{\"law\":\"laws.jsonl\"}]\n[1,\"tool\",\"lt\",\"L\",{},[\"echo\",\"ok\"]]\n",
    )
    .expect("data");
    let store = EdictStore::load(&dir.join(".edict")).expect("load");
    let (otel, pool) = (OtelClient::from_env(), UpstreamPool::default());

    for req in [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05"}}),
        json!({"jsonrpc":"2.0","id":2,"method":"initialize","params":{"protocolVersion":"1999-01-01"}}),
        json!({"jsonrpc":"2.0","id":3,"method":"server/discover"}),
        json!({"jsonrpc":"2.0","id":4,"method":"ping","params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"1999-01-01"}}}),
        json!({"jsonrpc":"2.0","id":5,"method":"logging/setLevel","params":{"level":"debug"}}),
        json!({"jsonrpc":"2.0","id":6,"method":"logging/setLevel","params":{"level":"bogus"}}),
        json!({"jsonrpc":"2.0","id":7,"method":"completion/complete"}),
        json!({"jsonrpc":"2.0","id":8,"method":"resources/list"}),
        json!({"jsonrpc":"2.0","id":9,"method":"resources/templates/list"}),
        json!({"jsonrpc":"2.0","id":10,"method":"resources/subscribe"}),
        json!({"jsonrpc":"2.0","id":11,"method":"resources/unsubscribe"}),
        json!({"jsonrpc":"2.0","id":12,"method":"resources/read","params":{"uri":"edict://data.jsonl"}}),
        json!({"jsonrpc":"2.0","id":13,"method":"resources/read","params":{"uri":"edict://schema.json"}}),
        json!({"jsonrpc":"2.0","id":14,"method":"resources/read","params":{"uri":"test://static-text"}}),
        json!({"jsonrpc":"2.0","id":15,"method":"resources/read","params":{"uri":"test://static-binary"}}),
        json!({"jsonrpc":"2.0","id":16,"method":"resources/read","params":{"uri":"test://template/123/data"}}),
        json!({"jsonrpc":"2.0","id":17,"method":"resources/read","params":{"uri":"edict://../secret"}}),
        json!({"jsonrpc":"2.0","id":18,"method":"resources/read","params":{"uri":"other://x"}}),
        json!({"jsonrpc":"2.0","id":19,"method":"prompts/list"}),
        json!({"jsonrpc":"2.0","id":20,"method":"prompts/get","params":{"name":"test_simple_prompt"}}),
        json!({"jsonrpc":"2.0","id":21,"method":"prompts/get","params":{"name":"test_prompt_with_arguments","arguments":{"arg1":"a","arg2":"b"}}}),
        json!({"jsonrpc":"2.0","id":22,"method":"prompts/get","params":{"name":"test_prompt_with_embedded_resource","arguments":{"resourceUri":"test://r"}}}),
        json!({"jsonrpc":"2.0","id":23,"method":"prompts/get","params":{"name":"test_prompt_with_image"}}),
        json!({"jsonrpc":"2.0","id":24,"method":"prompts/get","params":{"name":"unknown"}}),
        json!({"jsonrpc":"2.0","id":25,"method":"tools/list"}),
    ] {
        assert!(handle_jsonrpc(&req, &dir, &store, &otel, &pool, &mut |_| {}).is_some());
    }
    for name in [
        "test_simple_text",
        "test_image_content",
        "test_audio_content",
        "test_embedded_resource",
        "test_multiple_content_types",
        "test_tool_with_logging",
        "test_error_handling",
        "test_tool_with_progress",
        "test_reconnection",
        "test_sampling",
        "test_elicitation",
        "test_elicitation_sep1034_defaults",
        "test_elicitation_sep1330_enums",
        "json_schema_2020_12_tool",
    ] {
        let req = json!({"jsonrpc":"2.0","id":30,"method":"tools/call","params":{"name":name,"arguments":{"prompt":"p","message":"m"},"_meta":{"progressToken":"t1"}}});
        assert!(handle_jsonrpc(&req, &dir, &store, &otel, &pool, &mut |_| {}).is_some());
    }

    let srv = TestServer::start(&dir, dir.join(".edict"), false, false);
    assert!(http_raw(&srv.addr, "POST /mcp HTTP/1.1\r\nHost: evil.com\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}").contains("403"));
    assert!(
        srv.post("/mcp", "Origin: http://evil.com\r\n", "{}")
            .contains("403")
    );
    assert!(srv.get("/mcp").contains("405"));
    assert!(
        http_raw(
            &srv.addr,
            "PUT /mcp HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
        )
        .contains("405")
    );
    assert!(
        http_raw(
            &srv.addr,
            "DELETE /mcp HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
        )
        .contains("200")
    );
    assert!(srv.post("/mcp", "", "{{{").contains("Invalid JSON"));
    assert!(
        srv.post(
            "/mcp",
            "",
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#
        )
        .contains("202")
    );

    let rc = srv.post(
        "/mcp",
        "Accept: text/event-stream\r\n",
        r#"{"jsonrpc":"2.0","id":77,"method":"tools/call","params":{"name":"test_reconnection"}}"#,
    );
    let ev_id = rc
        .lines()
        .find_map(|l| l.strip_prefix("id: "))
        .expect("id")
        .trim();
    assert!(http_raw(&srv.addr, &format!("GET /mcp HTTP/1.1\r\nHost: localhost\r\nLast-Event-ID: {ev_id}\r\nConnection: close\r\n\r\n")).contains("Reconnection test completed"));

    let samp = r#"{"jsonrpc":"2.0","id":88,"method":"tools/call","params":{"name":"test_sampling","arguments":{"prompt":"hi"}}}"#;
    let mut sse = TcpStream::connect(&srv.addr).expect("sse");
    let _ = sse.set_read_timeout(Some(Duration::from_secs(2)));
    sse.write_all(format!("POST /mcp HTTP/1.1\r\nHost: localhost\r\nAccept: text/event-stream\r\nContent-Length: {}\r\n\r\n{samp}", samp.len()).as_bytes()).expect("w");
    let (mut buf, mut acc, mut cid) = ([0_u8; 2048], String::new(), None);
    for _ in 0..10 {
        let n = sse.read(&mut buf).unwrap_or(0);
        acc.push_str(&String::from_utf8_lossy(&buf[..n]));
        if let Some(v) = acc
            .lines()
            .find(|l| l.contains("sampling/createMessage"))
            .and_then(|l| l.strip_prefix("data: "))
            .and_then(|s| serde_json::from_str::<Value>(s).ok())
        {
            cid = v.get("id").and_then(Value::as_u64);
            break;
        }
    }
    let reply = json!({"jsonrpc":"2.0","id":cid.expect("cid"),"result":{"role":"assistant","content":{"type":"text","text":"pong"}}}).to_string();
    assert!(srv.post("/mcp", "", &reply).contains("202"));
    let _ = sse.read_to_string(&mut acc);
    assert!(acc.contains("LLM response: pong"));

    fs::write(dir.join(".edict/data.jsonl"), "corrupt-canon\n").expect("corrupt");
    assert!(
        srv.post("/mcp", "", r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#)
            .contains("EDICT_SCHEMA_ERROR")
    );
    drop(srv);
    pool.shutdown();
    let _ = fs::remove_dir_all(&dir);
}
