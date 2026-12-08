use crate::compile::CompileErr;
use crate::model::Machine;
use crate::runner::{Facts, ReloadOutcome, RunStatus, RunnerState, StepInput, StepRequest};
use crate::store::{MemStore, NodeRow};
use crate::types::EdictErr;
use crate::validate::Validator;
use alloc::string::String;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeekReport<R> {
    pub rev: u64,
    pub active_guards: usize,
    pub active_states: usize,
    pub start_state: Option<String>,
    pub rebind: Option<ReloadOutcome>,
    pub dry_run_next: Option<String>,
    pub dry_run_accepted: bool,
    pub dry_run_err: Option<EdictErr<R>>,
}

#[derive(Debug, Clone)]
pub struct HotEngine<A> {
    store: MemStore<A>,
    compiled: Machine<A>,
    hard_cap: u16,
    runner: Option<RunnerState>,
}

impl<A: Clone> HotEngine<A> {
    pub fn new(store: MemStore<A>, hard_cap: u16) -> Result<Self, CompileErr> {
        let compiled = store.compile(hard_cap, 1)?;
        Ok(Self {
            store,
            compiled,
            hard_cap,
            runner: None,
        })
    }

    pub fn rev(&self) -> u64 {
        self.compiled.rev
    }
    pub fn store(&self) -> &MemStore<A> {
        &self.store
    }
    pub fn machine(&self) -> &Machine<A> {
        &self.compiled
    }
    pub fn runner(&self) -> Option<&RunnerState> {
        self.runner.as_ref()
    }

    pub fn start_run(&mut self, max_total_steps: u32) -> StepRequest<'_> {
        let (runner, _) = RunnerState::start(&self.compiled, max_total_steps);
        self.runner = Some(runner);
        self.runner
            .as_ref()
            .expect("set")
            .current_request(&self.compiled)
            .expect("started")
    }

    pub fn advance<U: ?Sized, F: Facts<U> + ?Sized, R, V: Validator<A, U, R>>(
        &mut self,
        mux: &V,
        input: StepInput<'_, F>,
    ) -> RunStatus<'_, R> {
        let Some(runner) = self.runner.as_mut() else {
            return RunStatus::Rejected {
                state: self.compiled.start,
                guard: None,
                err: EdictErr {
                    code: 409,
                    err: "E_FSA_NOT_STARTED",
                    resp: None,
                },
            };
        };
        runner.advance(&self.compiled, mux, input)
    }

    pub fn amend_batch(
        &mut self,
        rows: impl IntoIterator<Item = NodeRow<A>>,
    ) -> Result<Option<ReloadOutcome>, CompileErr> {
        let next_rev = self.compiled.rev.saturating_add(1);
        let mut candidate = self.store.clone();
        candidate.amend_batch(rows)?;
        let next_compiled = candidate.compile(self.hard_cap, next_rev)?;
        let old = core::mem::replace(&mut self.compiled, next_compiled);
        self.store = candidate;
        Ok(self.runner.as_mut().map(|r| r.rebind(&old, &self.compiled)))
    }

    pub fn prune_history(&mut self) -> usize {
        self.store.prune_history()
    }

    /// Deterministic non-mutating simulator for UI staging impact prediction.
    pub fn peek<U: ?Sized, F: Facts<U> + ?Sized, R, V: Validator<A, U, R>>(
        &self,
        overlay: impl IntoIterator<Item = NodeRow<A>>,
        mux: &V,
        dry_input: Option<StepInput<'_, F>>,
    ) -> Result<PeekReport<R>, CompileErr> {
        let next_rev = self.compiled.rev.saturating_add(1);
        let mut cand = self.store.clone();
        cand.amend_batch(overlay)?;
        let mach = cand.compile(self.hard_cap, next_rev)?;
        let mut sim_runner = self.runner.clone();
        let rebind = sim_runner.as_mut().map(|r| r.rebind(&self.compiled, &mach));
        let (mut dry_next, mut dry_acc, mut dry_err) = (None, false, None);
        if let Some(inp) = dry_input {
            let mut r = sim_runner.unwrap_or_else(|| RunnerState::start(&mach, 256).0);
            match r.advance(&mach, mux, inp) {
                RunStatus::Continue(req) => dry_next = Some(String::from(req.state_name)),
                RunStatus::Accepted { .. } => dry_acc = true,
                RunStatus::Rejected { err, .. } => dry_err = Some(err),
                RunStatus::Exhausted { .. } => {
                    dry_err = Some(EdictErr {
                        code: 429,
                        err: "E_EXHAUSTED",
                        resp: None,
                    });
                }
            }
        }
        Ok(PeekReport {
            rev: next_rev,
            active_guards: mach.book.len(),
            active_states: mach.states().len(),
            start_state: Some(mach.state(mach.start).name.clone()),
            rebind,
            dry_run_next: dry_next,
            dry_run_accepted: dry_acc,
            dry_run_err: dry_err,
        })
    }
}
