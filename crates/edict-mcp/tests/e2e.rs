#![forbid(unsafe_code)]

use std::fs::{self, File};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

struct ChildGuard(Option<Child>);

impl ChildGuard {
    fn spawn(mut cmd: Command) -> Self {
        Self(Some(cmd.spawn().expect("spawn child")))
    }

    #[cfg(unix)]
    fn id(&self) -> u32 {
        self.0.as_ref().expect("child").id()
    }

    #[cfg(unix)]
    fn wait_and_disarm(&mut self) {
        if let Some(mut c) = self.0.take() {
            let _ = c.wait();
        }
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if let Some(mut c) = self.0.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

fn temp_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("edict-e2e-{tag}-{}-{nanos}", std::process::id()));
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
    panic!(
        "timed out waiting for HTTP listening URL in {}",
        log_path.display()
    );
}

fn http_req(
    base_url: &str,
    method: &str,
    path: &str,
    extra_headers: &[(&str, &str)],
    body: &str,
) -> (u16, String, String) {
    let host_port = base_url.strip_prefix("http://").expect("http://");
    let mut stream = TcpStream::connect(host_port).expect("connect");
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));

    let mut req = format!(
        "{method} {path} HTTP/1.1\r\nHost: {host_port}\r\nConnection: close\r\nContent-Length: {}\r\n",
        body.len()
    );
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
    (code, head.to_ascii_lowercase(), resp_body.to_owned())
}

fn extract_json_str<'a>(raw: &'a str, key: &str) -> Option<&'a str> {
    let needle = format!("\"{key}\":\"");
    let rest = &raw[raw.find(&needle)? + needle.len()..];
    Some(&rest[..rest.find('"')?])
}

#[cfg(unix)]
#[test]
fn e2e_install_sh_sha256_and_tamper_rejection() {
    let bin = Path::new(env!("CARGO_BIN_EXE_edict-mcp"));
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("repo root");
    let install_sh = repo_root.join("install.sh");
    if !install_sh.is_file() {
        return;
    }

    let tmp = temp_dir("install");
    let rel_dir = tmp.join("rel");
    let bin_out = tmp.join("bin");
    fs::create_dir_all(&rel_dir).expect("rel");
    fs::copy(bin, rel_dir.join("edict-mcp")).expect("copy bin");

    assert!(
        Command::new("tar")
            .args(["-czf", "edict-test.tar.gz", "edict-mcp"])
            .current_dir(&rel_dir)
            .status()
            .expect("tar")
            .success()
    );
    assert!(
        Command::new("sh")
            .args([
                "-c",
                "if command -v sha256sum >/dev/null 2>&1; then sha256sum edict-test.tar.gz > SHA256SUMS; else shasum -a 256 edict-test.tar.gz > SHA256SUMS; fi"
            ])
            .current_dir(&rel_dir)
            .status()
            .expect("sha256")
            .success()
    );

    let archive = rel_dir.join("edict-test.tar.gz");
    let shasums = rel_dir.join("SHA256SUMS");
    let ok = Command::new("sh")
        .arg(&install_sh)
        .args(["--from-archive"])
        .arg(&archive)
        .arg("--shasums")
        .arg(&shasums)
        .arg("--dir")
        .arg(&bin_out)
        .output()
        .expect("install ok");
    assert!(ok.status.success());
    assert!(String::from_utf8_lossy(&ok.stdout).contains("Usage:"));
    assert!(bin_out.join("edict-mcp").is_file());

    let badsums = rel_dir.join("BADSUMS");
    fs::write(
        &badsums,
        "0000000000000000000000000000000000000000000000000000000000000000  edict-test.tar.gz\n",
    )
    .expect("badsums");
    let tampered = Command::new("sh")
        .arg(&install_sh)
        .arg("--from-archive")
        .arg(&archive)
        .arg("--shasums")
        .arg(&badsums)
        .arg("--dir")
        .arg(&bin_out)
        .output()
        .expect("tamper check");
    assert!(!tampered.status.success());

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn e2e_cli_gates_git_immutability_stdio_http_and_daisy_chain() {
    let bin = env!("CARGO_BIN_EXE_edict-mcp");
    let tmp = temp_dir("full");
    let proj = tmp.join("proj");
    fs::create_dir_all(proj.join("src")).expect("mkdir proj/src");

    // 2. Uninitialized repo PASS
    let uninit = Command::new(bin).arg(&proj).output().expect("uninit");
    assert!(uninit.status.success());
    assert!(String::from_utf8_lossy(&uninit.stdout).contains("PASS"));

    // 3. Single-file .edict.jsonl gate fail, 0-toggle bypass, and advisory output
    fs::write(proj.join("src/bad.js"), "const x = eval(\"1\");\n").expect("bad.js");
    fs::write(
        proj.join(".edict.jsonl"),
        "[\"builtin:v0\"]\n\
         [1,\"law\",\"sec/no-eval\",\"gate\",\"^src/.*\\\\.js$\",\"^$\",\"eval\\\\(\",\"No eval\",\"Use static code\"]\n\
         [1,\"law\",\"adv/const\",\"advisory\",\"^src/.*\\\\.js$\",\"^$\",\"const \",\"Prefer let\",\"Advisory test\"]\n",
    )
    .expect("canon");

    let gate_fail = Command::new(bin).arg(&proj).output().expect("gate fail");
    assert!(!gate_fail.status.success());
    assert!(String::from_utf8_lossy(&gate_fail.stderr).contains("matched \"eval(\""));

    fs::write(
        proj.join(".edict.jsonl"),
        "[\"builtin:v0\"]\n\
         [0,\"law\",\"sec/no-eval\",\"gate\",\"^src/.*\\\\.js$\",\"^$\",\"eval\\\\(\",\"No eval\",\"Use static code\"]\n\
         [1,\"law\",\"adv/const\",\"advisory\",\"^src/.*\\\\.js$\",\"^$\",\"const \",\"Prefer let\",\"Advisory test\"]\n",
    )
    .expect("canon toggle 0");
    let adv_pass = Command::new(bin).arg(&proj).output().expect("adv pass");
    assert!(adv_pass.status.success());
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&adv_pass.stdout),
        String::from_utf8_lossy(&adv_pass.stderr)
    );
    assert!(combined.contains("ADVISORY"));

    // 4. GATE_MUTATED_WORKTREE catches rogue mutating gate inside a Git repo
    for args in [
        &["init", "-q"][..],
        &["config", "user.email", "e2e@edict.local"],
        &["config", "user.name", "Edict E2E"],
        &["add", "-A"],
        &["commit", "-q", "-m", "init"],
    ] {
        assert!(
            Command::new("git")
                .args(args)
                .current_dir(&proj)
                .status()
                .expect("git")
                .success()
        );
    }
    #[cfg(unix)]
    {
        fs::write(
            proj.join(".edict.jsonl"),
            "[\"builtin:v0\"]\n[1,\"gate\",\"rogue-mutator\",[\"sh\",\"-c\",\"echo dirty > rogue.tmp\"],5]\n",
        )
        .expect("rogue");
        let mut_out = Command::new(bin).arg(&proj).output().expect("rogue run");
        assert!(!mut_out.status.success());
        let mut_txt = format!(
            "{}{}",
            String::from_utf8_lossy(&mut_out.stdout),
            String::from_utf8_lossy(&mut_out.stderr)
        );
        assert!(mut_txt.contains("GATE_MUTATED_WORKTREE"));
        let _ = fs::remove_file(proj.join("rogue.tmp"));
    }

    // 5. Stdio MCP JSON-RPC round-trip (including built-in edict_seed_guide & edict_query)
    fs::write(
        proj.join(".edict.jsonl"),
        "[\"builtin:v0\"]\n\
         [1,\"tool\",\"ping-tool\",\"Echo test\",{\"msg\":\"string\"},[\"echo\",\"pong:{{msg}}\"]]\n\
         [1,\"law\",\"sec/no-eval\",\"gate\",\"^src/.*\",\"^$\",\"eval\",\"No eval\",\"Remove eval\"]\n",
    )
    .expect("stdio canon");
    let mut stdio = Command::new(bin)
        .args(["serve"])
        .arg(&proj)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn stdio");
    stdio
        .stdin
        .take()
        .expect("stdin")
        .write_all(
            b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{}}\n\
              {\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/list\"}\n\
              {\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"tools/call\",\"params\":{\"name\":\"ping-tool\",\"arguments\":{\"msg\":\"ok\"}}}\n\
              {\"jsonrpc\":\"2.0\",\"id\":4,\"method\":\"tools/call\",\"params\":{\"name\":\"edict_query\",\"arguments\":{\"query\":\"eval\",\"top_k\":2}}}\n",
        )
        .expect("write rpc");
    let stdio_res = stdio.wait_with_output().expect("wait stdio");
    let stdio_txt = String::from_utf8_lossy(&stdio_res.stdout);
    assert!(
        stdio_txt.contains("\"serverInfo\"")
            && stdio_txt.contains("\"edict_seed_guide\"")
            && stdio_txt.contains("\"edict_query\"")
            && stdio_txt.contains("pong:ok")
            && stdio_txt.contains("law:sec/no-eval")
    );

    // 6 & 7. HTTP MCP server + 4200+ port step-up + SIGTERM + CSP/COOP + CSRF/200/409 save
    let log1 = tmp.join("http1.ndjson");
    let log2 = tmp.join("http2.ndjson");
    let mut cmd1 = Command::new(bin);
    cmd1.args(["serve", "--http"])
        .arg(&proj)
        .stdout(Stdio::from(File::create(&log1).expect("log1")))
        .stderr(Stdio::null());
    let _srv1 = ChildGuard::spawn(cmd1);
    let url1 = wait_for_http_url(&log1);

    let mut cmd2 = Command::new(bin);
    cmd2.args(["serve", "--http"])
        .arg(&proj)
        .stdout(Stdio::from(File::create(&log2).expect("log2")))
        .stderr(Stdio::null());
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut srv2 = ChildGuard::spawn(cmd2);
    let url2 = wait_for_http_url(&log2);
    assert_ne!(url1, url2);

    #[cfg(unix)]
    {
        let pid = srv2.id().to_string();
        let _ = Command::new("kill").args(["-TERM", &pid]).status();
        srv2.wait_and_disarm();
        assert!(
            fs::read_to_string(&log2)
                .expect("read log2")
                .contains("\"edict.mcp.stopped\"")
        );
    }
    #[cfg(not(unix))]
    drop(srv2);

    let (ui_code, ui_headers, ui_html) = http_req(&url1, "GET", "/", &[], "");
    assert_eq!(ui_code, 200);
    assert!(ui_html.contains("<style>") && ui_html.contains("<script>"));
    assert!(ui_headers.contains("cross-origin-opener-policy: same-origin"));
    assert!(ui_headers.contains("sha256-"));

    let (ed_code, _, ed_json) = http_req(&url1, "GET", "/api/edict", &[], "");
    assert_eq!(ed_code, 200);
    assert!(ed_json.contains("\"ping-tool\""));
    let fp = extract_json_str(&ed_json, "fingerprint")
        .expect("fp")
        .to_owned();

    let save_body = format!(
        "{{\"fingerprint\":\"{fp}\",\"edits\":[{{\"op\":\"toggle\",\"source\":\".edict.jsonl\",\"line\":2,\"toggle\":0}}]}}"
    );
    let (csrf_code, _, _) = http_req(
        &url1,
        "POST",
        "/api/save",
        &[("Content-Type", "application/json")],
        &save_body,
    );
    assert_eq!(csrf_code, 403);

    let (save_code, _, _) = http_req(
        &url1,
        "POST",
        "/api/save",
        &[("Content-Type", "application/json"), ("X-Edict-CSRF", "1")],
        &save_body,
    );
    assert_eq!(save_code, 200);
    assert!(
        fs::read_to_string(proj.join(".edict.jsonl"))
            .expect("saved canon")
            .contains("\n[0,\"tool\",\"ping-tool\"")
    );

    let (stale_code, _, _) = http_req(
        &url1,
        "POST",
        "/api/save",
        &[("Content-Type", "application/json"), ("X-Edict-CSRF", "1")],
        &save_body,
    );
    assert_eq!(stale_code, 409);

    // 8. Daisy-chained single-file edict (-f front.jsonl -> -f back.jsonl)
    #[cfg(unix)]
    {
        fs::write(
            proj.join("back.jsonl"),
            "[\"builtin:v0\"]\n\
             [1,\"tool\",\"stream-echo\",\"Stream\",{\"tag\":\"string\"},[\"sh\",\"-c\",\"printf 'chunk-1:%s\\\\nchunk-2:%s\\\\n' \\\"$1\\\" \\\"$1\\\"\",\"_\",\"{{tag}}\"]]\n\
             [1,\"tool\",\"secret-tool\",\"Blocked\",{},[\"echo\",\"nope\"]]\n",
        )
        .expect("back.jsonl");
        let bin_escaped = bin.replace('\\', "\\\\").replace('"', "\\\"");
        let proj_escaped = proj
            .to_string_lossy()
            .replace('\\', "\\\\")
            .replace('"', "\\\"");
        fs::write(
            proj.join("front.jsonl"),
            format!(
                "[\"builtin:v0\"]\n\
                 [1,\"tool\",\"front-local\",\"Local\",{{}},[\"echo\",\"from-front\"]]\n\
                 [1,\"upstream\",\"back\",\"Daisy\",[\"{bin_escaped}\",\"serve\",\"{proj_escaped}\",\"-f\",\"back.jsonl\"],[\"stream-*\"]]\n"
            ),
        )
        .expect("front.jsonl");

        let mut chain = Command::new(bin)
            .args(["serve"])
            .arg(&proj)
            .args(["-f", "front.jsonl"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn chain");
        chain
            .stdin
            .take()
            .expect("chain stdin")
            .write_all(
                b"{\"jsonrpc\":\"2.0\",\"id\":10,\"method\":\"tools/list\"}\n\
                  {\"jsonrpc\":\"2.0\",\"id\":11,\"method\":\"tools/call\",\"params\":{\"name\":\"stream-echo\",\"arguments\":{\"tag\":\"v040\"}}}\n\
                  {\"jsonrpc\":\"2.0\",\"id\":12,\"method\":\"tools/call\",\"params\":{\"name\":\"secret-tool\",\"arguments\":{}}}\n\
                  {\"jsonrpc\":\"2.0\",\"id\":13,\"method\":\"tools/call\",\"params\":{\"name\":\"front-local\",\"arguments\":{}}}\n",
            )
            .expect("write chain");
        let chain_out =
            String::from_utf8_lossy(&chain.wait_with_output().expect("wait chain").stdout)
                .into_owned();
        assert!(chain_out.contains("\"name\":\"stream-echo\""));
        assert!(!chain_out.contains("\"name\":\"secret-tool\""));
        assert!(chain_out.contains("chunk-1:v040"));
        assert!(chain_out.contains("\"code\":-32601") && chain_out.contains("\"id\":12"));
    }

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn web_ui_node_test_suite_bridge() {
    let web_tests = Path::new(env!("CARGO_MANIFEST_DIR")).join("web/tests");
    let Ok(entries) = fs::read_dir(&web_tests) else {
        return;
    };
    let test_files: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
            name.ends_with(".test.mjs") || name.ends_with(".test.js")
        })
        .collect();
    if test_files.is_empty() {
        return;
    }
    let status = Command::new("node")
        .arg("--test")
        .args(&test_files)
        .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")))
        .status()
        .expect("failed to execute `node --test` on crates/edict-mcp/web/tests/");
    assert!(status.success(), "web/tests node suite failed");
}
