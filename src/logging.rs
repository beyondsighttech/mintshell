use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_LOG_BYTES: u64 = 512 * 1024;

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum LogLevel {
    Debug = 0,
    Info = 1,
    Warn = 2,
    Error = 3,
}

impl LogLevel {
    fn as_str(self) -> &'static str {
        match self {
            LogLevel::Debug => "DEBUG",
            LogLevel::Info => "INFO",
            LogLevel::Warn => "WARN",
            LogLevel::Error => "ERROR",
        }
    }
}

struct Logger {
    path: Option<PathBuf>,
    min_level: LogLevel,
}

static LOGGER: OnceLock<Mutex<Logger>> = OnceLock::new();

pub fn init(log_path: Option<PathBuf>, min_level: LogLevel) {
    if let Some(ref p) = log_path
        && let Some(parent) = p.parent()
    {
        let _ = fs::create_dir_all(parent);
    }
    let _ = LOGGER.set(Mutex::new(Logger {
        path: log_path,
        min_level,
    }));
}

/// Redacts common secret/password key-value pairs before writing any log line.
pub fn redact_secrets(message: &str) -> String {
    const SENSITIVE_KEYS: &[&str] = &[
        "password=",
        "psk=",
        "passphrase=",
        "secret=",
        "wep-key=",
        "password:",
        "psk:",
        "passphrase:",
        "secret:",
    ];

    let lower = message.to_ascii_lowercase();
    let mut out = String::with_capacity(message.len());
    let mut cursor = 0usize;

    while cursor < message.len() {
        let slice_lower = &lower[cursor..];
        let next_match = SENSITIVE_KEYS
            .iter()
            .filter_map(|key| slice_lower.find(key).map(|idx| (idx, *key)))
            .min_by_key(|(idx, _)| *idx);

        let Some((rel_idx, key)) = next_match else {
            out.push_str(&message[cursor..]);
            break;
        };

        let val_start = cursor + rel_idx + key.len();
        out.push_str(&message[cursor..val_start]);

        let remainder = &message[val_start..];
        let trimmed_lead = remainder.len() - remainder.trim_start().len();
        out.push_str(&remainder[..trimmed_lead]);

        let after_lead = &remainder[trimmed_lead..];
        let end_offset = after_lead
            .find(|c: char| c.is_whitespace() || c == ',' || c == ';' || c == ')')
            .unwrap_or(after_lead.len());

        if end_offset > 0 {
            out.push_str("[REDACTED]");
            cursor = val_start + trimmed_lead + end_offset;
        } else {
            cursor = val_start + trimmed_lead;
        }
    }
    out
}

pub fn log(level: LogLevel, target: &str, message: &str) {
    let safe_msg = redact_secrets(message);
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let line = format!("[{ts}] {:<5} [{target}] {safe_msg}\n", level.as_str());

    if let Some(mutex) = LOGGER.get() {
        if let Ok(guard) = mutex.lock() {
            if level < guard.min_level {
                return;
            }
            if level >= LogLevel::Warn {
                let _ = std::io::stderr().write_all(line.as_bytes());
            }
            if let Some(ref path) = guard.path {
                rotate_if_needed(path);
                if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        let _ = file.set_permissions(fs::Permissions::from_mode(0o600));
                    }
                    let _ = file.write_all(line.as_bytes());
                }
            }
        }
    } else if level >= LogLevel::Warn {
        let _ = std::io::stderr().write_all(line.as_bytes());
    }
}

fn rotate_if_needed(path: &PathBuf) {
    if let Ok(meta) = fs::metadata(path)
        && meta.len() > MAX_LOG_BYTES
    {
        let backup = path.with_extension("log.1");
        let _ = fs::rename(path, backup);
    }
}

#[macro_export]
macro_rules! log_debug {
    ($target:expr, $($arg:tt)*) => {
        $crate::logging::log($crate::logging::LogLevel::Debug, $target, &format!($($arg)*))
    };
}

#[macro_export]
macro_rules! log_info {
    ($target:expr, $($arg:tt)*) => {
        $crate::logging::log($crate::logging::LogLevel::Info, $target, &format!($($arg)*))
    };
}

#[macro_export]
macro_rules! log_warn {
    ($target:expr, $($arg:tt)*) => {
        $crate::logging::log($crate::logging::LogLevel::Warn, $target, &format!($($arg)*))
    };
}

#[macro_export]
macro_rules! log_error {
    ($target:expr, $($arg:tt)*) => {
        $crate::logging::log($crate::logging::LogLevel::Error, $target, &format!($($arg)*))
    };
}

#[cfg(test)]
mod tests {
    use super::redact_secrets;

    #[test]
    fn redacts_passwords_and_psks() {
        assert_eq!(
            redact_secrets("connect failed password=mySecret123, retrying"),
            "connect failed password=[REDACTED], retrying"
        );
        assert_eq!(
            redact_secrets("wpa-psk: psk=hunter2"),
            "wpa-psk: [REDACTED]"
        );
        assert_eq!(
            redact_secrets("auth psk=hunter2 done"),
            "auth psk=[REDACTED] done"
        );
        assert_eq!(
            redact_secrets("connected to wifi home-net"),
            "connected to wifi home-net"
        );
    }

    #[test]
    fn does_not_loop_on_empty_secret() {
        assert_eq!(redact_secrets("password="), "password=");
    }
}
