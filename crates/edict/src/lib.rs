#![cfg_attr(not(feature = "std"), no_std)]
#![cfg_attr(not(feature = "wasm-abi"), forbid(unsafe_code))]
#![cfg_attr(feature = "wasm-abi", deny(unsafe_code))]

extern crate alloc;

pub const WASM_ABI_VERSION: u32 = 1;

pub mod compile;
pub mod engine;
pub mod model;
pub mod runner;
pub mod store;
pub mod types;
pub mod validate;
pub mod vec;

#[cfg(feature = "csv")]
pub mod csv;
#[cfg(feature = "csv")]
mod csv_raw;

#[cfg(all(feature = "std", feature = "wasm-abi"))]
#[allow(unsafe_code)]
#[path = "unsafe/abi.rs"]
pub mod abi;

#[cfg(all(feature = "std", feature = "csv", feature = "wasm-abi"))]
#[allow(unsafe_code)]
#[path = "unsafe/ffi.rs"]
pub mod ffi;

pub use compile::{CompileErr, HotEngine, PeekReport};
pub use model::{
    DEFAULT_MAX_LOOPS, DEFAULT_MAX_TOTAL_STEPS, Guard, GuardId, HARD_MAX_LOOPS, LawBook, Machine,
    State, StateId, Transitions, Trigger,
};
pub use runner::{
    Facts, ReloadOutcome, RunStatus, RunnerState, SingleFact, StepInput, StepOutcome, StepRequest,
    StepTrace,
};
pub use store::{Edge, GraphStore, MemStore, NodeKind, NodeRow, StoreErr};
pub use types::{EdictErr, EdictResult, WireReply};
pub use validate::{BareOps, Validator, op_equal, op_within, validate};
pub use vec::{IntVec, dot_int, format_int_vec, parse_int_vec, rank_vecs};
