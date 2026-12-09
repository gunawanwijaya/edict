.DEFAULT_GOAL := help
.PHONY: help FORCE freshness ensure-llvm-cov tools ui build build-release build-ffi format quality hooks test-unit test-e2e test-ui check-conformance gate mcp mcp-stdio lgtm load clean

CACHE_DIR    := $(abspath .cache)
CACHE_BIN    := $(CACHE_DIR)/bin
CACHE_UI     := $(CACHE_DIR)/ui
export PATH  := $(CACHE_BIN):$(PATH)

FAST_DIR     := ./target/release-fast
REL_DIR      := ./target/release
EXERT_BIN    ?= $(FAST_DIR)/exert
MCP_BIN      ?= $(FAST_DIR)/exert-mcp
MCP_DIR      := crates/exert-mcp
PROJECT      ?= .
OTEL         ?=
K6_VER       ?= v2.4.0
ESBUILD_VER  ?= 0.28.2
BIOME_VER    ?= 2.6.10
LLVM_COV_VER ?= 0.9.4
MCP_CONF_VER ?= latest

ifneq ($(strip $(OTEL)),)
export OTEL_EXPORTER_OTLP_ENDPOINT := $(strip $(OTEL))
else
unexport OTEL_EXPORTER_OTLP_ENDPOINT
endif

FORCE:

help: ## Show all Make targets and flags
	@printf "\033[1mTargets (make <target> [FLAG=val]):\033[0m\n"
	@grep -E '^[a-zA-Z0-9_-]+:.*?## .*$$' $(MAKEFILE_LIST) | awk 'BEGIN {FS = ":.*?## "}; {printf "  \033[36m%-18s\033[0m %s\n", $$1, $$2}'
	@printf "\n\033[1mFlags:\033[0m\n"
	@printf "  \033[33m%-18s\033[0m \033[90m[%s]\033[0m %s\n" "EXERT_BIN" "$(EXERT_BIN)" "Path to compiled bare exert binary"
	@printf "  \033[33m%-18s\033[0m \033[90m[%s]\033[0m %s\n" "MCP_BIN" "$(MCP_BIN)" "Path to compiled exert-mcp binary"
	@printf "  \033[33m%-18s\033[0m \033[90m[%s]\033[0m %s\n" "PROJECT" "$(PROJECT)" "Target project directory"
	@printf "  \033[33m%-18s\033[0m \033[90m[%s]\033[0m %s\n" "OTEL" "$(if $(strip $(OTEL)),$(OTEL),skipped)" "OTLP/HTTP endpoint (empty = skip OTel)"
	@printf "  \033[33m%-18s\033[0m \033[90m[%s]\033[0m %s\n" "K6_VER" "$(K6_VER)" "Grafana k6 release tag"
	@printf "  \033[33m%-18s\033[0m \033[90m[%s]\033[0m %s\n" "ESBUILD_VER" "$(ESBUILD_VER)" "esbuild package version"
	@printf "  \033[33m%-18s\033[0m \033[90m[%s]\033[0m %s\n" "BIOME_VER" "$(BIOME_VER)" "Biome release version"
	@printf "  \033[33m%-18s\033[0m \033[90m[%s]\033[0m %s\n" "LLVM_COV_VER" "$(LLVM_COV_VER)" "cargo-llvm-cov release version"
	@printf "  \033[33m%-18s\033[0m \033[90m[%s]\033[0m %s\n" "MCP_CONF_VER" "$(MCP_CONF_VER)" "@modelcontextprotocol/conformance npm version"

$(CACHE_BIN)/esbuild: FORCE
	@set -eu; \
	CUR="$$( [ -x "$@" ] && "$@" --version 2>/dev/null || true )"; \
	if [ "$$CUR" != "$(ESBUILD_VER)" ]; then \
	  mkdir -p "$(CACHE_BIN)"; \
	  OS="$$(uname -s | tr '[:upper:]' '[:lower:]')"; \
	  ARCH="$$(uname -m)"; \
	  case "$$ARCH" in x86_64|amd64) ARCH="x64" ;; aarch64|arm64) ARCH="arm64" ;; esac; \
	  PKG="$$OS-$$ARCH"; \
	  URL="https://registry.npmjs.org/@esbuild/$${PKG}/-/$${PKG}-$(ESBUILD_VER).tgz"; \
	  printf "[cache] downloading esbuild $(ESBUILD_VER) (was: %s, %s) -> .cache/bin/esbuild\n" "$${CUR:-none}" "$$PKG"; \
	  TMP="$$(mktemp -d)"; trap 'rm -rf "$$TMP"' EXIT; \
	  curl -fsSL "$$URL" -o "$$TMP/esbuild.tgz"; \
	  tar -xzf "$$TMP/esbuild.tgz" -C "$$TMP"; \
	  mv "$$TMP/package/bin/esbuild" "$(CACHE_BIN)/esbuild"; \
	  chmod +x "$(CACHE_BIN)/esbuild"; \
	fi

$(CACHE_BIN)/biome: FORCE
	@set -eu; \
	CUR="$$( [ -x "$@" ] && "$@" --version 2>/dev/null | awk '{print $$2}' || true )"; \
	if [ "$$CUR" != "$(BIOME_VER)" ]; then \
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
	  printf "[cache] downloading biome $(BIOME_VER) (was: %s, %s) -> .cache/bin/biome\n" "$${CUR:-none}" "$$ASSET"; \
	  TMP="$$(mktemp -d)"; trap 'rm -rf "$$TMP"' EXIT; \
	  curl -fsSL "$$URL" -o "$$TMP/biome"; \
	  mv "$$TMP/biome" "$(CACHE_BIN)/biome"; \
	  chmod +x "$(CACHE_BIN)/biome"; \
	fi

$(CACHE_BIN)/mcp-conformance: FORCE
	@set -eu; \
	STAMP="$(CACHE_DIR)/npm/.mcp-conformance.ver"; \
	WANT="$(MCP_CONF_VER)"; \
	if [ "$$WANT" = "latest" ]; then \
	  WANT="$$(curl -fsSL https://registry.npmjs.org/@modelcontextprotocol/conformance/latest | sed -nE 's/.*"version":"([^"]+)".*/\1/p' | head -n 1)"; \
	fi; \
	CUR="$$( [ -x "$@" ] && [ -f "$$STAMP" ] && cat "$$STAMP" || true )"; \
	if [ -z "$$WANT" ] || [ "$$CUR" != "$$WANT" ]; then \
	  mkdir -p "$(CACHE_BIN)" "$(CACHE_DIR)/npm"; \
	  PKG_SPEC="@modelcontextprotocol/conformance@$${WANT:-latest}"; \
	  printf "[cache] installing %s (was: %s) -> .cache/bin/mcp-conformance\n" "$$PKG_SPEC" "$${CUR:-none}"; \
	  npm install --prefix "$(CACHE_DIR)/npm" --no-audit --no-fund "$$PKG_SPEC"; \
	  BIN_NAME="$$(ls "$(CACHE_DIR)/npm/node_modules/.bin" | head -n 1)"; \
	  ln -sf "$(CACHE_DIR)/npm/node_modules/.bin/$$BIN_NAME" "$(CACHE_BIN)/mcp-conformance"; \
	  [ -n "$$WANT" ] && printf '%s\n' "$$WANT" > "$$STAMP"; \
	fi

$(CACHE_BIN)/k6: FORCE
	@set -eu; \
	CUR="$$( [ -x "$@" ] && "$@" version 2>/dev/null | awk '{print $$2}' || true )"; \
	if [ "$$CUR" != "$(K6_VER)" ]; then \
	  mkdir -p "$(CACHE_BIN)"; \
	  OS="$$(uname -s | tr '[:upper:]' '[:lower:]')"; \
	  ARCH="$$(uname -m)"; \
	  case "$$ARCH" in x86_64) ARCH="amd64" ;; aarch64|arm64) ARCH="arm64" ;; esac; \
	  EXT="tar.gz"; [ "$$OS" = "darwin" ] && EXT="zip"; \
	  URL="https://github.com/grafana/k6/releases/download/$(K6_VER)/k6-$(K6_VER)-$${OS}-$${ARCH}.$${EXT}"; \
	  printf "[cache] downloading k6 $(K6_VER) (was: %s) -> .cache/bin/k6\n" "$${CUR:-none}"; \
	  TMP="$$(mktemp -d)"; trap 'rm -rf "$$TMP"' EXIT; \
	  curl -fsSL "$$URL" -o "$$TMP/k6.$$EXT"; \
	  if [ "$$EXT" = "zip" ]; then unzip -q "$$TMP/k6.zip" -d "$$TMP"; else tar -xzf "$$TMP/k6.tar.gz" -C "$$TMP"; fi; \
	  mv "$$TMP/k6-$(K6_VER)-$${OS}-$${ARCH}/k6" "$(CACHE_BIN)/k6"; \
	  chmod +x "$(CACHE_BIN)/k6"; \
	fi

ensure-llvm-cov: ## Ensure cargo-llvm-cov matches $(LLVM_COV_VER)
	@set -eu; \
	CUR="$$(cargo llvm-cov --version 2>/dev/null | awk '{print $$2}' || true)"; \
	if [ "$$CUR" != "$(LLVM_COV_VER)" ]; then \
	  OS="$$(uname -s | tr '[:upper:]' '[:lower:]')"; \
	  ARCH="$$(uname -m)"; \
	  case "$$OS-$$ARCH" in \
	    linux-x86_64|linux-amd64)   TARGET="x86_64-unknown-linux-gnu" ;; \
	    linux-aarch64|linux-arm64)  TARGET="aarch64-unknown-linux-gnu" ;; \
	    darwin-x86_64|darwin-amd64) TARGET="x86_64-apple-darwin" ;; \
	    darwin-aarch64|darwin-arm64) TARGET="aarch64-apple-darwin" ;; \
	    *) echo "Unsupported host for cargo-llvm-cov binary: $$OS-$$ARCH" >&2; exit 1 ;; \
	  esac; \
	  DEST="$${CARGO_HOME:-$$HOME/.cargo}/bin"; \
	  mkdir -p "$$DEST"; \
	  printf "[cache] downloading cargo-llvm-cov $(LLVM_COV_VER) (was: %s, %s) -> %s\n" "$${CUR:-none}" "$$TARGET" "$$DEST"; \
	  curl -fsSL "https://github.com/taiki-e/cargo-llvm-cov/releases/download/v$(LLVM_COV_VER)/cargo-llvm-cov-$${TARGET}.tar.gz" \
	    | tar -xzf - -C "$$DEST"; \
	fi

freshness: ## Fail if GitHub Actions SHAs, cached tools, or Cargo deps are stale (--fix to auto-update pins)
	@sh .github/scripts/check-freshness.sh

tools: $(CACHE_BIN)/esbuild $(CACHE_BIN)/biome $(CACHE_BIN)/mcp-conformance $(CACHE_BIN)/k6 ## Warm & self-heal .cache/bin/* binaries for local dev & CI

ui: $(CACHE_BIN)/esbuild ## Bundle & minify crates/exert-mcp/web/* into .cache/ui/
	@UI_OUT_DIR="$(CACHE_UI)" ESBUILD_BIN="$(CACHE_BIN)/esbuild" node ./$(MCP_DIR)/web/bundler.mjs

build: ui ## Fast local build for dev cycle (inherits release opt-level without LTO/single-cg bottleneck)
	@cargo build --workspace --profile release-fast

build-release: ui ## Production slim binary build for CI/release (LTO + single codegen unit + strip)
	@cargo build --workspace --release

build-ffi: ## Build production LTO shared lib + wasm32 artifact (for release.yml)
	cargo rustc -p exert --lib --release --features wasm-abi --crate-type cdylib
	cargo rustc -p exert --lib --release --no-default-features --features wasm-host --target wasm32-unknown-unknown --crate-type cdylib

build-ffi-fast: ## Build fast shared lib + wasm32 artifact (for ci.yml)
	cargo rustc -p exert --lib --profile release-fast --features wasm-abi --crate-type cdylib
	cargo rustc -p exert --lib --profile release-fast --no-default-features --features wasm-host --target wasm32-unknown-unknown --crate-type cdylib

format: $(CACHE_BIN)/biome ## Format Rust workspace and crates/exert-mcp/web/*
	@cargo fmt --all
	@"$(CACHE_BIN)/biome" check --write $(MCP_DIR)/web

ifeq (quality,$(firstword $(MAKECMDGOALS)))
  QUALITY_ARGS := $(wordlist 2,$(words $(MAKECMDGOALS)),$(MAKECMDGOALS))
  $(eval $(QUALITY_ARGS):;@:)
endif

quality: ## All-in-one read-only quality gate (make quality [exert|exert-mcp])
	@if [ -z "$(QUALITY_ARGS)" ] || echo " $(QUALITY_ARGS) " | grep -q " exert-mcp "; then \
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
	cargo test -p exert --test main
	cargo test -p exert-mcp --test main

test-ui: build ## Run web UI Node & CDP browser tests (saves PNGs to .cache/cdp/)
	@rm -f "$(CACHE_DIR)/cdp"/*.png
	@EXERT_MCP_BIN="$(MCP_BIN)" STRICT_BROWSER=1 node --test $(MCP_DIR)/web/tests/*.test.mjs

check-conformance: build $(CACHE_BIN)/mcp-conformance ## Run all 32 MCP conformance scenarios
	@set -eu; \
	LOG="$$(mktemp)"; \
	export EXERT_CONFORMANCE_FIXTURES=1; \
	export EXERT_MCP_PORT=0; \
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
	  -e GF_DASHBOARDS_DEFAULT_HOME_DASHBOARD_PATH=/otel-lgtm/grafana/conf/provisioning/dashboards/exert/exert-dashboard.json \
	  -v "$$PWD/$(MCP_DIR)/observability/dashboards.yaml:/otel-lgtm/grafana/conf/provisioning/dashboards/exert.yaml:ro" \
	  -v "$$PWD/$(MCP_DIR)/observability/exert-dashboard.json:/otel-lgtm/grafana/conf/provisioning/dashboards/exert/exert-dashboard.json:ro" \
	  grafana/otel-lgtm

load: $(CACHE_BIN)/k6 ## Run cached k6 load test against 127.0.0.1:4200 and push metrics to Prometheus :9090
	@K6_PROMETHEUS_RW_SERVER_URL=http://127.0.0.1:9090/api/v1/write \
	  K6_PROMETHEUS_RW_TREND_STATS="p(95),avg" \
	  "$(CACHE_BIN)/k6" run -o experimental-prometheus-rw $(MCP_DIR)/web/tests/load.k6.js

clean: ## Remove Cargo build artifacts (keeps .cache/bin & .cache/ui; rm -rf .cache to purge)
	@cargo clean
