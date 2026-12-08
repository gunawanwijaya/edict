use edict::csv::CsvArg;
use edict::{EdictResult, LawBook, Trigger, Validator, validate};

struct Mux;
impl Validator<CsvArg, str, String> for Mux {
    fn validate(&self, op: &str, a: &CsvArg, u: &str) -> EdictResult<String> {
        validate(op, a, u)
    }
}

#[test]
fn trigger_roundtrip_and_law_book_operations() {
    for tr in Trigger::ALL {
        assert_eq!(Trigger::parse(tr.as_str()), Some(tr));
    }
    assert_eq!(Trigger::parse("unknown"), None);

    let mut book = LawBook::new();
    assert!(book.is_empty());
    let id = book.insert("g1", "equal", CsvArg::Int(7)).unwrap();
    assert_eq!(book.len(), 1);
    assert_eq!(book.get(id).name, "g1");

    // Overwrite existing guard keeps same GuardId
    let id2 = book.insert("g1", "within", CsvArg::Bounds(1, 10)).unwrap();
    assert_eq!(id, id2);
    assert!(book.check(&Mux, "g1", "5").is_ok());
    assert_eq!(book.check(&Mux, "missing", "5").unwrap_err().code, 404);
}
