use core::ptr::{self, NonNull};
use std::panic::{AssertUnwindSafe, catch_unwind};

pub const OP_ABI_VERSION: u32 = 0;
pub const OP_AMEND: u32 = 1;
pub const OP_CHECK_BATCH: u32 = 2;
pub const OP_CLEAR: u32 = 3;
pub const OP_WALK_CHECK: u32 = 4;
pub const OP_TOP_K: u32 = 5;
pub const OP_EXPORT_CSV: u32 = 6;
pub const OP_PRUNE_HISTORY: u32 = 7;
pub const OP_FSA_START: u32 = 8;
pub const OP_FSA_STEP: u32 = 9;
pub const OP_PEEK: u32 = 10;
pub const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;

#[inline]
pub fn alloc_raw(len: usize) -> *mut u8 {
    if len == 0 || len > MAX_FRAME_BYTES {
        return NonNull::<u8>::dangling().as_ptr();
    }
    let boxed: Box<[u8]> = vec![0_u8; len].into_boxed_slice();
    Box::into_raw(boxed) as *mut u8
}

/// # Safety
/// `ptr` must have been allocated by `alloc_raw(len)` or `into_raw_buf` with exact `len`.
#[inline]
pub unsafe fn dealloc_raw(ptr: *mut u8, len: usize) {
    if len > 0 && len <= MAX_FRAME_BYTES && !ptr.is_null() {
        unsafe {
            drop(Box::from_raw(ptr::slice_from_raw_parts_mut(ptr, len)));
        }
    }
}

pub fn into_raw_buf(bytes: Vec<u8>) -> (*mut u8, usize) {
    if bytes.is_empty() {
        return (ptr::null_mut(), 0);
    }
    let boxed: Box<[u8]> = bytes.into_boxed_slice();
    let len = boxed.len();
    (Box::into_raw(boxed) as *mut u8, len)
}

fn eval_op<F>(op: u32, input: &[u8], dispatch: F) -> Vec<u8>
where
    F: FnOnce(u32, &[u8]) -> Vec<u8>,
{
    catch_unwind(AssertUnwindSafe(|| match op {
        OP_ABI_VERSION => {
            let mut b = Vec::with_capacity(8);
            b.extend_from_slice(&0_i32.to_le_bytes());
            b.extend_from_slice(&crate::WASM_ABI_VERSION.to_le_bytes());
            b
        }
        _ => dispatch(op, input),
    }))
    .unwrap_or_else(|_| (-500_i32).to_le_bytes().to_vec())
}

#[cfg(target_pointer_width = "32")]
pub fn pack_output(bytes: Vec<u8>) -> u64 {
    let (ptr, len) = into_raw_buf(bytes);
    ((ptr as usize as u64) << 32) | (len as u64)
}

/// # Safety
/// `ptr..ptr + len` must be readable linear memory (`wasm32` packed `(ptr << 32) | len` ABI).
#[cfg(target_pointer_width = "32")]
pub unsafe fn call_raw<F>(op: u32, ptr: *const u8, len: usize, dispatch: F) -> u64
where
    F: FnOnce(u32, &[u8]) -> Vec<u8>,
{
    if len > MAX_FRAME_BYTES {
        return pack_output((-413_i32).to_le_bytes().to_vec());
    }
    let input = if len == 0 || ptr.is_null() {
        &[]
    } else {
        unsafe { core::slice::from_raw_parts(ptr, len) }
    };
    pack_output(eval_op(op, input, dispatch))
}

/// # Safety
/// `ptr..ptr + len` must be readable and `out_len` must be a valid writable `*mut usize` (64-bit native FFI).
#[cfg(target_pointer_width = "64")]
pub unsafe fn call_buf_raw<F>(
    op: u32,
    ptr: *const u8,
    len: usize,
    out_len: *mut usize,
    dispatch: F,
) -> *mut u8
where
    F: FnOnce(u32, &[u8]) -> Vec<u8>,
{
    let out = if len > MAX_FRAME_BYTES {
        (-413_i32).to_le_bytes().to_vec()
    } else {
        let input = if len == 0 || ptr.is_null() {
            &[]
        } else {
            unsafe { core::slice::from_raw_parts(ptr, len) }
        };
        eval_op(op, input, dispatch)
    };
    let (out_ptr, out_sz) = into_raw_buf(out);
    if !out_len.is_null() {
        unsafe {
            *out_len = out_sz;
        }
    }
    out_ptr
}

pub type HostValidateFn =
    extern "C" fn(*const u8, usize, *const u8, usize, *const u8, usize) -> i32;

#[cfg(all(target_arch = "wasm32", feature = "wasm-host"))]
#[link(wasm_import_module = "exert")]
unsafe extern "C" {
    pub fn host_validate(
        op_p: *const u8,
        op_l: usize,
        arg_p: *const u8,
        arg_l: usize,
        usr_p: *const u8,
        usr_l: usize,
    ) -> i32;
}

pub fn pack_reply(code: i32, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + body.len());
    out.extend_from_slice(&code.to_le_bytes());
    out.extend_from_slice(body);
    out
}

#[macro_export]
macro_rules! export_wasm_abi {
    ($call_ident:ident, $dispatch_fn:path) => {
        #[unsafe(no_mangle)]
        pub extern "C" fn alloc(len: usize) -> *mut u8 {
            $crate::abi::alloc_raw(len)
        }

        /// # Safety
        /// `ptr` must have been allocated by `alloc` or `$call_ident` with exact byte length `len`.
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn dealloc(ptr: *mut u8, len: usize) {
            unsafe { $crate::abi::dealloc_raw(ptr, len) };
        }

        /// # Safety
        /// `ptr..ptr + len` must reference valid readable WASM linear memory for this call.
        #[cfg(target_pointer_width = "32")]
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn $call_ident(op: u32, ptr: *const u8, len: usize) -> u64 {
            unsafe { $crate::abi::call_raw(op, ptr, len, $dispatch_fn) }
        }

        /// # Safety
        /// `ptr..ptr + len` must be readable memory and `out_len` must be a valid writable pointer.
        #[cfg(target_pointer_width = "64")]
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn $call_ident(
            op: u32,
            ptr: *const u8,
            len: usize,
            out_len: *mut usize,
        ) -> *mut u8 {
            unsafe { $crate::abi::call_buf_raw(op, ptr, len, out_len, $dispatch_fn) }
        }
    };
}
