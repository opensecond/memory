#!/bin/sh
# Installer & updater for opensecond-memory (binary + verified local AI models)
# on macOS and Linux.
#
# Usage:
#   # Install or upgrade the binary (default):
#   curl -fsSL https://raw.githubusercontent.com/opensecond/memory/main/install.sh | sh
#
#   # Install binary + all 3 recommended local models (embeddings, reranker, memory-4b):
#   curl -fsSL https://raw.githubusercontent.com/opensecond/memory/main/install.sh | sh -s -- --models all
#
#   # Check for binary & local model updates without modifying anything:
#   curl -fsSL https://raw.githubusercontent.com/opensecond/memory/main/install.sh | sh -s -- --check-update
#
#   # Fetch and apply binary & local model updates (preserves ~/.opensecond-memory/memory.db):
#   curl -fsSL https://raw.githubusercontent.com/opensecond/memory/main/install.sh | sh -s -- --update
#   curl -fsSL https://raw.githubusercontent.com/opensecond/memory/main/install.sh | sh -s -- --update --models all
#
#   # Download or update local models only (leave binary untouched):
#   curl -fsSL https://raw.githubusercontent.com/opensecond/memory/main/install.sh | sh -s -- --models-only --models all
#
# Environment variables:
#   OPENSECOND_MEMORY_VERSION      Release version/tag to install (default: latest release)
#   OPENSECOND_MEMORY_INSTALL_DIR  Destination directory (default: $HOME/.local/bin)
#   OPENSECOND_MEMORY_MODELS_DIR   Local GGUF models directory (default: $HOME/.opensecond-memory/models)
#   OPENSECOND_MEMORY_MODELS       Comma-separated models to fetch: all, embeddings, reranker, memory-4b
#   OPENSECOND_MEMORY_UPDATE       Set to 1 to run in update mode
#   OPENSECOND_MEMORY_CHECK_UPDATE Set to 1 to check for available updates only
#   OPENSECOND_MEMORY_FORCE        Set to 1 to force re-download even when up to date
#   OPENSECOND_MEMORY_BASE_URL     Override release download base URL (optional)
#   HF_TOKEN                       Optional Hugging Face token for higher rate limits
set -eu

REPO="opensecond/memory"
BIN_NAME="opensecond-memory"
BASE_URL="${OPENSECOND_MEMORY_BASE_URL:-https://github.com/${REPO}/releases/download}"
INSTALL_DIR="${OPENSECOND_MEMORY_INSTALL_DIR:-${HOME}/.local/bin}"
MODELS_DIR="${OPENSECOND_MEMORY_MODELS_DIR:-${HOME}/.opensecond-memory/models}"
REQUESTED_VERSION="${OPENSECOND_MEMORY_VERSION:-}"
MODELS_SPEC="${OPENSECOND_MEMORY_MODELS:-}"
MODE_UPDATE="${OPENSECOND_MEMORY_UPDATE:-0}"
MODE_CHECK_UPDATE="${OPENSECOND_MEMORY_CHECK_UPDATE:-0}"
MODE_MODELS_ONLY=0
WAS_UPDATE=0
MODE_FORCE="${OPENSECOND_MEMORY_FORCE:-0}"

# Verified public Hugging Face GGUF catalog (pinned SHA-256 LFS checksums)
EMBED_FILE="embeddinggemma-300M-Q8_0.gguf"
EMBED_URL="https://huggingface.co/ggml-org/embeddinggemma-300M-GGUF/resolve/main/${EMBED_FILE}"
EMBED_SHA256="b5ce9d77a3fc4b3b39ccb5643c36777911cc4eb46a66962eadfa3f5f60490d63"
EMBED_SIZE="318 MiB"

RERANK_FILE="bge-reranker-v2-m3-Q8_0.gguf"
RERANK_URL="https://huggingface.co/gpustack/bge-reranker-v2-m3-GGUF/resolve/main/${RERANK_FILE}"
RERANK_SHA256="a43c7c9b11a4c1517e5bf95151960e1621d1b72f7a493364b01e386cf1aaa1d3"
RERANK_SIZE="606 MiB"

MEM4B_FILE="opensecond-memory-4b-v1-Q4_K_M.gguf"
MEM4B_URL="https://huggingface.co/opensecond/opensecond-memory-4b-v1-GGUF/resolve/main/${MEM4B_FILE}"
MEM4B_SHA256="dbf44a313f4277df1b1e70f7b0d167a6c8e2e966cfa763226ef56a8d5e808171"
MEM4B_SIZE="2.33 GiB"

say() {
  printf '%s\n' "$*"
}

fail() {
  printf 'install.sh: error: %s\n' "$*" >&2
  exit 1
}

usage() {
  cat <<'EOF'
OpenSecond Memory installer & updater

Usage:
  install.sh [OPTIONS]

Options:
  --update                  Check and apply binary + installed model updates (preserves data)
  --check-update            Check if newer binary or model updates are available (no changes)
  --models <list>           Download/verify local GGUF models:
                              all | embeddings | reranker | memory-4b (comma-separated)
  --models-only             Only manage local GGUF models (skip binary download/upgrade)
  --models-dir <dir>        Directory for GGUF models (default: ~/.opensecond-memory/models)
  --install-dir <dir>       Directory for binary (default: ~/.local/bin)
  --version <tag>           Install a specific release version/tag (default: latest)
  --force                   Re-download binary/models even if already up to date
  -h, --help                Show this help text

Examples:
  curl -fsSL https://raw.githubusercontent.com/opensecond/memory/main/install.sh | sh
  curl -fsSL https://raw.githubusercontent.com/opensecond/memory/main/install.sh | sh -s -- --models all
  curl -fsSL https://raw.githubusercontent.com/opensecond/memory/main/install.sh | sh -s -- --check-update
  curl -fsSL https://raw.githubusercontent.com/opensecond/memory/main/install.sh | sh -s -- --update --models all
EOF
}

parse_args() {
  while [ $# -gt 0 ]; do
    case "$1" in
      --update)
        MODE_UPDATE=1
        ;;
      --check-update)
        MODE_CHECK_UPDATE=1
        ;;
      --models-only)
        MODE_MODELS_ONLY=1
        ;;
      --force)
        MODE_FORCE=1
        ;;
      --models)
        [ $# -ge 2 ] || fail "--models requires a value (e.g. all, embeddings, reranker, memory-4b)"
        MODELS_SPEC="$2"
        shift
        ;;
      --models=*)
        MODELS_SPEC="${1#*=}"
        ;;
      --models-dir)
        [ $# -ge 2 ] || fail "--models-dir requires a directory path"
        MODELS_DIR="$2"
        shift
        ;;
      --models-dir=*)
        MODELS_DIR="${1#*=}"
        ;;
      --install-dir)
        [ $# -ge 2 ] || fail "--install-dir requires a directory path"
        INSTALL_DIR="$2"
        shift
        ;;
      --install-dir=*)
        INSTALL_DIR="${1#*=}"
        ;;
      --version)
        [ $# -ge 2 ] || fail "--version requires a release tag"
        REQUESTED_VERSION="$2"
        shift
        ;;
      --version=*)
        REQUESTED_VERSION="${1#*=}"
        ;;
      -h | --help)
        usage
        exit 0
        ;;
      *)
        fail "unknown option: $1 (use --help for usage)"
        ;;
    esac
    shift
  done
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

fetch_large_to() {
  url="$1"
  out="$2"
  if command -v curl >/dev/null 2>&1; then
    if [ -n "${HF_TOKEN:-}" ]; then
      curl -fSL --retry 3 -C - -H "Authorization: Bearer ${HF_TOKEN}" -o "$out" "$url"
    else
      curl -fSL --retry 3 -C - -o "$out" "$url"
    fi
  elif command -v wget >/dev/null 2>&1; then
    if [ -n "${HF_TOKEN:-}" ]; then
      wget -c --header="Authorization: Bearer ${HF_TOKEN}" -O "$out" "$url"
    else
      wget -c -O "$out" "$url"
    fi
  else
    fail "curl or wget is required to download local models"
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
    fetch_to "https://api.github.com/repos/${REPO}/releases/latest" "${tmp_dir}/latest.json" 2>/dev/null || true
    if [ -f "${tmp_dir}/latest.json" ]; then
      tag="$(grep -o '"tag_name":[[:space:]]*"[^"]*"' "${tmp_dir}/latest.json" | head -n 1 | sed 's/.*"\([^"]*\)"$/\1/')"
    fi
  fi

  [ -n "$tag" ] || fail "could not determine latest release tag; set OPENSECOND_MEMORY_VERSION or pass --version"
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

detect_installed_binary() {
  if [ -x "${INSTALL_DIR}/${BIN_NAME}" ]; then
    printf '%s\n' "${INSTALL_DIR}/${BIN_NAME}"
  elif command -v "$BIN_NAME" >/dev/null 2>&1; then
    command -v "$BIN_NAME"
  else
    printf '%s\n' ""
  fi
}

detect_installed_version() {
  bin_path="$1"
  if [ -z "$bin_path" ] || [ ! -x "$bin_path" ]; then
    printf '%s\n' ""
    return
  fi
  raw="$("$bin_path" --version 2>/dev/null | head -n 1 || true)"
  ver="$(printf '%s\n' "$raw" | awk '{ print $NF }')"
  if [ -n "$ver" ]; then
    normalize_tag "$ver" 2>/dev/null || printf '%s\n' ""
  else
    printf '%s\n' ""
  fi
}

expand_models_list() {
  spec="$1"
  if [ -z "$spec" ]; then
    return
  fi
  out=""
  old_ifs="$IFS"
  IFS=','
  for raw_item in $spec; do
    item="$(printf '%s' "$raw_item" | tr '[:upper:]' '[:lower:]' | tr -d '[:space:]')"
    case "$item" in
      "")
        ;;
      all)
        out="${out} embeddings reranker memory-4b"
        ;;
      embed | embeddings | embedding)
        out="${out} embeddings"
        ;;
      rerank | reranker)
        out="${out} reranker"
        ;;
      memory-4b | memory_model | memory-model | 4b | model-4b)
        out="${out} memory-4b"
        ;;
      *)
        IFS="$old_ifs"
        fail "unknown model name '${raw_item}' (expected: all, embeddings, reranker, memory-4b)"
        ;;
    esac
  done
  IFS="$old_ifs"
  # Deduplicate while preserving canonical order
  dedup=""
  for m in embeddings reranker memory-4b; do
    case " ${out} " in
      *" ${m} "*)
        dedup="${dedup} ${m}"
        ;;
    esac
  done
  printf '%s\n' "${dedup# }"
}

model_meta() {
  id="$1"
  case "$id" in
    embeddings)
      M_LABEL="Embeddings (embeddinggemma-300M)"
      M_FILE="$EMBED_FILE"
      M_URL="$EMBED_URL"
      M_SHA="$EMBED_SHA256"
      M_SIZE="$EMBED_SIZE"
      ;;
    reranker)
      M_LABEL="Cross-Encoder Reranker (bge-reranker-v2-m3)"
      M_FILE="$RERANK_FILE"
      M_URL="$RERANK_URL"
      M_SHA="$RERANK_SHA256"
      M_SIZE="$RERANK_SIZE"
      ;;
    memory-4b)
      M_LABEL="Cognitive Memory 4B (opensecond-memory-4b-v1)"
      M_FILE="$MEM4B_FILE"
      M_URL="$MEM4B_URL"
      M_SHA="$MEM4B_SHA256"
      M_SIZE="$MEM4B_SIZE"
      ;;
    *)
      fail "internal error: unknown model id ${id}"
      ;;
  esac
}

check_models_status() {
  say "Local models (${MODELS_DIR}):"
  models_need_action=0
  for mid in embeddings reranker memory-4b; do
    model_meta "$mid"
    dest="${MODELS_DIR}/${M_FILE}"
    if [ ! -f "$dest" ]; then
      say "  [missing]  ${M_LABEL} (${M_SIZE})"
      models_need_action=1
    else
      actual_sha="$(compute_sha256 "$dest")"
      if [ "$actual_sha" = "$M_SHA" ]; then
        say "  [ok]       ${M_LABEL} — verified"
      else
        say "  [outdated] ${M_LABEL} — checksum mismatch (re-download recommended)"
        models_need_action=1
      fi
    fi
  done
  return 0
}

sync_model() {
  mid="$1"
  model_meta "$mid"
  mkdir -p "$MODELS_DIR"
  dest="${MODELS_DIR}/${M_FILE}"
  tmp_dest="${dest}.part"

  if [ -f "$dest" ] && [ "$MODE_FORCE" != "1" ]; then
    actual_sha="$(compute_sha256 "$dest")"
    if [ "$actual_sha" = "$M_SHA" ]; then
      say "Model ${M_LABEL}: already up to date (${dest})"
      return 0
    fi
    say "Model ${M_LABEL}: checksum mismatch — fetching clean copy..."
  fi

  say "Downloading ${M_LABEL} (${M_SIZE})..."
  fetch_large_to "$M_URL" "$tmp_dest" || fail "failed to download ${M_URL}"

  say "Verifying SHA-256 for ${M_FILE}..."
  actual_sha="$(compute_sha256 "$tmp_dest")"
  if [ "$actual_sha" != "$M_SHA" ]; then
    rm -f "$tmp_dest"
    fail "SHA-256 mismatch for ${M_FILE}: expected ${M_SHA}, got ${actual_sha}"
  fi

  mv -f "$tmp_dest" "$dest"
  say "Installed ${M_LABEL} -> ${dest}"
}

install_or_update_binary() {
  tmp="$1"
  target="$(detect_target)"

  if [ -n "$REQUESTED_VERSION" ]; then
    tag="$(normalize_tag "$REQUESTED_VERSION")"
  else
    tag="$(resolve_latest_tag "$tmp")"
    tag="$(normalize_tag "$tag")"
  fi

  installed_bin="$(detect_installed_binary)"
  installed_ver="$(detect_installed_version "$installed_bin")"

  if [ -n "$installed_ver" ] && [ "$installed_ver" = "$tag" ] && [ "$MODE_FORCE" != "1" ]; then
    say "${BIN_NAME} is already up to date (${installed_ver} at ${installed_bin})."
    return 0
  fi

  if [ -n "$installed_ver" ]; then
    say "Updating ${BIN_NAME}: ${installed_ver} -> ${tag} (${target})..."
  else
    say "Downloading ${BIN_NAME} ${tag} (${target})..."
  fi

  stem="${BIN_NAME}-${tag}-${target}"
  archive="${stem}.tar.gz"
  release_url="${BASE_URL%/}/${tag}"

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

  had_install_dir=0
  if [ -d "$INSTALL_DIR" ]; then
    had_install_dir=1
  fi
  mkdir -p "$INSTALL_DIR"
  tmp_bin="${INSTALL_DIR}/.${BIN_NAME}.tmp.$$"
  cp "$src_bin" "$tmp_bin"
  chmod 755 "$tmp_bin"

  verify_err="${tmp}/verify.err"
  if ! "$tmp_bin" --version >/dev/null 2>"$verify_err"; then
    rm -f "$tmp_bin"
    if [ "$had_install_dir" = "0" ]; then
      rmdir "$INSTALL_DIR" 2>/dev/null || true
    fi
    err_detail="$(head -n 3 "$verify_err" 2>/dev/null | tr '\n' ' ' | sed 's/[[:space:]]*$//')"
    say "" >&2
    say "install.sh: error: downloaded ${BIN_NAME} ${tag} (${target}) could not start on this system." >&2
    if [ -n "$err_detail" ]; then
      say "  reason: ${err_detail}" >&2
    fi
    if [ -f /etc/alpine-release ] || (command -v ldd >/dev/null 2>&1 && ldd --version 2>&1 | grep -qi musl); then
      say "  note: prebuilt Linux binaries require GNU libc (glibc 2.28 or newer); Alpine/musl is not supported by prebuilt archives." >&2
    else
      say "  note: prebuilt Linux binaries require GNU libc (glibc 2.28 or newer: Ubuntu 20.04, Debian 11, RHEL 8, or newer)." >&2
    fi
    if [ -n "$installed_bin" ] && [ -x "$installed_bin" ]; then
      say "  kept your existing ${BIN_NAME} (${installed_ver:-unknown}) at ${installed_bin} untouched." >&2
    fi
    say "  to build from source for this machine instead:" >&2
    say "    cargo install --git https://github.com/${REPO} --tag ${tag} --locked ${BIN_NAME}" >&2
    exit 1
  fi

  mv -f "$tmp_bin" "${INSTALL_DIR}/${BIN_NAME}"

  if [ -n "$installed_ver" ]; then
    WAS_UPDATE=1
    say "Updated ${BIN_NAME} ${installed_ver} -> ${tag} at ${INSTALL_DIR}/${BIN_NAME} (data preserved)."
  else
    say "Installed ${BIN_NAME} ${tag} to ${INSTALL_DIR}/${BIN_NAME}"
  fi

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
}

run_check_update() {
  tmp="$1"
  installed_bin="$(detect_installed_binary)"
  installed_ver="$(detect_installed_version "$installed_bin")"

  if [ "$MODE_MODELS_ONLY" != "1" ]; then
    if [ -n "$REQUESTED_VERSION" ]; then
      latest_tag="$(normalize_tag "$REQUESTED_VERSION")"
    else
      latest_tag="$(normalize_tag "$(resolve_latest_tag "$tmp")")"
    fi

    if [ -z "$installed_ver" ]; then
      say "Binary: not installed (latest release: ${latest_tag})"
    elif [ "$installed_ver" = "$latest_tag" ]; then
      say "Binary: up to date (${installed_ver} at ${installed_bin})"
    else
      say "Binary: update available (${installed_ver} -> ${latest_tag})"
    fi
  fi

  check_models_status
  say ""
  say "To apply updates:"
  say "  curl -fsSL https://raw.githubusercontent.com/${REPO}/main/install.sh | sh -s -- --update --models all"
}

main() {
  parse_args "$@"

  tmp="$(mktemp -d)"
  trap 'rm -rf "$tmp"' EXIT INT TERM

  if [ "$MODE_CHECK_UPDATE" = "1" ]; then
    run_check_update "$tmp"
    exit 0
  fi

  if [ "$MODE_MODELS_ONLY" != "1" ]; then
    install_or_update_binary "$tmp"
  fi

  selected_models="$(expand_models_list "$MODELS_SPEC")"

  # In --update mode with no explicit --models flag, automatically verify/update any models
  # that already exist in MODELS_DIR so existing installs stay fresh.
  if [ "$MODE_UPDATE" = "1" ] && [ -z "$selected_models" ]; then
    for mid in embeddings reranker memory-4b; do
      model_meta "$mid"
      if [ -f "${MODELS_DIR}/${M_FILE}" ]; then
        selected_models="${selected_models} ${mid}"
      fi
    done
    selected_models="${selected_models# }"
  fi

  if [ -n "$selected_models" ]; then
    say ""
    for mid in $selected_models; do
      sync_model "$mid"
    done
  fi

  say ""
  if [ -z "$selected_models" ]; then
    if [ "$WAS_UPDATE" = "1" ]; then
      say "Restart the AI apps that are open, so that they use the new version."
    else
      say "Next:"
      say "  1. Connect the apps you use:"
      say "     claude mcp add --scope user ${BIN_NAME} -- ${BIN_NAME} mcp --space personal"
      say "     codex mcp add ${BIN_NAME} -- ${BIN_NAME} mcp --space personal"
      say "     For Cursor, Zed and others: ${BIN_NAME} setup cursor --space personal"
      say "  2. Open a new chat there and tell it something."
      say "  3. See what it remembers:"
      say "     ${BIN_NAME} ui"
      say ""
      say "Everything works as it is. Small AI models that also find things said in other words are"
      say "optional (3.2 GiB, they run on this computer):"
      say "     curl -fsSL https://raw.githubusercontent.com/${REPO}/main/install.sh | sh -s -- --models all"
    fi
  else
    say "Models saved under ${MODELS_DIR}."
    say "Start llama-server for each model, then launch OpenSecond Memory Studio to inspect live health:"
    say "  ${BIN_NAME} --pipeline sota --read-spaces '*' \\"
    say "    --embed-url http://127.0.0.1:8795/v1/embeddings --embed-model embeddinggemma-300M \\"
    say "    --rerank-url http://127.0.0.1:18996 --rerank-model bge-reranker-v2-m3 \\"
    say "    --memory-model-url http://127.0.0.1:18997 --memory-model opensecond-memory-4b-v1 \\"
    say "    ui"
  fi
}

main "$@"
