# edict

[![CI](https://github.com/gunawanwijaya/edict/actions/workflows/ci.yml/badge.svg)](https://github.com/gunawanwijaya/edict/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/gunawanwijaya/edict?sort=semver)](https://github.com/gunawanwijaya/edict/releases)
[![Coverage](https://img.shields.io/badge/coverage-95.10%25-brightgreen)](./Makefile)
[![Unsafe](https://img.shields.io/badge/unsafe-forbidden-success)](./src/main.rs)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue)](./LICENSE)

Language-agnostic, local-first repository governance, read-only gate runner, and streaming MCP gateway in a single zero-`unsafe` Rust binary.

## Quickstart

Bootstrap `.edict/` in any repository (non-destructive if `.edict/` already exists):

```sh
curl -fsSL https://raw.githubusercontent.com/gunawanwijaya/edict/main/install.sh | sh
```

Run all active laws, ratchets, and read-only gates:

```sh
edict                 # defaults to: edict . @ .edict
edict --ci            # deterministic CI output + non-zero exit on gate failure
```

## MCP Gateway, Streaming & Stateful Upstreams

Start the local HTTP MCP server and classless web workbench (probes `127.0.0.1:4200..=4299` sequentially, avoiding OTLP `4317`/`4318`; override with `EDICT_MCP_PORT`):

```sh
edict mcp | jq .
```

Start in strict JSON-RPC 2.0 `--stdio` mode for MCP hosts (Claude Code, OpenCode, Cursor — `POST /mcp` is disabled and lifecycle NDJSON is routed to `stderr`):

```sh
edict mcp --stdio
```

### Proxy & Streaming Capabilities

- **Stateful Stdio Upstreams:** Declare `"upstream"` rows in `.edict/data.jsonl` to keep persistent MCP child servers warm over OS `stdin`/`stdout` pipes (`initialize` → `tools/list` → `tools/call`), with monotonic JSON-RPC ID remapping, 1-retry crash respawn, and zero-orphan shutdown on `SIGTERM` or `stdin` EOF.
- **Local-First Routing & Allowlists:** Local `"tool"` rows take precedence over upstream tools. Upstream tools are filtered by exact or prefix-glob allowlists (`["*"]`, `["db_*", "search"]`), and cross-upstream name collisions fail closed.
- **Live Notification Streaming:** Both local `"tool"` commands (`stdout` lines drained concurrently with `stderr` to prevent pipe deadlocks) and proxied `"upstream"` servers relay JSON-RPC `notifications/message` frames live in `--stdio` mode while preserving full final `tools/call` responses.
- **Live Config Reconciliation:** Disabling an upstream (`1` → `0`) via `POST /api/save` closes its pipe and reaps the child process immediately.

### Workbench Highlights (`.edict/mcp/`)

- **Zero-build, classless `< 200 LOC` modules:** Semantic HTML `<template>` fragments (`templates.html` loaded via `DOMParser`), CSS `@layer` + `@scope` + `light-dark()` + `1lh` inline icons (`css/*.css`), and `// @ts-check` reactive signals (`index.js`, `js/*.js`).
- **Persistent Canon Staging:** Flipping any IEC `◯ / |` switch stages surgical 1-byte `[1,` ↔ `[0,` edits in `localStorage` with an inline character-level diff preview. External disk edits are reconciled via FNV-1a fingerprints (`409 STALE_FINGERPRINT` protection on conflict).
- **Hardened Localhost HTTP:** Serves `COOP`, `COEP`, `CORP`, `CSP`, and `X-Content-Type-Options: nosniff` on every response, and enforces `X-Edict-CSRF: 1` + `Sec-Fetch-Site` validation on `POST /api/save`.
- **Keyboard-First Navigation:**
  - `Ctrl+K` / `⌘K` or `/`: Focus live row filter (`Esc` clears/blurs)
  - `↑` / `↓` or `Tab` / `Shift+Tab`: Step vertically through row switches (`Space` toggles)
  - `Ctrl+Enter` / `⌘Enter`: Apply staged `.edict/` changes (Overview) or invoke `tools/call` (Agent Simulator)
  - `Alt+1` / `Alt+2`: Switch Overview / Agent Simulator (`←` / `→` on focused tabs & theme radios)
  - `Alt+C` / `Alt+R`: Toggle color-blind (`CVD`) palette / reload `.edict/`

## `.edict/data.jsonl` Tuple Reference

Line 1 declares `[schema_path_or_url, optional_shards_map]`. Relative schema paths (e.g. `["../schemas/v0.json"]` or `["./schema.json"]`) are canonicalized and jailed inside the project root. Every subsequent record starts with `1` (active) or `0` (disabled):

```jsonl
["./schema.json"]
[1,"law","sec/no-eval","gate","^src/.*\\.js$","^$","\\beval\\s*\\(","Forbid eval()","Replace dynamic code evaluation."]
[1,"gate","test-unit",["cargo","test"],120]
[1,"ratchet","lines","src/main.rs",250]
[1,"tool","verify","Run all active edict checks",{},["edict","--ci"]]
[1,"upstream","local-mcp","Proxy a persistent stdio MCP server",["node","./scripts/mcp-server.mjs"],["*"]]
[1,"decision",1,"Adopt edict governance","Keep laws and ADR history co-located in git","Requires edict binary in CI","2026-12-06"]
```

## Development & Observability

```sh
make gate     # Build release binary and run self-dogfooding laws + Clippy + E2E suite (incl. daisy-chain)
make coverage # Enforce >= 90% Rust line coverage via cargo-llvm-cov
make mcp      # Launch workbench on [http://127.0.0.1:4200](http://127.0.0.1:4200)
make lgtm     # Launch local Grafana LGTM + Pyroscope + Prometheus stack (ports 3000/4317/4318/4040/9090)
make load     # Run k6 load test against 127.0.0.1:4200 and push RPS + p95 latency to Prometheus :9090
```

Set `OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:4318` (enabled by default in `make gate` / `make mcp`) to stream per-action Tempo traces, Loki logs, Pyroscope wall-time flamegraphs, and same-origin Web RUM (`POST /api/rum`) into the provisioned 5-panel Grafana dashboard (`observability/edict-dashboard.json`).
