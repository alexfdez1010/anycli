#!/usr/bin/env bash
set -euo pipefail

REPO_URL="${ANYCLI_REPO_URL:-https://github.com/alexfdez1010/anycli.git}"
REPO_BRANCH="${ANYCLI_REPO_BRANCH:-main}"
TARBALL_URL="${ANYCLI_TARBALL_URL:-https://github.com/alexfdez1010/anycli/archive/refs/heads/main.tar.gz}"

INSTALL_DIR="${ANYCLI_INSTALL_DIR:-$HOME/.anycli/app}"
BIN_DIR="${ANYCLI_BIN_DIR:-$HOME/.local/bin}"
ANYCLI_HOME_DIR="${ANYCLI_HOME:-$HOME/.anycli}"

DEV_MODE=0
COPY_SKILLS=0
NO_SKILLS=0
AGENTS_CSV=""

usage() {
  cat <<'EOF'
anycli installer

Usage:
  ./install.sh [options]
  curl -fsSL https://raw.githubusercontent.com/alexfdez1010/anycli/main/install.sh | bash -s -- [options]

Options:
  --prefix <dir>    Installation directory (default: ~/.anycli/app or $ANYCLI_INSTALL_DIR)
  --bin-dir <dir>   Binary directory for anycli symlink (default: ~/.local/bin or $ANYCLI_BIN_DIR)
  --dev             Link current local repository instead of cloning/copying
  --copy            Copy bundled skills instead of symlinking (gemini always uses copy)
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

check_runtime() {
  if ! command -v node >/dev/null 2>&1; then
    err "Node.js >= 20 is required, but 'node' was not found in PATH."
    exit 1
  fi

  local node_version node_major
  node_version="$(node -v)"
  node_major="${node_version#v}"
  node_major="${node_major%%.*}"

  if ! [[ "$node_major" =~ ^[0-9]+$ ]] || [ "$node_major" -lt 20 ]; then
    err "Node.js >= 20 is required (found $node_version)."
    exit 1
  fi

  if ! command -v npm >/dev/null 2>&1; then
    err "npm is required, but 'npm' was not found in PATH."
    exit 1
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

check_runtime
validate_agents_csv "$AGENTS_CSV"

INSTALL_DIR="$(resolve_abspath "$INSTALL_DIR")"
BIN_DIR="$(resolve_abspath "$BIN_DIR")"
ANYCLI_HOME_DIR="$(resolve_abspath "$ANYCLI_HOME_DIR")"

SOURCE_MODE="remote"
LOCAL_REPO_DIR=""
SCRIPT_PATH="${BASH_SOURCE[0]:-}"
if [ -n "$SCRIPT_PATH" ] && [ -f "$SCRIPT_PATH" ]; then
  CANDIDATE_DIR="$(cd "$(dirname "$SCRIPT_PATH")" && pwd)"
  if [ -f "$CANDIDATE_DIR/package.json" ] && [ -d "$CANDIDATE_DIR/skills/anycli-mcp" ] && grep -q '"name"[[:space:]]*:[[:space:]]*"anycli"' "$CANDIDATE_DIR/package.json"; then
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
if [ "$DEV_MODE" -eq 1 ]; then
  TARGET_DIR="$LOCAL_REPO_DIR"
  if [ "$INSTALL_DIR" != "$LOCAL_REPO_DIR" ]; then
    remove_path_clean "$INSTALL_DIR"
    ln -sfn "$LOCAL_REPO_DIR" "$INSTALL_DIR"
  fi
  log "Using local checkout in dev mode: $LOCAL_REPO_DIR"
  if [ ! -d "$TARGET_DIR/node_modules" ]; then
    log "Installing dependencies..."
    (cd "$TARGET_DIR" && (npm ci || npm install))
  fi
  log "Building anycli..."
  (cd "$TARGET_DIR" && npm run build)
elif [ "$SOURCE_MODE" = "local" ]; then
  TARGET_DIR="$INSTALL_DIR"
  if [ "$INSTALL_DIR" != "$LOCAL_REPO_DIR" ]; then
    log "Copying local checkout to $INSTALL_DIR..."
    remove_path_clean "$INSTALL_DIR"
    mkdir -p "$INSTALL_DIR"
    (cd "$LOCAL_REPO_DIR" && tar --exclude='.git' --exclude='node_modules' --exclude='dist' -cf - .) | (cd "$INSTALL_DIR" && tar -xf -)
  fi
  log "Installing dependencies and building anycli..."
  (cd "$TARGET_DIR" && (npm ci || npm install) && npm run build)
else
  TARGET_DIR="$INSTALL_DIR"
  if command -v git >/dev/null 2>&1; then
    if [ -d "$INSTALL_DIR/.git" ]; then
      log "Updating existing repository in $INSTALL_DIR..."
      git -C "$INSTALL_DIR" fetch --depth 1 origin "$REPO_BRANCH"
      git -C "$INSTALL_DIR" reset --hard "origin/$REPO_BRANCH"
    else
      log "Cloning anycli into $INSTALL_DIR..."
      remove_path_clean "$INSTALL_DIR"
      git clone --depth 1 --branch "$REPO_BRANCH" "$REPO_URL" "$INSTALL_DIR"
    fi
  elif command -v curl >/dev/null 2>&1; then
    log "Downloading anycli archive into $INSTALL_DIR..."
    TMP_EXTRACT="$(mktemp -d)"
    trap 'rm -rf "$TMP_EXTRACT"' EXIT
    curl -fsSL "$TARBALL_URL" | tar -xz -C "$TMP_EXTRACT"
    EXTRACTED_DIR="$(find "$TMP_EXTRACT" -mindepth 1 -maxdepth 1 -type d | head -n 1)"
    if [ -z "$EXTRACTED_DIR" ]; then
      err "Failed to extract anycli source archive."
      exit 1
    fi
    remove_path_clean "$INSTALL_DIR"
    mkdir -p "$INSTALL_DIR"
    (cd "$EXTRACTED_DIR" && tar -cf - .) | (cd "$INSTALL_DIR" && tar -xf -)
  else
    err "Either git or curl is required to download anycli."
    exit 1
  fi
  log "Installing dependencies and building anycli..."
  (cd "$TARGET_DIR" && (npm ci || npm install) && npm run build)
fi

BUILT_ENTRY="$TARGET_DIR/dist/bin/anycli.js"
if [ ! -f "$BUILT_ENTRY" ]; then
  err "Build succeeded, but entrypoint was not found at $BUILT_ENTRY."
  exit 1
fi

chmod +x "$BUILT_ENTRY"
ln -sfn "$INSTALL_DIR/dist/bin/anycli.js" "$BIN_DIR/anycli"
log "Linked CLI binary at $BIN_DIR/anycli"

log "Initializing vault at $ANYCLI_HOME_DIR..."
ANYCLI_HOME="$ANYCLI_HOME_DIR" "$BIN_DIR/anycli" init >/dev/null

INSTALLED_TARGETS=()
if [ "$NO_SKILLS" -eq 0 ]; then
  SKILLS_SRC_DIR="$TARGET_DIR/skills"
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
printf '  App dir:   %s\n' "$INSTALL_DIR"
printf '  Home dir:  %s\n' "$ANYCLI_HOME_DIR"
if [ "$NO_SKILLS" -eq 0 ]; then
  printf '  Skills:    %s/skills (canonical warehouse)\n' "$ANYCLI_HOME_DIR"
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
