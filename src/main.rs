mod a11y;
mod audio;
mod clipboard;
mod config;
mod error;
mod files;
mod launcher;
mod logging;
mod network;
mod proc_mgr;
mod shortcuts;
mod system_status;
mod tray;
mod ui;
mod updater;
mod window_mgr;

use std::env;
use std::process::ExitCode;

use gtk4::gio::ApplicationFlags;
use gtk4::prelude::*;
use gtk4::Application;

use crate::config::AppConfig;
use crate::logging::LogLevel;

const APP_ID: &str = "org.mintshell.App";

fn main() -> ExitCode {
    logging::init(Some(config::log_path()), LogLevel::Info);

    let args: Vec<String> = env::args().collect();
    if let Some(first) = args.get(1).map(String::as_str) {
        match first {
            "--help" | "-h" | "help" => {
                print_help();
                return ExitCode::SUCCESS;
            }
            "--version" | "-V" | "version" => {
                println!("mintshell {}", env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
            "show-desktop" => {
                return match window_mgr::toggle_show_desktop() {
                    Ok(showing) => {
                        println!(
                            "{}",
                            if showing {
                                "Desktop shown."
                            } else {
                                "Windows restored."
                            }
                        );
                        ExitCode::SUCCESS
                    }
                    Err(e) => {
                        eprintln!("MintShell: {e}");
                        ExitCode::FAILURE
                    }
                };
            }
            "lock" => {
                return match system_status::lock_screen() {
                    Ok(()) => ExitCode::SUCCESS,
                    Err(e) => {
                        eprintln!("MintShell: {e}");
                        ExitCode::FAILURE
                    }
                };
            }
            "shortcuts" => {
                return handle_shortcuts_cli(args.get(2).map(String::as_str));
            }
            "config" => {
                return handle_config_cli(args.get(2).map(String::as_str));
            }
            "update" => {
                return handle_update_cli(&args[2..]);
            }
            _ => {}
        }
    }

    let app = Application::builder()
        .application_id(APP_ID)
        .flags(ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();

    app.connect_startup(|_| {
        ui::install_css();
    });

    app.connect_command_line(|app, cmdline| {
        let argv = cmdline.arguments();
        let mode = argv
            .get(1)
            .and_then(|s| s.to_str())
            .unwrap_or("quick-settings");
        let extra = argv
            .get(2)
            .and_then(|s| s.to_str())
            .and_then(files::parse_dir_arg);
        dispatch_ui(app, mode, extra);
        0.into()
    });

    let code = app.run_with_args(&args);
    if code == gtk4::glib::ExitCode::SUCCESS {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn dispatch_ui(app: &Application, mode: &str, extra_path: Option<std::path::PathBuf>) {
    match mode {
        "run" => ui::run_dialog::open(app),
        "search" => ui::app_search::open(app),
        "window-switcher" | "switcher" => ui::window_switcher::open(app),
        "quick-settings" | "tray" | "qs" => ui::quick_settings::open(app),
        "files" | "explorer" => files::open(app, extra_path),
        "task-manager" | "tasks" => ui::task_manager::open(app),
        "clipboard" | "clip" => ui::clipboard_ui::open(app),
        other => {
            log_warn!("main", "Unknown UI command '{other}', opening Quick Settings");
            ui::quick_settings::open(app);
        }
    }
}

fn handle_shortcuts_cli(sub: Option<&str>) -> ExitCode {
    let cfg = AppConfig::load();
    match sub.unwrap_or("status") {
        "status" | "conflicts" => {
            let reports = shortcuts::check_conflicts(&cfg);
            for r in reports {
                if r.conflicts.is_empty() {
                    println!("[OK]       {} ({})", r.action_id, r.binding);
                } else {
                    println!("[CONFLICT] {} ({}):", r.action_id, r.binding);
                    for c in &r.conflicts {
                        println!("           used by {} {} ({})", c.source, c.key, c.binding);
                    }
                }
                for w in &r.warnings {
                    println!("           note: {w}");
                }
            }
            ExitCode::SUCCESS
        }
        "install" => match shortcuts::install_shortcuts(&cfg) {
            Ok(report) => {
                println!(
                    "Installed {} shortcut(s). Backup saved at {}",
                    report.installed.len(),
                    report.backup_path.display()
                );
                for s in &report.installed {
                    println!("  {} -> {} ({})", s.binding, s.label, s.action_cmd);
                }
                for c in &report.skipped_conflicts {
                    println!(
                        "  SKIPPED conflict: {} ({}) — not overwritten",
                        c.action_id, c.binding
                    );
                }
                for w in &report.warnings {
                    println!("  Warning: {w}");
                }
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("MintShell: {e}");
                ExitCode::FAILURE
            }
        },
        "restore" => match shortcuts::restore_shortcuts() {
            Ok(count) => {
                println!("Restored/removed {count} MintShell shortcut slot(s).");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("MintShell: {e}");
                ExitCode::FAILURE
            }
        },
        other => {
            eprintln!("Unknown shortcuts subcommand '{other}'. Use: status, conflicts, install, restore.");
            ExitCode::FAILURE
        }
    }
}

fn handle_config_cli(sub: Option<&str>) -> ExitCode {
    match sub.unwrap_or("path") {
        "path" => {
            println!("{}", config::config_path().display());
            ExitCode::SUCCESS
        }
        "reset" => match AppConfig::reset_to_defaults() {
            Ok(_) => {
                println!(
                    "Configuration reset to defaults at {}",
                    config::config_path().display()
                );
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("MintShell: {e}");
                ExitCode::FAILURE
            }
        },
        other => {
            eprintln!("Unknown config subcommand '{other}'. Use: path, reset.");
            ExitCode::FAILURE
        }
    }
}

fn handle_update_cli(args: &[String]) -> ExitCode {
    let check_only = args.iter().any(|a| a == "--check" || a == "check");
    let rollback = args.iter().any(|a| a == "--rollback" || a == "rollback");
    let yes = args.iter().any(|a| a == "--yes" || a == "-y");

    if rollback {
        return match updater::rollback_update() {
            Ok(msg) => {
                println!("{msg}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("MintShell: {e}");
                ExitCode::FAILURE
            }
        };
    }

    updater::mark_checked_now();
    let info = match updater::check_for_updates() {
        Ok(i) => i,
        Err(e) => {
            eprintln!("MintShell: {e}");
            return ExitCode::FAILURE;
        }
    };

    if !info.update_available {
        println!("MintShell {} is up to date (latest: {}).", info.current_version, info.latest_tag);
        return ExitCode::SUCCESS;
    }

    println!(
        "Update available: {} -> {} ({})",
        info.current_version, info.latest_tag, info.release_url
    );
    if !info.notes.is_empty() {
        println!("\n{}\n", info.notes);
    }
    if check_only {
        return ExitCode::SUCCESS;
    }
    if !yes {
        use std::io::{self, Write};
        print!("Download and install {} now? [y/N]: ", info.latest_tag);
        let _ = io::stdout().flush();
        let mut answer = String::new();
        if io::stdin().read_line(&mut answer).is_err() {
            return ExitCode::FAILURE;
        }
        let trimmed = answer.trim().to_ascii_lowercase();
        if trimmed != "y" && trimmed != "yes" {
            println!("Update cancelled.");
            return ExitCode::SUCCESS;
        }
    }

    match updater::install_update(&info) {
        Ok(msg) => {
            println!("{msg}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("MintShell: {e}");
            ExitCode::FAILURE
        }
    }
}

fn print_help() {
    println!(
        "MintShell {} — Accessible Windows-style companion for Linux Mint MATE

USAGE:
  mintshell [COMMAND]

COMMANDS:
  run                Open the Run dialog (Super+R)
  search             Open Application Search (Super+S)
  quick-settings     Open Quick Settings & Notification Area (Super+B)
  window-switcher    Open the Accessible Window Switcher (Super+Tab)
  files [PATH]       Open MintShell Files (classic Windows-style explorer)
  task-manager       Open Accessible Task Manager (Ctrl+Shift+Esc)
  clipboard          Open Clipboard History (Super+V)
  show-desktop       Toggle Show Desktop / restore windows (Super+D)
  lock               Lock the screen via MATE ScreenSaver (Super+L)
  shortcuts status   Inspect existing MATE shortcuts and conflicts
  shortcuts install  Register non-conflicting shortcuts (backs up first)
  shortcuts restore  Restore original shortcuts / remove MintShell slots
  config path        Show configuration file path
  config reset       Reset MintShell configuration and history to defaults
  update --check     Check GitHub Releases for a newer version
  update [--yes]     Download, verify/build, and install latest release
  update --rollback  Restore previous binary backup (~/.local/bin/mintshell.bak)
  --version          Show version
  --help             Show this help message
",
        env!("CARGO_PKG_VERSION")
    );
}
