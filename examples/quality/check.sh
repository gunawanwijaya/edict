#!/usr/bin/env sh
set -eu

ROOT="$(git rev-parse --show-toplevel 2>/dev/null || (CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd))"
EXERT_BIN="${EXERT_BIN:-cargo run -q -p exert --}"
MCP_BIN="${MCP_BIN:-cargo run -q -p exert-mcp --}"
BIOME_BIN="${BIOME_BIN:-$ROOT/.cache/bin/biome}"
COV_ROOT="$ROOT/.cache/cov"

KEEP_COV_TARGET="${EXERT_KEEP_COV_TARGET:-0}"
SKIP_LINT_IN_COV="${EXERT_SKIP_LINT_IN_COV:-0}"
SKIP_CDP_IN_COV="${EXERT_SKIP_CDP_IN_COV:-0}"

TARGETS="${*:-exert exert-mcp}"
want() { case " $TARGETS " in *" $1 "*) return 0 ;; *) return 1 ;; esac; }

measure_pkg_cov_bps() {
  pkg="$1"
  pkg_dir="$COV_ROOT/$pkg"
  log_file="$pkg_dir/test.log"

  if [ "$KEEP_COV_TARGET" = "1" ]; then
    rm -rf "$pkg_dir/prof" "$log_file"
  else
    rm -rf "$pkg_dir"
  fi
  mkdir -p "$pkg_dir/target" "$pkg_dir/prof"

  set -- -p "$pkg" --all-features --json --summary-only
  if [ "$pkg" = "exert-mcp" ] && [ "$SKIP_CDP_IN_COV" = "1" ]; then
    set -- "$@" -- --skip web_ui_node_test_suite_bridge
  fi

  if cov_json="$(
    CARGO_TARGET_DIR="$pkg_dir/target" \
    LLVM_PROFILE_FILE="$pkg_dir/prof/%p-%m.profraw" \
    cargo llvm-cov "$@" 2>"$log_file"
  )"; then
    awk -v pkg="$pkg" '
      /^[[:space:]]*Running / {
        suite = $2
        sub(/^.*\//, "", suite)
        sub(/\.rs$/, "", suite)
      }
      /^test .* \.\.\. / {
        printf "  [%s] %-14s %s %s\n", pkg, suite, $2,$NF
      }
    ' "$log_file" >&2
    printf '%s' "$cov_json" | jq -r '(.data[0].totals.lines.percent * 100 | floor)'
  else
    cat "$log_file" >&2
    printf '0\n'
  fi

  if [ "$KEEP_COV_TARGET" = "1" ]; then
    rm -rf "$pkg_dir/prof" "$log_file"
  else
    CARGO_TARGET_DIR="$pkg_dir/target" cargo llvm-cov clean >/dev/null 2>&1 || true
    rm -rf "$pkg_dir"
  fi
}

if want exert; then
  for f in "$ROOT"/crates/exert/src/*.rs "$ROOT"/crates/exert/src/unsafe/*.rs; do
    [ -f "$f" ] || continue
    n="$(wc -l < "$f" | tr -d ' ')"
    if [ "$n" -gt 250 ]; then
      echo "WARN: ${f#"$ROOT"/} is ${n} LOC (warn > 250, hard cap 300)" >&2
    fi
  done

  max_loc="$(wc -l "$ROOT"/crates/exert/src/*.rs "$ROOT"/crates/exert/src/unsafe/*.rs \
    | awk '$2 != "total" && $1 > m { m = $1 } END { print m + 0 }')"
  unsafe_files="$(grep -rlE '\bunsafe\s*(\{|fn|extern|\()' "$ROOT"/crates/exert/src/ | wc -l | tr -d ' ')"

  if cargo fmt -p exert -- --check >/dev/null 2>&1; then fmt_rc=0; else fmt_rc=1; fi
  if cargo clippy -p exert --all-targets --all-features -- -D warnings >/dev/null 2>&1; then clippy_rc=0; else clippy_rc=1; fi
  if cargo rustc -p exert --lib --no-default-features --features csv --crate-type rlib -- --emit=metadata >/dev/null 2>&1; then nostd_rc=0; else nostd_rc=1; fi
  if cargo rustc -p exert --lib --no-default-features --features wasm-host --target wasm32-unknown-unknown --crate-type cdylib -- --emit=metadata >/dev/null 2>&1; then wasm_rc=0; else wasm_rc=1; fi

  echo "==> exert (.exert.csv)"
  cov_bps="$(measure_pkg_cov_bps exert)"

  facts="$(printf 'loc.max,%s\nunsafe.files,%s\nfmt.exit,%s\nclippy.exit,%s\nnostd.exit,%s\nwasm.exit,%s\ncov.lines_bps,%s\n' \
    "$max_loc" "$unsafe_files" "$fmt_rc" "$clippy_rc" "$nostd_rc" "$wasm_rc" "$cov_bps")"

  printf '%s\n' "$facts" | $EXERT_BIN "$ROOT/.exert.csv"
fi

if want exert-mcp; then
  mcp_max_bytes=0
  for f in "$ROOT"/crates/exert-mcp/src/*.rs "$ROOT"/crates/exert-mcp/tests/*.rs; do
    [ -f "$f" ] || continue
    b="$(wc -c < "$f" | tr -d ' ')"
    if [ "$b" -gt "$mcp_max_bytes" ]; then
      mcp_max_bytes="$b"
    fi
    if [ "$b" -gt 15360 ]; then
      echo "WARN: ${f#"$ROOT"/} is ${b} B (warn > 15360, hard cap 20480)" >&2
    fi
  done

  if [ "$SKIP_LINT_IN_COV" = "1" ]; then
    mcp_fmt_rc=0
    mcp_clippy_rc=0
  else
    if cargo fmt -p exert-mcp -- --check >/dev/null 2>&1 \
      && "$BIOME_BIN" check --config-path "$ROOT/crates/exert-mcp/web/biome.json" "$ROOT/crates/exert-mcp/web" >/dev/null 2>&1; then
      mcp_fmt_rc=0
    else
      mcp_fmt_rc=1
    fi
    if cargo clippy -p exert-mcp --all-targets --all-features -- -D warnings >/dev/null 2>&1; then mcp_clippy_rc=0; else mcp_clippy_rc=1; fi
  fi

  echo "==> exert-mcp (.exert.jsonl)"
  mcp_cov_bps="$(measure_pkg_cov_bps exert-mcp)"

  mcp_facts="$(printf 'bytes.max,%s\nfmt.exit,%s\nclippy.exit,%s\ncov.lines_bps,%s\n' \
    "$mcp_max_bytes" "$mcp_fmt_rc" "$mcp_clippy_rc" "$mcp_cov_bps")"

  printf '%s\n' "$mcp_facts" | $MCP_BIN "$ROOT/.exert-mcp.jsonl" --ci
fi
