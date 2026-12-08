# Examples

Runnable reference scripts demonstrating how `edict` and `edict-mcp` govern real repositories.

## `examples/quality/check.sh`

The workspace's own self-dogfooding quality gate, invoked by `make quality`.

### What It Checks

| Target | Engine & Canon | Checks Performed |
| :--- | :--- | :--- |
| `edict` | `edict .edict.csv` | Max LOC per file (`<= 300`, warn `> 250`), `unsafe` file count, `cargo fmt`, `cargo clippy -D warnings`, `#![no_std]` build, `wasm32` build, `cargo llvm-cov` line coverage |
| `edict-mcp` | `edict-mcp .edict.jsonl --ci` | Max bytes per file (`<= 20480`, warn `> 15360`), `cargo fmt` + Biome UI check, `cargo clippy -D warnings`, `cargo llvm-cov` line coverage, plus all active regex laws, directory `bytes` ratchets, and read-only shell gates |

### Running

```sh
# Run both crates
sh examples/quality/check.sh

# Run a single crate
sh examples/quality/check.sh edict
sh examples/quality/check.sh edict-mcp
```

### Environment Overrides

* `EDICT_BIN` — path/command for the `edict` binary (default: `cargo run -q -p edict --`)
* `MCP_BIN` — path/command for the `edict-mcp` binary (default: `cargo run -q -p edict-mcp --`)
* `BIOME_BIN` — path to the Biome binary (default: `.cache/bin/biome`)
