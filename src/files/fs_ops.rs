use std::env;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::UNIX_EPOCH;

use crate::error::{AppError, AppResult};
use crate::files::{FileItem, SidebarPlace, SortColumn, SortOrder, TrashEntry, archive};
use crate::log_info;

pub fn home_dir() -> PathBuf {
    env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"))
}

pub fn sidebar_places() -> Vec<SidebarPlace> {
    let home = home_dir();
    let mut places = vec![SidebarPlace {
        label: "Home".to_string(),
        path: home.clone(),
        is_trash: false,
    }];

    for folder in ["Desktop", "Documents", "Downloads", "Music", "Pictures", "Videos"] {
        let p = home.join(folder);
        if p.is_dir() {
            places.push(SidebarPlace {
                label: folder.to_string(),
                path: p,
                is_trash: false,
            });
        }
    }

    places.push(SidebarPlace {
        label: "Recycle Bin".to_string(),
        path: trash_files_dir(),
        is_trash: true,
    });

    let root_label = match drive_space_label(Path::new("/")) {
        Some(sp) => format!("Computer (/) — {sp}"),
        None => "Computer (/)".to_string(),
    };
    places.push(SidebarPlace {
        label: root_label,
        path: PathBuf::from("/"),
        is_trash: false,
    });

    // Discover mounted removable/extra drives (Windows "This PC" equivalent).
    let user = env::var("USER").unwrap_or_default();
    for root in [
        PathBuf::from("/run/media").join(&user),
        PathBuf::from("/media").join(&user),
    ] {
        if user.is_empty() || !root.is_dir() {
            continue;
        }
        if let Ok(entries) = fs::read_dir(&root) {
            let mut mounts: Vec<PathBuf> = entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .collect();
            mounts.sort();
            for m in mounts {
                let name = m
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| m.display().to_string());
                let label = match drive_space_label(&m) {
                    Some(sp) => format!("Drive: {name} — {sp}"),
                    None => format!("Drive: {name}"),
                };
                places.push(SidebarPlace {
                    label,
                    path: m,
                    is_trash: false,
                });
            }
        }
    }

    places
}

pub fn drive_space_label(path: &Path) -> Option<String> {
    let out = Command::new("df")
        .args(["-B1", "--output=avail,size"])
        .arg(path)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    parse_df_avail_total(&text).map(|(avail, total)| {
        format!("{} free of {}", format_size(avail), format_size(total))
    })
}

pub fn parse_df_avail_total(output: &str) -> Option<(u64, u64)> {
    let line = output.lines().nth(1)?;
    let mut parts = line.split_whitespace();
    let avail = parts.next()?.parse::<u64>().ok()?;
    let total = parts.next()?.parse::<u64>().ok()?;
    if total == 0 {
        return None;
    }
    Some((avail, total))
}

pub fn trash_root_dir() -> PathBuf {
    if let Some(xdg) = env::var_os("XDG_DATA_HOME")
        && !xdg.is_empty()
    {
        return PathBuf::from(xdg).join("Trash");
    }
    home_dir().join(".local/share/Trash")
}

pub fn trash_files_dir() -> PathBuf {
    trash_root_dir().join("files")
}

pub fn trash_info_dir() -> PathBuf {
    trash_root_dir().join("info")
}

pub fn list_trash() -> Vec<TrashEntry> {
    let files_dir = trash_files_dir();
    let info_dir = trash_info_dir();
    let Ok(rd) = fs::read_dir(&files_dir) else {
        return Vec::new();
    };
    let mut entries = Vec::new();
    for item in rd.flatten() {
        let name = item.file_name().to_string_lossy().to_string();
        let file_path = item.path();
        let info_path = info_dir.join(format!("{name}.trashinfo"));
        let info_raw = fs::read_to_string(&info_path).unwrap_or_default();
        let (orig, deleted_at) = parse_trashinfo(&info_raw, &home_dir());
        let meta = fs::symlink_metadata(&file_path).ok();
        let is_dir = meta.as_ref().map(|m| m.is_dir()).unwrap_or(false);
        let size_bytes = if is_dir {
            0
        } else {
            meta.as_ref().map(|m| m.len()).unwrap_or(0)
        };
        entries.push(TrashEntry {
            name,
            trash_file_path: file_path,
            trash_info_path: info_path,
            original_path: orig,
            deleted_at,
            is_dir,
            size_bytes,
        });
    }
    entries.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    entries
}

pub fn parse_trashinfo(content: &str, fallback_dir: &Path) -> (PathBuf, String) {
    let mut path = None;
    let mut deleted = String::new();
    for line in content.lines() {
        if let Some(rest) = line.strip_prefix("Path=") {
            if let Some(parsed) = crate::files::parse_dir_arg_raw_str(rest.trim()) {
                // XDG Trash allows relative paths for non-home volumes; resolve safely under fallback_dir.
                path = Some(if parsed.is_absolute() {
                    parsed
                } else {
                    fallback_dir.join(parsed)
                });
            }
        } else if let Some(rest) = line.strip_prefix("DeletionDate=") {
            deleted = rest.trim().replace('T', " ");
        }
    }
    (
        path.unwrap_or_else(|| fallback_dir.to_path_buf()),
        deleted,
    )
}

pub fn restore_trash_entry(entry: &TrashEntry) -> AppResult<PathBuf> {
    let dest = if entry.original_path.exists() {
        let parent = entry.original_path.parent().unwrap_or_else(|| Path::new("/"));
        unique_copy_path(parent, &entry.original_path)
    } else {
        entry.original_path.clone()
    };
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    move_single(&entry.trash_file_path, &dest)?;
    let _ = fs::remove_file(&entry.trash_info_path);
    log_info!("files", "Restored trash item to {}", dest.display());
    Ok(dest)
}

pub fn delete_trash_entry(entry: &TrashEntry) -> AppResult<()> {
    delete_permanently(&[entry.trash_file_path.clone()])?;
    let _ = fs::remove_file(&entry.trash_info_path);
    Ok(())
}

pub fn empty_trash() -> AppResult<usize> {
    let entries = list_trash();
    let mut count = 0usize;
    for e in entries {
        delete_trash_entry(&e)?;
        count += 1;
    }
    Ok(count)
}

/// Searches `root` recursively (case-insensitive substring), bounded for responsiveness.
pub fn search_recursive(root: &Path, query: &str, max_results: usize, max_depth: usize) -> Vec<PathBuf> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    let mut results = Vec::new();
    let mut stack = vec![(root.to_path_buf(), 0usize)];
    let mut visited = 0usize;
    const MAX_VISITED: usize = 40_000;

    while let Some((dir, depth)) = stack.pop() {
        if results.len() >= max_results || visited >= MAX_VISITED {
            break;
        }
        let Ok(rd) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            if results.len() >= max_results || visited >= MAX_VISITED {
                break;
            }
            visited += 1;
            let p = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            if name.to_ascii_lowercase().contains(&q) {
                results.push(p.clone());
            }
            if depth < max_depth
                && let Ok(ft) = entry.file_type()
                && ft.is_dir()
            {
                stack.push((p, depth + 1));
            }
        }
    }
    results.sort();
    results
}

pub fn open_with_app(desktop_file: &Path, target: &Path) -> AppResult<()> {
    Command::new("gio")
        .arg("launch")
        .arg(desktop_file)
        .arg(target)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| AppError::Launch(format!("Could not launch application: {e}")))?;
    Ok(())
}

pub fn list_directory(
    dir: &Path,
    show_hidden: bool,
    filter: &str,
    sort_col: SortColumn,
    sort_order: SortOrder,
) -> AppResult<Vec<FileItem>> {
    let rd = fs::read_dir(dir).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => {
            AppError::Io(format!("Folder not found: {}", dir.display()))
        }
        std::io::ErrorKind::PermissionDenied => {
            AppError::Io(format!("Permission denied opening {}", dir.display()))
        }
        _ => AppError::Io(format!("Cannot open {}: {e}", dir.display())),
    })?;

    let q = filter.trim().to_ascii_lowercase();
    let mut items = Vec::new();

    for entry in rd.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        let is_hidden = name.starts_with('.');
        if is_hidden && !show_hidden {
            continue;
        }
        if !q.is_empty() && !name.to_ascii_lowercase().contains(&q) {
            continue;
        }

        let sym_meta = fs::symlink_metadata(&path).ok();
        let is_symlink = sym_meta
            .as_ref()
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false);
        let meta = fs::metadata(&path).ok().or(sym_meta);

        let is_dir = meta.as_ref().map(|m| m.is_dir()).unwrap_or(false);
        let size_bytes = if is_dir {
            0
        } else {
            meta.as_ref().map(|m| m.len()).unwrap_or(0)
        };
        let modified_epoch = meta
            .as_ref()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let modified_text = format_epoch(modified_epoch);
        let type_label = classify_file_type(&path, is_dir).to_string();

        items.push(FileItem {
            name,
            path,
            is_dir,
            is_symlink,
            is_hidden,
            size_bytes,
            modified_epoch,
            modified_text,
            type_label,
        });
    }

    sort_items(&mut items, sort_col, sort_order);
    Ok(items)
}

pub fn sort_items(items: &mut [FileItem], col: SortColumn, order: SortOrder) {
    items.sort_by(|a, b| {
        // Classic Windows Explorer always keeps folders grouped ahead of files.
        let dir_cmp = b.is_dir.cmp(&a.is_dir);
        if dir_cmp != std::cmp::Ordering::Equal {
            return dir_cmp;
        }
        let field_cmp = match col {
            SortColumn::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
            SortColumn::Modified => a.modified_epoch.cmp(&b.modified_epoch),
            SortColumn::Type => a
                .type_label
                .to_lowercase()
                .cmp(&b.type_label.to_lowercase())
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())),
            SortColumn::Size => a
                .size_bytes
                .cmp(&b.size_bytes)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())),
        };
        match order {
            SortOrder::Asc => field_cmp,
            SortOrder::Desc => field_cmp.reverse(),
        }
    });
}

pub fn create_folder(parent: &Path, requested_name: &str) -> AppResult<PathBuf> {
    let name = validate_single_name(requested_name)?;
    let target = parent.join(&name);
    if target.exists() {
        return Err(AppError::Io(format!("'{name}' already exists.")));
    }
    fs::create_dir(&target)
        .map_err(|e| AppError::Io(format!("Could not create folder '{name}': {e}")))?;
    log_info!("files", "Created folder {}", target.display());
    Ok(target)
}

pub fn create_text_file(parent: &Path, requested_name: &str) -> AppResult<PathBuf> {
    let name = validate_single_name(requested_name)?;
    let target = parent.join(&name);
    if target.exists() {
        return Err(AppError::Io(format!("'{name}' already exists.")));
    }
    fs::write(&target, b"")
        .map_err(|e| AppError::Io(format!("Could not create file '{name}': {e}")))?;
    log_info!("files", "Created text file {}", target.display());
    Ok(target)
}

pub fn default_new_folder_name(parent: &Path) -> String {
    unique_entry_name(parent, "New folder", "")
}

pub fn default_new_text_name(parent: &Path) -> String {
    unique_entry_name(parent, "New Text Document", ".txt")
}

pub fn unique_entry_name(parent: &Path, stem: &str, ext: &str) -> String {
    let first = format!("{stem}{ext}");
    if !parent.join(&first).exists() {
        return first;
    }
    for n in 2..10_000 {
        let candidate = format!("{stem} ({n}){ext}");
        if !parent.join(&candidate).exists() {
            return candidate;
        }
    }
    format!("{stem} (copy){ext}")
}

pub fn unique_copy_path(dest_dir: &Path, src: &Path) -> PathBuf {
    let name = src
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "item".to_string());
    let candidate = dest_dir.join(&name);
    if !candidate.exists() {
        return candidate;
    }
    let (stem, ext) = if src.is_dir() {
        (name, String::new())
    } else {
        split_stem_ext(&name)
    };
    let copy_first = format!("{stem} - Copy{ext}");
    let p = dest_dir.join(&copy_first);
    if !p.exists() {
        return p;
    }
    for n in 2..10_000 {
        let next = format!("{stem} - Copy ({n}){ext}");
        let p = dest_dir.join(&next);
        if !p.exists() {
            return p;
        }
    }
    dest_dir.join(format!("{stem} - Copy (new){ext}"))
}

pub fn rename_item(path: &Path, new_name: &str) -> AppResult<PathBuf> {
    let clean = validate_single_name(new_name)?;
    let Some(parent) = path.parent() else {
        return Err(AppError::Io("Cannot rename the root directory.".to_string()));
    };
    let dest = parent.join(&clean);
    if dest == path {
        return Ok(dest);
    }
    if dest.exists() {
        return Err(AppError::Io(format!(
            "An item named '{clean}' already exists here."
        )));
    }
    fs::rename(path, &dest)
        .map_err(|e| AppError::Io(format!("Could not rename to '{clean}': {e}")))?;
    log_info!("files", "Renamed {} -> {}", path.display(), dest.display());
    Ok(dest)
}

pub fn move_to_trash(paths: &[PathBuf]) -> AppResult<usize> {
    if paths.is_empty() {
        return Ok(0);
    }
    let mut cmd = Command::new("gio");
    cmd.arg("trash");
    for p in paths {
        cmd.arg(p);
    }
    let out = cmd
        .stdin(Stdio::null())
        .output()
        .map_err(|e| AppError::Io(format!("Could not run gio trash: {e}")))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(AppError::Io(if err.is_empty() {
            "Failed to move item(s) to Trash.".to_string()
        } else {
            format!("Failed to move to Trash: {err}")
        }));
    }
    log_info!("files", "Moved {} item(s) to Trash", paths.len());
    Ok(paths.len())
}

pub fn delete_permanently(paths: &[PathBuf]) -> AppResult<usize> {
    let mut count = 0usize;
    for path in paths {
        let meta = fs::symlink_metadata(path)
            .map_err(|e| AppError::Io(format!("Cannot inspect {}: {e}", path.display())))?;
        if meta.is_dir() && !meta.file_type().is_symlink() {
            fs::remove_dir_all(path)
                .map_err(|e| AppError::Io(format!("Could not delete folder {}: {e}", path.display())))?;
        } else {
            fs::remove_file(path)
                .map_err(|e| AppError::Io(format!("Could not delete {}: {e}", path.display())))?;
        }
        count += 1;
    }
    log_info!("files", "Permanently deleted {count} item(s)");
    Ok(count)
}

#[cfg(test)]
pub fn paste_items(sources: &[PathBuf], dest_dir: &Path, is_cut: bool) -> AppResult<Vec<PathBuf>> {
    let (pasted, _moved, err) = paste_items_tracking(sources, dest_dir, is_cut);
    match err {
        Some(e) => Err(e),
        None => Ok(pasted),
    }
}

/// Pastes items and reports `(pasted_targets, moved_sources, optional_error)` so
/// callers can prune already-moved Cut entries on partial failures.
pub fn paste_items_tracking(
    sources: &[PathBuf],
    dest_dir: &Path,
    is_cut: bool,
) -> (Vec<PathBuf>, Vec<PathBuf>, Option<AppError>) {
    let mut pasted = Vec::new();
    let mut moved_sources = Vec::new();
    for src in sources {
        if fs::symlink_metadata(src).is_err() {
            return (
                pasted,
                moved_sources,
                Some(AppError::Io(format!(
                    "Source no longer exists: {}",
                    src.display()
                ))),
            );
        }
        let target = if is_cut {
            let Some(name) = src.file_name() else {
                return (
                    pasted,
                    moved_sources,
                    Some(AppError::Io("Invalid source filename.".to_string())),
                );
            };
            let direct = dest_dir.join(name);
            if direct == *src {
                moved_sources.push(src.clone());
                continue;
            }
            if fs::symlink_metadata(&direct).is_ok() {
                return (
                    pasted,
                    moved_sources,
                    Some(AppError::Io(format!(
                        "'{}' already exists in the destination folder.",
                        name.to_string_lossy()
                    ))),
                );
            }
            direct
        } else {
            unique_copy_path(dest_dir, src)
        };

        if let Err(e) = ensure_not_into_self(src, &target) {
            return (pasted, moved_sources, Some(e));
        }

        let op = if is_cut {
            move_single(src, &target)
        } else {
            copy_recursive(src, &target)
        };
        if let Err(e) = op {
            return (pasted, moved_sources, Some(e));
        }
        if is_cut {
            moved_sources.push(src.clone());
        }
        pasted.push(target);
    }
    (pasted, moved_sources, None)
}

fn ensure_not_into_self(src: &Path, target: &Path) -> AppResult<()> {
    if src.is_dir()
        && let (Ok(csrc), Some(tparent)) = (fs::canonicalize(src), target.parent())
        && let Ok(ctparent) = fs::canonicalize(tparent)
        && ctparent.starts_with(&csrc)
    {
        return Err(AppError::Io(format!(
            "Cannot copy or move folder '{}' into itself.",
            src.display()
        )));
    }
    Ok(())
}

fn move_single(src: &Path, dst: &Path) -> AppResult<()> {
    match fs::rename(src, dst) {
        Ok(()) => Ok(()),
        // Cross-device move (EXDEV = 18, e.g., BitLocker/NTFS <-> ext4).
        Err(e) if e.raw_os_error() == Some(18) => {
            let meta = fs::symlink_metadata(src)?;
            copy_recursive(src, dst)?;
            if meta.is_dir() && !meta.file_type().is_symlink() {
                fs::remove_dir_all(src)?;
            } else {
                fs::remove_file(src)?;
            }
            Ok(())
        }
        Err(e) => Err(AppError::Io(format!(
            "Could not move '{}': {e}",
            src.display()
        ))),
    }
}

pub fn copy_recursive(src: &Path, dst: &Path) -> AppResult<()> {
    let meta = fs::symlink_metadata(src)?;
    if meta.file_type().is_symlink() {
        let link_target = fs::read_link(src)?;
        std::os::unix::fs::symlink(link_target, dst)?;
        return Ok(());
    }
    if meta.is_dir() {
        fs::create_dir(dst)?;
        for entry in fs::read_dir(src)? {
            let entry = entry?;
            let child_src = entry.path();
            let child_dst = dst.join(entry.file_name());
            copy_recursive(&child_src, &child_dst)?;
        }
        Ok(())
    } else {
        fs::copy(src, dst)?;
        Ok(())
    }
}

pub fn properties_summary(path: &Path) -> AppResult<String> {
    let meta = fs::symlink_metadata(path)
        .map_err(|e| AppError::Io(format!("Cannot inspect {}: {e}", path.display())))?;
    let name = path
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| path.display().to_string());
    let is_dir = meta.is_dir();
    let mode = meta.permissions().mode() & 0o777;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| format_epoch(d.as_secs() as i64))
        .unwrap_or_default();

    let mut lines = vec![
        format!("Name: {name}"),
        format!("Type: {}", classify_file_type(path, is_dir)),
        format!("Location: {}", path.display()),
    ];

    if meta.file_type().is_symlink() {
        if let Ok(target) = fs::read_link(path) {
            lines.push(format!("Shortcut target: {}", target.display()));
        }
    }

    if is_dir && !meta.file_type().is_symlink() {
        let (items, bytes) = folder_totals(path, 50_000);
        lines.push(format!("Contents: {items} item(s), {}", format_size(bytes)));
    } else {
        lines.push(format!(
            "Size: {} ({} bytes)",
            format_size(meta.len()),
            meta.len()
        ));
    }

    if !mtime.is_empty() {
        lines.push(format!("Modified: {mtime}"));
    }
    lines.push(format!("Permissions (octal): {mode:o}"));
    Ok(lines.join("\n"))
}

fn folder_totals(root: &Path, cap: usize) -> (usize, u64) {
    let mut stack = vec![root.to_path_buf()];
    let mut count = 0usize;
    let mut bytes = 0u64;
    while let Some(dir) = stack.pop() {
        let Ok(rd) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            if count >= cap {
                return (count, bytes);
            }
            count += 1;
            let p = entry.path();
            if let Ok(m) = fs::symlink_metadata(&p) {
                if m.is_dir() && !m.file_type().is_symlink() {
                    stack.push(p);
                } else {
                    bytes = bytes.saturating_add(m.len());
                }
            }
        }
    }
    (count, bytes)
}

pub fn validate_single_name(name: &str) -> AppResult<String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(AppError::Io("Name cannot be empty.".to_string()));
    }
    if trimmed == "." || trimmed == ".." || trimmed.contains('/') || trimmed.contains('\0') {
        return Err(AppError::Io(
            "Name cannot be '.' or '..' or contain '/'.".to_string(),
        ));
    }
    Ok(trimmed.to_string())
}

pub fn open_with_default_app(path: &Path) -> AppResult<()> {
    Command::new("xdg-open")
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| AppError::Launch(format!("Could not open '{}': {e}", path.display())))?;
    Ok(())
}

pub fn open_terminal_here(dir: &Path) -> AppResult<()> {
    let arg = format!("--working-directory={}", dir.display());
    Command::new("mate-terminal")
        .arg(arg)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| AppError::Launch(format!("Could not open terminal: {e}")))?;
    Ok(())
}

pub fn open_in_engrampa(archive_path: &Path) -> AppResult<()> {
    Command::new("engrampa")
        .arg(archive_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| AppError::Launch(format!("Could not open Archive Manager: {e}")))?;
    Ok(())
}

pub fn format_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if bytes < 1024 {
        format!("{bytes} B")
    } else if b < MB {
        format!("{:.1} KB", b / KB)
    } else if b < GB {
        format!("{:.1} MB", b / MB)
    } else {
        format!("{:.2} GB", b / GB)
    }
}

pub fn format_epoch(secs: i64) -> String {
    if secs <= 0 {
        return String::new();
    }
    gtk4::glib::DateTime::from_unix_local(secs)
        .ok()
        .and_then(|dt| dt.format("%Y-%m-%d %H:%M").ok())
        .map(|g| g.to_string())
        .unwrap_or_default()
}

pub fn classify_file_type(path: &Path, is_dir: bool) -> &'static str {
    if is_dir {
        return "File folder";
    }
    if archive::is_supported_archive(path) {
        let lower = path
            .file_name()
            .map(|n| n.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        if lower.ends_with(".zip") {
            return "ZIP archive";
        }
        if lower.ends_with(".7z") {
            return "7-Zip archive";
        }
        if lower.ends_with(".rar") {
            return "RAR archive";
        }
        return "Compressed archive";
    }
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .as_deref()
    {
        Some("txt" | "md" | "log" | "csv" | "ini" | "cfg" | "conf") => "Text document",
        Some("pdf") => "PDF document",
        Some("doc" | "docx" | "odt" | "rtf") => "Word document",
        Some("xls" | "xlsx" | "ods") => "Spreadsheet",
        Some("ppt" | "pptx" | "odp") => "Presentation",
        Some("png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg") => "Image file",
        Some("mp3" | "wav" | "ogg" | "flac" | "m4a" | "opus" | "aac") => "Audio file",
        Some("mp4" | "mkv" | "avi" | "webm" | "mov") => "Video file",
        Some("rs" | "py" | "js" | "ts" | "c" | "cpp" | "h" | "sh" | "json" | "toml" | "xml" | "html" | "css") => {
            "Source file"
        }
        Some("deb") => "Debian package",
        Some("iso") => "Disk image",
        Some("desktop") => "Application shortcut",
        Some(_) => "File",
        None => "File",
    }
}

pub fn split_stem_ext(name: &str) -> (String, String) {
    if let Some(dot) = name.rfind('.')
        && dot > 0
    {
        (name[..dot].to_string(), name[dot..].to_string())
    } else {
        (name.to_string(), String::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_tmp(tag: &str) -> PathBuf {
        let p = env::temp_dir().join(format!("mintshell_files_test_{}_{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn validates_names_and_generates_unique_names() {
        assert!(validate_single_name("").is_err());
        assert!(validate_single_name("a/b").is_err());
        assert!(validate_single_name("..").is_err());
        assert_eq!(validate_single_name("Notes.txt").unwrap(), "Notes.txt");

        let dir = mk_tmp("unique");
        assert_eq!(default_new_folder_name(&dir), "New folder");
        fs::create_dir(dir.join("New folder")).unwrap();
        assert_eq!(default_new_folder_name(&dir), "New folder (2)");

        fs::write(dir.join("doc.txt"), b"hi").unwrap();
        assert_eq!(
            unique_copy_path(&dir, &dir.join("doc.txt"))
                .file_name()
                .unwrap(),
            "doc - Copy.txt"
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn copy_rename_delete_and_self_copy_guard() {
        let dir = mk_tmp("crud");
        let folder = create_folder(&dir, "alpha").unwrap();
        let file = create_text_file(&folder, "a.txt").unwrap();
        fs::write(&file, b"hello").unwrap();

        let renamed = rename_item(&file, "b.txt").unwrap();
        assert!(renamed.exists());

        let copied = paste_items(&[folder.clone()], &dir, false).unwrap();
        assert_eq!(copied.len(), 1);
        assert!(copied[0].join("b.txt").exists());

        let sub = create_folder(&folder, "inside").unwrap();
        assert!(paste_items(&[folder.clone()], &sub, false).is_err());

        assert_eq!(delete_permanently(&copied).unwrap(), 1);
        assert!(!copied[0].exists());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn formats_sizes_and_classifies_types() {
        assert_eq!(format_size(512), "512 B");
        assert_eq!(format_size(2048), "2.0 KB");
        assert_eq!(classify_file_type(Path::new("a.zip"), false), "ZIP archive");
        assert_eq!(classify_file_type(Path::new("docs"), true), "File folder");
        assert_eq!(
            classify_file_type(Path::new("archive.tar.gz"), false),
            "Compressed archive"
        );
    }

    #[test]
    fn parses_df_and_trashinfo_and_searches_recursively() {
        assert_eq!(
            parse_df_avail_total("      Avail        Size\n66211549184 107373129728\n"),
            Some((66_211_549_184, 107_373_129_728))
        );
        let (orig, del) = parse_trashinfo(
            "[Trash Info]\nPath=/tmp/My%20File.txt\nDeletionDate=2026-12-26T05:30:00\n",
            Path::new("/tmp"),
        );
        assert_eq!(orig, PathBuf::from("/tmp/My File.txt"));
        assert_eq!(del, "2026-12-26 05:30:00");
        let (rel_orig, _) = parse_trashinfo("[Trash Info]\nPath=docs/a.txt\n", Path::new("/home/u"));
        assert_eq!(rel_orig, PathBuf::from("/home/u/docs/a.txt"));

        let dir = mk_tmp("recsearch");
        let sub = dir.join("nested");
        fs::create_dir_all(&sub).unwrap();
        fs::write(sub.join("NeedleDoc.txt"), b"x").unwrap();
        let hits = search_recursive(&dir, "needle", 50, 5);
        assert_eq!(hits.len(), 1);
        assert!(hits[0].ends_with("NeedleDoc.txt"));
        let _ = fs::remove_dir_all(dir);
    }
}
