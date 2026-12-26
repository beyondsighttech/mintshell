use std::collections::HashMap;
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
pub struct BluetoothStatus {
    pub available: bool,
    pub adapter_path: Option<String>,
    pub alias: String,
    pub powered: bool,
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
    pub bluetooth: BluetoothStatus,
}

fn system_conn() -> AppResult<Connection> {
    zbus::blocking::connection::Builder::system()
        .map_err(|e| AppError::Unavailable(format!("System D-Bus unavailable: {e}")))?
        .method_timeout(Duration::from_secs(2))
        .build()
        .map_err(|e| AppError::Unavailable(format!("Cannot connect to system D-Bus: {e}")))
}

pub fn get_system_snapshot() -> SystemSnapshot {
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
            bluetooth: BluetoothStatus {
                available: false,
                adapter_path: None,
                alias: String::new(),
                powered: false,
            },
        };
    };

    SystemSnapshot {
        battery: read_battery(&conn),
        power_profile: read_power_profile(&conn),
        bluetooth: read_bluetooth(&conn),
    }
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
    let Ok(om) = Proxy::new(
        conn,
        "org.bluez",
        "/",
        "org.freedesktop.DBus.ObjectManager",
    ) else {
        return BluetoothStatus {
            available: false,
            adapter_path: None,
            alias: String::new(),
            powered: false,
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
        };
    };

    for (path, ifaces) in objects {
        if let Some(props) = ifaces.get("org.bluez.Adapter1") {
            let powered = props
                .get("Powered")
                .and_then(|v| bool::try_from(v.clone()).ok())
                .unwrap_or(false);
            let alias = props
                .get("Alias")
                .and_then(|v| String::try_from(v.clone()).ok())
                .unwrap_or_else(|| "Adapter".to_string());
            return BluetoothStatus {
                available: true,
                adapter_path: Some(path.to_string()),
                alias,
                powered,
            };
        }
    }

    BluetoothStatus {
        available: false,
        adapter_path: None,
        alias: String::new(),
        powered: false,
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
    use super::format_duration_secs;

    #[test]
    fn formats_battery_duration_cleanly() {
        assert_eq!(format_duration_secs(0), None);
        assert_eq!(format_duration_secs(1800).as_deref(), Some("30m"));
        assert_eq!(format_duration_secs(5400).as_deref(), Some("1h 30m"));
    }
}
