# Examples

Runnable reference scripts demonstrating how `exert` and `exert-mcp` govern real repositories.

## `examples/quality/check.sh`

The workspace's own self-dogfooding quality gate, invoked by `make quality`.

### What It Checks

| Target | Engine & Canon | Checks Performed |
| :--- | :--- | :--- |
| `exert` | `exert .exert.csv` | Max LOC per file (`<= 300`, warn `> 250`), `unsafe` file count, `cargo fmt`, `cargo clippy -D warnings`, `#![no_std]` build, `wasm32` build, `cargo llvm-cov` line coverage |
| `exert-mcp` | `exert-mcp .exert.jsonl --ci` | Max bytes per file (`<= 20480`, warn `> 15360`), `cargo fmt` + Biome UI check, `cargo clippy -D warnings`, `cargo llvm-cov` line coverage, plus all active regex laws, directory `bytes` ratchets, and read-only shell gates |

### Running

```sh
# Run both crates
sh examples/quality/check.sh

# Run a single crate
sh examples/quality/check.sh exert
sh examples/quality/check.sh exert-mcp
```

### Environment Overrides

* `EXERT_BIN` — path/command for the `exert` binary (default: `cargo run -q -p exert --`)
* `MCP_BIN` — path/command for the `exert-mcp` binary (default: `cargo run -q -p exert-mcp --`)
* `BIOME_BIN` — path to the Biome binary (default: `.cache/bin/biome`)
