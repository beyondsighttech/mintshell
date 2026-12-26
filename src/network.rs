use std::collections::{BTreeMap, HashMap};
use std::thread;
use std::time::{Duration, Instant};

use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

use crate::error::{AppError, AppResult};
use crate::{log_info, log_warn};

const NM_BUS: &str = "org.freedesktop.NetworkManager";
const NM_PATH: &str = "/org/freedesktop/NetworkManager";
const NM_IFACE: &str = "org.freedesktop.NetworkManager";
const NM_DEV_IFACE: &str = "org.freedesktop.NetworkManager.Device";
const NM_WIFI_IFACE: &str = "org.freedesktop.NetworkManager.Device.Wireless";
const NM_AP_IFACE: &str = "org.freedesktop.NetworkManager.AccessPoint";
const NM_SETTINGS_PATH: &str = "/org/freedesktop/NetworkManager/Settings";
const NM_SETTINGS_IFACE: &str = "org.freedesktop.NetworkManager.Settings";
const NM_CONN_SETTINGS_IFACE: &str = "org.freedesktop.NetworkManager.Settings.Connection";
const NM_ACTIVE_CONN_IFACE: &str = "org.freedesktop.NetworkManager.Connection.Active";

const DEVICE_TYPE_WIFI: u32 = 2;
const NM_ACTIVE_ACTIVATED: u32 = 2;
const NM_ACTIVE_DEACTIVATING: u32 = 3;
const NM_ACTIVE_DEACTIVATED: u32 = 4;

const AP_FLAG_PRIVACY: u32 = 0x1;
const AP_SEC_KEY_MGMT_802_1X: u32 = 0x200;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WifiSecurity {
    Open,
    WpaPsk,
    Enterprise,
}

impl WifiSecurity {
    pub fn label(&self) -> &'static str {
        match self {
            WifiSecurity::Open => "Open",
            WifiSecurity::WpaPsk => "Secured (WPA)",
            WifiSecurity::Enterprise => "Enterprise (802.1X)",
        }
    }

    pub fn requires_password(&self) -> bool {
        matches!(self, WifiSecurity::WpaPsk)
    }
}

#[derive(Debug, Clone)]
pub struct WifiNetwork {
    pub ssid: String,
    pub ap_path: String,
    pub strength: u8,
    pub security: WifiSecurity,
    pub connected: bool,
    pub saved_connection_path: Option<String>,
}

impl WifiNetwork {
    pub fn accessible_label(&self) -> String {
        let mut parts = vec![self.ssid.clone()];
        parts.push(format!("signal {} percent", self.strength));
        parts.push(self.security.label().to_string());
        if self.connected {
            parts.push("Connected".to_string());
        } else if self.saved_connection_path.is_some() {
            parts.push("Saved".to_string());
        }
        parts.join(", ")
    }
}

#[derive(Debug, Clone)]
pub struct NetworkSnapshot {
    pub nm_available: bool,
    pub wifi_device_present: bool,
    pub wifi_hw_enabled: bool,
    pub wifi_enabled: bool,
    pub active_ssid: Option<String>,
    pub active_strength: Option<u8>,
    pub connectivity_text: String,
    pub networks: Vec<WifiNetwork>,
    pub error_message: Option<String>,
}

impl NetworkSnapshot {
    pub fn unavailable(reason: String) -> Self {
        Self {
            nm_available: false,
            wifi_device_present: false,
            wifi_hw_enabled: false,
            wifi_enabled: false,
            active_ssid: None,
            active_strength: None,
            connectivity_text: reason.clone(),
            networks: Vec::new(),
            error_message: Some(reason),
        }
    }

    pub fn summary_text(&self) -> String {
        if !self.nm_available {
            return format!(
                "NetworkManager unavailable: {}",
                self.error_message.as_deref().unwrap_or("service not running")
            );
        }
        if !self.wifi_device_present {
            return "No Wi-Fi adapter detected".to_string();
        }
        if !self.wifi_hw_enabled {
            return "Wi-Fi is turned off by hardware switch".to_string();
        }
        if !self.wifi_enabled {
            return "Wi-Fi is turned off".to_string();
        }
        if let Some(ref ssid) = self.active_ssid {
            if let Some(sig) = self.active_strength {
                return format!("Connected to {ssid} ({sig}%)");
            }
            return format!("Connected to {ssid}");
        }
        self.connectivity_text.clone()
    }
}

fn system_connection() -> AppResult<Connection> {
    zbus::blocking::connection::Builder::system()
        .map_err(|e| AppError::Unavailable(format!("System D-Bus unavailable: {e}")))?
        .method_timeout(Duration::from_secs(4))
        .build()
        .map_err(|e| AppError::Unavailable(format!("Cannot connect to system D-Bus: {e}")))
}

fn find_wifi_device(conn: &Connection) -> AppResult<Option<OwnedObjectPath>> {
    let nm = Proxy::new(conn, NM_BUS, NM_PATH, NM_IFACE)
        .map_err(|e| AppError::Unavailable(format!("NetworkManager unavailable: {e}")))?;
    let devices: Vec<OwnedObjectPath> = nm
        .call("GetDevices", &())
        .map_err(|e| AppError::Unavailable(format!("NetworkManager unavailable: {e}")))?;

    for dev_path in devices {
        let is_wifi = Proxy::new(conn, NM_BUS, dev_path.as_str(), NM_DEV_IFACE)
            .ok()
            .and_then(|dev| dev.get_property::<u32>("DeviceType").ok())
            == Some(DEVICE_TYPE_WIFI);
        if is_wifi {
            return Ok(Some(dev_path));
        }
    }
    Ok(None)
}

fn list_saved_wifi_connections(conn: &Connection) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let Ok(settings) = Proxy::new(conn, NM_BUS, NM_SETTINGS_PATH, NM_SETTINGS_IFACE) else {
        return map;
    };
    let Ok(conns) = settings.call::<_, _, Vec<OwnedObjectPath>>("ListConnections", &()) else {
        return map;
    };

    for path in conns {
        let Ok(cproxy) = Proxy::new(conn, NM_BUS, path.as_str(), NM_CONN_SETTINGS_IFACE) else {
            continue;
        };
        // GetSettings returns connection metadata only — never secrets/PSKs.
        let Ok(all_settings) =
            cproxy.call::<_, _, HashMap<String, HashMap<String, OwnedValue>>>("GetSettings", &())
        else {
            continue;
        };
        if let Some(wifi) = all_settings.get("802-11-wireless")
            && let Some(ssid_val) = wifi.get("ssid")
            && let Ok(bytes) = Vec::<u8>::try_from(ssid_val.clone())
        {
            let ssid = String::from_utf8_lossy(&bytes).to_string();
            if !ssid.is_empty() {
                map.entry(ssid).or_insert_with(|| path.to_string());
            }
        }
    }
    map
}

pub fn get_snapshot() -> NetworkSnapshot {
    let conn = match system_connection() {
        Ok(c) => c,
        Err(e) => return NetworkSnapshot::unavailable(e.to_string()),
    };
    let nm = match Proxy::new(&conn, NM_BUS, NM_PATH, NM_IFACE) {
        Ok(p) => p,
        Err(e) => return NetworkSnapshot::unavailable(format!("NetworkManager unavailable: {e}")),
    };

    let wifi_hw_enabled = match nm.get_property::<bool>("WirelessHardwareEnabled") {
        Ok(v) => v,
        Err(_) => {
            return NetworkSnapshot::unavailable(
                "NetworkManager service is not responding".to_string(),
            );
        }
    };
    let wifi_enabled = nm.get_property::<bool>("WirelessEnabled").unwrap_or(false);
    let nm_state = nm.get_property::<u32>("State").unwrap_or(0);
    let connectivity_text = nm_state_label(nm_state).to_string();

    let wifi_dev = match find_wifi_device(&conn) {
        Ok(d) => d,
        Err(e) => return NetworkSnapshot::unavailable(e.to_string()),
    };
    let Some(wifi_dev_path) = wifi_dev else {
        return NetworkSnapshot {
            nm_available: true,
            wifi_device_present: false,
            wifi_hw_enabled,
            wifi_enabled,
            active_ssid: None,
            active_strength: None,
            connectivity_text,
            networks: Vec::new(),
            error_message: None,
        };
    };

    let Ok(wifi_proxy) = Proxy::new(&conn, NM_BUS, wifi_dev_path.as_str(), NM_WIFI_IFACE) else {
        return NetworkSnapshot::unavailable("Failed to inspect Wi-Fi device".to_string());
    };

    let active_ap_path = wifi_proxy
        .get_property::<OwnedObjectPath>("ActiveAccessPoint")
        .ok()
        .map(|p| p.to_string())
        .filter(|s| s != "/");

    let saved = list_saved_wifi_connections(&conn);

    let mut raw_aps = Vec::new();
    if wifi_hw_enabled && wifi_enabled
        && let Ok(ap_paths) = wifi_proxy.call::<_, _, Vec<OwnedObjectPath>>("GetAllAccessPoints", &())
    {
        for ap_path in ap_paths {
            let Ok(ap) = Proxy::new(&conn, NM_BUS, ap_path.as_str(), NM_AP_IFACE) else {
                continue;
            };
            let ssid_bytes = ap.get_property::<Vec<u8>>("Ssid").unwrap_or_default();
            if ssid_bytes.is_empty() {
                continue;
            }
            let ssid = String::from_utf8_lossy(&ssid_bytes).trim().to_string();
            if ssid.is_empty() {
                continue;
            }
            let strength = ap.get_property::<u8>("Strength").unwrap_or(0);
            let flags = ap.get_property::<u32>("Flags").unwrap_or(0);
            let wpa_flags = ap.get_property::<u32>("WpaFlags").unwrap_or(0);
            let rsn_flags = ap.get_property::<u32>("RsnFlags").unwrap_or(0);
            let security = classify_security(flags, wpa_flags, rsn_flags);
            let connected = active_ap_path.as_deref() == Some(ap_path.as_str());

            raw_aps.push(WifiNetwork {
                saved_connection_path: saved.get(&ssid).cloned(),
                ssid,
                ap_path: ap_path.to_string(),
                strength,
                security,
                connected,
            });
        }
    }

    let networks = deduplicate_and_sort_aps(raw_aps);
    let (active_ssid, active_strength) = networks
        .iter()
        .find(|n| n.connected)
        .map(|n| (Some(n.ssid.clone()), Some(n.strength)))
        .unwrap_or((None, None));

    NetworkSnapshot {
        nm_available: true,
        wifi_device_present: true,
        wifi_hw_enabled,
        wifi_enabled,
        active_ssid,
        active_strength,
        connectivity_text,
        networks,
        error_message: None,
    }
}

pub fn request_scan_and_snapshot() -> AppResult<NetworkSnapshot> {
    let conn = system_connection()?;
    let Some(wifi_dev_path) = find_wifi_device(&conn)? else {
        return Err(AppError::Unavailable("No Wi-Fi adapter found.".to_string()));
    };
    let nm = Proxy::new(&conn, NM_BUS, NM_PATH, NM_IFACE)
        .map_err(|e| AppError::Unavailable(format!("NetworkManager unavailable: {e}")))?;
    if !nm.get_property::<bool>("WirelessHardwareEnabled").unwrap_or(false) {
        return Err(AppError::Unavailable(
            "Wi-Fi hardware is disabled (check airplane mode or hardware switch).".to_string(),
        ));
    }
    if !nm.get_property::<bool>("WirelessEnabled").unwrap_or(false) {
        return Err(AppError::Unavailable("Turn on Wi-Fi before scanning.".to_string()));
    }

    let wifi_proxy = Proxy::new(&conn, NM_BUS, wifi_dev_path.as_str(), NM_WIFI_IFACE)
        .map_err(|e| AppError::Network(format!("Cannot access Wi-Fi device: {e}")))?;
    let options: HashMap<&str, Value<'_>> = HashMap::new();
    // NetworkManager may reject back-to-back scans with a rate-limit error; keep going safely.
    if let Err(e) = wifi_proxy.call::<_, _, ()>("RequestScan", &(options,)) {
        log_warn!("network", "RequestScan returned non-fatal error: {e}");
    }
    thread::sleep(Duration::from_millis(1400));
    Ok(get_snapshot())
}

pub fn set_wifi_enabled(enabled: bool) -> AppResult<NetworkSnapshot> {
    let conn = system_connection()?;
    let nm = Proxy::new(&conn, NM_BUS, NM_PATH, NM_IFACE)
        .map_err(|e| AppError::Unavailable(format!("NetworkManager unavailable: {e}")))?;
    if enabled && !nm.get_property::<bool>("WirelessHardwareEnabled").unwrap_or(false) {
        return Err(AppError::Unavailable(
            "Wi-Fi hardware switch is off; cannot enable Wi-Fi.".to_string(),
        ));
    }
    nm.set_property("WirelessEnabled", enabled)
        .map_err(|e| AppError::Network(format!("Failed to change Wi-Fi state: {e}")))?;
    log_info!("network", "Set WirelessEnabled={enabled}");
    thread::sleep(Duration::from_millis(800));
    Ok(get_snapshot())
}

pub fn connect_network(
    ssid: &str,
    ap_path: &str,
    security: &WifiSecurity,
    password: Option<&str>,
    saved_conn_path: Option<&str>,
) -> AppResult<String> {
    if matches!(security, WifiSecurity::Enterprise) && saved_conn_path.is_none() {
        return Err(AppError::Unavailable(
            "Enterprise (802.1X) networks must be configured in Network Settings.".to_string(),
        ));
    }

    let conn = system_connection()?;
    let Some(wifi_dev_path) = find_wifi_device(&conn)? else {
        return Err(AppError::Unavailable("No Wi-Fi adapter found.".to_string()));
    };
    let nm = Proxy::new(&conn, NM_BUS, NM_PATH, NM_IFACE)
        .map_err(|e| AppError::Unavailable(format!("NetworkManager unavailable: {e}")))?;

    let ap_obj = OwnedObjectPath::try_from(ap_path)
        .map_err(|e| AppError::Network(format!("Invalid access point path: {e}")))?;

    let active_path: OwnedObjectPath = if let (Some(saved), None) = (saved_conn_path, password) {
        let saved_obj = OwnedObjectPath::try_from(saved)
            .map_err(|e| AppError::Network(format!("Invalid saved profile path: {e}")))?;
        log_info!("network", "Activating saved Wi-Fi connection for '{ssid}'");
        nm.call::<_, _, OwnedObjectPath>("ActivateConnection", &(saved_obj, wifi_dev_path, ap_obj))
            .map_err(|e| AppError::Network(format!("Failed to connect to '{ssid}': {e}")))?
    } else {
        let mut settings: HashMap<&str, HashMap<&str, Value<'_>>> = HashMap::new();

        let mut conn_section = HashMap::new();
        conn_section.insert("id", Value::from(ssid));
        conn_section.insert("type", Value::from("802-11-wireless"));
        settings.insert("connection", conn_section);

        let mut wifi_section = HashMap::new();
        wifi_section.insert("ssid", Value::from(ssid.as_bytes().to_vec()));
        wifi_section.insert("mode", Value::from("infrastructure"));
        settings.insert("802-11-wireless", wifi_section);

        if security.requires_password() {
            let Some(psk) = password.filter(|p| !p.is_empty()) else {
                return Err(AppError::AuthFailed(
                    "A Wi-Fi password is required to connect to this network.".to_string(),
                ));
            };
            if psk.len() < 8 {
                return Err(AppError::AuthFailed(
                    "WPA Wi-Fi password must be at least 8 characters.".to_string(),
                ));
            }
            let mut sec_section = HashMap::new();
            sec_section.insert("key-mgmt", Value::from("wpa-psk"));
            // PSK is passed strictly over system D-Bus and never logged.
            sec_section.insert("psk", Value::from(psk));
            settings.insert("802-11-wireless-security", sec_section);
        }

        log_info!("network", "Adding and activating Wi-Fi connection for '{ssid}'");
        let (_conn_path, active): (OwnedObjectPath, OwnedObjectPath) = nm
            .call(
                "AddAndActivateConnection",
                &(settings, wifi_dev_path, ap_obj),
            )
            .map_err(|e| AppError::Network(format!("Could not connect to '{ssid}': {e}")))?;
        active
    };

    wait_for_activation(&conn, active_path.as_str(), ssid)?;
    Ok(format!("Connected to {ssid}"))
}

fn wait_for_activation(conn: &Connection, active_path: &str, ssid: &str) -> AppResult<()> {
    let proxy = Proxy::new(conn, NM_BUS, active_path, NM_ACTIVE_CONN_IFACE)
        .map_err(|e| AppError::Network(format!("Could not monitor connection: {e}")))?;
    let deadline = Instant::now() + Duration::from_secs(18);
    loop {
        match proxy.get_property::<u32>("State") {
            Ok(NM_ACTIVE_ACTIVATED) => return Ok(()),
            Ok(NM_ACTIVE_DEACTIVATING) | Ok(NM_ACTIVE_DEACTIVATED) => {
                return Err(AppError::AuthFailed(format!(
                    "Failed to connect to '{ssid}'. Check the password or signal strength."
                )));
            }
            Err(_) => {
                // Connection object disappeared — failed/rejected.
                return Err(AppError::AuthFailed(format!(
                    "Connection attempt to '{ssid}' was rejected or cancelled."
                )));
            }
            Ok(_) => {}
        }
        if Instant::now() >= deadline {
            return Err(AppError::Network(format!(
                "Timed out waiting to connect to '{ssid}'."
            )));
        }
        thread::sleep(Duration::from_millis(450));
    }
}

pub fn disconnect_wifi() -> AppResult<String> {
    let conn = system_connection()?;
    let Some(wifi_dev_path) = find_wifi_device(&conn)? else {
        return Err(AppError::Unavailable("No Wi-Fi adapter found.".to_string()));
    };
    let dev = Proxy::new(&conn, NM_BUS, wifi_dev_path.as_str(), NM_DEV_IFACE)
        .map_err(|e| AppError::Network(format!("Cannot access Wi-Fi device: {e}")))?;
    dev.call::<_, _, ()>("Disconnect", &())
        .map_err(|e| AppError::Network(format!("Failed to disconnect Wi-Fi: {e}")))?;
    log_info!("network", "Disconnected active Wi-Fi connection");
    Ok("Wi-Fi disconnected".to_string())
}

pub fn classify_security(flags: u32, wpa_flags: u32, rsn_flags: u32) -> WifiSecurity {
    if (wpa_flags & AP_SEC_KEY_MGMT_802_1X) != 0 || (rsn_flags & AP_SEC_KEY_MGMT_802_1X) != 0 {
        WifiSecurity::Enterprise
    } else if (flags & AP_FLAG_PRIVACY) != 0 || wpa_flags != 0 || rsn_flags != 0 {
        WifiSecurity::WpaPsk
    } else {
        WifiSecurity::Open
    }
}

/// Deduplicates multiple BSSIDs advertising the same SSID, keeping the
/// connected entry or highest signal strength, and sorts connected -> saved -> signal.
pub fn deduplicate_and_sort_aps(aps: Vec<WifiNetwork>) -> Vec<WifiNetwork> {
    let mut best: BTreeMap<String, WifiNetwork> = BTreeMap::new();
    for ap in aps {
        match best.get(&ap.ssid) {
            None => {
                best.insert(ap.ssid.clone(), ap);
            }
            Some(existing) => {
                let replace = (ap.connected && !existing.connected)
                    || (ap.connected == existing.connected && ap.strength > existing.strength);
                if replace {
                    best.insert(ap.ssid.clone(), ap);
                }
            }
        }
    }
    let mut list: Vec<WifiNetwork> = best.into_values().collect();
    list.sort_by(|a, b| {
        b.connected
            .cmp(&a.connected)
            .then_with(|| {
                b.saved_connection_path
                    .is_some()
                    .cmp(&a.saved_connection_path.is_some())
            })
            .then_with(|| b.strength.cmp(&a.strength))
            .then_with(|| a.ssid.to_lowercase().cmp(&b.ssid.to_lowercase()))
    });
    list
}

fn nm_state_label(state: u32) -> &'static str {
    match state {
        20 => "Network asleep",
        30 => "Disconnected",
        40 => "Disconnecting",
        50 => "Connecting...",
        60 => "Connected (local only)",
        70 => "Connected",
        _ => "Status unavailable",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_wifi_security_flags() {
        assert_eq!(classify_security(0, 0, 0), WifiSecurity::Open);
        assert_eq!(classify_security(1, 0, 0x100), WifiSecurity::WpaPsk);
        assert_eq!(classify_security(1, 0, 0x200), WifiSecurity::Enterprise);
    }

    #[test]
    fn deduplicates_and_prioritizes_connected_and_stronger_aps() {
        let aps = vec![
            WifiNetwork {
                ssid: "Cafe".into(),
                ap_path: "/ap1".into(),
                strength: 40,
                security: WifiSecurity::Open,
                connected: false,
                saved_connection_path: None,
            },
            WifiNetwork {
                ssid: "Cafe".into(),
                ap_path: "/ap2".into(),
                strength: 75,
                security: WifiSecurity::Open,
                connected: false,
                saved_connection_path: None,
            },
            WifiNetwork {
                ssid: "Home".into(),
                ap_path: "/ap3".into(),
                strength: 60,
                security: WifiSecurity::WpaPsk,
                connected: true,
                saved_connection_path: Some("/conn/1".into()),
            },
        ];
        let sorted = deduplicate_and_sort_aps(aps);
        assert_eq!(sorted.len(), 2);
        assert_eq!(sorted[0].ssid, "Home");
        assert_eq!(sorted[1].ssid, "Cafe");
        assert_eq!(sorted[1].strength, 75);
    }
}
