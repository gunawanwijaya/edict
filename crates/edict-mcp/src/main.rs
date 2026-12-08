#![forbid(unsafe_code)]

mod book_store;
mod gate;
mod mcp;
mod model;
mod otel;

#[cfg(test)]
#[path = "../tests/unit/mod.rs"]
mod tests;

use model::CanonLocation;
use std::io::{self, IsTerminal};
use std::path::PathBuf;
use std::process::ExitCode;

struct CliArgs {
    mcp: bool,
    stdio: bool,
    no_color: bool,
    project: PathBuf,
    canon_target: PathBuf,
    explicit_canon: bool,
}

fn parse_args_from(raw: &[String], env_no_color: bool) -> Result<CliArgs, String> {
    let mut mcp = false;
    let mut stdio = false;
    let mut no_color = env_no_color;
    let mut positional: Vec<String> = Vec::new();
    let mut explicit_rel: Option<String> = None;

    let mut i = 0;
    while i < raw.len() {
        match raw[i].as_str() {
            "serve" if i == 0 => {
                mcp = true;
                stdio = true; // Default transport for `edict-mcp serve`!
            }
            "check" if i == 0 => {
                mcp = false;
            }
            "mcp" if i == 0 => mcp = true, // Legacy compat for existing unit/e2e tests
            "--http" => stdio = false,     // Switches `edict-mcp serve --http` to :4200+ HTTP/SSE
            "--stdio" => stdio = true,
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
                println!("edict {}", env!("CARGO_PKG_VERSION"));
                std::process::exit(0);
            }
            "-h" | "--help" => {
                println!(
                    "edict {}\n\nUsage:\n  edict [project] [-f .edict.jsonl] [--ci|--no-color]\n  edict mcp [project] [-f .edict.jsonl] [--stdio]",
                    env!("CARGO_PKG_VERSION")
                );
                std::process::exit(0);
            }
            flag if flag.starts_with('-') => {
                return Err(format!("EDICT_CLI_ERROR: unknown flag '{flag}'"));
            }
            other => positional.push(other.to_string()),
        }
        i += 1;
    }

    let project = positional
        .first()
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    let loc = CanonLocation::resolve(&project, explicit_rel.as_deref());
    let canon_target = if loc.root_file == "data.jsonl" {
        loc.dir.clone()
    } else {
        loc.root_path()
    };

    Ok(CliArgs {
        mcp,
        stdio,
        no_color,
        project,
        canon_target,
        explicit_canon: explicit_rel.is_some(),
    })
}

fn parse_args() -> Result<CliArgs, String> {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    parse_args_from(&raw, std::env::var_os("NO_COLOR").is_some())
}

fn paint(enabled: bool, code: &str, text: &str) -> String {
    if enabled {
        format!("\x1b[{code}m{text}\x1b[0m")
    } else {
        text.to_string()
    }
}

fn main() -> ExitCode {
    let cli = match parse_args() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };

    if cli.mcp {
        return match mcp::run_mcp(&cli.project, &cli.canon_target, cli.stdio) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("{e}");
                ExitCode::FAILURE
            }
        };
    }

    let color_out = !cli.no_color && io::stdout().is_terminal();
    let color_err = !cli.no_color && io::stderr().is_terminal();

    let loc = CanonLocation::from_path(&cli.canon_target);
    if !loc.exists && !cli.explicit_canon {
        println!(
            "{} (uninitialized — run 'edict mcp' to stage starter laws)",
            paint(color_out, "1;32", "[edict] PASS")
        );
        return ExitCode::SUCCESS;
    }

    let store = match model::EdictStore::load_location(&loc) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("{} {e}", paint(color_err, "1;31", "[ERROR]"));
            return ExitCode::FAILURE;
        }
    };

    let otel = otel::OtelClient::from_env();
    let verdict = gate::run_all_gates(&cli.project, &store, &otel);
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
        "{} ({} laws, {} gates, {} ratchets)",
        paint(color_out, "1;32", "[edict] PASS"),
        store.laws.iter().filter(|l| l.toggle != 0).count(),
        store.gates.iter().filter(|g| g.toggle != 0).count(),
        store.ratchets.iter().filter(|r| r.toggle != 0).count()
    );
    ExitCode::SUCCESS
}
