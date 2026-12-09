#![cfg(all(feature = "std", feature = "csv", feature = "wasm-abi"))]
#![allow(unsafe_code)]

use exert::WASM_ABI_VERSION;
use exert::abi::{
    MAX_FRAME_BYTES, OP_ABI_VERSION, OP_AMEND, OP_CHECK_BATCH, OP_CLEAR, OP_EXPORT_CSV,
    OP_FSA_START, OP_FSA_STEP, OP_PEEK, OP_PRUNE_HISTORY, OP_TOP_K, OP_WALK_CHECK,
};
use exert::ffi::{alloc, dealloc, exert_call, exert_set_validator};

fn call_ffi(op: u32, payload: &[u8]) -> (i32, Vec<u8>) {
    let mut out_len = 0usize;
    let in_ptr = if payload.is_empty() {
        core::ptr::null()
    } else {
        let p = alloc(payload.len());
        unsafe { core::ptr::copy_nonoverlapping(payload.as_ptr(), p, payload.len()) };
        p as *const u8
    };
    let out_ptr = unsafe { exert_call(op, in_ptr, payload.len(), &mut out_len) };
    if !payload.is_empty() {
        unsafe { dealloc(in_ptr as *mut u8, payload.len()) };
    }
    let bytes = if out_ptr.is_null() || out_len == 0 {
        Vec::new()
    } else {
        let slice = unsafe { core::slice::from_raw_parts(out_ptr, out_len) }.to_vec();
        unsafe { dealloc(out_ptr, out_len) };
        slice
    };
    let code = i32::from_le_bytes(bytes[..4].try_into().unwrap());
    (code, bytes[4..].to_vec())
}

extern "C" fn custom_host(
    op_p: *const u8,
    op_l: usize,
    _arg_p: *const u8,
    _arg_l: usize,
    usr_p: *const u8,
    usr_l: usize,
) -> i32 {
    let op = unsafe { core::str::from_utf8_unchecked(core::slice::from_raw_parts(op_p, op_l)) };
    let usr = unsafe { core::str::from_utf8_unchecked(core::slice::from_raw_parts(usr_p, usr_l)) };
    if op == "host.even" {
        if usr.parse::<i64>().is_ok_and(|n| n % 2 == 0) {
            0
        } else {
            7
        }
    } else {
        404
    }
}

#[test]
fn ffi_abi_version_alloc_guards_walk_topk_and_host_callback() {
    let _ = alloc(0);
    let _ = alloc(MAX_FRAME_BYTES + 1);
    let (code, ver) = call_ffi(OP_ABI_VERSION, &[]);
    assert_eq!(code, 0);
    assert_eq!(
        u32::from_le_bytes(ver.try_into().unwrap()),
        WASM_ABI_VERSION
    );

    call_ffi(OP_CLEAR, &[]);
    exert_set_validator(Some(custom_host));

    let csv = "\
kind,id,on,op,args,edges,vec
G,g1,1,within,1..10,requires:g2,10|0
G,g2,1,host.even,0,,2|8
";
    assert_eq!(call_ffi(OP_AMEND, csv.as_bytes()).0, 0);
    assert_eq!(call_ffi(OP_CHECK_BATCH, b"g1,4\n").0, 0);
    assert_eq!(call_ffi(OP_CHECK_BATCH, b"g1,5\n").0, 1);
    assert_eq!(call_ffi(OP_WALK_CHECK, b"g1,requires,2,4").0, 0);

    let (tk_code, tk_body) = call_ffi(OP_TOP_K, b"1,,g2,10|0");
    assert_eq!(tk_code, 0);
    assert_eq!(String::from_utf8(tk_body).unwrap(), "g1,100\n");

    exert_set_validator(None);
    assert_eq!(call_ffi(999, &[]).0, 404);
}

#[test]
fn ffi_fsa_lifecycle_peek_export_and_prune() {
    call_ffi(OP_CLEAR, &[]);
    let fsa = "\
kind,id,on,op,args,edges,meta
G,g1,1,within,10..20,,
S,s1,1,act.1,g1,on_pass:s2,start=1
S,s2,1,act.2,,,
";
    assert_eq!(call_ffi(OP_AMEND, fsa.as_bytes()).0, 0);
    // Amend g1 to create history snapshot g1@1
    assert_eq!(
        call_ffi(OP_AMEND, b"kind,id,op,args\nG,g1,within,10..30\n").0,
        0
    );

    let (_, exported) = call_ffi(OP_EXPORT_CSV, &[]);
    assert!(String::from_utf8(exported).unwrap().contains("g1@1"));

    let (st_code, st_body) = call_ffi(OP_FSA_START, &[]);
    assert_eq!(st_code, 0);
    assert_eq!(String::from_utf8(st_body).unwrap(), "s1,act.1");

    let (pk_code, pk_body) = call_ffi(OP_PEEK, b"kind,id,on,op\nS,s2,0,act.2\n---\ng1,25\n");
    assert_eq!(pk_code, 0);
    assert!(String::from_utf8(pk_body).unwrap().contains("accepted=1"));

    let (step1_c, step1_b) = call_ffi(OP_FSA_STEP, b"mutated=0\ng1,25\n");
    assert_eq!(step1_c, 0);
    assert_eq!(String::from_utf8(step1_b).unwrap(), "CONTINUE,s2,1");

    let (step2_c, step2_b) = call_ffi(OP_FSA_STEP, b"mutated=0\n");
    assert_eq!(step2_c, 0);
    assert_eq!(String::from_utf8(step2_b).unwrap(), "ACCEPTED");

    let (pr_c, pr_b) = call_ffi(OP_PRUNE_HISTORY, &[]);
    assert_eq!(pr_c, 0);
    assert_eq!(u32::from_le_bytes(pr_b.try_into().unwrap()), 1);
}
