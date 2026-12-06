.DEFAULT_GOAL := help
.PHONY: help build check-rust test-unit test-e2e gate mcp mcp-stdio lgtm clean

BIN     ?= ./target/release/edict
PROJECT ?= .
EDICT   ?= .edict
OTEL    ?=

help: ## Show all Make targets and flags
	@printf "\033[1mTargets (make <target> [FLAG=val]):\033[0m\n"
	@grep -E '^[a-zA-Z0-9_-]+:.*?## .*$$' $(MAKEFILE_LIST) | awk 'BEGIN {FS = ":.*?## "}; {printf "  \033[36m%-14s\033[0m %s\n", $$1, $$2}'
	@printf "\n\033[1mFlags:\033[0m\n"
	@printf "  \033[33m%-14s\033[0m \033[90m[%s]\033[0m %s\n" "BIN" "$(BIN)" "Path to compiled edict binary"
	@printf "  \033[33m%-14s\033[0m \033[90m[%s]\033[0m %s\n" "PROJECT" "$(PROJECT)" "Target project directory"
	@printf "  \033[33m%-14s\033[0m \033[90m[%s]\033[0m %s\n" "EDICT" "$(EDICT)" "Edict config directory relative to PROJECT"
	@printf "  \033[33m%-14s\033[0m \033[90m[%s]\033[0m %s\n" "OTEL" "$(if $(OTEL),$(OTEL),unset)" "Optional OTLP/HTTP endpoint (e.g. http://127.0.0.1:4318)"

build: ## Build optimized release binary
	@cargo build --release

check-rust: ## Run cargo clippy (-D warnings) and Rust unit tests
	@cargo clippy --all-targets -- -D warnings
	@cargo test

test-unit: ## Run Rust unit tests only
	@cargo test

test-e2e: build ## Run POSIX shell E2E test suite (isolated temp repos)
	@EDICT_BIN="$(BIN)" sh ./tests/e2e.sh

gate: build ## Run edict dogfooding gate against this repository
	@OTEL_EXPORTER_OTLP_ENDPOINT="$(OTEL)" "$(BIN)" "$(PROJECT)" @ "$(EDICT)"

mcp: build ## Start HTTP MCP server on 127.0.0.1:4200+ (POST /mcp + .edict/mcp/ UI)
	@OTEL_EXPORTER_OTLP_ENDPOINT="$(OTEL)" "$(BIN)" mcp "$(PROJECT)" @ "$(EDICT)"

mcp-stdio: build ## Start stdio JSON-RPC 2.0 MCP server (POST /mcp disabled)
	@OTEL_EXPORTER_OTLP_ENDPOINT="$(OTEL)" "$(BIN)" mcp "$(PROJECT)" @ "$(EDICT)" --stdio

lgtm: ## Launch local Grafana LGTM + Pyroscope stack with provisioned dashboard
	@docker run --rm \
	  -p 3000:3000 -p 4317:4317 -p 4318:4318 -p 4040:4040 \
	  -v "$$PWD/observability/edict-dashboard.json:/otel-lgtm/grafana/conf/provisioning/dashboards/edict.json:ro" \
	  grafana/otel-lgtm

clean: ## Remove Cargo build artifacts and .edict/.cache
	@cargo clean
	@rm -rf .edict/.cache
