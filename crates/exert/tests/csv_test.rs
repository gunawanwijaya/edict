use exert::GraphStore;
use exert::csv::{CsvArg, format_csv, parse_csv, parse_fact_line, split_csv_row};
use exert::validate::BareOps;

#[test]
fn dynamic_header_parses_minimal_and_full_csv_with_roundtrip() {
    let minimal = b"\xEF\xBB\xBFid,on,op,args\n# comment\nloc.max,1,within,1..300\n";
    let store = parse_csv(minimal).unwrap();
    assert_eq!(store.len(), 1);
    assert_eq!(
        store.get_node("loc.max").unwrap().args,
        CsvArg::Bounds(1, 300)
    );

    let full = "\
kind,id,on,op,args,edges,meta,vec,ts,decision
G,words,1,within,100..200,requires:lang,,1:10|2:-5,1700,\"init, \"\"v1\"\"\"
G,lang,1,equal,id,,,,0,
S,draft,1,llm.write,words,on_pass:done|on_loop:draft|~on_fail:abort,max_loops=3;ro=0;start=1,,,gate
S,done,1,,,,,,0,
";
    let s2 = parse_csv(full.as_bytes()).unwrap();
    let dumped = format_csv(&s2);
    let s3 = parse_csv(dumped.as_bytes()).unwrap();
    assert_eq!(s2.nodes().len(), s3.nodes().len());
    assert_eq!(s3.get_node("words").unwrap().decision, "init, \"v1\"");
}

#[test]
fn csv_arg_bare_ops_and_fact_line_splitting() {
    let (k1, v1) = parse_fact_line("a, \"hello\" ").unwrap();
    assert_eq!((k1, v1.as_ref()), ("a", "hello"));
    let (k2, v2) = parse_fact_line("json, \"{\"\"ok\"\":true}\"").unwrap();
    assert_eq!((k2, v2.as_ref()), ("json", "{\"ok\":true}"));
    assert_eq!(parse_fact_line(" ,val"), None);

    assert_eq!(
        split_csv_row("a,\"b,c\",\"d\"\"e\"").unwrap(),
        vec!["a", "b,c", "d\"e"]
    );
    assert_eq!(split_csv_row("\"unclosed"), Err("E_CSV_UNCLOSED_QUOTE"));
    assert_eq!(split_csv_row("\"bad\"tail,x"), Err("E_CSV_QUOTE_SYNTAX"));

    let txt = CsvArg::Text(String::from("ok"));
    assert_eq!(txt.eq_check("ok"), Ok(true));
    assert_eq!(txt.within_check("1"), Err("E_WITHIN_NEEDS_BOUNDS"));

    let num = CsvArg::Int(42);
    assert_eq!(num.eq_check("42"), Ok(true));
    assert_eq!(num.eq_check("nan"), Err("E_INT_PARSE"));

    let bnd = CsvArg::Bounds(10, 20);
    assert_eq!(bnd.within_check("15"), Ok(true));
    assert_eq!(bnd.eq_check("15"), Err("E_EQ_ON_BOUNDS"));
}

#[test]
fn csv_error_paths_fail_closed_with_exact_codes() {
    let cases: &[(&[u8], &str)] = &[
        (&[0xFF], "E_CSV_UTF8"),
        (b"# only comment\n", "E_CSV_EMPTY"),
        (b"id,bogus\na,1\n", "E_CSV_UNKNOWN_COL"),
        (b"id,id,op\na,b,equal\n", "E_CSV_DUP_COL"),
        (b"id,args\na,1\n", "E_CSV_MISSING_REQUIRED_COL"),
        (b"id,op\na,equal,extra\n", "E_CSV_ARITY"),
        (b"kind,id,op\nX,a,equal\n", "E_CSV_KIND"),
        (b"id,op\n,equal\n", "E_CSV_ID"),
        (b"id,on,op\na,2,equal\n", "E_CSV_ON"),
        (b"id,op\na,\n", "E_CSV_OP"),
        (b"id,op,args\na,within,1..x\n", "E_CSV_BOUNDS"),
        (b"id,op,edges\na,equal,bad_edge\n", "E_CSV_EDGE"),
        (b"id,op,edges\na,equal,:empty\n", "E_CSV_EDGE"),
        (b"id,op,meta\na,equal,badmeta\n", "E_META_PAIR"),
        (b"id,op,meta\na,equal,loops=x\n", "E_META_LOOPS"),
        (b"id,op,meta\na,equal,ro=maybe\n", "E_META_RO"),
        (b"id,op,meta\na,equal,start=2\n", "E_META_START"),
        (b"id,op,meta\na,equal,unknown=1\n", "E_META_KEY"),
        (b"id,op,ts\na,equal,not_ts\n", "E_CSV_TS"),
    ];
    for (raw, expected) in cases {
        let err = parse_csv(raw).unwrap_err();
        assert_eq!(err.code, *expected, "case failed: {}", err);
    }
}
