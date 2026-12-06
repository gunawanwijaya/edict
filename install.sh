#!/usr/bin/env sh
set -eu

SCHEMA_URL="https://raw.githubusercontent.com/gunawanwijaya/edict/main/schemas/v0.json"
EDICT_DIR=".edict"

while [ "$#" -gt 0 ]; do
  case "$1" in
    --use) SCHEMA_URL="$2"; shift 2 ;;
    --dir) EDICT_DIR="$2"; shift 2 ;;
    *) echo "[ERROR] Unknown argument: $1" >&2; exit 2 ;;
  esac
done

if [ -e "$EDICT_DIR" ] && [ ! -d "$EDICT_DIR" ]; then
  echo "[ERROR] $EDICT_DIR exists and is not a directory" >&2
  exit 1
fi

mkdir -p "$EDICT_DIR/mcp" "$EDICT_DIR/.cache"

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
