use super::temp_dir;
use crate::mcp::{UpstreamPool, handle_jsonrpc};
use crate::model::EdictStore;
use crate::otel::OtelClient;
use serde_json::json;
use std::fs;

#[test]
fn rpc_tools_streaming_and_upstream_lifecycle() {
    let dir = temp_dir("mcp-unit");
    fs::write(
        dir.join(".edict/data.jsonl"),
        "[\"./schema.json\"]\n\
         [1,\"law\",\"sec/no-eval\",\"gate\",\"^src/.*\",\"^$\",\"eval\",\"Forbid eval\",\"Remove dynamic eval\"]\n\
         [1,\"gate\",\"rust-check\",[\"echo\",\"ok\"],30]\n\
         [1,\"tool\",\"greet\",\"Echo\",{\"name\":\"string\"},[\"echo\",\"hi\",\"{{name}}\"]]\n\
         [1,\"tool\",\"heavy\",\"Stderr\",{},[\"sh\",\"-c\",\"printf '%04096d\\\\n' 0 >&2; echo ok-out\"]]\n\
         [1,\"tool\",\"bad_bin\",\"Missing\",{},[\"definitely_missing_tool_xyz\"]]\n\
         [0,\"tool\",\"hidden\",\"Off\",{},[\"echo\",\"no\"]]\n",
    )
    .expect("write tools");
    let store = EdictStore::load(&dir.join(".edict")).expect("load");
    let otel = OtelClient::from_env();
    let pool = UpstreamPool::default();
    let mut notes = Vec::new();

    assert!(
        handle_jsonrpc(
            &json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            &dir,
            &store,
            &otel,
            &pool,
            &mut |_| {}
        )
        .is_none()
    );
    assert_eq!(
        handle_jsonrpc(
            &json!({"jsonrpc":"2.0","id":1,"method":"initialize"}),
            &dir,
            &store,
            &otel,
            &pool,
            &mut |_| {}
        )
        .expect("init")["result"]["serverInfo"]["name"],
        "edict"
    );
    assert_eq!(
        handle_jsonrpc(
            &json!({"jsonrpc":"2.0","id":2,"method":"ping"}),
            &dir,
            &store,
            &otel,
            &pool,
            &mut |_| {}
        )
        .expect("ping")["result"],
        json!({})
    );
    assert_eq!(
        handle_jsonrpc(
            &json!({"jsonrpc":"2.0","id":3,"method":"bogus"}),
            &dir,
            &store,
            &otel,
            &pool,
            &mut |_| {}
        )
        .expect("unk")["error"]["code"],
        -32601
    );

    let g = handle_jsonrpc(
        &json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"greet","arguments":{"name":"ed"}}}),
        &dir,
        &store,
        &otel,
        &pool,
        &mut |n| notes.push(n.clone()),
    )
    .expect("greet");
    assert!(
        g["result"]["content"][0]["text"] == "hi ed"
            && notes[0]["method"] == "notifications/message"
    );

    for q_args in [
        json!({}),
        json!({"query": "forbid eval", "top_k": 3, "depth": 1}),
        json!({"root_id": "law:sec/no-eval", "depth": 1}),
    ] {
        let q = handle_jsonrpc(
            &json!({"jsonrpc":"2.0","id":40,"method":"tools/call","params":{"name":"edict_query","arguments":q_args}}),
            &dir,
            &store,
            &otel,
            &pool,
            &mut |_| {},
        )
        .expect("edict_query");
        assert_eq!(q["result"]["isError"], false);
    }

    assert_eq!(
        handle_jsonrpc(
            &json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"bad_bin"}}),
            &dir,
            &store,
            &otel,
            &pool,
            &mut |_| {}
        )
        .expect("bad")["result"]["isError"],
        true
    );
    assert_eq!(
        handle_jsonrpc(
            &json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"hidden"}}),
            &dir,
            &store,
            &otel,
            &pool,
            &mut |_| {}
        )
        .expect("hid")["error"]["code"],
        -32601
    );

    #[cfg(unix)]
    {
        assert!(
            handle_jsonrpc(
                &json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"heavy"}}),
                &dir,
                &store,
                &otel,
                &pool,
                &mut |_| {}
            )
            .expect("h")["result"]["content"][0]["text"]
                .as_str()
                .unwrap_or("")
                .starts_with("ok-out")
        );
        let marker = dir.join("once");
        fs::write(
            dir.join("mock_mcp.sh"),
            format!(
                r#"#!/bin/sh
n=0
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"initialize"'*) printf 'noise\n{{"jsonrpc":"2.0","id":%s,"result":{{"protocolVersion":"2025-06-18","capabilities":{{"tools":{{}}}}}}}}\n' "$id" ;;
    *'"tools/list"'*) printf '{{"jsonrpc":"2.0","id":%s,"result":{{"tools":[{{"name":"hk_c","description":"C","inputSchema":{{"type":"object"}}}},{{"name":"hk_f","description":"F","inputSchema":{{"type":"object"}}}},{{"name":"hk_d","description":"D","inputSchema":{{"type":"object"}}}},{{"name":"hk_s","description":"S","inputSchema":{{"type":"object"}}}}]}}}}\n' "$id" ;;
    *'"hk_f"'*) if [ ! -f "{0}" ]; then : > "{0}"; exit 1; fi; printf '{{"jsonrpc":"2.0","id":%s,"result":{{"isError":false,"content":[{{"type":"text","text":"ok"}}]}}}}\n' "$id" ;;
    *'"hk_d"'*) exit 1 ;;
    *'"tools/call"'*) n=$((n+1)); printf '{{"jsonrpc":"2.0","method":"notifications/message","params":{{"data":"t-%s"}}}}\n{{"jsonrpc":"2.0","id":%s,"result":{{"isError":false,"content":[{{"type":"text","text":"c=%s"}}]}}}}\n' "$n" "$id" "$n" ;;
  esac
done
"#,
                marker.display()
            ),
        )
        .expect("mock");

        fs::write(
            dir.join("err_mcp.sh"),
            r#"#!/bin/sh
while IFS= read -r l; do
  id=$(printf '%s' "$l" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$l" in
    *'"initialize"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":"2024-11-05"}}\n' "$id" ;;
    *'"tools/list"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"tools":[{"name":"shadow","inputSchema":{"type":"object"}},{"name":"up_err","inputSchema":{"type":"object"}}]}}\n' "$id" ;;
    *'"tools/call"'*) printf '{"jsonrpc":"2.0","id":%s,"error":{"code":-32000,"message":"boom"}}\n' "$id" ;;
  esac
done
"#,
        )
        .expect("err");

        fs::write(dir.join("eof.sh"), "#!/bin/sh\nexit 0\n").expect("eof");
        fs::write(
            dir.join(".edict/data.jsonl"),
            "[\"./schema.json\"]\n[1,\"upstream\",\"m\",\"M\",[\"sh\",\"./mock_mcp.sh\"],[\"hk_c\",\"hk_f\",\"hk_d\"]]\n",
        )
        .expect("up");
        let mut up_s = EdictStore::load(&dir.join(".edict")).expect("up_s");
        let list_resp = handle_jsonrpc(
            &json!({"jsonrpc":"2.0","id":8,"method":"tools/list"}),
            &dir,
            &up_s,
            &otel,
            &pool,
            &mut |_| {},
        )
        .expect("l");
        let tools = list_resp["result"]["tools"].as_array().expect("a");
        assert_eq!(tools.len(), 6);
        assert!(
            tools
                .iter()
                .any(|t| t.get("name").and_then(|v| v.as_str()) == Some("edict_query"))
        );
        assert_eq!(
            handle_jsonrpc(
                &json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"hk_c"}}),
                &dir,
                &up_s,
                &otel,
                &pool,
                &mut |_| {}
            )
            .expect("c1")["result"]["content"][0]["text"],
            "c=1"
        );
        assert_eq!(
            handle_jsonrpc(
                &json!({"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"hk_f"}}),
                &dir,
                &up_s,
                &otel,
                &pool,
                &mut |_| {}
            )
            .expect("f")["result"]["content"][0]["text"],
            "ok"
        );
        assert_eq!(
            handle_jsonrpc(
                &json!({"jsonrpc":"2.0","id":11,"method":"tools/call","params":{"name":"hk_d"}}),
                &dir,
                &up_s,
                &otel,
                &pool,
                &mut |_| {}
            )
            .expect("d")["result"]["isError"],
            true
        );
        assert_eq!(
            handle_jsonrpc(
                &json!({"jsonrpc":"2.0","id":12,"method":"tools/call","params":{"name":"hk_s"}}),
                &dir,
                &up_s,
                &otel,
                &pool,
                &mut |_| {}
            )
            .expect("s")["error"]["code"],
            -32601
        );

        let mut dup = up_s.upstreams[0].clone();
        dup.id = "m2".into();
        up_s.upstreams.push(dup);
        assert!(
            handle_jsonrpc(
                &json!({"jsonrpc":"2.0","id":13,"method":"tools/call","params":{"name":"hk_c"}}),
                &dir,
                &up_s,
                &otel,
                &pool,
                &mut |_| {}
            )
            .expect("col")["result"]["content"][0]["text"]
                .as_str()
                .unwrap_or("")
                .contains("UPSTREAM_COLLISION")
        );
        assert_eq!(pool.status_report(&up_s)["m"]["conformance"], "current");
        for u in &mut up_s.upstreams {
            u.toggle = 0;
        }
        pool.reconcile(&up_s);

        fs::write(
            dir.join(".edict/data.jsonl"),
            "[\"./schema.json\"]\n[1,\"tool\",\"shadow\",\"L\",{\"n\":\"number\"},[\"echo\",\"n={{n}}\"]]\n[1,\"upstream\",\"e\",\"E\",[\"sh\",\"./err_mcp.sh\"],[\"*\"]]\n[1,\"upstream\",\"eof\",\"EOF\",[\"sh\",\"./eof.sh\"],[\"*\"]]\n[1,\"upstream\",\"miss\",\"M\",[\"missing_up_xyz\"],[\"m_*\"]]\n",
        )
        .expect("edges");
        let es = EdictStore::load(&dir.join(".edict")).expect("es");
        assert_eq!(
            handle_jsonrpc(
                &json!({"jsonrpc":"2.0","id":14,"method":"tools/list"}),
                &dir,
                &es,
                &otel,
                &pool,
                &mut |_| {}
            )
            .expect("el")["result"]["tools"]
                .as_array()
                .expect("a")
                .len(),
            5
        );
        assert_eq!(
            handle_jsonrpc(
                &json!({"jsonrpc":"2.0","id":15,"method":"tools/call","params":{"name":"shadow","arguments":{"n":42}}}),
                &dir,
                &es,
                &otel,
                &pool,
                &mut |_| {}
            )
            .expect("sh")["result"]["content"][0]["text"],
            "n=42"
        );
        assert_eq!(
            handle_jsonrpc(
                &json!({"jsonrpc":"2.0","id":16,"method":"tools/call","params":{"name":"up_err"}}),
                &dir,
                &es,
                &otel,
                &pool,
                &mut |_| {}
            )
            .expect("ue")["result"]["isError"],
            true
        );
        assert_eq!(
            handle_jsonrpc(
                &json!({"jsonrpc":"2.0","id":17,"method":"tools/call","params":{"name":"m_x"}}),
                &dir,
                &es,
                &otel,
                &pool,
                &mut |_| {}
            )
            .expect("mx")["error"]["code"],
            -32601
        );
        assert_eq!(pool.status_report(&es)["miss"]["state"], "error");
    }
    pool.shutdown();
    let _ = fs::remove_dir_all(&dir);
}
