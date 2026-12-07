// crates/edict/src/types.rs
use alloc::string::String;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Law<A> {
    pub id: String,
    pub on: u8,
    pub op: String,
    pub args: A,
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
