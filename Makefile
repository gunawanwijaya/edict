.DEFAULT_GOAL := help
.PHONY: help build check-rust coverage test-unit test-e2e gate mcp mcp-stdio lgtm load clean

BIN     ?= ./target/release/edict
PROJECT ?= .
EDICT   ?= .edict
OTEL    ?= http://127.0.0.1:4318

help: ## Show all Make targets and flags
	@printf "\033[1mTargets (make <target> [FLAG=val]):\033[0m\n"
	@grep -E '^[a-zA-Z0-9_-]+:.*?## .*$$' $(MAKEFILE_LIST) | awk 'BEGIN {FS = ":.*?## "}; {printf "  \033[36m%-14s\033[0m %s\n", $$1, $$2}'
	@printf "\n\033[1mFlags:\033[0m\n"
	@printf "  \033[33m%-14s\033[0m \033[90m[%s]\033[0m %s\n" "BIN" "$(BIN)" "Path to compiled edict binary"
	@printf "  \033[33m%-14s\033[0m \033[90m[%s]\033[0m %s\n" "PROJECT" "$(PROJECT)" "Target project directory"
	@printf "  \033[33m%-14s\033[0m \033[90m[%s]\033[0m %s\n" "EDICT" "$(EDICT)" "Edict config directory relative to PROJECT"
	@printf "  \033[33m%-14s\033[0m \033[90m[%s]\033[0m %s\n" "OTEL" "$(if $(OTEL),$(OTEL),disabled)" "OTLP/HTTP endpoint (pass OTEL= to disable)"

build: ## Build optimized release binary
	@cargo build --release

check-rust: ## Run cargo clippy (-D warnings) and Rust unit tests
	@OTEL_EXPORTER_OTLP_ENDPOINT="" cargo clippy --all-targets -- -D warnings
	@OTEL_EXPORTER_OTLP_ENDPOINT="" cargo test

coverage: ## Merge unit + E2E coverage, update README badge, enforce >= 90% lines
	@set -eu; \
	REPORT="$$(OTEL_EXPORTER_OTLP_ENDPOINT="" cargo llvm-cov --summary-only -- --include-ignored)"; \
	printf '%s\n' "$$REPORT"; \
	PCT="$$(printf '%s\n' "$$REPORT" | awk '/^TOTAL / { gsub(/%/, "", $$10); print $$10 }')"; \
	COLOR="$$(awk -v p="$$PCT" 'BEGIN { if (p+0 >= 90) print "brightgreen"; else if (p+0 >= 80) print "yellow"; else print "red" }')"; \
	sed -i.bak -E "s|\[!\[Coverage\]\(https://img\.shields\.io/badge/coverage-[^)]*\)\]|[![Coverage](https://img.shields.io/badge/coverage-$${PCT}%25-$${COLOR})]|" README.md && rm -f README.md.bak; \
	printf '[coverage] README.md badge updated -> %s%% (%s)\n' "$$PCT" "$$COLOR"; \
	awk -v p="$$PCT" 'BEGIN { exit (p+0 >= 95 ? 0 : 1) }'

hooks: ## Activate versioned .githooks/ (pre-commit + pre-push)
	@chmod +x .githooks/pre-commit .githooks/pre-push
	@git config core.hooksPath .githooks
	@echo "[hooks] core.hooksPath -> .githooks (active)"

test-unit: ## Run Rust unit tests only
	@OTEL_EXPORTER_OTLP_ENDPOINT="" cargo test

test-e2e: build ## Run POSIX shell E2E test suite (isolated temp repos)
	@OTEL_EXPORTER_OTLP_ENDPOINT="" EDICT_BIN="$(BIN)" sh ./tests/e2e.sh

gate: build ## Run edict dogfooding gate against this repository (OTEL on by default)
	@OTEL_EXPORTER_OTLP_ENDPOINT="$(OTEL)" "$(BIN)" "$(PROJECT)" @ "$(EDICT)"

mcp: build ## Start HTTP MCP server on 127.0.0.1:4200+ (OTEL on by default)
	@OTEL_EXPORTER_OTLP_ENDPOINT="$(OTEL)" "$(BIN)" mcp "$(PROJECT)" @ "$(EDICT)"

mcp-stdio: build ## Start stdio JSON-RPC 2.0 MCP server (OTEL on by default)
	@OTEL_EXPORTER_OTLP_ENDPOINT="$(OTEL)" "$(BIN)" mcp "$(PROJECT)" @ "$(EDICT)" --stdio

lgtm: ## Launch local Grafana LGTM + Pyroscope + Prometheus stack
	@docker run --rm \
	  -p 3000:3000 -p 4317:4317 -p 4318:4318 -p 4040:4040 -p 9090:9090 \
	  -e GF_AUTH_ANONYMOUS_ENABLED=true \
	  -e GF_AUTH_ANONYMOUS_ORG_ROLE=Admin \
	  -e GF_DASHBOARDS_DEFAULT_HOME_DASHBOARD_PATH=/otel-lgtm/grafana/conf/provisioning/dashboards/edict/edict-dashboard.json \
	  -v "$$PWD/observability/dashboards.yaml:/otel-lgtm/grafana/conf/provisioning/dashboards/edict.yaml:ro" \
	  -v "$$PWD/observability/edict-dashboard.json:/otel-lgtm/grafana/conf/provisioning/dashboards/edict/edict-dashboard.json:ro" \
	  grafana/otel-lgtm

load: ## Run k6 load test against 127.0.0.1:4200 and push metrics to Prometheus :9090
	@if command -v k6 >/dev/null 2>&1; then \
	  K6_PROMETHEUS_RW_SERVER_URL=http://127.0.0.1:9090/api/v1/write \
	  K6_PROMETHEUS_RW_TREND_STATS="p(95),avg" \
	  k6 run -o experimental-prometheus-rw tests/load.js; \
	else \
	  docker run --rm --add-host=host.docker.internal:host-gateway \
	    -e EDICT_URL=http://host.docker.internal:4200 \
	    -e K6_PROMETHEUS_RW_SERVER_URL=http://host.docker.internal:9090/api/v1/write \
	    -e K6_PROMETHEUS_RW_TREND_STATS="p(95),avg" \
	    -v "$$PWD/tests/load.js:/load.js:ro" \
	    grafana/k6 run -o experimental-prometheus-rw /load.js; \
	fi

clean: ## Remove Cargo build artifacts and .edict/.cache
	@cargo clean
	@rm -rf .edict/.cache
