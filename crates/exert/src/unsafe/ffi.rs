use crate::abi::{
    HostValidateFn, OP_AMEND, OP_CHECK_BATCH, OP_CLEAR, OP_EXPORT_CSV, OP_FSA_START, OP_FSA_STEP,
    OP_PEEK, OP_PRUNE_HISTORY, OP_TOP_K, OP_WALK_CHECK, pack_reply,
};
use crate::compile::HotEngine;
use crate::csv::{CsvArg, format_csv, parse_fact_line, parse_rows_csv};
use crate::export_wasm_abi;
use crate::model::{DEFAULT_MAX_TOTAL_STEPS, HARD_MAX_LOOPS, LawBook};
use crate::runner::{RunStatus, StepInput};
use crate::store::{GraphStore, MemStore, NodeKind};
use crate::types::{ExertErr, ExertResult, WireReply};
use crate::validate::{Validator, validate};
use crate::vec::parse_int_vec;
use std::borrow::Cow;
use std::cell::{Cell, RefCell};

#[derive(Default)]
struct Realm {
    store: MemStore<CsvArg>,
    book: LawBook<CsvArg>,
    engine: Option<HotEngine<CsvArg>>,
}

thread_local! {
    static REALM: RefCell<Realm> = RefCell::new(Realm::default());
    static HOST_CB: Cell<Option<HostValidateFn>> = const { Cell::new(None) };
}

#[unsafe(no_mangle)]
pub extern "C" fn exert_set_validator(cb: Option<HostValidateFn>) {
    HOST_CB.with(|c| c.set(cb));
}

struct FfiMux;

impl Validator<CsvArg, str, String> for FfiMux {
    fn validate(&self, op: &str, args: &CsvArg, usr: &str) -> ExertResult<String> {
        match validate(op, args, usr) {
            Err(ExertErr { code: 404, .. }) => match call_host(op, &args.format_raw(), usr) {
                0 => Ok(usr.to_owned()),
                404 => Err(ExertErr {
                    code: 404,
                    err: "E_UNKNOWN_OP",
                    resp: None,
                }),
                code => Err(ExertErr {
                    code,
                    err: "E_HOST_RULE",
                    resp: Some(usr.to_owned()),
                }),
            },
            other => other,
        }
    }
}

fn call_host(op: &str, arg: &str, usr: &str) -> i32 {
    let p = (
        op.as_ptr(),
        op.len(),
        arg.as_ptr(),
        arg.len(),
        usr.as_ptr(),
        usr.len(),
    );
    if let Some(cb) = HOST_CB.with(Cell::get) {
        return cb(p.0, p.1, p.2, p.3, p.4, p.5);
    }
    #[cfg(all(target_arch = "wasm32", feature = "wasm-host"))]
    return unsafe { crate::abi::host_validate(p.0, p.1, p.2, p.3, p.4, p.5) };
    #[cfg(not(all(target_arch = "wasm32", feature = "wasm-host")))]
    404
}

fn fmt_wire(prefix: &str, w: &WireReply<String>) -> String {
    format!(
        "{prefix}{},{},{}\n",
        w.0,
        w.1.unwrap_or(""),
        w.2.as_deref().unwrap_or("")
    )
}

fn handle_amend(input: &[u8]) -> Vec<u8> {
    let rows = match parse_rows_csv(input) {
        Ok(r) => r,
        Err(e) => return pack_reply(12, e.code.as_bytes()),
    };
    let count = rows.len() as u32;
    REALM.with(|r| {
        let mut realm = r.borrow_mut();
        let mut cand = realm.store.clone();
        if cand.amend_batch(rows.clone()).is_err() {
            return pack_reply(12, b"E_STORE_AMEND");
        }
        let Ok(book) = cand.compile_book() else {
            return pack_reply(12, b"E_COMPILE_BOOK");
        };
        if cand.nodes().iter().any(|n| n.kind == NodeKind::State) {
            match realm.engine.as_mut() {
                Some(eng) => {
                    if eng.amend_batch(rows).is_err() {
                        return pack_reply(12, b"E_COMPILE_FSA");
                    }
                    realm.store = eng.store().clone();
                }
                None => match HotEngine::new(cand.clone(), HARD_MAX_LOOPS) {
                    Ok(eng) => {
                        realm.store = cand;
                        realm.engine = Some(eng);
                    }
                    Err(_) => return pack_reply(12, b"E_COMPILE_FSA"),
                },
            }
        } else {
            realm.store = cand;
        }
        realm.book = book;
        pack_reply(0, &count.to_le_bytes())
    })
}

fn handle_check_batch(text: &str) -> Vec<u8> {
    let (mut out, mut failed) = (String::new(), false);
    REALM.with(|r| {
        let realm = r.borrow();
        for line in text.lines().map(|l| l.trim_end_matches('\r').trim()) {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((id, arg)) = parse_fact_line(line) else {
                failed = true;
                out.push_str(",12,E_FACT_SYNTAX,\n");
                continue;
            };
            let w = WireReply::from(realm.book.check(&FfiMux, id, &arg));
            failed |= w.0 != 0;
            out.push_str(&fmt_wire(&format!("{id},"), &w));
        }
    });
    pack_reply(i32::from(failed), out.as_bytes())
}

fn handle_walk_or_topk(op: u32, text: &str) -> Vec<u8> {
    let mut p = text.trim().splitn(4, ',');
    let (Some(a), Some(b), Some(c), Some(d)) = (p.next(), p.next(), p.next(), p.next()) else {
        return pack_reply(12, b"E_ARGS");
    };
    if op == OP_WALK_CHECK {
        let Ok(depth) = c.trim().parse::<u8>() else {
            return pack_reply(12, b"E_WALK_DEPTH");
        };
        let rel = (!b.trim().is_empty()).then_some(b.trim());
        let (mut out, mut failed) = (String::new(), false);
        REALM.with(|r| {
            let realm = r.borrow();
            for id in realm.store.walk_ids(a.trim(), rel, depth) {
                let w = WireReply::from(realm.book.check(&FfiMux, &id, d));
                failed |= w.0 != 0;
                out.push_str(&fmt_wire(&format!("{id},"), &w));
            }
        });
        pack_reply(i32::from(failed), out.as_bytes())
    } else {
        let (Ok(k), Ok(qv)) = (a.trim().parse::<usize>(), parse_int_vec(d)) else {
            return pack_reply(12, b"E_TOPK_PARSE");
        };
        let flt = (!b.trim().is_empty() || !c.trim().is_empty())
            .then(|| (b.trim(), (!c.trim().is_empty()).then_some(c.trim())));
        REALM.with(|r| match r.borrow().store.top_k(&qv, flt, k) {
            Ok(hits) => {
                let body: String = hits
                    .into_iter()
                    .map(|(id, s)| format!("{id},{s}\n"))
                    .collect();
                pack_reply(0, body.as_bytes())
            }
            Err(e) => pack_reply(12, e.as_bytes()),
        })
    }
}

fn handle_fsa_step_or_peek(op: u32, text: &str) -> Vec<u8> {
    if op == OP_PEEK {
        let (csv_part, facts_opt) = text
            .split_once("\n---\n")
            .map_or((text, None), |(c, f)| (c, Some(f)));
        let Ok(overlay) = parse_rows_csv(csv_part.as_bytes()) else {
            return pack_reply(12, b"E_PEEK_CSV");
        };
        let pairs: Vec<(&str, Cow<'_, str>)> = facts_opt
            .into_iter()
            .flat_map(str::lines)
            .filter_map(parse_fact_line)
            .collect();
        let dry = (!pairs.is_empty()).then_some(StepInput {
            facts: pairs.as_slice(),
            mutated: false,
        });
        return REALM.with(|r| {
            let realm = r.borrow();
            let Some(eng) = realm.engine.as_ref() else {
                return pack_reply(409, b"E_NO_FSA");
            };
            match eng.peek(overlay, &FfiMux, dry) {
                Ok(rep) => {
                    let msg = format!(
                        "rev={},start={},next={},accepted={}",
                        rep.rev,
                        rep.start_state.unwrap_or_default(),
                        rep.dry_run_next.unwrap_or_default(),
                        u8::from(rep.dry_run_accepted),
                    );
                    pack_reply(0, msg.as_bytes())
                }
                Err(_) => pack_reply(12, b"E_PEEK_COMPILE"),
            }
        });
    }
    let mut lines = text.lines();
    let mutated = lines.next().is_some_and(|h| h.trim() == "mutated=1");
    let pairs: Vec<(&str, Cow<'_, str>)> = lines.filter_map(parse_fact_line).collect();
    REALM.with(|r| {
        let mut realm = r.borrow_mut();
        let Some(eng) = realm.engine.as_mut() else {
            return pack_reply(409, b"E_NO_FSA");
        };
        match eng.advance(
            &FfiMux,
            StepInput {
                facts: pairs.as_slice(),
                mutated,
            },
        ) {
            RunStatus::Continue(req) => pack_reply(
                0,
                format!("CONTINUE,{},{}", req.state_name, req.attempt).as_bytes(),
            ),
            RunStatus::Accepted { .. } => pack_reply(0, b"ACCEPTED"),
            RunStatus::Rejected { err, .. } => pack_reply(err.code, err.err.as_bytes()),
            RunStatus::Exhausted { .. } => pack_reply(429, b"E_EXHAUSTED"),
        }
    })
}

pub fn ffi_dispatch(op: u32, input: &[u8]) -> Vec<u8> {
    match op {
        OP_AMEND => handle_amend(input),
        OP_CLEAR => {
            REALM.with(|r| *r.borrow_mut() = Realm::default());
            pack_reply(0, &[])
        }
        OP_EXPORT_CSV => REALM.with(|r| pack_reply(0, format_csv(&r.borrow().store).as_bytes())),
        OP_PRUNE_HISTORY => REALM.with(|r| {
            let mut realm = r.borrow_mut();
            let n = realm.store.prune_history() as u32;
            if let Some(eng) = realm.engine.as_mut() {
                eng.prune_history();
            }
            pack_reply(0, &n.to_le_bytes())
        }),
        OP_FSA_START => REALM.with(|r| {
            let mut realm = r.borrow_mut();
            let Some(eng) = realm.engine.as_mut() else {
                return pack_reply(409, b"E_NO_FSA");
            };
            let req = eng.start_run(DEFAULT_MAX_TOTAL_STEPS);
            pack_reply(
                0,
                format!("{},{}", req.state_name, req.action.unwrap_or("")).as_bytes(),
            )
        }),
        OP_CHECK_BATCH | OP_WALK_CHECK | OP_TOP_K | OP_FSA_STEP | OP_PEEK => {
            let Ok(text) = core::str::from_utf8(input) else {
                return pack_reply(12, b"E_UTF8");
            };
            match op {
                OP_CHECK_BATCH => handle_check_batch(text),
                OP_WALK_CHECK | OP_TOP_K => handle_walk_or_topk(op, text),
                _ => handle_fsa_step_or_peek(op, text),
            }
        }
        _ => pack_reply(404, b"E_UNKNOWN_REALM_OP"),
    }
}

export_wasm_abi!(exert_call, ffi_dispatch);
