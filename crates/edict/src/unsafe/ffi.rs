use crate::abi::{OP_AMEND, OP_CHECK_BATCH, OP_CLEAR, OP_TOP_K, OP_WALK_CHECK};
use crate::csv::{CsvArg, CsvGraphParser, parse_fact_line};
use crate::graph::EdgeFilter;
use crate::traits::ByteParser;
use crate::types::{EdictErr, EdictResult, NodeExt, WireReply};
use crate::validate::{Validator, validate};
use crate::vec::parse_int_vec;
use crate::{LawBook, export_wasm_abi};
use std::cell::{Cell, RefCell};

pub type HostValidateFn =
    extern "C" fn(*const u8, usize, *const u8, usize, *const u8, usize) -> i32;

#[cfg(all(target_arch = "wasm32", feature = "wasm-host"))]
#[link(wasm_import_module = "edict")]
unsafe extern "C" {
    fn host_validate(
        op_p: *const u8,
        op_l: usize,
        arg_p: *const u8,
        arg_l: usize,
        usr_p: *const u8,
        usr_l: usize,
    ) -> i32;
}

thread_local! {
    static BOOK: RefCell<LawBook<CsvArg, NodeExt<()>>> = RefCell::new(LawBook::new());
    static HOST_CB: Cell<Option<HostValidateFn>> = const { Cell::new(None) };
}

#[unsafe(no_mangle)]
pub extern "C" fn edict_set_validator(cb: Option<HostValidateFn>) {
    HOST_CB.with(|c| c.set(cb));
}

struct FfiMux;

impl Validator<CsvArg, str, String> for FfiMux {
    fn validate(&self, op: &str, args: &CsvArg, usr: &str) -> EdictResult<String> {
        match validate(op, args, usr) {
            Err(EdictErr { code: 404, .. }) => match call_host(op, &args.format_raw(), usr) {
                0 => Ok(usr.to_owned()),
                404 => Err(EdictErr {
                    code: 404,
                    err: "E_UNKNOWN_OP",
                    resp: None,
                }),
                code => Err(EdictErr {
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
    let (op_p, op_l, arg_p, arg_l, usr_p, usr_l) = (
        op.as_ptr(),
        op.len(),
        arg.as_ptr(),
        arg.len(),
        usr.as_ptr(),
        usr.len(),
    );
    if let Some(cb) = HOST_CB.with(Cell::get) {
        return cb(op_p, op_l, arg_p, arg_l, usr_p, usr_l);
    }
    #[cfg(all(target_arch = "wasm32", feature = "wasm-host"))]
    return unsafe { host_validate(op_p, op_l, arg_p, arg_l, usr_p, usr_l) };
    #[cfg(not(all(target_arch = "wasm32", feature = "wasm-host")))]
    404
}

fn pack_i32(code: i32, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + body.len());
    out.extend_from_slice(&code.to_le_bytes());
    out.extend_from_slice(body);
    out
}

fn fmt_wire(prefix: &str, w: &WireReply<String>) -> String {
    format!(
        "{prefix}{},{},{}\n",
        w.0,
        w.1.unwrap_or(""),
        w.2.as_deref().unwrap_or("")
    )
}

pub fn ffi_dispatch(op: u32, input: &[u8]) -> Vec<u8> {
    match op {
        OP_AMEND => match CsvGraphParser.parse_bytes(input) {
            Ok(laws) => BOOK.with(|b| match b.borrow_mut().amend(laws) {
                Ok(n) => pack_i32(0, &(n as u32).to_le_bytes()),
                Err(e) => pack_i32(e.code, e.err.as_bytes()),
            }),
            Err(e) => pack_i32(12, e.as_bytes()),
        },
        OP_CHECK_BATCH => {
            let Ok(text) = core::str::from_utf8(input) else {
                return pack_i32(12, b"E_UTF8");
            };
            let (mut out, mut failed) = (String::new(), false);
            BOOK.with(|b| {
                let book = b.borrow();
                for line in text.lines().map(|l| l.trim_end_matches('\r').trim()) {
                    if line.is_empty() || line.starts_with('#') {
                        continue;
                    }
                    let Some((id, arg)) = parse_fact_line(line) else {
                        failed = true;
                        out.push_str("12,E_FACT_SYNTAX,\n");
                        continue;
                    };
                    let w = WireReply::from(book.check(&FfiMux, id, arg));
                    failed |= w.0 != 0;
                    out.push_str(&fmt_wire("", &w));
                }
            });
            pack_i32(i32::from(failed), out.as_bytes())
        }
        OP_CLEAR => {
            BOOK.with(|b| b.borrow_mut().clear());
            pack_i32(0, &[])
        }
        OP_WALK_CHECK => {
            let Ok(text) = core::str::from_utf8(input) else {
                return pack_i32(12, b"E_UTF8");
            };
            let mut p = text.trim().splitn(4, ',');
            let (Some(root), Some(rel), Some(d_s), Some(arg)) =
                (p.next(), p.next(), p.next(), p.next())
            else {
                return pack_i32(12, b"E_WALK_ARGS");
            };
            let Ok(depth) = d_s.trim().parse::<u8>() else {
                return pack_i32(12, b"E_WALK_DEPTH");
            };
            let rel_opt = (!rel.trim().is_empty()).then_some(rel.trim());
            let rows = BOOK.with(|b| {
                b.borrow()
                    .walk_check(&FfiMux, root.trim(), rel_opt, depth, arg)
            });
            let (mut out, mut failed) = (String::new(), false);
            for (id, res) in rows {
                let w = WireReply::from(res);
                failed |= w.0 != 0;
                out.push_str(&fmt_wire(&format!("{id},"), &w));
            }
            pack_i32(i32::from(failed), out.as_bytes())
        }
        OP_TOP_K => {
            let Ok(text) = core::str::from_utf8(input) else {
                return pack_i32(12, b"E_UTF8");
            };
            let mut p = text.trim().splitn(4, ',');
            let (Some(k_s), Some(rel), Some(tgt), Some(v_s)) =
                (p.next(), p.next(), p.next(), p.next())
            else {
                return pack_i32(12, b"E_TOPK_ARGS");
            };
            let (Ok(k), Ok(qvec)) = (k_s.trim().parse::<usize>(), parse_int_vec(v_s)) else {
                return pack_i32(12, b"E_TOPK_PARSE");
            };
            let filter = (!rel.trim().is_empty() || !tgt.trim().is_empty()).then(|| EdgeFilter {
                rel: rel.trim(),
                target: (!tgt.trim().is_empty()).then_some(tgt.trim()),
            });
            match BOOK.with(|b| b.borrow().top_k(&qvec, filter, k)) {
                Ok(hits) => {
                    let body: String = hits
                        .into_iter()
                        .map(|(id, s)| format!("{id},{s}\n"))
                        .collect();
                    pack_i32(0, body.as_bytes())
                }
                Err(e) => pack_i32(12, e.as_bytes()),
            }
        }
        _ => pack_i32(404, b"E_UNKNOWN_REALM_OP"),
    }
}

export_wasm_abi!(edict_call, ffi_dispatch);
