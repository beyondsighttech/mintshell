# MintShell Design Specification

Date: 2026-12-26  
Target: Linux Mint 27 (Adrien) MATE, X11, Linda Screen Reader (`2026.3.1`)

## Intent & Goals

MintShell is a lightweight, keyboard-first, screen-reader-accessible desktop companion for users transitioning from Windows to Linux Mint MATE. It runs strictly on top of MATE without replacing Marco, Caja, MintMenu, `mate-control-center`, or the login manager.

Goals:
- Familiar Windows-style global shortcuts (`Super+R/D/E/B/S/I/L/Tab`), preserving MATE `Alt+Tab`.
- Accessible `Super+B` Notification Area & Quick Settings hub covering Wi-Fi (NetworkManager D-Bus), Volume (PipeWire/PulseAudio), Battery & Power Profiles (UPower), Bluetooth (BlueZ), and live System Tray items (KDE StatusNotifier + XApp StatusIcon), plus Clock/Date and quick links to MATE tools.
- Accessible `Super+R` Run dialog, `Super+S` Application Search, `Super+D` Show Desktop, and `Super+Tab` Window Switcher.
- Full AT-SPI accessibility (names, roles, states, focus order, live announcements via GTK4 `Accessible::announce()`, focus restoration on close) tested against live AT-SPI and Linda where possible.
- Zero root privileges, zero system file edits, zero password logging, reversible shortcut registration with backup/restore.

Non-goals (v1):
- Replacing MATE, MintMenu, Caja, Marco, or `mate-control-center`.
- Custom taskbar, custom Start Menu, or login manager modification.
- Automatic login autostart registration without explicit user approval.
- Custom file manager (deferred as a separate Phase 2 decision — see note below).

Note on Classic Windows File Manager request:
Caja `1.26.4`, `engrampa 1.28.2`, `libcaja-engrampa.so`, `zip`, `unzip`, `7zip 26.00`, `unrar`, `tar`, and `python3-caja` are already installed. To honor both the safety rule (not replacing Caja) and the user's request for a classic Windows-like file manager with zip/compress/extract and Windows-style context menu, v1 keeps `Super+E` launching `caja` and presents Phase 2 options (Caja Windows-style context menu extension vs. standalone classic Explorer-like companion app) after v1 is verified.

## Constraints

- OS: Linux Mint 27 (Ubuntu 26.04 `resolute`), kernel `7.0.0-48-generic`, X11 (`DISPLAY=:0`)
- Toolchain: `rustc 1.93.1`, `cargo 1.93.1`, `gtk4 4.22.4` (`libgtk-4-dev`), `glib 2.88.0`
- Screen reader: Linda `2026.3.1` + `linda-keyd` + `at-spi2-core 2.60.4` (`toolkit-accessibility=true`)
- Existing `Super_L` binding: `com.linuxmint.mintmenu hot-key = 'Super_L'` (must be checked for X11 chord interactions)
- Active Wi-Fi connection must never be disconnected during automated testing

## Approaches Considered

1. **Selected — Rust + `gtk4-rs` directly + `zbus` v5 (pure Rust D-Bus) + `x11rb` (pure Rust X11) + MATE custom keybindings**
   - Small dependency tree (6 direct crates), zero extra C `-dev` libraries beyond `libgtk-4-dev`.
   - Direct GTK4 4.14+ accessibility control (`Accessible::announce()`, roles, states, relations).
   - No always-running X11 passive key grabber daemon; avoids conflicts with `linda-keyd`, `marco`, and `mintmenu`.
   - Single-instance `gtk4::Application` (`org.mintshell.App`) invoked via CLI actions (`run`, `search`, `quick-settings`, `window-switcher`, `show-desktop`, `lock`, `shortcuts ...`).
2. **Rust + `relm4` + `gtk4-rs` + `zbus` + `x11rb`**
   - More dependencies and compile overhead for four small dialogs; version lag risk against GTK 4.22.
3. **Permanent X11 passive key-grabbing daemon + GTK4 UI**
   - Higher risk of grab races with `marco`, `mintmenu` (`Super_L`), and Linda (`_LINDA_KEY_GUARD`).

## Architecture & Modules

- `src/main.rs` — CLI parsing, `gtk4::Application` single-instance dispatch, action routing.
- `src/error.rs` — Typed error enum and user-friendly accessible messages.
- `src/logging.rs` — Lightweight file/stderr logger with secret/password redaction and size cap.
- `src/config.rs` — XDG config (`~/.config/mintshell/config.json`), run history, shortcut backup, reset support.
- `src/a11y.rs` — GTK4 accessible name/description/role/relation helpers, `announce()` wrapper, status label helper.
- `src/shortcuts.rs` — MATE Marco/media-keys/mintmenu inspection, conflict normalization & detection, backup/install/restore via `dconf`.
- `src/launcher.rs` — `.desktop` entry parser & search index, safe command tokenization & direct process spawning (no shell injection).
- `src/window_mgr.rs` — `x11rb` EWMH window list, active window capture/restore, `_NET_ACTIVE_WINDOW`, `_NET_SHOWING_DESKTOP` (respects fullscreen).
- `src/network.rs` — `zbus` blocking client (worker thread + `async-channel`) for NetworkManager: status, Wi-Fi toggle, async scan, AP dedup/ranking, connect (open/saved/PSK without logging secrets), disconnect.
- `src/audio.rs` — Background worker calling `pactl` (PipeWire-Pulse) for default sink volume, mute toggle, safe clamped adjustments.
- `src/system_status.rs` — `zbus` worker for UPower battery/AC, PowerProfiles, BlueZ adapter status/toggle, `org.mate.ScreenSaver` lock.
- `src/tray.rs` — `zbus` worker with strict per-item timeouts reading `org.kde.StatusNotifierWatcher` (`StatusNotifierItem`) and `org.x.StatusIcon.*` items, stripping markup, exposing Activate / SecondaryActivate.
- `src/ui/` — `mod.rs`, `run_dialog.rs`, `app_search.rs`, `quick_settings.rs`, `window_switcher.rs`.

## Verification Strategy

- `cargo check`, `cargo test` (unit tests for config, redaction, shortcut conflict detection, `.desktop` parsing, command tokenization, markup stripping, volume parsing, AP deduplication/sorting, mock/error paths), `cargo build --release`.
- Live functional verification on X11 (preserving active Wi-Fi `wlo1`).
- Automated AT-SPI tree inspection via `scripts/test_atspi.py` using `python3-pyatspi`.
- Performance measurements (startup time, idle CPU, RSS memory, Wi-Fi scan latency).
- Honest documentation of anything requiring manual Linda speech/key verification.
