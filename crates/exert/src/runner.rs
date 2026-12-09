use crate::model::{GuardId, Machine, StateId};
use crate::types::ExertErr;
pub use crate::types::{
    Facts, ReloadOutcome, RunStatus, SingleFact, StepInput, StepOutcome, StepRequest, StepTrace,
};
use crate::validate::Validator;
use alloc::vec;
use alloc::vec::Vec;

#[derive(Debug, Clone)]
pub struct RunnerState {
    current: Option<StateId>,
    visits: Vec<u16>,
    total_steps: u32,
    max_total_steps: u32,
    trace: Vec<StepTrace>,
}

impl RunnerState {
    pub fn start<A>(machine: &Machine<A>, max_total_steps: u32) -> (Self, StepRequest<'_>) {
        let runner = Self {
            current: Some(machine.start),
            visits: vec![0_u16; machine.states.len()],
            total_steps: 0,
            max_total_steps,
            trace: Vec::new(),
        };
        let req = runner.request_for(machine, machine.start);
        (runner, req)
    }

    pub fn current(&self) -> Option<StateId> {
        self.current
    }
    pub fn total_steps(&self) -> u32 {
        self.total_steps
    }
    pub fn trace(&self) -> &[StepTrace] {
        &self.trace
    }

    pub fn current_request<'a, A>(&self, machine: &'a Machine<A>) -> Option<StepRequest<'a>> {
        self.current.map(|id| self.request_for(machine, id))
    }

    pub fn visits_of(&self, id: StateId) -> u16 {
        self.visits.get(id.0 as usize).copied().unwrap_or(0)
    }

    fn request_for<'a, A>(&self, machine: &'a Machine<A>, id: StateId) -> StepRequest<'a> {
        let s = machine.state(id);
        StepRequest {
            state: id,
            state_name: &s.name,
            action: s.action.as_deref(),
            read_only: s.read_only,
            attempt: self.visits[id.0 as usize].saturating_add(1),
        }
    }

    pub fn rebind<A>(&mut self, old: &Machine<A>, new: &Machine<A>) -> ReloadOutcome {
        let mut new_visits = vec![0_u16; new.states.len()];
        for (old_idx, &count) in self.visits.iter().enumerate() {
            if count > 0
                && let Some(old_state) = old.states.get(old_idx)
                && let Some(new_id) = new.id_of(&old_state.name)
            {
                new_visits[new_id.0 as usize] = count;
            }
        }
        self.visits = new_visits;

        let Some(old_curr) = self.current else {
            return ReloadOutcome::Migrated {
                rev: new.rev,
                current: None,
            };
        };
        let curr_name = &old.state(old_curr).name;
        if let Some(new_curr) = new.id_of(curr_name) {
            self.current = Some(new_curr);
            ReloadOutcome::Migrated {
                rev: new.rev,
                current: Some(new_curr),
            }
        } else {
            self.current = None;
            ReloadOutcome::CurrentStateRemoved {
                rev: new.rev,
                removed_name: curr_name.clone(),
            }
        }
    }

    pub fn advance<'a, A, U: ?Sized, F: Facts<U> + ?Sized, R, V: Validator<A, U, R>>(
        &mut self,
        machine: &'a Machine<A>,
        mux: &V,
        input: StepInput<'_, F>,
    ) -> RunStatus<'a, R> {
        let Some(curr) = self.current else {
            return RunStatus::Rejected {
                state: machine.start,
                guard: None,
                err: ExertErr {
                    code: 409,
                    err: "E_FSA_HALTED",
                    resp: None,
                },
            };
        };
        let s = machine.state(curr);
        let attempt = {
            let v = &mut self.visits[curr.0 as usize];
            *v = v.saturating_add(1);
            *v
        };
        self.total_steps = self.total_steps.saturating_add(1);
        let step_no = self.total_steps;

        if s.read_only && input.mutated {
            let next = s.transitions.on_fail;
            self.trace.push(StepTrace {
                step_no,
                state: curr,
                attempt,
                outcome: StepOutcome::ReadOnlyViolation,
                next,
            });
            return self.transition_or(
                machine,
                next,
                curr,
                attempt,
                RunStatus::Rejected {
                    state: curr,
                    guard: None,
                    err: ExertErr {
                        code: 12,
                        err: "E_READ_ONLY_MUTATION",
                        resp: None,
                    },
                },
            );
        }

        let mut last_resp = None;
        for &gid in machine.state_guards(curr) {
            let guard = machine.book.get(gid);
            let res = match input.facts.get(&guard.name) {
                Some(arg) => mux.validate(&guard.op, &guard.args, arg),
                None => Err(ExertErr {
                    code: 13,
                    err: "E_FACT_MISSING",
                    resp: None,
                }),
            };
            match res {
                Ok(r) => last_resp = Some(r),
                Err(err) => return self.on_guard_err(machine, curr, gid, err),
            }
        }

        let next = s.transitions.on_pass;
        self.trace.push(StepTrace {
            step_no,
            state: curr,
            attempt,
            outcome: StepOutcome::Passed,
            next,
        });
        self.transition_or(
            machine,
            next,
            curr,
            attempt,
            RunStatus::Accepted { last_resp },
        )
    }

    fn on_guard_err<'a, A, R>(
        &mut self,
        machine: &'a Machine<A>,
        curr: StateId,
        gid: GuardId,
        err: ExertErr<R>,
    ) -> RunStatus<'a, R> {
        let attempt = self.visits[curr.0 as usize];
        let step_no = self.total_steps;
        let s = machine.state(curr);
        if let Some(loop_to) = s.transitions.on_loop {
            if attempt < s.max_loops {
                self.trace.push(StepTrace {
                    step_no,
                    state: curr,
                    attempt,
                    outcome: StepOutcome::Looped { failed_guard: gid },
                    next: Some(loop_to),
                });
                return self.transition_or(
                    machine,
                    Some(loop_to),
                    curr,
                    attempt,
                    RunStatus::Exhausted {
                        state: curr,
                        attempts: attempt,
                    },
                );
            }
            let next = s.transitions.on_exhausted;
            self.trace.push(StepTrace {
                step_no,
                state: curr,
                attempt,
                outcome: StepOutcome::Exhausted {
                    failed_guard: Some(gid),
                },
                next,
            });
            return self.transition_or(
                machine,
                next,
                curr,
                attempt,
                RunStatus::Exhausted {
                    state: curr,
                    attempts: attempt,
                },
            );
        }
        let next = s.transitions.on_fail;
        self.trace.push(StepTrace {
            step_no,
            state: curr,
            attempt,
            outcome: StepOutcome::Failed {
                failed_guard: gid,
                code: err.code,
                err: err.err,
            },
            next,
        });
        self.transition_or(
            machine,
            next,
            curr,
            attempt,
            RunStatus::Rejected {
                state: curr,
                guard: Some(gid),
                err,
            },
        )
    }

    fn transition_or<'a, A, R>(
        &mut self,
        machine: &'a Machine<A>,
        next: Option<StateId>,
        curr: StateId,
        attempt: u16,
        terminal: RunStatus<'a, R>,
    ) -> RunStatus<'a, R> {
        let Some(target) = next else {
            self.current = None;
            return terminal;
        };
        if self.total_steps >= self.max_total_steps {
            self.current = None;
            return RunStatus::Exhausted {
                state: curr,
                attempts: attempt,
            };
        }
        self.current = Some(target);
        RunStatus::Continue(self.request_for(machine, target))
    }
}
