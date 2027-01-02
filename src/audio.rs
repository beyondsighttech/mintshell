use std::process::Command;

use crate::error::{AppError, AppResult};
use crate::log_info;

const MAX_VOLUME_PERCENT: u8 = 150;

#[derive(Debug, Clone)]
pub struct VolumeStatus {
    pub available: bool,
    pub percent: u8,
    pub muted: bool,
    pub mic_available: bool,
    pub mic_percent: u8,
    pub mic_muted: bool,
    pub error_message: Option<String>,
}

impl VolumeStatus {
    pub fn summary_text(&self) -> String {
        if !self.available {
            return format!(
                "Audio unavailable: {}",
                self.error_message.as_deref().unwrap_or("pactl failed")
            );
        }
        if self.muted {
            format!("Speaker muted ({}%)", self.percent)
        } else {
            format!("Speaker volume {}%", self.percent)
        }
    }

    pub fn mic_summary_text(&self) -> String {
        if !self.mic_available {
            return "Microphone unavailable".to_string();
        }
        if self.mic_muted {
            format!("Microphone muted ({}%)", self.mic_percent)
        } else {
            format!("Microphone {}%", self.mic_percent)
        }
    }
}

pub fn get_status() -> VolumeStatus {
    let (available, percent, muted, error_message) = read_pactl_target("sink", "@DEFAULT_SINK@");
    let (mic_available, mic_percent, mic_muted, _) = read_pactl_target("source", "@DEFAULT_SOURCE@");

    VolumeStatus {
        available,
        percent,
        muted,
        mic_available,
        mic_percent,
        mic_muted,
        error_message,
    }
}

fn pactl_cmd() -> Command {
    let mut cmd = Command::new("pactl");
    cmd.env("LC_ALL", "C");
    cmd
}

fn read_pactl_target(kind: &str, target: &str) -> (bool, u8, bool, Option<String>) {
    let vol_cmd = format!("get-{kind}-volume");
    let mute_cmd = format!("get-{kind}-mute");

    let vol_out = match pactl_cmd().args([&vol_cmd, target]).output() {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).to_string(),
        Ok(o) => {
            return (
                false,
                0,
                false,
                Some(String::from_utf8_lossy(&o.stderr).trim().to_string()),
            );
        }
        Err(e) => return (false, 0, false, Some(e.to_string())),
    };

    let (muted, mute_err) = match pactl_cmd().args([&mute_cmd, target]).output() {
        Ok(o) if o.status.success() => (parse_pactl_mute(&String::from_utf8_lossy(&o.stdout)), None),
        Ok(o) => (
            false,
            Some(String::from_utf8_lossy(&o.stderr).trim().to_string()),
        ),
        Err(e) => (false, Some(e.to_string())),
    };

    (
        true,
        parse_pactl_percent(&vol_out).unwrap_or(0),
        muted,
        mute_err,
    )
}

pub fn set_volume(percent: u8) -> AppResult<VolumeStatus> {
    let clamped = percent.min(MAX_VOLUME_PERCENT);
    let arg = format!("{clamped}%");
    let out = pactl_cmd()
        .args(["set-sink-volume", "@DEFAULT_SINK@", &arg])
        .output()
        .map_err(|e| AppError::Audio(format!("Failed to run pactl: {e}")))?;
    if !out.status.success() {
        return Err(AppError::Audio(format!(
            "Failed to set volume: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    log_info!("audio", "Set output volume to {clamped}%");
    Ok(get_status())
}

pub fn toggle_mute() -> AppResult<VolumeStatus> {
    let out = pactl_cmd()
        .args(["set-sink-mute", "@DEFAULT_SINK@", "toggle"])
        .output()
        .map_err(|e| AppError::Audio(format!("Failed to run pactl: {e}")))?;
    if !out.status.success() {
        return Err(AppError::Audio(format!(
            "Failed to toggle mute: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    log_info!("audio", "Toggled output mute");
    Ok(get_status())
}

pub fn toggle_mic_mute() -> AppResult<VolumeStatus> {
    let out = pactl_cmd()
        .args(["set-source-mute", "@DEFAULT_SOURCE@", "toggle"])
        .output()
        .map_err(|e| AppError::Audio(format!("Failed to run pactl: {e}")))?;
    if !out.status.success() {
        return Err(AppError::Audio(format!(
            "Failed to toggle microphone mute: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    log_info!("audio", "Toggled microphone mute");
    Ok(get_status())
}

/// Parses the first percentage reported by `pactl` (preserving boosted volume up to 150%).
pub fn parse_pactl_percent(output: &str) -> Option<u8> {
    for token in output.split_whitespace() {
        if let Some(num) = token.strip_suffix('%')
            && let Ok(val) = num.trim().parse::<u16>()
        {
            return Some(val.min(MAX_VOLUME_PERCENT as u16) as u8);
        }
    }
    None
}

pub fn parse_pactl_mute(output: &str) -> bool {
    output.to_ascii_lowercase().contains("yes")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_pactl_volume_and_mute_output() {
        let sample = "Volume: front-left: 52422 /  80% / -5.82 dB,   front-right: 52422 /  80% / -5.82 dB";
        assert_eq!(parse_pactl_percent(sample), Some(80));
        assert!(!parse_pactl_mute("Mute: no\n"));
        assert!(parse_pactl_mute("Mute: yes\n"));
    }

    #[test]
    fn preserves_boosted_volume_and_clamps_extreme_values() {
        assert_eq!(parse_pactl_percent("Volume: front-left: 125%"), Some(125));
        assert_eq!(parse_pactl_percent("Volume: front-left: 220%"), Some(150));
    }
}
