#!/usr/bin/env sh
set -eu

SCHEMA_URL="https://raw.githubusercontent.com/gunawanwijaya/edict/main/schemas/v0.json"
UI_BASE=""
EDICT_DIR=".edict"

while [ "$#" -gt 0 ]; do
  case "$1" in
    --use) SCHEMA_URL="$2"; shift 2 ;;
    --ui-base) UI_BASE="$2"; shift 2 ;;
    --dir) EDICT_DIR="$2"; shift 2 ;;
    *) echo "[ERROR] Unknown argument: $1" >&2; exit 2 ;;
  esac
done

if [ -z "$UI_BASE" ]; then
  UI_BASE="${SCHEMA_URL%/schemas/*}/.edict/mcp"
fi

if [ -e "$EDICT_DIR" ] && [ ! -d "$EDICT_DIR" ]; then
  echo "[ERROR] $EDICT_DIR exists and is not a directory" >&2
  exit 1
fi

mkdir -p "$EDICT_DIR/mcp/css" "$EDICT_DIR/mcp/js" "$EDICT_DIR/.cache"

if [ -e "$EDICT_DIR/schema.json" ]; then
  echo "[WARN] $EDICT_DIR/schema.json already exists — skipping (remove manually to reset)"
else
  curl -fsSL "$SCHEMA_URL" -o "$EDICT_DIR/schema.json"
  echo "[OK] Downloaded $EDICT_DIR/schema.json"
fi

if [ -e "$EDICT_DIR/data.jsonl" ]; then
  echo "[WARN] $EDICT_DIR/data.jsonl already exists — skipping (remove manually to reset)"
else
  printf '["./schema.json"]\n[1,"tool","verify","Run all active laws, ratchets, and gates",{},["edict"]]\n' > "$EDICT_DIR/data.jsonl"
  echo "[OK] Initialized $EDICT_DIR/data.jsonl"
fi

if [ -e "$EDICT_DIR/mcp/index.html" ]; then
  echo "[WARN] $EDICT_DIR/mcp/index.html already exists — skipping UI bootstrap"
else
  for rel in \
    index.html \
    templates.html \
    index.js \
    css/controls.css \
    css/layout.css \
    css/panels.css \
    css/tokens.css \
    js/api.js \
    js/diff.js \
    js/dom.js \
    js/rum.js \
    js/state.js \
    js/views.js
  do
    curl -fsSL "$UI_BASE/$rel" -o "$EDICT_DIR/mcp/$rel"
  done
  echo "[OK] Bootstrapped $EDICT_DIR/mcp/ workbench"
fi
