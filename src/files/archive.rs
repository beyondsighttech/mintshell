use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::error::{AppError, AppResult};
use crate::files::fs_ops;
use crate::log_info;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveFormat {
    Zip,
    SevenZ,
    TarGz,
}

impl ArchiveFormat {
    pub fn extension(self) -> &'static str {
        match self {
            ArchiveFormat::Zip => ".zip",
            ArchiveFormat::SevenZ => ".7z",
            ArchiveFormat::TarGz => ".tar.gz",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            ArchiveFormat::Zip => "ZIP",
            ArchiveFormat::SevenZ => "7z",
            ArchiveFormat::TarGz => "tar.gz",
        }
    }
}

pub fn is_supported_archive(path: &Path) -> bool {
    let lower = path
        .file_name()
        .map(|s| s.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    [
        ".zip", ".7z", ".tar", ".tar.gz", ".tgz", ".tar.bz2", ".tbz2", ".tar.xz", ".txz",
        ".tar.zst", ".rar",
    ]
    .iter()
    .any(|ext| lower.ends_with(ext))
}

pub fn is_tar_family(path: &Path) -> bool {
    let lower = path
        .file_name()
        .map(|s| s.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    [
        ".tar", ".tar.gz", ".tgz", ".tar.bz2", ".tbz2", ".tar.xz", ".txz", ".tar.zst",
    ]
    .iter()
    .any(|ext| lower.ends_with(ext))
}

/// Removes compound extensions like `.tar.gz` cleanly when picking a folder name.
pub fn archive_stem(path: &Path) -> String {
    let name = path
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "extracted".to_string());
    let lower = name.to_ascii_lowercase();
    for ext in [
        ".tar.gz", ".tar.bz2", ".tar.xz", ".tar.zst", ".tgz", ".tbz2", ".txz", ".zip", ".7z",
        ".tar", ".rar",
    ] {
        if lower.ends_with(ext) && name.len() > ext.len() {
            return name[..name.len() - ext.len()].to_string();
        }
    }
    name
}

pub fn suggest_archive_path(parent_dir: &Path, items: &[PathBuf], format: ArchiveFormat) -> PathBuf {
    let base_stem = if items.len() == 1 {
        let name = items[0]
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "Archive".to_string());
        if items[0].is_dir() {
            name
        } else {
            fs_ops::split_stem_ext(&name).0
        }
    } else {
        parent_dir
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Archive".to_string())
    };
    let unique = fs_ops::unique_entry_name(parent_dir, &base_stem, format.extension());
    parent_dir.join(unique)
}

pub fn compress_items(
    parent_dir: &Path,
    items: &[PathBuf],
    format: ArchiveFormat,
    output_path: &Path,
) -> AppResult<PathBuf> {
    if items.is_empty() {
        return Err(AppError::Io("Select at least one file or folder to compress.".to_string()));
    }
    if output_path.exists() {
        return Err(AppError::Io(format!(
            "Archive '{}' already exists.",
            output_path.display()
        )));
    }

    let mut rel_names = Vec::with_capacity(items.len());
    for item in items {
        let name = item
            .file_name()
            .ok_or_else(|| AppError::Io("Invalid item path for compression.".to_string()))?
            .to_string_lossy()
            .to_string();
        // Guard filenames starting with `-` against option parsing.
        if name.starts_with('-') {
            rel_names.push(format!("./{name}"));
        } else {
            rel_names.push(name);
        }
    }

    let out_str = output_path.to_string_lossy().to_string();
    let mut cmd = match format {
        ArchiveFormat::Zip => {
            let mut c = Command::new("zip");
            c.arg("-r").arg(&out_str).arg("--").args(&rel_names);
            c
        }
        ArchiveFormat::SevenZ => {
            let mut c = Command::new("7z");
            c.arg("a").arg("-t7z").arg("-bd").arg(&out_str).arg("--").args(&rel_names);
            c
        }
        ArchiveFormat::TarGz => {
            let mut c = Command::new("tar");
            c.arg("-czf").arg(&out_str).arg("--").args(&rel_names);
            c
        }
    };

    let output = cmd
        .current_dir(parent_dir)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| AppError::Launch(format!("Could not run {} tool: {e}", format.display_name())))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        let detail = if !stderr.is_empty() { stderr } else { stdout };
        return Err(AppError::Io(format!(
            "Failed to create {} archive: {}",
            format.display_name(),
            if detail.is_empty() { "unknown error" } else { &detail }
        )));
    }

    log_info!(
        "archive",
        "Created {} archive '{}' from {} item(s)",
        format.display_name(),
        output_path.display(),
        items.len()
    );
    Ok(output_path.to_path_buf())
}

pub fn extract_archive(
    archive_path: &Path,
    dest_dir: &Path,
    password: Option<&str>,
) -> AppResult<PathBuf> {
    if !archive_path.is_file() {
        return Err(AppError::Io(format!(
            "Archive not found: {}",
            archive_path.display()
        )));
    }
    fs::create_dir_all(dest_dir)
        .map_err(|e| AppError::Io(format!("Could not create extract folder: {e}")))?;

    let output = if is_tar_family(archive_path) {
        Command::new("tar")
            .arg("-xf")
            .arg(archive_path)
            .arg("-C")
            .arg(dest_dir)
            .stdin(Stdio::null())
            .output()
            .map_err(|e| AppError::Launch(format!("Could not run tar: {e}")))?
    } else {
        // Always pass -p (empty when no password) so 7z fails immediately instead of hanging stdin.
        let pw_arg = format!("-p{}", password.unwrap_or(""));
        let out_arg = format!("-o{}", dest_dir.display());
        Command::new("7z")
            .arg("x")
            .arg("-y")
            .arg("-bd")
            .arg(&pw_arg)
            .arg(&out_arg)
            .arg("--")
            .arg(archive_path)
            .stdin(Stdio::null())
            .output()
            .map_err(|e| AppError::Launch(format!("Could not run 7z: {e}")))?
    };

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let combined = format!("{stderr}\n{stdout}").to_ascii_lowercase();
        if combined.contains("wrong password")
            || combined.contains("can not open encrypted archive")
            || combined.contains("password")
        {
            return Err(AppError::AuthFailed(
                "This archive is password-protected or the password was incorrect.".to_string(),
            ));
        }
        let detail = stderr.trim();
        return Err(AppError::Io(format!(
            "Extraction failed: {}",
            if detail.is_empty() {
                stdout.trim()
            } else {
                detail
            }
        )));
    }

    log_info!(
        "archive",
        "Extracted '{}' into '{}'",
        archive_path.display(),
        dest_dir.display()
    );
    Ok(dest_dir.to_path_buf())
}

/// Lists archive entries without extracting, failing cleanly on encrypted archives.
pub fn list_archive_contents(archive_path: &Path, limit: usize) -> AppResult<Vec<String>> {
    if !archive_path.is_file() {
        return Err(AppError::Io(format!(
            "Archive not found: {}",
            archive_path.display()
        )));
    }

    let output = if is_tar_family(archive_path) {
        Command::new("tar")
            .arg("-tf")
            .arg(archive_path)
            .stdin(Stdio::null())
            .output()
            .map_err(|e| AppError::Launch(format!("Could not run tar: {e}")))?
    } else {
        Command::new("7z")
            .arg("l")
            .arg("-ba")
            .arg("-p")
            .arg("--")
            .arg(archive_path)
            .stdin(Stdio::null())
            .output()
            .map_err(|e| AppError::Launch(format!("Could not run 7z: {e}")))?
    };

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let combined = format!("{stderr}\n{stdout}").to_ascii_lowercase();
        if combined.contains("password") || combined.contains("encrypted") {
            return Err(AppError::AuthFailed(
                "This archive is password-protected; extract it to enter the password.".to_string(),
            ));
        }
        return Err(AppError::Io(format!(
            "Could not list archive contents: {}",
            stderr.trim()
        )));
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let entries: Vec<String> = if is_tar_family(archive_path) {
        stdout
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .take(limit)
            .map(ToString::to_string)
            .collect()
    } else {
        // `7z l -ba` prints fixed columns where the relative path starts after column 53.
        stdout
            .lines()
            .filter_map(|l| {
                let name = if l.len() > 53 && l.is_char_boundary(53) {
                    l[53..].trim()
                } else {
                    l.trim()
                };
                if name.is_empty() {
                    None
                } else {
                    Some(name.to_string())
                }
            })
            .take(limit)
            .collect()
    };

    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_tmp(tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("mintshell_arch_test_{}_{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn recognizes_archives_and_strips_compound_extensions() {
        assert!(is_supported_archive(Path::new("foo.zip")));
        assert!(is_supported_archive(Path::new("foo.7Z")));
        assert!(is_supported_archive(Path::new("foo.tar.gz")));
        assert!(!is_supported_archive(Path::new("notes.txt")));
        assert_eq!(archive_stem(Path::new("backup.tar.gz")), "backup");
        assert_eq!(archive_stem(Path::new("photos.zip")), "photos");
    }

    #[test]
    fn roundtrips_zip_7z_and_tar_gz() {
        let dir = mk_tmp("roundtrip");
        let src_dir = dir.join("my folder");
        fs::create_dir(&src_dir).unwrap();
        fs::write(src_dir.join("hello.txt"), b"mintshell archive test").unwrap();

        for fmt in [ArchiveFormat::Zip, ArchiveFormat::SevenZ, ArchiveFormat::TarGz] {
            let arch = suggest_archive_path(&dir, &[src_dir.clone()], fmt);
            compress_items(&dir, &[src_dir.clone()], fmt, &arch).unwrap();
            assert!(arch.is_file(), "archive missing for {fmt:?}");

            let dest = dir.join(format!("out_{}", fmt.display_name().replace('.', "_")));
            extract_archive(&arch, &dest, None).unwrap();
            let data = fs::read_to_string(dest.join("my folder/hello.txt")).unwrap();
            assert_eq!(data, "mintshell archive test");

            let contents = list_archive_contents(&arch, 50).unwrap();
            assert!(
                contents.iter().any(|e| e.contains("hello.txt")),
                "preview missing hello.txt for {fmt:?}: {contents:?}"
            );
        }
        let _ = fs::remove_dir_all(dir);
    }
}
