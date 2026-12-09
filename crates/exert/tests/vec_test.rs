use exert::vec::{IntVec, dot_int, format_int_vec, parse_int_vec, rank_vecs};

#[test]
fn sparse_and_dense_vectors_parse_format_and_rank_deterministically() {
    assert_eq!(parse_int_vec("  ").unwrap(), IntVec::Empty);
    assert_eq!(format_int_vec(&IntVec::Empty), "");

    let sp = parse_int_vec("9:5|2:10|2:-3|4:0").unwrap();
    assert_eq!(format_int_vec(&sp), "2:7|9:5");
    let sp2 = parse_int_vec("2:3|9:-2").unwrap();
    assert_eq!(dot_int(&sp, &sp2), Ok(11));

    let canceled = parse_int_vec("1:5|1:-5").unwrap();
    assert!(canceled.is_empty());

    let d1 = parse_int_vec("2,-3,4").unwrap();
    let d2 = parse_int_vec("1|2|3").unwrap();
    assert_eq!(format_int_vec(&d1), "2|-3|4");
    assert_eq!(dot_int(&d1, &d2), Ok(8));
    assert_eq!(dot_int(&d1, &sp), Err("E_VEC_MISMATCH"));

    let hits = rank_vecs(&d2, [("x", &d1), ("y", &d2)], 1).unwrap();
    assert_eq!(hits, vec![(String::from("y"), 14)]);
    assert!(rank_vecs(&d2, [("x", &d1)], 0).unwrap().is_empty());
}
