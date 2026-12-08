#![forbid(unsafe_code)]

use edict::{
    BareOps, ByteParser, Edge, EdgeFilter, EdictErr, EdictResult, IntVec, Law, LawBook, NodeExt,
    Protocol, QueryStore, Store, Validator, WireReply, dot_int, op_equal, op_within, parse_int_vec,
    validate,
};

#[derive(Debug, Clone, PartialEq, Eq)]
enum Rule {
    Exact(i64),
    Range(i64, i64),
    Mod(i64),
}

impl BareOps<i64> for Rule {
    fn eq_check(&self, user: &i64) -> Result<bool, &'static str> {
        match self {
            Self::Exact(n) => Ok(op_equal(n, user)),
            _ => Err("E_NEED_EXACT"),
        }
    }

    fn within_check(&self, user: &i64) -> Result<bool, &'static str> {
        match self {
            Self::Range(lo, hi) => op_within(lo, hi, user),
            _ => Err("E_NEED_RANGE"),
        }
    }
}

struct Reply(i64);

impl From<&i64> for Reply {
    fn from(v: &i64) -> Self {
        Self(*v)
    }
}

struct CustomMux;

impl Validator<Rule, i64, i64> for CustomMux {
    fn validate(&self, op: &str, store_args: &Rule, user_arg: &i64) -> EdictResult<i64> {
        match (op, store_args) {
            ("divisible.by", Rule::Mod(d)) if *d != 0 => {
                if user_arg % d == 0 {
                    Ok(*user_arg)
                } else {
                    Err(EdictErr {
                        code: 25,
                        err: "E_NOT_DIVISIBLE",
                        resp: Some(*user_arg),
                    })
                }
            }
            _ => match validate::<Rule, i64, Reply>(op, store_args, user_arg) {
                Ok(Reply(v)) => Ok(v),
                Err(e) => Err(EdictErr {
                    code: e.code,
                    err: e.err,
                    resp: e.resp.map(|r| r.0),
                }),
            },
        }
    }
}

#[test]
fn bare_ops_book_capacity_and_tombstones() {
    let mut book = LawBook::<Rule>::with_limit(2);
    assert!(book.is_empty());

    assert_eq!(
        book.amend([
            Law::bare("a", 1, "equal", Rule::Exact(42)),
            Law::bare("b", 1, "within", Rule::Range(10, 20)),
        ])
        .expect("amend 2"),
        2
    );
    assert_eq!(book.len(), 2);

    // Overwriting an existing key at capacity succeeds; inserting a 3rd distinct key returns 507.
    assert_eq!(
        book.amend([Law::bare("a", 1, "not.equal", Rule::Exact(99))])
            .expect("overwrite"),
        2
    );
    assert_eq!(
        book.amend([Law::bare("c", 1, "equal", Rule::Exact(1))])
            .expect_err("full")
            .code,
        507
    );

    let mux = CustomMux;
    let res = book.check_batch(&mux, &[("a", &42), ("b", &15), ("b", &99), ("missing", &1)]);
    assert_eq!(
        WireReply::from(res[0].clone()),
        WireReply(0, None, Some(42))
    );
    assert_eq!(
        WireReply::from(res[1].clone()),
        WireReply(0, None, Some(15))
    );
    assert_eq!(
        WireReply::from(res[2].clone()),
        WireReply(3, Some("E_WITHIN"), Some(99))
    );
    assert_eq!(
        WireReply::from(res[3].clone()),
        WireReply(404, Some("E_LAW_NOT_FOUND"), None)
    );

    // Tombstone (on = 0) deletes active law and frees capacity.
    assert_eq!(
        book.amend([
            Law::bare("a", 0, "equal", Rule::Exact(0)),
            Law::bare("c", 1, "divisible.by", Rule::Mod(5)),
        ])
        .expect("tombstone + insert"),
        2
    );
    assert!(book.get_node("a").is_none());
    assert_eq!(book.check(&mux, "c", &25), Ok(25));
    assert_eq!(book.check(&mux, "c", &26).expect_err("mod").code, 25);

    // Inverted bounds & unknown op fail closed.
    let _ = book.amend([
        Law::bare("b", 1, "not.within", Rule::Range(50, 10)),
        Law::bare("c", 1, "bogus.op", Rule::Exact(1)),
    ]);
    assert_eq!(book.check(&mux, "b", &15).expect_err("bad bounds").code, 11);
    assert_eq!(book.check(&mux, "c", &1).expect_err("unknown op").code, 404);

    book.clear();
    assert!(book.is_empty());
}

#[test]
fn int_vec_dot_product_cycle_safe_graph_and_top_k() {
    let s1 = parse_int_vec("10:5|2:20|10:15|7:0").expect("sparse 1");
    let s2 = parse_int_vec("2:3|10:-2|99:100").expect("sparse 2");
    assert_eq!(s1, IntVec::SparseI16(vec![(2, 20), (10, 20)]));
    assert_eq!(dot_int(&s1, &s2), Ok(20 * 3 + 20 * (-2)));

    let d1 = parse_int_vec("4,-3,10").expect("dense 1");
    let d2 = parse_int_vec("2|5|-1").expect("dense 2");
    assert_eq!(dot_int(&d1, &d2), Ok(8 - 15 - 10));
    assert_eq!(dot_int(&d1, &s1), Err("E_VEC_MISMATCH"));
    assert_eq!(parse_int_vec(""), Ok(IntVec::Empty));

    // Cyclic policy graph: root -> mid -> leaf -> root (cycle!)
    let mut book = LawBook::<Rule, NodeExt<&'static str>>::new();
    book.amend([
        Law::with_ext(
            "root",
            1,
            "within",
            Rule::Range(0, 100),
            NodeExt {
                edges: vec![
                    Edge {
                        rel: "requires".into(),
                        target: "mid".into(),
                    },
                    Edge {
                        rel: "cat".into(),
                        target: "fmcg".into(),
                    },
                ],
                vec: parse_int_vec("1:10|2:30").expect("v"),
                meta: "t1",
            },
        ),
        Law::with_ext(
            "mid",
            1,
            "divisible.by",
            Rule::Mod(10),
            NodeExt {
                edges: vec![Edge {
                    rel: "requires".into(),
                    target: "leaf".into(),
                }],
                vec: parse_int_vec("1:50|2:10").expect("v"),
                meta: "t1",
            },
        ),
        Law::with_ext(
            "leaf",
            1,
            "not.equal",
            Rule::Exact(0),
            NodeExt {
                edges: vec![
                    Edge {
                        rel: "requires".into(),
                        target: "root".into(),
                    },
                    Edge {
                        rel: "cat".into(),
                        target: "fmcg".into(),
                    },
                ],
                vec: parse_int_vec("1:25|2:25").expect("v"),
                meta: "t2",
            },
        ),
    ])
    .expect("amend graph");

    let mux = CustomMux;
    assert_eq!(
        book.walk_ids("root", Some("requires"), 5),
        vec!["root", "mid", "leaf"]
    );
    let checks = book.walk_check(&mux, "root", Some("requires"), 5, &50);
    assert_eq!(checks.len(), 3);
    assert!(checks.iter().all(|(_, r)| r.is_ok()));

    let q = parse_int_vec("1:2|2:2").expect("q");
    assert_eq!(
        book.top_k(&q, None, 2).expect("top_k all"),
        vec![("mid".into(), 120), ("leaf".into(), 100)]
    );
    assert_eq!(
        book.top_k(
            &q,
            Some(EdgeFilter {
                rel: "cat",
                target: Some("fmcg"),
            }),
            5
        )
        .expect("top_k filtered"),
        vec![("leaf".into(), 100), ("root".into(), 80)]
    );

    // Tombstoning `mid` (on = 0) atomically severs `root -> mid -> leaf` and removes `mid` from top_k.
    book.amend([Law::with_ext(
        "mid",
        0,
        "equal",
        Rule::Exact(0),
        NodeExt::default(),
    )])
    .expect("tombstone mid");
    assert_eq!(book.walk_ids("root", Some("requires"), 5), vec!["root"]);
    assert_eq!(
        book.top_k(&q, None, 5).expect("top_k after tombstone"),
        vec![("leaf".into(), 100), ("root".into(), 80)]
    );
}

struct MockSqlStore(Vec<Law<Rule, NodeExt<u32>>>);

impl Store<Rule, NodeExt<u32>> for MockSqlStore {
    type Error = &'static str;
    fn load(&self) -> Result<Vec<Law<Rule, NodeExt<u32>>>, Self::Error> {
        Ok(self.0.clone())
    }
}

impl QueryStore<Rule, NodeExt<u32>> for MockSqlStore {
    fn load_ids(&self, ids: &[&str]) -> Result<Vec<Law<Rule, NodeExt<u32>>>, Self::Error> {
        Ok(self
            .0
            .iter()
            .filter(|l| l.on != 0 && ids.contains(&l.id.as_str()))
            .cloned()
            .collect())
    }

    fn load_subgraph(
        &self,
        root_id: &str,
        rel: Option<&str>,
        max_depth: u8,
    ) -> Result<Vec<Law<Rule, NodeExt<u32>>>, Self::Error> {
        let mut b = LawBook::new();
        let _ = b.amend(self.0.clone());
        let keep = b.walk_ids(root_id, rel, max_depth);
        Ok(self
            .0
            .iter()
            .filter(|l| keep.contains(&l.id))
            .cloned()
            .collect())
    }
}

struct PipeProto;

impl Protocol<i64, i64> for PipeProto {
    type Error = &'static str;

    fn decode_req(&self, raw: &[u8]) -> Result<Vec<(String, i64)>, Self::Error> {
        let s = core::str::from_utf8(raw).map_err(|_| "E_UTF8")?;
        s.lines()
            .filter(|l| !l.is_empty())
            .map(|l| {
                let (k, v) = l.split_once('|').ok_or("E_PIPE")?;
                Ok((k.to_owned(), v.parse::<i64>().map_err(|_| "E_INT")?))
            })
            .collect()
    }

    fn encode_rep(&self, replies: &[WireReply<i64>]) -> Result<Vec<u8>, Self::Error> {
        let out: String = replies
            .iter()
            .map(|w| format!("{}|{}\n", w.0, w.2.unwrap_or(-1)))
            .collect();
        Ok(out.into_bytes())
    }
}

#[test]
fn query_store_and_custom_protocol_traits() {
    let store = MockSqlStore(vec![
        Law::with_ext(
            "order",
            1,
            "within",
            Rule::Range(100, 500),
            NodeExt {
                edges: vec![Edge {
                    rel: "requires".into(),
                    target: "tax".into(),
                }],
                vec: IntVec::Empty,
                meta: 2026,
            },
        ),
        Law::with_ext("tax", 1, "not.equal", Rule::Exact(0), NodeExt::default()),
        Law::with_ext("unused", 1, "equal", Rule::Exact(1), NodeExt::default()),
    ]);

    assert_eq!(store.load_ids(&["tax"]).expect("ids").len(), 1);
    let sub = store
        .load_subgraph("order", Some("requires"), 2)
        .expect("sub");
    assert_eq!(sub.len(), 2);
    assert_eq!(sub[0].ext.meta, 2026);

    let mut book = LawBook::new();
    book.amend(sub).expect("amend");
    let reqs = PipeProto
        .decode_req(b"order|250\ntax|0\n")
        .expect("decode_req");
    let borrowed: Vec<(&str, &i64)> = reqs.iter().map(|(k, v)| (k.as_str(), v)).collect();
    let reps: Vec<WireReply<i64>> = book
        .check_batch(&CustomMux, &borrowed)
        .into_iter()
        .map(WireReply::from)
        .collect();
    assert_eq!(
        PipeProto.encode_rep(&reps).expect("encode_rep"),
        b"0|250\n2|0\n"
    );
}

#[cfg(feature = "csv")]
#[test]
fn csv_4col_and_6col_parsers() {
    use edict::csv::{CsvArg, CsvGraphParser, CsvParser, parse_fact_line};

    let raw = b"\xEF\xBB\xBFid,on,op,args,edges,vec\r\n\
        # comment\r\n\
        pos.cur,1,equal,\"IDR\",requires:pos.cap|cat:pos,2:10|8:25\r\n\
        pos.cap,1,within,0..500000,,\r\n\
        pos.pin,1,equal,1234,,\r\n";

    let bare = CsvParser.parse_bytes(raw).expect("4-col compat");
    assert_eq!(bare.len(), 3);
    assert_eq!(bare[0].args, CsvArg::Text("IDR".into()));
    assert_eq!(bare[1].args, CsvArg::Bounds(0, 500_000));
    assert_eq!(bare[2].args, CsvArg::Int(1234));

    let graph_laws = CsvGraphParser.parse_bytes(raw).expect("6-col graph");
    assert_eq!(graph_laws[0].ext.edges.len(), 2);
    assert_eq!(
        parse_fact_line("pos.cur, \"IDR\""),
        Some(("pos.cur", "IDR"))
    );
    assert_eq!(parse_fact_line(",bad"), None);
}

#[cfg(feature = "ffi")]
#[test]
fn ffi_dispatch_and_host_validator_callback() {
    use edict::abi::{OP_AMEND, OP_CHECK_BATCH, OP_CLEAR, OP_TOP_K, OP_WALK_CHECK};
    use edict::ffi::{edict_set_validator, ffi_dispatch};

    extern "C" fn same_len_op(
        _op_p: *const u8,
        op_l: usize,
        _arg_p: *const u8,
        arg_l: usize,
        _usr_p: *const u8,
        usr_l: usize,
    ) -> i32 {
        // Custom op "len.eq" (6 bytes): passes when user value byte length matches store arg byte length.
        if op_l == 6 {
            if arg_l == usr_l { 0 } else { 33 }
        } else {
            404
        }
    }

    let _ = ffi_dispatch(OP_CLEAR, b"");
    edict_set_validator(Some(same_len_op));

    let csv = b"id,on,op,args,edges,vec\n\
                sku.code,1,len.eq,ABCD,requires:sku.live|cat:fmcg,4:20|9:10\n\
                sku.live,1,not.equal,VOID,,\n";
    let am = ffi_dispatch(OP_AMEND, csv);
    assert_eq!(i32::from_le_bytes(am[..4].try_into().expect("code")), 0);
    assert_eq!(u32::from_le_bytes(am[4..8].try_into().expect("cnt")), 2);

    let cb = ffi_dispatch(OP_CHECK_BATCH, b"sku.code,WXYZ\nsku.code,TOO_LONG\n");
    assert_eq!(i32::from_le_bytes(cb[..4].try_into().expect("failed")), 1);
    let cb_txt = core::str::from_utf8(&cb[4..]).expect("utf8");
    assert!(cb_txt.contains("0,,WXYZ") && cb_txt.contains("33,E_HOST_RULE,TOO_LONG"));

    let wk = ffi_dispatch(OP_WALK_CHECK, b"sku.code,requires,2,WXYZ");
    assert_eq!(i32::from_le_bytes(wk[..4].try_into().expect("walk ok")), 0);

    let tk = ffi_dispatch(OP_TOP_K, b"3,cat,fmcg,4:5|9:2");
    assert_eq!(i32::from_le_bytes(tk[..4].try_into().expect("topk ok")), 0);
    assert_eq!(&tk[4..], b"sku.code,120\n");

    edict_set_validator(None);
    let _ = ffi_dispatch(OP_CLEAR, b"");
}
