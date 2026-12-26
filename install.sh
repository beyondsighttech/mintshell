#!/usr/bin/env bash
set -euo pipefail

# MintShell user-local installer (no root required for install).
# Usage:
#   ./install.sh                    # Build & install binary + desktop entry only
#   ./install.sh --shortcuts        # Also register Windows-style MATE shortcuts (with backup)
#   ./install.sh --default-files    # Also set MintShell Files as default folder handler (user-local)
#   ./install.sh --all              # Do all of the above

DO_SHORTCUTS=0
DO_DEFAULT_FILES=0

for arg in "$@"; do
  case "$arg" in
    --shortcuts) DO_SHORTCUTS=1 ;;
    --default-files) DO_DEFAULT_FILES=1 ;;
    --all)
      DO_SHORTCUTS=1
      DO_DEFAULT_FILES=1
      ;;
    --help|-h)
      sed -n '3,9p' "$0" | sed 's/^# \{0,1\}//'
      exit 0
      ;;
    *)
      echo "Unknown option: $arg (use --shortcuts, --default-files, --all, or --help)" >&2
      exit 1
      ;;
  esac
done

echo "==> Checking build dependencies..."
MISSING=""
command -v rustc >/dev/null 2>&1 || MISSING="$MISSING rustc"
command -v cargo >/dev/null 2>&1 || MISSING="$MISSING cargo"
if ! command -v pkg-config >/dev/null 2>&1 || ! pkg-config --exists gtk4 2>/dev/null; then
  MISSING="$MISSING libgtk-4-dev"
fi

if [ -n "$MISSING" ]; then
  echo "Missing required build packages:$MISSING" >&2
  echo "Install them with:" >&2
  echo "  sudo apt update && sudo apt install -y$MISSING pkg-config gcc" >&2
  exit 1
fi

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$SCRIPT_DIR"

echo "==> Building MintShell (release)..."
cargo build --release

BIN_DIR="$HOME/.local/bin"
APP_DIR="$HOME/.local/share/applications"
BIN_PATH="$BIN_DIR/mintshell"
DESKTOP_FILE="$APP_DIR/mintshell-files.desktop"

echo "==> Installing binary to $BIN_PATH..."
mkdir -p "$BIN_DIR" "$APP_DIR"
cp -f target/release/mintshell "$BIN_PATH"
chmod +x "$BIN_PATH"

echo "==> Installing desktop entry to $DESKTOP_FILE..."
if [[ "$BIN_PATH" == *" "* ]]; then
  EXEC_LINE="Exec=\"$BIN_PATH\" files %U"
else
  EXEC_LINE="Exec=$BIN_PATH files %U"
fi
cat > "$DESKTOP_FILE" <<EOF
[Desktop Entry]
Type=Application
Name=MintShell Files
GenericName=File Manager
Comment=Classic keyboard-accessible Windows-style file manager with ZIP/7z/tar.gz support
$EXEC_LINE
Icon=system-file-manager
Terminal=false
Categories=System;Utility;FileManager;
MimeType=inode/directory;
StartupNotify=true
EOF

if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database "$APP_DIR" >/dev/null 2>&1 || true
fi

if [ "$DO_DEFAULT_FILES" -eq 1 ]; then
  echo "==> Setting MintShell Files as your default folder handler (Caja remains installed)..."
  xdg-mime default mintshell-files.desktop inode/directory

  python3 - "$BIN_PATH" <<'PY'
import json, os, pathlib, sys

bin_path = sys.argv[1]
quoted = f"'{bin_path}'" if any(ch.isspace() for ch in bin_path) else bin_path
cmd = f"{quoted} files"

xdg = os.environ.get("XDG_CONFIG_HOME")
cfg_dir = pathlib.Path(xdg) / "mintshell" if xdg else pathlib.Path.home() / ".config" / "mintshell"
cfg_dir.mkdir(parents=True, exist_ok=True)
cfg_path = cfg_dir / "config.json"

data = {}
if cfg_path.exists():
    try:
        data = json.loads(cfg_path.read_text(encoding="utf-8"))
    except Exception:
        data = {}

data.setdefault("settings_cmd", "mate-control-center")
data.setdefault("lock_cmd", "mate-screensaver-command -l")
data.setdefault("volume_step", 5)
data.setdefault("max_search_results", 30)
data.setdefault("shortcuts", {
    "run": "<Mod4>r",
    "show_desktop": "<Mod4>d",
    "file_manager": "<Mod4>e",
    "quick_settings": "<Mod4>b",
    "search": "<Mod4>s",
    "settings": "<Mod4>i",
    "lock": "<Mod4>l",
    "window_switcher": "<Mod4>Tab",
    "task_manager": "<Control><Shift>Escape",
    "clipboard": "<Mod4>v",
})
data["file_manager_cmd"] = cmd

tmp = cfg_path.with_suffix(".tmp")
tmp.write_text(json.dumps(data, indent=2) + "\n", encoding="utf-8")
os.chmod(tmp, 0o600)
tmp.replace(cfg_path)
print(f"Updated Super+E command in {cfg_path} -> {cmd}")
PY
fi

if [ "$DO_SHORTCUTS" -eq 1 ]; then
  echo "==> Checking and registering non-conflicting MATE shortcuts..."
  "$BIN_PATH" shortcuts install
fi

echo ""
echo "MintShell installation complete!"
echo "  Binary:   $BIN_PATH"
echo "  Desktop:  $DESKTOP_FILE"
if [ "$DO_DEFAULT_FILES" -eq 1 ]; then
  echo "  Default folder handler: $(xdg-mime query default inode/directory)"
fi
echo ""
echo "Quick check: ensure ~/.local/bin is in your PATH, or run '$BIN_PATH --help'."
echo "To undo shortcuts: '$BIN_PATH shortcuts restore'"
echo "To revert folders back to Caja: 'xdg-mime default caja-folder-handler.desktop inode/directory'"
echo "To uninstall completely: './uninstall.sh'"
