#!/usr/bin/env sh
set -eu

REPO_ROOT="$(pwd)"
EDICT_BIN="${EDICT_BIN:-$REPO_ROOT/target/release/edict}"
case "$EDICT_BIN" in
  /*) ;;
  *) EDICT_BIN="$REPO_ROOT/$EDICT_BIN" ;;
esac
TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/edict-e2e.XXXXXX")"
HTTP_PID=""
HTTP_PID2=""

cleanup() {
  for pid in $HTTP_PID $HTTP_PID2; do
    if [ -n "$pid" ]; then
      kill "$pid" 2>/dev/null || true
      wait "$pid" 2>/dev/null || true
    fi
  done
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

# 1. Non-destructive install.sh bootstrap (schema + data.jsonl + starter .edict/mcp/ UI) & warning on second run
PROJ="$TMP_DIR/proj"
mkdir -p "$PROJ/src"
(cd "$PROJ" && sh "$REPO_ROOT/install.sh" --use "file://$REPO_ROOT/schemas/v0.json" >/dev/null)
[ -f "$PROJ/.edict/schema.json" ] || fail "install.sh did not create schema.json"
[ -f "$PROJ/.edict/data.jsonl" ] || fail "install.sh did not create data.jsonl"
[ -f "$PROJ/.edict/mcp/index.html" ] || fail "install.sh did not bootstrap .edict/mcp/index.html"
SECOND_OUT="$(cd "$PROJ" && sh "$REPO_ROOT/install.sh" --use "file://$REPO_ROOT/schemas/v0.json")"
echo "$SECOND_OUT" | grep -q "already exists" || fail "install.sh did not warn on existing files"
pass "1. install.sh non-destructive bootstrap (schema, data.jsonl, .edict/mcp/) & warning"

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

# 6. HTTP MCP server: NDJSON listening event, sequential port step-up (4200 -> 4201+), POST /mcp & graceful SIGTERM
HTTP_LOG="$TMP_DIR/http.ndjson"
HTTP_ERR="$TMP_DIR/http.err"
"$EDICT_BIN" mcp "$PROJ" @ .edict >"$HTTP_LOG" 2>"$HTTP_ERR" &
HTTP_PID=$!
sleep 0.3

URL="$(sed -n 's/.*"url":"\([^"]*\)\/".*/\1/p' "$HTTP_LOG" | head -n 1)"
[ -n "$URL" ] || fail "Failed to capture NDJSON listening URL from stdout: $(cat "$HTTP_LOG") $(cat "$HTTP_ERR")"

HTTP_LOG2="$TMP_DIR/http2.ndjson"
"$EDICT_BIN" mcp "$PROJ" @ .edict >"$HTTP_LOG2" 2>/dev/null &
HTTP_PID2=$!
sleep 0.3
URL2="$(sed -n 's/.*"url":"\([^"]*\)\/".*/\1/p' "$HTTP_LOG2" | head -n 1)"
[ -n "$URL2" ] && [ "$URL2" != "$URL" ] || fail "Expected second MCP server on incremented port, got URL1=$URL URL2=$URL2"
kill -TERM "$HTTP_PID2" 2>/dev/null || true
wait "$HTTP_PID2" 2>/dev/null || true
HTTP_PID2=""
grep -q '"edict.mcp.stopped"' "$HTTP_LOG2" || fail "Expected graceful edict.mcp.stopped NDJSON event on SIGTERM"

curl -fsS "$URL/api/meta" | grep -q '"mcp_http":true' || fail "GET /api/meta failed"
EDICT_JSON="$(curl -fsS "$URL/api/edict")"
echo "$EDICT_JSON" | grep -q '"ping-tool"' || fail "GET /api/edict failed"
POST_OUT="$(curl -fsS -X POST "$URL/mcp" -d '{"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"ping-tool","arguments":{"msg":"http"}}}')"
echo "$POST_OUT" | grep -q 'pong:http' || fail "POST /mcp failed: $POST_OUT"
grep -q 'pong:http' "$HTTP_LOG" || fail "Expected POST /mcp NDJSON echoed to stdout"
pass "6. edict mcp HTTP NDJSON lifecycle, 4200+ port step-up, /api/* & graceful SIGTERM"

# 7. Security headers (COOP/COEP/CORP/CSP), CSRF 403 guard, atomic POST /api/save & 409 stale-fingerprint guard
HEADERS="$(curl -fsSI "$URL/")"
echo "$HEADERS" | grep -iq "cross-origin-opener-policy: same-origin" || fail "Missing COOP header"
echo "$HEADERS" | grep -iq "cross-origin-embedder-policy: require-corp" || fail "Missing COEP header"
echo "$HEADERS" | grep -iq "cross-origin-resource-policy: same-origin" || fail "Missing CORP header"

FP="$(echo "$EDICT_JSON" | sed -n 's/.*"fingerprint":"\([0-9a-f]*\)".*/\1/p')"
[ -n "$FP" ] || fail "Missing fingerprint in /api/edict: $EDICT_JSON"

CSRF_CODE="$(curl -s -o /dev/null -w '%{http_code}' -X POST "$URL/api/save" \
  -H 'Content-Type: application/json' \
  -d "{\"fingerprint\":\"$FP\",\"edits\":[{\"source\":\"data.jsonl\",\"line\":2,\"toggle\":0}]}")"
[ "$CSRF_CODE" = "403" ] || fail "Expected 403 without X-Edict-CSRF header, got $CSRF_CODE"

SAVE_CODE="$(curl -s -o /dev/null -w '%{http_code}' -X POST "$URL/api/save" \
  -H 'Content-Type: application/json' \
  -H 'X-Edict-CSRF: 1' \
  -d "{\"fingerprint\":\"$FP\",\"edits\":[{\"source\":\"data.jsonl\",\"line\":2,\"toggle\":0}]}")"
[ "$SAVE_CODE" = "200" ] || fail "Expected 200 on valid POST /api/save, got $SAVE_CODE"
grep -q '^\[0,"tool","ping-tool"' "$PROJ/.edict/data.jsonl" || fail "POST /api/save did not flip line 2 toggle to 0"

STALE_CODE="$(curl -s -o /dev/null -w '%{http_code}' -X POST "$URL/api/save" \
  -H 'Content-Type: application/json' \
  -H 'X-Edict-CSRF: 1' \
  -d "{\"fingerprint\":\"$FP\",\"edits\":[{\"source\":\"data.jsonl\",\"line\":2,\"toggle\":1}]}")"
[ "$STALE_CODE" = "409" ] || fail "Expected 409 STALE_FINGERPRINT on replayed fingerprint, got $STALE_CODE"
pass "7. COOP/COEP/CORP headers, 403 CSRF guard, 200 surgical save & 409 stale-fingerprint guard"

# 8. Daisy-chained edict (.edict-front -> .edict-back --stdio): streaming notifications, allowlist & ID remap
mkdir -p "$PROJ/.edict-back" "$PROJ/.edict-front"
cp "$PROJ/.edict/schema.json" "$PROJ/.edict-back/schema.json"
cp "$PROJ/.edict/schema.json" "$PROJ/.edict-front/schema.json"

cat <<'EOF' > "$PROJ/.edict-back/data.jsonl"
["./schema.json"]
[1,"tool","stream-echo","Emit multi-line stream",{"tag":"string"},["sh","-c","printf 'chunk-1:%s\\nchunk-2:%s\\n' \"$1\" \"$1\"","_", "{{tag}}"]]
[1,"tool","secret-tool","Blocked by front allowlist",{},["echo","should-not-expose"]]
EOF

cat <<EOF > "$PROJ/.edict-front/data.jsonl"
["./schema.json"]
[1,"tool","front-local","Local front tool",{},["echo","from-front"]]
[1,"upstream","back","Daisy-chained edict --stdio",["$EDICT_BIN","mcp","$PROJ","@",".edict-back","--stdio"],["stream-*"]]
EOF

CHAIN_OUT="$(printf '%s\n%s\n%s\n%s\n' \
  '{"jsonrpc":"2.0","id":10,"method":"tools/list"}' \
  '{"jsonrpc":"2.0","id":11,"method":"tools/call","params":{"name":"stream-echo","arguments":{"tag":"v020"}}}' \
  '{"jsonrpc":"2.0","id":12,"method":"tools/call","params":{"name":"secret-tool","arguments":{}}}' \
  '{"jsonrpc":"2.0","id":13,"method":"tools/call","params":{"name":"front-local","arguments":{}}}' \
  | "$EDICT_BIN" mcp "$PROJ" @ .edict-front --stdio 2>/dev/null)"

echo "$CHAIN_OUT" | grep -q '"name":"front-local"' || fail "daisy-chain missing local tool: $CHAIN_OUT"
echo "$CHAIN_OUT" | grep -q '"name":"stream-echo"' || fail "daisy-chain missing proxied upstream tool: $CHAIN_OUT"
if echo "$CHAIN_OUT" | grep -q '"name":"secret-tool"'; then
  fail "daisy-chain leaked disallowed upstream tool: $CHAIN_OUT"
fi
echo "$CHAIN_OUT" | grep -q '"method":"notifications/message".*"chunk-1:v020"' || fail "daisy-chain did not relay notification chunk-1: $CHAIN_OUT"
echo "$CHAIN_OUT" | grep -q '"method":"notifications/message".*"chunk-2:v020"' || fail "daisy-chain did not relay notification chunk-2: $CHAIN_OUT"
echo "$CHAIN_OUT" | grep -q '"id":11.*"chunk-1:v020' || fail "daisy-chain did not remap id=11 response: $CHAIN_OUT"
printf '%s\n' "$CHAIN_OUT" | grep -q '"code":-32601.*"id":12' || fail "daisy-chain did not reject disallowed tool with -32601: $CHAIN_OUT"
echo "$CHAIN_OUT" | grep -q '"id":13.*from-front' || fail "daisy-chain local tool failed: $CHAIN_OUT"
pass "8. edict -> edict daisy-chain: live notifications/message relay, allowlist & ID remap"

echo "ALL 8 E2E SUITES PASSED"
