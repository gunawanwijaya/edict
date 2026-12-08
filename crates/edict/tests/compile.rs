use edict::csv::{CsvArg, parse_csv, parse_rows_csv};
use edict::{
    CompileErr, EdictResult, HARD_MAX_LOOPS, HotEngine, MemStore, ReloadOutcome, StepInput,
    Trigger, Validator, validate,
};

struct Mux;
impl Validator<CsvArg, str, String> for Mux {
    fn validate(&self, op: &str, a: &CsvArg, u: &str) -> EdictResult<String> {
        validate(op, a, u)
    }
}

#[test]
fn requires_dag_flattens_topologically_and_detects_cycles() {
    let raw = "\
kind,id,on,op,args,edges
G,top,1,within,10..20,requires:mid
G,mid,1,not.equal,15,requires:base|requires:off_g
G,base,1,within,0..100,
G,off_g,0,equal,999,
";
    let book = parse_csv(raw.as_bytes()).unwrap().compile_book().unwrap();
    assert!(book.check(&Mux, "top", "12").is_ok());
    assert_eq!(
        book.check(&Mux, "top", "15").unwrap_err().err,
        "E_NOT_EQUAL"
    );

    let cyc = "kind,id,op,args,edges\nG,a,equal,1,requires:b\nG,b,equal,1,requires:a\n";
    assert_eq!(
        parse_csv(cyc.as_bytes())
            .unwrap()
            .compile_book()
            .unwrap_err(),
        CompileErr::RequiresCycle {
            guard: String::from("a")
        }
    );

    let miss = "kind,id,op,args,edges\nG,a,equal,1,requires:ghost\n";
    assert_eq!(
        parse_csv(miss.as_bytes())
            .unwrap()
            .compile_book()
            .unwrap_err(),
        CompileErr::UnknownGuard {
            from: String::from("a"),
            guard: String::from("ghost"),
        }
    );
}

#[test]
fn compile_handles_disabled_bypass_and_structural_errors() {
    assert_eq!(
        MemStore::<CsvArg>::new().compile(10, 1).unwrap_err(),
        CompileErr::NoStart
    );

    let unavail = "kind,id,on,op\nS,s1,0,act\n";
    assert_eq!(
        parse_csv(unavail.as_bytes())
            .unwrap()
            .compile(10, 1)
            .unwrap_err(),
        CompileErr::StartUnavailable(String::from("s1"))
    );

    let cyc = "kind,id,on,op,edges,meta\nS,a,0,,on_pass:b,start=1\nS,b,0,,on_pass:a,\nS,c,1,,,\n";
    assert_eq!(
        parse_csv(cyc.as_bytes())
            .unwrap()
            .compile(10, 1)
            .unwrap_err(),
        CompileErr::DisabledCycle {
            state: String::from("a")
        }
    );

    let dup = "kind,id,op,edges\nS,a,,on_pass:a|on_pass:a\n";
    assert_eq!(
        parse_csv(dup.as_bytes())
            .unwrap()
            .compile(10, 1)
            .unwrap_err(),
        CompileErr::DuplicateTransition {
            state: String::from("a"),
            trigger: Trigger::OnPass,
        }
    );

    let cap = "kind,id,op,meta\nS,a,,max_loops=50\n";
    assert_eq!(
        parse_csv(cap.as_bytes())
            .unwrap()
            .compile(10, 1)
            .unwrap_err(),
        CompileErr::LoopCapExceeded {
            state: String::from("a"),
            max_loops: 50,
            hard_cap: 10,
        }
    );

    let bad_tgt = "kind,id,op,edges\nS,a,,on_fail:ghost\n";
    assert_eq!(
        parse_csv(bad_tgt.as_bytes())
            .unwrap()
            .compile(10, 1)
            .unwrap_err(),
        CompileErr::UndeclaredTarget {
            from: String::from("a"),
            trigger: Trigger::OnFail,
            target: String::from("ghost"),
        }
    );
}

#[test]
fn hot_engine_amend_rebind_and_deterministic_peek() {
    let base = "\
kind,id,on,op,args,edges,meta
G,g1,1,within,10..20,,
S,s1,1,act.one,g1,on_pass:s2,start=1
S,s2,1,act.two,g1,on_pass:s3,
S,s3,1,act.three,,,
";
    let store = parse_csv(base.as_bytes()).unwrap();
    let mut eng = HotEngine::new(store, HARD_MAX_LOOPS).unwrap();
    assert_eq!(eng.rev(), 1);
    assert!(eng.runner().is_none());

    let req = eng.start_run(32);
    assert_eq!(req.state_name, "s1");

    // Peek disabling s2 without mutating live engine
    let overlay =
        parse_rows_csv(b"kind,id,on,op,args,edges\nS,s2,0,act.two,g1,on_pass:s3\n").unwrap();
    let facts: &[(&str, &str)] = &[("g1", "15")];
    let rep = eng
        .peek(
            overlay.clone(),
            &Mux,
            Some(StepInput {
                facts,
                mutated: false,
            }),
        )
        .unwrap();
    assert_eq!(rep.rev, 2);
    assert_eq!(rep.active_states, 2);
    assert_eq!(rep.dry_run_next.as_deref(), Some("s3"));
    assert_eq!(eng.rev(), 1);

    // Commit amendment and prune snapshot
    let outcome = eng.amend_batch(overlay).unwrap();
    assert!(matches!(
        outcome,
        Some(ReloadOutcome::Migrated { rev: 2, .. })
    ));
    assert_eq!(eng.prune_history(), 1);
}
