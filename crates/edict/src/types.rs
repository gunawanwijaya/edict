use crate::vec::IntVec;
use alloc::string::String;
use alloc::vec::Vec;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Law<A, X = ()> {
    pub id: String,
    pub on: u8,
    pub op: String,
    pub args: A,
    pub ext: X,
}

impl<A> Law<A, ()> {
    pub fn bare(id: impl Into<String>, on: u8, op: impl Into<String>, args: A) -> Self {
        Self {
            id: id.into(),
            on,
            op: op.into(),
            args,
            ext: (),
        }
    }
}

impl<A, X> Law<A, X> {
    pub fn with_ext(id: impl Into<String>, on: u8, op: impl Into<String>, args: A, ext: X) -> Self {
        Self {
            id: id.into(),
            on,
            op: op.into(),
            args,
            ext,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edge {
    pub rel: String,
    pub target: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NodeExt<M = ()> {
    pub edges: Vec<Edge>,
    pub vec: IntVec,
    pub meta: M,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EdictErr<R = ()> {
    pub code: i32,
    pub err: &'static str,
    pub resp: Option<R>,
}

pub type EdictResult<R> = Result<R, EdictErr<R>>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WireReply<R>(pub i32, pub Option<&'static str>, pub Option<R>);

impl<R> From<EdictResult<R>> for WireReply<R> {
    fn from(res: EdictResult<R>) -> Self {
        match res {
            Ok(r) => Self(0, None, Some(r)),
            Err(e) => Self(e.code, Some(e.err), e.resp),
        }
    }
}
