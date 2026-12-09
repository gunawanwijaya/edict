#![forbid(unsafe_code)]

use exert_mcp::canon::{CanonLocation, ExertStore, ShardRef};
use exert_mcp::canon_save::{handle_save, stage_disabled_rows};
use exert_mcp::canon_view::{build_exert_payload, compute_fingerprint, detect_preset_seeds};
use exert_mcp::upstream::UpstreamPool;
use serde_json::json;
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

fn temp_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let id = std::process::id();
    let dir = std::env::temp_dir().join(format!("exert-canon-t-{tag}-{id}-{nanos}"));
    fs::create_dir_all(&dir).expect("mkdir");
    dir
}

#[test]
fn canon_locations_shards_and_row_validation() {
    let tmp = temp_dir("loc");
    let legacy_dir = tmp.join(".exert");
    fs::create_dir_all(&legacy_dir).expect("mkdir legacy");
    fs::write(legacy_dir.join("data.jsonl"), "[\"builtin:v0\"]\n").expect("legacy data");

    let loc_legacy = CanonLocation::resolve(&tmp, None);
    assert!(loc_legacy.exists && loc_legacy.root_file == "data.jsonl");
    assert!(loc_legacy.ui_root(&tmp).ends_with(".exert/mcp"));

    let loc_exp = CanonLocation::resolve(&tmp, Some("custom/rules.jsonl"));
    assert!(!loc_exp.exists && loc_exp.root_file == "rules.jsonl");
    assert_eq!(
        CanonLocation::from_path(&legacy_dir).root_file,
        "data.jsonl"
    );

    assert_eq!(ShardRef::One("a.jsonl".into()).files(), vec!["a.jsonl"]);
    assert_eq!(
        ShardRef::Many(vec!["b.jsonl".into(), "c.jsonl".into()]).files(),
        vec!["b.jsonl", "c.jsonl"]
    );

    let mut store = ExertStore::empty_builtin(".exert.jsonl");
    for row in [
        "not-json",
        "{}",
        "[1,\"law\"]",
        "[\"bad\", \"law\", \"id\"]",
        "[1,\"unknown\",\"x\"]",
        "[1,\"law\",\"id\",\"badmode\",\".*\",\"^$\",\"p\",\"t\",\"s\"]",
        "[1,\"law\",\"id\",\"gate\"]",
        "[1,\"gate\",\"id\",[\"echo\"],0]",
        "[1,\"gate\",\"id\",[],5]",
        "[1,\"tool\",\"n\",\"d\",\"not-map\",[\"echo\"]]",
        "[1,\"upstream\",\"u\",\"d\",[\"echo\"],[]]",
        "[1,\"ratchet\",\"lines\",\"f\",\"nan\"]",
        "[1,\"decision\",0,\"s\",\"r\",\"t\",\"ts\"]",
    ] {
        assert!(
            store.ingest_line("test.jsonl", 2, row).is_err(),
            "row={row}"
        );
    }
    assert!(ExertStore::validate_and_force_disabled_row("[]").is_err());
    assert!(ExertStore::validate_and_force_disabled_row("{}").is_err());

    let bad_meta = tmp.join("bad_meta.jsonl");
    for content in [
        "[]\n",
        "[\"./missing_schema.json\"]\n",
        "[\"builtin:v0\",{\"s\":\"../escape.jsonl\"}]\n",
    ] {
        fs::write(&bad_meta, content).expect("write bad meta");
        assert!(ExertStore::load_location(&CanonLocation::from_path(&bad_meta)).is_err());
    }

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn canon_save_lifecycle_and_preset_detection() {
    let tmp = temp_dir("save");
    fs::create_dir_all(tmp.join("src")).expect("mkdir src");
    for name in [
        "Cargo.toml",
        "package.json",
        "go.mod",
        "pyproject.toml",
        "Makefile",
    ] {
        fs::write(tmp.join(name), "# marker\n").expect("marker");
    }
    fs::write(tmp.join("src/lib.rs"), "pub fn f() {}\n").expect("rs");

    let (stacks, seeds) = detect_preset_seeds(&tmp);
    assert_eq!(stacks.len(), 5);
    assert!(!seeds.is_empty());

    let upstreams = UpstreamPool::default();
    let canon = tmp.join(".exert.jsonl");
    assert!(stage_disabled_rows(&canon, &[]).is_err());
    assert_eq!(stage_disabled_rows(&canon, &seeds[..2]).expect("stage"), 2);

    let fp = build_exert_payload(&tmp, &canon, &upstreams)["fingerprint"]
        .as_str()
        .expect("fp")
        .to_string();

    for bad_body in ["{bad", "{}", r#"{"fingerprint":"x","edits":[]}"#] {
        assert_eq!(handle_save(&tmp, &canon, bad_body, &upstreams).0, 400);
    }
    let stale = r#"{"fingerprint":"stale","edits":[{"op":"toggle","source":".exert.jsonl","line":2,"toggle":1}]}"#;
    assert_eq!(handle_save(&tmp, &canon, stale, &upstreams).0, 409);

    let toggle_ok = json!({
        "fingerprint": fp,
        "edits": [
            { "op": "toggle", "source": ".exert.jsonl", "line": 2, "toggle": 1 },
            { "op": "insert", "raw": "[1,\"ratchet\",\"lines\",\"src/lib.rs\",10]" }
        ]
    });
    let (code, saved) = handle_save(&tmp, &canon, &toggle_ok.to_string(), &upstreams);
    assert_eq!(code, 200);
    let fp2 = saved["fingerprint"].as_str().expect("fp2");

    for b in [
        json!({"fingerprint": fp2, "edits": [{"op":"unknown","source":".exert.jsonl","line":2}]}),
        json!({"fingerprint": fp2, "edits": [{"op":"toggle","source":".exert.jsonl","line":99,"toggle":1}]}),
        json!({"fingerprint": fp2, "edits": [{"op":"toggle","source":".exert.jsonl","line":1,"toggle":1}]}),
        json!({"fingerprint": fp2, "edits": [{"op":"delete","source":".exert.jsonl","line":1}]}),
        json!({"fingerprint": fp2, "edits": [{"op":"replace","source":".exert.jsonl","line":1,"raw":"[]"}]}),
    ] {
        assert_eq!(handle_save(&tmp, &canon, &b.to_string(), &upstreams).0, 400);
    }

    let bad_src =
        json!({"fingerprint": fp2, "edits": [{"op":"delete","source":"../evil.jsonl","line":2}]});
    assert_eq!(
        handle_save(&tmp, &canon, &bad_src.to_string(), &upstreams).0,
        403
    );

    let loc = CanonLocation::from_path(&canon);
    let loaded = ExertStore::load_location(&loc).expect("load");
    assert_eq!(compute_fingerprint(&loc, &loaded).expect("fp"), fp2);

    let _ = fs::remove_dir_all(&tmp);
}
