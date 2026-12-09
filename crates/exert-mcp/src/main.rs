#![forbid(unsafe_code)]

use exert_mcp::canon::{CanonLocation, ExertStore};
use exert_mcp::{gates, otel, server};
use std::collections::BTreeMap;
use std::io::{self, IsTerminal, Read};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

struct CliArgs {
    serve: bool,
    stdio: bool,
    no_color: bool,
    project: PathBuf,
    canon_target: PathBuf,
    explicit_canon: bool,
}

fn parse_args_from(
    raw: &[String],
    env_no_color: bool,
    stdin_is_tty: bool,
) -> Result<CliArgs, String> {
    let mut serve = false;
    let mut stdio_override: Option<bool> = None;
    let mut no_color = env_no_color;
    let mut positional: Vec<String> = Vec::new();
    let mut explicit_rel: Option<String> = None;

    let mut i = 0;
    while i < raw.len() {
        match raw[i].as_str() {
            "serve" if i == 0 => serve = true,
            "check" if i == 0 => serve = false,
            "--http" => stdio_override = Some(false),
            "--stdio" => stdio_override = Some(true),
            "--no-color" | "--ci" => no_color = true,
            "@" | "-f" | "--file" => {
                i += 1;
                explicit_rel = Some(
                    raw.get(i)
                        .cloned()
                        .ok_or_else(|| "Expected path after '-f' or '@'".to_string())?,
                );
            }
            "-V" | "--version" => {
                println!("exert-mcp {}", env!("CARGO_PKG_VERSION"));
                std::process::exit(0);
            }
            "-h" | "--help" => {
                println!(
                    "exert-mcp {}\n\nUsage:\n  exert-mcp [check] [project|file.jsonl] [--ci|--no-color]\n  exert-mcp serve [project|file.jsonl] [--http|--stdio]",
                    env!("CARGO_PKG_VERSION")
                );
                std::process::exit(0);
            }
            flag if flag.starts_with('-') => {
                return Err(format!("EXERT_CLI_ERROR: unknown flag '{flag}'"));
            }
            other => positional.push(other.to_string()),
        }
        i += 1;
    }

    let first = positional.first().map(String::as_str);
    let (project, explicit_rel) = match (first, explicit_rel) {
        (Some(p), None) if p.ends_with(".jsonl") || Path::new(p).is_file() => {
            let path = PathBuf::from(p);
            let dir = path
                .parent()
                .filter(|d| !d.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new("."))
                .to_path_buf();
            let file = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| ".exert.jsonl".to_string());
            (dir, Some(file))
        }
        (Some(p), rel) => (PathBuf::from(p), rel),
        (None, rel) => (PathBuf::from("."), rel),
    };

    let loc = CanonLocation::resolve(&project, explicit_rel.as_deref());
    let canon_target = if loc.root_file == "data.jsonl" {
        loc.dir.clone()
    } else {
        loc.root_path()
    };

    Ok(CliArgs {
        serve,
        stdio: stdio_override.unwrap_or(!stdin_is_tty),
        no_color,
        project,
        canon_target,
        explicit_canon: explicit_rel.is_some(),
    })
}

fn parse_args() -> Result<CliArgs, String> {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    parse_args_from(
        &raw,
        std::env::var_os("NO_COLOR").is_some(),
        io::stdin().is_terminal(),
    )
}

fn paint(enabled: bool, code: &str, text: &str) -> String {
    if enabled {
        format!("\x1b[{code}m{text}\x1b[0m")
    } else {
        text.to_string()
    }
}

fn read_piped_facts(store: &ExertStore) -> Result<Option<BTreeMap<String, i64>>, String> {
    if io::stdin().is_terminal() || !store.facts.iter().any(|f| f.toggle != 0) {
        return Ok(None);
    }
    let mut buf = String::new();
    io::stdin()
        .read_to_string(&mut buf)
        .map_err(|e| format!("EXERT_IO_ERROR: failed reading stdin facts: {e}"))?;
    if buf.trim().is_empty() {
        return Ok(None);
    }
    gates::parse_stdin_facts(&buf).map(Some)
}

fn run_check(cli: &CliArgs) -> ExitCode {
    let color_out = !cli.no_color && io::stdout().is_terminal();
    let color_err = !cli.no_color && io::stderr().is_terminal();

    let loc = CanonLocation::from_path(&cli.canon_target);
    if !loc.exists && !cli.explicit_canon {
        println!(
            "{} (uninitialized — run 'exert-mcp serve' to stage starter laws)",
            paint(color_out, "1;32", "[exert] PASS")
        );
        return ExitCode::SUCCESS;
    }

    let store = match ExertStore::load_location(&loc) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("{} {e}", paint(color_err, "1;31", "[ERROR]"));
            return ExitCode::FAILURE;
        }
    };

    let piped_facts = match read_piped_facts(&store) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("{} {e}", paint(color_err, "1;31", "[ERROR]"));
            return ExitCode::FAILURE;
        }
    };

    let otel = otel::OtelClient::from_env();
    let verdict =
        gates::run_all_gates_with_facts(&cli.project, &store, &otel, piped_facts.as_ref());
    for line in &verdict.fact_lines {
        println!("{line}");
    }
    for a in &verdict.advisories {
        eprintln!("{} {a}", paint(color_err, "33", "[ADVISORY]"));
    }
    if !verdict.ok {
        for err in &verdict.errors {
            eprintln!("{} {err}", paint(color_err, "1;31", "[FAIL]"));
        }
        return ExitCode::FAILURE;
    }

    println!(
        "{} ({} laws, {} gates, {} ratchets, {} facts)",
        paint(color_out, "1;32", "[exert] PASS"),
        store.laws.iter().filter(|l| l.toggle != 0).count(),
        store.gates.iter().filter(|g| g.toggle != 0).count(),
        store.ratchets.iter().filter(|r| r.toggle != 0).count(),
        if piped_facts.is_some() {
            store.facts.iter().filter(|f| f.toggle != 0).count()
        } else {
            0
        }
    );
    ExitCode::SUCCESS
}

fn main() -> ExitCode {
    let cli = match parse_args() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    if cli.serve {
        return match server::run_mcp(&cli.project, &cli.canon_target, cli.stdio) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("{e}");
                ExitCode::FAILURE
            }
        };
    }
    run_check(&cli)
}
