use std::fs;
use std::net::TcpListener;
use std::process::{Command, Stdio};

#[test]
#[ignore]
fn e2e_suite_for_coverage() {
    let bin = env!("CARGO_BIN_EXE_edict");
    let tmp = std::env::temp_dir().join(format!("edict-cli-cov-{}", std::process::id()));
    let _ = fs::create_dir_all(tmp.join(".edict"));
    let _ = fs::write(tmp.join(".edict/schema.json"), "{}");
    let _ = fs::write(tmp.join(".edict/data.jsonl"), "[\"./schema.json\"]\n");
    let tmp_s = tmp.to_string_lossy().into_owned();

    // CLI flags + OTel/Pyroscope env derivation branches (otel.rs:39-48)
    for (args, otel, pyro) in [
        (vec!["-h"], "", ""),
        (
            vec![tmp_s.as_str(), "@", ".edict", "--ci"],
            "http://127.0.0.1:4318",
            "",
        ),
        (
            vec![tmp_s.as_str(), "@", ".edict", "--no-color"],
            "http://127.0.0.1:9999",
            "http://127.0.0.1:4040",
        ),
        (vec!["--unknown-flag"], "", ""),
    ] {
        let _ = Command::new(bin)
            .args(&args)
            .env("OTEL_EXPORTER_OTLP_ENDPOINT", otel)
            .env("EDICT_PYROSCOPE_ENDPOINT", pyro)
            .status();
    }

    // EDICT_MCP_PORT success + occupied-port bind failure (mcp/http.rs:61-65 + main.rs err exit)
    let _ = Command::new(bin)
        .args(["mcp", tmp_s.as_str(), "@", ".edict", "--stdio"])
        .env("EDICT_MCP_PORT", "4298")
        .env("OTEL_EXPORTER_OTLP_ENDPOINT", "")
        .stdin(Stdio::null())
        .status();

    let occupied = TcpListener::bind("127.0.0.1:0").expect("bind occupied port");
    let busy_port = occupied.local_addr().expect("addr").port().to_string();
    let _ = Command::new(bin)
        .args(["mcp", tmp_s.as_str(), "@", ".edict", "--stdio"])
        .env("EDICT_MCP_PORT", &busy_port)
        .env("OTEL_EXPORTER_OTLP_ENDPOINT", "")
        .stdin(Stdio::null())
        .status();
    drop(occupied);

    // Bare `edict` (default `. @ .edict`) + `--ci` failing exit path
    let _ = Command::new(bin)
        .current_dir(&tmp)
        .env("OTEL_EXPORTER_OTLP_ENDPOINT", "")
        .status();

    let _ = fs::create_dir_all(tmp.join("src"));
    let _ = fs::write(tmp.join("src/fail.js"), "eval('x');\n");
    let _ = fs::write(
        tmp.join(".edict/data.jsonl"),
        "[\"./schema.json\"]\n[1,\"law\",\"no-eval\",\"gate\",\"^src/.*\",\"^$\",\"eval\\\\(\",\"No eval\",\"Fix\"]\n",
    );
    let _ = Command::new(bin)
        .args([tmp_s.as_str(), "@", ".edict", "--ci"])
        .env("OTEL_EXPORTER_OTLP_ENDPOINT", "")
        .status();

    if let Ok(mut child) = Command::new(bin)
        .args(["mcp", tmp_s.as_str(), "@", ".edict", "--stdio"])
        .env("EDICT_MCP_PORT", "4297")
        .env("OTEL_EXPORTER_OTLP_ENDPOINT", "")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        if let Some(mut stdin) = child.stdin.take() {
            use std::io::Write;
            let _ = stdin.write_all(b"\n\n");
        }
        let _ = child.wait();
    }

    let _ = fs::remove_dir_all(&tmp);

    let status = Command::new("sh")
        .arg("tests/e2e.sh")
        .env("EDICT_BIN", bin)
        .env("OTEL_EXPORTER_OTLP_ENDPOINT", "")
        .status()
        .expect("spawn sh tests/e2e.sh");
    assert!(status.success(), "tests/e2e.sh failed");
}
