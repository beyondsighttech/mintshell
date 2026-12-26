use std::collections::HashMap;
use std::time::Duration;

use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::OwnedValue;

use crate::a11y::strip_markup;
use crate::error::{AppError, AppResult};
use crate::log_info;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrayKind {
    StatusNotifier,
    XAppStatusIcon,
}

#[derive(Debug, Clone)]
pub struct TrayItem {
    pub kind: TrayKind,
    pub bus_name: String,
    pub object_path: String,
    pub title: String,
    pub status_text: String,
}

impl TrayItem {
    pub fn accessible_label(&self) -> String {
        if !self.status_text.is_empty() && !self.status_text.eq_ignore_ascii_case(&self.title) {
            format!("{} — {}", self.title, self.status_text)
        } else {
            self.title.clone()
        }
    }
}

fn session_conn_fast() -> AppResult<Connection> {
    zbus::blocking::connection::Builder::session()
        .map_err(|e| AppError::Unavailable(format!("Session D-Bus unavailable: {e}")))?
        // Strict per-call timeout ensures a stalled tray icon never freezes Quick Settings.
        .method_timeout(Duration::from_millis(900))
        .build()
        .map_err(|e| AppError::Unavailable(format!("Cannot connect to session D-Bus: {e}")))
}

pub fn list_tray_items() -> Vec<TrayItem> {
    let Ok(conn) = session_conn_fast() else {
        return Vec::new();
    };
    let mut items = Vec::new();
    items.extend(read_kde_sni_items(&conn));
    items.extend(read_xapp_status_icons(&conn));
    deduplicate_tray_items(items)
}

/// Deduplicates items exposed simultaneously via native KDE StatusNotifier and
/// XApp's `xapp_sn_watcher` bridge, preferring the native StatusNotifier entry.
pub fn deduplicate_tray_items(items: Vec<TrayItem>) -> Vec<TrayItem> {
    let mut out: Vec<TrayItem> = Vec::new();
    for item in items {
        let key_title = item.title.to_ascii_lowercase();
        let key_status = item.status_text.to_ascii_lowercase();
        if let Some(pos) = out.iter().position(|existing| {
            existing.title.to_ascii_lowercase() == key_title
                && existing.status_text.to_ascii_lowercase() == key_status
        }) {
            if out[pos].kind == TrayKind::XAppStatusIcon && item.kind == TrayKind::StatusNotifier {
                out[pos] = item;
            }
        } else {
            out.push(item);
        }
    }
    out.sort_by(|a, b| a.title.to_lowercase().cmp(&b.title.to_lowercase()));
    out
}

fn read_kde_sni_items(conn: &Connection) -> Vec<TrayItem> {
    let mut items = Vec::new();
    let Ok(watcher) = Proxy::new(
        conn,
        "org.kde.StatusNotifierWatcher",
        "/StatusNotifierWatcher",
        "org.kde.StatusNotifierWatcher",
    ) else {
        return items;
    };
    let Ok(registered) = watcher.get_property::<Vec<String>>("RegisteredStatusNotifierItems") else {
        return items;
    };

    for entry in registered {
        let Some((bus_name, object_path)) = parse_sni_entry(&entry) else {
            continue;
        };
        let Ok(proxy) = Proxy::new(
            conn,
            bus_name.as_str(),
            object_path.as_str(),
            "org.kde.StatusNotifierItem",
        ) else {
            continue;
        };

        let status = proxy
            .get_property::<String>("Status")
            .unwrap_or_else(|_| "Active".to_string());
        if status.eq_ignore_ascii_case("Passive") {
            continue;
        }
        let title_raw = proxy
            .get_property::<String>("Title")
            .ok()
            .filter(|s| !s.is_empty())
            .or_else(|| proxy.get_property::<String>("Id").ok())
            .unwrap_or_else(|| bus_name.clone());

        let tooltip_text = proxy
            .get_property::<(String, Vec<(i32, i32, Vec<u8>)>, String, String)>("ToolTip")
            .ok()
            .map(|(_, _, t, d)| {
                if !t.is_empty() && !d.is_empty() {
                    format!("{t} — {d}")
                } else if !t.is_empty() {
                    t
                } else {
                    d
                }
            })
            .unwrap_or_default();

        drop(proxy);
        items.push(TrayItem {
            kind: TrayKind::StatusNotifier,
            bus_name,
            object_path,
            title: strip_markup(&title_raw),
            status_text: strip_markup(&tooltip_text),
        });
    }
    items
}

fn read_xapp_status_icons(conn: &Connection) -> Vec<TrayItem> {
    let mut items = Vec::new();
    let Ok(dbus) = Proxy::new(
        conn,
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
    ) else {
        return items;
    };
    let Ok(names) = dbus.call::<_, _, Vec<String>>("ListNames", &()) else {
        return items;
    };

    for bus_name in names {
        if !bus_name.starts_with("org.x.StatusIcon.") {
            continue;
        }
        let Ok(props_proxy) = Proxy::new(
            conn,
            bus_name.as_str(),
            "/org/x/StatusIcon/Icon",
            "org.freedesktop.DBus.Properties",
        ) else {
            continue;
        };
        let Ok(props) = props_proxy
            .call::<_, _, HashMap<String, OwnedValue>>("GetAll", &("org.x.StatusIcon",))
        else {
            continue;
        };

        let visible = props
            .get("Visible")
            .and_then(|v| bool::try_from(v.clone()).ok())
            .unwrap_or(true);
        if !visible {
            continue;
        }

        let name = props
            .get("Name")
            .and_then(|v| String::try_from(v.clone()).ok())
            .unwrap_or_else(|| bus_name.trim_start_matches("org.x.StatusIcon.").to_string());
        let label = props
            .get("Label")
            .and_then(|v| String::try_from(v.clone()).ok())
            .unwrap_or_default();
        let tooltip = props
            .get("TooltipText")
            .and_then(|v| String::try_from(v.clone()).ok())
            .unwrap_or_default();

        let status_text = if !tooltip.is_empty() {
            strip_markup(&tooltip)
        } else {
            strip_markup(&label)
        };

        // Avoid displaying completely blank internal bridge icons.
        if name.trim().is_empty() && status_text.is_empty() {
            continue;
        }

        drop(props_proxy);
        items.push(TrayItem {
            kind: TrayKind::XAppStatusIcon,
            bus_name,
            object_path: "/org/x/StatusIcon/Icon".to_string(),
            title: strip_markup(&name),
            status_text,
        });
    }
    items
}

pub fn activate_tray_item(item: &TrayItem, secondary: bool) -> AppResult<()> {
    let conn = session_conn_fast()?;
    match item.kind {
        TrayKind::StatusNotifier => {
            let proxy = Proxy::new(
                &conn,
                item.bus_name.as_str(),
                item.object_path.as_str(),
                "org.kde.StatusNotifierItem",
            )
            .map_err(|e| AppError::DBus(format!("Tray item unavailable: {e}")))?;
            let method = if secondary { "ContextMenu" } else { "Activate" };
            proxy
                .call::<_, _, ()>(method, &(0i32, 0i32))
                .map_err(|e| AppError::DBus(format!("Failed to activate '{}': {e}", item.title)))?;
        }
        TrayKind::XAppStatusIcon => {
            let proxy = Proxy::new(
                &conn,
                item.bus_name.as_str(),
                item.object_path.as_str(),
                "org.x.StatusIcon",
            )
            .map_err(|e| AppError::DBus(format!("Tray item unavailable: {e}")))?;
            let button: u32 = if secondary { 3 } else { 1 };
            proxy
                .call::<_, _, ()>("ButtonPress", &(0i32, 0i32, button, 0u32, 0i32))
                .map_err(|e| AppError::DBus(format!("Failed to activate '{}': {e}", item.title)))?;
            let _ = proxy.call::<_, _, ()>("ButtonRelease", &(0i32, 0i32, button, 0u32, 0i32));
        }
    }
    log_info!(
        "tray",
        "Activated tray item '{}' (secondary={secondary})",
        item.title
    );
    Ok(())
}

pub fn parse_sni_entry(entry: &str) -> Option<(String, String)> {
    let trimmed = entry.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(idx) = trimmed.find('/') {
        let bus = trimmed[..idx].to_string();
        let path = trimmed[idx..].to_string();
        if bus.is_empty() {
            return None;
        }
        Some((bus, path))
    } else {
        Some((trimmed.to_string(), "/StatusNotifierItem".to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sni_bus_and_path() {
        assert_eq!(
            parse_sni_entry(":1.73/org/blueman/sni"),
            Some((":1.73".to_string(), "/org/blueman/sni".to_string()))
        );
        assert_eq!(
            parse_sni_entry("org.example.App"),
            Some(("org.example.App".to_string(), "/StatusNotifierItem".to_string()))
        );
    }

    #[test]
    fn deduplicates_sni_and_xapp_bridge_items() {
        let items = vec![
            TrayItem {
                kind: TrayKind::XAppStatusIcon,
                bus_name: "org.x.StatusIcon.xapp_sn_watcher".into(),
                object_path: "/org/x/StatusIcon/Icon".into(),
                title: "blueman".into(),
                status_text: "Bluetooth Enabled".into(),
            },
            TrayItem {
                kind: TrayKind::StatusNotifier,
                bus_name: ":1.73".into(),
                object_path: "/org/blueman/sni".into(),
                title: "blueman".into(),
                status_text: "Bluetooth Enabled".into(),
            },
        ];
        let deduped = deduplicate_tray_items(items);
        assert_eq!(deduped.len(), 1);
        assert_eq!(deduped[0].kind, TrayKind::StatusNotifier);
    }
}
