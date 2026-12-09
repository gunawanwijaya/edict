# exert-mcp

Model Context Protocol (MCP) server, repository governance CLI, and classless web workbench powered by [`exert`](../exert/README.md).

`exert-mcp` turns a single `.exert.jsonl` file (with optional shards) into executable repository laws, byte/line ratchets, read-only CI gates, piped numeric fact checks, and an MCP tool/resource server for AI agents.

## Capabilities

* **32/32 MCP Conformance (`2024-11-05`..`2026-07-28`):** Full-duplex chunked SSE, `Last-Event-ID` reconnection, client sampling & elicitation, DNS-rebinding protection, and graceful `SIGTERM` drain.
* **Built-in Agent Tools:**
  * `exert_seed_guide` — inspects repository stack signals and proposes starter rows.
  * `exert_query` — hybrid sparse-vector recall and k-hop governance graph traversal.
  * `exert_dry_run` — evaluates candidate `.exert.jsonl` rows in memory without touching disk.
  * `exert_stage_rows` — validates and appends AI-proposed rows with `toggle=0` (disabled) for human review.
* **Upstream Daisy-Chaining:** Proxy and allowlist tools from child MCP servers declared as `upstream` rows.
* **Classless Web Workbench:** Embedded single-file UI (`ui.min.html`) with compile-time SHA-256 CSP, CSRF protection, and 4-op surgical `/api/save` (`toggle`, `replace`, `insert`, `delete`) guarded by optimistic FNV-1a fingerprinting.
* **Observability:** Optional OTLP HTTP traces/logs (`OTEL_EXPORTER_OTLP_ENDPOINT`) and Pyroscope folded profiles (`EXERT_PYROSCOPE_ENDPOINT`).

---

## `.exert.jsonl` Row Formats

Line 1 is the schema/shard header (e.g. `["builtin:v0"]` or `["./schemas/v0.json", {"sec": "shards/sec.jsonl"}]`). Every subsequent line starts with a `toggle` (`1` = active, `0` = disabled):

```jsonl
["builtin:v0"]
[1,"law","sec/no-eval","gate","\\.(m?js|ts)$","node_modules","\\beval\\s*\\(","No eval","Use static code paths"]
[1,"gate","cargo-test",["cargo","test","--quiet"],120]
[1,"ratchet","bytes","crates/exert-mcp/src",20480]
[1,"fact","cov.lines_bps",7000,10000]
[1,"tool","verify","Run governance gate",{},["exert-mcp","--ci"]]
[1,"upstream","docs","Docs MCP",["docs-mcp"],["search_*"]]
[1,"decision",1,"Flat modules","Keep files <20 KB for agent context","More files","2026-12-09"]
```

---

## CLI Usage

```sh
# Check laws, ratchets, and read-only gates (exits non-zero on failure or worktree mutation)
exert-mcp [check] [project|file.jsonl] [--ci|--no-color]

# Pipe numeric facts (key,value or key=value) into active "fact" rows
printf 'bytes.max,18364\ncov.lines_bps,8877\n' | exert-mcp .exert.jsonl --ci

# Serve MCP over HTTP + SSE (walks 127.0.0.1:4200..=4299 or binds EXERT_MCP_PORT)
exert-mcp serve [project|file.jsonl] --http

# Serve MCP over stdio (JSON-RPC 2.0 on stdout, NDJSON lifecycle events on stderr)
exert-mcp serve [project|file.jsonl] --stdio
```

## Architecture & Testing

All source files in `src/` and integration/unit test files in `tests/*_test.rs` are kept flat and capped at `20,480` bytes (enforced by `.exert.jsonl` directory `bytes` ratchets).

```sh
cargo test -p exert-mcp --all-features
cargo clippy -p exert-mcp --all-targets --all-features -- -D warnings
```
