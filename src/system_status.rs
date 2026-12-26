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
    dirs.sort();
    for dir in dirs {
        let Some(name) = dir.file_name().map(|n| n.to_string_lossy().to_string()) else {
            continue;
        };
        let cur = fs::read_to_string(dir.join("brightness"))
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
    let Ok(proxy) = Proxy::new(
        conn,
        "org.freedesktop.UPower.PowerProfiles",
        "/org/freedesktop/UPower/PowerProfiles",
        "org.freedesktop.UPower.PowerProfiles",
    ) else {
        return PowerProfileStatus {
            available: false,
            active_profile: String::new(),
            profiles: Vec::new(),
        };
    };

    let Ok(active_profile) = proxy.get_property::<String>("ActiveProfile") else {
        return PowerProfileStatus {
            available: false,
            active_profile: String::new(),
            profiles: Vec::new(),
        };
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

    PowerProfileStatus {
        available: true,
        active_profile,
        profiles,
    }
}

pub fn set_power_profile(profile: &str) -> AppResult<String> {
    let conn = system_conn()?;
    let proxy = Proxy::new(
        &conn,
        "org.freedesktop.UPower.PowerProfiles",
        "/org/freedesktop/UPower/PowerProfiles",
        "org.freedesktop.UPower.PowerProfiles",
    )
    .map_err(|e| AppError::Unavailable(format!("Power profiles unavailable: {e}")))?;
    proxy
        .set_property("ActiveProfile", profile)
        .map_err(|e| AppError::DBus(format!("Could not set power profile: {e}")))?;
    log_info!("system_status", "Set power profile to {profile}");
    Ok(format!("Power profile set to {profile}"))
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

    let mut adapter_path = None;
    let mut alias = String::new();
    let mut powered = false;
    let mut devices = Vec::new();

    for (path, ifaces) in objects {
        if adapter_path.is_none()
            && let Some(props) = ifaces.get("org.bluez.Adapter1")
        {
            powered = props
                .get("Powered")
                .and_then(|v| bool::try_from(v.clone()).ok())
                .unwrap_or(false);
            alias = props
                .get("Alias")
                .and_then(|v| String::try_from(v.clone()).ok())
                .unwrap_or_else(|| "Adapter".to_string());
            adapter_path = Some(path.to_string());
        }
        if let Some(dprops) = ifaces.get("org.bluez.Device1") {
            let paired = dprops
                .get("Paired")
                .and_then(|v| bool::try_from(v.clone()).ok())
                .unwrap_or(false);
            if !paired {
                continue;
            }
            let address = dprops
                .get("Address")
                .and_then(|v| String::try_from(v.clone()).ok())
                .unwrap_or_default();
            let name = dprops
                .get("Alias")
                .or_else(|| dprops.get("Name"))
                .and_then(|v| String::try_from(v.clone()).ok())
                .filter(|s| !s.is_empty())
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
    let msg = if connect {
        format!("Connected to {device_name}.")
    } else {
        format!("Disconnected {device_name}.")
    };
    Ok((read_bluetooth(&conn), msg))
}

pub fn lock_screen() -> AppResult<()> {
    if let Ok(conn) = zbus::blocking::connection::Builder::session()
        .and_then(|b| Ok(b.method_timeout(Duration::from_secs(2))))
        .and_then(|b| b.build())
        && let Ok(proxy) = Proxy::new(
            &conn,
            "org.mate.ScreenSaver",
            "/org/mate/ScreenSaver",
            "org.mate.ScreenSaver",
        )
        && proxy.call::<_, _, ()>("Lock", &()).is_ok()
    {
        log_info!("system_status", "Locked screen via org.mate.ScreenSaver");
        return Ok(());
    }

    let status = Command::new("mate-screensaver-command")
        .arg("-l")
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
        assert_eq!(format_duration_secs(1800).as_deref(), Some("30m"));
        assert_eq!(format_duration_secs(5400).as_deref(), Some("1h 30m"));
    }

    #[test]
    fn converts_brightness_raw_and_percent() {
        assert_eq!(raw_to_percent(19200, 96000), 20);
        assert_eq!(percent_to_raw(50, 96000), 48000);
        assert_eq!(percent_to_raw(0, 96000), 4800); // clamped to 5% floor
    }
}
