use std::collections::HashSet;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::error::{AppError, AppResult};
use crate::log_info;

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct DesktopApp {
    pub desktop_id: String,
    pub path: PathBuf,
    pub name: String,
    pub generic_name: String,
    pub comment: String,
    pub keywords: String,
    pub exec: String,
    pub exec_basename: String,
    pub icon: Option<String>,
    pub terminal: bool,
}

impl DesktopApp {
    pub fn accessible_summary(&self) -> String {
        if !self.comment.is_empty() {
            format!("{} — {}", self.name, self.comment)
        } else if !self.generic_name.is_empty() {
            format!("{} — {}", self.name, self.generic_name)
        } else {
            self.name.clone()
        }
    }
}

/// Scans standard XDG application directories for launchable `.desktop` entries.
pub fn scan_applications() -> Vec<DesktopApp> {
    let mut dirs = Vec::new();
    if let Some(xdg_home) = env::var_os("XDG_DATA_HOME")
        && !xdg_home.is_empty()
    {
        dirs.push(PathBuf::from(xdg_home).join("applications"));
    } else if let Some(home) = env::var_os("HOME") {
        dirs.push(PathBuf::from(home).join(".local/share/applications"));
    }

    let xdg_dirs = env::var("XDG_DATA_DIRS")
        .unwrap_or_else(|_| "/usr/local/share:/usr/share".to_string());
    for d in xdg_dirs.split(':').filter(|s| !s.is_empty()) {
        dirs.push(PathBuf::from(d).join("applications"));
    }

    let mut seen_ids = HashSet::new();
    let mut apps = Vec::new();

    for dir in dirs {
        collect_desktop_files(&dir, &dir, &mut seen_ids, &mut apps);
    }

    apps.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    apps
}

fn collect_desktop_files(
    root: &Path,
    current: &Path,
    seen_ids: &mut HashSet<String>,
    apps: &mut Vec<DesktopApp>,
) {
    let Ok(entries) = fs::read_dir(current) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            // Skip XScreenSaver sub-entries so Application Search lists real desktop apps.
            if path.file_name().and_then(|s| s.to_str()) == Some("screensavers") {
                continue;
            }
            collect_desktop_files(root, &path, seen_ids, apps);
            continue;
        }
        if path.extension().and_then(|s| s.to_str()) != Some("desktop") {
            continue;
        }
        let Ok(rel) = path.strip_prefix(root) else {
            continue;
        };
        let desktop_id = rel.to_string_lossy().replace('/', "-");
        if !seen_ids.insert(desktop_id.clone()) {
            continue;
        }
        if let Ok(raw) = fs::read_to_string(&path)
            && let Some(app) = parse_desktop_entry(&desktop_id, &path, &raw)
        {
            apps.push(app);
        }
    }
}

pub fn parse_desktop_entry(desktop_id: &str, path: &Path, content: &str) -> Option<DesktopApp> {
    let mut in_main_section = false;
    let mut entry_type = String::new();
    let mut name = String::new();
    let mut generic_name = String::new();
    let mut comment = String::new();
    let mut keywords = String::new();
    let mut exec = String::new();
    let mut icon = None;
    let mut hidden = false;
    let mut no_display = false;
    let mut terminal = false;
    let mut categories = String::new();
    let mut only_show_in = String::new();
    let mut not_show_in = String::new();

    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            in_main_section = line == "[Desktop Entry]";
            continue;
        }
        if !in_main_section {
            continue;
        }
        let Some((key, val)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let val = val.trim();
        match key {
            "Type" => entry_type = val.to_string(),
            "Name" => name = val.to_string(),
            "GenericName" => generic_name = val.to_string(),
            "Comment" => comment = val.to_string(),
            "Keywords" => keywords = val.replace(';', " "),
            "Exec" => exec = val.to_string(),
            "Icon" => icon = if val.is_empty() { None } else { Some(val.to_string()) },
            "Hidden" => hidden = val.eq_ignore_ascii_case("true"),
            "NoDisplay" => no_display = val.eq_ignore_ascii_case("true"),
            "Terminal" => terminal = val.eq_ignore_ascii_case("true"),
            "Categories" => categories = val.to_string(),
            "OnlyShowIn" => only_show_in = val.to_string(),
            "NotShowIn" => not_show_in = val.to_string(),
            _ => {}
        }
    }

    if entry_type != "Application" || hidden || no_display || name.is_empty() || exec.is_empty() {
        return None;
    }
    if categories
        .split(';')
        .any(|c| c.eq_ignore_ascii_case("Screensaver"))
    {
        return None;
    }
    if !only_show_in.is_empty()
        && !only_show_in
            .split(';')
            .any(|d| d.eq_ignore_ascii_case("MATE"))
    {
        return None;
    }
    if not_show_in
        .split(';')
        .any(|d| d.eq_ignore_ascii_case("MATE"))
    {
        return None;
    }

    let cleaned_exec = strip_field_codes(&exec);
    let exec_tokens = tokenize_command(&cleaned_exec).ok()?;
    let exec_basename = exec_tokens
        .first()
        .and_then(|s| Path::new(s).file_name())
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();

    Some(DesktopApp {
        desktop_id: desktop_id.to_string(),
        path: path.to_path_buf(),
        name,
        generic_name,
        comment,
        keywords,
        exec: cleaned_exec,
        exec_basename,
        icon,
        terminal,
    })
}

pub fn search_apps<'a>(apps: &'a [DesktopApp], query: &str, limit: usize) -> Vec<&'a DesktopApp> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return apps.iter().take(limit).collect();
    }

    let terms: Vec<&str> = q.split_whitespace().collect();
    let mut scored: Vec<(i32, &'a DesktopApp)> = apps
        .iter()
        .filter_map(|app| {
            let score = score_app(app, &q, &terms)?;
            Some((score, app))
        })
        .collect();

    scored.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.name.to_lowercase().cmp(&b.1.name.to_lowercase()))
    });

    scored.into_iter().take(limit).map(|(_, app)| app).collect()
}

fn score_app(app: &DesktopApp, query: &str, terms: &[&str]) -> Option<i32> {
    let name_l = app.name.to_ascii_lowercase();
    let generic_l = app.generic_name.to_ascii_lowercase();
    let comment_l = app.comment.to_ascii_lowercase();
    let keywords_l = app.keywords.to_ascii_lowercase();
    let exec_l = app.exec_basename.to_ascii_lowercase();

    let combined = format!("{name_l} {generic_l} {exec_l} {keywords_l} {comment_l}");
    if !terms.iter().all(|t| combined.contains(t)) {
        return None;
    }

    let mut score = 0;
    if name_l == query {
        score += 1000;
    } else if name_l.starts_with(query) {
        score += 600;
    } else if name_l.split_whitespace().any(|w| w.starts_with(query)) {
        score += 400;
    } else if name_l.contains(query) {
        score += 250;
    }

    if exec_l == query {
        score += 300;
    } else if exec_l.starts_with(query) {
        score += 180;
    } else if exec_l.contains(query) {
        score += 100;
    }

    if generic_l.contains(query) {
        score += 80;
    }
    if keywords_l.contains(query) {
        score += 60;
    }
    if comment_l.contains(query) {
        score += 40;
    }

    Some(score)
}

/// Removes freedesktop Exec field codes (`%f`, `%F`, `%u`, `%U`, etc.) safely.
pub fn strip_field_codes(exec: &str) -> String {
    let mut out = String::with_capacity(exec.len());
    let mut chars = exec.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '%' {
            if let Some(&next) = chars.peek() {
                if next == '%' {
                    out.push('%');
                    chars.next();
                } else if next.is_ascii_alphabetic() {
                    chars.next();
                } else {
                    out.push(c);
                }
            } else {
                out.push(c);
            }
        } else {
            out.push(c);
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Splits a command string into argv tokens supporting quotes and escapes
/// without invoking a shell.
pub fn tokenize_command(input: &str) -> AppResult<Vec<String>> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    let mut started = false;

    for ch in input.chars() {
        if escaped {
            current.push(ch);
            escaped = false;
            started = true;
            continue;
        }
        match ch {
            '\\' if !in_single => {
                escaped = true;
            }
            '\'' if !in_double => {
                in_single = !in_single;
                started = true;
            }
            '"' if !in_single => {
                in_double = !in_double;
                started = true;
            }
            c if c.is_whitespace() && !in_single && !in_double => {
                if started {
                    tokens.push(std::mem::take(&mut current));
                    started = false;
                }
            }
            c => {
                current.push(c);
                started = true;
            }
        }
    }

    if escaped {
        return Err(AppError::Launch("Trailing backslash in command.".to_string()));
    }
    if in_single || in_double {
        return Err(AppError::Launch("Unclosed quote in command.".to_string()));
    }
    if started {
        tokens.push(current);
    }
    Ok(tokens)
}

pub fn launch_desktop_app(app: &DesktopApp) -> AppResult<()> {
    if app.path.is_file() {
        let res = Command::new("gio")
            .args(["launch", &app.path.to_string_lossy()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        if res.is_ok() {
            log_info!("launcher", "Launched desktop app '{}' via gio", app.name);
            return Ok(());
        }
    }

    if app.terminal {
        return spawn_argv(&["mate-terminal", "-e", &app.exec]);
    }
    launch_direct_command(&app.exec)
}

pub fn launch_direct_command(command_line: &str) -> AppResult<()> {
    let tokens = tokenize_command(command_line)?;
    let Some((prog, args)) = tokens.split_first() else {
        return Err(AppError::Launch("Please enter a command or application name.".to_string()));
    };
    let mut full: Vec<&str> = Vec::with_capacity(tokens.len());
    full.push(prog);
    for a in args {
        full.push(a);
    }
    spawn_argv(&full)
}

/// Executes a Run dialog entry safely without a shell:
/// 1. URLs or existing paths open via `xdg-open`.
/// 2. Commands spawn directly via argv.
/// 3. If the binary is not found, falls back to exact desktop app Name match.
pub fn run_entry(raw: &str) -> AppResult<String> {
    let input = raw.trim();
    if input.is_empty() {
        return Err(AppError::Launch(
            "Please enter an application name, command, folder path, or web address.".to_string(),
        ));
    }

    if is_url(input) {
        spawn_argv(&["xdg-open", input])?;
        return Ok(format!("Opened {input}"));
    }

    let expanded = expand_tilde(input);
    let path = Path::new(&expanded);
    if path.exists() && path.is_dir() {
        spawn_argv(&["xdg-open", &expanded])?;
        return Ok(format!("Opened folder {}", path.display()));
    }

    match launch_direct_command(&expanded) {
        Ok(()) => Ok(format!("Launched {input}")),
        Err(err) => {
            // Try matching an installed desktop application by exact name (case-insensitive).
            let apps = scan_applications();
            let lower = input.to_ascii_lowercase();
            if let Some(app) = apps.iter().find(|a| {
                a.name.to_ascii_lowercase() == lower || a.exec_basename.to_ascii_lowercase() == lower
            }) {
                launch_desktop_app(app)?;
                return Ok(format!("Launched {}", app.name));
            }
            Err(err)
        }
    }
}

fn spawn_argv(argv: &[&str]) -> AppResult<()> {
    let Some((prog, args)) = argv.split_first() else {
        return Err(AppError::Launch("Empty command.".to_string()));
    };
    Command::new(prog)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => {
                AppError::Launch(format!("Could not find command or application '{prog}'."))
            }
            std::io::ErrorKind::PermissionDenied => {
                AppError::Launch(format!("Permission denied while launching '{prog}'."))
            }
            _ => AppError::Launch(format!("Could not launch '{prog}': {e}")),
        })?;
    log_info!("launcher", "Spawned command '{prog}'");
    Ok(())
}

fn is_url(s: &str) -> bool {
    let lower = s.to_ascii_lowercase();
    lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("mailto:")
        || lower.starts_with("file://")
}

fn expand_tilde(s: &str) -> String {
    if s == "~" {
        return env::var("HOME").unwrap_or_else(|_| "~".to_string());
    }
    if let Some(rest) = s.strip_prefix("~/")
        && let Ok(home) = env::var("HOME")
    {
        return format!("{home}/{rest}");
    }
    s.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_desktop_entry_and_ignores_action_sections() {
        let sample = r#"
[Desktop Entry]
Type=Application
Name=Text Editor
GenericName=Editor
Comment=Edit plain text files
Keywords=text;notes;
Exec=xed %U
Icon=accessories-text-editor
NoDisplay=false

[Desktop Action NewWindow]
Name=New Window
Exec=xed --new-window
"#;
        let app = parse_desktop_entry("xed.desktop", Path::new("/tmp/xed.desktop"), sample).unwrap();
        assert_eq!(app.name, "Text Editor");
        assert_eq!(app.exec, "xed");
        assert_eq!(app.exec_basename, "xed");
        assert_eq!(app.keywords, "text notes ");
    }

    #[test]
    fn skips_hidden_or_nodisplay_entries() {
        let hidden = "[Desktop Entry]\nType=Application\nName=Secret\nExec=secret\nNoDisplay=true\n";
        assert!(parse_desktop_entry("s.desktop", Path::new("/tmp/s.desktop"), hidden).is_none());
        let saver = "[Desktop Entry]\nType=Application\nName=Saver\nExec=saver\nCategories=Screensaver;\n";
        assert!(parse_desktop_entry("sv.desktop", Path::new("/tmp/sv.desktop"), saver).is_none());
        let gnome_only = "[Desktop Entry]\nType=Application\nName=G\nExec=g\nOnlyShowIn=GNOME;\n";
        assert!(parse_desktop_entry("g.desktop", Path::new("/tmp/g.desktop"), gnome_only).is_none());
        let mate_ok = "[Desktop Entry]\nType=Application\nName=M\nExec=m\nOnlyShowIn=MATE;XFCE;\n";
        assert!(parse_desktop_entry("m.desktop", Path::new("/tmp/m.desktop"), mate_ok).is_some());
        let not_mate = "[Desktop Entry]\nType=Application\nName=N\nExec=n\nNotShowIn=MATE;\n";
        assert!(parse_desktop_entry("n.desktop", Path::new("/tmp/n.desktop"), not_mate).is_none());
    }

    #[test]
    fn tokenizes_quoted_commands_without_shell() {
        let tokens = tokenize_command(r#"caja "/home/user/My Docs" 'file name.txt'"#).unwrap();
        assert_eq!(tokens, vec!["caja", "/home/user/My Docs", "file name.txt"]);
        assert!(tokenize_command(r#"caja "unclosed"#).is_err());
    }

    #[test]
    fn strips_freedesktop_field_codes() {
        assert_eq!(strip_field_codes("firefox %u %%foo"), "firefox %foo");
    }

    #[test]
    fn searches_and_ranks_by_name_then_exec_then_comment() {
        let apps = vec![
            DesktopApp {
                desktop_id: "a.desktop".into(),
                path: PathBuf::from("/a.desktop"),
                name: "Alpha Browser".into(),
                generic_name: "Web Browser".into(),
                comment: "Browse the web".into(),
                keywords: "".into(),
                exec: "alpha".into(),
                exec_basename: "alpha".into(),
                icon: None,
                terminal: false,
            },
            DesktopApp {
                desktop_id: "b.desktop".into(),
                path: PathBuf::from("/b.desktop"),
                name: "Firefox".into(),
                generic_name: "Web Browser".into(),
                comment: "Fast browser".into(),
                keywords: "".into(),
                exec: "firefox".into(),
                exec_basename: "firefox".into(),
                icon: None,
                terminal: false,
            },
        ];
        let res = search_apps(&apps, "firefox", 10);
        assert_eq!(res.len(), 1);
        assert_eq!(res[0].name, "Firefox");
        assert!(search_apps(&apps, "nonexistent_xyz", 10).is_empty());
    }

    #[test]
    fn run_entry_reports_not_found_error() {
        let err = run_entry("mintshell_nonexistent_cmd_987654").unwrap_err();
        assert!(err.to_string().contains("Could not find"), "got: {err}");
        assert!(run_entry("   ").is_err());
    }
}
