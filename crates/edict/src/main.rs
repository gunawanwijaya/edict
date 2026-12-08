#![forbid(unsafe_code)]
use std::env;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, BufWriter, Write};
use std::process::ExitCode;

use edict::csv::{CsvArg, parse_csv, parse_fact_line};
use edict::{EdictResult, LawBook, Validator, WireReply, validate};

struct BareMux;
impl Validator<CsvArg, str, String> for BareMux {
    fn validate(&self, op: &str, store_args: &CsvArg, user_arg: &str) -> EdictResult<String> {
        validate(op, store_args, user_arg)
    }
}

fn has_utf16_bom(b: &[u8]) -> bool {
    b.starts_with(&[0xFF, 0xFE]) || b.starts_with(&[0xFE, 0xFF])
}

fn run_stream(book: &LawBook<CsvArg>, reader: Box<dyn BufRead>) -> ExitCode {
    let mux = BareMux;
    let mut out = BufWriter::new(io::stdout().lock());
    let mut failed = false;

    for (idx, line_res) in reader.lines().enumerate() {
        let Ok(mut line) = line_res else {
            return ExitCode::from(2);
        };
        if idx == 0
            && let Some(stripped) = line.strip_prefix('\u{feff}')
        {
            line = stripped.to_owned();
        }
        let trimmed = line.trim_end_matches('\r');
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some((id, user_arg)) = parse_fact_line(trimmed) else {
            let _ = writeln!(out, ",12,E_FACT_SYNTAX,");
            let _ = out.flush();
            failed = true;
            continue;
        };
        let wire = WireReply::from(book.check(&mux, id, &user_arg));
        if wire.0 != 0 {
            failed = true;
        }
        let _ = writeln!(
            out,
            "{id},{},{},{}",
            wire.0,
            wire.1.unwrap_or(""),
            wire.2.as_deref().unwrap_or("")
        );
        let _ = out.flush();
    }
    ExitCode::from(u8::from(failed))
}

fn main() -> ExitCode {
    let mut args = env::args_os().skip(1);
    let Some(rules_path) = args.next() else {
        eprintln!("usage: edict <rules.csv> [facts.csv]");
        return ExitCode::from(2);
    };

    let raw_rules = match fs::read(&rules_path) {
        Ok(b) if !has_utf16_bom(&b) => b,
        Ok(_) => {
            eprintln!("edict: E_UTF16_UNSUPPORTED_USE_UTF8");
            return ExitCode::from(2);
        }
        Err(e) => {
            eprintln!("edict: {e}");
            return ExitCode::from(2);
        }
    };

    let store = match parse_csv(&raw_rules) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("edict: {e}");
            return ExitCode::from(2);
        }
    };
    let book = match store.compile_book() {
        Ok(b) => b,
        Err(e) => {
            eprintln!("edict: {e:?}");
            return ExitCode::from(2);
        }
    };

    let reader: Box<dyn BufRead> = match args.next() {
        Some(facts_path) => match File::open(facts_path) {
            Ok(f) => Box::new(BufReader::new(f)),
            Err(e) => {
                eprintln!("edict: {e}");
                return ExitCode::from(2);
            }
        },
        None => Box::new(BufReader::new(io::stdin().lock())),
    };

    run_stream(&book, reader)
}
