// crates/edict/src/traits.rs
use alloc::string::String;
use alloc::vec::Vec;
use crate::types::{Law, WireReply};

pub trait ByteParser<A> {
    type Error;
    fn parse_bytes(&self, raw: &[u8]) -> Result<Vec<Law<A>>, Self::Error>;
}

pub trait Store<A> {
    type Error;
    fn load(&self) -> Result<Vec<Law<A>>, Self::Error>;
}

#[cfg(feature = "async")]
pub trait AsyncStore<A> {
    type Error;
    fn load(&self) -> impl core::future::Future<Output = Result<Vec<Law<A>>, Self::Error>> + Send;
}

pub trait Protocol<U, R> {
    type Error;
    fn decode_req(&self, raw: &[u8]) -> Result<Vec<(String, U)>, Self::Error>;
    fn encode_rep(&self, replies: &[WireReply<R>]) -> Result<Vec<u8>, Self::Error>;
}
