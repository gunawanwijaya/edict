.DEFAULT_GOAL := help
.PHONY: help tools ui build build-release build-ffi format quality hooks test-unit test-e2e test-ui check-conformance gate mcp mcp-stdio lgtm load clean

CACHE_DIR   := $(abspath .cache)
CACHE_BIN   := $(CACHE_DIR)/bin
CACHE_UI    := $(CACHE_DIR)/ui
export PATH := $(CACHE_BIN):$(PATH)

FAST_DIR    := ./target/release-fast
REL_DIR     := ./target/release
EDICT_BIN   ?= $(FAST_DIR)/edict
MCP_BIN     ?= $(FAST_DIR)/edict-mcp
MCP_DIR     := crates/edict-mcp
PROJECT     ?= .
OTEL        ?=
K6_VER      ?= v0.54.0
ESBUILD_VER ?= 0.28.2
BIOME_VER   ?= 2.6.10

ifneq ($(strip $(OTEL)),)
export OTEL_EXPORTER_OTLP_ENDPOINT := $(strip $(OTEL))
else
unexport OTEL_EXPORTER_OTLP_ENDPOINT
endif

help: ## Show all Make targets and flags
	@printf "\033[1mTargets (make <target> [FLAG=val]):\033[0m\n"
	@grep -E '^[a-zA-Z0-9_-]+:.*?## .*$$' $(MAKEFILE_LIST) | awk 'BEGIN {FS = ":.*?## "}; {printf "  \033[36m%-18s\033[0m %s\n", $$1, $$2}'
	@printf "\n\033[1mFlags:\033[0m\n"
	@printf "  \033[33m%-18s\033[0m \033[90m[%s]\033[0m %s\n" "EDICT_BIN" "$(EDICT_BIN)" "Path to compiled bare edict binary"
	@printf "  \033[33m%-18s\033[0m \033[90m[%s]\033[0m %s\n" "MCP_BIN" "$(MCP_BIN)" "Path to compiled edict-mcp binary"
	@printf "  \033[33m%-18s\033[0m \033[90m[%s]\033[0m %s\n" "PROJECT" "$(PROJECT)" "Target project directory"
	@printf "  \033[33m%-18s\033[0m \033[90m[%s]\033[0m %s\n" "OTEL" "$(if $(strip $(OTEL)),$(OTEL),skipped)" "OTLP/HTTP endpoint (empty = skip OTel)"
	@printf "  \033[33m%-18s\033[0m \033[90m[%s]\033[0m %s\n" "K6_VER" "$(K6_VER)" "Grafana k6 release tag"
	@printf "  \033[33m%-18s\033[0m \033[90m[%s]\033[0m %s\n" "ESBUILD_VER" "$(ESBUILD_VER)" "esbuild package version"
	@printf "  \033[33m%-18s\033[0m \033[90m[%s]\033[0m %s\n" "BIOME_VER" "$(BIOME_VER)" "Biome release version"

$(CACHE_BIN)/esbuild:
	@set -eu; \
	mkdir -p "$(CACHE_BIN)"; \
	OS="$$(uname -s | tr '[:upper:]' '[:lower:]')"; \
	ARCH="$$(uname -m)"; \
	case "$$ARCH" in x86_64|amd64) ARCH="x64" ;; aarch64|arm64) ARCH="arm64" ;; esac; \
	PKG="$$OS-$$ARCH"; \
	URL="https://registry.npmjs.org/@esbuild/$${PKG}/-/$${PKG}-$(ESBUILD_VER).tgz"; \
	printf "[cache] downloading esbuild $(ESBUILD_VER) (%s) -> .cache/bin/esbuild\n" "$$PKG"; \
	TMP="$$(mktemp -d)"; trap 'rm -rf "$$TMP"' EXIT; \
	curl -fsSL "$$URL" -o "$$TMP/esbuild.tgz"; \
	tar -xzf "$$TMP/esbuild.tgz" -C "$$TMP"; \
	mv "$$TMP/package/bin/esbuild" "$(CACHE_BIN)/esbuild"; \
	chmod +x "$(CACHE_BIN)/esbuild"

$(CACHE_BIN)/biome:
	@set -eu; \
	mkdir -p "$(CACHE_BIN)"; \
	OS="$$(uname -s | tr '[:upper:]' '[:lower:]')"; \
	ARCH="$$(uname -m)"; \
	case "$$OS" in \
	  linux)  bm_os="linux" ;; \
	  darwin) bm_os="darwin" ;; \
	  *) echo "Unsupported OS for biome: $$OS" >&2; exit 1 ;; \
	esac; \
	case "$$ARCH" in \
	  x86_64|amd64) bm_arch="x64" ;; \
	  aarch64|arm64) bm_arch="arm64" ;; \
	  *) echo "Unsupported arch for biome: $$ARCH" >&2; exit 1 ;; \
	esac; \
	ASSET="biome-$${bm_os}-$${bm_arch}"; \
	URL="https://github.com/biomejs/biome/releases/download/@biomejs/biome@$(BIOME_VER)/$${ASSET}"; \
	printf "[cache] downloading biome $(BIOME_VER) (%s) -> .cache/bin/biome\n" "$$ASSET"; \
	TMP="$$(mktemp -d)"; trap 'rm -rf "$$TMP"' EXIT; \
	curl -fsSL "$$URL" -o "$$TMP/biome"; \
	mv "$$TMP/biome" "$(CACHE_BIN)/biome"; \
	chmod +x "$(CACHE_BIN)/biome"

$(CACHE_BIN)/mcp-conformance:
	@mkdir -p "$(CACHE_BIN)" "$(CACHE_DIR)/npm"
	@printf "[cache] installing @modelcontextprotocol/conformance -> .cache/bin/mcp-conformance\n"
	@npm install --prefix "$(CACHE_DIR)/npm" --no-audit --no-fund @modelcontextprotocol/conformance
	@BIN_NAME="$$(ls "$(CACHE_DIR)/npm/node_modules/.bin" | head -n 1)"; \
	ln -sf "$(CACHE_DIR)/npm/node_modules/.bin/$$BIN_NAME" "$(CACHE_BIN)/mcp-conformance"

$(CACHE_BIN)/k6:
	@set -eu; \
	mkdir -p "$(CACHE_BIN)"; \
	OS="$$(uname -s | tr '[:upper:]' '[:lower:]')"; \
	ARCH="$$(uname -m)"; \
	case "$$ARCH" in x86_64) ARCH="amd64" ;; aarch64|arm64) ARCH="arm64" ;; esac; \
	EXT="tar.gz"; [ "$$OS" = "darwin" ] && EXT="zip"; \
	URL="https://github.com/grafana/k6/releases/download/$(K6_VER)/k6-$(K6_VER)-$${OS}-$${ARCH}.$${EXT}"; \
	printf "[cache] downloading %s -> .cache/bin/k6\n" "$$URL"; \
	TMP="$$(mktemp -d)"; trap 'rm -rf "$$TMP"' EXIT; \
	curl -fsSL "$$URL" -o "$$TMP/k6.$$EXT"; \
	if [ "$$EXT" = "zip" ]; then unzip -q "$$TMP/k6.zip" -d "$$TMP"; else tar -xzf "$$TMP/k6.tar.gz" -C "$$TMP"; fi; \
	mv "$$TMP/k6-$(K6_VER)-$${OS}-$${ARCH}/k6" "$(CACHE_BIN)/k6"; \
	chmod +x "$(CACHE_BIN)/k6"

tools: $(CACHE_BIN)/esbuild $(CACHE_BIN)/biome $(CACHE_BIN)/mcp-conformance $(CACHE_BIN)/k6 ## Warm .cache/bin/* binaries for local dev & CI

ui: $(CACHE_BIN)/esbuild ## Bundle & minify crates/edict-mcp/web/* into .cache/ui/
	@UI_OUT_DIR="$(CACHE_UI)" ESBUILD_BIN="$(CACHE_BIN)/esbuild" node ./$(MCP_DIR)/web/bundler.mjs

build: ui ## Fast local build for dev cycle (inherits release opt-level without LTO/single-cg bottleneck)
	@cargo build --workspace --profile release-fast

build-release: ui ## Production slim binary build for CI/release (LTO + single codegen unit + strip)
	@cargo build --workspace --release

build-ffi: ## Build native shared lib + wasm32 artifact (typically run in ci.yml)
	cargo rustc -p edict --lib --release --features wasm-abi --crate-type cdylib
	cargo rustc -p edict --lib --release --no-default-features --features wasm-host --target wasm32-unknown-unknown --crate-type cdylib

format: $(CACHE_BIN)/biome ## Format Rust workspace and crates/edict-mcp/web/*
	@cargo fmt --all
	@"$(CACHE_BIN)/biome" check --write $(MCP_DIR)/web

ifeq (quality,$(firstword $(MAKECMDGOALS)))
  QUALITY_ARGS := $(wordlist 2,$(words $(MAKECMDGOALS)),$(MAKECMDGOALS))
  $(eval $(QUALITY_ARGS):;@:)
endif

quality: ## All-in-one read-only quality gate (make quality [edict|edict-mcp])
	@if [ -z "$(QUALITY_ARGS)" ] || echo " $(QUALITY_ARGS) " | grep -q " edict-mcp "; then \
	  $(MAKE) --no-print-directory ui $(CACHE_BIN)/biome; \
	fi
	@./examples/quality/check.sh $(QUALITY_ARGS)

hooks: ## Activate versioned .githooks/ (pre-commit + pre-push)
	@chmod +x .githooks/pre-commit .githooks/pre-push
	@git config core.hooksPath .githooks
	@echo "[hooks] core.hooksPath -> .githooks (active)"

test-unit: ui ## Run Rust workspace unit tests only
	@cargo test --workspace

test-e2e: ui
	cargo test -p edict --test main
	cargo test -p edict-mcp --test main

test-ui: build ## Run web UI Node & CDP browser tests (saves PNGs to .cache/cdp/)
	@rm -f "$(CACHE_DIR)/cdp"/*.png
	@EDICT_MCP_BIN="$(MCP_BIN)" STRICT_BROWSER=1 node --test $(MCP_DIR)/web/tests/*.test.mjs

check-conformance: build $(CACHE_BIN)/mcp-conformance ## Run all 32 MCP conformance scenarios
	@set -eu; \
	LOG="$$(mktemp)"; \
	export EDICT_CONFORMANCE_FIXTURES=1; \
	export EDICT_MCP_PORT=0; \
	"$(MCP_BIN)" serve --http "$(PROJECT)" >"$$LOG" 2>&1 & \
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

gate: build ## Fast local dogfooding gate against this repository
	@"$(MCP_BIN)" check "$(PROJECT)"

mcp: build ## Start HTTP MCP workbench server on 127.0.0.1:4200+
	@set -eu; \
	[ -x "$(MCP_BIN)" ] || { echo "MCP_BIN not executable: $(MCP_BIN)" >&2; exit 1; }; \
	FILTER='try (fromjson | select(type == "object"))'; \
	if command -v jq >/dev/null 2>&1; then \
	  if printf '%s\n' '{}' | jq -R -u -c "$$FILTER" >/dev/null 2>&1; then \
	    "$(MCP_BIN)" serve --http "$(PROJECT)" | jq -R -u -c "$$FILTER"; \
	  elif printf '%s\n' '{}' | jq -R -c "$$FILTER" >/dev/null 2>&1; then \
	    "$(MCP_BIN)" serve --http "$(PROJECT)" | jq -R -c "$$FILTER"; \
	  else \
	    "$(MCP_BIN)" serve --http "$(PROJECT)"; \
	  fi; \
	else \
	  "$(MCP_BIN)" serve --http "$(PROJECT)"; \
	fi

mcp-stdio: build ## Start stdio JSON-RPC 2.0 MCP server
	@"$(MCP_BIN)" serve "$(PROJECT)"

lgtm: ## Launch local Grafana LGTM + Pyroscope + Prometheus stack
	@docker run --rm \
	  -p 3000:3000 -p 4317:4317 -p 4318:4318 -p 4040:4040 -p 9090:9090 \
	  -e GF_AUTH_ANONYMOUS_ENABLED=true \
	  -e GF_AUTH_ANONYMOUS_ORG_ROLE=Admin \
	  -e GF_DASHBOARDS_DEFAULT_HOME_DASHBOARD_PATH=/otel-lgtm/grafana/conf/provisioning/dashboards/edict/edict-dashboard.json \
	  -v "$$PWD/$(MCP_DIR)/observability/dashboards.yaml:/otel-lgtm/grafana/conf/provisioning/dashboards/edict.yaml:ro" \
	  -v "$$PWD/$(MCP_DIR)/observability/edict-dashboard.json:/otel-lgtm/grafana/conf/provisioning/dashboards/edict/edict-dashboard.json:ro" \
	  grafana/otel-lgtm

load: $(CACHE_BIN)/k6 ## Run cached k6 load test against 127.0.0.1:4200 and push metrics to Prometheus :9090
	@K6_PROMETHEUS_RW_SERVER_URL=http://127.0.0.1:9090/api/v1/write \
	  K6_PROMETHEUS_RW_TREND_STATS="p(95),avg" \
	  "$(CACHE_BIN)/k6" run -o experimental-prometheus-rw $(MCP_DIR)/web/tests/load.k6.js

clean: ## Remove Cargo build artifacts (keeps .cache/bin & .cache/ui; rm -rf .cache to purge)
	@cargo clean
