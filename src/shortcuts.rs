use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

use serde::{Deserialize, Serialize};

use crate::config::{self, AppConfig};
use crate::error::{AppError, AppResult};
use crate::log_info;

const DCONF_PREFIX: &str = "/org/mate/desktop/keybindings/";
const MINTSHELL_NAME_PREFIX: &str = "MintShell: ";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExistingBinding {
    pub source: String,
    pub key: String,
    pub binding: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConflictReport {
    pub action_id: String,
    pub binding: String,
    pub conflicts: Vec<ExistingBinding>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct BackupSlot {
    slot: String,
    existed: bool,
    old_name: Option<String>,
    old_action: Option<String>,
    old_binding: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ShortcutBackup {
    slots: Vec<BackupSlot>,
}

#[derive(Debug, Clone)]
pub struct ShortcutTarget {
    pub id: &'static str,
    pub label: &'static str,
    pub binding: String,
    pub action_cmd: String,
}

#[derive(Debug, Clone)]
pub struct InstallReport {
    pub installed: Vec<ShortcutTarget>,
    pub skipped_conflicts: Vec<ConflictReport>,
    pub warnings: Vec<String>,
    pub backup_path: PathBuf,
}

/// Normalizes GTK/MATE/Marco accelerator strings so `<Mod4>r` equals `<Super>r`
/// and `<Primary><Alt>d` equals `<Control><Alt>d`.
pub fn normalize_binding(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_matches('\'').trim_matches('"');
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("disabled")
        || trimmed.eq_ignore_ascii_case("none")
    {
        return None;
    }

    let mut mods: Vec<&'static str> = Vec::new();
    let mut rest = trimmed;
    while rest.starts_with('<') {
        let Some(end) = rest.find('>') else {
            break;
        };
        let m = &rest[1..end];
        match m.to_ascii_lowercase().as_str() {
            "super" | "mod4" | "win" => {
                if !mods.contains(&"super") {
                    mods.push("super");
                }
            }
            "control" | "primary" | "ctrl" => {
                if !mods.contains(&"ctrl") {
                    mods.push("ctrl");
                }
            }
            "alt" | "mod1" => {
                if !mods.contains(&"alt") {
                    mods.push("alt");
                }
            }
            "shift" => {
                if !mods.contains(&"shift") {
                    mods.push("shift");
                }
            }
            "meta" => {
                if !mods.contains(&"meta") {
                    mods.push("meta");
                }
            }
            _ => {}
        }
        rest = &rest[end + 1..];
    }
    let key = rest.trim().to_ascii_lowercase();
    if key.is_empty() {
        return None;
    }
    mods.sort_unstable();
    if mods.is_empty() {
        Some(key)
    } else {
        Some(format!("{}+{}", mods.join("+"), key))
    }
}

pub fn resolve_mintshell_bin() -> String {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    if let Some(h) = home {
        let installed = h.join(".local/bin/mintshell");
        if installed.is_file() {
            return shell_quote_path(&installed);
        }
    }
    match std::env::current_exe() {
        Ok(exe) => shell_quote_path(&exe),
        Err(_) => "mintshell".to_string(),
    }
}

/// Quotes paths containing spaces or shell metacharacters for MATE's keybinding runner.
pub fn shell_quote_path(path: &std::path::Path) -> String {
    let s = path.to_string_lossy();
    if s.chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '_' | '-' | '+'))
    {
        s.to_string()
    } else {
        let escaped = s.replace('\'', "'\\''");
        format!("'{escaped}'")
    }
}

pub fn desired_shortcuts(cfg: &AppConfig) -> Vec<ShortcutTarget> {
    let bin = resolve_mintshell_bin();
    let get = |k: &str, default: &str| {
        cfg.shortcuts
            .get(k)
            .cloned()
            .unwrap_or_else(|| default.to_string())
    };
    vec![
        ShortcutTarget {
            id: "run",
            label: "MintShell: Run Dialog",
            binding: get("run", "<Mod4>r"),
            action_cmd: format!("{bin} run"),
        },
        ShortcutTarget {
            id: "show_desktop",
            label: "MintShell: Show Desktop",
            binding: get("show_desktop", "<Mod4>d"),
            action_cmd: format!("{bin} show-desktop"),
        },
        ShortcutTarget {
            id: "file_manager",
            label: "MintShell: File Manager",
            binding: get("file_manager", "<Mod4>e"),
            action_cmd: cfg.file_manager_cmd.clone(),
        },
        ShortcutTarget {
            id: "quick_settings",
            label: "MintShell: Quick Settings",
            binding: get("quick_settings", "<Mod4>b"),
            action_cmd: format!("{bin} quick-settings"),
        },
        ShortcutTarget {
            id: "search",
            label: "MintShell: Application Search",
            binding: get("search", "<Mod4>s"),
            action_cmd: format!("{bin} search"),
        },
        ShortcutTarget {
            id: "settings",
            label: "MintShell: System Settings",
            binding: get("settings", "<Mod4>i"),
            action_cmd: cfg.settings_cmd.clone(),
        },
        ShortcutTarget {
            id: "lock",
            label: "MintShell: Lock Screen",
            binding: get("lock", "<Mod4>l"),
            action_cmd: cfg.lock_cmd.clone(),
        },
        ShortcutTarget {
            id: "window_switcher",
            label: "MintShell: Window Switcher",
            binding: get("window_switcher", "<Mod4>Tab"),
            action_cmd: format!("{bin} window-switcher"),
        },
        ShortcutTarget {
            id: "task_manager",
            label: "MintShell: Task Manager",
            binding: get("task_manager", "<Control><Shift>Escape"),
            action_cmd: format!("{bin} task-manager"),
        },
        ShortcutTarget {
            id: "clipboard",
            label: "MintShell: Clipboard History",
            binding: get("clipboard", "<Mod4>v"),
            action_cmd: format!("{bin} clipboard"),
        },
    ]
}

fn run_cmd_stdout(program: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(program).args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).to_string())
}

pub fn inspect_existing_bindings() -> Vec<ExistingBinding> {
    let mut found = Vec::new();
    for schema in [
        "org.mate.Marco.global-keybindings",
        "org.mate.Marco.window-keybindings",
        "org.mate.SettingsDaemon.plugins.media-keys",
    ] {
        if let Some(output) = run_cmd_stdout("gsettings", &["list-recursively", schema]) {
            for line in output.lines() {
                let mut parts = line.splitn(3, ' ');
                let (Some(s), Some(k), Some(v)) = (parts.next(), parts.next(), parts.next()) else {
                    continue;
                };
                if normalize_binding(v).is_some() {
                    found.push(ExistingBinding {
                        source: s.to_string(),
                        key: k.to_string(),
                        binding: v.trim_matches('\'').to_string(),
                    });
                }
            }
        }
    }

    if let Some(hk) = run_cmd_stdout("gsettings", &["get", "com.linuxmint.mintmenu", "hot-key"])
        && normalize_binding(&hk).is_some()
    {
        found.push(ExistingBinding {
            source: "com.linuxmint.mintmenu".to_string(),
            key: "hot-key".to_string(),
            binding: hk.trim().trim_matches('\'').to_string(),
        });
    }

    if let Some(list) = run_cmd_stdout("dconf", &["list", DCONF_PREFIX]) {
        for slot in list.lines() {
            let slot_clean = slot.trim().trim_end_matches('/');
            if slot_clean.is_empty() {
                continue;
            }
            let base = format!("{DCONF_PREFIX}{slot_clean}");
            let name = dconf_read_string(&format!("{base}/name")).unwrap_or_default();
            // Skip MintShell's own slots when checking external conflicts.
            if name.starts_with(MINTSHELL_NAME_PREFIX) {
                continue;
            }
            if let Some(binding) = dconf_read_string(&format!("{base}/binding"))
                && normalize_binding(&binding).is_some()
            {
                found.push(ExistingBinding {
                    source: "custom-keybindings".to_string(),
                    key: format!("{slot_clean} ({name})"),
                    binding,
                });
            }
        }
    }

    found
}

pub fn check_conflicts(cfg: &AppConfig) -> Vec<ConflictReport> {
    let existing = inspect_existing_bindings();
    let targets = desired_shortcuts(cfg);
    detect_conflicts_against(&targets, &existing)
}

pub fn detect_conflicts_against(
    targets: &[ShortcutTarget],
    existing: &[ExistingBinding],
) -> Vec<ConflictReport> {
    let mintmenu_super_l = existing.iter().any(|b| {
        b.source == "com.linuxmint.mintmenu"
            && normalize_binding(&b.binding).as_deref() == Some("super_l")
    });

    let mut reports = Vec::new();
    for target in targets {
        let Some(norm) = normalize_binding(&target.binding) else {
            continue;
        };
        let conflicts: Vec<ExistingBinding> = existing
            .iter()
            .filter(|e| normalize_binding(&e.binding).as_deref() == Some(norm.as_str()))
            .cloned()
            .collect();

        let mut warnings = Vec::new();
        if mintmenu_super_l && norm.starts_with("super+") {
            warnings.push(
                "MintMenu binds bare Super_L; test on X11 that pressing this chord does not also pop open MintMenu."
                    .to_string(),
            );
        }

        reports.push(ConflictReport {
            action_id: target.id.to_string(),
            binding: target.binding.clone(),
            conflicts,
            warnings,
        });
    }
    reports
}

fn dconf_read_string(path: &str) -> Option<String> {
    let out = run_cmd_stdout("dconf", &["read", path])?;
    let trimmed = out.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(
        trimmed
            .trim_matches('\'')
            .replace("\\'", "'")
            .to_string(),
    )
}

fn gvariant_quote(s: &str) -> String {
    let escaped = s.replace('\\', "\\\\").replace('\'', "\\'");
    format!("'{escaped}'")
}

fn dconf_write_string(path: &str, value: &str) -> AppResult<()> {
    let quoted = gvariant_quote(value);
    let status = Command::new("dconf")
        .args(["write", path, &quoted])
        .status()
        .map_err(|e| AppError::Shortcut(format!("Failed to run dconf: {e}")))?;
    if !status.success() {
        return Err(AppError::Shortcut(format!(
            "dconf write failed for {path} (exit {status})"
        )));
    }
    Ok(())
}

fn dconf_reset(path: &str) -> AppResult<()> {
    let status = Command::new("dconf")
        .args(["reset", "-f", path])
        .status()
        .map_err(|e| AppError::Shortcut(format!("Failed to run dconf reset: {e}")))?;
    if !status.success() {
        return Err(AppError::Shortcut(format!(
            "dconf reset failed for {path} (exit {status})"
        )));
    }
    Ok(())
}

fn existing_slot_map() -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    if let Some(list) = run_cmd_stdout("dconf", &["list", DCONF_PREFIX]) {
        for slot in list.lines() {
            let slot_clean = slot.trim().trim_end_matches('/');
            if slot_clean.is_empty() {
                continue;
            }
            let name = dconf_read_string(&format!("{DCONF_PREFIX}{slot_clean}/name"))
                .unwrap_or_default();
            map.insert(slot_clean.to_string(), name);
        }
    }
    map
}

fn next_free_custom_slot(slots: &mut BTreeMap<String, String>) -> String {
    for i in 0..1000 {
        let candidate = format!("custom{i}");
        if !slots.contains_key(&candidate) {
            slots.insert(candidate.clone(), String::new());
            return candidate;
        }
    }
    "custom999".to_string()
}

pub fn install_shortcuts(cfg: &AppConfig) -> AppResult<InstallReport> {
    let existing = inspect_existing_bindings();
    let targets = desired_shortcuts(cfg);
    let conflict_reports = detect_conflicts_against(&targets, &existing);

    let mut installed = Vec::new();
    let mut skipped_conflicts = Vec::new();
    let mut warnings = Vec::new();

    if existing.iter().any(|b| {
        b.source == "com.linuxmint.mintmenu"
            && normalize_binding(&b.binding).as_deref() == Some("super_l")
    }) {
        warnings.push(
            "com.linuxmint.mintmenu hot-key is set to Super_L (preserved). Verify Super+<key> chords live on X11."
                .to_string(),
        );
    }

    let backup_path = config::shortcut_backup_path();
    let mut backup = load_backup(&backup_path).unwrap_or(ShortcutBackup { slots: Vec::new() });
    let mut slot_map = existing_slot_map();

    for (target, report) in targets.into_iter().zip(conflict_reports.into_iter()) {
        if !report.conflicts.is_empty() {
            skipped_conflicts.push(report);
            continue;
        }

        // Reuse existing MintShell slot with the same label if one exists.
        let slot = slot_map
            .iter()
            .find(|(_, name)| name.as_str() == target.label)
            .map(|(s, _)| s.clone())
            .unwrap_or_else(|| next_free_custom_slot(&mut slot_map));

        let base = format!("{DCONF_PREFIX}{slot}");
        if !backup.slots.iter().any(|b| b.slot == slot) {
            let old_name = dconf_read_string(&format!("{base}/name"));
            let old_action = dconf_read_string(&format!("{base}/action"));
            let old_binding = dconf_read_string(&format!("{base}/binding"));
            let existed = old_name.is_some() || old_action.is_some() || old_binding.is_some();
            backup.slots.push(BackupSlot {
                slot: slot.clone(),
                existed,
                old_name,
                old_action,
                old_binding,
            });
        }

        // Persist backup before mutating dconf so restore is always safe.
        save_backup(&backup_path, &backup)?;

        dconf_write_string(&format!("{base}/name"), target.label)?;
        dconf_write_string(&format!("{base}/action"), &target.action_cmd)?;
        dconf_write_string(&format!("{base}/binding"), &target.binding)?;

        slot_map.insert(slot, target.label.to_string());
        log_info!(
            "shortcuts",
            "Registered {} -> {}",
            target.binding,
            target.label
        );
        installed.push(target);
    }

    Ok(InstallReport {
        installed,
        skipped_conflicts,
        warnings,
        backup_path,
    })
}

pub fn restore_shortcuts() -> AppResult<usize> {
    let backup_path = config::shortcut_backup_path();
    let mut restored = 0usize;

    if let Some(backup) = load_backup(&backup_path) {
        for slot in backup.slots {
            let base = format!("{DCONF_PREFIX}{}", slot.slot);
            if slot.existed {
                if let Some(v) = slot.old_name {
                    dconf_write_string(&format!("{base}/name"), &v)?;
                }
                if let Some(v) = slot.old_action {
                    dconf_write_string(&format!("{base}/action"), &v)?;
                }
                if let Some(v) = slot.old_binding {
                    dconf_write_string(&format!("{base}/binding"), &v)?;
                }
            } else {
                dconf_reset(&format!("{base}/"))?;
            }
            restored += 1;
        }
        let _ = fs::remove_file(&backup_path);
    } else {
        // Fallback: remove only slots whose name starts with our prefix.
        for (slot, name) in existing_slot_map() {
            if name.starts_with(MINTSHELL_NAME_PREFIX) {
                dconf_reset(&format!("{DCONF_PREFIX}{slot}/"))?;
                restored += 1;
            }
        }
    }

    log_info!("shortcuts", "Restored/removed {restored} shortcut slot(s)");
    Ok(restored)
}

fn load_backup(path: &PathBuf) -> Option<ShortcutBackup> {
    let raw = fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

fn save_backup(path: &PathBuf, backup: &ShortcutBackup) -> AppResult<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(backup)?;
    config::write_private_file(path, json.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_equivalent_accelerators() {
        assert_eq!(normalize_binding("<Mod4>r").as_deref(), Some("super+r"));
        assert_eq!(normalize_binding("'<Super>R'").as_deref(), Some("super+r"));
        assert_eq!(
            normalize_binding("<Primary><Alt>d").as_deref(),
            Some("alt+ctrl+d")
        );
        assert_eq!(
            normalize_binding("<Alt><Control>D").as_deref(),
            Some("alt+ctrl+d")
        );
        assert_eq!(normalize_binding("disabled"), None);
    }

    #[test]
    fn detects_conflicts_and_mintmenu_warning() {
        let cfg = AppConfig::default();
        let targets = desired_shortcuts(&cfg);
        let existing = vec![
            ExistingBinding {
                source: "org.mate.Marco.global-keybindings".into(),
                key: "custom-test".into(),
                binding: "<Super>r".into(),
            },
            ExistingBinding {
                source: "com.linuxmint.mintmenu".into(),
                key: "hot-key".into(),
                binding: "Super_L".into(),
            },
        ];
        let reports = detect_conflicts_against(&targets, &existing);
        let run = reports.iter().find(|r| r.action_id == "run").unwrap();
        assert_eq!(run.conflicts.len(), 1);
        assert!(!run.warnings.is_empty());

        let search = reports.iter().find(|r| r.action_id == "search").unwrap();
        assert!(search.conflicts.is_empty());
    }

    #[test]
    fn quotes_paths_with_spaces() {
        let p = std::path::Path::new("/tmp/mint shell/mintshell");
        assert_eq!(shell_quote_path(p), "'/tmp/mint shell/mintshell'");
    }
}
