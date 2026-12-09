# exert

[![CI](https://github.com/gunawanwijaya/exert/actions/workflows/ci.yml/badge.svg)](https://github.com/gunawanwijaya/exert/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/gunawanwijaya/exert?sort=semver)](https://github.com/gunawanwijaya/exert/releases)
[![MCP Conformance](https://img.shields.io/badge/MCP%20conformance-32%2F32-brightgreen)](#development--observability)
[![exert Coverage](https://img.shields.io/badge/exert%20cov-92.09%25-brightgreen)](./crates/exert/README.md)
[![exert-mcp Coverage](https://img.shields.io/badge/exert--mcp%20cov-88.77%25-brightgreen)](./crates/exert-mcp/README.md)
[![Unsafe](https://img.shields.io/badge/unsafe-quarantined-success)](./.exert.jsonl)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue)](./LICENSE)

Deterministic, local-first repository governance, streaming rule engine, and 32/32 conformant MCP gateway in a two-crate Rust workspace.

| Crate | Purpose | Governance File |
| :--- | :--- | :--- |
| [`exert`](crates/exert/README.md) | Zero-dependency, `#![no_std]` + `wasm32` streaming rule engine, graph store, and sparse integer vector index (`< 300 LOC`/file) | `.exert.csv` |
| [`exert-mcp`](crates/exert-mcp/README.md) | 32/32 conformant MCP server, repository gate runner, and classless web workbench (`< 20 KB`/file, `#![forbid(unsafe_code)]`) | `.exert.jsonl` |

---

## Quickstart

Install `exert-mcp` (with SHA-256 verification):

```sh
curl -fsSL https://raw.githubusercontent.com/gunawanwijaya/exert/main/install.sh | sh
```

### Run Repository Gates (`exert-mcp`)

```sh
exert-mcp check . --ci          # Evaluate active laws, ratchets, and read-only gates
exert-mcp .exert.jsonl --ci     # Explicit canon path (also accepts piped stdin facts)

# Pipe numeric CI facts into [toggle,"fact",id,min,max] rules
printf 'bytes.max,18364\nfmt.exit,0\nclippy.exit,0\ncov.lines_bps,8877\n' \
  | exert-mcp .exert.jsonl --ci
```

### Run Bare Streaming Rules (`exert`)

```sh
printf 'loc.max,291\nunsafe.files,2\nfmt.exit,0\ncov.lines_bps,9209\n' \
  | cargo run -q -p exert -- .exert.csv
```

---

## MCP Gateway, Streaming & Stateful Upstreams

Start the local HTTP + full-duplex SSE MCP server and classless web workbench (walks `127.0.0.1:4200..=4299` sequentially, avoiding OTLP `4317`/`4318`; override with `EXERT_MCP_PORT`):

```sh
exert-mcp serve . --http | jq .
```

Start in strict JSON-RPC 2.0 `--stdio` mode for MCP hosts (Claude Code, OpenCode, Cursor — `POST /mcp` is disabled and lifecycle NDJSON is routed to `stderr`):

```sh
exert-mcp serve . --stdio
```

### Proxy, Agent Tools & Streaming Capabilities

* **32/32 MCP Conformance (`2024-11-05`..`2026-07-28`):** Full-duplex chunked SSE, `Last-Event-ID` reconnection, client sampling & elicitation, DNS-rebinding protection, and graceful `SIGTERM` drain.
* **Built-in Governance Tools:** `exert_seed_guide` (stack detection), `exert_query` (hybrid sparse-vector recall + k-hop graph traversal), `exert_dry_run` (in-memory rule simulation), and `exert_stage_rows` (validates and stages AI-proposed rows with `toggle=0` for human review).
* **Stateful Stdio Upstreams:** Declare `"upstream"` rows in `.exert.jsonl` to keep persistent MCP child servers warm over OS `stdin`/`stdout` pipes (`initialize` -> `tools/list` -> `tools/call`), with monotonic JSON-RPC ID remapping, 1-retry crash respawn, and zero-orphan shutdown on `SIGTERM` or `stdin` EOF.
* **Local-First Routing & Allowlists:** Local `"tool"` rows take precedence over upstream tools. Upstream tools are filtered by exact or prefix-glob allowlists (`["*"]`, `["db_*", "search"]`), and cross-upstream name collisions fail closed.
* **Live Notification Streaming:** Both local `"tool"` commands (`stdout` drained concurrently with `stderr` to prevent pipe deadlocks) and proxied `"upstream"` servers relay JSON-RPC `notifications/message` frames live while preserving final `tools/call` responses.
* **Live Config Reconciliation:** Disabling an upstream (`1` -> `0`) via `POST /api/save` closes its pipe and reaps the child process immediately.

---

## Workbench Highlights (`crates/exert-mcp/web/`)

* **Classless, Template-Only UI:** Semantic HTML `<template>` fragments, CSS `@layer` + `@scope` + `light-dark()` + `1lh` inline icons, and `// @ts-check` reactive signals—packed into a single embedded `ui.min.html` via `bundler.mjs` with compile-time SHA-256 CSP hashes (zero `unsafe-inline` and zero `.exert/mcp/` clutter in consumer repos).
* **4-Op Surgical Staging:** Flipping switches or editing rows stages `toggle`, `replace`, `insert`, and `delete` edits in `localStorage` with inline diff previews. External disk edits are guarded by FNV-1a fingerprints (`409 STALE_FINGERPRINT` on conflict).
* **Hardened Localhost HTTP:** Serves `COOP`, `COEP`, `CORP`, `CSP`, and `X-Content-Type-Options: nosniff` on every response, and enforces `X-Exert-CSRF: 1` + `Sec-Fetch-Site` validation on `POST /api/save`.
* **Keyboard-First Navigation:**
  * `Ctrl+K` / `Cmd+K` or `/`: Focus live row filter (`Esc` clears/blurs)
  * `Up` / `Down` or `Tab` / `Shift+Tab`: Step vertically through row switches (`Space` toggles)
  * `Ctrl+Enter` / `Cmd+Enter`: Apply staged `.exert.jsonl` changes (Overview) or invoke `tools/call` (Agent Simulator)
  * `Alt+1` / `Alt+2`: Switch Overview / Agent Simulator (`Left` / `Right` on focused tabs & theme radios)
  * `Alt+C` / `Alt+R`: Toggle color-blind (`CVD`) palette / reload `.exert.jsonl`

---

## `.exert.jsonl` Tuple Reference

Line 1 declares `[schema_path_or_url, optional_shards_map]`. Relative schema paths (e.g. `["crates/exert-mcp/schemas/v0.json"]`) are canonicalized and jailed inside the project root, with embedded `builtin:v0` fallback. Every subsequent record starts with `1` (active) or `0` (disabled):

```jsonl
["builtin:v0"]
[1,"law","sec/no-eval","gate","^src/.*\\.js$","^$","\\beval\\s*\\(","Forbid eval()","Replace dynamic code evaluation."]
[1,"gate","test-unit",["cargo","test","--quiet"],120]
[1,"ratchet","bytes","crates/exert-mcp/src",20480]
[1,"fact","cov.lines_bps",7000,10000]
[1,"tool","verify","Run all active exert checks",{},["exert-mcp","--ci"]]
[1,"upstream","local-mcp","Proxy a persistent stdio MCP server",["node","./scripts/mcp-server.mjs"],["*"]]
[1,"decision",1,"Adopt exert governance","Keep laws and ADR history co-located in git","Requires exert-mcp binary in CI","2026-12-09"]
```

---

## Workspace Layout

```text
exert/
├── .exert.csv              # Numeric & build-target gates for crates/exert
├── .exert.jsonl            # Regex laws, UI contracts, ratchets, facts, and gates for exert-mcp
├── crates/
│   ├── exert/              # Core rule engine (< 300 LOC/file, zero runtime deps)
│   └── exert-mcp/          # MCP server, CLI, conformance suite, and web workbench (< 20 KB/file)
└── examples/
    └── quality/check.sh    # Self-dogfooding quality script (fmt, clippy, llvm-cov, no_std, wasm32)
```

## Development & Observability

```sh
make format             # Format Rust (cargo fmt) and web UI (Biome)
make quality            # Run full read-only quality gates for both crates (.exert.csv + .exert.jsonl)
make check-conformance  # Run all 32 MCP conformance scenarios (47 assertions)
make mcp                # Launch workbench on http://127.0.0.1:4200
make lgtm               # Launch local Grafana LGTM + Pyroscope + Prometheus stack (3000/4317/4318/4040/9090)
make load               # Run k6 load test against 127.0.0.1:4200 and push RPS + p95 latency to Prometheus :9090
```

Set `OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:4318` (and optional `EXERT_PYROSCOPE_ENDPOINT`) to stream per-action Tempo traces, Loki logs, Pyroscope wall-time flamegraphs, and same-origin Web RUM (`POST /api/rum`) into the provisioned Grafana dashboard (`observability/exert-dashboard.json`).
