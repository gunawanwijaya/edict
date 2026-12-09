# exert

Zero-dependency, deterministic rule engine, directed graph store, and integer sparse-vector index in Rust.

Designed for auditable, embeddable policy evaluation across native Rust, `#![no_std]` + `alloc`, `wasm32-unknown-unknown`, and C ABI hosts.

## Features

* **Zero runtime dependencies:** Pure Rust core with `unsafe` strictly quarantined to `src/unsafe/`.
* **Portable targets:** Builds for standard Rust, `#![no_std]` (`--no-default-features --features csv`), and `wasm32-unknown-unknown` (`--no-default-features --features wasm-host`).
* **Deterministic evaluation:** Compiles rules and `requires` DAGs into a flat `LawBook`, with cycle detection and bounded step execution.
* **Graph + Sparse Vector Store:** `MemStore` supports k-hop edge traversal (`walk_ids`) and deterministic integer sparse/dense vector ranking (`IntVec`, `top_k`).
* **Streaming CSV CLI:** Evaluates `rules.csv` against `facts.csv` or piped `stdin` and outputs `id,code,err,resp` per rule.

---

## Usage

### As a Library

```rust
use exert::{GraphStore, MemStore, NodeRow};

let mut store = MemStore::<(i64, i64)>::new();
store
    .amend_batch(vec![NodeRow::guard("cov.lines_bps".into(), "within", (7000, 10000))])
    .expect("amend");

let book = store.compile_book().expect("compile");
assert!(book.check(&exert::DefaultValidator, "cov.lines_bps", &8877).is_ok());
```

### As a CLI

```sh
# Read facts from stdin
printf 'loc.max,291\nfmt.exit,0\nclippy.exit,0\n' | exert .exert.csv

# Read facts from a file
exert .exert.csv facts.csv
```

Output format (one line per evaluated rule):

```text
loc.max,0,,291
fmt.exit,0,,0
clippy.exit,0,,0
```

---

## Cargo Features

| Feature | Description |
| :--- | :--- |
| `default` | Standard library (`std`) + CSV parser + CLI binary |
| `csv` | `#![no_std]` + `alloc` CSV rule/fact parser and formatter |
| `wasm-host` | `wasm32` / C ABI exports (`exert_call`) |

## Build & Test

```sh
cargo test -p exert --all-features
cargo clippy -p exert --all-targets --all-features -- -D warnings
cargo rustc -p exert --lib --no-default-features --features csv --crate-type rlib -- --emit=metadata
cargo rustc -p exert --lib --no-default-features --features wasm-host --target wasm32-unknown-unknown --crate-type cdylib -- --emit=metadata
```
