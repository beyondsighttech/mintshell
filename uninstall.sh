#!/usr/bin/env bash
set -euo pipefail

# MintShell uninstaller (user-local only).
# Usage:
#   ./uninstall.sh          # Remove binary, desktop entry, restore shortcuts & Caja default
#   ./uninstall.sh --purge  # Also delete ~/.config/mintshell

PURGE=0
if [ "${1:-}" = "--purge" ]; then
  PURGE=1
fi

BIN_PATH="$HOME/.local/bin/mintshell"
APP_DIR="$HOME/.local/share/applications"
DESKTOP_FILE="$APP_DIR/mintshell-files.desktop"

if [ -x "$BIN_PATH" ]; then
  echo "==> Restoring original MATE shortcuts..."
  "$BIN_PATH" shortcuts restore || true
fi

if command -v xdg-mime >/dev/null 2>&1; then
  CURRENT_FM="$(xdg-mime query default inode/directory 2>/dev/null || true)"
  if [ "$CURRENT_FM" = "mintshell-files.desktop" ]; then
    echo "==> Reverting default folder handler back to Caja..."
    xdg-mime default caja-folder-handler.desktop inode/directory || true
  fi
fi

echo "==> Removing $BIN_PATH and $DESKTOP_FILE..."
rm -f "$BIN_PATH" "$DESKTOP_FILE"

if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database "$APP_DIR" >/dev/null 2>&1 || true
fi

if [ "$PURGE" -eq 1 ]; then
  echo "==> Removing ~/.config/mintshell..."
  rm -rf "${XDG_CONFIG_HOME:-$HOME/.config}/mintshell"
fi

echo "MintShell removed cleanly."
