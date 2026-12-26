# MintShell v0.2.0 — Implementation & Verification Report

Date: 2026-12-26  
Target: Linux Mint 27 (Adrien) MATE, Ubuntu 26.04 (`resolute`), X11 (`DISPLAY=:0`), Linda `2026.3.1`

## v0.2.0 Upgrade Highlights

- **Modal Error Dialogs everywhere**: `Run`, `Quick Settings`, `MintShell Files`, and `Task Manager` use `ui::show_error_dialog` so Linda announces errors reliably even without `object:announcement`.
- **Single-Tab-stop `ListBox` navigation**: `Tab`/`Shift+Tab` exit lists cleanly across every dialog (`Up`/`Down` navigate inside lists).
- **Quick Settings (`Super+B`)**: Added **Microphone Mute**, **Display Brightness slider** (`systemd-logind` `SetBrightness`, no root), and **Paired Bluetooth Devices list** (connect/disconnect via BlueZ D-Bus).
- **MintShell Files (`Super+E`)**: Added **Recycle Bin (Trash)** view (Restore / Delete Permanently / Empty), **Drive free/total space**, **First-letter type-ahead jump**, **Archive Contents preview**, **Recursive Subfolder Search (`Ctrl+Shift+F`)**, **Open With...**, and menu mnemonics (`_File`, `_Edit`, `_View`, `_Help`).
- **Task Manager (`Ctrl+Shift+Esc`)**: Pure-Rust `/proc` viewer sorted by memory with filter, system process toggle, and confirmed `SIGTERM`/`SIGKILL`.
- **Clipboard History (`Super+V`)**: Private local text history (`0600`, never logged) auto-capturing clipboard on open, `Enter` to copy back, `Delete` to remove, `Clear All`.
- **GitHub Actions CI**: `.github/workflows/ci.yml` runs `cargo test --locked` and `cargo build --release --locked`.
- **v0.2.0 Verification**: **32/32 unit tests passed**, release build `3.7 MB` with **0 errors, 0 warnings**, all **10 shortcuts** `[OK]` (zero conflicts), live AT-SPI audit **PASS** on `task-manager` (`614 ms`, 107 procs), `clipboard` (`633 ms`), `quick-settings` (`656 ms`, 7 headings incl. Mic/Brightness/BT devices), and `files` (`772 ms`, Recycle Bin + drive free space).

---

## v0.1.0 Baseline Summary

- **Complete Rust source code**: `src/` (12 backend/core modules + 5 UI modules)
- **Release binary**: `target/release/mintshell` (`3.0 MB`, stripped, `opt-level = "s"`, `lto = "thin"`)
- **Installed user-local binary**: `~/.local/bin/mintshell`
- **Project README**: `README.md`
- **Design spec**: `docs/superpowers/specs/2026-12-26-mintshell-design.md`
- **AT-SPI audit script**: `scripts/test_atspi.py`
- **Dependency list**: documented in `Cargo.toml` and `README.md` (6 direct Rust crates, zero extra C `-dev` deps beyond `libgtk-4-dev`)
- **Installation / Launch / Keyboard / Reset / Uninstall instructions**: `README.md`

## 2. Build & Unit Test Results

- `cargo check --tests`: **PASS** (0 errors, 0 warnings)
- `cargo test`: **PASS** (**20/20** unit tests passed in `0.00s`)
  - Markup stripping (`a11y`)
  - Volume clamping & `pactl` parsing (`audio`)
  - Config roundtrip, defaults, history deduplication (`config`)
  - `.desktop` parsing, `Hidden`/`NoDisplay`/`Screensaver`/`OnlyShowIn`/`NotShowIn` filtering, Exec field-code stripping, quoted tokenization without shell, search ranking (`launcher`)
  - Secret/password/PSK redaction & empty-secret termination (`logging`)
  - Wi-Fi security flag classification & AP deduplication/sorting (`network`)
  - Shortcut accelerator normalization, conflict & MintMenu `Super_L` warning detection, path quoting (`shortcuts`)
  - Battery duration formatting (`system_status`)
  - SNI entry parsing & SNI/XApp bridge deduplication (`tray`)
- `cargo build --release`: **PASS** (0 errors, 0 warnings, `12.35s` incremental / `1m 24s` clean)

## 3. Bugs Caught & Fixed During Testing

1. **Infinite recursion in `src/logging.rs::redact_secrets`**: After replacing `password=secret` with `password=[REDACTED]`, recursion re-matched from index 0 and overflowed the stack. Fixed with a single-pass cursor loop.
2. **Runtime `RefCell` panic in `src/ui/app_search.rs::populate`**: Calling `list_box.select_row(Some(&first))` synchronously fired `connect_row_selected` while `shown_apps` was still mutably borrowed. Fixed by releasing `RefCell` borrows before `select_row`; also added defensive `drop()` in `src/ui/quick_settings.rs`.
3. **Duplicate `blueman` tray item**: `xapp_sn_watcher` mirrored KDE StatusNotifierItem `:1.73/org/blueman/sni` under `org.x.StatusIcon.*`. Fixed with `deduplicate_tray_items`, preferring native `StatusNotifier`.
4. **XScreenSaver clutter in Application Search**: Search initially showed 351 entries including `/usr/share/applications/screensavers/*`. Fixed by skipping `screensavers/` directories, `Categories=Screensaver;`, non-MATE `OnlyShowIn`, and `NotShowIn=MATE` — reduced to **89** real desktop applications.

## 4. Live Functional, Reliability & Performance Results

### Performance (release binary)
- **AT-SPI window visible latency**:
  - `run`: `408 ms`
  - `search`: `395–531 ms`
  - `window-switcher`: `354 ms`
  - `quick-settings`: `348–401 ms` (`217 ms` without system D-Bus)
- **Memory (`VmRSS` while `quick-settings` open)**: `121.3 MiB` (0 MiB when closed — no background daemon)
- **Idle CPU (3s sample, `quick-settings` open)**: `0.00%`
- **NetworkManager Wi-Fi rescan latency** (`nmcli --rescan yes` reference): `2437 ms` (async in MintShell so UI never freezes)

### Reliability
- **Missing system D-Bus / NetworkManager** (`DBUS_SYSTEM_BUS_ADDRESS=unix:path=/nonexistent_mintshell_test`): `quick-settings` stayed alive with empty stderr, displayed `NetworkManager unavailable: Cannot connect to system D-Bus...` and `Bluetooth unavailable`, and passed AT-SPI audit.
- **Repeated open/close stress test**: 15 rapid open/close cycles across `run`, `search`, `window-switcher` — **0 crashes, 0 stderr**.
- **Shortcut backup/restore roundtrip**: `shortcuts install` registered `custom0..custom7` (`<Mod4>r/d/e/b/s/i/l/Tab`) with backup saved to `~/.config/mintshell/shortcuts_backup.json`; `shortcuts restore` emptied `/org/mate/desktop/keybindings/` completely; re-installed cleanly afterwards.
- **Active network & `Alt+Tab` safety**: Active Wi-Fi interface remained connected throughout; `org.mate.Marco.global-keybindings switch-windows` remained `'<Alt>Tab'`.
- **Invalid CLI subcommand**: `mintshell shortcuts bogus` exited cleanly with code `1` and helpful error text.
- **Log hygiene**: `~/.config/mintshell/mintshell.log` verified free of secrets/passwords (mode `0600`).

## 5. Accessibility Testing Report

Tested live on X11 with `scripts/test_atspi.py` (`python3-pyatspi 2.58.1`, `at-spi2-core 2.60.4`, `toolkit-accessibility=true`):

- **`run`**: `nodes=13, interactive=1` — **PASS**. Focus lands immediately in editable command entry; `Search Apps...`, `Cancel`, `Run` all exposed with names.
- **`search`**: `nodes=136, interactive=31` — **PASS**. Focus lands immediately in search entry; status bar reports `'Showing 30 of 89 applications.'`; all 30 visible rows and buttons expose accessible names.
- **`window-switcher`**: `nodes=22, interactive=6` — **PASS**. Lists 5 live X11 windows with `App — Title` labels; second window pre-selected & focused; `Cancel` and `Switch` exposed.
- **`quick-settings`**: `nodes=96, interactive=14, headings=6` — **PASS**. Headings (`Quick Settings & Notification Area`, `Wi-Fi & Network`, `Volume & Sound`, `Battery & Power`, `Bluetooth`, `Notification Area Items`), Wi-Fi SSIDs + signal + security + connection state, Volume slider (`'Volume 80%'`), Mute, Battery (`'Battery 100%, Fully charged'`), Power modes (`Balanced (active)`), Bluetooth (`'Bluetooth On (<host>)'`), deduplicated tray items (`blueman`, `mate-power-manager`, `mintreport`, `nm-applet`), and quick links all expose accessible names.

Note: `dbind-WARNING: AT-SPI: Error in GetItems ... /org/a11y/atspi/cache` is a harmless `pyatspi`/AT-SPI2 cache notice printed by the test client (not by MintShell).

**Manual Linda verification NOT automated**: Because this session cannot physically press global Super-key chords or listen to Linda's speech synthesizer, **live speech output and physical `Super+<key>` chord handling with Linda + MintMenu (`Super_L`) must be verified manually by the user**.

## 6. Feature Status Matrix

| Feature | Status | Notes |
|---|---|---|
| Core Rust project, config, redacted logging, error handling | Implemented and tested | 20/20 unit tests pass |
| MATE shortcut conflict check, backup, install, restore | Implemented and tested | Verified `install -> restore -> install`; `Alt+Tab` untouched |
| Global `Super+R/D/E/B/S/I/L/Tab` chord dispatch on X11 | Implemented but manually unverified | Registered in dconf `custom0..custom7`; must verify physically alongside MintMenu `Super_L` |
| Run dialog (`Super+R`) UI, focus, AT-SPI, command runner | Implemented and tested | Speech announcements & Up/Down history need manual Linda check |
| Show Desktop (`Super+D`) EWMH logic + fullscreen guard | Implemented, manually unverified | Compiled; not toggled during automated run to avoid minimizing active session |
| Quick Settings (`Super+B`) Wi-Fi status, scan, NM D-Bus | Implemented and tested | Live scan & AT-SPI verified; missing-NM fallback verified |
| Quick Settings Wi-Fi connect (open/saved/WPA password) & disconnect | Implemented but manually unverified | Skipped destructive disconnect on active Wi-Fi connection |
| Quick Settings Volume status (`pactl`) & UI slider/mute | Implemented and tested (read/AT-SPI) | Interactive audio change left for manual check |
| Quick Settings Battery & PowerProfiles & Bluetooth status | Implemented and tested (read/AT-SPI) | Toggle mutations left for manual check |
| Quick Settings Notification Area items (SNI + XApp, deduplicated) | Implemented and tested (read/AT-SPI) | `Enter` / `Shift+F10` activation needs manual check |
| Application Search (`Super+S`) `.desktop` index & AT-SPI | Implemented and tested | 89 clean apps; arrow nav & launch need manual Linda check |
| Accessible Window Switcher (`Super+Tab`) X11 enumeration & AT-SPI | Implemented and tested | 5 live windows listed; arrow switch needs manual check |
| Classic Windows-like File Manager (zip/compress/extract + context menu) | Implemented and tested (Phase 2) | `mintshell files` (`3.4 MB` binary, 25/25 unit tests incl. ZIP/7z/tar.gz roundtrip, encrypted ZIP 5ms non-hang check, AT-SPI PASS in `375 ms`, `0.00%` steady-state idle CPU, `121.4 MiB` RSS open); Caja left untouched as system default |

## 7. Known Limitations

1. **MintMenu `Super_L` coexistence**: `com.linuxmint.mintmenu` binds bare `Super_L`. Some X11 setups open MintMenu when releasing `Super` after a `Super+<key>` chord — test physically and adjust only if desired.
2. **`org.x.StatusIcon.mintupdate` D-Bus timeout**: During inspection, `mintupdate`'s `org.x.StatusIcon` properties call did not respond promptly. MintShell applies a strict `900 ms` timeout per tray item so Quick Settings stays responsive, meaning `mintupdate` may be omitted until it responds.
3. **Enterprise (802.1X) Wi-Fi**: Handled gracefully by directing the user to `Network Settings` (`nm-connection-editor`).
4. **Linda live speech testing & `object:announcement` gap**: Inspection of Linda `2026.3.1` (`NVDAObjects/AtSpi/__init__.py`) showed Linda does not handle GTK4's `object:announcement` AT-SPI signal. The Run dialog therefore uses a **modal accessible Error dialog** (with `DescribedBy` and focus landing on `OK`, matching Windows `Win+R`) in addition to the inline alert label, ensuring reliable error speech in Linda. Other dialogs' live speech announcements still benefit from manual verification with Linda.
5. **GTK4 memory footprint**: `~121 MiB` RSS while a dialog is open (standard GTK4 + Mesa/fontconfig baseline); `0 MiB` when closed.
6. **File manager**: `caja`, `engrampa`, `libcaja-engrampa.so`, `zip`, `unzip`, `7zip`, `unrar`, `tar`, and `python3-caja` are already installed. Replacing Caja was explicitly kept out of scope for v1; Phase 2 can add either Windows-style Caja context-menu actions or a standalone classic Explorer-like companion app.
