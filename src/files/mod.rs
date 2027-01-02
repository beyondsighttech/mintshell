pub mod archive;
pub mod clipboard;
pub mod fs_ops;
pub mod ui;

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::config::Verbosity;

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ClipboardMode {
    Copy,
    Cut,
}

#[derive(Debug, Clone, PartialEq, Eq)]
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

    pub fn accessible_label_for(&self, verbosity: Verbosity) -> String {
        match verbosity {
            Verbosity::Minimal => {
                let mut parts = vec![self.name.clone()];
                if self.is_symlink {
                    parts.push("Shortcut".to_string());
                }
                if self.is_hidden {
                    parts.push("Hidden".to_string());
                }
                parts.join(", ")
            }
            Verbosity::Normal => {
                let mut parts = vec![self.name.clone()];
                if self.is_dir {
                    parts.push("Folder".to_string());
                } else {
                    parts.push(self.type_label.clone());
                    parts.push(fs_ops::format_size(self.size_bytes));
                }
                if self.is_symlink {
                    parts.push("Shortcut".to_string());
                }
                if self.is_hidden {
                    parts.push("Hidden".to_string());
                }
                parts.join(", ")
            }
            Verbosity::Verbose => {
                let mut parts = vec![self.name.clone(), self.type_label.clone()];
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
    }
}

#[derive(Debug, Clone)]
pub struct SidebarPlace {
    pub label: String,
    pub path: PathBuf,
    pub is_trash: bool,
}

impl SidebarPlace {
    pub fn accessible_label_for(&self, verbosity: Verbosity) -> String {
        match verbosity {
            Verbosity::Minimal => self
                .label
                .split_once(" — ")
                .map(|(name, _)| name.to_string())
                .unwrap_or_else(|| self.label.clone()),
            Verbosity::Normal => self.label.clone(),
            Verbosity::Verbose => format!("{}, {}", self.label, self.path.display()),
        }
    }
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
    pub fn accessible_label_for(&self, verbosity: Verbosity) -> String {
        let kind = if self.is_dir { "Folder" } else { "File" };
        let size = if self.is_dir {
            String::new()
        } else {
            format!(", {}", fs_ops::format_size(self.size_bytes))
        };
        match verbosity {
            Verbosity::Minimal => self.name.clone(),
            Verbosity::Normal => format!("{}, {kind}{size}", self.name),
            Verbosity::Verbose => {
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
    }
}

/// Computes the next row index for Windows Explorer-style type-ahead navigation.
/// - Pressing a single letter or repeating the same letter (`"g"`, `"gg"`, `"ggg"`)
///   cycles through every item starting with that letter starting at `current + 1`.
/// - Typing distinct letters within the timeout window (`"do"`, `"gam"`) matches
///   the multi-character prefix starting from `current` (wrapping).
/// Returns `(matched_row_index, next_buffer)`.
pub fn typeahead_match_index(
    names_lower: &[String],
    current: usize,
    typed_buf: &str,
    ch_lower: char,
) -> (Option<usize>, String) {
    if names_lower.is_empty() {
        return (None, String::new());
    }
    let mut candidate = String::with_capacity(typed_buf.len() + ch_lower.len_utf8());
    candidate.push_str(typed_buf);
    candidate.push(ch_lower);

    let char_count = candidate.chars().count();
    let all_same = candidate.chars().all(|c| c == ch_lower);

    if char_count == 1 || all_same {
        let letter = ch_lower.to_string();
        let start = current.saturating_add(1) % names_lower.len();
        let found = (0..names_lower.len())
            .map(|off| (start + off) % names_lower.len())
            .find(|&idx| names_lower[idx].starts_with(&letter));
        return (found, letter);
    }

    let start = current % names_lower.len();
    let found = (0..names_lower.len())
        .map(|off| (start + off) % names_lower.len())
        .find(|&idx| names_lower[idx].starts_with(&candidate));
    if found.is_some() {
        return (found, candidate);
    }

    // Multi-char prefix had no match; fall back to cycling on the newly typed letter.
    let letter = ch_lower.to_string();
    let fallback_start = current.saturating_add(1) % names_lower.len();
    let fallback = (0..names_lower.len())
        .map(|off| (fallback_start + off) % names_lower.len())
        .find(|&idx| names_lower[idx].starts_with(&letter));
    (fallback, letter)
}

pub fn open(app: &gtk4::Application, initial_path: Option<PathBuf>) {
    ui::open(app, initial_path);
}

/// Parses a CLI path or `file://` URI (as passed by `xdg-open` / MIME handlers).
pub fn parse_dir_arg(raw: &str) -> Option<PathBuf> {
    let p = parse_dir_or_file_uri(raw)?;
    if p.is_dir() {
        Some(p)
    } else if p.exists() {
        p.parent().map(PathBuf::from)
    } else {
        None
    }
}

/// Strictly parses a local `file://` URI (as found in X11/desktop clipboards).
/// Accepts only `file:///` or case-insensitive `file://localhost/`, preserves
/// raw Unix path bytes across percent-decoding, and rejects NUL bytes or remote hosts.
pub fn parse_file_uri_strict(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.len() < 8 {
        return None;
    }
    let rest = if trimmed.len() >= 7 && trimmed[..7].eq_ignore_ascii_case("file://") {
        &trimmed[7..]
    } else {
        return None;
    };
    let path_part = if rest.starts_with('/') {
        rest
    } else if rest.len() >= 10 && rest[..10].eq_ignore_ascii_case("localhost/") {
        &rest[9..]
    } else {
        return None;
    };
    // Reject fragment/query? Wait: local filenames can literally contain # or ? if
    // encoded, and unencoded ones shouldn't normally appear in RFC 3986 file URIs.
    let decoded = percent_decode_bytes(path_part.as_bytes());
    if decoded.is_empty() || decoded.contains(&0) {
        return None;
    }
    #[cfg(unix)]
    {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;
        Some(PathBuf::from(OsString::from_vec(decoded)))
    }
    #[cfg(not(unix))]
    {
        String::from_utf8(decoded).ok().map(PathBuf::from)
    }
}

/// Parses a local path or `file://` URI for CLI arguments without checking existence.
pub fn parse_dir_or_file_uri(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.len() >= 7 && trimmed[..7].eq_ignore_ascii_case("file://") {
        return parse_file_uri_strict(trimmed);
    }
    if trimmed == "~" {
        return Some(fs_ops::home_dir());
    }
    if let Some(rest) = trimmed.strip_prefix("~/") {
        return Some(fs_ops::home_dir().join(rest));
    }
    let p = PathBuf::from(trimmed);
    if trimmed.as_bytes().contains(&0) {
        return None;
    }
    Some(p)
}

#[allow(dead_code)]
pub(crate) fn parse_dir_arg_raw_str(raw: &str) -> Option<PathBuf> {
    if raw.is_empty() {
        return None;
    }
    let decoded = percent_decode_bytes(raw.as_bytes());
    if decoded.contains(&0) {
        return None;
    }
    #[cfg(unix)]
    {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;
        Some(PathBuf::from(OsString::from_vec(decoded)))
    }
    #[cfg(not(unix))]
    {
        Some(PathBuf::from(String::from_utf8_lossy(&decoded).to_string()))
    }
}

fn percent_decode_bytes(bytes: &[u8]) -> Vec<u8> {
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
    out
}

#[cfg(test)]
fn percent_decode(input: &str) -> String {
    String::from_utf8_lossy(&percent_decode_bytes(input.as_bytes())).to_string()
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
        assert_eq!(parse_dir_arg("file:///"), Some(PathBuf::from("/")));
        assert_eq!(
            parse_dir_arg("file://localhost/"),
            Some(PathBuf::from("/"))
        );
    }

    #[test]
    fn typeahead_cycles_repeated_letters_and_matches_prefixes() {
        let names = vec![
            "desktop".to_string(),
            "game".to_string(),
            "games backup".to_string(),
            "git".to_string(),
            "music".to_string(),
        ];

        // Pressing 'g' repeatedly inside the timeout window must cycle all 'g' items.
        let (idx, buf) = typeahead_match_index(&names, 0, "", 'g');
        assert_eq!((idx, buf.as_str()), (Some(1), "g"));
        let (idx, buf) = typeahead_match_index(&names, 1, &buf, 'g');
        assert_eq!((idx, buf.as_str()), (Some(2), "g"));
        let (idx, buf) = typeahead_match_index(&names, 2, &buf, 'g');
        assert_eq!((idx, buf.as_str()), (Some(3), "g"));
        let (idx, buf) = typeahead_match_index(&names, 3, &buf, 'g');
        assert_eq!((idx, buf.as_str()), (Some(1), "g"));

        // Distinct letters match multi-char prefix.
        let (idx, buf) = typeahead_match_index(&names, 0, "g", 'i');
        assert_eq!((idx, buf.as_str()), (Some(3), "gi"));

        // Unmatched multi-char prefix falls back to latest single letter.
        let (idx, buf) = typeahead_match_index(&names, 3, "gi", 'm');
        assert_eq!((idx, buf.as_str()), (Some(4), "m"));

        assert_eq!(typeahead_match_index(&[], 0, "", 'a'), (None, String::new()));
        // Must never overflow when current is usize::MAX (e.g., defensive boundary).
        assert_eq!(typeahead_match_index(&names, usize::MAX, "", 'g'), (Some(1), "g".to_string()));
        assert_eq!(typeahead_match_index(&names, usize::MAX, "gi", 'm'), (Some(4), "m".to_string()));
    }

    #[test]
    fn trash_and_sidebar_minimal_labels_omit_extra_details() {
        let place = SidebarPlace {
            label: "Computer — 45 GB free of 100 GB".to_string(),
            path: PathBuf::from("/"),
            is_trash: false,
        };
        assert_eq!(place.accessible_label_for(Verbosity::Minimal), "Computer");
        assert_eq!(
            place.accessible_label_for(Verbosity::Normal),
            "Computer — 45 GB free of 100 GB"
        );
        let entry = TrashEntry {
            name: "old_dir".to_string(),
            trash_file_path: PathBuf::from("/tmp/old_dir"),
            trash_info_path: PathBuf::from("/tmp/old_dir.trashinfo"),
            original_path: PathBuf::from("/home/user/old_dir"),
            deleted_at: "2027-01-01".to_string(),
            is_dir: true,
            size_bytes: 0,
        };
        assert_eq!(entry.accessible_label_for(Verbosity::Minimal), "old_dir");
        assert_eq!(
            entry.accessible_label_for(Verbosity::Normal),
            "old_dir, Folder"
        );
    }

    #[test]
    fn file_item_respects_verbosity_levels() {
        let item = FileItem {
            name: "notes.txt".to_string(),
            path: PathBuf::from("/tmp/notes.txt"),
            is_dir: false,
            is_symlink: false,
            is_hidden: false,
            size_bytes: 2048,
            modified_epoch: 100,
            modified_text: "2026-12-26 10:00".to_string(),
            type_label: "Text document".to_string(),
        };
        assert_eq!(item.accessible_label_for(Verbosity::Minimal), "notes.txt");
        assert_eq!(
            item.accessible_label_for(Verbosity::Normal),
            "notes.txt, Text document, 2.0 KB"
        );
        assert!(
            item.accessible_label_for(Verbosity::Verbose)
                .contains("Modified 2026-12-26 10:00")
        );
    }
}
