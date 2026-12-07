.DEFAULT_GOAL := help
.PHONY: help tools ui build check-rust coverage format hooks test-unit test-e2e check-conformance gate mcp mcp-stdio lgtm load clean

CACHE_DIR   := $(abspath .cache)
CACHE_BIN   := $(CACHE_DIR)/bin
CACHE_UI    := $(CACHE_DIR)/ui
export PATH := $(CACHE_BIN):$(PATH)

BARE_BIN    ?= ./target/release/edict
BIN         ?= ./target/release/edict-mcp
MCP_DIR     := crates/edict-mcp
PROJECT     ?= .
OTEL        ?=
K6_VER      ?= v0.54.0
ESBUILD_VER ?= 0.28.2
BIOME_VER   ?= 2.6.10

ui: $(CACHE_BIN)/esbuild ## Bundle & minify crates/edict-mcp/web/* into ui.min.html
	@ESBUILD_BIN="$(CACHE_BIN)/esbuild" node ./$(MCP_DIR)/web/bundler.mjs

build: ui ## Build both release binaries (edict + edict-mcp)
	@cargo build --workspace --release

check-rust: ui ## Run cargo clippy (-D warnings), workspace tests, and wasm32 ABI check
	@cargo clippy --workspace --all-targets -- -D warnings
	@cargo test --workspace
	@cargo check -p edict --no-default-features --features wasm-abi --target wasm32-unknown-unknown

coverage: ui ## Merge unit + E2E coverage across workspace, enforce >= 90% lines
	@set -eu; \
	REPORT="$$(cargo llvm-cov --workspace --summary-only -- --include-ignored)"; \
	printf '%s\n' "$$REPORT"; \
	PCT="$$(printf '%s\n' "$$REPORT" | awk '/^TOTAL / { gsub(/%/, "", $$10); print $$10 }')"; \
	COLOR="$$(awk -v p="$$PCT" 'BEGIN { if (p+0 >= 90) print "brightgreen"; else if (p+0 >= 80) print "yellow"; else print "red" }')"; \
	sed -i.bak -E "s|\[!\[Coverage\]\(https://img\.shields\.io/badge/coverage-[^)]*\)\]|[![Coverage](https://img.shields.io/badge/coverage-$${PCT}%25-$${COLOR})]|" README.md && rm -f README.md.bak; \
	printf '[coverage] README.md badge updated -> %s%% (%s)\n' "$$PCT" "$$COLOR"; \
	awk -v p="$$PCT" 'BEGIN { exit (p+0 >= 90 ? 0 : 1) }'

format: $(CACHE_BIN)/biome ## Format Rust workspace and crates/edict-mcp/web/*
	@cargo fmt --all
	@cd $(MCP_DIR)/web && "$(CACHE_BIN)/biome" check --write .

check-conformance: build $(CACHE_BIN)/mcp-conformance ## Run all 32 MCP conformance scenarios
	@set -eu; \
	LOG="$$(mktemp)"; \
	export EDICT_CONFORMANCE_FIXTURES=1; \
	export EDICT_MCP_PORT=0; \
	"$(BIN)" serve --http "$(PROJECT)" >"$$LOG" 2>&1 & \
	PID=$$!; \
	trap 'kill $$PID 2>/dev/null || true; rm -f "$$LOG"' EXIT INT TERM; \
	URL=""; \
	for _ in 1 2 3 4 5 6 7 8 9 10; do \
	  URL="$$(sed -n 's/.*"url":"\([^"]*\)".*/\1/p' "$$LOG" | head -n 1)"; \
	  [ -n "$$URL" ] && break; \
	  sleep 0.1; \
	done; \
	if [ -z "$$URL" ]; then cat "$$LOG" >&2; exit 1; fi; \
	"$(CACHE_BIN)/mcp-conformance" server --suite all --url "$${URL}mcp"

gate: build ## Run edict-mcp dogfooding gate against this repository
	@"$(BIN)" check "$(PROJECT)"

mcp: build ## Start HTTP MCP workbench server on 127.0.0.1:4200+
	@"$(BIN)" serve --http "$(PROJECT)"

mcp-stdio: build ## Start stdio JSON-RPC 2.0 MCP server
	@"$(BIN)" serve "$(PROJECT)"

lgtm: ## Launch local Grafana LGTM + Pyroscope + Prometheus stack
	@docker run --rm \
	  -p 3000:3000 -p 4317:4317 -p 4318:4318 -p 4040:4040 -p 9090:9090 \
	  -e GF_AUTH_ANONYMOUS_ENABLED=true \
	  -e GF_AUTH_ANONYMOUS_ORG_ROLE=Admin \
	  -e GF_DASHBOARDS_DEFAULT_HOME_DASHBOARD_PATH=/otel-lgtm/grafana/conf/provisioning/dashboards/edict/edict-dashboard.json \
	  -v "$$PWD/$(MCP_DIR)/observability/dashboards.yaml:/otel-lgtm/grafana/conf/provisioning/dashboards/edict.yaml:ro" \
	  -v "$$PWD/$(MCP_DIR)/observability/edict-dashboard.json:/otel-lgtm/grafana/conf/provisioning/dashboards/edict/edict-dashboard.json:ro" \
	  grafana/otel-lgtm
