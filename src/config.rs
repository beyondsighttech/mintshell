use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{AppError, AppResult};

const MAX_HISTORY_ITEMS: usize = 100;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub file_manager_cmd: String,
    pub settings_cmd: String,
    pub lock_cmd: String,
    pub volume_step: u8,
    pub max_search_results: usize,
    pub shortcuts: BTreeMap<String, String>,
}

impl Default for AppConfig {
    fn default() -> Self {
        let mut shortcuts = BTreeMap::new();
        shortcuts.insert("run".to_string(), "<Mod4>r".to_string());
        shortcuts.insert("show_desktop".to_string(), "<Mod4>d".to_string());
        shortcuts.insert("file_manager".to_string(), "<Mod4>e".to_string());
        shortcuts.insert("quick_settings".to_string(), "<Mod4>b".to_string());
        shortcuts.insert("search".to_string(), "<Mod4>s".to_string());
        shortcuts.insert("settings".to_string(), "<Mod4>i".to_string());
        shortcuts.insert("lock".to_string(), "<Mod4>l".to_string());
        shortcuts.insert("window_switcher".to_string(), "<Mod4>Tab".to_string());
        shortcuts.insert("task_manager".to_string(), "<Control><Shift>Escape".to_string());
        shortcuts.insert("clipboard".to_string(), "<Mod4>v".to_string());

        Self {
            file_manager_cmd: "caja".to_string(),
            settings_cmd: "mate-control-center".to_string(),
            lock_cmd: "mate-screensaver-command -l".to_string(),
            volume_step: 5,
            max_search_results: 30,
            shortcuts,
        }
    }
}

pub fn config_dir() -> PathBuf {
    if let Some(xdg) = env::var_os("XDG_CONFIG_HOME")
        && !xdg.is_empty()
    {
        return PathBuf::from(xdg).join("mintshell");
    }
    let home = env::var_os("HOME").unwrap_or_else(|| ".".into());
    PathBuf::from(home).join(".config").join("mintshell")
}

pub fn config_path() -> PathBuf {
    config_dir().join("config.json")
}

pub fn history_path() -> PathBuf {
    config_dir().join("run_history.json")
}

pub fn shortcut_backup_path() -> PathBuf {
    config_dir().join("shortcuts_backup.json")
}

pub fn log_path() -> PathBuf {
    config_dir().join("mintshell.log")
}

impl AppConfig {
    pub fn load() -> Self {
        Self::load_from(&config_path())
    }

    pub fn load_from(path: &Path) -> Self {
        match fs::read_to_string(path) {
            Ok(raw) => serde_json::from_str::<AppConfig>(&raw).unwrap_or_default(),
            Err(_) => AppConfig::default(),
        }
    }

    pub fn save(&self) -> AppResult<()> {
        self.save_to(&config_path())
    }

    pub fn save_to(&self, path: &Path) -> AppResult<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(self)?;
        write_private_file(path, json.as_bytes())
    }

    pub fn reset_to_defaults() -> AppResult<Self> {
        let cfg = AppConfig::default();
        cfg.save()?;
        let hist = history_path();
        if hist.exists() {
            let _ = fs::remove_file(hist);
        }
        Ok(cfg)
    }

    pub fn clamped_volume_step(&self) -> u8 {
        self.volume_step.clamp(1, 25)
    }
}

pub fn load_history() -> Vec<String> {
    load_history_from(&history_path())
}

pub fn load_history_from(path: &Path) -> Vec<String> {
    match fs::read_to_string(path) {
        Ok(raw) => serde_json::from_str::<Vec<String>>(&raw).unwrap_or_default(),
        Err(_) => Vec::new(),
    }
}

pub fn push_history(entry: &str) -> AppResult<()> {
    push_history_to(&history_path(), entry)
}

pub fn push_history_to(path: &Path, entry: &str) -> AppResult<()> {
    let trimmed = entry.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    let mut items = load_history_from(path);
    items.retain(|existing| existing != trimmed);
    items.insert(0, trimmed.to_string());
    items.truncate(MAX_HISTORY_ITEMS);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(&items)?;
    write_private_file(path, json.as_bytes())
}

pub fn write_private_file(path: &Path, bytes: &[u8]) -> AppResult<()> {
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, bytes)
        .map_err(|e| AppError::Io(format!("Failed to write {}: {e}", tmp.display())))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
    }
    fs::rename(&tmp, path)
        .map_err(|e| AppError::Io(format!("Failed to replace {}: {e}", path.display())))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> PathBuf {
        let pid = std::process::id();
        env::temp_dir().join(format!("mintshell_test_{pid}_{name}"))
    }

    #[test]
    fn config_roundtrip_and_defaults() {
        let p = temp_path("config.json");
        let cfg = AppConfig::default();
        assert_eq!(cfg.file_manager_cmd, "caja");
        assert_eq!(cfg.shortcuts.get("run").map(String::as_str), Some("<Mod4>r"));
        cfg.save_to(&p).unwrap();
        let loaded = AppConfig::load_from(&p);
        assert_eq!(loaded.settings_cmd, "mate-control-center");
        assert_eq!(loaded.clamped_volume_step(), 5);
        let _ = fs::remove_file(p);
    }

    #[test]
    fn history_deduplicates_and_caps() {
        let p = temp_path("history.json");
        let _ = fs::remove_file(&p);
        push_history_to(&p, "caja").unwrap();
        push_history_to(&p, "firefox").unwrap();
        push_history_to(&p, "caja").unwrap();
        let items = load_history_from(&p);
        assert_eq!(items, vec!["caja", "firefox"]);
        let _ = fs::remove_file(p);
    }
}
