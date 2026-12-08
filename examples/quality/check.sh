#!/usr/bin/env sh
set -eu

ROOT="$(git rev-parse --show-toplevel 2>/dev/null || (CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd))"
EDICT_BIN="${EDICT_BIN:-cargo run -q -p edict --}"
MCP_BIN="${MCP_BIN:-cargo run -q -p edict-mcp --}"
BIOME_BIN="${BIOME_BIN:-$ROOT/.cache/bin/biome}"

TARGETS="${*:-edict edict-mcp}"
want() { case " $TARGETS " in *" $1 "*) return 0 ;; *) return 1 ;; esac; }

if want edict; then
  for f in "$ROOT"/crates/edict/src/*.rs "$ROOT"/crates/edict/src/unsafe/*.rs; do
    [ -f "$f" ] || continue
    n="$(wc -l < "$f")"
    if [ "$n" -gt 250 ]; then
      echo "WARN: ${f#"$ROOT"/} is ${n} LOC (warn > 250, hard cap 300)" >&2
    fi
  done

  max_loc="$(wc -l "$ROOT"/crates/edict/src/*.rs "$ROOT"/crates/edict/src/unsafe/*.rs \
    | awk '$2 != "total" && $1 > m { m = $1 } END { print m + 0 }')"
  unsafe_files="$(grep -rlE '\bunsafe\s*(\{|fn|extern|\()' "$ROOT"/crates/edict/src/ | wc -l | tr -d ' ')"

  if cargo fmt -p edict -- --check >/dev/null 2>&1; then fmt_rc=0; else fmt_rc=1; fi
  if cargo clippy -p edict --all-targets --all-features -- -D warnings >/dev/null 2>&1; then clippy_rc=0; else clippy_rc=1; fi
  if cargo rustc -p edict --lib --no-default-features --features csv --crate-type rlib -- --emit=metadata >/dev/null 2>&1; then nostd_rc=0; else nostd_rc=1; fi
  if cargo rustc -p edict --lib --no-default-features --features wasm-host --target wasm32-unknown-unknown --crate-type cdylib -- --emit=metadata >/dev/null 2>&1; then wasm_rc=0; else wasm_rc=1; fi

  if cov_json="$(cargo llvm-cov -p edict --all-features --json --summary-only)"; then
    cov_bps="$(printf '%s' "$cov_json" | jq -r '(.data[0].totals.lines.percent * 100 | floor)')"
  else
    cov_bps=0
  fi

  facts="$(printf 'loc.max,%s\nunsafe.files,%s\nfmt.exit,%s\nclippy.exit,%s\nnostd.exit,%s\nwasm.exit,%s\ncov.lines_bps,%s\n' \
    "$max_loc" "$unsafe_files" "$fmt_rc" "$clippy_rc" "$nostd_rc" "$wasm_rc" "$cov_bps")"

  echo "==> edict (.edict.csv)"
  printf '%s\n' "$facts" | $EDICT_BIN "$ROOT/.edict.csv"
fi

if want edict-mcp; then
  if cargo fmt -p edict-mcp -- --check >/dev/null 2>&1 \
    && (cd "$ROOT/crates/edict-mcp/web" && "$BIOME_BIN" check . >/dev/null 2>&1); then
    mcp_fmt_rc=0
  else
    mcp_fmt_rc=1
  fi
  if cargo clippy -p edict-mcp --all-targets --all-features -- -D warnings >/dev/null 2>&1; then mcp_clippy_rc=0; else mcp_clippy_rc=1; fi
  if cov_json="$(cargo llvm-cov -p edict-mcp --all-features --json --summary-only)"; then
    mcp_cov_bps="$(printf '%s' "$cov_json" | jq -r '(.data[0].totals.lines.percent * 100 | floor)')"
  else
    mcp_cov_bps=0
  fi

  echo "==> edict-mcp (.edict.jsonl)"
  printf '{"method":"check_batch","rules":"%s/.edict.jsonl","facts":{"fmt.exit":"%s","clippy.exit":"%s","cov.lines_bps":"%s"}}\n' \
    "$ROOT" "$mcp_fmt_rc" "$mcp_clippy_rc" "$mcp_cov_bps" | $MCP_BIN
fi
