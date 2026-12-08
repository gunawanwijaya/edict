use edict::csv::{CsvArg, parse_csv, parse_rows_csv};
use edict::{
    EdictResult, HARD_MAX_LOOPS, HotEngine, ReloadOutcome, RunStatus, RunnerState, SingleFact,
    StepInput, StepOutcome, Validator, validate,
};

struct Mux;
impl Validator<CsvArg, str, String> for Mux {
    fn validate(&self, op: &str, a: &CsvArg, u: &str) -> EdictResult<String> {
        validate(op, a, u)
    }
}

#[test]
fn loop_exhaustion_and_read_only_violation_routing() {
    let csv = "\
kind,id,on,op,args,edges,meta
G,g1,1,equal,ok,,
S,s1,1,run,g1,on_loop:s1|on_exhausted:esc|on_fail:err,max_loops=2;ro=1;start=1
S,esc,1,escalate,,,
S,err,1,handle_err,,,
";
    let mach = parse_csv(csv.as_bytes())
        .unwrap()
        .compile(HARD_MAX_LOOPS, 1)
        .unwrap();
    let (mut r, req) = RunnerState::start(&mach, 10);
    assert_eq!(req.state_name, "s1");

    // 1st fail -> loops
    let st1 = r.advance(
        &mach,
        &Mux,
        StepInput {
            facts: &SingleFact("bad"),
            mutated: false,
        },
    );
    assert!(matches!(st1, RunStatus::Continue(n) if n.state_name == "s1" && n.attempt == 2));

    // 2nd fail -> exhausted -> routes to esc
    let st2 = r.advance(
        &mach,
        &Mux,
        StepInput {
            facts: &SingleFact("bad"),
            mutated: false,
        },
    );
    assert!(matches!(st2, RunStatus::Continue(n) if n.state_name == "esc"));
    assert_eq!(r.visits_of(mach.id_of("s1").unwrap()), 2);

    // Read-only mutation routes to on_fail
    let (mut r2, _) = RunnerState::start(&mach, 10);
    let st_ro = r2.advance(
        &mach,
        &Mux,
        StepInput {
            facts: &SingleFact("ok"),
            mutated: true,
        },
    );
    assert!(matches!(st_ro, RunStatus::Continue(n) if n.state_name == "err"));
    assert_eq!(r2.trace()[0].outcome, StepOutcome::ReadOnlyViolation);
}

#[test]
fn composite_facts_missing_fact_step_cap_and_halted_errors() {
    let csv = "\
kind,id,on,op,args,edges,meta
G,g1,1,equal,a,,
G,g2,1,equal,b,,
S,s1,1,act,g1|g2,on_pass:s2,start=1
S,s2,1,done,,,
";
    let store = parse_csv(csv.as_bytes()).unwrap();
    let mut eng = HotEngine::new(store.clone(), HARD_MAX_LOOPS).unwrap();

    // Not started error
    let not_started = eng.advance(
        &Mux,
        StepInput {
            facts: &SingleFact("a"),
            mutated: false,
        },
    );
    assert!(
        matches!(not_started, RunStatus::Rejected { err, .. } if err.err == "E_FSA_NOT_STARTED")
    );

    eng.start_run(1); // cap at 1 step -> transition hits Exhausted
    let ok_facts: &[(&str, &str)] = &[("g1", "a"), ("g2", "b")];
    let capped = eng.advance(
        &Mux,
        StepInput {
            facts: ok_facts,
            mutated: false,
        },
    );
    assert!(matches!(capped, RunStatus::Exhausted { attempts: 1, .. }));

    // Advancing after halt returns E_FSA_HALTED
    let halted = eng.advance(
        &Mux,
        StepInput {
            facts: ok_facts,
            mutated: false,
        },
    );
    assert!(matches!(halted, RunStatus::Rejected { err, .. } if err.err == "E_FSA_HALTED"));

    // Missing fact rejects with E_FACT_MISSING
    let mach = store.compile(HARD_MAX_LOOPS, 1).unwrap();
    let (mut r, _) = RunnerState::start(&mach, 10);
    let partial: &[(&str, &str)] = &[("g1", "a")];
    let miss = r.advance(
        &mach,
        &Mux,
        StepInput {
            facts: partial,
            mutated: false,
        },
    );
    assert!(matches!(miss, RunStatus::Rejected { err, .. } if err.err == "E_FACT_MISSING"));
}

#[test]
fn rebind_handles_removed_current_state_and_halted_runner() {
    let csv = "\
kind,id,on,op,args,edges,meta
S,s1,1,a1,,on_pass:s2,start=1
S,s2,1,a2,,,
";
    let mut eng = HotEngine::new(parse_csv(csv.as_bytes()).unwrap(), HARD_MAX_LOOPS).unwrap();
    eng.start_run(10);
    let empty: &[(&str, &str)] = &[];
    let next = eng.advance(
        &Mux,
        StepInput {
            facts: empty,
            mutated: false,
        },
    );
    assert!(matches!(next, RunStatus::Continue(req) if req.state_name == "s2"));

    // Disable current state s2 during hot reload
    let patch = parse_rows_csv(b"kind,id,on,op\nS,s2,0,a2\n").unwrap();
    let out = eng.amend_batch(patch).unwrap();
    assert_eq!(
        out,
        Some(ReloadOutcome::CurrentStateRemoved {
            rev: 2,
            removed_name: String::from("s2"),
        })
    );
    assert_eq!(eng.runner().unwrap().total_steps(), 1);
    assert!(eng.runner().unwrap().current().is_none());

    // Rebinding an already-halted runner yields Migrated { current: None }
    let patch2 = parse_rows_csv(b"kind,id,on,op\nS,s2,1,a2\n").unwrap();
    let out2 = eng.amend_batch(patch2).unwrap();
    assert_eq!(
        out2,
        Some(ReloadOutcome::Migrated {
            rev: 3,
            current: None
        })
    );
}
