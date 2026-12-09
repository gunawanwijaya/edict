#![forbid(unsafe_code)]

use exert::{
    op_equal, op_within, validate, BareOps, Edge, ExertErr, ExertResult, GraphStore, HotEngine,
    MemStore, NodeKind, NodeRow, RunStatus, StepInput, Validator, HARD_MAX_LOOPS,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ScaledInt {
    amount: i64,
    scale: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum DomainRule {
    AmountRange { lo: i64, hi: i64, scale: u8 },
    RequiredScale(u8),
    RequiredMask(u32),
    ExactTag(&'static str),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum DomainFact {
    Unit(ScaledInt),
    Flags(u32),
    Tag(&'static str),
}

impl From<&DomainFact> for String {
    fn from(f: &DomainFact) -> Self {
        format!("{f:?}")
    }
}

impl BareOps<DomainFact> for DomainRule {
    fn eq_check(&self, user: &DomainFact) -> Result<bool, &'static str> {
        match (self, user) {
            (Self::ExactTag(exp), DomainFact::Tag(act)) => Ok(op_equal(exp, act)),
            _ => Err("E_TYPE_MISMATCH"),
        }
    }

    fn within_check(&self, user: &DomainFact) -> Result<bool, &'static str> {
        match (self, user) {
            (Self::AmountRange { lo, hi, scale }, DomainFact::Unit(u)) if *scale == u.scale => {
                op_within(lo, hi, &u.amount)
            }
            (Self::AmountRange { .. }, DomainFact::Unit(_)) => Err("E_SCALE_MISMATCH"),
            _ => Err("E_TYPE_MISMATCH"),
        }
    }
}

struct DomainMux;

impl Validator<DomainRule, DomainFact, String> for DomainMux {
    fn validate(&self, op: &str, rule: &DomainRule, fact: &DomainFact) -> ExertResult<String> {
        match validate(op, rule, fact) {
            Err(ExertErr { code: 404, .. }) => match (op, rule, fact) {
                ("unit.scale", DomainRule::RequiredScale(exp), DomainFact::Unit(u)) => {
                    if u.scale == *exp {
                        Ok(String::from(fact))
                    } else {
                        Err(ExertErr {
                            code: 21,
                            err: "E_BAD_SCALE",
                            resp: Some(String::from(fact)),
                        })
                    }
                }
                ("flags.all", DomainRule::RequiredMask(mask), DomainFact::Flags(bits)) => {
                    if bits & mask == *mask {
                        Ok(String::from(fact))
                    } else {
                        Err(ExertErr {
                            code: 22,
                            err: "E_MISSING_FLAGS",
                            resp: Some(String::from(fact)),
                        })
                    }
                }
                _ => Err(ExertErr {
                    code: 404,
                    err: "E_UNKNOWN_OP",
                    resp: None,
                }),
            },
            other => other,
        }
    }
}

fn state_row(
    id: &str,
    action: &str,
    guards: &[&str],
    edges: &[(&str, &str)],
    start: bool,
) -> NodeRow<DomainRule> {
    let mut row = NodeRow::guard(id, action, DomainRule::ExactTag(""));
    row.kind = NodeKind::State;
    row.guards = guards.iter().map(|s| (*s).to_owned()).collect();
    row.edges = edges
        .iter()
        .map(|(r, t)| Edge {
            rel: (*r).to_owned(),
            target: (*t).to_owned(),
            enabled: true,
        })
        .collect();
    row.is_start = start;
    row
}

fn main() {
    let mut store = MemStore::new();
    let g_scale = NodeRow::guard("tx.scale", "unit.scale", DomainRule::RequiredScale(2));
    let mut g_limit = NodeRow::guard(
        "tx.amount",
        "within",
        DomainRule::AmountRange {
            lo: 100,
            hi: 50_000,
            scale: 2,
        },
    );
    g_limit.edges.push(Edge {
        rel: String::from("requires"),
        target: String::from("tx.scale"),
        enabled: true,
    });
    let g_flags = NodeRow::guard("tx.auth", "flags.all", DomainRule::RequiredMask(0b0011));
    let g_mode = NodeRow::guard("tx.mode", "equal", DomainRule::ExactTag("live"));
    let s_verify = state_row(
        "verify",
        "ledger.verify",
        &["tx.amount", "tx.auth"],
        &[("on_pass", "commit"), ("on_loop", "verify")],
        true,
    );
    let s_commit = state_row("commit", "ledger.commit", &["tx.mode"], &[], false);
    store
        .amend_batch([g_scale, g_limit, g_flags, g_mode, s_verify, s_commit])
        .unwrap();

    let mut engine = HotEngine::new(store, HARD_MAX_LOOPS).unwrap();
    let req = engine.start_run(32);
    println!(
        "FSA start: state={} action={:?}",
        req.state_name, req.action
    );

    let unit = DomainFact::Unit(ScaledInt {
        amount: 75_000,
        scale: 2,
    });
    let flags = DomainFact::Flags(0b0011);
    let facts: &[(&str, &DomainFact)] = &[
        ("tx.scale", &unit),
        ("tx.amount", &unit),
        ("tx.auth", &flags),
    ];

    let mut raised = NodeRow::guard(
        "tx.amount",
        "within",
        DomainRule::AmountRange {
            lo: 100,
            hi: 100_000,
            scale: 2,
        },
    );
    raised.edges.push(Edge {
        rel: String::from("requires"),
        target: String::from("tx.scale"),
        enabled: true,
    });
    raised.decision = String::from("tier-2 limit");

    let peek = engine
        .peek(
            [raised.clone()],
            &DomainMux,
            Some(StepInput {
                facts,
                mutated: false,
            }),
        )
        .unwrap();
    println!(
        "peek: rev={} dry_run_next={:?} (live rev={})",
        peek.rev,
        peek.dry_run_next,
        engine.rev()
    );

    engine.amend_batch([raised]).unwrap();
    assert!(engine.store().get_node("tx.amount@1").is_some());

    let step1 = engine.advance(
        &DomainMux,
        StepInput {
            facts,
            mutated: false,
        },
    );
    println!("step 1: {step1:?}");
    assert!(matches!(step1, RunStatus::Continue(r) if r.state_name == "commit"));

    let mode = DomainFact::Tag("live");
    let commit_facts: &[(&str, &DomainFact)] = &[("tx.mode", &mode)];
    let step2 = format!(
        "{:?}",
        engine.advance(
            &DomainMux,
            StepInput {
                facts: commit_facts,
                mutated: false
            }
        )
    );
    println!(
        "step 2: {step2} | pruned={} snapshots",
        engine.prune_history()
    );
}
