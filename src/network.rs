use std::collections::{BTreeMap, HashMap};
use std::thread;
use std::time::{Duration, Instant};

use zbus::blocking::{Connection, Proxy};
use zbus::proxy::CacheProperties;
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

const NM_DEV_STATE_NEED_AUTH: u32 = 60;
const NM_DEV_STATE_ACTIVATED: u32 = 100;

// NM.DeviceStateReason codes
const NM_REASON_NO_SECRETS: u32 = 7;
const NM_REASON_SUPPLICANT_DISCONNECT: u32 = 8;
const NM_REASON_SUPPLICANT_CONFIG_FAILED: u32 = 9;
const NM_REASON_SUPPLICANT_FAILED: u32 = 10;
const NM_REASON_SUPPLICANT_TIMEOUT: u32 = 11;
const NM_REASON_IP_CONFIG_UNAVAILABLE: u32 = 5;
const NM_REASON_SSID_NOT_FOUND: u32 = 53;

// NM.80211ApFlags & NM.80211ApSecurityFlags
const AP_FLAG_PRIVACY: u32 = 0x1;
const AP_SEC_KEY_MGMT_PSK: u32 = 0x100;
const AP_SEC_KEY_MGMT_802_1X: u32 = 0x200;
const AP_SEC_KEY_MGMT_SAE: u32 = 0x400;
const AP_SEC_KEY_MGMT_OWE: u32 = 0x800;
const AP_SEC_KEY_MGMT_OWE_TM: u32 = 0x1000;
const AP_SEC_KEY_MGMT_EAP_SUITE_B_192: u32 = 0x2000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WifiSecurity {
    Open,
    Owe,
    Wep,
    WpaPsk,
    Sae,
    Enterprise,
}

impl WifiSecurity {
    pub fn label(&self) -> &'static str {
        match self {
            WifiSecurity::Open => "Open",
            WifiSecurity::Owe => "Enhanced Open (OWE)",
            WifiSecurity::Wep => "WEP (Legacy)",
            WifiSecurity::WpaPsk => "Secured (WPA)",
            WifiSecurity::Sae => "Secured (WPA3)",
            WifiSecurity::Enterprise => "Enterprise (802.1X)",
        }
    }

    pub fn requires_password(&self) -> bool {
        matches!(self, WifiSecurity::WpaPsk | WifiSecurity::Sae)
    }

    pub fn key_mgmt(&self) -> Option<&'static str> {
        match self {
            WifiSecurity::WpaPsk => Some("wpa-psk"),
            WifiSecurity::Sae => Some("sae"),
            WifiSecurity::Open | WifiSecurity::Owe | WifiSecurity::Wep | WifiSecurity::Enterprise => {
                None
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct WifiNetwork {
    pub ssid: String,
    pub ssid_bytes: Vec<u8>,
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
    pub active_ssid_bytes: Option<Vec<u8>>,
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
            active_ssid_bytes: None,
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
        .method_timeout(Duration::from_secs(5))
        .build()
        .map_err(|e| AppError::Unavailable(format!("Cannot connect to system D-Bus: {e}")))
}

fn proxy_nocache<'a>(
    conn: &'a Connection,
    path: &'a str,
    iface: &'a str,
) -> AppResult<Proxy<'a>> {
    zbus::blocking::proxy::Builder::new(conn)
        .destination(NM_BUS)
        .map_err(|e| AppError::Network(format!("Invalid D-Bus destination: {e}")))?
        .path(path)
        .map_err(|e| AppError::Network(format!("Invalid D-Bus path: {e}")))?
        .interface(iface)
        .map_err(|e| AppError::Network(format!("Invalid D-Bus interface: {e}")))?
        .cache_properties(CacheProperties::No)
        .build()
        .map_err(|e| AppError::Unavailable(format!("NetworkManager unavailable: {e}")))
}

/// Finds the best Wi-Fi device (prefers an already-activated adapter, then lowest path).
fn find_wifi_device(conn: &Connection) -> AppResult<Option<OwnedObjectPath>> {
    let nm = proxy_nocache(conn, NM_PATH, NM_IFACE)?;
    let devices: Vec<OwnedObjectPath> = nm
        .call("GetDevices", &())
        .map_err(|e| AppError::Unavailable(format!("NetworkManager unavailable: {e}")))?;

    let mut candidates: Vec<(bool, OwnedObjectPath)> = Vec::new();
    for dev_path in devices {
        let Ok(dev) = proxy_nocache(conn, dev_path.as_str(), NM_DEV_IFACE) else {
            continue;
        };
        if dev.get_property::<u32>("DeviceType").ok() != Some(DEVICE_TYPE_WIFI) {
            continue;
        }
        let activated = dev.get_property::<u32>("State").ok() == Some(NM_DEV_STATE_ACTIVATED);
        drop(dev);
        candidates.push((activated, dev_path));
    }
    candidates.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.as_str().cmp(b.1.as_str())));
    Ok(candidates.into_iter().next().map(|(_, p)| p))
}

/// Lists saved infrastructure Wi-Fi profiles keyed by raw `ssid_bytes` (never trimmed
/// or lossy-decoded!), choosing the most recently used profile when duplicates exist.
fn list_saved_wifi_connections(conn: &Connection) -> HashMap<Vec<u8>, String> {
    let mut best: HashMap<Vec<u8>, (u64, String)> = HashMap::new();
    let Ok(settings) = proxy_nocache(conn, NM_SETTINGS_PATH, NM_SETTINGS_IFACE) else {
        return HashMap::new();
    };
    let Ok(conns) = settings.call::<_, _, Vec<OwnedObjectPath>>("ListConnections", &()) else {
        return HashMap::new();
    };

    for path in conns {
        let Ok(cproxy) = proxy_nocache(conn, path.as_str(), NM_CONN_SETTINGS_IFACE) else {
            continue;
        };
        // GetSettings returns metadata only — never secrets/PSKs.
        let Ok(all_settings) =
            cproxy.call::<_, _, HashMap<String, HashMap<String, OwnedValue>>>("GetSettings", &())
        else {
            continue;
        };
        let Some(conn_sec) = all_settings.get("connection") else {
            continue;
        };
        let conn_type = conn_sec
            .get("type")
            .and_then(|v| String::try_from(v.clone()).ok())
            .unwrap_or_default();
        if conn_type != "802-11-wireless" {
            continue;
        }
        let ts = conn_sec
            .get("timestamp")
            .and_then(|v| u64::try_from(v.clone()).ok())
            .unwrap_or(0);
        let Some(wifi) = all_settings.get("802-11-wireless") else {
            continue;
        };
        let mode = wifi
            .get("mode")
            .and_then(|v| String::try_from(v.clone()).ok())
            .unwrap_or_else(|| "infrastructure".to_string());
        if mode != "infrastructure" {
            continue;
        }
        if let Some(ssid_val) = wifi.get("ssid")
            && let Ok(bytes) = Vec::<u8>::try_from(ssid_val.clone())
            && !bytes.is_empty()
        {
            match best.get(&bytes) {
                None => {
                    best.insert(bytes, (ts, path.to_string()));
                }
                Some((existing_ts, _)) if ts >= *existing_ts => {
                    best.insert(bytes, (ts, path.to_string()));
                }
                _ => {}
            }
        }
    }
    best.into_iter().map(|(k, (_, v))| (k, v)).collect()
}

fn read_active_wifi_ssid_bytes(conn: &Connection, wifi_dev_path: &str) -> Option<Vec<u8>> {
    let dev = proxy_nocache(conn, wifi_dev_path, NM_DEV_IFACE).ok()?;
    let active_conn_path = dev
        .get_property::<OwnedObjectPath>("ActiveConnection")
        .ok()
        .filter(|p| p.as_str() != "/")?;
    let ac = proxy_nocache(conn, active_conn_path.as_str(), NM_ACTIVE_CONN_IFACE).ok()?;
    if ac.get_property::<u32>("State").ok() != Some(NM_ACTIVE_ACTIVATED) {
        return None;
    }
    let settings_path = ac
        .get_property::<OwnedObjectPath>("Connection")
        .ok()
        .filter(|p| p.as_str() != "/")?;
    let cproxy = proxy_nocache(conn, settings_path.as_str(), NM_CONN_SETTINGS_IFACE).ok()?;
    let all_settings = cproxy
        .call::<_, _, HashMap<String, HashMap<String, OwnedValue>>>("GetSettings", &())
        .ok()?;
    let ssid_val = all_settings.get("802-11-wireless")?.get("ssid")?;
    let bytes = Vec::<u8>::try_from(ssid_val.clone()).ok()?;
    if bytes.is_empty() { None } else { Some(bytes) }
}

pub fn get_snapshot() -> NetworkSnapshot {
    let conn = match system_connection() {
        Ok(c) => c,
        Err(e) => return NetworkSnapshot::unavailable(e.to_string()),
    };
    let nm = match proxy_nocache(&conn, NM_PATH, NM_IFACE) {
        Ok(p) => p,
        Err(e) => return NetworkSnapshot::unavailable(e.to_string()),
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
            active_ssid_bytes: None,
            active_strength: None,
            connectivity_text,
            networks: Vec::new(),
            error_message: None,
        };
    };

    let Ok(wifi_proxy) = proxy_nocache(&conn, wifi_dev_path.as_str(), NM_WIFI_IFACE) else {
        return NetworkSnapshot::unavailable("Failed to inspect Wi-Fi device".to_string());
    };

    let active_ap_path = wifi_proxy
        .get_property::<OwnedObjectPath>("ActiveAccessPoint")
        .ok()
        .map(|p| p.to_string())
        .filter(|s| s != "/");

    let active_conn_ssid_bytes = if wifi_hw_enabled && wifi_enabled {
        read_active_wifi_ssid_bytes(&conn, wifi_dev_path.as_str())
    } else {
        None
    };

    let saved = list_saved_wifi_connections(&conn);

    let mut raw_aps = Vec::new();
    if wifi_hw_enabled
        && wifi_enabled
        && let Ok(ap_paths) = wifi_proxy.call::<_, _, Vec<OwnedObjectPath>>("GetAllAccessPoints", &())
    {
        for ap_path in ap_paths {
            let Ok(ap) = proxy_nocache(&conn, ap_path.as_str(), NM_AP_IFACE) else {
                continue;
            };
            let ssid_bytes = ap.get_property::<Vec<u8>>("Ssid").unwrap_or_default();
            if ssid_bytes.is_empty() {
                continue;
            }
            // Preserve exact raw bytes; never trim whitespace off SSIDs.
            let ssid = String::from_utf8_lossy(&ssid_bytes).to_string();
            let strength = ap.get_property::<u8>("Strength").unwrap_or(0);
            let flags = ap.get_property::<u32>("Flags").unwrap_or(0);
            let wpa_flags = ap.get_property::<u32>("WpaFlags").unwrap_or(0);
            let rsn_flags = ap.get_property::<u32>("RsnFlags").unwrap_or(0);
            let security = classify_security(flags, wpa_flags, rsn_flags);
            let connected = active_ap_path.as_deref() == Some(ap_path.as_str())
                || (active_ap_path.is_none()
                    && active_conn_ssid_bytes.as_deref() == Some(ssid_bytes.as_slice()));

            raw_aps.push(WifiNetwork {
                saved_connection_path: saved.get(&ssid_bytes).cloned(),
                ssid,
                ssid_bytes,
                ap_path: ap_path.to_string(),
                strength,
                security,
                connected,
            });
        }
    }

    let networks = deduplicate_and_sort_aps(raw_aps);
    let (active_ssid, active_ssid_bytes, active_strength) = networks
        .iter()
        .find(|n| n.connected)
        .map(|n| {
            (
                Some(n.ssid.clone()),
                Some(n.ssid_bytes.clone()),
                Some(n.strength),
            )
        })
        .unwrap_or_else(|| match active_conn_ssid_bytes {
            Some(bytes) => {
                let s = String::from_utf8_lossy(&bytes).to_string();
                (Some(s), Some(bytes), None)
            }
            None => (None, None, None),
        });

    NetworkSnapshot {
        nm_available: true,
        wifi_device_present: true,
        wifi_hw_enabled,
        wifi_enabled,
        active_ssid,
        active_ssid_bytes,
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
    let nm = proxy_nocache(&conn, NM_PATH, NM_IFACE)?;
    if !nm.get_property::<bool>("WirelessHardwareEnabled").unwrap_or(false) {
        return Err(AppError::Unavailable(
            "Wi-Fi hardware is disabled (check airplane mode or hardware switch).".to_string(),
        ));
    }
    if !nm.get_property::<bool>("WirelessEnabled").unwrap_or(false) {
        return Err(AppError::Unavailable("Turn on Wi-Fi before scanning.".to_string()));
    }

    let wifi_proxy = proxy_nocache(&conn, wifi_dev_path.as_str(), NM_WIFI_IFACE)?;
    let before_scan = wifi_proxy.get_property::<i64>("LastScan").unwrap_or(-1);
    let options: HashMap<&str, Value<'_>> = HashMap::new();
    // NetworkManager may rate-limit back-to-back scans; continue safely with fresh snapshot.
    if let Err(e) = wifi_proxy.call::<_, _, ()>("RequestScan", &(options,)) {
        log_warn!("network", "RequestScan returned non-fatal error: {e}");
    } else {
        let deadline = Instant::now() + Duration::from_secs(4);
        while Instant::now() < deadline {
            thread::sleep(Duration::from_millis(350));
            if let Ok(after) = wifi_proxy.get_property::<i64>("LastScan")
                && after > before_scan
            {
                break;
            }
        }
    }
    Ok(get_snapshot())
}

pub fn set_wifi_enabled(enabled: bool) -> AppResult<NetworkSnapshot> {
    let conn = system_connection()?;
    let nm = proxy_nocache(&conn, NM_PATH, NM_IFACE)?;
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

/// Validates a WPA/WPA3 passphrase: either 64 ASCII hex digits (raw PSK)
/// or 8..=63 printable ASCII bytes.
pub fn is_valid_wpa_psk(psk: &str) -> bool {
    let bytes = psk.as_bytes();
    if bytes.len() == 64 && bytes.iter().all(|b| b.is_ascii_hexdigit()) {
        return true;
    }
    (8..=63).contains(&bytes.len()) && bytes.iter().all(|&b| (0x20..=0x7e).contains(&b))
}

fn delete_saved_connection_quietly(conn: &Connection, conn_path: &str) {
    if let Ok(cproxy) = proxy_nocache(conn, conn_path, NM_CONN_SETTINGS_IFACE) {
        match cproxy.call::<_, _, ()>("Delete", &()) {
            Ok(()) => log_info!("network", "Removed failed temporary Wi-Fi profile {conn_path}"),
            Err(e) => log_warn!("network", "Could not remove temporary Wi-Fi profile {conn_path}: {e}"),
        }
    }
}

pub fn forget_network(conn_path: &str, ssid: &str) -> AppResult<String> {
    let conn = system_connection()?;
    let cproxy = proxy_nocache(&conn, conn_path, NM_CONN_SETTINGS_IFACE)?;
    cproxy
        .call::<_, _, ()>("Delete", &())
        .map_err(|e| AppError::Network(format!("Could not forget '{ssid}': {e}")))?;
    log_info!("network", "Forgot saved Wi-Fi network '{ssid}'");
    Ok(format!("Forgot network {ssid}."))
}

fn build_security_section<'a>(
    security: &WifiSecurity,
    psk: &'a str,
) -> AppResult<HashMap<&'static str, Value<'a>>> {
    let key_mgmt = security
        .key_mgmt()
        .ok_or_else(|| AppError::Unavailable("This network does not use WPA/WPA3 PSK.".to_string()))?;
    if !is_valid_wpa_psk(psk) {
        return Err(AppError::AuthFailed(
            "Wi-Fi password must be 8 to 63 printable ASCII characters (or 64 hex digits)."
                .to_string(),
        ));
    }
    let mut sec_section = HashMap::new();
    sec_section.insert("key-mgmt", Value::from(key_mgmt));
    // PSK is sent strictly over system D-Bus and never logged.
    sec_section.insert("psk", Value::from(psk));
    Ok(sec_section)
}

fn ap_object_or_root(conn: &Connection, ap_path: &str) -> OwnedObjectPath {
    if let Ok(obj) = OwnedObjectPath::try_from(ap_path)
        && proxy_nocache(conn, obj.as_str(), NM_AP_IFACE)
            .and_then(|p| p.get_property::<Vec<u8>>("Ssid").map_err(|e| AppError::Network(e.to_string())))
            .is_ok()
    {
        return obj;
    }
    OwnedObjectPath::try_from("/").expect("static '/' path is valid")
}

pub fn connect_network(
    net: &WifiNetwork,
    password: Option<&str>,
) -> AppResult<String> {
    let ssid = &net.ssid;
    if matches!(net.security, WifiSecurity::Enterprise) && net.saved_connection_path.is_none() {
        return Err(AppError::Unavailable(
            "Enterprise (802.1X) networks must be configured in Network Settings.".to_string(),
        ));
    }
    if matches!(net.security, WifiSecurity::Wep) && net.saved_connection_path.is_none() {
        return Err(AppError::Unavailable(
            "Legacy WEP networks must be configured in Network Settings.".to_string(),
        ));
    }

    let conn = system_connection()?;
    let nm = proxy_nocache(&conn, NM_PATH, NM_IFACE)?;
    if !nm.get_property::<bool>("WirelessHardwareEnabled").unwrap_or(false) {
        return Err(AppError::Unavailable(
            "Wi-Fi hardware switch is off.".to_string(),
        ));
    }
    if !nm.get_property::<bool>("WirelessEnabled").unwrap_or(false) {
        return Err(AppError::Unavailable("Wi-Fi is turned off.".to_string()));
    }

    let Some(wifi_dev_path) = find_wifi_device(&conn)? else {
        return Err(AppError::Unavailable("No Wi-Fi adapter found.".to_string()));
    };
    let ap_obj = ap_object_or_root(&conn, &net.ap_path);

    // Track whether we created a brand-new profile so failed attempts clean it up.
    let mut created_conn_path: Option<OwnedObjectPath> = None;

    let active_path: OwnedObjectPath = match (net.saved_connection_path.as_deref(), password) {
        // Connect using existing saved profile.
        (Some(saved), None) => {
            let saved_obj = OwnedObjectPath::try_from(saved)
                .map_err(|e| AppError::Network(format!("Invalid saved profile path: {e}")))?;
            log_info!("network", "Activating saved Wi-Fi connection for '{ssid}'");
            nm.call::<_, _, OwnedObjectPath>("ActivateConnection", &(saved_obj, wifi_dev_path.clone(), ap_obj))
                .map_err(|e| AppError::Network(format!("Failed to connect to '{ssid}': {e}")))?
        }
        // Update existing saved profile with a new password (avoids duplicate profiles!).
        // Snapshot the previous settings so a failed typo restores working credentials.
        (Some(saved), Some(psk)) => {
            let cproxy = proxy_nocache(&conn, saved, NM_CONN_SETTINGS_IFACE)?;
            let original_settings: HashMap<String, HashMap<String, OwnedValue>> = cproxy
                .call("GetSettings", &())
                .map_err(|e| AppError::Network(format!("Could not read saved profile: {e}")))?;
            let mut updated_settings = original_settings.clone();
            if net.security.requires_password() {
                if !is_valid_wpa_psk(psk) {
                    return Err(AppError::AuthFailed(
                        "Wi-Fi password must be 8 to 63 printable ASCII characters (or 64 hex digits)."
                            .to_string(),
                    ));
                }
                let existing_km = original_settings
                    .get("802-11-wireless-security")
                    .and_then(|m| m.get("key-mgmt"))
                    .and_then(|v| String::try_from(v.clone()).ok());
                let key_mgmt = if existing_km.as_deref() == Some("sae") {
                    "sae"
                } else {
                    net.security.key_mgmt().unwrap_or("wpa-psk")
                };
                let sec = updated_settings
                    .entry("802-11-wireless-security".to_string())
                    .or_default();
                sec.insert(
                    "key-mgmt".to_string(),
                    OwnedValue::from(zbus::zvariant::Str::from(key_mgmt)),
                );
                sec.insert(
                    "psk".to_string(),
                    OwnedValue::from(zbus::zvariant::Str::from(psk)),
                );
                sec.remove("psk-flags");
            }
            cproxy
                .call::<_, _, ()>("Update", &(updated_settings,))
                .map_err(|e| AppError::Network(format!("Could not update password for '{ssid}': {e}")))?;
            let saved_obj = OwnedObjectPath::try_from(saved)
                .map_err(|e| AppError::Network(format!("Invalid saved profile path: {e}")))?;
            log_info!("network", "Updated and activating saved Wi-Fi profile for '{ssid}'");
            match nm.call::<_, _, OwnedObjectPath>(
                "ActivateConnection",
                &(saved_obj, wifi_dev_path.clone(), ap_obj),
            ) {
                Ok(p) => p,
                Err(e) => {
                    let _ = cproxy.call::<_, _, ()>("Update", &(original_settings,));
                    return Err(AppError::Network(format!("Failed to connect to '{ssid}': {e}")));
                }
            }
        }
        // Create new profile and activate (deleting it if activation fails!).
        (None, maybe_pw) => {
            let mut settings: HashMap<&str, HashMap<&str, Value<'_>>> = HashMap::new();

            let mut conn_section = HashMap::new();
            conn_section.insert("id", Value::from(ssid.as_str()));
            conn_section.insert("type", Value::from("802-11-wireless"));
            settings.insert("connection", conn_section);

            let mut wifi_section = HashMap::new();
            // Send exact raw SSID bytes so trailing/leading spaces and non-UTF-8 SSIDs match!
            wifi_section.insert("ssid", Value::from(net.ssid_bytes.clone()));
            wifi_section.insert("mode", Value::from("infrastructure"));
            settings.insert("802-11-wireless", wifi_section);

            if net.security.requires_password() {
                let Some(psk) = maybe_pw.filter(|p| !p.is_empty()) else {
                    return Err(AppError::AuthFailed(
                        "A Wi-Fi password is required to connect to this network.".to_string(),
                    ));
                };
                let sec_section = build_security_section(&net.security, psk)?;
                settings.insert("802-11-wireless-security", sec_section);
            } else if matches!(net.security, WifiSecurity::Owe) {
                let mut sec_section = HashMap::new();
                sec_section.insert("key-mgmt", Value::from("owe"));
                settings.insert("802-11-wireless-security", sec_section);
            }

            log_info!("network", "Adding and activating Wi-Fi connection for '{ssid}'");
            let (conn_path, active): (OwnedObjectPath, OwnedObjectPath) = nm
                .call(
                    "AddAndActivateConnection",
                    &(settings, wifi_dev_path.clone(), ap_obj),
                )
                .map_err(|e| AppError::Network(format!("Could not connect to '{ssid}': {e}")))?;
            created_conn_path = Some(conn_path);
            active
        }
    };

    if active_path.as_str() == "/" {
        if let Some(ref cp) = created_conn_path {
            delete_saved_connection_quietly(&conn, cp.as_str());
        }
        return Err(AppError::Network(format!(
            "NetworkManager did not start connecting to '{ssid}'."
        )));
    }

    match wait_for_activation(
        &conn,
        wifi_dev_path.as_str(),
        active_path.as_str(),
        &net.ssid_bytes,
        ssid,
        password.is_some(),
    ) {
        Ok(()) => Ok(format!("Connected to {ssid}")),
        Err(err) => {
            // Reconcile against actual device state before declaring failure or deleting profile!
            if is_device_connected_to(&conn, wifi_dev_path.as_str(), &net.ssid_bytes) {
                log_info!("network", "Reconciled '{ssid}' as connected after transient state error");
                return Ok(format!("Connected to {ssid}"));
            }
            if let Some(ref cp) = created_conn_path {
                delete_saved_connection_quietly(&conn, cp.as_str());
            }
            Err(err)
        }
    }
}

fn is_device_connected_to(conn: &Connection, wifi_dev_path: &str, ssid_bytes: &[u8]) -> bool {
    let Ok(dev) = proxy_nocache(conn, wifi_dev_path, NM_DEV_IFACE) else {
        return false;
    };
    if dev.get_property::<u32>("State").ok() != Some(NM_DEV_STATE_ACTIVATED) {
        return false;
    }
    if let Some(active_bytes) = read_active_wifi_ssid_bytes(conn, wifi_dev_path)
        && active_bytes == ssid_bytes
    {
        return true;
    }
    if let Ok(wifi) = proxy_nocache(conn, wifi_dev_path, NM_WIFI_IFACE)
        && let Ok(ap_path) = wifi.get_property::<OwnedObjectPath>("ActiveAccessPoint")
        && ap_path.as_str() != "/"
        && let Ok(ap) = proxy_nocache(conn, ap_path.as_str(), NM_AP_IFACE)
        && let Ok(bytes) = ap.get_property::<Vec<u8>>("Ssid")
    {
        return bytes == ssid_bytes;
    }
    false
}

fn map_device_reason_to_error(reason: u32, ssid: &str) -> AppError {
    match reason {
        NM_REASON_NO_SECRETS
        | NM_REASON_SUPPLICANT_DISCONNECT
        | NM_REASON_SUPPLICANT_CONFIG_FAILED
        | NM_REASON_SUPPLICANT_FAILED
        | NM_REASON_SUPPLICANT_TIMEOUT => AppError::AuthFailed(format!(
            "Wrong Wi-Fi password or authentication failed for '{ssid}'."
        )),
        NM_REASON_SSID_NOT_FOUND => {
            AppError::Network(format!("Wi-Fi network '{ssid}' is out of range or not found."))
        }
        NM_REASON_IP_CONFIG_UNAVAILABLE => AppError::Network(format!(
            "Connected to '{ssid}' radio, but could not obtain an IP address."
        )),
        _ => AppError::Network(format!(
            "Failed to connect to '{ssid}'. Check signal strength or network settings."
        )),
    }
}

fn wait_for_activation(
    conn: &Connection,
    wifi_dev_path: &str,
    active_path: &str,
    ssid_bytes: &[u8],
    ssid: &str,
    inline_psk: bool,
) -> AppResult<()> {
    let ac_proxy = proxy_nocache(conn, active_path, NM_ACTIVE_CONN_IFACE)?;
    let dev_proxy = proxy_nocache(conn, wifi_dev_path, NM_DEV_IFACE).ok();
    let deadline = Instant::now() + Duration::from_secs(35);
    let mut need_auth_since: Option<Instant> = None;
    let mut saw_transition = false;
    let mut transient_errors = 0u32;

    loop {
        // Check device State + StateReason, ignoring stale DISCONNECTED reasons
        // from a previous failed attempt until this attempt transitions active.
        if let Some(ref dp) = dev_proxy
            && let Ok((dev_state, dev_reason)) = dp.get_property::<(u32, u32)>("StateReason")
        {
            if dev_state > 30 && dev_state != 120 {
                saw_transition = true;
            }
            if dev_state == NM_DEV_STATE_NEED_AUTH && inline_psk {
                let start = *need_auth_since.get_or_insert_with(Instant::now);
                if start.elapsed() >= Duration::from_secs(5) {
                    return Err(AppError::AuthFailed(format!(
                        "Wrong Wi-Fi password or authentication required for '{ssid}'."
                    )));
                }
            } else {
                need_auth_since = None;
            }
            if saw_transition
                && (dev_state == 120 || dev_state <= 30)
                && matches!(
                    dev_reason,
                    NM_REASON_NO_SECRETS
                        | NM_REASON_SUPPLICANT_DISCONNECT
                        | NM_REASON_SUPPLICANT_CONFIG_FAILED
                        | NM_REASON_SUPPLICANT_FAILED
                        | NM_REASON_SUPPLICANT_TIMEOUT
                        | NM_REASON_SSID_NOT_FOUND
                )
            {
                return Err(map_device_reason_to_error(dev_reason, ssid));
            }
        }

        match ac_proxy.get_property::<u32>("State") {
            Ok(1) => {
                saw_transition = true;
                transient_errors = 0;
            }
            Ok(NM_ACTIVE_ACTIVATED) => return Ok(()),
            Ok(NM_ACTIVE_DEACTIVATING) | Ok(NM_ACTIVE_DEACTIVATED) => {
                let reason = dev_proxy
                    .as_ref()
                    .and_then(|dp| dp.get_property::<(u32, u32)>("StateReason").ok())
                    .map(|(_, r)| r)
                    .unwrap_or(0);
                return Err(map_device_reason_to_error(reason, ssid));
            }
            Err(_) => {
                transient_errors += 1;
                if is_device_connected_to(conn, wifi_dev_path, ssid_bytes) {
                    return Ok(());
                }
                if transient_errors >= 3 {
                    let reason = dev_proxy
                        .as_ref()
                        .and_then(|dp| dp.get_property::<(u32, u32)>("StateReason").ok())
                        .map(|(_, r)| r)
                        .unwrap_or(0);
                    return Err(map_device_reason_to_error(reason, ssid));
                }
            }
            Ok(_) => {
                transient_errors = 0;
            }
        }

        if Instant::now() >= deadline {
            if is_device_connected_to(conn, wifi_dev_path, ssid_bytes) {
                return Ok(());
            }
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
    let dev = proxy_nocache(&conn, wifi_dev_path.as_str(), NM_DEV_IFACE)?;
    dev.call::<_, _, ()>("Disconnect", &())
        .map_err(|e| AppError::Network(format!("Failed to disconnect Wi-Fi: {e}")))?;
    log_info!("network", "Disconnected active Wi-Fi connection");
    Ok("Wi-Fi disconnected".to_string())
}

pub fn classify_security(flags: u32, wpa_flags: u32, rsn_flags: u32) -> WifiSecurity {
    if (wpa_flags & (AP_SEC_KEY_MGMT_802_1X | AP_SEC_KEY_MGMT_EAP_SUITE_B_192)) != 0
        || (rsn_flags & (AP_SEC_KEY_MGMT_802_1X | AP_SEC_KEY_MGMT_EAP_SUITE_B_192)) != 0
    {
        WifiSecurity::Enterprise
    } else if (rsn_flags & AP_SEC_KEY_MGMT_SAE) != 0
        && (rsn_flags & AP_SEC_KEY_MGMT_PSK) == 0
        && (wpa_flags & AP_SEC_KEY_MGMT_PSK) == 0
    {
        WifiSecurity::Sae
    } else if (wpa_flags & AP_SEC_KEY_MGMT_PSK) != 0 || (rsn_flags & AP_SEC_KEY_MGMT_PSK) != 0 {
        WifiSecurity::WpaPsk
    } else if (rsn_flags & (AP_SEC_KEY_MGMT_OWE | AP_SEC_KEY_MGMT_OWE_TM)) != 0 {
        WifiSecurity::Owe
    } else if (flags & AP_FLAG_PRIVACY) != 0 {
        WifiSecurity::Wep
    } else if wpa_flags != 0 || rsn_flags != 0 {
        WifiSecurity::WpaPsk
    } else {
        WifiSecurity::Open
    }
}

/// Deduplicates multiple BSSIDs advertising the same raw SSID bytes, keeping the
/// connected entry or highest signal strength, and sorts connected -> saved -> signal.
pub fn deduplicate_and_sort_aps(aps: Vec<WifiNetwork>) -> Vec<WifiNetwork> {
    let mut best: BTreeMap<Vec<u8>, WifiNetwork> = BTreeMap::new();
    for ap in aps {
        match best.get(&ap.ssid_bytes) {
            None => {
                best.insert(ap.ssid_bytes.clone(), ap);
            }
            Some(existing) => {
                let replace = (ap.connected && !existing.connected)
                    || (ap.connected == existing.connected && ap.strength > existing.strength);
                if replace {
                    best.insert(ap.ssid_bytes.clone(), ap);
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

/// Matches actual `org.freedesktop.NetworkManager.State` enum values.
pub fn nm_state_label(state: u32) -> &'static str {
    match state {
        10 => "Network asleep",
        20 => "Disconnected",
        30 => "Disconnecting",
        40 => "Connecting...",
        50 => "Connected (local only)",
        60 => "Connected (limited)",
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
        assert_eq!(classify_security(1, 0, 0), WifiSecurity::Wep);
        assert_eq!(classify_security(0, 0, AP_SEC_KEY_MGMT_OWE), WifiSecurity::Owe);
        assert_eq!(classify_security(1, 0, AP_SEC_KEY_MGMT_PSK), WifiSecurity::WpaPsk);
        assert_eq!(classify_security(1, 0, AP_SEC_KEY_MGMT_SAE), WifiSecurity::Sae);
        assert_eq!(
            classify_security(1, 0, AP_SEC_KEY_MGMT_PSK | AP_SEC_KEY_MGMT_SAE),
            WifiSecurity::WpaPsk
        );
        assert_eq!(
            classify_security(1, 0, AP_SEC_KEY_MGMT_802_1X),
            WifiSecurity::Enterprise
        );
        assert_eq!(
            classify_security(1, 0, AP_SEC_KEY_MGMT_EAP_SUITE_B_192),
            WifiSecurity::Enterprise
        );
    }

    #[test]
    fn validates_wpa_psk_rules() {
        assert!(!is_valid_wpa_psk("short"));
        assert!(is_valid_wpa_psk("12345678"));
        assert!(is_valid_wpa_psk("a".repeat(63).as_str()));
        assert!(!is_valid_wpa_psk("z".repeat(64).as_str())); // not hex
        assert!(is_valid_wpa_psk("0123456789abcdef".repeat(4).as_str())); // 64 hex
        assert!(!is_valid_wpa_psk("ääää")); // 8 UTF-8 bytes, non-ASCII
    }

    #[test]
    fn maps_nm_state_enum_accurately() {
        assert_eq!(nm_state_label(10), "Network asleep");
        assert_eq!(nm_state_label(20), "Disconnected");
        assert_eq!(nm_state_label(30), "Disconnecting");
        assert_eq!(nm_state_label(40), "Connecting...");
        assert_eq!(nm_state_label(50), "Connected (local only)");
        assert_eq!(nm_state_label(60), "Connected (limited)");
        assert_eq!(nm_state_label(70), "Connected");
    }

    #[test]
    fn preserves_trailing_space_in_ssid_bytes_and_deduplicates() {
        let aps = vec![
            WifiNetwork {
                ssid: "Cafe ".into(),
                ssid_bytes: b"Cafe ".to_vec(),
                ap_path: "/ap1".into(),
                strength: 40,
                security: WifiSecurity::Open,
                connected: false,
                saved_connection_path: None,
            },
            WifiNetwork {
                ssid: "Cafe ".into(),
                ssid_bytes: b"Cafe ".to_vec(),
                ap_path: "/ap2".into(),
                strength: 75,
                security: WifiSecurity::Open,
                connected: false,
                saved_connection_path: None,
            },
            WifiNetwork {
                ssid: "Cafe".into(),
                ssid_bytes: b"Cafe".to_vec(),
                ap_path: "/ap3".into(),
                strength: 60,
                security: WifiSecurity::WpaPsk,
                connected: true,
                saved_connection_path: Some("/conn/1".into()),
            },
        ];
        let sorted = deduplicate_and_sort_aps(aps);
        assert_eq!(sorted.len(), 2);
        assert_eq!(sorted[0].ssid_bytes, b"Cafe");
        assert_eq!(sorted[1].ssid_bytes, b"Cafe ");
        assert_eq!(sorted[1].strength, 75);
    }
}
