#!/usr/bin/env bash
set -euo pipefail

INSTALL_DIR="${ANYCLI_INSTALL_DIR:-$HOME/.anycli/src}"
BIN_DIR="${ANYCLI_BIN_DIR:-$HOME/.local/bin}"
ANYCLI_HOME_DIR="${ANYCLI_HOME:-$HOME/.anycli}"
PURGE=0

usage() {
  cat <<'EOF'
anycli uninstaller

Usage:
  ./uninstall.sh [options]

Options:
  --prefix <dir>    Installation source directory to remove (default: ~/.anycli/src or $ANYCLI_INSTALL_DIR)
  --bin-dir <dir>   Binary directory containing anycli (default: ~/.local/bin or $ANYCLI_BIN_DIR)
  --purge           Also remove ~/.anycli/vault, master.key, config.json, cache, and locks
  -y, --yes         Accepted for non-interactive use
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
    --purge)
      PURGE=1
      shift
      ;;
    -y|--yes)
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

remove_entry_safely() {
  local target="$1"
  if [ -L "$target" ]; then
    rm -f "$target"
    return 0
  elif [ -e "$target" ]; then
    rm -rf "$target"
    return 0
  fi
  return 1
}

BIN_PATH="$BIN_DIR/anycli"
if remove_entry_safely "$BIN_PATH"; then
  log "Removed binary: $BIN_PATH"
fi

if remove_entry_safely "$INSTALL_DIR"; then
  log "Removed source directory: $INSTALL_DIR"
fi

SKILL_NAMES=("anycli-mcp" "anycli-skills" "anycli-autolearn")
SKILL_ROOTS=(
  "$HOME/.agents/skills"
  "$HOME/.claude/skills"
  "$HOME/.codex/skills"
  "$HOME/.gemini/skills"
  "$HOME/.cursor/skills"
  "$ANYCLI_HOME_DIR/skills"
)

for root in "${SKILL_ROOTS[@]}"; do
  for skill in "${SKILL_NAMES[@]}"; do
    target="$root/$skill"
    if remove_entry_safely "$target"; then
      log "Removed skill: $target"
    fi
  done
done

if [ "$PURGE" -eq 1 ]; then
  if remove_entry_safely "$ANYCLI_HOME_DIR"; then
    log "Purged $ANYCLI_HOME_DIR (vault, master.key, config, cache, locks, skills)."
  fi
else
  log "Preserved vault and master.key under $ANYCLI_HOME_DIR (pass --purge to delete)."
fi

log "Uninstall complete."
