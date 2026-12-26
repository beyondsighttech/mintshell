use std::env;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::UNIX_EPOCH;

use crate::error::{AppError, AppResult};
use crate::files::{FileItem, SidebarPlace, SortColumn, SortOrder, archive};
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
    }];

    for folder in ["Desktop", "Documents", "Downloads", "Music", "Pictures", "Videos"] {
        let p = home.join(folder);
        if p.is_dir() {
            places.push(SidebarPlace {
                label: folder.to_string(),
                path: p,
            });
        }
    }

    places.push(SidebarPlace {
        label: "Computer (/)".to_string(),
        path: PathBuf::from("/"),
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
                places.push(SidebarPlace {
                    label: format!("Drive: {name}"),
                    path: m,
                });
            }
        }
    }

    places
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

pub fn paste_items(sources: &[PathBuf], dest_dir: &Path, is_cut: bool) -> AppResult<Vec<PathBuf>> {
    let mut pasted = Vec::new();
    for src in sources {
        if !src.exists() {
            return Err(AppError::Io(format!(
                "Source no longer exists: {}",
                src.display()
            )));
        }
        let target = if is_cut {
            let name = src
                .file_name()
                .ok_or_else(|| AppError::Io("Invalid source filename.".to_string()))?;
            let direct = dest_dir.join(name);
            if direct == *src {
                continue;
            }
            if direct.exists() {
                return Err(AppError::Io(format!(
                    "'{}' already exists in the destination folder.",
                    name.to_string_lossy()
                )));
            }
            direct
        } else {
            unique_copy_path(dest_dir, src)
        };

        ensure_not_into_self(src, &target)?;

        if is_cut {
            move_single(src, &target)?;
        } else {
            copy_recursive(src, &target)?;
        }
        pasted.push(target);
    }
    Ok(pasted)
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
            copy_recursive(src, dst)?;
            if src.is_dir() {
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
}
