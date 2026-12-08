#![cfg_attr(not(feature = "std"), no_std)]
#![cfg_attr(not(feature = "wasm-abi"), forbid(unsafe_code))]
#![cfg_attr(feature = "wasm-abi", deny(unsafe_code))]

extern crate alloc;

pub const WASM_ABI_VERSION: u32 = 2;

pub mod book;
pub mod graph;
pub mod traits;
pub mod types;
pub mod validate;
pub mod vec;

#[cfg(feature = "csv")]
pub mod csv;

#[cfg(feature = "wasm-abi")]
#[allow(unsafe_code)]
#[path = "unsafe/abi.rs"]
pub mod abi;

#[cfg(feature = "ffi")]
#[allow(unsafe_code)]
#[path = "unsafe/ffi.rs"]
pub mod ffi;

pub use book::{DEFAULT_MAX_LAWS, LawBook};
pub use graph::{EdgeFilter, HasGraphVec};
pub use traits::{ByteParser, Protocol, QueryStore, Store};
pub use types::{Edge, EdictErr, EdictResult, Law, NodeExt, WireReply};
pub use validate::{BareOps, Validator, op_equal, op_within, validate};
pub use vec::{IntVec, dot_int, parse_int_vec};
