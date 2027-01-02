# MintShell

**A lightweight, keyboard-first, screen-reader-accessible Windows-style desktop companion for Linux Mint MATE (X11).**

Built in **Rust + GTK4**, MintShell helps Windows users feel right at home on Linux Mint MATE — tested with AT-SPI and built with **Linda** (an NVDA-like Linux screen reader) in mind.

It sits cleanly **on top of MATE**. It does **not** replace MATE, Marco, Caja, MintMenu, `mate-control-center`, or your login manager, and runs **no** persistent background daemon. If MintShell ever closes or crashes, your desktop keeps working normally.

---

## Features

| Shortcut | Action | Highlights |
|---|---|---|
| `Super + R` | **Run Dialog** | Instant focus, Up/Down command history, direct argv launch (no shell injection), opens URLs/folders via `xdg-open`, exact app-name fallback, inline error alerts |
| `Super + B` | **Quick Settings & Notification Area** | Windows `Win+B`-style hub: Clock/Date, Wi-Fi (status, toggle, async scan, raw-byte SSID matching, connect/disconnect/**Forget**, wrong-password retry & automatic broken-profile cleanup, WPA2/WPA3-SAE/OWE via NetworkManager D-Bus), Speaker volume slider (up to 150%) & Mute + **Mic Mute** (PipeWire/PulseAudio, `LC_ALL=C`), **Display Brightness slider** (`raw` backlight preferred, systemd-logind, no root), Battery & Power Modes (UPower + legacy `net.hadess` fallback), Bluetooth toggle + **Paired Devices list** (BlueZ), live System Tray items with **accessible `com.canonical.dbusmenu` menus**, **Updates** button (GitHub Releases checker + rollback), and modal error dialogs for Linda |
| `Super + S` | **Application Search** | Fast `.desktop` scanner (filters out screensaver clutter and non-MATE entries), Up/Down arrow navigation straight from the search box, debounced polite announcements |
| `Super + Tab` | **Accessible Window Switcher** | Lists open X11 windows via EWMH (`x11rb`), Up/Down/Left/Right navigation, activates across workspaces, restores focus on Escape; preserves `Alt + Tab` |
| `Ctrl + Shift + Esc` | **Task Manager** | Pure-Rust `/proc` process viewer sorted by memory, filter by name/PID, toggle system processes, `End Task` (`SIGTERM`) & `Force End` (`SIGKILL`) with confirmation |
| `Super + V` | **Clipboard History** | Private local text clipboard history (`0600`, never logged), auto-captures current clipboard on open, `Enter` copies back, `Delete` removes, `Clear All` |
| `Super + D` | **Show Desktop / Restore** | Uses Marco's `_NET_SHOWING_DESKTOP`; skips when a fullscreen app is active |
| `Super + E` | **File Manager** | Launches `caja` by default, or **MintShell Files** when installed with `--default-files` |
| `Super + I` | **System Settings** | Opens `mate-control-center` |
| `Super + L` | **Lock Screen** | Locks via `org.mate.ScreenSaver` / `mate-screensaver-command -l` |
| `Alt + Tab` | **Preserved** | MATE Marco default left untouched |

### MintShell Files (`mintshell files`)

A classic Windows Explorer-style, keyboard-accessible file manager companion (optional default folder handler — **Caja stays installed**):

- Classic **`_File | _Edit | _View | _Help`** menu bar (`F10` / `Alt+F`), toolbar (`Back`, `Forward`, `Up`, `Refresh`), Address Bar (`Alt+D` / `Ctrl+L`), folder filter (`Ctrl+F`), **Recursive Search** (`Ctrl+Shift+F`), and **Quick Access & Drives** sidebar (**Recycle Bin**, mounted drives under `/run/media/$USER` & `/media/$USER` with **free/total disk space**)
- **Single-Tab-stop** keyboard navigation across all MintShell lists (`Tab`/`Shift+Tab` exit lists; `Up`/`Down` navigate items; **`Ctrl+Space`** toggles selection; **`Ctrl+Up`/`Ctrl+Down`** moves focus without clearing multi-selection; **repeated first-letter cycling** e.g. `G`, `G`, `G` inside `MintShell Files`)
- **Speech & Hints Preferences (`Ctrl+,`)**: choose **`Minimal`**, **`Normal`** (default), or **`Verbose`** announcements, toggle extra instructional keyboard hints (`show_hints`, off by default), and toggle daily update checks (`auto_check_updates`)
- Classic **Windows Context Menu** (`Shift+F10`, `Menu` key, or right-click) with **Open With...** and **Modal Error Dialogs** for Linda
- **Archive support** (no shell strings — uses installed `zip`, `7z`, `tar`):
  - **View Archive Contents** (preview without extracting)
  - **Compress to**: `.zip`, `.7z`, `.tar.gz`
  - **Extract**: `.zip`, `.7z`, `.tar`, `.tar.gz`/`.tgz`, `.tar.bz2`, `.tar.xz`, `.tar.zst`, `.rar`
  - **Extract All...** (into its own subfolder, Windows-style) and **Extract Here**
  - Password-protected archives prompt cleanly via a masked dialog without hanging or logging passwords
  - **Open Archive (Engrampa)** shortcut included
- **Recycle Bin (Trash) view** right inside Quick Access: view deleted items with original paths, **Restore**, **Delete Permanently**, and **Empty Recycle Bin**
- Safe file operations:
  - `Delete` moves to **Recycle Bin / Trash** (`gio trash`)
  - `Shift+Delete` deletes permanently after confirmation (default focus on `Cancel`)
  - `Ctrl+X` / `Ctrl+C` / `Ctrl+V` Cut, Copy, Paste (persistent cross-window clipboard + Caja interop via `x-special/mate-copied-files`, `x-special/gnome-copied-files`, and `text/uri-list`; handles cross-drive NTFS/ext4 moves and broken symlinks)
  - `F2` Rename, `Ctrl+Shift+N` New Folder, New Text Document, `Ctrl+H` Show/Hide Hidden Files (announced as `"Hidden"`), `Alt+Enter` Properties, `Sort By` Name / Date Modified / Type / Size

---

## Easy Install (Linux Mint MATE)

### 1. Install build tools (one time)

```bash
sudo apt update
sudo apt install -y rustc cargo libgtk-4-dev pkg-config gcc git
```

*(Runtime tools like `NetworkManager`, `pactl`, `upower`, `bluez`, `zip`, `unzip`, `7zip`, `tar`, `engrampa`, `mate-screensaver-command`, `gio`, and `xdg-open` are already included on Linux Mint MATE.)*

### 2. Clone and install

```bash
git clone https://github.com/beyondsighttech/mintshell.git
cd mintshell
./install.sh --all
```

What `./install.sh --all` does (no `sudo`, user-local only):
1. Compiles the release binary (`target/release/mintshell`).
2. Installs it to `~/.local/bin/mintshell`.
3. Installs `~/.local/share/applications/mintshell-files.desktop`.
4. Sets **MintShell Files** as your default folder handler (`inode/directory`) and sets `Super + E` to launch it (Caja stays installed).
5. Backs up and registers non-conflicting MATE shortcuts (`Super+R/D/E/B/S/I/L/Tab`) in `dconf` without overwriting existing bindings or `Alt+Tab`.

Want only the binary without changing shortcuts or default file manager?

```bash
./install.sh
```

Or pick individually:

```bash
./install.sh --shortcuts       # Register Windows-style shortcuts only
./install.sh --default-files   # Set MintShell Files as default folder handler only
```

> **Tip:** Make sure `~/.local/bin` is in your `$PATH` (Linux Mint includes it automatically on next login).

---

## Commands & Keyboard Cheatsheet

```bash
mintshell run                # Run dialog (Super+R)
mintshell quick-settings     # Quick Settings & Notification Area (Super+B)
mintshell search             # Application Search (Super+S)
mintshell window-switcher    # Window Switcher (Super+Tab)
mintshell task-manager       # Accessible Task Manager (Ctrl+Shift+Esc)
mintshell clipboard          # Clipboard History (Super+V)
mintshell files [PATH]       # Open MintShell Files (also accepts file:// URIs)
mintshell show-desktop       # Toggle Show Desktop (Super+D)
mintshell lock               # Lock screen (Super+L)
mintshell shortcuts status   # Check bindings & conflicts
mintshell shortcuts install  # Register non-conflicting shortcuts (backs up first)
mintshell shortcuts restore  # Restore original shortcuts
mintshell config path        # Show config file path
mintshell config reset       # Reset config & Run history to defaults
mintshell update --check     # Check GitHub Releases for a newer version
mintshell update [--yes]     # Download, verify/build, and install latest release
mintshell update --rollback  # Restore previous binary backup (~/.local/bin/mintshell.bak)
mintshell --version
mintshell --help
```

### MintShell Files Keys
- `Enter`: Open folder or file
- `Shift+F10` or `Menu`: Open context menu (Extract / Compress / Cut / Copy / Paste / Delete / Rename / Properties)
- `Backspace` or `Alt+Up`: Go up one folder
- `Alt+Left` / `Alt+Right`: Back / Forward
- `Alt+D` or `Ctrl+L`: Focus Address Bar
- `Ctrl+F`: Filter current folder (`Escape` clears filter and returns focus to file list)
- `Ctrl+Shift+F`: Recursive search in subfolders
- Typing letters in the file list: First-letter cycling (press the same letter repeatedly to cycle all matching items; type distinct letters to match a prefix)
- `Ctrl+Space`: Toggle selection on focused item (multi-select)
- `Ctrl+Up` / `Ctrl+Down`: Move focus without changing selection
- `Ctrl+,`: Speech & Hints Preferences (`Minimal` / `Normal` / `Verbose`, extra hints, daily update check)
- `F5`: Refresh | `F2`: Rename | `Alt+Enter`: Properties
- `Delete`: Recycle Bin (Trash) | `Shift+Delete`: Permanent delete (with confirmation)
- `Ctrl+C` / `Ctrl+X` / `Ctrl+V`: Copy / Cut / Paste | `Ctrl+A`: Select all
- `Ctrl+Shift+N`: New Folder | `Ctrl+H`: Toggle hidden files
- `F10`: Menu bar | `Ctrl+Q` / `Alt+F4`: Close MintShell Files

### Note on `Super + D` and `Alt + Tab`
When `Super + D` hides windows on MATE/Marco, focus moves to the desktop area. To return to your windows cleanly, press **`Super + D` again** (toggles restore) or use **`Super + Tab`** (MintShell Window Switcher). Use **`Ctrl + Alt + Tab`** to jump between desktop, panel, and windows in MATE.

---

## Configuration, Revert & Uninstall

All user files stay strictly inside `~/.config/mintshell/`:
- `config.json` — commands (`file_manager_cmd`, `settings_cmd`, `lock_cmd`), `volume_step`, `max_search_results`, `verbosity`, `show_hints`, `auto_check_updates`, `shortcuts`
- `file_clipboard.json` — persistent cross-window Copy/Cut file clipboard (`0600`)
- `update_state.json` — timestamp of last successful update check (`0600`)
- `run_history.json` — Run dialog command history (capped at 100 entries, `0600`)
- `shortcuts_backup.json` — `dconf` backup created before registering shortcuts
- `mintshell.log` — secret-redacted log (`0600`, rotated at 512 KiB; never logs Wi-Fi or archive passwords)

**Revert default folder handler back to Caja:**
```bash
xdg-mime default caja-folder-handler.desktop inode/directory
```

**Restore original MATE shortcuts:**
```bash
mintshell shortcuts restore
```

**Reset MintShell config & history:**
```bash
mintshell config reset
```

**Uninstall completely:**
```bash
./uninstall.sh           # Keeps ~/.config/mintshell
./uninstall.sh --purge   # Removes ~/.config/mintshell too
```

---

## Architecture

- `src/main.rs` — CLI routing & single-instance `gtk4::Application` (`org.mintshell.App`)
- `src/a11y.rs` — GTK4 AT-SPI helpers (`set_label`, `labelled_by`, `announce_polite`, `announce_assertive`, `strip_markup`)
- `src/config.rs`, `src/error.rs`, `src/logging.rs` — Config, typed errors, secret-redacting logger
- `src/shortcuts.rs` — MATE Marco / media-keys / MintMenu conflict checker & `dconf` backup/install/restore
- `src/launcher.rs` — `.desktop` scanner, ranker, safe argv tokenizer & spawner
- `src/window_mgr.rs` — Pure-Rust `x11rb` EWMH window switcher & Show Desktop
- `src/network.rs` — Async `zbus` NetworkManager Wi-Fi client
- `src/audio.rs` — PipeWire/PulseAudio volume control (`pactl`)
- `src/system_status.rs` — UPower battery/power profiles, BlueZ Bluetooth, `org.mate.ScreenSaver`
- `src/tray.rs` — Deduplicated KDE StatusNotifierItem + XApp StatusIcon reader (900 ms timeout per item)
- `src/updater.rs` — Safe HTTPS GitHub Releases updater (semver, SHA-256 verification / source tarball validation, atomic swap & rollback)
- `src/ui/` — Run dialog, Application Search, Quick Settings & Notification Area, Window Switcher, Task Manager, Clipboard History, Update dialog
- `src/files/` — MintShell Files (`mod.rs`, `clipboard.rs`, `fs_ops.rs`, `archive.rs`, `ui.rs`)
- `scripts/test_atspi.py` — Live AT-SPI accessibility audit tool

See [docs/REPORT.md](docs/REPORT.md) for full build, functional, reliability, performance, and AT-SPI test results.

## License

MIT — see [LICENSE](LICENSE).
