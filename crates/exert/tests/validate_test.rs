use exert::csv::CsvArg;
use exert::{WireReply, op_within, validate};

#[test]
fn operators_and_wire_reply_behave_deterministically() {
    assert_eq!(op_within(&10, &5, &7), Err("E_BAD_BOUNDS"));

    let eq_arg = CsvArg::Int(10);
    let ok: Result<String, _> = validate("equal", &eq_arg, "10");
    assert_eq!(
        WireReply::from(ok),
        WireReply(0, None, Some(String::from("10")))
    );

    let ne_fail: Result<String, _> = validate("not.equal", &eq_arg, "10");
    assert_eq!(WireReply::from(ne_fail).0, 2);

    let bnd = CsvArg::Bounds(1, 5);
    let w_ok: Result<String, _> = validate("within", &bnd, "3");
    assert!(w_ok.is_ok());
    let nw_ok: Result<String, _> = validate("not.within", &bnd, "9");
    assert!(nw_ok.is_ok());
    let nw_fail: Result<String, _> = validate("not.within", &bnd, "3");
    assert_eq!(nw_fail.unwrap_err().code, 4);

    let unk: Result<String, _> = validate("bogus", &eq_arg, "10");
    assert_eq!(unk.unwrap_err().code, 404);
}
