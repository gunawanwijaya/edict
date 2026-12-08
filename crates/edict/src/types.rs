use crate::model::{GuardId, StateId};
use alloc::borrow::Cow;
use alloc::string::String;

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

pub trait Facts<U: ?Sized> {
    fn get(&self, guard_name: &str) -> Option<&U>;
}

#[derive(Debug)]
pub struct SingleFact<'a, U: ?Sized>(pub &'a U);

impl<U: ?Sized> Clone for SingleFact<'_, U> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<U: ?Sized> Copy for SingleFact<'_, U> {}

impl<U: ?Sized> Facts<U> for SingleFact<'_, U> {
    fn get(&self, _guard_name: &str) -> Option<&U> {
        Some(self.0)
    }
}

impl<U: ?Sized> Facts<U> for [(&str, &U)] {
    fn get(&self, guard_name: &str) -> Option<&U> {
        self.iter().find(|(k, _)| *k == guard_name).map(|(_, v)| *v)
    }
}

impl Facts<str> for [(&str, Cow<'_, str>)] {
    fn get(&self, guard_name: &str) -> Option<&str> {
        self.iter()
            .find(|(k, _)| *k == guard_name)
            .map(|(_, v)| v.as_ref())
    }
}

#[derive(Debug)]
pub struct StepInput<'a, F: ?Sized> {
    pub facts: &'a F,
    pub mutated: bool,
}

impl<F: ?Sized> Clone for StepInput<'_, F> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<F: ?Sized> Copy for StepInput<'_, F> {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StepRequest<'a> {
    pub state: StateId,
    pub state_name: &'a str,
    pub action: Option<&'a str>,
    pub read_only: bool,
    pub attempt: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepOutcome {
    Passed,
    Looped {
        failed_guard: GuardId,
    },
    Exhausted {
        failed_guard: Option<GuardId>,
    },
    Failed {
        failed_guard: GuardId,
        code: i32,
        err: &'static str,
    },
    ReadOnlyViolation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StepTrace {
    pub step_no: u32,
    pub state: StateId,
    pub attempt: u16,
    pub outcome: StepOutcome,
    pub next: Option<StateId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunStatus<'a, R> {
    Continue(StepRequest<'a>),
    Accepted {
        last_resp: Option<R>,
    },
    Rejected {
        state: StateId,
        guard: Option<GuardId>,
        err: EdictErr<R>,
    },
    Exhausted {
        state: StateId,
        attempts: u16,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReloadOutcome {
    Migrated { rev: u64, current: Option<StateId> },
    CurrentStateRemoved { rev: u64, removed_name: String },
}
