use std::collections::HashMap;
use std::time::Duration;

use zbus::blocking::{Connection, Proxy};
use zbus::proxy::CacheProperties;
use zbus::zvariant::{OwnedObjectPath, OwnedValue};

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
    pub id: String,
    pub title: String,
    pub status_text: String,
    pub needs_attention: bool,
    pub item_is_menu: bool,
    pub menu_path: Option<String>,
}

impl TrayItem {
    pub fn accessible_label(&self) -> String {
        let mut out = if !self.status_text.is_empty() && !self.status_text.eq_ignore_ascii_case(&self.title) {
            format!("{} — {}", self.title, self.status_text)
        } else {
            self.title.clone()
        };
        if self.needs_attention {
            out.push_str(", Needs attention");
        }
        out
    }
}

#[derive(Debug, Clone)]
pub struct TrayMenuEntry {
    pub id: i32,
    pub label: String,
    pub enabled: bool,
}

pub enum TrayActivateOutcome {
    Done(String),
    OpenMenu {
        bus_name: String,
        menu_path: String,
        title: String,
    },
}

fn session_conn_fast() -> AppResult<Connection> {
    zbus::blocking::connection::Builder::session()
        .map_err(|e| AppError::Unavailable(format!("Session D-Bus unavailable: {e}")))?
        // Strict per-call timeout ensures a stalled tray icon never freezes Quick Settings.
        .method_timeout(Duration::from_millis(500))
        .build()
        .map_err(|e| AppError::Unavailable(format!("Cannot connect to session D-Bus: {e}")))
}

fn proxy_nocache<'a>(
    conn: &'a Connection,
    dest: &'a str,
    path: &'a str,
    iface: &'a str,
) -> AppResult<Proxy<'a>> {
    zbus::blocking::proxy::Builder::new(conn)
        .destination(dest)
        .map_err(|e| AppError::DBus(format!("Invalid D-Bus destination: {e}")))?
        .path(path)
        .map_err(|e| AppError::DBus(format!("Invalid D-Bus path: {e}")))?
        .interface(iface)
        .map_err(|e| AppError::DBus(format!("Invalid D-Bus interface: {e}")))?
        .cache_properties(CacheProperties::No)
        .build()
        .map_err(|e| AppError::DBus(format!("Tray item unavailable: {e}")))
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
/// XApp's `xapp_sn_watcher` bridge, preferring the native StatusNotifier entry
/// while keeping distinct apps that happen to share empty tooltips.
pub fn deduplicate_tray_items(items: Vec<TrayItem>) -> Vec<TrayItem> {
    let mut out: Vec<TrayItem> = Vec::new();
    for item in items {
        let key_title = item.title.to_ascii_lowercase();
        let key_id = item.id.to_ascii_lowercase();
        let is_bridge = item.kind == TrayKind::XAppStatusIcon
            && item.bus_name.starts_with("org.x.StatusIcon.xapp_sn_watcher");
        let dup_pos = out.iter().position(|existing| {
            let ex_is_bridge = existing.kind == TrayKind::XAppStatusIcon
                && existing.bus_name.starts_with("org.x.StatusIcon.xapp_sn_watcher");
            if (is_bridge && existing.kind == TrayKind::StatusNotifier)
                || (ex_is_bridge && item.kind == TrayKind::StatusNotifier)
            {
                let id_match = !key_id.is_empty()
                    && !existing.id.is_empty()
                    && existing.id.to_ascii_lowercase() == key_id;
                let title_match = !key_title.is_empty()
                    && existing.title.to_ascii_lowercase() == key_title;
                return id_match || title_match;
            }
            existing.bus_name == item.bus_name && existing.object_path == item.object_path
        });
        if let Some(pos) = dup_pos {
            if out[pos].kind == TrayKind::XAppStatusIcon && item.kind == TrayKind::StatusNotifier {
                out[pos] = item;
            }
        } else {
            out.push(item);
        }
    }
    out.sort_by(|a, b| {
        b.needs_attention
            .cmp(&a.needs_attention)
            .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
    });
    out
}

fn read_kde_sni_items(conn: &Connection) -> Vec<TrayItem> {
    let mut items = Vec::new();
    let Ok(watcher) = proxy_nocache(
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
        let Ok(props_proxy) = proxy_nocache(
            conn,
            bus_name.as_str(),
            object_path.as_str(),
            "org.freedesktop.DBus.Properties",
        ) else {
            continue;
        };
        let Ok(props) = props_proxy
            .call::<_, _, HashMap<String, OwnedValue>>("GetAll", &("org.kde.StatusNotifierItem",))
        else {
            continue;
        };

        let status = props
            .get("Status")
            .and_then(|v| String::try_from(v.clone()).ok())
            .unwrap_or_else(|| "Active".to_string());
        if status.eq_ignore_ascii_case("Passive") {
            continue;
        }
        let needs_attention = status.eq_ignore_ascii_case("NeedsAttention");

        let id = props
            .get("Id")
            .and_then(|v| String::try_from(v.clone()).ok())
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        let title_raw = props
            .get("Title")
            .and_then(|v| String::try_from(v.clone()).ok())
            .filter(|s| !s.trim().is_empty())
            .or_else(|| (!id.is_empty()).then(|| id.clone()))
            .unwrap_or_else(|| bus_name.clone());

        let tooltip_text = props
            .get("ToolTip")
            .and_then(|v| {
                <(String, Vec<(i32, i32, Vec<u8>)>, String, String)>::try_from(v.clone()).ok()
            })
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

        let item_is_menu = props
            .get("ItemIsMenu")
            .and_then(|v| bool::try_from(v.clone()).ok())
            .unwrap_or(false);
        let menu_path = props
            .get("Menu")
            .and_then(|v| OwnedObjectPath::try_from(v.clone()).ok())
            .map(|p| p.to_string())
            .filter(|p| !p.is_empty() && p != "/");

        drop(props_proxy);
        items.push(TrayItem {
            kind: TrayKind::StatusNotifier,
            bus_name,
            object_path,
            id,
            title: strip_markup(&title_raw),
            status_text: strip_markup(&tooltip_text),
            needs_attention,
            item_is_menu,
            menu_path,
        });
    }
    items
}

fn read_xapp_status_icons(conn: &Connection) -> Vec<TrayItem> {
    let mut items = Vec::new();
    let Ok(dbus) = proxy_nocache(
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
        let Ok(props_proxy) = proxy_nocache(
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
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| bus_name.trim_start_matches("org.x.StatusIcon.").to_string());
        let label = props
            .get("Label")
            .and_then(|v| String::try_from(v.clone()).ok())
            .map(|s| strip_markup(&s))
            .unwrap_or_default();
        let tooltip = props
            .get("TooltipText")
            .and_then(|v| String::try_from(v.clone()).ok())
            .map(|s| strip_markup(&s))
            .unwrap_or_default();

        let status_text = match (label.is_empty(), tooltip.is_empty()) {
            (false, false) if !label.eq_ignore_ascii_case(&tooltip) => {
                format!("{label} — {tooltip}")
            }
            (_, false) => tooltip,
            (false, true) => label,
            (true, true) => String::new(),
        };

        if name.trim().is_empty() && status_text.is_empty() {
            continue;
        }

        drop(props_proxy);
        items.push(TrayItem {
            kind: TrayKind::XAppStatusIcon,
            bus_name,
            object_path: "/org/x/StatusIcon/Icon".to_string(),
            id: name.clone(),
            title: strip_markup(&name),
            status_text,
            needs_attention: false,
            item_is_menu: false,
            menu_path: None,
        });
    }
    items
}

pub fn activate_tray_item(item: &TrayItem, secondary: bool) -> AppResult<TrayActivateOutcome> {
    let conn = session_conn_fast()?;
    match item.kind {
        TrayKind::StatusNotifier => {
            if secondary || item.item_is_menu {
                if let Some(ref mpath) = item.menu_path {
                    return Ok(TrayActivateOutcome::OpenMenu {
                        bus_name: item.bus_name.clone(),
                        menu_path: mpath.clone(),
                        title: item.title.clone(),
                    });
                }
            }
            let proxy = proxy_nocache(
                &conn,
                item.bus_name.as_str(),
                item.object_path.as_str(),
                "org.kde.StatusNotifierItem",
            )?;
            let methods: &[&str] = if secondary {
                &["ContextMenu", "SecondaryActivate"]
            } else {
                &["Activate", "SecondaryActivate", "ContextMenu"]
            };
            let mut last_err = None;
            for &method in methods {
                match proxy.call::<_, _, ()>(method, &(0i32, 0i32)) {
                    Ok(()) => {
                        log_info!("tray", "Invoked {method} on '{}'", item.title);
                        return Ok(TrayActivateOutcome::Done(if method == "ContextMenu" {
                            format!("Opened menu for {}.", item.title)
                        } else {
                            format!("Activated {}.", item.title)
                        }));
                    }
                    Err(e) => {
                        last_err = Some(e);
                        // Prefer accessible DBusMenu over unfocused ContextMenu(0,0) when available.
                        if method == "Activate" && item.menu_path.is_some() {
                            break;
                        }
                    }
                }
            }
            if let Some(ref mpath) = item.menu_path {
                return Ok(TrayActivateOutcome::OpenMenu {
                    bus_name: item.bus_name.clone(),
                    menu_path: mpath.clone(),
                    title: item.title.clone(),
                });
            }
            Err(AppError::DBus(format!(
                "Failed to activate '{}': {}",
                item.title,
                last_err
                    .map(|e| e.to_string())
                    .unwrap_or_else(|| "no supported action".to_string())
            )))
        }
        TrayKind::XAppStatusIcon => {
            let proxy = proxy_nocache(
                &conn,
                item.bus_name.as_str(),
                item.object_path.as_str(),
                "org.x.StatusIcon",
            )?;
            let button: u32 = if secondary { 3 } else { 1 };
            proxy
                .call::<_, _, ()>("ButtonPress", &(0i32, 0i32, button, 0u32, 0i32))
                .map_err(|e| AppError::DBus(format!("Failed to activate '{}': {e}", item.title)))?;
            if let Err(e) = proxy.call::<_, _, ()>("ButtonRelease", &(0i32, 0i32, button, 0u32, 0i32)) {
                log_info!("tray", "ButtonRelease on '{}' returned: {e}", item.title);
            }
            Ok(TrayActivateOutcome::Done(if secondary {
                format!("Opened menu for {}.", item.title)
            } else {
                format!("Activated {}.", item.title)
            }))
        }
    }
}

/// Fetches flat menu items from a `com.canonical.dbusmenu` object so Linda users
/// can browse and activate tray menus with Up/Down + Enter.
pub fn fetch_dbusmenu_items(bus_name: &str, menu_path: &str) -> AppResult<Vec<TrayMenuEntry>> {
    let conn = zbus::blocking::connection::Builder::session()
        .map_err(|e| AppError::Unavailable(format!("Session D-Bus unavailable: {e}")))?
        .method_timeout(Duration::from_millis(1200))
        .build()
        .map_err(|e| AppError::Unavailable(format!("Cannot connect to session D-Bus: {e}")))?;

    let proxy = proxy_nocache(&conn, bus_name, menu_path, "com.canonical.dbusmenu")?;
    // Notify lazy menus before fetching layout (best-effort).
    let _ = proxy.call::<_, _, bool>("AboutToShow", &(0i32,));
    let props_filter: Vec<&str> = vec![
        "label",
        "enabled",
        "visible",
        "type",
        "children-display",
        "toggle-type",
        "toggle-state",
    ];
    type MenuNode = (i32, HashMap<String, OwnedValue>, Vec<OwnedValue>);
    let (_rev, root): (u32, MenuNode) = proxy
        .call("GetLayout", &(0i32, 2i32, props_filter))
        .map_err(|e| AppError::DBus(format!("Could not read tray menu: {e}")))?;

    let mut entries = Vec::new();
    collect_menu_children(&root.2, None, &mut entries);
    Ok(entries)
}

fn unescape_dbusmenu_label(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '_' {
            if chars.peek() == Some(&'_') {
                out.push('_');
                chars.next();
            }
        } else {
            out.push(c);
        }
    }
    strip_markup(&out)
}

fn collect_menu_children(children: &[OwnedValue], prefix: Option<&str>, out: &mut Vec<TrayMenuEntry>) {
    type MenuNode = (i32, HashMap<String, OwnedValue>, Vec<OwnedValue>);
    for child in children {
        let Ok((id, props, subchildren)) = MenuNode::try_from(child.clone()) else {
            continue;
        };
        let visible = props
            .get("visible")
            .and_then(|v| bool::try_from(v.clone()).ok())
            .unwrap_or(true);
        if !visible {
            continue;
        }
        let kind = props
            .get("type")
            .and_then(|v| String::try_from(v.clone()).ok())
            .unwrap_or_default();
        if kind == "separator" {
            continue;
        }
        let enabled = props
            .get("enabled")
            .and_then(|v| bool::try_from(v.clone()).ok())
            .unwrap_or(true);
        let raw_label = props
            .get("label")
            .and_then(|v| String::try_from(v.clone()).ok())
            .unwrap_or_default();
        let mut clean = unescape_dbusmenu_label(&raw_label);
        if let Some(p) = prefix
            && !clean.is_empty()
        {
            clean = format!("{p} > {clean}");
        }
        let toggle_type = props
            .get("toggle-type")
            .and_then(|v| String::try_from(v.clone()).ok())
            .unwrap_or_default();
        let toggle_state = props
            .get("toggle-state")
            .and_then(|v| i32::try_from(v.clone()).ok())
            .unwrap_or(-1);
        if !toggle_type.is_empty() && !clean.is_empty() {
            let state_str = match toggle_state {
                1 => " (checked)",
                0 => " (unchecked)",
                _ => "",
            };
            clean.push_str(state_str);
        }
        let is_submenu = props
            .get("children-display")
            .and_then(|v| String::try_from(v.clone()).ok())
            .is_some_and(|s| s == "submenu")
            || !subchildren.is_empty();
        if is_submenu && !subchildren.is_empty() {
            let next_prefix = if clean.is_empty() { prefix } else { Some(clean.as_str()) };
            collect_menu_children(&subchildren, next_prefix, out);
        } else if !clean.is_empty() {
            out.push(TrayMenuEntry {
                id,
                label: clean,
                enabled,
            });
        }
    }
}

pub fn trigger_dbusmenu_item(bus_name: &str, menu_path: &str, item_id: i32) -> AppResult<()> {
    let conn = session_conn_fast()?;
    let proxy = proxy_nocache(&conn, bus_name, menu_path, "com.canonical.dbusmenu")?;
    let empty_val = zbus::zvariant::Value::from("");
    proxy
        .call::<_, _, ()>("Event", &(item_id, "clicked", empty_val, 0u32))
        .map_err(|e| AppError::DBus(format!("Could not activate menu item: {e}")))?;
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
        assert_eq!(unescape_dbusmenu_label("_Connect__Now"), "Connect_Now");
    }

    #[test]
    fn deduplicates_sni_and_xapp_bridge_items_without_dropping_distinct_apps() {
        let items = vec![
            TrayItem {
                kind: TrayKind::XAppStatusIcon,
                bus_name: "org.x.StatusIcon.xapp_sn_watcher".into(),
                object_path: "/org/x/StatusIcon/Icon".into(),
                id: "blueman".into(),
                title: "blueman".into(),
                status_text: "Bluetooth Enabled".into(),
                needs_attention: false,
                item_is_menu: false,
                menu_path: None,
            },
            TrayItem {
                kind: TrayKind::StatusNotifier,
                bus_name: ":1.73".into(),
                object_path: "/org/blueman/sni".into(),
                id: "blueman".into(),
                title: "blueman".into(),
                status_text: "Bluetooth Enabled".into(),
                needs_attention: false,
                item_is_menu: false,
                menu_path: Some("/org/blueman/sni/menu".into()),
            },
            TrayItem {
                kind: TrayKind::StatusNotifier,
                bus_name: ":1.91".into(),
                object_path: "/StatusNotifierItem".into(),
                id: "app1".into(),
                title: "Helper".into(),
                status_text: String::new(),
                needs_attention: false,
                item_is_menu: false,
                menu_path: None,
            },
            TrayItem {
                kind: TrayKind::StatusNotifier,
                bus_name: ":1.92".into(),
                object_path: "/StatusNotifierItem".into(),
                id: "app2".into(),
                title: "Helper".into(),
                status_text: String::new(),
                needs_attention: true,
                item_is_menu: false,
                menu_path: None,
            },
        ];
        let deduped = deduplicate_tray_items(items);
        assert_eq!(deduped.len(), 3);
        assert!(deduped.iter().any(|i| i.kind == TrayKind::StatusNotifier && i.title == "blueman"));
        assert!(deduped[0].needs_attention);
    }
}
