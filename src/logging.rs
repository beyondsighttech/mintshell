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

fn is_key_boundary(lower: &str, idx: usize) -> bool {
    if idx == 0 {
        return true;
    }
    let prev = lower[..idx].chars().next_back();
    prev.is_none_or(|c| !c.is_ascii_alphanumeric() && c != '_' && c != '-')
}

/// Redacts common secret/password key-value pairs (including JSON-quoted keys
/// and quoted values with spaces) before writing any log line or error dialog.
pub fn redact_secrets(message: &str) -> String {
    const SENSITIVE_KEYS: &[&str] = &[
        "wifi_password",
        "password",
        "passphrase",
        "authorization",
        "api_key",
        "wpa_psk",
        "wpa-psk",
        "wep-key0",
        "wep-key",
        "secret",
        "passwd",
        "token",
        "psk",
        "pass",
        "pwd",
        "pin",
    ];

    let lower = message.to_ascii_lowercase();
    let mut out = String::with_capacity(message.len());
    let mut cursor = 0usize;

    while cursor < message.len() {
        let mut best: Option<(usize, usize)> = None; // (abs_match_start, abs_after_sep)
        let bytes = lower.as_bytes();
        for &key in SENSITIVE_KEYS {
            let mut search_from = cursor;
            while let Some(rel) = lower[search_from..].find(key) {
                let start = search_from + rel;
                let after_key = start + key.len();
                if is_key_boundary(&lower, start) {
                    let mut p = after_key;
                    // Skip optional closing quote on JSON keys like `"psk": "secret"`.
                    if p < bytes.len() && matches!(bytes[p], b'"' | b'\'') {
                        p += 1;
                    }
                    while p < bytes.len() && matches!(bytes[p], b' ' | b'\t') {
                        p += 1;
                    }
                    if p < bytes.len() && matches!(bytes[p], b'=' | b':') {
                        let sep_end = p + 1;
                        if best.is_none_or(|(bstart, _)| start < bstart) {
                            best = Some((start, sep_end));
                        }
                        break;
                    }
                }
                search_from = after_key;
            }
        }

        let Some((_start, val_start)) = best else {
            out.push_str(&message[cursor..]);
            break;
        };

        out.push_str(&message[cursor..val_start]);

        let remainder = &message[val_start..];
        let trimmed_lead = remainder.len() - remainder.trim_start().len();
        out.push_str(&remainder[..trimmed_lead]);

        let after_lead = &remainder[trimmed_lead..];
        let (quote, body) = if let Some(rest) = after_lead.strip_prefix('"') {
            (Some('"'), rest)
        } else if let Some(rest) = after_lead.strip_prefix('\'') {
            (Some('\''), rest)
        } else {
            (None, after_lead)
        };

        if let Some(q) = quote {
            out.push(q);
            let mut end_offset = body.len();
            let b = body.as_bytes();
            let mut idx = 0;
            while idx < b.len() {
                if b[idx] == b'\\' && idx + 1 < b.len() {
                    idx += 2;
                    continue;
                }
                if b[idx] == q as u8 {
                    end_offset = idx;
                    break;
                }
                idx += 1;
            }
            if end_offset > 0 {
                out.push_str("[REDACTED]");
            }
            if end_offset < body.len() {
                out.push(q);
                cursor = val_start + trimmed_lead + 1 + end_offset + 1;
            } else {
                cursor = message.len();
            }
        } else {
            let end_offset = body
                .find(|c: char| c.is_whitespace() || c == ',' || c == ';' || c == ')' || c == '}')
                .unwrap_or(body.len());
            if end_offset > 0 {
                out.push_str("[REDACTED]");
                cursor = val_start + trimmed_lead + end_offset;
            } else {
                cursor = val_start + trimmed_lead;
            }
        }
    }
    out
}

pub fn log(level: LogLevel, target: &str, message: &str) {
    if let Some(mutex) = LOGGER.get() {
        if let Ok(guard) = mutex.lock() {
            if level < guard.min_level {
                return;
            }
            let safe_msg = redact_secrets(message);
            let ts = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let line = format!("[{ts}] {:<5} [{target}] {safe_msg}\n", level.as_str());
            if level >= LogLevel::Warn {
                let _ = std::io::stderr().write_all(line.as_bytes());
            }
            if let Some(ref path) = guard.path {
                rotate_if_needed(path);
                let mut opts = OpenOptions::new();
                opts.create(true).append(true);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::OpenOptionsExt;
                    opts.mode(0o600);
                }
                if let Ok(mut file) = opts.open(path) {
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
        let safe_msg = redact_secrets(message);
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let line = format!("[{ts}] {:<5} [{target}] {safe_msg}\n", level.as_str());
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
    fn redacts_passwords_psks_and_quoted_json() {
        assert_eq!(
            redact_secrets("connect failed password=mySecret123, retrying"),
            "connect failed password=[REDACTED], retrying"
        );
        assert_eq!(
            redact_secrets("wpa-psk: psk=hunter2"),
            "wpa-psk: [REDACTED]"
        );
        assert_eq!(
            redact_secrets(r#"{"psk": "correct horse battery", "ok": true}"#),
            r#"{"psk": "[REDACTED]", "ok": true}"#
        );
        assert_eq!(
            redact_secrets("password=\"my secret pass\" done"),
            "password=\"[REDACTED]\" done"
        );
        assert_eq!(
            redact_secrets(r#"{"psk": "abc\"defghi", "ok": true}"#),
            r#"{"psk": "[REDACTED]", "ok": true}"#
        );
        assert_eq!(
            redact_secrets("wifi_password:\t\"my secret\""),
            "wifi_password:\t\"[REDACTED]\""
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
