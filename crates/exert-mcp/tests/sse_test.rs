#![forbid(unsafe_code)]

use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

struct ChildGuard(Option<Child>);

impl ChildGuard {
    fn spawn(mut cmd: Command) -> Self {
        Self(Some(cmd.spawn().expect("spawn child")))
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if let Some(mut c) = self.0.take() {
            #[cfg(unix)]
            {
                let pid = c.id().to_string();
                let _ = Command::new("kill").args(["-TERM", &pid]).status();
                for _ in 0..40 {
                    if let Ok(Some(_)) = c.try_wait() {
                        return;
                    }
                    thread::sleep(Duration::from_millis(15));
                }
            }
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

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
    let dir = std::env::temp_dir().join(format!("exert-sse-t-{tag}-{id}-{nanos}"));
    fs::create_dir_all(&dir).expect("mkdir");
    dir
}

fn wait_for_http_url(log_path: &Path) -> String {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if let Ok(txt) = fs::read_to_string(log_path)
            && let Some(idx) = txt.find("\"url\":\"")
        {
            let rest = &txt[idx + 7..];
            if let Some(end) = rest.find('"') {
                return rest[..end].trim_end_matches('/').to_owned();
            }
        }
        thread::sleep(Duration::from_millis(15));
    }
    panic!("timed out waiting for listening URL");
}

fn http_req(
    base_url: &str,
    method: &str,
    path: &str,
    extra_headers: &[(&str, &str)],
    body: &str,
) -> (u16, String) {
    let host_port = base_url.strip_prefix("http://").expect("http://");
    let mut stream = TcpStream::connect(host_port).expect("connect");
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));

    let has_host = extra_headers
        .iter()
        .any(|(k, _)| k.eq_ignore_ascii_case("host"));
    let mut req = format!("{method} {path} HTTP/1.1\r\n");
    if !has_host {
        req.push_str(&format!("Host: {host_port}\r\n"));
    }
    req.push_str(&format!(
        "Connection: close\r\nContent-Length: {}\r\n",
        body.len()
    ));
    for (k, v) in extra_headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("\r\n");
    req.push_str(body);
    stream.write_all(req.as_bytes()).expect("write http");

    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).expect("read http");
    let text = String::from_utf8_lossy(&raw).into_owned();
    let (head, resp_body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    let code = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|c| c.parse::<u16>().ok())
        .unwrap_or(0);
    (code, resp_body.to_owned())
}

fn extract_json_str<'a>(raw: &'a str, key: &str) -> Option<&'a str> {
    let needle = format!("\"{key}\":\"");
    let rest = &raw[raw.find(&needle)? + needle.len()..];
    Some(&rest[..rest.find('"')?])
}

fn exercise_web_apis(url: &str) {
    let (meta_code, meta_body) = http_req(url, "GET", "/api/meta", &[], "");
    assert!(meta_code == 200 && meta_body.contains("\"mode\":\"http\""));

    let ct = [("Content-Type", "application/json")];
    let rum = r#"{"kind":"span","name":"ui.boot","dur_ms":9,"ok":false,"detail":"w"}"#;
    assert_eq!(http_req(url, "POST", "/api/rum", &ct, rum).0, 204);

    let (ed0_code, ed0_body) = http_req(url, "GET", "/api/exert", &[], "");
    assert!(ed0_code == 200 && ed0_body.contains("\"uninitialized\":true"));

    let csrf = [("Content-Type", "application/json"), ("X-Exert-CSRF", "1")];
    let ins_req = r#"{"fingerprint":"uninitialized","edits":[{"op":"insert","raw":"[1,\"law\",\"sec/a\",\"gate\",\"^src/.*\",\"^$\",\"TOK_A\",\"A\",\"B\"]"},{"op":"insert","raw":"[1,\"decision\",1,\"S\",\"R\",\"T\",\"2026-12-09\"]"}]}"#;
    let (ins_code, ins_body) = http_req(url, "POST", "/api/save", &csrf, ins_req);
    assert_eq!(ins_code, 200);
    let fp1 = extract_json_str(&ins_body, "fingerprint").expect("fp1");

    let rep_raw = r#"[0,\"law\",\"sec/b\",\"advisory\",\"^src/.*\",\"^$\",\"TOK_B\",\"B\",\"C\"]"#;
    let mut_body: String = format!(
        r#"{{"fingerprint":"{fp1}","edits":[{{"op":"replace","source":".exert-mcp.jsonl","line":2,"raw":"{rep_raw}"}},{{"op":"delete","source":".exert-mcp.jsonl","line":3}}]}}"#
    );
    assert_eq!(http_req(url, "POST", "/api/save", &csrf, &mut_body).0, 200);
    assert_eq!(http_req(url, "GET", "/.hidden", &[], "").0, 403);
    assert_eq!(http_req(url, "GET", "/missing.css", &[], "").0, 404);
}

fn exercise_http_json_fixtures(url: &str) {
    assert_eq!(
        http_req(url, "POST", "/mcp", &[("Host", "evil.example")], "{}").0,
        403
    );
    assert_eq!(http_req(url, "DELETE", "/mcp", &[], "").0, 200);
    assert_eq!(http_req(url, "GET", "/mcp", &[], "").0, 405);
    assert!(
        http_req(url, "POST", "/mcp", &[], "{bad")
            .1
            .contains("Invalid JSON")
    );

    let ct = [("Content-Type", "application/json")];
    for c in [
        r#"{"jsonrpc":"2.0","id":1,"method":"resources/list"}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"resources/templates/list"}"#,
        r#"{"jsonrpc":"2.0","id":3,"method":"resources/read","params":{"uri":"test://static-text"}}"#,
        r#"{"jsonrpc":"2.0","id":4,"method":"resources/read","params":{"uri":"test://static-binary"}}"#,
        r#"{"jsonrpc":"2.0","id":5,"method":"resources/read","params":{"uri":"test://template/7/data"}}"#,
        r#"{"jsonrpc":"2.0","id":6,"method":"prompts/list"}"#,
        r#"{"jsonrpc":"2.0","id":7,"method":"prompts/get","params":{"name":"test_simple_prompt"}}"#,
        r#"{"jsonrpc":"2.0","id":8,"method":"prompts/get","params":{"name":"test_prompt_with_arguments","arguments":{"arg1":"x","arg2":"y"}}}"#,
        r#"{"jsonrpc":"2.0","id":9,"method":"prompts/get","params":{"name":"test_prompt_with_embedded_resource","arguments":{"resourceUri":"test://r"}}}"#,
        r#"{"jsonrpc":"2.0","id":10,"method":"prompts/get","params":{"name":"test_prompt_with_image"}}"#,
        r#"{"jsonrpc":"2.0","id":11,"method":"tools/list"}"#,
        r#"{"jsonrpc":"2.0","id":12,"method":"tools/call","params":{"name":"test_simple_text"}}"#,
        r#"{"jsonrpc":"2.0","id":13,"method":"tools/call","params":{"name":"test_image_content"}}"#,
        r#"{"jsonrpc":"2.0","id":14,"method":"tools/call","params":{"name":"test_audio_content"}}"#,
        r#"{"jsonrpc":"2.0","id":15,"method":"tools/call","params":{"name":"test_embedded_resource"}}"#,
        r#"{"jsonrpc":"2.0","id":16,"method":"tools/call","params":{"name":"test_multiple_content_types"}}"#,
        r#"{"jsonrpc":"2.0","id":17,"method":"tools/call","params":{"name":"test_error_handling"}}"#,
        r#"{"jsonrpc":"2.0","id":18,"method":"tools/call","params":{"name":"test_sampling","arguments":{"prompt":"hi"}}}"#,
    ] {
        let (code, body) = http_req(url, "POST", "/mcp", &ct, c);
        assert!(code == 200 && body.contains("\"result\""));
    }
}

fn call_sse_bidirectional(url: &str, req_body: &str, client_result: &str) -> String {
    let host_port = url.strip_prefix("http://").expect("http://");
    let mut stream = TcpStream::connect(host_port).expect("connect sse");
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let raw_req = format!(
        "POST /mcp HTTP/1.1\r\nHost: {host_port}\r\nConnection: close\r\nAccept: text/event-stream\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{req_body}",
        req_body.len()
    );
    stream.write_all(raw_req.as_bytes()).expect("write sse");

    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    let mut rpc_id: Option<u64> = None;
    while reader.read_line(&mut line).expect("read sse line") > 0 {
        if let Some(rest) = line.trim().strip_prefix("id: rpc-") {
            rpc_id = rest.parse::<u64>().ok();
            break;
        }
        line.clear();
    }
    let id = rpc_id.expect("rpc_id from sse");
    let reply = format!(r#"{{"jsonrpc":"2.0","id":{id},"result":{client_result}}}"#);
    let ct = [("Content-Type", "application/json")];
    assert_eq!(http_req(url, "POST", "/mcp", &ct, &reply).0, 202);

    let mut tail = String::new();
    let _ = reader.read_to_string(&mut tail);
    tail
}

fn exercise_sse_streams(url: &str) {
    let sse_hdrs = [
        ("Accept", "text/event-stream"),
        ("Content-Type", "application/json"),
    ];
    let log_req = r#"{"jsonrpc":"2.0","id":30,"method":"tools/call","params":{"name":"test_tool_with_logging"}}"#;
    assert!(
        http_req(url, "POST", "/mcp", &sse_hdrs, log_req)
            .1
            .contains("Logging tool finished")
    );

    let prog_req = r#"{"jsonrpc":"2.0","id":31,"method":"tools/call","params":{"name":"test_tool_with_progress","_meta":{"progressToken":"t1"}}}"#;
    assert!(
        http_req(url, "POST", "/mcp", &sse_hdrs, prog_req)
            .1
            .contains("notifications/progress")
    );

    let rec_req =
        r#"{"jsonrpc":"2.0","id":32,"method":"tools/call","params":{"name":"test_reconnection"}}"#;
    let (_, reconn_sse) = http_req(url, "POST", "/mcp", &sse_hdrs, rec_req);
    let ev_id = reconn_sse
        .lines()
        .find_map(|l| l.trim().strip_prefix("id: "))
        .expect("reconn id");
    let (_, resumed) = http_req(url, "GET", "/mcp", &[("Last-Event-ID", ev_id)], "");
    assert!(resumed.contains("Reconnection test completed successfully"));

    let samp_req = r#"{"jsonrpc":"2.0","id":33,"method":"tools/call","params":{"name":"test_sampling","arguments":{"prompt":"p"}}}"#;
    let samp = call_sse_bidirectional(url, samp_req, r#"{"content":{"text":"sampled-ok"}}"#);
    assert!(samp.contains("LLM response: sampled-ok"));

    for tool in [
        "test_elicitation",
        "test_elicitation_sep1034_defaults",
        "test_elicitation_sep1330_enums",
    ] {
        let req = format!(
            r#"{{"jsonrpc":"2.0","id":34,"method":"tools/call","params":{{"name":"{tool}","arguments":{{"message":"m"}}}}}}"#
        );
        let out = call_sse_bidirectional(url, &req, r#"{"action":"accept","content":{"n":"A"}}"#);
        assert!(out.contains("Elicitation completed"));
    }
}

#[test]
fn http_server_sse_and_conformance_end_to_end() {
    let bin = env!("CARGO_BIN_EXE_exert-mcp");
    let otel = OtelSink::start();
    let tmp = temp_dir("srv");
    let proj = tmp.join("proj");
    fs::create_dir_all(proj.join("src")).expect("mkdir");
    fs::write(proj.join("Cargo.toml"), "# marker\n").expect("marker");

    let log_path = tmp.join("srv.ndjson");
    let mut cmd = Command::new(bin);
    cmd.args(["serve", "--http"])
        .arg(&proj)
        .env("EXERT_CONFORMANCE_FIXTURES", "1")
        .env("OTEL_EXPORTER_OTLP_ENDPOINT", &otel.url)
        .stdout(Stdio::from(File::create(&log_path).expect("log")))
        .stderr(Stdio::null());
    let _srv = ChildGuard::spawn(cmd);
    let url = wait_for_http_url(&log_path);

    exercise_web_apis(&url);
    exercise_http_json_fixtures(&url);
    exercise_sse_streams(&url);

    let _ = fs::remove_dir_all(&tmp);
}
