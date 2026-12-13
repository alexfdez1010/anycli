#!/usr/bin/env bash
set -euo pipefail

REPO_URL="${ANYCLI_REPO_URL:-https://github.com/alexfdez1010/anycli.git}"
REPO_BRANCH="${ANYCLI_REPO_BRANCH:-main}"
TARBALL_URL="${ANYCLI_TARBALL_URL:-https://github.com/alexfdez1010/anycli/archive/refs/heads/main.tar.gz}"
RELEASES_API_URL="${ANYCLI_RELEASES_API_URL:-https://api.github.com/repos/alexfdez1010/anycli/releases/latest}"

INSTALL_DIR="${ANYCLI_INSTALL_DIR:-$HOME/.anycli/src}"
BIN_DIR="${ANYCLI_BIN_DIR:-$HOME/.local/bin}"
ANYCLI_HOME_DIR="${ANYCLI_HOME:-$HOME/.anycli}"

DEV_MODE=0
COPY_SKILLS=0
NO_SKILLS=0
WITH_AUTOLEARN=0
AGENTS_CSV=""
TMP_WORK_DIRS=()

cleanup() {
  local d
  for d in ${TMP_WORK_DIRS[@]+"${TMP_WORK_DIRS[@]}"}; do
    if [ -n "$d" ] && [ -d "$d" ]; then
      rm -rf "$d"
    fi
  done
}
trap cleanup EXIT

usage() {
  cat <<'EOF'
anycli installer (native Rust binary)

Usage:
  ./install.sh [options]
  curl -fsSL https://raw.githubusercontent.com/alexfdez1010/anycli/main/install.sh | bash -s -- [options]

Options:
  --prefix <dir>    Source/checkout installation directory (default: ~/.anycli/src or $ANYCLI_INSTALL_DIR)
  --bin-dir <dir>   Binary directory for anycli executable (default: ~/.local/bin or $ANYCLI_BIN_DIR)
  --dev             Build and symlink ./target/release/anycli from the current local checkout
  --copy            Copy bundled skills instead of symlinking (gemini always uses copy)
  --with-autolearn  Also install optional anycli-autolearn skill (agents distill reusable MCP workflows into skills)
  --no-skills       Skip installing bundled global skills
  --agents <csv>    Additional global agent targets (agents,claude,codex,gemini,cursor)
  -h, --help        Show this help message
EOF
}

log() {
  printf '[anycli] %s\n' "$*"
}

err() {
  printf '[anycli] Error: %s\n' "$*" >&2
}

need_arg() {
  if [ -z "${2:-}" ]; then
    err "Option $1 requires a value."
    exit 2
  fi
}

while [ "$#" -gt 0 ]; do
  case "$1" in
    --prefix)
      need_arg "$1" "${2:-}"
      INSTALL_DIR="$2"
      shift 2
      ;;
    --prefix=*)
      INSTALL_DIR="${1#*=}"
      need_arg "--prefix" "$INSTALL_DIR"
      shift
      ;;
    --bin-dir)
      need_arg "$1" "${2:-}"
      BIN_DIR="$2"
      shift 2
      ;;
    --bin-dir=*)
      BIN_DIR="${1#*=}"
      need_arg "--bin-dir" "$BIN_DIR"
      shift
      ;;
    --dev)
      DEV_MODE=1
      shift
      ;;
    --copy)
      COPY_SKILLS=1
      shift
      ;;
    --with-autolearn|--all-skills)
      WITH_AUTOLEARN=1
      shift
      ;;
    --no-skills)
      NO_SKILLS=1
      shift
      ;;
    --agents)
      need_arg "$1" "${2:-}"
      AGENTS_CSV="$2"
      shift 2
      ;;
    --agents=*)
      AGENTS_CSV="${1#*=}"
      need_arg "--agents" "$AGENTS_CSV"
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      err "Unknown option: $1"
      usage >&2
      exit 2
      ;;
  esac
done

check_cargo() {
  if ! command -v cargo >/dev/null 2>&1; then
    err "Rust/Cargo is required to build anycli from source, but 'cargo' was not found in PATH."
    err "Install Rust via https://rustup.rs and re-run this installer."
    exit 1
  fi
}

build_rust_release() {
  local dir="$1"
  check_cargo
  log "Building anycli in release mode..."
  if [ -f "$dir/Cargo.lock" ]; then
    (cd "$dir" && cargo build --release --locked)
  else
    (cd "$dir" && cargo build --release)
  fi
}

remove_path_clean() {
  local target="$1"
  if [ -L "$target" ]; then
    rm -f "$target"
  elif [ -e "$target" ]; then
    rm -rf "$target"
  fi
}

copy_dir_clean() {
  local src="$1"
  local dest="$2"
  remove_path_clean "$dest"
  mkdir -p "$(dirname "$dest")"
  cp -R "$src" "$dest"
}

link_dir_clean() {
  local src="$1"
  local dest="$2"
  remove_path_clean "$dest"
  mkdir -p "$(dirname "$dest")"
  ln -sfn "$src" "$dest"
}

csv_contains() {
  local csv="$1"
  local needle="$2"
  [ -z "$csv" ] && return 1
  local item
  local items=()
  IFS=',' read -r -a items <<< "$csv"
  for item in ${items[@]+"${items[@]}"}; do
    item="${item//[[:space:]]/}"
    if [ "$item" = "$needle" ]; then
      return 0
    fi
  done
  return 1
}

validate_agents_csv() {
  local csv="$1"
  local item
  local items=()
  [ -z "$csv" ] && return 0
  IFS=',' read -r -a items <<< "$csv"
  for item in ${items[@]+"${items[@]}"}; do
    item="${item//[[:space:]]/}"
    [ -z "$item" ] && continue
    case "$item" in
      agents|claude|codex|gemini|cursor) ;;
      *)
        err "Unknown agent in --agents: '$item' (valid: agents, claude, codex, gemini, cursor)"
        exit 2
        ;;
    esac
  done
}

resolve_abspath() {
  local p="$1"
  local parent base
  mkdir -p "$(dirname "$p")"
  parent="$(cd "$(dirname "$p")" && pwd)"
  base="$(basename "$p")"
  printf '%s/%s\n' "${parent%/}" "$base"
}

detect_platform_patterns() {
  local os arch
  os="$(uname -s)"
  arch="$(uname -m)"
  case "$os:$arch" in
    Darwin:arm64|Darwin:aarch64)
      printf '%s\n' "aarch64-apple-darwin" "macos-arm64" "darwin-arm64"
      ;;
    Darwin:x86_64)
      printf '%s\n' "x86_64-apple-darwin" "macos-x86_64" "darwin-x86_64"
      ;;
    Linux:x86_64|Linux:amd64)
      printf '%s\n' "x86_64-unknown-linux-gnu" "x86_64-unknown-linux-musl" "linux-x86_64" "linux-amd64"
      ;;
    Linux:arm64|Linux:aarch64)
      printf '%s\n' "aarch64-unknown-linux-gnu" "aarch64-unknown-linux-musl" "linux-arm64" "linux-aarch64"
      ;;
    *)
      return 1
      ;;
  esac
}

find_release_tarball_url() {
  local release_json asset_urls pattern url
  command -v curl >/dev/null 2>&1 || return 1
  release_json="$(curl -fsSL --connect-timeout 5 --max-time 15 "$RELEASES_API_URL" 2>/dev/null || true)"
  [ -z "$release_json" ] && return 1

  asset_urls="$(printf '%s\n' "$release_json" | grep -oE 'https://[^"[:space:]]+\.tar\.gz' || true)"
  [ -z "$asset_urls" ] && return 1

  while IFS= read -r pattern; do
    [ -z "$pattern" ] && continue
    url="$(printf '%s\n' "$asset_urls" | grep -F "$pattern" | head -n 1 || true)"
    if [ -n "$url" ]; then
      printf '%s\n' "$url"
      return 0
    fi
  done < <(detect_platform_patterns || true)

  return 1
}

fetch_source_checkout() {
  local dest_dir="$1"
  local tmp_extract extracted_dir
  if command -v git >/dev/null 2>&1; then
    if [ -d "$dest_dir/.git" ]; then
      log "Updating existing repository in $dest_dir..."
      git -C "$dest_dir" fetch --depth 1 origin "$REPO_BRANCH"
      git -C "$dest_dir" reset --hard "origin/$REPO_BRANCH"
    else
      log "Cloning anycli into $dest_dir..."
      remove_path_clean "$dest_dir"
      git clone --depth 1 --branch "$REPO_BRANCH" "$REPO_URL" "$dest_dir"
    fi
  elif command -v curl >/dev/null 2>&1; then
    log "Downloading anycli source archive into $dest_dir..."
    tmp_extract="$(mktemp -d)"
    TMP_WORK_DIRS+=("$tmp_extract")
    curl -fsSL "$TARBALL_URL" | tar -xz -C "$tmp_extract"
    extracted_dir="$(find "$tmp_extract" -mindepth 1 -maxdepth 1 -type d | head -n 1)"
    if [ -z "$extracted_dir" ]; then
      err "Failed to extract anycli source archive."
      exit 1
    fi
    remove_path_clean "$dest_dir"
    mkdir -p "$dest_dir"
    (cd "$extracted_dir" && tar -cf - .) | (cd "$dest_dir" && tar -xf -)
  else
    err "Either git or curl is required to download anycli."
    exit 1
  fi
}

validate_agents_csv "$AGENTS_CSV"

INSTALL_DIR="$(resolve_abspath "$INSTALL_DIR")"
BIN_DIR="$(resolve_abspath "$BIN_DIR")"
ANYCLI_HOME_DIR="$(resolve_abspath "$ANYCLI_HOME_DIR")"

SOURCE_MODE="remote"
LOCAL_REPO_DIR=""
SCRIPT_PATH="${BASH_SOURCE[0]:-}"
if [ -n "$SCRIPT_PATH" ] && [ -f "$SCRIPT_PATH" ]; then
  CANDIDATE_DIR="$(cd "$(dirname "$SCRIPT_PATH")" && pwd)"
  if [ -f "$CANDIDATE_DIR/Cargo.toml" ] && [ -d "$CANDIDATE_DIR/skills/anycli-mcp" ] && grep -q '^name[[:space:]]*=[[:space:]]*"anycli"' "$CANDIDATE_DIR/Cargo.toml"; then
    SOURCE_MODE="local"
    LOCAL_REPO_DIR="$CANDIDATE_DIR"
  fi
fi

if [ "$DEV_MODE" -eq 1 ] && [ "$SOURCE_MODE" != "local" ]; then
  err "--dev can only be used when running install.sh from a local anycli checkout."
  exit 2
fi

mkdir -p "$(dirname "$INSTALL_DIR")" "$BIN_DIR"

TARGET_DIR=""
SKILLS_SRC_DIR=""
BINARY_INSTALLED=0

if [ "$DEV_MODE" -eq 1 ]; then
  TARGET_DIR="$LOCAL_REPO_DIR"
  if [ "$INSTALL_DIR" != "$LOCAL_REPO_DIR" ]; then
    remove_path_clean "$INSTALL_DIR"
    ln -sfn "$LOCAL_REPO_DIR" "$INSTALL_DIR"
  fi
  log "Using local checkout in dev mode: $LOCAL_REPO_DIR"
  build_rust_release "$TARGET_DIR"

  BUILT_BIN="$TARGET_DIR/target/release/anycli"
  if [ ! -f "$BUILT_BIN" ]; then
    err "Build succeeded, but binary was not found at $BUILT_BIN."
    exit 1
  fi
  chmod +x "$BUILT_BIN"
  remove_path_clean "$BIN_DIR/anycli"
  ln -sfn "$BUILT_BIN" "$BIN_DIR/anycli"
  log "Symlinked CLI binary at $BIN_DIR/anycli -> $BUILT_BIN"
  SKILLS_SRC_DIR="$TARGET_DIR/skills"
  BINARY_INSTALLED=1
elif [ "$SOURCE_MODE" = "local" ]; then
  TARGET_DIR="$INSTALL_DIR"
  if [ "$INSTALL_DIR" != "$LOCAL_REPO_DIR" ]; then
    log "Copying local checkout to $INSTALL_DIR..."
    remove_path_clean "$INSTALL_DIR"
    mkdir -p "$INSTALL_DIR"
    (cd "$LOCAL_REPO_DIR" && tar --exclude='.git' --exclude='target' -cf - .) | (cd "$INSTALL_DIR" && tar -xf -)
  fi
  build_rust_release "$TARGET_DIR"

  BUILT_BIN="$TARGET_DIR/target/release/anycli"
  if [ ! -f "$BUILT_BIN" ]; then
    err "Build succeeded, but binary was not found at $BUILT_BIN."
    exit 1
  fi
  remove_path_clean "$BIN_DIR/anycli"
  cp -f "$BUILT_BIN" "$BIN_DIR/anycli"
  chmod +x "$BIN_DIR/anycli"
  log "Installed CLI binary at $BIN_DIR/anycli"
  SKILLS_SRC_DIR="$TARGET_DIR/skills"
  BINARY_INSTALLED=1
else
  TARGET_DIR="$INSTALL_DIR"
  RELEASE_URL=""
  if [ "${ANYCLI_SKIP_RELEASE_BINARY:-0}" != "1" ]; then
    RELEASE_URL="$(find_release_tarball_url || true)"
  fi

  if [ -n "$RELEASE_URL" ]; then
    log "Downloading prebuilt release binary from $RELEASE_URL..."
    TMP_RELEASE="$(mktemp -d)"
    TMP_WORK_DIRS+=("$TMP_RELEASE")
    if curl -fsSL "$RELEASE_URL" | tar -xz -C "$TMP_RELEASE"; then
      RELEASE_BIN="$(find "$TMP_RELEASE" -type f -name anycli | head -n 1 || true)"
      if [ -n "$RELEASE_BIN" ]; then
        remove_path_clean "$BIN_DIR/anycli"
        cp -f "$RELEASE_BIN" "$BIN_DIR/anycli"
        chmod +x "$BIN_DIR/anycli"
        log "Installed prebuilt CLI binary at $BIN_DIR/anycli"
        BINARY_INSTALLED=1

        RELEASE_SKILLS="$(find "$TMP_RELEASE" -type d -name skills | head -n 1 || true)"
        if [ -n "$RELEASE_SKILLS" ] && [ -d "$RELEASE_SKILLS/anycli-mcp" ] && [ -d "$RELEASE_SKILLS/anycli-skills" ]; then
          SKILLS_SRC_DIR="$RELEASE_SKILLS"
        fi
      fi
    else
      log "Prebuilt release download failed; falling back to building from source..."
    fi
  else
    log "No prebuilt GitHub Release tarball found for $(uname -s)/$(uname -m); building from source..."
  fi

  if [ "$BINARY_INSTALLED" -eq 0 ]; then
    fetch_source_checkout "$TARGET_DIR"
    build_rust_release "$TARGET_DIR"

    BUILT_BIN="$TARGET_DIR/target/release/anycli"
    if [ ! -f "$BUILT_BIN" ]; then
      err "Build succeeded, but binary was not found at $BUILT_BIN."
      exit 1
    fi
    remove_path_clean "$BIN_DIR/anycli"
    cp -f "$BUILT_BIN" "$BIN_DIR/anycli"
    chmod +x "$BIN_DIR/anycli"
    log "Installed CLI binary at $BIN_DIR/anycli"
    SKILLS_SRC_DIR="$TARGET_DIR/skills"
    BINARY_INSTALLED=1
  elif [ "$NO_SKILLS" -eq 0 ] && [ -z "$SKILLS_SRC_DIR" ]; then
    fetch_source_checkout "$TARGET_DIR"
    SKILLS_SRC_DIR="$TARGET_DIR/skills"
  fi
fi

log "Initializing vault at $ANYCLI_HOME_DIR..."
ANYCLI_HOME="$ANYCLI_HOME_DIR" "$BIN_DIR/anycli" init >/dev/null

INSTALLED_TARGETS=()
if [ "$NO_SKILLS" -eq 0 ]; then
  CANONICAL_SKILLS_DIR="$ANYCLI_HOME_DIR/skills"
  mkdir -p "$CANONICAL_SKILLS_DIR"

  BUNDLED_SKILLS=("anycli-mcp" "anycli-skills")

  for skill in "${BUNDLED_SKILLS[@]}"; do
    if [ ! -d "$SKILLS_SRC_DIR/$skill" ]; then
      err "Missing bundled skill directory: $SKILLS_SRC_DIR/$skill"
      exit 1
    fi
    copy_dir_clean "$SKILLS_SRC_DIR/$skill" "$CANONICAL_SKILLS_DIR/$skill"
  done

  if [ "$WITH_AUTOLEARN" -eq 1 ]; then
    AUTOLEARN_SRC="$SKILLS_SRC_DIR/optional/anycli-autolearn"
    if [ ! -d "$AUTOLEARN_SRC" ]; then
      err "Missing optional skill directory: $AUTOLEARN_SRC"
      exit 1
    fi
    BUNDLED_SKILLS+=("anycli-autolearn")
    copy_dir_clean "$AUTOLEARN_SRC" "$CANONICAL_SKILLS_DIR/anycli-autolearn"
  fi

  TARGET_AGENTS=("agents" "claude")
  for optional_agent in codex gemini cursor; do
    if [ -d "$HOME/.${optional_agent}" ] || csv_contains "$AGENTS_CSV" "$optional_agent"; then
      TARGET_AGENTS+=("$optional_agent")
    fi
  done

  for agent in "${TARGET_AGENTS[@]}"; do
    agent_skills_dir="$HOME/.${agent}/skills"
    mkdir -p "$agent_skills_dir"
    for skill in "${BUNDLED_SKILLS[@]}"; do
      dest_dir="$agent_skills_dir/$skill"
      if [ "$agent" = "gemini" ] || [ "$COPY_SKILLS" -eq 1 ]; then
        copy_dir_clean "$CANONICAL_SKILLS_DIR/$skill" "$dest_dir"
      else
        link_dir_clean "$CANONICAL_SKILLS_DIR/$skill" "$dest_dir"
      fi
    done
    INSTALLED_TARGETS+=("$agent_skills_dir")
  done
fi

printf '\n'
log "Installation complete!"
printf '  Binary:    %s/anycli\n' "$BIN_DIR"
if [ -e "$INSTALL_DIR" ] || [ -L "$INSTALL_DIR" ]; then
  printf '  Source:    %s\n' "$INSTALL_DIR"
fi
printf '  Home dir:  %s\n' "$ANYCLI_HOME_DIR"
if [ "$NO_SKILLS" -eq 0 ]; then
  printf '  Skills:    %s/skills (canonical warehouse)\n' "$ANYCLI_HOME_DIR"
  if [ "$WITH_AUTOLEARN" -eq 1 ]; then
    printf '  Optional:  anycli-autolearn enabled (--with-autolearn)\n'
  fi
  for t in ${INSTALLED_TARGETS[@]+"${INSTALLED_TARGETS[@]}"}; do
    printf '             %s\n' "$t"
  done
else
  printf '  Skills:    skipped (--no-skills)\n'
fi

case ":${PATH:-}:" in
  *":$BIN_DIR:"*) ;;
  *)
    printf '\n'
    log "Note: $BIN_DIR is not currently in your PATH."
    printf '  Add it to your shell profile (~/.zshrc or ~/.bashrc):\n'
    printf '    export PATH="%s:$PATH"\n' "$BIN_DIR"
    ;;
esac
