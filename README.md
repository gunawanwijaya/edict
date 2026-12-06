# edict

**Language-agnostic, zero-runtime-dependency, local-first repository governance, read-only gate runner, and MCP tool bridge.**

`edict` replaces fragile prompt-only rules (`.cursorrules`, passive `AGENTS.md` prose) with a single static Rust binary that validates versioned positional JSONL policies (`.edict/data.jsonl`), enforces regex laws and read-only command gates in CI or Git hooks, and exposes declarative MCP tools to coding agents over `--stdio` or Streamable HTTP (`POST /mcp`).

## Why `edict`?

* **Plain-Text Git Source of Truth:** `.edict/data.jsonl` is line-diffable, shardable (`laws.jsonl`, `ratchets.jsonl`), and uses a single left-most integer toggle (`0` = off, `1` = on) so enabling or disabling any rule is a 1-character diff.
* **Language-Agnostic Gates (`execFile`):** Plug in `cargo`, `go`, `pytest`, `make`, `php`, or shell scripts without runtime plugins or `node_modules`. Every gate is checked for availability before execution and verified read-only via VCS worktree snapshots (`git`, `jj`, `hg`, `svn`).
* **Declarative MCP Tools:** Define `tool` rows directly in `.edict/data.jsonl`. `edict mcp` serves them over `--stdio` (with `POST /mcp` disabled) or Streamable HTTP `POST /mcp` (streaming uncolored NDJSON to `stdout` for `| jq` E2E pipelines).
* **Offline & Zero-Bloat Observability:** Zero outbound HTTP calls in CI. Set `OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:4318` to stream OTLP/HTTP JSON traces and logs into `grafana/otel-lgtm` (Tempo, Loki, Prometheus, Pyroscope).

## Quickstart

### 1. Build & Bootstrap

```sh
cargo build --release
./install.sh --use https://raw.githubusercontent.com/gunawanwijaya/edict/main/schemas/v0.json
```

`install.sh` is strictly **non-destructive** (no `--force` flag): existing `.edict/schema.json` or `.edict/data.jsonl` files are skipped with a warning rather than overwritten.

### 2. Run Read-Only Validation & Gates

```sh
edict                               # defaults to project='.' and dir='.edict' (ANSI color on TTY)
edict ./path/to/repo @ .edict --ci  # plain text output (--ci, --no-color, or NO_COLOR=1)
```

### 3. Start the MCP Server

```sh
# Streamable HTTP mode: serves .edict/mcp/ on 127.0.0.1:4317 + POST /mcp (NDJSON on stdout)
edict mcp | jq .

# Stdio JSON-RPC 2.0 mode (OpenCode / Claude Code / Cursor): POST /mcp returns 405
edict mcp --stdio
```

## `.edict/` Layout

```text
<project>/.edict/
├── schema.json          # Local JSON Schema (Draft 2020-12) downloaded via install.sh (or reference ../schemas/v0.json)
├── data.jsonl           # Line 1: ["./schema.json"] (+ optional shard map)
├── mcp/                 # User-editable static UI assets (index.html, index.css, index.js)
└── .cache/              # Gitignored runtime state (handover reports, ephemeral port info)
```

## Positional JSONL Format (`v0`)

Line 1 declares the schema path/URI (relative paths are validated and jailed to the project root) and an optional shard map. Every subsequent line starts with `[toggle, kind, ...]`:

```jsonl
["../schemas/v0.json"]
[1,"law","sec/no-unsafe","gate","^src/.*\\.rs$","^$","\\bunsafe\\b","Forbid unsafe Rust","Keep crate #![forbid(unsafe_code)]."]
[1,"law","sec/gha-sha-pin","gate","^\\.github/workflows/.*\\.ya?ml$","^$","uses:\\s*[^\\n]+@(?:v[0-9]|main|master|latest)","Pin GitHub Actions to 40-char commit SHAs","Replace tag/branch refs with full commit SHAs."]
[0,"law","style/no-dbg","advisory","^src/.*\\.rs$","^$","\\bdbg!\\s*\\(","No dbg! macros","Remove debug prints before release."]
[1,"gate","rust-check",["make","check-rust"],120]
[1,"tool","verify","Run all active laws, ratchets, and gates",{},["make","gate"]]
[1,"ratchet","legacy-todo","src/main.rs",0]
[1,"decision",1,"Bootstrap edict v0","Enforce dogfooding gates on day 1","Requires local cargo + sh","2026-12-06"]
```

## Local Observability (`grafana/otel-lgtm`)

```sh
make lgtm
OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:4318 make gate
```

Open Grafana at `http://127.0.0.1:3000` (Pyroscope on `:4040`).

## Development, CI & Self-Dogfooding

`edict` enforces its own Rust and GitHub Actions security laws via `.edict/data.jsonl`, `Makefile`, and `.github/workflows/ci.yml` (SHA-pinned actions, Cargo caching, positive + negative `./target/release/edict --ci` self-tests, and SHA-256 release binary artifacts):

```sh
make help          # List all targets & flags
make check-rust    # cargo clippy (-D warnings) + Rust unit tests
make test-e2e      # POSIX shell E2E suite (CLI, laws, gates, worktree guard, stdio & HTTP MCP)
make gate          # Build & run ./target/release/edict against this repository
```

## License

MIT — see [LICENSE](./LICENSE).
