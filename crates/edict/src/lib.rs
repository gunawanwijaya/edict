#![cfg_attr(not(feature = "std"), no_std)]
#![cfg_attr(not(feature = "wasm-abi"), forbid(unsafe_code))]
#![cfg_attr(feature = "wasm-abi", deny(unsafe_code))]

extern crate alloc;

pub const WASM_ABI_VERSION: u32 = 1;

pub mod book;
pub mod traits;
pub mod types;
pub mod validate;

#[cfg(feature = "csv")]
pub mod csv;

#[cfg(feature = "wasm-abi")]
#[allow(unsafe_code)]
pub mod abi;

pub use book::{DEFAULT_MAX_LAWS, LawBook};
pub use traits::{ByteParser, Protocol, Store};
pub use types::{EdictErr, EdictResult, Law, WireReply};
pub use validate::{BareOps, Validator, op_equal, op_within, validate};
