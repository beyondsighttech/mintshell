use std::fs;
use std::path::{Path, PathBuf};

use crate::config;
use crate::error::AppResult;

const MAX_ITEMS: usize = 50;
const MAX_ITEM_CHARS: usize = 65_536;

pub fn history_path() -> PathBuf {
    config::config_dir().join("clipboard_history.json")
}

pub fn load_history() -> Vec<String> {
    load_from(&history_path())
}

pub fn load_from(path: &Path) -> Vec<String> {
    match fs::read_to_string(path) {
        Ok(raw) => serde_json::from_str::<Vec<String>>(&raw).unwrap_or_default(),
        Err(_) => Vec::new(),
    }
}

pub fn save_history(items: &[String]) -> AppResult<()> {
    save_to(&history_path(), items)
}

pub fn save_to(path: &Path, items: &[String]) -> AppResult<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(items)?;
    config::write_private_file(path, json.as_bytes())
}

/// Inserts a clipboard text snippet at the front (deduplicated, capped, never logged).
pub fn push_clip(entry: &str) -> AppResult<Vec<String>> {
    push_clip_to(&history_path(), entry)
}

pub fn push_clip_to(path: &Path, entry: &str) -> AppResult<Vec<String>> {
    let mut items = load_from(path);
    if entry.trim().is_empty() || entry.len() > MAX_ITEM_CHARS {
        return Ok(items);
    }
    items.retain(|existing| existing != entry);
    items.insert(0, entry.to_string());
    items.truncate(MAX_ITEMS);
    save_to(path, &items)?;
    Ok(items)
}

pub fn remove_clip(index: usize) -> AppResult<Vec<String>> {
    let mut items = load_history();
    if index < items.len() {
        items.remove(index);
        save_history(&items)?;
    }
    Ok(items)
}

pub fn clear_history() -> AppResult<()> {
    let p = history_path();
    if p.exists() {
        let _ = fs::remove_file(p);
    }
    Ok(())
}

/// Produces a crisp single-line label for AT-SPI & UI display.
pub fn preview_label(text: &str) -> String {
    let single_line = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" / ");
    let char_count = single_line.chars().count();
    if char_count <= 90 {
        single_line
    } else {
        let mut short: String = single_line.chars().take(87).collect();
        short.push_str("...");
        short
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deduplicates_caps_and_formats_preview() {
        let p = std::env::temp_dir().join(format!("mintshell_clip_test_{}.json", std::process::id()));
        let _ = fs::remove_file(&p);
        push_clip_to(&p, "hello world").unwrap();
        push_clip_to(&p, "second item").unwrap();
        push_clip_to(&p, "hello world").unwrap();
        let items = load_from(&p);
        assert_eq!(items, vec!["hello world", "second item"]);
        assert_eq!(preview_label("line1\n  line2"), "line1 / line2");
        let _ = fs::remove_file(p);
    }
}
