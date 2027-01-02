use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::config;
use crate::error::{AppError, AppResult};
use crate::{log_info, log_warn};

const REPO_API_LATEST: &str =
    "https://api.github.com/repos/beyondsighttech/mintshell/releases/latest";
const REPO_URL_PREFIX: &str = "https://github.com/beyondsighttech/mintshell/";
const ASSET_BIN_NAME: &str = "mintshell-linux-x86_64";
const ASSET_SHA_NAME: &str = "mintshell-linux-x86_64.sha256";
const AUTO_CHECK_INTERVAL_SECS: u64 = 24 * 60 * 60;
const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone)]
pub struct UpdateInfo {
    pub current_version: String,
    pub latest_tag: String,
    pub release_url: String,
    pub notes: String,
    pub asset_url: Option<String>,
    pub asset_sha_url: Option<String>,
    pub update_available: bool,
}

#[derive(Debug, Deserialize)]
struct GhRelease {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(Debug, Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct UpdateState {
    last_check_epoch: u64,
}

fn state_path() -> PathBuf {
    config::config_dir().join("update_state.json")
}

fn now_epoch() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn should_auto_check() -> bool {
    let raw = fs::read_to_string(state_path()).unwrap_or_default();
    let st: UpdateState = serde_json::from_str(&raw).unwrap_or_default();
    now_epoch().saturating_sub(st.last_check_epoch) >= AUTO_CHECK_INTERVAL_SECS
}

pub fn mark_checked_now() {
    let st = UpdateState {
        last_check_epoch: now_epoch(),
    };
    if let Ok(json) = serde_json::to_string_pretty(&st) {
        let p = state_path();
        if let Some(parent) = p.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let _ = config::write_private_file(&p, json.as_bytes());
    }
}

/// Strictly parses `vX.Y.Z` or `X.Y.Z` into `(major, minor, patch)`.
pub fn parse_semver(raw: &str) -> Option<(u64, u64, u64)> {
    let clean = raw.trim().strip_prefix('v').unwrap_or(raw.trim());
    let mut parts = clean.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next()?.parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    // Reject tags with unexpected leading/trailing whitespace or signs.
    if format!("{major}.{minor}.{patch}") != clean {
        return None;
    }
    Some((major, minor, patch))
}

pub fn is_valid_release_tag(tag: &str) -> bool {
    parse_semver(tag).is_some()
        && tag
            .bytes()
            .all(|b| b.is_ascii_digit() || b == b'.' || b == b'v')
}

pub fn is_newer_version(current: &str, latest: &str) -> bool {
    match (parse_semver(current), parse_semver(latest)) {
        (Some(cur), Some(lat)) => lat > cur,
        _ => false,
    }
}

fn is_safe_repo_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix(REPO_URL_PREFIX) else {
        return false;
    };
    !rest.contains("..")
        && !rest.contains('\\')
        && !rest.contains('@')
        && !rest.contains('?')
        && !rest.contains('#')
}

pub fn check_for_updates() -> AppResult<UpdateInfo> {
    let out = Command::new("curl")
        .args([
            "-fsSL",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--max-time",
            "12",
            "-H",
            "Accept: application/vnd.github+json",
            "-H",
            "User-Agent: MintShell-Updater",
            REPO_API_LATEST,
        ])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| AppError::Unavailable(format!("Could not run curl to check updates: {e}")))?;

    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(AppError::Network(if stderr.is_empty() {
            "Could not reach GitHub Releases to check for updates.".to_string()
        } else {
            format!("Update check failed: {stderr}")
        }));
    }

    let rel: GhRelease = serde_json::from_slice(&out.stdout)
        .map_err(|e| AppError::Network(format!("Invalid release metadata from GitHub: {e}")))?;

    parse_release_info(rel, CURRENT_VERSION)
}

fn parse_release_info(rel: GhRelease, current: &str) -> AppResult<UpdateInfo> {
    if !is_valid_release_tag(&rel.tag_name) {
        return Err(AppError::Network(format!(
            "Refusing unexpected release tag '{}'.",
            rel.tag_name
        )));
    }
    if !is_safe_repo_url(&rel.html_url) {
        return Err(AppError::Network(
            "Release URL did not match the official MintShell repository.".to_string(),
        ));
    }

    let latest_version = rel
        .tag_name
        .strip_prefix('v')
        .unwrap_or(&rel.tag_name)
        .to_string();
    let update_available = is_newer_version(current, &latest_version);

    let asset_url = rel
        .assets
        .iter()
        .find(|a| a.name == ASSET_BIN_NAME && is_safe_repo_url(&a.browser_download_url))
        .map(|a| a.browser_download_url.clone());
    let asset_sha_url = rel
        .assets
        .iter()
        .find(|a| a.name == ASSET_SHA_NAME && is_safe_repo_url(&a.browser_download_url))
        .map(|a| a.browser_download_url.clone());

    let notes = rel.body.trim().chars().take(1200).collect::<String>();

    Ok(UpdateInfo {
        current_version: current.to_string(),
        latest_tag: rel.tag_name,
        release_url: rel.html_url,
        notes,
        asset_url,
        asset_sha_url,
        update_available,
    })
}

fn download_https(url: &str, dest: &Path) -> AppResult<()> {
    if !url.starts_with("https://") {
        return Err(AppError::Network("Refusing non-HTTPS download URL.".to_string()));
    }
    let out = Command::new("curl")
        .args([
            "-fsSL",
            "--path-as-is",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--max-time",
            "120",
            "-H",
            "User-Agent: MintShell-Updater",
            "-o",
        ])
        .arg(dest)
        .arg(url)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| AppError::Unavailable(format!("Could not run curl: {e}")))?;

    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(AppError::Network(if stderr.is_empty() {
            "Download failed.".to_string()
        } else {
            format!("Download failed: {stderr}")
        }));
    }
    Ok(())
}

fn validate_tar_entries(tarball: &Path) -> AppResult<()> {
    let out = Command::new("tar")
        .args(["-tvzf"])
        .arg(tarball)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| AppError::Unavailable(format!("Could not run tar: {e}")))?;
    if !out.status.success() {
        return Err(AppError::Network(
            "Downloaded release archive is invalid or corrupted.".to_string(),
        ));
    }
    let listing = String::from_utf8_lossy(&out.stdout);
    for line in listing.lines() {
        if line.is_empty() {
            continue;
        }
        // Only allow regular files ('-') and directories ('d'); reject symlinks, hardlinks, FIFOs, devices.
        let type_char = line.chars().next().unwrap_or('?');
        if !matches!(type_char, '-' | 'd') {
            return Err(AppError::Network(
                "Refusing release archive containing links or special files.".to_string(),
            ));
        }
        let Some(entry) = line.split_whitespace().nth(5) else {
            return Err(AppError::Network(
                "Refusing malformed release archive listing.".to_string(),
            ));
        };
        let p = Path::new(entry);
        if p.is_absolute()
            || p.components()
                .any(|c| matches!(c, Component::ParentDir | Component::RootDir | Component::Prefix(_)))
        {
            return Err(AppError::Network(
                "Refusing release archive with unsafe path traversal entry.".to_string(),
            ));
        }
    }
    Ok(())
}

fn verify_sha256(file: &Path, sha_file: &Path) -> AppResult<()> {
    let raw = fs::read_to_string(sha_file)
        .map_err(|e| AppError::Network(format!("Could not read checksum file: {e}")))?;
    let expected = raw
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    if expected.len() != 64 || !expected.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(AppError::Network("Invalid SHA-256 checksum format.".to_string()));
    }
    let out = Command::new("sha256sum")
        .arg(file)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| AppError::Unavailable(format!("Could not run sha256sum: {e}")))?;
    if !out.status.success() {
        return Err(AppError::Network("Failed to compute SHA-256 checksum.".to_string()));
    }
    let actual = String::from_utf8_lossy(&out.stdout)
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    if actual != expected {
        return Err(AppError::Network(
            "Checksum mismatch: downloaded binary failed integrity verification.".to_string(),
        ));
    }
    Ok(())
}

pub fn install_target_path() -> AppResult<PathBuf> {
    if let Ok(exe) = std::env::current_exe()
        && let Some(parent) = exe.parent()
        && parent.exists()
        && exe.file_name().is_some_and(|n| n == "mintshell")
        && !exe.to_string_lossy().contains("/target/")
    {
        return Ok(exe);
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| AppError::Unavailable("HOME environment variable is unset.".to_string()))?;
    Ok(home.join(".local/bin/mintshell"))
}

fn copy_file_atomic(src: &Path, dst: &Path, mode: u32) -> AppResult<()> {
    let parent = dst
        .parent()
        .ok_or_else(|| AppError::Io("Invalid destination path.".to_string()))?;
    fs::create_dir_all(parent)?;
    let tmp = parent.join(format!(".mintshell.{}.{}.tmp", std::process::id(), now_epoch()));
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(mode);
    }
    let mut out = opts
        .open(&tmp)
        .map_err(|e| AppError::Io(format!("Could not stage file: {e}")))?;
    let mut input = fs::File::open(src)
        .map_err(|e| AppError::Io(format!("Could not open source file: {e}")))?;
    if let Err(e) = std::io::copy(&mut input, &mut out) {
        let _ = fs::remove_file(&tmp);
        return Err(AppError::Io(format!("Could not copy file: {e}")));
    }
    drop(out);
    if let Err(e) = fs::rename(&tmp, dst) {
        let _ = fs::remove_file(&tmp);
        return Err(AppError::Io(format!("Could not replace {}: {e}", dst.display())));
    }
    Ok(())
}

fn install_binary_atomically(new_bin: &Path, target: &Path) -> AppResult<PathBuf> {
    let meta = fs::symlink_metadata(new_bin)
        .map_err(|e| AppError::Io(format!("Cannot inspect new binary: {e}")))?;
    if !meta.file_type().is_file() || meta.len() == 0 {
        return Err(AppError::Io("Refusing to install empty or non-regular binary file.".to_string()));
    }
    let parent = target
        .parent()
        .ok_or_else(|| AppError::Io("Invalid install path.".to_string()))?;
    fs::create_dir_all(parent)?;

    let bak = parent.join("mintshell.bak");
    if target.exists() {
        copy_file_atomic(target, &bak, 0o755)?;
    }
    copy_file_atomic(new_bin, target, 0o755)?;
    Ok(bak)
}

/// Downloads, verifies (SHA-256 for prebuilt binary, or builds from the official
/// GitHub release tarball via `cargo`), and atomically replaces `~/.local/bin/mintshell`
/// while preserving `~/.local/bin/mintshell.bak` for instant rollback.
pub fn install_update(info: &UpdateInfo) -> AppResult<String> {
    if !is_valid_release_tag(&info.latest_tag) {
        return Err(AppError::Network("Invalid release tag.".to_string()));
    }
    let work = std::env::temp_dir().join(format!(
        "mintshell_update_{}_{}",
        std::process::id(),
        now_epoch()
    ));
    let mut dir_builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        dir_builder.mode(0o700);
    }
    dir_builder.create(&work)?;
    let target = install_target_path()?;

    let result = (|| -> AppResult<String> {
        // Prefer prebuilt binary ONLY on x86_64 AND when a matching SHA-256 checksum asset exists.
        if cfg!(target_arch = "x86_64")
            && let (Some(bin_url), Some(sha_url)) = (&info.asset_url, &info.asset_sha_url)
            && is_safe_repo_url(bin_url)
            && is_safe_repo_url(sha_url)
        {
            log_info!("updater", "Downloading verified binary for {}", info.latest_tag);
            let bin_dl = work.join(ASSET_BIN_NAME);
            let sha_dl = work.join(ASSET_SHA_NAME);
            download_https(bin_url, &bin_dl)?;
            download_https(sha_url, &sha_dl)?;
            verify_sha256(&bin_dl, &sha_dl)?;
            install_binary_atomically(&bin_dl, &target)?;
            return Ok(format!(
                "Updated MintShell to {} (SHA-256 verified). Restart open MintShell windows to use the new version.",
                info.latest_tag
            ));
        }

        // Source-tarball build fallback (works for every tagged GitHub release).
        let tarball_url = format!(
            "https://github.com/beyondsighttech/mintshell/archive/refs/tags/{}.tar.gz",
            info.latest_tag
        );
        log_info!("updater", "Downloading source release {}", info.latest_tag);
        let tarball = work.join("release.tar.gz");
        download_https(&tarball_url, &tarball)?;
        validate_tar_entries(&tarball)?;

        let src_dir = work.join("src");
        fs::create_dir_all(&src_dir)?;
        let extract = Command::new("tar")
            .args(["-xzf"])
            .arg(&tarball)
            .args(["--strip-components=1", "-C"])
            .arg(&src_dir)
            .stdin(Stdio::null())
            .output()
            .map_err(|e| AppError::Unavailable(format!("Could not run tar: {e}")))?;
        if !extract.status.success() {
            return Err(AppError::Io("Failed to extract release tarball.".to_string()));
        }

        let manifest = src_dir.join("Cargo.toml");
        if !manifest.exists() {
            return Err(AppError::Io(
                "Release archive does not contain Cargo.toml.".to_string(),
            ));
        }

        log_info!("updater", "Building {} from source...", info.latest_tag);
        let build = Command::new("cargo")
            .current_dir(&src_dir)
            .args(["build", "--release", "--locked", "--manifest-path"])
            .arg(&manifest)
            .stdin(Stdio::null())
            .output()
            .map_err(|e| {
                AppError::Unavailable(format!(
                    "cargo is required to build source updates (no signed binary asset attached): {e}"
                ))
            })?;
        if !build.status.success() {
            let stderr = String::from_utf8_lossy(&build.stderr);
            let tail = stderr
                .lines()
                .rev()
                .take(4)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect::<Vec<_>>()
                .join(" | ");
            log_warn!("updater", "Release build failed: {tail}");
            return Err(AppError::Io(format!("Update build failed: {tail}")));
        }

        let built_bin = src_dir.join("target/release/mintshell");
        if !built_bin.exists() {
            return Err(AppError::Io("Built binary not found after cargo build.".to_string()));
        }
        install_binary_atomically(&built_bin, &target)?;
        Ok(format!(
            "Updated MintShell to {} (built from source). Restart open MintShell windows to use the new version.",
            info.latest_tag
        ))
    })();

    let _ = fs::remove_dir_all(&work);
    result
}

pub fn rollback_update() -> AppResult<String> {
    let target = install_target_path()?;
    let bak = target
        .parent()
        .ok_or_else(|| AppError::Io("Invalid install path.".to_string()))?
        .join("mintshell.bak");
    if !bak.exists() {
        return Err(AppError::Unavailable(
            "No previous backup binary (~/.local/bin/mintshell.bak) found.".to_string(),
        ));
    }
    let meta = fs::symlink_metadata(&bak)
        .map_err(|e| AppError::Io(format!("Cannot inspect backup binary: {e}")))?;
    if !meta.file_type().is_file() || meta.len() == 0 {
        return Err(AppError::Unavailable("Backup binary is empty or invalid.".to_string()));
    }
    copy_file_atomic(&bak, &target, 0o755)?;
    log_info!("updater", "Rolled back binary from {}", bak.display());
    Ok("Restored previous MintShell binary from backup.".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_semver_and_rejects_bad_tags() {
        assert_eq!(parse_semver("v0.2.0"), Some((0, 2, 0)));
        assert_eq!(parse_semver("1.10.3"), Some((1, 10, 3)));
        assert_eq!(parse_semver("v0.2.0;rm"), None);
        assert_eq!(parse_semver("0.2"), None);
        assert!(is_newer_version("0.2.0", "0.2.1"));
        assert!(is_newer_version("0.2.0", "v0.3.0"));
        assert!(!is_newer_version("0.3.0", "0.3.0"));
        assert!(!is_newer_version("0.3.0", "0.2.9"));
        assert!(is_valid_release_tag("v0.3.0"));
        assert!(!is_valid_release_tag("v0.3.0/../evil"));
        assert!(is_safe_repo_url("https://github.com/beyondsighttech/mintshell/releases/tag/v0.3.0"));
        assert!(!is_safe_repo_url("https://github.com/beyondsighttech/mintshell/../../attacker/evil"));
    }

    #[test]
    fn parses_release_metadata_and_rejects_foreign_urls() {
        let ok_rel = GhRelease {
            tag_name: "v0.3.0".into(),
            html_url: "https://github.com/beyondsighttech/mintshell/releases/tag/v0.3.0".into(),
            body: "Bug fixes".into(),
            assets: vec![
                GhAsset {
                    name: ASSET_BIN_NAME.into(),
                    browser_download_url: "https://github.com/beyondsighttech/mintshell/releases/download/v0.3.0/mintshell-linux-x86_64".into(),
                },
                GhAsset {
                    name: ASSET_SHA_NAME.into(),
                    browser_download_url: "https://evil.example/fake.sha256".into(),
                },
            ],
        };
        let info = parse_release_info(ok_rel, "0.2.0").unwrap();
        assert!(info.update_available);
        assert!(info.asset_url.is_some());
        assert!(info.asset_sha_url.is_none());

        let bad_rel = GhRelease {
            tag_name: "v0.3.0".into(),
            html_url: "https://evil.example/tag".into(),
            body: String::new(),
            assets: vec![],
        };
        assert!(parse_release_info(bad_rel, "0.2.0").is_err());
    }
}
