use crate::types::{Law, WireReply};
use alloc::string::String;
use alloc::vec::Vec;

pub trait ByteParser<A, X = ()> {
    type Error;
    fn parse_bytes(&self, raw: &[u8]) -> Result<Vec<Law<A, X>>, Self::Error>;
}

pub trait Store<A, X = ()> {
    type Error;
    fn load(&self) -> Result<Vec<Law<A, X>>, Self::Error>;
}

pub trait QueryStore<A, X = ()>: Store<A, X> {
    fn load_ids(&self, ids: &[&str]) -> Result<Vec<Law<A, X>>, Self::Error>;
    fn load_subgraph(
        &self,
        root_id: &str,
        rel: Option<&str>,
        max_depth: u8,
    ) -> Result<Vec<Law<A, X>>, Self::Error>;
}

#[cfg(feature = "async")]
pub trait AsyncStore<A, X = ()> {
    type Error;
    fn load(
        &self,
    ) -> impl core::future::Future<Output = Result<Vec<Law<A, X>>, Self::Error>> + Send;
}

pub trait Protocol<U, R> {
    type Error;
    fn decode_req(&self, raw: &[u8]) -> Result<Vec<(String, U)>, Self::Error>;
    fn encode_rep(&self, replies: &[WireReply<R>]) -> Result<Vec<u8>, Self::Error>;
}
