#!/usr/bin/env sh
set -eu

ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)"
cd "$ROOT"

FIX_MODE=0
if [ "${1:-}" = "--fix" ] || [ "${1:-}" = "--fix-actions" ]; then
  FIX_MODE=1
fi

TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/exert-freshness.XXXXXX")"
trap 'rm -rf "$TMP_DIR"' EXIT INT TERM

# Resolve latest stable tag + commit SHA via git protocol (zero GitHub REST API 403 limits)
# Usage: resolve_git_latest <owner/repo> <tag_regex> [strip_prefix]
resolve_git_latest() {
  repo="$1"
  tag_re="$2"
  strip_pfx="${3:-}"
  cache_key="$(printf '%s_%s' "$repo" "$tag_re" | tr '/@^$*+?()|[]\\.' '_')"
  cache_file="$TMP_DIR/$cache_key"

  if [ -f "$cache_file" ]; then
    cat "$cache_file"
    return 0
  fi

  refs="$(git ls-remote --tags "https://github.com/$repo.git" 2>/dev/null || true)"
  [ -n "$refs" ] || return 1

  parsed="$(python3 - "$tag_re" "$strip_pfx" "$refs" << 'PY'
import re, sys

tag_re = re.compile(sys.argv[1])
strip_pfx = sys.argv[2]
raw = sys.argv[3]

shas = {}
deref = {}
for line in raw.splitlines():
    parts = line.split()
    if len(parts) != 2 or not parts[1].startswith("refs/tags/"):
        continue
    sha, ref = parts[0], parts[1][len("refs/tags/"):]
    if ref.endswith("^{}"):
        deref[ref[:-3]] = sha
    else:
        shas[ref] = sha

candidates = []
for tag, sha in shas.items():
    m = tag_re.match(tag)
    if not m:
        continue
    ver_str = m.group(1)
    # Exclude pre-releases (-rc, -alpha, -beta, -next, etc.)
    if "-" in ver_str:
        continue
    nums = tuple(int(x) for x in ver_str.split(".") if x.isdigit())
    if not nums:
        continue
    commit_sha = deref.get(tag, sha)
    clean_ver = tag[len(strip_pfx):] if (strip_pfx and tag.startswith(strip_pfx)) else ver_str
    candidates.append((nums, tag, clean_ver, commit_sha))

if not candidates:
    sys.exit(1)

candidates.sort(key=lambda x: x[0])
_, best_tag, best_ver, best_sha = candidates[-1]
print(f"{best_sha} {best_tag} {best_ver}")
PY
)" || return 1

  printf '%s\n' "$parsed" > "$cache_file"
  printf '%s\n' "$parsed"
}

resolve_latest_action() {
  # Matches v7.0.1, v8.0.2, v3.0.5, etc.
  resolve_git_latest "$1" '^v([0-9]+\.[0-9]+\.[0-9]+)$' ""
}

resolve_latest_tool() {
  repo="$1"
  case "$repo" in
    biomejs/biome)
      resolve_git_latest "$repo" '^@biomejs/biome@([0-9]+\.[0-9]+\.[0-9]+)$' "@biomejs/biome@"
      ;;
    grafana/k6)
      # k6 Makefile keeps leading 'v' (e.g. v0.54.0 / v1.x.y)
      out="$(resolve_git_latest "$repo" '^v([0-9]+\.[0-9]+\.[0-9]+)$' "")" || return 1
      # Return tag (with leading v) as the 3rd field
      printf '%s\n' "$out" | awk '{print $1, $2, $2}'
      ;;
    *)
      resolve_git_latest "$repo" '^v([0-9]+\.[0-9]+\.[0-9]+)$' "v"
      ;;
  esac
}

if [ "$FIX_MODE" -eq 1 ]; then
  echo "==> [--fix] Resolving & pinning latest 40-char Action SHAs via git ls-remote..."
  REPOS="$(grep -hoE 'uses:[[:space:]]+[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+@[^[:space:]]+' .github/workflows/*.yml \
    | sed -E 's/uses:[[:space:]]+//; s/@.*//' | sort -u)"
  for repo in $REPOS; do
    resolved="$(resolve_latest_action "$repo")"
    sha="$(printf '%s' "$resolved" | awk '{print $1}')"
    tag="$(printf '%s' "$resolved" | awk '{print $2}')"
    for wf in .github/workflows/*.yml; do
      python3 - "$wf" "$repo" "$sha" "$tag" << 'PY'
import pathlib, re, sys
p = pathlib.Path(sys.argv[1])
repo, sha, tag = sys.argv[2], sys.argv[3], sys.argv[4]
pat = re.compile(rf"(uses:\s+{re.escape(repo)}@)[^\s#]+(\s*#.*)?")
p.write_text(pat.sub(rf"\g<1>{sha} # {tag}", p.read_text(encoding="utf-8")), encoding="utf-8")
PY
    done
    echo "  [PINNED] $repo -> $sha # $tag"
  done

  echo "==> [--fix] Updating cached tool versions in Makefile..."
  ESB_VER="$(resolve_latest_tool "evanw/esbuild" | awk '{print $3}')"
  BIO_VER="$(resolve_latest_tool "biomejs/biome" | awk '{print $3}')"
  K6_LATEST="$(resolve_latest_tool "grafana/k6" | awk '{print $3}')"
  COV_VER="$(resolve_latest_tool "taiki-e/cargo-llvm-cov" | awk '{print $3}')"
  python3 - "$ESB_VER" "$BIO_VER" "$K6_LATEST" "$COV_VER" << 'PY'
import pathlib, re, sys
esb, bio, k6, cov = sys.argv[1:5]
p = pathlib.Path("Makefile")
s = p.read_text(encoding="utf-8")
for var, val in [("ESBUILD_VER", esb), ("BIOME_VER", bio), ("K6_VER", k6), ("LLVM_COV_VER", cov)]:
    if val:
        s = re.sub(rf"^({var}\s*\?=\s*)\S+", rf"\g<1>{val}", s, flags=re.M)
p.write_text(s, encoding="utf-8")
PY

  echo "==> [--fix] Updating stale Cargo.toml versions & Cargo.lock..."
  python3 - << 'PY'
import json, pathlib, re, tomllib, urllib.request

manifests = [pathlib.Path("Cargo.toml"), *sorted(pathlib.Path("crates").glob("*/Cargo.toml"))]
latest_cache = {}

def get_latest(pkg: str) -> str:
    if pkg not in latest_cache:
        req = urllib.request.Request(
            f"https://crates.io/api/v1/crates/{pkg}",
            headers={"User-Agent": "exert-freshness-gate/0.4.0"},
        )
        with urllib.request.urlopen(req, timeout=15) as resp:
            latest_cache[pkg] = json.loads(resp.read().decode("utf-8"))["crate"]["max_stable_version"]
    return latest_cache[pkg]

for m in manifests:
    raw = m.read_text(encoding="utf-8")
    data = tomllib.loads(raw)
    changed = False
    for section in ("dependencies", "dev-dependencies", "build-dependencies"):
        for pkg, spec in data.get(section, {}).items():
            if isinstance(spec, dict) and ("path" in spec or "workspace" in spec):
                continue
            cur = (spec if isinstance(spec, str) else spec.get("version", "")).lstrip("^~=")
            if not cur:
                continue
            latest = get_latest(pkg)
            if not latest.startswith(cur):
                parts = cur.split(".")
                new_ver = ".".join(latest.split(".")[:len(parts)])
                raw, n = re.subn(
                    rf'(^\s*{re.escape(pkg)}\s*=\s*(?:\{{[^}}]*?version\s*=\s*)?")[^"]+(")',
                    rf"\g<1>{new_ver}\g<2>",
                    raw,
                    flags=re.M,
                )
                if n:
                    print(f"  [BUMPED] {m}: {pkg} {cur} -> {new_ver} (latest {latest})")
                    changed = True
    if changed:
        m.write_text(raw, encoding="utf-8")
PY
  cargo update --workspace
  [ -f examples/rust/Cargo.toml ] && (cd examples/rust && cargo update)
fi

FAIL=0

echo "==> [1/3] Checking GitHub Actions 40-char SHA pins & latest releases..."
grep -rnE 'uses:[[:space:]]+[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+@' .github/workflows/*.yml > "$TMP_DIR/actions.txt"

while IFS= read -r line; do
  file_loc="$(printf '%s' "$line" | cut -d: -f1-2)"
  spec="$(printf '%s' "$line" | sed -E 's/.*uses:[[:space:]]+([^[:space:]]+).*/\1/')"
  repo="${spec%@*}"
  pinned="${spec#*@}"

  if ! printf '%s' "$pinned" | grep -qE '^[0-9a-f]{40}$'; then
    echo "[UNPINNED ACTION] $file_loc uses '$spec' (must be a 40-char commit SHA)" >&2
    FAIL=1
    continue
  fi

  if ! resolved="$(resolve_latest_action "$repo")"; then
    echo "[ERROR] Failed to query git tags for $repo" >&2
    FAIL=1
    continue
  fi
  latest_sha="$(printf '%s' "$resolved" | awk '{print $1}')"
  latest_tag="$(printf '%s' "$resolved" | awk '{print $2}')"

  if [ "$pinned" != "$latest_sha" ]; then
    echo "[STALE ACTION] $file_loc: $repo is $pinned, latest $latest_tag is $latest_sha" >&2
    FAIL=1
  else
    echo "  [OK] $file_loc -> $repo @ $latest_tag ($latest_sha)"
  fi
done < "$TMP_DIR/actions.txt"

echo "==> [2/3] Checking cached tool versions in Makefile (ESBUILD_VER, BIOME_VER, K6_VER, LLVM_COV_VER)..."
read_mk_var() {
  awk -F'\\?=[[:space:]]*' "/^$1[[:space:]]*\\?=/{print \$2; exit}" Makefile | tr -d '[:space:]'
}

check_tool() {
  var_name="$1"
  repo="$2"
  cur="$(read_mk_var "$var_name")"
  if [ -z "$cur" ]; then
    echo "[MISSING PIN] $var_name missing from Makefile" >&2
    return 1
  fi
  if ! resolved="$(resolve_latest_tool "$repo")"; then
    echo "[ERROR] Could not resolve git tags for $repo" >&2
    return 1
  fi
  latest="$(printf '%s' "$resolved" | awk '{print $3}')"
  if [ "$cur" != "$latest" ]; then
    echo "[STALE TOOL] Makefile $var_name is '$cur', latest upstream release is '$latest'" >&2
    return 1
  fi
  echo "  [OK] $var_name = $cur"
}

check_tool "ESBUILD_VER"  "evanw/esbuild"          || FAIL=1
check_tool "BIOME_VER"    "biomejs/biome"          || FAIL=1
check_tool "K6_VER"       "grafana/k6"             || FAIL=1
check_tool "LLVM_COV_VER" "taiki-e/cargo-llvm-cov" || FAIL=1

echo "==> [3/3] Checking Cargo dependencies against crates.io..."
LOCK_UPDATES="$(cargo update --workspace --dry-run 2>&1 | grep -E 'Updating .* -> v' || true)"
if [ -n "$LOCK_UPDATES" ]; then
  echo "[STALE CARGO.LOCK] Compatible semver updates available (run 'cargo update'):" >&2
  printf '%s\n' "$LOCK_UPDATES" >&2
  FAIL=1
fi

python3 - << 'PY' || FAIL=1
import json, pathlib, sys, tomllib, urllib.request

manifests = [pathlib.Path("Cargo.toml"), *sorted(pathlib.Path("crates").glob("*/Cargo.toml"))]
deps = {}

for m in manifests:
    data = tomllib.loads(m.read_text(encoding="utf-8"))
    for section in ("dependencies", "dev-dependencies", "build-dependencies"):
        for pkg, spec in data.get(section, {}).items():
            if isinstance(spec, dict) and ("path" in spec or "workspace" in spec):
                continue
            ver = spec if isinstance(spec, str) else spec.get("version", "")
            if ver:
                deps.setdefault(pkg, set()).add((str(m), ver.lstrip("^~=")))
    for pkg, spec in data.get("workspace", {}).get("dependencies", {}).items():
        if isinstance(spec, dict) and "path" in spec:
            continue
        ver = spec if isinstance(spec, str) else spec.get("version", "")
        if ver:
            deps.setdefault(pkg, set()).add((str(m), ver.lstrip("^~=")))

stale = 0
for pkg, usages in sorted(deps.items()):
    req = urllib.request.Request(
        f"https://crates.io/api/v1/crates/{pkg}",
        headers={"User-Agent": "exert-freshness-gate/0.4.0"},
    )
    with urllib.request.urlopen(req, timeout=15) as resp:
        info = json.loads(resp.read().decode("utf-8"))
    latest = info["crate"]["max_stable_version"]
    for manifest, cur in sorted(usages):
        if not latest.startswith(cur):
            print(f"[STALE CRATE] {manifest}: {pkg} = \"{cur}\" -> latest stable is \"{latest}\"", file=sys.stderr)
            stale = 1
        else:
            print(f"  [OK] {manifest}: {pkg} ({cur} matches latest {latest})")

sys.exit(stale)
PY

if [ "$FAIL" -ne 0 ]; then
  echo "[FAIL] Freshness gate failed. Run 'sh .github/scripts/check-freshness.sh --fix' and review changes." >&2
  exit 1
fi

echo "[PASS] All GitHub Actions, cached tools, and Cargo dependencies are on latest releases."
