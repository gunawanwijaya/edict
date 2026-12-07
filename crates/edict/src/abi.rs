// crates/edict/src/abi.rs — Edition 2024 compliant (#[unsafe(no_mangle)] + inner unsafe blocks)
use core::ptr::NonNull;
use std::mem::ManuallyDrop;
use std::panic::{AssertUnwindSafe, catch_unwind};

pub const OP_ABI_VERSION: u32 = 0;
pub const OP_AMEND: u32 = 1;
pub const OP_CHECK_BATCH: u32 = 2;
pub const OP_CLEAR: u32 = 3;
pub const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;

#[inline]
pub fn alloc_raw(len: usize) -> *mut u8 {
    if len == 0 || len > MAX_FRAME_BYTES {
        return NonNull::<u8>::dangling().as_ptr();
    }
    ManuallyDrop::new(Vec::<u8>::with_capacity(len)).as_mut_ptr()
}

/// # Safety
/// `ptr` must have been allocated by `alloc_raw(len)` or `pack_output` with exact capacity `len`.
#[inline]
pub unsafe fn dealloc_raw(ptr: *mut u8, len: usize) {
    if len > 0 && len <= MAX_FRAME_BYTES && !ptr.is_null() {
        unsafe { drop(Vec::from_raw_parts(ptr, 0, len)) };
    }
}

pub fn pack_output(mut bytes: Vec<u8>) -> u64 {
    bytes.shrink_to_fit();
    let len = bytes.len() as u64;
    let ptr = if len == 0 {
        0
    } else {
        ManuallyDrop::new(bytes).as_mut_ptr() as usize as u64
    };
    (ptr << 32) | len
}

/// # Safety
/// Caller guarantees `ptr..ptr + len` is valid readable linear memory for this call.
pub unsafe fn call_raw<F>(op: u32, ptr: *const u8, len: usize, dispatch: F) -> u64
where
    F: FnOnce(u32, &[u8]) -> Vec<u8>,
{
    if len > MAX_FRAME_BYTES {
        return pack_output((-413_i32).to_le_bytes().to_vec());
    }
    let input: &[u8] = if len == 0 || ptr.is_null() {
        &[]
    } else {
        unsafe { core::slice::from_raw_parts(ptr, len) }
    };

    let out = catch_unwind(AssertUnwindSafe(|| match op {
        OP_ABI_VERSION => {
            let mut b = Vec::with_capacity(8);
            b.extend_from_slice(&0_i32.to_le_bytes());
            b.extend_from_slice(&crate::WASM_ABI_VERSION.to_le_bytes());
            b
        }
        _ => dispatch(op, input),
    }))
    .unwrap_or_else(|_| (-500_i32).to_le_bytes().to_vec());

    pack_output(out)
}

#[macro_export]
macro_rules! export_wasm_abi {
    ($call_ident:ident, $dispatch_fn:path) => {
        #[unsafe(no_mangle)]
        pub extern "C" fn alloc(len: usize) -> *mut u8 {
            $crate::abi::alloc_raw(len)
        }

        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn dealloc(ptr: *mut u8, len: usize) {
            unsafe { $crate::abi::dealloc_raw(ptr, len) };
        }

        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn $call_ident(op: u32, ptr: *const u8, len: usize) -> u64 {
            unsafe { $crate::abi::call_raw(op, ptr, len, $dispatch_fn) }
        }
    };
}
