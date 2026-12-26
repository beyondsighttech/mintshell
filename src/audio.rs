use std::process::Command;

use crate::error::{AppError, AppResult};
use crate::log_info;

#[derive(Debug, Clone)]
pub struct VolumeStatus {
    pub available: bool,
    pub percent: u8,
    pub muted: bool,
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
            format!("Volume muted ({}%)", self.percent)
        } else {
            format!("Volume {}%", self.percent)
        }
    }
}

pub fn get_status() -> VolumeStatus {
    let vol_out = match Command::new("pactl")
        .args(["get-sink-volume", "@DEFAULT_SINK@"])
        .output()
    {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).to_string(),
        Ok(o) => {
            return VolumeStatus {
                available: false,
                percent: 0,
                muted: false,
                error_message: Some(String::from_utf8_lossy(&o.stderr).trim().to_string()),
            };
        }
        Err(e) => {
            return VolumeStatus {
                available: false,
                percent: 0,
                muted: false,
                error_message: Some(e.to_string()),
            };
        }
    };

    let mute_out = Command::new("pactl")
        .args(["get-sink-mute", "@DEFAULT_SINK@"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default();

    let percent = parse_pactl_percent(&vol_out).unwrap_or(0);
    let muted = parse_pactl_mute(&mute_out);

    VolumeStatus {
        available: true,
        percent,
        muted,
        error_message: None,
    }
}

pub fn set_volume(percent: u8) -> AppResult<VolumeStatus> {
    let clamped = percent.min(100);
    let arg = format!("{clamped}%");
    let out = Command::new("pactl")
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
    let out = Command::new("pactl")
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

pub fn parse_pactl_percent(output: &str) -> Option<u8> {
    for token in output.split_whitespace() {
        if let Some(num) = token.strip_suffix('%')
            && let Ok(val) = num.trim().parse::<u16>()
        {
            return Some(val.min(100) as u8);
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
    fn clamps_volume_above_100() {
        assert_eq!(parse_pactl_percent("Volume: front-left: 150%"), Some(100));
    }
}
