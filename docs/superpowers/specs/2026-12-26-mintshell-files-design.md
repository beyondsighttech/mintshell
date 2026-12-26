# MintShell Files (Phase 2) Design

Date: 2026-12-26  
Scope: Standalone classic Windows Explorer-style file manager companion inside `mintshell` (`mintshell files [PATH]`).

## Goals & Constraints

- Does **NOT** replace Caja as the system default file manager (`xdg-mime` untouched).
- Lightweight, keyboard-first, Linda/AT-SPI accessible GTK4 UI matching classic Windows Explorer patterns:
  - Classic menu bar (`File`, `Edit`, `View`, `Help`), Back/Forward/Up/Refresh toolbar, Address bar (`Alt+D`/`Ctrl+L`), Search filter (`Ctrl+F`), Quick Access & Drives sidebar, detailed accessible file list, status bar.
  - Classic Windows context menu (`Shift+F10`, `Menu` key, right-click): Open, Open Terminal Here, Extract All..., Extract Here, Open Archive (Engrampa), Compress to ZIP / 7z / tar.gz, Cut, Copy, Paste, Delete (Recycle Bin via `gio trash`), Delete Permanently (`Shift+Delete` with confirmation), Rename (`F2`), Properties (`Alt+Enter`), New Folder (`Ctrl+Shift+N`), New Text Document, Refresh (`F5`), Show Hidden (`Ctrl+H`), Sort options.
- Supports `.zip`, `.7z`, `.tar`, `.tar.gz`, `.tgz`, `.tar.bz2`, `.tar.xz`, `.tar.zst`, and `.rar` extraction plus `.zip`, `.7z`, and `.tar.gz` compression using installed tools (`zip`, `7z`, `tar`) via direct argv spawning (never shell strings).
- Encrypted archives fail cleanly without hanging stdin, prompting via masked password dialog without logging secrets.
- Cross-filesystem Move falls back from `rename` to recursive copy + delete (handles NTFS/BitLocker <-> ext4 cleanly).
- Never overwrites existing files silently on copy/paste/rename/compress.
- All filesystem and archive tasks run on background worker threads with polite/assertive AT-SPI announcements.
