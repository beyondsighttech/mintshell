pub mod archive;
pub mod fs_ops;
pub mod ui;

use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortColumn {
    Name,
    Modified,
    Type,
    Size,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortOrder {
    Asc,
    Desc,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipboardMode {
    Copy,
    Cut,
}

#[derive(Debug, Clone)]
pub struct ClipboardState {
    pub mode: ClipboardMode,
    pub paths: Vec<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct FileItem {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub is_hidden: bool,
    pub size_bytes: u64,
    pub modified_epoch: i64,
    pub modified_text: String,
    pub type_label: String,
}

impl FileItem {
    pub fn display_size(&self) -> String {
        if self.is_dir {
            String::new()
        } else {
            fs_ops::format_size(self.size_bytes)
        }
    }

    pub fn accessible_label(&self) -> String {
        let mut parts = vec![self.name.clone()];
        parts.push(self.type_label.clone());
        if !self.is_dir {
            parts.push(fs_ops::format_size(self.size_bytes));
        }
        if !self.modified_text.is_empty() {
            parts.push(format!("Modified {}", self.modified_text));
        }
        if self.is_symlink {
            parts.push("Shortcut".to_string());
        }
        if self.is_hidden {
            parts.push("Hidden".to_string());
        }
        parts.join(", ")
    }
}

#[derive(Debug, Clone)]
pub struct SidebarPlace {
    pub label: String,
    pub path: PathBuf,
    pub is_trash: bool,
}

#[derive(Debug, Clone)]
pub struct TrashEntry {
    pub name: String,
    pub trash_file_path: PathBuf,
    pub trash_info_path: PathBuf,
    pub original_path: PathBuf,
    pub deleted_at: String,
    pub is_dir: bool,
    pub size_bytes: u64,
}

impl TrashEntry {
    pub fn accessible_label(&self) -> String {
        let kind = if self.is_dir { "Folder" } else { "File" };
        let size = if self.is_dir {
            String::new()
        } else {
            format!(", {}", fs_ops::format_size(self.size_bytes))
        };
        let orig = self.original_path.display();
        if self.deleted_at.is_empty() {
            format!("{}, {kind}{size}, Originally {orig}", self.name)
        } else {
            format!(
                "{}, {kind}{size}, Deleted {}, Originally {orig}",
                self.name, self.deleted_at
            )
        }
    }
}

pub fn open(app: &gtk4::Application, initial_path: Option<PathBuf>) {
    ui::open(app, initial_path);
}

/// Parses a CLI path or `file://` URI (as passed by `xdg-open` / MIME handlers).
pub fn parse_dir_arg(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let path_str = if let Some(rest) = trimmed.strip_prefix("file://localhost/") {
        format!("/{}", percent_decode(rest))
    } else if let Some(rest) = trimmed.strip_prefix("file://") {
        percent_decode(rest)
    } else if trimmed == "~" {
        return Some(fs_ops::home_dir());
    } else if let Some(rest) = trimmed.strip_prefix("~/") {
        return Some(fs_ops::home_dir().join(rest));
    } else {
        trimmed.to_string()
    };

    let p = PathBuf::from(path_str);
    if p.is_dir() {
        Some(p)
    } else if p.exists() {
        p.parent().map(PathBuf::from)
    } else {
        None
    }
}

pub(crate) fn parse_dir_arg_raw_str(raw: &str) -> Option<PathBuf> {
    if raw.is_empty() {
        return None;
    }
    let decoded = percent_decode(raw);
    Some(PathBuf::from(decoded))
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(h), Some(l)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            out.push((h << 4) | l);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_percent_encoded_file_uris() {
        assert_eq!(percent_decode("/tmp/My%20Docs/a%2Bb"), "/tmp/My Docs/a+b");
        assert_eq!(parse_dir_arg("   "), None);
        assert_eq!(
            parse_dir_arg("file:///"),
            Some(PathBuf::from("/"))
        );
        assert_eq!(
            parse_dir_arg("file://localhost/"),
            Some(PathBuf::from("/"))
        );
    }
}
