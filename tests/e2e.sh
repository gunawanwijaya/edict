#!/usr/bin/env sh
set -eu

REPO_ROOT="$(pwd)"
EDICT_BIN="${EDICT_BIN:-$REPO_ROOT/target/release/edict}"
TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/edict-e2e.XXXXXX")"
HTTP_PID=""

cleanup() {
  if [ -n "$HTTP_PID" ]; then
    kill "$HTTP_PID" 2>/dev/null || true
    wait "$HTTP_PID" 2>/dev/null || true
  fi
  rm -rf "$TMP_DIR"
}
trap cleanup EXIT INT TERM

fail() {
  echo "[E2E FAIL] $1" >&2
  exit 1
}

pass() {
  echo "[E2E PASS] $1"
}

[ -x "$EDICT_BIN" ] || fail "Binary not found or not executable: $EDICT_BIN"

# 1. Non-destructive install.sh bootstrap + idempotent warning on second run
PROJ="$TMP_DIR/proj"
mkdir -p "$PROJ/src"
(cd "$PROJ" && sh "$REPO_ROOT/install.sh" --use "file://$REPO_ROOT/schemas/v0.json" >/dev/null)
[ -f "$PROJ/.edict/schema.json" ] || fail "install.sh did not create schema.json"
[ -f "$PROJ/.edict/data.jsonl" ] || fail "install.sh did not create data.jsonl"
SECOND_OUT="$(cd "$PROJ" && sh "$REPO_ROOT/install.sh" --use "file://$REPO_ROOT/schemas/v0.json")"
echo "$SECOND_OUT" | grep -q "already exists" || fail "install.sh did not warn on existing files"
pass "1. install.sh non-destructive bootstrap & warning"

# 2. Bare edict PASS on clean repo
OUT="$("$EDICT_BIN" "$PROJ" @ .edict)"
echo "$OUT" | grep -q "PASS" || fail "Expected PASS on clean project, got: $OUT"
pass "2. bare edict PASS on clean project"

# 3. Law gate blocks violation, toggle 0 disables it, advisory warns without failing
printf 'const x = eval("1");\n' > "$PROJ/src/bad.js"
cat <<'EOF' > "$PROJ/.edict/data.jsonl"
["./schema.json"]
[1,"law","sec/no-eval","gate","^src/.*\\.js$","^$","eval\\(","No eval","Use static code"]
[1,"law","adv/const","advisory","^src/.*\\.js$","^$","const ","Prefer let","Advisory test"]
EOF
if "$EDICT_BIN" "$PROJ" @ .edict >/dev/null 2>&1; then
  fail "Expected FAIL on active gate law violation"
fi
sed 's/^\[1,"law","sec\/no-eval"/[0,"law","sec\/no-eval"/' "$PROJ/.edict/data.jsonl" > "$PROJ/.edict/data.tmp"
mv "$PROJ/.edict/data.tmp" "$PROJ/.edict/data.jsonl"
ADV_ERR="$("$EDICT_BIN" "$PROJ" @ .edict 2>&1 >/dev/null || true)"
echo "$ADV_ERR" | grep -q "ADVISORY" || fail "Expected advisory warning when gate law toggled to 0"
pass "3. law gate fail, 0-toggle bypass, and advisory pass"

# 4. Worktree immutability guard catches rogue mutating gate inside a Git repo
(
  cd "$PROJ"
  git init -q
  git config user.email "e2e@edict.local"
  git config user.name "Edict E2E"
  git add -A
  git commit -q -m "init"
)
cat <<'EOF' > "$PROJ/.edict/data.jsonl"
["./schema.json"]
[1,"gate","rogue-mutator",["sh","-c","echo dirty > rogue.tmp"],5]
EOF
MUT_ERR="$("$EDICT_BIN" "$PROJ" @ .edict 2>&1 || true)"
echo "$MUT_ERR" | grep -q "GATE_MUTATED_WORKTREE" || fail "Expected GATE_MUTATED_WORKTREE, got: $MUT_ERR"
rm -f "$PROJ/rogue.tmp"
pass "4. GATE_MUTATED_WORKTREE catches rogue mutating gate"

# 5. Stdio MCP JSON-RPC 2.0 round-trip (initialize, tools/list, tools/call)
cat <<'EOF' > "$PROJ/.edict/data.jsonl"
["./schema.json"]
[1,"tool","ping-tool","Echo test",{"msg":"string"},["echo","pong:{{msg}}"]]
EOF
STDIO_OUT="$(printf '%s\n%s\n%s\n' \
  '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}' \
  '{"jsonrpc":"2.0","id":2,"method":"tools/list"}' \
  '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"ping-tool","arguments":{"msg":"ok"}}}' \
  | "$EDICT_BIN" mcp "$PROJ" @ .edict --stdio 2>/dev/null)"
echo "$STDIO_OUT" | grep -q '"serverInfo"' || fail "stdio initialize failed"
echo "$STDIO_OUT" | grep -q '"ping-tool"' || fail "stdio tools/list failed"
echo "$STDIO_OUT" | grep -q 'pong:ok' || fail "stdio tools/call failed"
pass "5. edict mcp --stdio JSON-RPC round-trip"

# 6. HTTP MCP server (GET /api/meta, GET /api/edict, POST /mcp + NDJSON stdout)
HTTP_LOG="$TMP_DIR/http.ndjson"
HTTP_ERR="$TMP_DIR/http.err"
"$EDICT_BIN" mcp "$PROJ" @ .edict >"$HTTP_LOG" 2>"$HTTP_ERR" &
HTTP_PID=$!
sleep 0.4
URL="$(sed -n 's/.*http:\/\/\([^/]*\)\/.*/http:\/\/\1/p' "$HTTP_ERR" | head -n 1)"
[ -n "$URL" ] || fail "Failed to capture HTTP server URL from stderr: $(cat "$HTTP_ERR")"
curl -fsS "$URL/api/meta" | grep -q '"mcp_http":true' || fail "GET /api/meta failed"
curl -fsS "$URL/api/edict" | grep -q '"ping-tool"' || fail "GET /api/edict failed"
POST_OUT="$(curl -fsS -X POST "$URL/mcp" -d '{"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"ping-tool","arguments":{"msg":"http"}}}')"
echo "$POST_OUT" | grep -q 'pong:http' || fail "POST /mcp failed: $POST_OUT"
grep -q 'pong:http' "$HTTP_LOG" || fail "Expected POST /mcp NDJSON echoed to stdout"
pass "6. edict mcp HTTP /api/meta, /api/edict & POST /mcp + NDJSON stdout"

echo "ALL 6 E2E SUITES PASSED"
