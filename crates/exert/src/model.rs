use crate::compile::CompileErr;
use crate::types::{ExertErr, ExertResult};
use crate::validate::Validator;
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;
use core::ops::Range;

pub const DEFAULT_MAX_LOOPS: u16 = 10;
pub const HARD_MAX_LOOPS: u16 = 100;
pub const DEFAULT_MAX_TOTAL_STEPS: u32 = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct StateId(pub u16);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GuardId(pub u16);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Trigger {
    OnPass,
    OnFail,
    OnLoop,
    OnExhausted,
}

impl Trigger {
    pub const ALL: [Self; 4] = [Self::OnPass, Self::OnFail, Self::OnLoop, Self::OnExhausted];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::OnPass => "on_pass",
            Self::OnFail => "on_fail",
            Self::OnLoop => "on_loop",
            Self::OnExhausted => "on_exhausted",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "on_pass" => Some(Self::OnPass),
            "on_fail" => Some(Self::OnFail),
            "on_loop" => Some(Self::OnLoop),
            "on_exhausted" => Some(Self::OnExhausted),
            _ => None,
        }
    }
}

/// Compiled transition slots for one state (8 bytes, `Copy`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Transitions {
    pub on_pass: Option<StateId>,
    pub on_fail: Option<StateId>,
    pub on_loop: Option<StateId>,
    pub on_exhausted: Option<StateId>,
}

/// Compiled guard entry stored in `LawBook`, including flattened topological `requires` deps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Guard<A> {
    pub id: GuardId,
    pub name: String,
    pub op: String,
    pub args: A,
    pub deps: Range<usize>,
}

/// Stateless, dense-indexed guard catalog with pre-resolved `requires` chains.
#[derive(Debug, Clone)]
pub struct LawBook<A> {
    pub(crate) guards: Vec<Guard<A>>,
    pub(crate) by_name: BTreeMap<String, GuardId>,
    pub(crate) dep_pool: Vec<GuardId>,
}

impl<A> Default for LawBook<A> {
    fn default() -> Self {
        Self {
            guards: Vec::new(),
            by_name: BTreeMap::new(),
            dep_pool: Vec::new(),
        }
    }
}

impl<A> LawBook<A> {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.guards.len()
    }

    pub fn is_empty(&self) -> bool {
        self.guards.is_empty()
    }

    pub fn get(&self, id: GuardId) -> &Guard<A> {
        &self.guards[id.0 as usize]
    }

    pub fn id_of(&self, name: &str) -> Option<GuardId> {
        self.by_name.get(name).copied()
    }

    pub fn deps_of(&self, id: GuardId) -> &[GuardId] {
        let range = self.get(id).deps.clone();
        &self.dep_pool[range]
    }

    pub fn insert(
        &mut self,
        name: impl Into<String>,
        op: impl Into<String>,
        args: A,
    ) -> Result<GuardId, CompileErr> {
        let name = name.into();
        let op = op.into();
        if let Some(&id) = self.by_name.get(&name) {
            let slot = &mut self.guards[id.0 as usize];
            slot.op = op;
            slot.args = args;
            return Ok(id);
        }
        let Ok(raw_id) = u16::try_from(self.guards.len()) else {
            return Err(CompileErr::TooManyGuards);
        };
        let id = GuardId(raw_id);
        self.by_name.insert(name.clone(), id);
        self.guards.push(Guard {
            id,
            name,
            op,
            args,
            deps: 0..0,
        });
        Ok(id)
    }

    pub fn check_id<U: ?Sized, R, V: Validator<A, U, R>>(
        &self,
        mux: &V,
        id: GuardId,
        user_arg: &U,
    ) -> ExertResult<R> {
        for &dep_id in self.deps_of(id) {
            let dg = self.get(dep_id);
            mux.validate(&dg.op, &dg.args, user_arg)?;
        }
        let g = self.get(id);
        mux.validate(&g.op, &g.args, user_arg)
    }

    pub fn check<U: ?Sized, R, V: Validator<A, U, R>>(
        &self,
        mux: &V,
        name: &str,
        user_arg: &U,
    ) -> ExertResult<R> {
        let Some(id) = self.id_of(name) else {
            return Err(ExertErr {
                code: 404,
                err: "E_LAW_NOT_FOUND",
                resp: None,
            });
        };
        self.check_id(mux, id, user_arg)
    }
}

/// Compiled immutable state node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct State {
    pub id: StateId,
    pub name: String,
    pub action: Option<String>,
    pub read_only: bool,
    pub max_loops: u16,
    pub guards: Range<usize>,
    pub transitions: Transitions,
}

/// Immutable compiled automaton with dense `u16` tables.
#[derive(Debug, Clone)]
pub struct Machine<A> {
    pub rev: u64,
    pub start: StateId,
    pub(crate) states: Vec<State>,
    pub(crate) by_name: BTreeMap<String, StateId>,
    pub(crate) guard_pool: Vec<GuardId>,
    pub book: LawBook<A>,
}

impl<A> Machine<A> {
    pub fn states(&self) -> &[State] {
        &self.states
    }

    pub fn state(&self, id: StateId) -> &State {
        &self.states[id.0 as usize]
    }

    pub fn id_of(&self, name: &str) -> Option<StateId> {
        self.by_name.get(name).copied()
    }

    pub fn state_guards(&self, id: StateId) -> &[GuardId] {
        let range = self.state(id).guards.clone();
        &self.guard_pool[range]
    }
}
