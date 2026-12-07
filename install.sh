#!/usr/bin/env sh
set -eu

REPO="gunawanwijaya/edict"
VERSION="latest"
INSTALL_DIR="${INSTALL_DIR:-$HOME/.local/bin}"
ARCHIVE_OVERRIDE=""
SHASUMS_OVERRIDE=""

while [ "$#" -gt 0 ]; do
  case "$1" in
    --version) VERSION="$2"; shift 2 ;;
    --dir) INSTALL_DIR="$2"; shift 2 ;;
    --from-archive) ARCHIVE_OVERRIDE="$2"; shift 2 ;;
    --shasums) SHASUMS_OVERRIDE="$2"; shift 2 ;;
    -h|--help)
      printf "Usage: install.sh [--version vX.Y.Z|latest] [--dir ~/.local/bin]\n"
      exit 0
      ;;
    *) echo "[ERROR] Unknown argument: $1" >&2; exit 2 ;;
  esac
done

sha256_file() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | awk '{print $1}'
  else
    shasum -a 256 "$1" | awk '{print $1}'
  fi
}

TMP="$(mktemp -d "${TMPDIR:-/tmp}/edict-install.XXXXXX")"
trap 'rm -rf "$TMP"' EXIT INT TERM

if [ -n "$ARCHIVE_OVERRIDE" ]; then
  ASSET_NAME="$(basename "$ARCHIVE_OVERRIDE")"
  cp "$ARCHIVE_OVERRIDE" "$TMP/$ASSET_NAME"
  cp "$SHASUMS_OVERRIDE" "$TMP/SHA256SUMS"
else
  OS="$(uname -s | tr '[:upper:]' '[:lower:]')"
  ARCH="$(uname -m)"
  case "$OS" in
    linux) OS_TAG="unknown-linux-gnu" ;;
    darwin) OS_TAG="apple-darwin" ;;
    *) echo "[ERROR] Unsupported OS: $OS" >&2; exit 1 ;;
  esac
  case "$ARCH" in
    x86_64|amd64) ARCH_TAG="x86_64" ;;
    aarch64|arm64) ARCH_TAG="aarch64" ;;
    *) echo "[ERROR] Unsupported architecture: $ARCH" >&2; exit 1 ;;
  esac
  ASSET_NAME="edict-${ARCH_TAG}-${OS_TAG}.tar.gz"
  if [ "$VERSION" = "latest" ]; then
    BASE_URL="https://github.com/$REPO/releases/latest/download"
  else
    BASE_URL="https://github.com/$REPO/releases/download/$VERSION"
  fi
  curl -fsSL "$BASE_URL/$ASSET_NAME" -o "$TMP/$ASSET_NAME"
  curl -fsSL "$BASE_URL/SHA256SUMS" -o "$TMP/SHA256SUMS"
fi

EXPECTED="$(awk -v f="$ASSET_NAME" '$2 == f || $2 == "*"f {print $1; exit}' "$TMP/SHA256SUMS")"
[ -n "$EXPECTED" ] || { echo "[ERROR] $ASSET_NAME missing from SHA256SUMS" >&2; exit 1; }
ACTUAL="$(sha256_file "$TMP/$ASSET_NAME")"
[ "$EXPECTED" = "$ACTUAL" ] || { echo "[ERROR] SHA-256 mismatch: expected $EXPECTED, got $ACTUAL" >&2; exit 1; }

# Replace the bottom 6 lines of install.sh (from `mkdir -p "$INSTALL_DIR"` down) with:
mkdir -p "$INSTALL_DIR"
tar -xzf "$TMP/$ASSET_NAME" -C "$TMP"

INSTALLED_MAIN=""
for bin_name in edict edict-mcp; do
  if [ -f "$TMP/$bin_name" ]; then
    install -m 0755 "$TMP/$bin_name" "$INSTALL_DIR/$bin_name"
    echo "[OK] Installed $INSTALL_DIR/$bin_name (sha256: $ACTUAL)"
    INSTALLED_MAIN="$INSTALL_DIR/$bin_name"
  fi
done

[ -n "$INSTALLED_MAIN" ] || { echo "[ERROR] No edict binary found in archive" >&2; exit 1; }
"$INSTALLED_MAIN" --version
"$INSTALLED_MAIN" --help
