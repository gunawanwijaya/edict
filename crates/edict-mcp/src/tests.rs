mod http_canon;
mod mcp_conformance;
mod mcp_unit;

use crate::gate::{VcsKind, run_all_gates};
use crate::mcp::{UpstreamPool, serve_http_loop};
use crate::model::{EdictStore, LawMode};
use crate::otel::{OtelClient, timestamp_ns};
use serde_json::json;
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tiny_http::Server;

pub(super) fn temp_dir(tag: &str) -> PathBuf {
    let ns = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("edict-ut-{tag}-{}-{ns}", std::process::id()));
    fs::create_dir_all(dir.join(".edict")).expect("mkdir .edict");
    fs::write(dir.join(".edict/schema.json"), "{}").expect("write stub schema");
    dir
}

pub(super) fn http_raw(addr: &str, raw_req: &str) -> String {
    let mut s = TcpStream::connect(addr).expect("connect loopback");
    let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
    s.write_all(raw_req.as_bytes()).expect("write req");
    let mut out = String::new();
    let _ = s.read_to_string(&mut out);
    out
}

pub(super) fn git_commit_all(dir: &Path) {
    for args in [
        &["init", "-q"][..],
        &["config", "user.email", "t@edict.local"],
        &["config", "user.name", "T"],
        &["add", "-A"],
        &["commit", "-q", "-m", "init"],
    ] {
        let _ = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .status();
    }
}

pub(super) struct TestServer {
    pub addr: String,
    server: Arc<Server>,
    flag: Arc<AtomicBool>,
    upstreams: Arc<UpstreamPool>,
    handle: Option<JoinHandle<()>>,
}

impl TestServer {
    pub fn start(project: &Path, canon: PathBuf, stdio: bool, pre_stop: bool) -> Self {
        let server = Arc::new(Server::http(("127.0.0.1", 0)).expect("bind"));
        let addr = server.server_addr().to_string();
        let flag = Arc::new(AtomicBool::new(pre_stop));
        let upstreams = Arc::new(UpstreamPool::default());
        let (srv, fl, prj, up) = (
            Arc::clone(&server),
            Arc::clone(&flag),
            project.to_path_buf(),
            Arc::clone(&upstreams),
        );
        let handle = thread::spawn(move || serve_http_loop(srv, fl, prj, canon, stdio, up));
        Self {
            addr,
            server,
            flag,
            upstreams,
            handle: Some(handle),
        }
    }

    pub fn get(&self, path: &str) -> String {
        let req = format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
        http_raw(&self.addr, &req)
    }

    pub fn post(&self, path: &str, hdrs: &str, body: &str) -> String {
        let req = format!(
            "POST {path} HTTP/1.1\r\nHost: localhost\r\n{hdrs}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        http_raw(&self.addr, &req)
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.flag.store(true, Ordering::SeqCst);
        self.server.unblock();
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
        self.upstreams.shutdown();
    }
}

#[test]
fn model_shards_traversal_and_schema_errors() {
    let dir = temp_dir("model");
    fs::create_dir_all(dir.join(".edict/sub")).expect("mkdir sub");
    fs::write(dir.join(".edict/bad_shard.jsonl"), "not-json\n").expect("bad shard");
    fs::write(
        dir.join(".edict/laws.jsonl"),
        "[1,\"law\",\"sec/e\",\"gate\",\"^src/.*\",\"^$\",\"eval\",\"No\",\"Fix\"]\n\
         [0,\"law\",\"adv/t\",\"advisory\",\"^src/.*\",\"^$\",\"TODO\",\"No\",\"Clean\"]\n",
    )
    .expect("laws shard");
    fs::write(
        dir.join(".edict/dec.jsonl"),
        "[1,\"decision\",1,\"Adopt\",\"Git\",\"Bin\",\"2026-12-06\"]\n",
    )
    .expect("dec shard");
    fs::write(
        dir.join(".edict/data.jsonl"),
        "[\"https://example.com/v0.json\",{\"law\":[\"laws.jsonl\"],\"decision\":\"dec.jsonl\"}]\n\n\
         [1,\"tool\",\"verify\",\"Run\",{},[\"echo\",\"ok\"]]\n",
    )
    .expect("data");
    let store = EdictStore::load(&dir.join(".edict")).expect("valid store");
    assert_eq!(
        (store.laws.len(), store.laws[0].mode.clone()),
        (2, LawMode::Gate)
    );
    assert_eq!((store.tools.len(), store.decisions.len()), (1, 1));

    for (hdr, exp) in [
        ("", "is empty"),
        ("not-json\n", "invalid JSON"),
        ("{}\n", "must be a JSON array"),
        ("[]\n", "must have 1 or 2 items"),
        ("[\"\"]\n", "must be schema path"),
        ("[\"./missing.json\"]\n", "not found"),
        ("[\"../../etc/passwd\"]\n", "not found"),
        ("[\"./sub\"]\n", "is not a file"),
        (
            "[\"./schema.json\",{\"law\":\"../out.jsonl\"}]\n",
            "illegal shard path",
        ),
        ("[\"./schema.json\",{\"law\":123}]\n", "shard map invalid"),
        (
            "[\"./schema.json\",{\"law\":\"missing.jsonl\"}]\n",
            "cannot read shard",
        ),
        (
            "[\"./schema.json\",{\"law\":\"bad_shard.jsonl\"}]\n",
            "invalid JSON",
        ),
    ] {
        fs::write(dir.join(".edict/data.jsonl"), hdr).expect("hdr");
        assert!(
            EdictStore::load(&dir.join(".edict"))
                .expect_err(exp)
                .contains(exp)
        );
    }
    for (row, exp) in [
        ("{\"not\":\"array\"}", "must be a JSON array"),
        ("[1,\"law\"]", "too few columns"),
        ("[\"x\",\"law\",\"a\"]", "toggle must be integer"),
        ("[1,123,\"x\"]", "must be string"),
        ("[1,\"law\",\"a\"]", "law requires 9"),
        (
            "[1,\"law\",\"a\",\"bogus\",\".*\",\"^$\",\"x\",\"t\",\"s\"]",
            "invalid law mode",
        ),
        ("[1,\"gate\",\"bad\",[\"echo\"]]", "gate requires 5"),
        ("[1,\"gate\",\"bad\",[\"echo\"],0]", "timeout must be >= 1"),
        ("[1,\"gate\",\"bad\",[],5]", "must be non-empty"),
        ("[1,\"gate\",\"g\",[\"\"],5]", "non-empty string"),
        ("[1,\"gate\",\"g\",[123],5]", "non-empty string"),
        ("[1,\"tool\",\"t\",\"d\",{}]", "tool requires 6"),
        (
            "[1,\"tool\",\"t\",\"d\",\"bad\",[\"echo\"]]",
            "params invalid",
        ),
        (
            "[1,\"tool\",\"t\",\"d\",{\"k\":123},[\"echo\"]]",
            "params invalid",
        ),
        ("[1,\"tool\",\"t\",\"d\",{},[123]]", "non-empty string"),
        (
            "[1,\"upstream\",\"u\",\"d\",[\"echo\"]]",
            "upstream requires 6",
        ),
        (
            "[1,\"upstream\",\"u\",\"d\",[],[\"*\"]]",
            "must be non-empty",
        ),
        (
            "[1,\"upstream\",\"u\",\"d\",[\"echo\"],[]]",
            "must be non-empty",
        ),
        (
            "[1,\"upstream\",\"u\",\"d\",[\"echo\"],[123]]",
            "non-empty string",
        ),
        ("[1,\"ratchet\",\"k\",\"f\"]", "ratchet requires 5"),
        ("[1,\"ratchet\",\"k\",\"f\",\"bad\"]", "max must be uint"),
        (
            "[1,\"decision\",1,\"s\",\"r\",\"t\"]",
            "decision requires 7",
        ),
        (
            "[1,\"decision\",0,\"s\",\"r\",\"t\",\"ts\"]",
            "seq must be >= 1",
        ),
        ("[1,\"unknown\",\"x\"]", "unknown row kind"),
    ] {
        fs::write(
            dir.join(".edict/data.jsonl"),
            format!("[\"./schema.json\"]\n{row}\n"),
        )
        .expect("row");
        assert!(
            EdictStore::load(&dir.join(".edict"))
                .expect_err(exp)
                .contains(exp)
        );
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn gate_laws_ratchets_vcs_and_otel_edges() {
    let dir = temp_dir("gate-otel");
    fs::create_dir_all(dir.join("src")).expect("src");
    fs::create_dir_all(dir.join(".github/workflows")).expect("wf");
    fs::create_dir_all(dir.join(".edict/mcp")).expect("mcp");
    fs::write(
        dir.join(".github/workflows/ci.yml"),
        "uses: actions/checkout@v4\n",
    )
    .expect("ci");
    fs::write(
        dir.join(".edict/mcp/index.html"),
        "<div class=\"x\"></div>\n",
    )
    .expect("ui");
    fs::write(dir.join("src/app.js"), "eval('1');\n// FIXME FIXME\n").expect("js");
    fs::write(dir.join("src/skip.js"), "eval('skip');\n").expect("skip");
    fs::write(dir.join("src/bin.dat"), [0xff, 0xfe, 0x00]).expect("bin");
    fs::write(
        dir.join(".edict/data.jsonl"),
        "[\"./schema.json\"]\n\
         [1,\"law\",\"sec/pin\",\"gate\",\"^\\\\.github/.*\",\"^$\",\"@v[0-9]+\",\"Pin\",\"SHA\"]\n\
         [1,\"law\",\"ui/cls\",\"gate\",\"^\\\\.edict/mcp/.*\",\"^$\",\"class=\",\"Cls\",\"No\"]\n\
         [1,\"law\",\"sec/ev\",\"gate\",\"^src/.*\\\\.js$\",\"skip\\\\.js$\",\"eval\\\\(\",\"No\",\"Fix\"]\n\
         [1,\"law\",\"adv/w\",\"advisory\",\"^src/.*\\\\.js$\",\"^$\",\"FIXME\",\"Adv\",\"Clean\"]\n\
         [1,\"law\",\"self/tok\",\"gate\",\".*\",\"^$\",\"NEVER_SELF_SCAN\",\"Self\",\"Skip\"]\n\
         [1,\"law\",\"bad/re\",\"gate\",\"[unclosed\",\"^$\",\"x\",\"Bad\",\"Re\"]\n\
         [1,\"law\",\"bad/ex\",\"gate\",\"^src/.*\",\"[unclosed\",\"x\",\"Bad\",\"Ex\"]\n\
         [1,\"law\",\"bad/pt\",\"gate\",\"^src/.*\",\"^$\",\"[unclosed\",\"Bad\",\"Pt\"]\n\
         [0,\"law\",\"off/l\",\"gate\",\".*\",\"^$\",\"eval\",\"Off\",\"Off\"]\n\
         [1,\"ratchet\",\"FIXME\",\"src/app.js\",1]\n\
         [1,\"ratchet\",\"lines\",\"src/missing.js\",1]\n\
         [0,\"ratchet\",\"FIXME\",\"src/app.js\",0]\n\
         [1,\"gate\",\"fail-g\",[\"sh\",\"-c\",\"echo boom >&2; exit 2\"],5]\n\
         [0,\"gate\",\"off-g\",[\"echo\"],5]\n",
    )
    .expect("data");
    let otel = OtelClient::from_env();
    assert_eq!(VcsKind::detect(&dir), VcsKind::None);
    let v = run_all_gates(
        &dir,
        &EdictStore::load(&dir.join(".edict")).expect("load"),
        &otel,
    );
    assert!(!v.ok && !v.advisories.is_empty() && !v.errors.iter().any(|e| e.contains("self/tok")));

    fs::write(
        dir.join(".edict/data.jsonl"),
        "[\"./schema.json\"]\n[1,\"gate\",\"m\",[\"missing_bin_xyz\"],5]\n",
    )
    .expect("m");
    assert!(
        run_all_gates(
            &dir,
            &EdictStore::load(&dir.join(".edict")).expect("l"),
            &otel
        )
        .errors[0]
            .contains("GATE_CMD_MISSING")
    );

    fs::write(
        dir.join(".edict/data.jsonl"),
        "[\"./schema.json\"]\n[1,\"gate\",\"ok\",[\"echo\",\"ok\"],5]\n",
    )
    .expect("ok");
    let pass_store = EdictStore::load(&dir.join(".edict")).expect("pass");
    fs::create_dir_all(dir.join(".jj")).expect("jj");
    assert!(VcsKind::detect(&dir) == VcsKind::Jj && run_all_gates(&dir, &pass_store, &otel).ok);
    let _ = fs::remove_dir_all(dir.join(".jj"));
    git_commit_all(&dir);
    assert!(run_all_gates(&dir, &pass_store, &otel).ok);

    let (otlp_l, pyro_l) = (
        TcpListener::bind("127.0.0.1:0").expect("o"),
        TcpListener::bind("127.0.0.1:0").expect("p"),
    );
    let (oa, pa) = (
        otlp_l.local_addr().expect("oa"),
        pyro_l.local_addr().expect("pa"),
    );
    let ot = thread::spawn(move || {
        (0..5)
            .filter_map(|_| {
                otlp_l.accept().ok().map(|(mut s, _)| {
                    let mut b = [0; 2048];
                    let n = s.read(&mut b).unwrap_or(0);
                    let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n");
                    String::from_utf8_lossy(&b[..n]).into_owned()
                })
            })
            .collect::<Vec<_>>()
    });
    let pt = thread::spawn(move || {
        pyro_l.accept().ok().map(|(mut s, _)| {
            let mut b = [0; 2048];
            let n = s.read(&mut b).unwrap_or(0);
            let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n");
            String::from_utf8_lossy(&b[..n]).into_owned()
        })
    });
    let client = OtelClient::for_test(Some(format!("http://{oa}")), Some(format!("http://{pa}")));
    let t0 = timestamp_ns();
    client.emit_span("edict.gate.t", t0, t0 + 1_000, true, json!([]));
    client.emit_span("edict.tool.v", t0, t0 + 1_000, false, json!([]));
    client.emit_log("ERROR", "e");
    client.emit_web_event("span", "ui.load", 12, true, "ok");
    client.emit_web_event("error", "ui.err", 0, false, "");
    OtelClient::for_test(Some("http://bad host:1".into()), None).emit_log("INFO", "skip");
    assert!(
        ot.join()
            .expect("ot")
            .iter()
            .any(|r| r.contains("/v1/traces"))
    );
    assert!(
        pt.join()
            .expect("pt")
            .unwrap_or_default()
            .contains("/ingest")
    );
    let _ = fs::remove_dir_all(&dir);
}
