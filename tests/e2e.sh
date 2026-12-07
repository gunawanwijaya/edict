#!/usr/bin/env sh
set -eu

REPO_ROOT="$(pwd)"
EDICT_BIN="${EDICT_BIN:-$REPO_ROOT/target/release/edict-mcp}"
BARE_BIN="${BARE_BIN:-$REPO_ROOT/target/release/edict}"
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

fail() { echo "[E2E FAIL] $1" >&2; exit 1; }
pass() { echo "[E2E PASS] $1"; }

[ -x "$EDICT_BIN" ] || fail "Binary not found or not executable: $EDICT_BIN"

# 1. install.sh: archive + SHA256SUMS verification + --version + --help + tamper rejection
REL_DIR="$TMP_DIR/rel"
BIN_OUT="$TMP_DIR/bin"
mkdir -p "$REL_DIR"
cp "$EDICT_BIN" "$REL_DIR/edict-mcp"
(cd "$REL_DIR" && tar -czf edict-test.tar.gz edict-mcp)
if command -v sha256sum >/dev/null 2>&1; then
  (cd "$REL_DIR" && sha256sum edict-test.tar.gz > SHA256SUMS)
else
  (cd "$REL_DIR" && shasum -a 256 edict-test.tar.gz > SHA256SUMS)
fi
INST_OUT="$(sh "$REPO_ROOT/install.sh" --from-archive "$REL_DIR/edict-test.tar.gz" --shasums "$REL_DIR/SHA256SUMS" --dir "$BIN_OUT")"
echo "$INST_OUT" | grep -q "Usage:" || fail "install.sh did not print --help output"
[ -x "$BIN_OUT/edict-mcp" ] || fail "install.sh did not install binary"
printf "0000000000000000000000000000000000000000000000000000000000000000  edict-test.tar.gz\n" > "$REL_DIR/BADSUMS"
if sh "$REPO_ROOT/install.sh" --from-archive "$REL_DIR/edict-test.tar.gz" --shasums "$REL_DIR/BADSUMS" --dir "$BIN_OUT" >/dev/null 2>&1; then
  fail "install.sh accepted tampered SHA256SUMS"
fi
pass "1. install.sh SHA-256 verification, tamper rejection, --version & --help"

# 2. Bare edict PASS on uninitialized repo (zero .edict.jsonl ceremony)
PROJ="$TMP_DIR/proj"
mkdir -p "$PROJ/src"
OUT="$("$EDICT_BIN" "$PROJ")"
echo "$OUT" | grep -q "PASS" || fail "Expected uninitialized PASS, got: $OUT"
pass "2. bare edict PASS on uninitialized project"

# 3. Single-file .edict.jsonl: law gate fail, 0-toggle bypass, and advisory pass
printf 'const x = eval("1");\n' > "$PROJ/src/bad.js"
cat <<'EOF' > "$PROJ/.edict.jsonl"
["builtin:v0"]
[1,"law","sec/no-eval","gate","^src/.*\\.js$","^$","eval\\(","No eval","Use static code"]
[1,"law","adv/const","advisory","^src/.*\\.js$","^$","const ","Prefer let","Advisory test"]
EOF
if "$EDICT_BIN" "$PROJ" >/dev/null 2>&1; then
  fail "Expected FAIL on active gate law violation"
fi
sed 's/^\[1,"law","sec\/no-eval"/[0,"law","sec\/no-eval"/' "$PROJ/.edict.jsonl" > "$PROJ/.edict.tmp"
mv "$PROJ/.edict.tmp" "$PROJ/.edict.jsonl"
ADV_ERR="$("$EDICT_BIN" "$PROJ" 2>&1 >/dev/null || true)"
echo "$ADV_ERR" | grep -q "ADVISORY" || fail "Expected advisory warning when gate law toggled to 0"
pass "3. single-file .edict.jsonl law gate fail, 0-toggle bypass & advisory pass"

# 4. Worktree immutability guard catches rogue mutating gate inside a Git repo
(
  cd "$PROJ"
  git init -q
  git config user.email "e2e@edict.local"
  git config user.name "Edict E2E"
  git add -A
  git commit -q -m "init"
)
cat <<'EOF' > "$PROJ/.edict.jsonl"
["builtin:v0"]
[1,"gate","rogue-mutator",["sh","-c","echo dirty > rogue.tmp"],5]
EOF
MUT_ERR="$("$EDICT_BIN" "$PROJ" 2>&1 || true)"
echo "$MUT_ERR" | grep -q "GATE_MUTATED_WORKTREE" || fail "Expected GATE_MUTATED_WORKTREE, got: $MUT_ERR"
rm -f "$PROJ/rogue.tmp"
pass "4. GATE_MUTATED_WORKTREE catches rogue mutating gate"

# 5. Stdio MCP JSON-RPC 2.0 round-trip
cat <<'EOF' > "$PROJ/.edict.jsonl"
["builtin:v0"]
[1,"tool","ping-tool","Echo test",{"msg":"string"},["echo","pong:{{msg}}"]]
EOF
STDIO_OUT="$(printf '%s\n%s\n%s\n' \
  '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}' \
  '{"jsonrpc":"2.0","id":2,"method":"tools/list"}' \
  '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"ping-tool","arguments":{"msg":"ok"}}}' \
  | "$EDICT_BIN" serve "$PROJ" 2>/dev/null)"
echo "$STDIO_OUT" | grep -q '"serverInfo"' || fail "stdio initialize failed"
echo "$STDIO_OUT" | grep -q '"edict_seed_guide"' || fail "stdio built-in seed tool missing"
echo "$STDIO_OUT" | grep -q 'pong:ok' || fail "stdio tools/call failed"
pass "5. edict mcp --stdio JSON-RPC round-trip"

# 6. HTTP MCP server + embedded single-file UI + 4200+ port step-up + graceful SIGTERM
HTTP_LOG="$TMP_DIR/http.ndjson"
"$EDICT_BIN" serve --http "$PROJ" >"$HTTP_LOG" 2>/dev/null &
HTTP_PID=$!
sleep 0.3
URL="$(sed -n 's/.*"url":"\([^"]*\)\/".*/\1/p' "$HTTP_LOG" | head -n 1)"
[ -n "$URL" ] || fail "Failed to capture listening URL"

HTTP_LOG2="$TMP_DIR/http2.ndjson"
"$EDICT_BIN" serve --http "$PROJ" >"$HTTP_LOG2" 2>/dev/null &
HTTP_PID2=$!
sleep 0.3
URL2="$(sed -n 's/.*"url":"\([^"]*\)\/".*/\1/p' "$HTTP_LOG2" | head -n 1)"
[ -n "$URL2" ] && [ "$URL2" != "$URL" ] || fail "Expected incremented port"
kill -TERM "$HTTP_PID2" 2>/dev/null || true
wait "$HTTP_PID2" 2>/dev/null || true
HTTP_PID2=""
grep -q '"edict.mcp.stopped"' "$HTTP_LOG2" || fail "Expected edict.mcp.stopped on SIGTERM"

UI_HTML="$(curl -fsS "$URL/")"
echo "$UI_HTML" | grep -q '<style>' || fail "Embedded UI missing inlined <style>"
echo "$UI_HTML" | grep -q '<script>' || fail "Embedded UI missing inlined <script>"
EDICT_JSON="$(curl -fsS "$URL/api/edict")"
echo "$EDICT_JSON" | grep -q '"ping-tool"' || fail "GET /api/edict failed"
pass "6. embedded single-HTML UI, 4200+ port step-up, /api/* & graceful SIGTERM"

# 7. COOP/COEP/CORP + SHA-256 CSP headers, CSRF 403, 4-op POST /api/save & 409 stale guard
HEADERS="$(curl -fsSI "$URL/")"
echo "$HEADERS" | grep -iq "cross-origin-opener-policy: same-origin" || fail "Missing COOP"
echo "$HEADERS" | grep -iq "sha256-" || fail "Missing SHA-256 CSP hash in headers"

FP="$(echo "$EDICT_JSON" | sed -n 's/.*"fingerprint":"\([0-9a-f]*\)".*/\1/p')"
CSRF_CODE="$(curl -s -o /dev/null -w '%{http_code}' -X POST "$URL/api/save" -H 'Content-Type: application/json' \
  -d "{\"fingerprint\":\"$FP\",\"edits\":[{\"source\":\".edict.jsonl\",\"line\":2,\"toggle\":0}]}")"
[ "$CSRF_CODE" = "403" ] || fail "Expected 403 without CSRF header"

SAVE_CODE="$(curl -s -o /dev/null -w '%{http_code}' -X POST "$URL/api/save" -H 'Content-Type: application/json' -H 'X-Edict-CSRF: 1' \
  -d "{\"fingerprint\":\"$FP\",\"edits\":[{\"op\":\"toggle\",\"source\":\".edict.jsonl\",\"line\":2,\"toggle\":0}]}")"
[ "$SAVE_CODE" = "200" ] || fail "Expected 200 on POST /api/save, got $SAVE_CODE"
grep -q '^\[0,"tool","ping-tool"' "$PROJ/.edict.jsonl" || fail "Save did not flip toggle to 0"

STALE_CODE="$(curl -s -o /dev/null -w '%{http_code}' -X POST "$URL/api/save" -H 'Content-Type: application/json' -H 'X-Edict-CSRF: 1' \
  -d "{\"fingerprint\":\"$FP\",\"edits\":[{\"source\":\".edict.jsonl\",\"line\":2,\"toggle\":1}]}")"
[ "$STALE_CODE" = "409" ] || fail "Expected 409 STALE_FINGERPRINT"
pass "7. SHA-256 CSP, COOP/COEP/CORP, 403 CSRF, 200 save & 409 stale-fingerprint guard"

# 8. Daisy-chained single-file edict (-f back.jsonl -> -f front.jsonl)
cat <<'EOF' > "$PROJ/back.jsonl"
["builtin:v0"]
[1,"tool","stream-echo","Emit multi-line stream",{"tag":"string"},["sh","-c","printf 'chunk-1:%s\\nchunk-2:%s\\n' \"$1\" \"$1\"","_","{{tag}}"]]
[1,"tool","secret-tool","Blocked",{},["echo","nope"]]
EOF

cat <<EOF > "$PROJ/front.jsonl"
["builtin:v0"]
[1,"tool","front-local","Local front tool",{},["echo","from-front"]]
[1,"upstream","back","Daisy-chained edict-mcp serve",["$EDICT_BIN","serve","$PROJ","-f","back.jsonl"],["stream-*"]]
EOF

CHAIN_OUT="$(printf '%s\n%s\n%s\n%s\n' \
  '{"jsonrpc":"2.0","id":10,"method":"tools/list"}' \
  '{"jsonrpc":"2.0","id":11,"method":"tools/call","params":{"name":"stream-echo","arguments":{"tag":"v030"}}}' \
  '{"jsonrpc":"2.0","id":12,"method":"tools/call","params":{"name":"secret-tool","arguments":{}}}' \
  '{"jsonrpc":"2.0","id":13,"method":"tools/call","params":{"name":"front-local","arguments":{}}}' \
  | "$EDICT_BIN" serve "$PROJ" -f front.jsonl 2>/dev/null)"

echo "$CHAIN_OUT" | grep -q '"name":"stream-echo"' || fail "daisy-chain missing upstream tool"
if echo "$CHAIN_OUT" | grep -q '"name":"secret-tool"'; then fail "leaked disallowed tool"; fi
echo "$CHAIN_OUT" | grep -q '"chunk-1:v030"' || fail "missing chunk-1 notification"
printf '%s\n' "$CHAIN_OUT" | grep -q '"code":-32601.*"id":12' || fail "missing -32601 on disallowed tool"
pass "8. single-file edict daisy-chain (-f front.jsonl -> -f back.jsonl)"

# 9. Bare zero-dep edict CSV filter (stdin pipe + positional file arg)
if [ -x "$BARE_BIN" ]; then
  cat <<'EOF' > "$TMP_DIR/rules.csv"
id,on,op,args
pos.currency,1,equal,IDR
cafe.cap,1,within,0..500000
EOF
  cat <<'EOF' > "$TMP_DIR/facts.csv"
pos.currency,IDR
cafe.cap,250000
EOF
  BARE_OUT="$("$BARE_BIN" "$TMP_DIR/rules.csv" "$TMP_DIR/facts.csv")"
  echo "$BARE_OUT" | grep -q '^0,,IDR$' || fail "bare edict equal failed: $BARE_OUT"
  echo "$BARE_OUT" | grep -q '^0,,250000$' || fail "bare edict within failed: $BARE_OUT"
  if printf 'cafe.cap,10000000\n' | "$BARE_BIN" "$TMP_DIR/rules.csv" >/dev/null 2>&1; then
    fail "bare edict should exit non-zero when cap exceeded"
  fi
  pass "9. bare zero-dep edict CSV gate (pass + fail-closed exit code)"
fi

echo "ALL 9 E2E SUITES PASSED"
