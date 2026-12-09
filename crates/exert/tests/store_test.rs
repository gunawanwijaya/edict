use exert::vec::parse_int_vec;
use exert::{Edge, GraphStore, MemStore, NodeKind, NodeRow, StoreErr};

#[test]
fn amend_creates_history_snapshots_and_prunes_cleanly() {
    let mut store = MemStore::new();
    assert!(store.is_empty());

    let r1 = NodeRow::guard("pos.cap", "within", "1..100");
    assert_eq!(store.amend(r1).unwrap(), None);
    assert_eq!(store.len(), 1);

    let mut r2 = NodeRow::guard("pos.cap", "within", "1..200");
    r2.decision = String::from("holiday promo");
    let snap_id = store.amend(r2).unwrap().expect("snapshot created");
    assert_eq!(snap_id, "pos.cap@1");
    assert_eq!(store.len(), 2);

    let snap = store.get_node("pos.cap@1").unwrap();
    assert_eq!(snap.kind, NodeKind::History);
    assert!(!snap.enabled);
    assert_eq!(snap.args, "1..100");
    assert_eq!(snap.edges[0].rel, "amended_by");
    assert_eq!(snap.edges[0].target, "pos.cap");

    assert_eq!(store.prune_history(), 1);
    assert_eq!(store.len(), 1);
    assert!(store.get_node("pos.cap@1").is_none());
}

#[test]
fn store_rejects_invalid_amends_and_supports_toggle_remove_clear() {
    let mut store = MemStore::new();
    assert_eq!(
        store.amend(NodeRow::guard(" ", "equal", "1")),
        Err(StoreErr::EmptyId)
    );
    assert_eq!(
        store.amend(NodeRow::guard("g1", "", "1")),
        Err(StoreErr::EmptyGuardOp(String::from("g1")))
    );

    store.amend(NodeRow::guard("g1", "equal", "1")).unwrap();
    assert_eq!(
        store.amend(NodeRow::guard("g1", "within", "1..5")),
        Err(StoreErr::AmendOpMismatch {
            id: String::from("g1"),
            expected: String::from("equal"),
            got: String::from("within"),
        })
    );

    let mut st = NodeRow::guard("g1", "act", "1");
    st.kind = NodeKind::State;
    assert_eq!(
        store.amend(st),
        Err(StoreErr::KindMismatch {
            id: String::from("g1"),
            expected: NodeKind::Guard,
            got: NodeKind::State,
        })
    );

    store.set_enabled("g1", false).unwrap();
    assert!(!store.get_node("g1").unwrap().enabled);
    assert_eq!(
        store.set_enabled("missing", true),
        Err(StoreErr::NodeNotFound(String::from("missing")))
    );

    store.remove("g1").unwrap();
    assert_eq!(
        store.remove("g1"),
        Err(StoreErr::NodeNotFound(String::from("g1")))
    );
    store.clear();
    assert!(store.is_empty());
}

#[test]
fn walk_ids_and_top_k_respect_enabled_flags_and_edge_filters() {
    let mut store = MemStore::new();
    let mut a = NodeRow::guard("a", "equal", "1");
    a.vec = parse_int_vec("10|0").unwrap();
    a.edges.push(Edge {
        rel: String::from("requires"),
        target: String::from("b"),
        enabled: true,
    });
    let mut b = NodeRow::guard("b", "equal", "1");
    b.vec = parse_int_vec("5|5").unwrap();
    b.edges.push(Edge {
        rel: String::from("cites"),
        target: String::from("c"),
        enabled: true,
    });
    let mut c = NodeRow::guard("c", "equal", "1");
    c.vec = parse_int_vec("0|10").unwrap();

    store.amend_batch([a, b, c]).unwrap();
    assert_eq!(store.walk_ids("a", Some("requires"), 3), vec!["a", "b"]);
    assert_eq!(store.walk_ids("a", None, 2), vec!["a", "b", "c"]);
    assert!(store.walk_ids("missing", None, 2).is_empty());

    let q = parse_int_vec("10|2").unwrap();
    let hits = store.top_k(&q, None, 2).unwrap();
    assert_eq!(hits[0], (String::from("a"), 100));
    assert_eq!(hits[1], (String::from("b"), 60));

    let filtered = store.top_k(&q, Some(("requires", Some("b"))), 5).unwrap();
    assert_eq!(filtered, vec![(String::from("a"), 100)]);
}
