use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::{OwnedObjectPath, OwnedValue};

use crate::error::{AppError, AppResult};
use crate::log_info;

#[derive(Debug, Clone)]
pub struct BatteryStatus {
    pub present: bool,
    pub percentage: f64,
    pub state_text: String,
    pub time_text: Option<String>,
}

impl BatteryStatus {
    pub fn summary_text(&self) -> String {
        if !self.present {
            if self.state_text == "Unavailable" {
                return "Battery status unavailable".to_string();
            }
            return "AC Power (no battery reported)".to_string();
        }
        let pct = self.percentage.round() as u32;
        if let Some(ref time) = self.time_text {
            format!("Battery {pct}%, {}, {time}", self.state_text)
        } else {
            format!("Battery {pct}%, {}", self.state_text)
        }
    }
}

#[derive(Debug, Clone)]
pub struct PowerProfileStatus {
    pub available: bool,
    pub active_profile: String,
    pub profiles: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct BrightnessStatus {
    pub available: bool,
    pub device_name: String,
    pub percent: u8,
    pub max_raw: u32,
}

impl BrightnessStatus {
    pub fn summary_text(&self) -> String {
        if !self.available {
            return "Brightness control unavailable".to_string();
        }
        format!("Screen brightness {}%", self.percent)
    }
}

#[derive(Debug, Clone)]
pub struct BluetoothDevice {
    pub path: String,
    pub name: String,
    pub address: String,
    pub connected: bool,
}

impl BluetoothDevice {
    pub fn accessible_label(&self) -> String {
        let state = if self.connected {
            "Connected"
        } else {
            "Paired, not connected"
        };
        format!("{}, {state} ({})", self.name, self.address)
    }
}

#[derive(Debug, Clone)]
pub struct BluetoothStatus {
    pub available: bool,
    pub adapter_path: Option<String>,
    pub alias: String,
    pub powered: bool,
    pub devices: Vec<BluetoothDevice>,
}

impl BluetoothStatus {
    pub fn summary_text(&self) -> String {
        if !self.available {
            return "Bluetooth unavailable".to_string();
        }
        if self.powered {
            format!("Bluetooth On ({})", self.alias)
        } else {
            format!("Bluetooth Off ({})", self.alias)
        }
    }
}

#[derive(Debug, Clone)]
pub struct SystemSnapshot {
    pub battery: BatteryStatus,
    pub power_profile: PowerProfileStatus,
    pub brightness: BrightnessStatus,
    pub bluetooth: BluetoothStatus,
}

fn system_conn() -> AppResult<Connection> {
    zbus::blocking::connection::Builder::system()
        .map_err(|e| AppError::Unavailable(format!("System D-Bus unavailable: {e}")))?
        .method_timeout(Duration::from_secs(3))
        .build()
        .map_err(|e| AppError::Unavailable(format!("Cannot connect to system D-Bus: {e}")))
}

pub fn get_system_snapshot() -> SystemSnapshot {
    let brightness = read_brightness();
    let Ok(conn) = system_conn() else {
        return SystemSnapshot {
            battery: BatteryStatus {
                present: false,
                percentage: 0.0,
                state_text: "Unavailable".to_string(),
                time_text: None,
            },
            power_profile: PowerProfileStatus {
                available: false,
                active_profile: String::new(),
                profiles: Vec::new(),
            },
            brightness,
            bluetooth: BluetoothStatus {
                available: false,
                adapter_path: None,
                alias: String::new(),
                powered: false,
                devices: Vec::new(),
            },
        };
    };

    SystemSnapshot {
        battery: read_battery(&conn),
        power_profile: read_power_profile(&conn),
        brightness,
        bluetooth: read_bluetooth(&conn),
    }
}

pub fn read_brightness() -> BrightnessStatus {
    let root = Path::new("/sys/class/backlight");
    let Ok(entries) = fs::read_dir(root) else {
        return BrightnessStatus {
            available: false,
            device_name: String::new(),
            percent: 0,
            max_raw: 0,
        };
    };

    let mut dirs: Vec<_> = entries.flatten().map(|e| e.path()).collect();
    // Prefer `raw` (intel_backlight/amdgpu_bl0) over `firmware`/`platform` (acpi_video0).
    dirs.sort_by_key(|dir| {
        let kind = fs::read_to_string(dir.join("type")).unwrap_or_default();
        let rank = match kind.trim() {
            "raw" => 0u8,
            "firmware" => 1u8,
            "platform" => 2u8,
            _ => 3u8,
        };
        let name = dir
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        (rank, name)
    });
    for dir in dirs {
        let Some(name) = dir.file_name().map(|n| n.to_string_lossy().to_string()) else {
            continue;
        };
        let cur = fs::read_to_string(dir.join("actual_brightness"))
            .or_else(|_| fs::read_to_string(dir.join("brightness")))
            .ok()
            .and_then(|s| s.trim().parse::<u32>().ok());
        let max = fs::read_to_string(dir.join("max_brightness"))
            .ok()
            .and_then(|s| s.trim().parse::<u32>().ok());
        if let (Some(c), Some(m)) = (cur, max)
            && m > 0
        {
            return BrightnessStatus {
                available: true,
                device_name: name,
                percent: raw_to_percent(c, m),
                max_raw: m,
            };
        }
    }

    BrightnessStatus {
        available: false,
        device_name: String::new(),
        percent: 0,
        max_raw: 0,
    }
}

/// Sets backlight brightness safely via systemd-logind (`SetBrightness`), requiring no root.
pub fn set_brightness(device_name: &str, max_raw: u32, percent: u8) -> AppResult<BrightnessStatus> {
    if device_name.is_empty() || max_raw == 0 {
        return Err(AppError::Unavailable("No adjustable backlight found.".to_string()));
    }
    let clamped = percent.clamp(5, 100);
    let raw = percent_to_raw(clamped, max_raw);
    let conn = system_conn()?;
    let session = Proxy::new(
        &conn,
        "org.freedesktop.login1",
        "/org/freedesktop/login1/session/auto",
        "org.freedesktop.login1.Session",
    )
    .map_err(|e| AppError::Unavailable(format!("logind session unavailable: {e}")))?;

    session
        .call::<_, _, ()>("SetBrightness", &("backlight", device_name, raw))
        .map_err(|e| AppError::DBus(format!("Could not set screen brightness: {e}")))?;
    log_info!("system_status", "Set brightness to {clamped}%");
    Ok(read_brightness())
}

pub fn raw_to_percent(raw: u32, max_raw: u32) -> u8 {
    if max_raw == 0 {
        return 0;
    }
    (((raw as f64 / max_raw as f64) * 100.0).round() as u32).min(100) as u8
}

pub fn percent_to_raw(percent: u8, max_raw: u32) -> u32 {
    let clamped = percent.clamp(5, 100) as f64;
    ((clamped / 100.0) * max_raw as f64).round().max(1.0) as u32
}

fn read_battery(conn: &Connection) -> BatteryStatus {
    let Ok(proxy) = Proxy::new(
        conn,
        "org.freedesktop.UPower",
        "/org/freedesktop/UPower/devices/DisplayDevice",
        "org.freedesktop.UPower.Device",
    ) else {
        return BatteryStatus {
            present: false,
            percentage: 0.0,
            state_text: "Unavailable".to_string(),
            time_text: None,
        };
    };

    let present = proxy.get_property::<bool>("IsPresent").unwrap_or(false);
    if !present {
        return BatteryStatus {
            present: false,
            percentage: 0.0,
            state_text: "AC Power".to_string(),
            time_text: None,
        };
    }

    let percentage = proxy.get_property::<f64>("Percentage").unwrap_or(0.0);
    let state = proxy.get_property::<u32>("State").unwrap_or(0);
    let state_text = match state {
        1 => "Charging",
        2 => "Discharging",
        3 => "Empty",
        4 => "Fully charged",
        5 => "Pending charge",
        6 => "Pending discharge",
        _ => "Unknown",
    }
    .to_string();

    let time_text = if state == 2 {
        let secs = proxy.get_property::<i64>("TimeToEmpty").unwrap_or(0);
        format_duration_secs(secs).map(|t| format!("{t} remaining"))
    } else if state == 1 {
        let secs = proxy.get_property::<i64>("TimeToFull").unwrap_or(0);
        format_duration_secs(secs).map(|t| format!("{t} until full"))
    } else {
        None
    };

    BatteryStatus {
        present: true,
        percentage,
        state_text,
        time_text,
    }
}

fn read_power_profile(conn: &Connection) -> PowerProfileStatus {
    const PPD_ENDPOINTS: &[(&str, &str)] = &[
        (
            "org.freedesktop.UPower.PowerProfiles",
            "/org/freedesktop/UPower/PowerProfiles",
        ),
        (
            "net.hadess.PowerProfiles",
            "/net/hadess/PowerProfiles",
        ),
    ];

    for &(iface, path) in PPD_ENDPOINTS {
        let Ok(proxy) = Proxy::new(conn, iface, path, iface) else {
            continue;
        };
        let Ok(active_profile) = proxy.get_property::<String>("ActiveProfile") else {
            continue;
        };

        let profiles = proxy
            .get_property::<Vec<HashMap<String, OwnedValue>>>("Profiles")
            .ok()
            .map(|list| {
                list.into_iter()
                    .filter_map(|m| {
                        m.get("Profile")
                            .and_then(|v| String::try_from(v.clone()).ok())
                    })
                    .collect::<Vec<_>>()
            })
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| {
                vec![
                    "power-saver".to_string(),
                    "balanced".to_string(),
                    "performance".to_string(),
                ]
            });

        return PowerProfileStatus {
            available: true,
            active_profile,
            profiles,
        };
    }

    PowerProfileStatus {
        available: false,
        active_profile: String::new(),
        profiles: Vec::new(),
    }
}

pub fn set_power_profile(profile: &str) -> AppResult<String> {
    let conn = system_conn()?;
    const PPD_ENDPOINTS: &[(&str, &str)] = &[
        (
            "org.freedesktop.UPower.PowerProfiles",
            "/org/freedesktop/UPower/PowerProfiles",
        ),
        (
            "net.hadess.PowerProfiles",
            "/net/hadess/PowerProfiles",
        ),
    ];
    let mut last_err = None;
    for &(iface, path) in PPD_ENDPOINTS {
        let Ok(proxy) = Proxy::new(&conn, iface, path, iface) else {
            continue;
        };
        match proxy.set_property("ActiveProfile", profile) {
            Ok(()) => {
                log_info!("system_status", "Set power profile to {profile}");
                return Ok(format!("Power profile set to {profile}"));
            }
            Err(e) => last_err = Some(e.to_string()),
        }
    }
    Err(AppError::Unavailable(format!(
        "Power profiles unavailable: {}",
        last_err.unwrap_or_else(|| "service not running".to_string())
    )))
}

fn read_bluetooth(conn: &Connection) -> BluetoothStatus {
    let Ok(om) = Proxy::new(conn, "org.bluez", "/", "org.freedesktop.DBus.ObjectManager") else {
        return BluetoothStatus {
            available: false,
            adapter_path: None,
            alias: String::new(),
            powered: false,
            devices: Vec::new(),
        };
    };

    let Ok(objects) = om.call::<_, _, HashMap<OwnedObjectPath, HashMap<String, HashMap<String, OwnedValue>>>>(
        "GetManagedObjects",
        &(),
    ) else {
        return BluetoothStatus {
            available: false,
            adapter_path: None,
            alias: String::new(),
            powered: false,
            devices: Vec::new(),
        };
    };

    let mut adapters: Vec<(bool, String, String)> = Vec::new();
    for (path, ifaces) in &objects {
        if let Some(props) = ifaces.get("org.bluez.Adapter1") {
            let pwr = props
                .get("Powered")
                .and_then(|v| bool::try_from(v.clone()).ok())
                .unwrap_or(false);
            let a = props
                .get("Alias")
                .and_then(|v| String::try_from(v.clone()).ok())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "Adapter".to_string());
            adapters.push((pwr, path.to_string(), a));
        }
    }
    adapters.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let (powered, adapter_path, alias) = match adapters.into_iter().next() {
        Some((p, path, a)) => (p, Some(path), a),
        None => (false, None, String::new()),
    };

    let mut devices = Vec::new();
    if let Some(ref chosen_adapter) = adapter_path {
        for (path, ifaces) in objects {
            if let Some(dprops) = ifaces.get("org.bluez.Device1") {
                let paired = dprops
                    .get("Paired")
                    .and_then(|v| bool::try_from(v.clone()).ok())
                    .unwrap_or(false);
                if !paired {
                    continue;
                }
                let dev_adapter = dprops
                    .get("Adapter")
                    .and_then(|v| OwnedObjectPath::try_from(v.clone()).ok())
                    .map(|p| p.to_string());
                if let Some(ref da) = dev_adapter
                    && da != chosen_adapter
                {
                    continue;
                }
                let address = dprops
                    .get("Address")
                    .and_then(|v| String::try_from(v.clone()).ok())
                    .unwrap_or_default();
                let name = dprops
                    .get("Alias")
                    .and_then(|v| String::try_from(v.clone()).ok())
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| {
                        dprops
                            .get("Name")
                            .and_then(|v| String::try_from(v.clone()).ok())
                            .filter(|s| !s.trim().is_empty())
                    })
                    .unwrap_or_else(|| address.clone());
                let connected = dprops
                    .get("Connected")
                    .and_then(|v| bool::try_from(v.clone()).ok())
                    .unwrap_or(false);
                devices.push(BluetoothDevice {
                    path: path.to_string(),
                    name,
                    address,
                    connected,
                });
            }
        }
    }

    devices.sort_by(|a, b| {
        b.connected
            .cmp(&a.connected)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });

    BluetoothStatus {
        available: adapter_path.is_some(),
        adapter_path,
        alias,
        powered,
        devices,
    }
}

pub fn set_bluetooth_powered(adapter_path: &str, powered: bool) -> AppResult<BluetoothStatus> {
    let conn = system_conn()?;
    let proxy = Proxy::new(&conn, "org.bluez", adapter_path, "org.bluez.Adapter1")
        .map_err(|e| AppError::Unavailable(format!("Bluetooth adapter unavailable: {e}")))?;
    proxy
        .set_property("Powered", powered)
        .map_err(|e| AppError::DBus(format!("Could not change Bluetooth power state: {e}")))?;
    log_info!("system_status", "Set Bluetooth Powered={powered}");
    Ok(read_bluetooth(&conn))
}

pub fn set_bluetooth_device_connected(
    device_path: &str,
    device_name: &str,
    connect: bool,
) -> AppResult<(BluetoothStatus, String)> {
    let conn = zbus::blocking::connection::Builder::system()
        .map_err(|e| AppError::Unavailable(format!("System D-Bus unavailable: {e}")))?
        .method_timeout(Duration::from_secs(12))
        .build()
        .map_err(|e| AppError::Unavailable(format!("Cannot connect to system D-Bus: {e}")))?;

    let proxy = Proxy::new(&conn, "org.bluez", device_path, "org.bluez.Device1")
        .map_err(|e| AppError::Unavailable(format!("Bluetooth device unavailable: {e}")))?;
    let method = if connect { "Connect" } else { "Disconnect" };
    proxy
        .call::<_, _, ()>(method, &())
        .map_err(|e| {
            AppError::DBus(format!(
                "Could not {} Bluetooth device '{device_name}': {e}",
                if connect { "connect to" } else { "disconnect" }
            ))
        })?;
    log_info!(
        "system_status",
        "Bluetooth device '{device_name}' {method} succeeded"
    );
    let conn_fast = system_conn().ok();
    let msg = if connect {
        format!("Connected to {device_name}.")
    } else {
        format!("Disconnected {device_name}.")
    };
    let status = conn_fast
        .as_ref()
        .map(read_bluetooth)
        .unwrap_or_else(|| read_bluetooth(&conn));
    Ok((status, msg))
}

pub fn lock_screen() -> AppResult<()> {
    lock_screen_with_cmd("mate-screensaver-command -l")
}

pub fn lock_screen_with_cmd(lock_cmd: &str) -> AppResult<()> {
    let trimmed = lock_cmd.trim();
    if trimmed.is_empty() || trimmed == "mate-screensaver-command -l" {
        if let Ok(conn) = zbus::blocking::connection::Builder::session()
            .and_then(|b| Ok(b.method_timeout(Duration::from_secs(2))))
            .and_then(|b| b.build())
            && let Ok(proxy) = Proxy::new(
                &conn,
                "org.mate.ScreenSaver",
                "/org/mate/ScreenSaver",
                "org.mate.ScreenSaver",
            )
        {
            match proxy.call::<_, _, ()>("Lock", &()) {
                Ok(()) => {
                    log_info!("system_status", "Locked screen via org.mate.ScreenSaver");
                    return Ok(());
                }
                Err(e) => {
                    crate::log_warn!("system_status", "org.mate.ScreenSaver Lock failed: {e}");
                }
            }
        }
    }

    let parts = crate::launcher::tokenize_command(trimmed)?;
    let Some((program, args)) = parts.split_first() else {
        return Err(AppError::Launch("Configured lock command is empty.".to_string()));
    };
    let status = Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map_err(|e| AppError::Launch(format!("Failed to lock screen: {e}")))?;
    if !status.success() {
        return Err(AppError::Launch(format!(
            "Screen lock command exited with status {status}"
        )));
    }
    Ok(())
}

pub fn format_duration_secs(secs: i64) -> Option<String> {
    if secs <= 0 {
        return None;
    }
    if secs < 60 {
        return Some("< 1m".to_string());
    }
    let hours = secs / 3600;
    let mins = (secs % 3600) / 60;
    if hours > 0 {
        Some(format!("{hours}h {mins}m"))
    } else {
        Some(format!("{mins}m"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_battery_duration_cleanly() {
        assert_eq!(format_duration_secs(0), None);
        assert_eq!(format_duration_secs(30).as_deref(), Some("< 1m"));
        assert_eq!(format_duration_secs(1800).as_deref(), Some("30m"));
        assert_eq!(format_duration_secs(5400).as_deref(), Some("1h 30m"));
        let unavail = BatteryStatus {
            present: false,
            percentage: 0.0,
            state_text: "Unavailable".to_string(),
            time_text: None,
        };
        assert_eq!(unavail.summary_text(), "Battery status unavailable");
    }

    #[test]
    fn converts_brightness_raw_and_percent() {
        assert_eq!(raw_to_percent(19200, 96000), 20);
        assert_eq!(percent_to_raw(50, 96000), 48000);
        assert_eq!(percent_to_raw(0, 96000), 4800); // clamped to 5% floor
    }
}
