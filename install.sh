#!/bin/sh
# Installer for opensecond-memory on macOS and Linux.
#
# Usage:
#   curl -fsSL https://raw.githubusercontent.com/opensecond/memory/main/install.sh | sh
#
# Environment variables:
#   OPENSECOND_MEMORY_VERSION      Release version/tag to install (default: latest release)
#   OPENSECOND_MEMORY_INSTALL_DIR  Destination directory (default: $HOME/.local/bin)
#   OPENSECOND_MEMORY_BASE_URL     Override release download base URL (optional)
set -eu

REPO="opensecond/memory"
BIN_NAME="opensecond-memory"
BASE_URL="${OPENSECOND_MEMORY_BASE_URL:-https://github.com/${REPO}/releases/download}"
INSTALL_DIR="${OPENSECOND_MEMORY_INSTALL_DIR:-${HOME}/.local/bin}"
REQUESTED_VERSION="${OPENSECOND_MEMORY_VERSION:-}"

say() {
  printf '%s\n' "$*"
}

fail() {
  printf 'install.sh: error: %s\n' "$*" >&2
  exit 1
}

detect_target() {
  os="$(uname -s)"
  arch="$(uname -m)"

  case "$os" in
    Darwin)
      case "$arch" in
        arm64 | aarch64)
          printf '%s\n' "aarch64-apple-darwin"
          ;;
        x86_64 | amd64)
          if [ "$(sysctl -n sysctl.proc_translated 2>/dev/null || echo 0)" = "1" ]; then
            printf '%s\n' "aarch64-apple-darwin"
          else
            printf '%s\n' "x86_64-apple-darwin"
          fi
          ;;
        *)
          fail "unsupported macOS architecture: ${arch}"
          ;;
      esac
      ;;
    Linux)
      case "$arch" in
        x86_64 | amd64)
          printf '%s\n' "x86_64-unknown-linux-gnu"
          ;;
        arm64 | aarch64)
          printf '%s\n' "aarch64-unknown-linux-gnu"
          ;;
        *)
          fail "unsupported Linux architecture: ${arch}"
          ;;
      esac
      ;;
    *)
      fail "unsupported operating system: ${os} (on Windows, use install.ps1)"
      ;;
  esac
}

fetch_to() {
  url="$1"
  out="$2"
  if command -v curl >/dev/null 2>&1; then
    curl -fsSL --retry 3 -o "$out" "$url"
  elif command -v wget >/dev/null 2>&1; then
    wget -q -O "$out" "$url"
  else
    fail "curl or wget is required to download ${BIN_NAME}"
  fi
}

compute_sha256() {
  file="$1"
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$file" | awk '{ print tolower($1) }'
  elif command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$file" | awk '{ print tolower($1) }'
  elif command -v openssl >/dev/null 2>&1; then
    openssl dgst -sha256 "$file" | awk '{ print tolower($NF) }'
  else
    fail "sha256sum, shasum, or openssl is required to verify checksums"
  fi
}

resolve_latest_tag() {
  tmp_dir="$1"
  tag=""

  if command -v curl >/dev/null 2>&1; then
    effective_url="$(curl -fsSLI --retry 3 -o /dev/null -w '%{url_effective}' "https://github.com/${REPO}/releases/latest" 2>/dev/null || true)"
    case "$effective_url" in
      */releases/tag/*)
        tag="${effective_url##*/releases/tag/}"
        ;;
    esac
  fi

  if [ -z "$tag" ]; then
    fetch_to "https://api.github.com/repos/${REPO}/releases/latest" "${tmp_dir}/latest.json" ||
      fail "could not determine latest release; set OPENSECOND_MEMORY_VERSION"
    tag="$(grep -o '"tag_name":[[:space:]]*"[^"]*"' "${tmp_dir}/latest.json" | head -n 1 | sed 's/.*"\([^"]*\)"$/\1/')"
  fi

  [ -n "$tag" ] || fail "could not determine latest release tag; set OPENSECOND_MEMORY_VERSION"
  printf '%s\n' "$tag"
}

normalize_tag() {
  raw="$1"
  trimmed="${raw#v}"
  [ -n "$trimmed" ] || fail "invalid empty version"
  case "$trimmed" in
    *[!0-9A-Za-z.+-]*)
      fail "invalid version format: ${raw}"
      ;;
  esac
  printf 'v%s\n' "$trimmed"
}

target="$(detect_target)"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT INT TERM

if [ -n "$REQUESTED_VERSION" ]; then
  tag="$(normalize_tag "$REQUESTED_VERSION")"
else
  tag="$(resolve_latest_tag "$tmp")"
  tag="$(normalize_tag "$tag")"
fi

stem="${BIN_NAME}-${tag}-${target}"
archive="${stem}.tar.gz"
release_url="${BASE_URL%/}/${tag}"

say "Downloading ${BIN_NAME} ${tag} (${target})..."
fetch_to "${release_url}/SHA256SUMS.txt" "${tmp}/SHA256SUMS.txt" ||
  fail "failed to download ${release_url}/SHA256SUMS.txt"

expected_sha="$(awk -v f="$archive" '
  {
    name = $2
    sub(/^\*/, "", name)
    if (name == f) {
      print tolower($1)
      exit
    }
  }
' "${tmp}/SHA256SUMS.txt")"

[ -n "$expected_sha" ] || fail "checksum for ${archive} not found in SHA256SUMS.txt"

fetch_to "${release_url}/${archive}" "${tmp}/${archive}" ||
  fail "failed to download ${release_url}/${archive}"

actual_sha="$(compute_sha256 "${tmp}/${archive}")"
if [ "$actual_sha" != "$expected_sha" ]; then
  fail "SHA-256 mismatch for ${archive}: expected ${expected_sha}, got ${actual_sha}"
fi

mkdir -p "${tmp}/extract"
tar -xzf "${tmp}/${archive}" -C "${tmp}/extract"

if [ -f "${tmp}/extract/${stem}/${BIN_NAME}" ]; then
  src_bin="${tmp}/extract/${stem}/${BIN_NAME}"
elif [ -f "${tmp}/extract/${BIN_NAME}" ]; then
  src_bin="${tmp}/extract/${BIN_NAME}"
else
  fail "archive ${archive} did not contain ${BIN_NAME}"
fi

mkdir -p "$INSTALL_DIR"
tmp_bin="${INSTALL_DIR}/.${BIN_NAME}.tmp.$$"
cp "$src_bin" "$tmp_bin"
chmod 755 "$tmp_bin"
mv -f "$tmp_bin" "${INSTALL_DIR}/${BIN_NAME}"

say "Installed ${BIN_NAME} ${tag} to ${INSTALL_DIR}/${BIN_NAME}"

case ":${PATH:-}:" in
  *":${INSTALL_DIR}:"*)
    ;;
  *)
    say ""
    say "Add ${INSTALL_DIR} to your PATH to run ${BIN_NAME} from any shell:"
    if [ "$INSTALL_DIR" = "${HOME}/.local/bin" ]; then
      say "  export PATH=\"\$HOME/.local/bin:\$PATH\""
    else
      say "  export PATH=\"${INSTALL_DIR}:\$PATH\""
    fi
    ;;
esac
