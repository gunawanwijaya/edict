# edict

Language-agnostic, local-first repository governance, read-only gate runner, and MCP tool bridge in a single zero-`unsafe` Rust binary.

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

## MCP Server & Governance Workbench

Start the local HTTP MCP server and classless web workbench (probes `127.0.0.1:4200..=4299` sequentially, avoiding OTLP `4317`/`4318`; override with `EDICT_MCP_PORT`):

```sh
edict mcp | jq .
```

Start in strict JSON-RPC 2.0 `--stdio` mode for MCP hosts (Claude Code, OpenCode, Cursor — `POST /mcp` is disabled and lifecycle NDJSON is routed to `stderr`):

```sh
edict mcp --stdio
```

### Workbench Highlights (`.edict/mcp/`)

- **Zero-build, classless `< 200 LOC` modules:** Semantic HTML `<template>` fragments (`templates.html` loaded via `DOMParser`), CSS `@layer` + `@scope` + `light-dark()` + `1lh` inline icons (`css/*.css`), and `// @ts-check` reactive signals (`index.js`, `js/*.js`).
- **Persistent Canon Staging:** Flipping any IEC `◯ / |` switch stages surgical 1-byte `[1,` ↔ `[0,` edits in `localStorage` with an inline character-level diff preview. Refreshing the page preserves your draft; external disk edits are reconciled via FNV-1a fingerprints (`409 STALE_FINGERPRINT` protection on conflict).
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
[1,"decision",1,"Adopt edict governance","Keep laws and ADR history co-located in git","Requires edict binary in CI","2026-12-06"]
```

## Development & Observability

```sh
make gate     # Build release binary and run full self-dogfooding laws + Clippy + E2E suite
make mcp      # Launch workbench on http://127.0.0.1:4200
make lgtm     # Launch local Grafana LGTM + Pyroscope stack (ports 3000/4317/4318/4040)
```

Set `OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:4318` (or `make gate OTEL=http://127.0.0.1:4318`) to emit OpenTelemetry spans for laws, gates, and MCP `tools/call` executions.
