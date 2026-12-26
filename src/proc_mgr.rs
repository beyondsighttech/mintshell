use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::process::Command;

use crate::error::{AppError, AppResult};
use crate::files::fs_ops;
use crate::log_info;

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct ProcessInfo {
    pub pid: u32,
    pub name: String,
    pub rss_bytes: u64,
    pub cpu_ticks: u64,
    pub is_own_user: bool,
}

impl ProcessInfo {
    pub fn accessible_label(&self) -> String {
        format!(
            "{}, PID {}, Memory {}",
            self.name,
            self.pid,
            fs_ops::format_size(self.rss_bytes)
        )
    }
}

pub fn current_uid() -> u32 {
    fs::metadata("/proc/self")
        .map(|m| m.uid())
        .unwrap_or(u32::MAX)
}

pub fn list_processes(include_all_users: bool, filter: &str) -> Vec<ProcessInfo> {
    let my_uid = current_uid();
    let self_pid = std::process::id();
    let q = filter.trim().to_ascii_lowercase();
    let Ok(rd) = fs::read_dir("/proc") else {
        return Vec::new();
    };

    let mut list = Vec::new();
    for entry in rd.flatten() {
        let fname = entry.file_name();
        let Some(pid) = fname.to_str().and_then(|s| s.parse::<u32>().ok()) else {
            continue;
        };
        if pid == self_pid {
            continue;
        }
        let dir = entry.path();
        let Ok(meta) = fs::metadata(&dir) else {
            continue;
        };
        let is_own_user = meta.uid() == my_uid;
        if !include_all_users && !is_own_user {
            continue;
        }

        let Some(name) = read_proc_name(&dir) else {
            continue;
        };
        if !q.is_empty() && !name.to_ascii_lowercase().contains(&q) && !pid.to_string().contains(&q)
        {
            continue;
        }

        let rss_bytes = read_rss_bytes(&dir);
        let cpu_ticks = read_cpu_ticks(&dir);

        list.push(ProcessInfo {
            pid,
            name,
            rss_bytes,
            cpu_ticks,
            is_own_user,
        });
    }

    list.sort_by(|a, b| {
        b.rss_bytes
            .cmp(&a.rss_bytes)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    list
}

pub fn signal_process(pid: u32, force_kill: bool) -> AppResult<String> {
    let sig = if force_kill { "-KILL" } else { "-TERM" };
    let pid_str = pid.to_string();
    let out = Command::new("kill")
        .args([sig, &pid_str])
        .output()
        .map_err(|e| AppError::Launch(format!("Could not run kill: {e}")))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(AppError::Launch(if err.is_empty() {
            format!("Could not stop process {pid}.")
        } else {
            format!("Could not stop process {pid}: {err}")
        }));
    }
    log_info!("proc_mgr", "Sent {sig} to PID {pid}");
    Ok(if force_kill {
        format!("Force stopped process {pid}.")
    } else {
        format!("Sent close signal to process {pid}.")
    })
}

fn read_proc_name(dir: &Path) -> Option<String> {
    let comm = fs::read_to_string(dir.join("comm")).ok()?;
    let trimmed = comm.trim();
    if !trimmed.is_empty() {
        return Some(trimmed.to_string());
    }
    None
}

fn read_rss_bytes(dir: &Path) -> u64 {
    let Ok(status) = fs::read_to_string(dir.join("status")) else {
        return 0;
    };
    parse_vm_rss_kb(&status).saturating_mul(1024)
}

fn read_cpu_ticks(dir: &Path) -> u64 {
    let Ok(stat) = fs::read_to_string(dir.join("stat")) else {
        return 0;
    };
    parse_stat_ticks(&stat)
}

pub fn parse_vm_rss_kb(status_content: &str) -> u64 {
    for line in status_content.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:")
            && let Some(num) = rest.split_whitespace().next()
            && let Ok(kb) = num.parse::<u64>()
        {
            return kb;
        }
    }
    0
}

pub fn parse_stat_ticks(stat_content: &str) -> u64 {
    // comm field is wrapped in parentheses and can contain spaces.
    let Some(close) = stat_content.rfind(')') else {
        return 0;
    };
    let fields: Vec<&str> = stat_content[close + 1..].split_whitespace().collect();
    // After ')': index 11 = utime (field 14), index 12 = stime (field 15).
    let utime = fields.get(11).and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
    let stime = fields.get(12).and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
    utime.saturating_add(stime)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_proc_status_and_stat_fields() {
        assert_eq!(parse_vm_rss_kb("Name:\tapp\nVmRSS:\t  12345 kB\n"), 12345);
        let stat = "42 (my app) S 1 42 42 0 -1 0 0 0 0 0 150 25 0 0";
        assert_eq!(parse_stat_ticks(stat), 175);
    }

    #[test]
    fn lists_live_processes() {
        let procs = list_processes(false, "");
        assert!(!procs.is_empty());
    }
}
