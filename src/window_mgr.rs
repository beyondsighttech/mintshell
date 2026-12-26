use x11rb::connection::Connection;
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ClientMessageEvent, ConnectionExt, EventMask, Window,
};
use x11rb::rust_connection::RustConnection;

use crate::error::{AppError, AppResult};
use crate::log_info;

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct WindowInfo {
    pub id: u32,
    pub title: String,
    pub app_class: String,
    pub desktop: u32,
    pub minimized: bool,
    pub fullscreen: bool,
}

impl WindowInfo {
    pub fn display_label(&self) -> String {
        let app = if self.app_class.is_empty() {
            "Application"
        } else {
            &self.app_class
        };
        let state = if self.minimized { " (minimized)" } else { "" };
        if self.title.is_empty() {
            format!("{app}{state}")
        } else {
            format!("{app} — {}{state}", self.title)
        }
    }
}

struct X11Client {
    conn: RustConnection,
    root: Window,
}

impl X11Client {
    fn connect() -> AppResult<Self> {
        let (conn, screen_num) = x11rb::connect(None)
            .map_err(|e| AppError::X11(format!("Unable to connect to X11 display: {e}")))?;
        let root = conn
            .setup()
            .roots
            .get(screen_num)
            .ok_or_else(|| AppError::X11("Default X11 screen not found.".to_string()))?
            .root;
        Ok(Self { conn, root })
    }

    fn atom(&self, name: &str) -> AppResult<Atom> {
        let reply = self
            .conn
            .intern_atom(false, name.as_bytes())
            .map_err(|e| AppError::X11(format!("X11 intern_atom error: {e}")))?
            .reply()
            .map_err(|e| AppError::X11(format!("X11 intern_atom reply error: {e}")))?;
        Ok(reply.atom)
    }

    fn get_u32_prop(&self, win: Window, prop: Atom) -> Option<u32> {
        let reply = self
            .conn
            .get_property(false, win, prop, AtomEnum::ANY, 0, 1)
            .ok()?
            .reply()
            .ok()?;
        reply.value32()?.next()
    }

    fn get_u32_list(&self, win: Window, prop: Atom) -> Vec<u32> {
        let Ok(cookie) = self.conn.get_property(false, win, prop, AtomEnum::ANY, 0, 4096) else {
            return Vec::new();
        };
        let Ok(reply) = cookie.reply() else {
            return Vec::new();
        };
        reply
            .value32()
            .map(|iter| iter.collect())
            .unwrap_or_default()
    }

    fn get_string_prop(&self, win: Window, prop: Atom) -> Option<String> {
        let reply = self
            .conn
            .get_property(false, win, prop, AtomEnum::ANY, 0, 4096)
            .ok()?
            .reply()
            .ok()?;
        if reply.value.is_empty() {
            return None;
        }
        Some(String::from_utf8_lossy(&reply.value).trim_end_matches('\0').to_string())
    }

    fn get_wm_class(&self, win: Window) -> String {
        let Some(reply) = self
            .conn
            .get_property(false, win, AtomEnum::WM_CLASS, AtomEnum::STRING, 0, 1024)
            .ok()
            .and_then(|c| c.reply().ok())
        else {
            return String::new();
        };
        let parts: Vec<&[u8]> = reply.value.split(|&b| b == 0).filter(|p| !p.is_empty()).collect();
        // WM_CLASS holds [instance, class]; prefer class name.
        parts
            .last()
            .map(|b| String::from_utf8_lossy(b).to_string())
            .unwrap_or_default()
    }

    fn send_root_client_message(&self, msg_type: Atom, window: Window, data: [u32; 5]) -> AppResult<()> {
        let ev = ClientMessageEvent::new(32, window, msg_type, data);
        self.conn
            .send_event(
                false,
                self.root,
                EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
                ev,
            )
            .map_err(|e| AppError::X11(format!("X11 send_event error: {e}")))?;
        self.conn
            .flush()
            .map_err(|e| AppError::X11(format!("X11 flush error: {e}")))?;
        Ok(())
    }
}

pub fn get_active_window() -> Option<u32> {
    let client = X11Client::connect().ok()?;
    let active_atom = client.atom("_NET_ACTIVE_WINDOW").ok()?;
    let id = client.get_u32_prop(client.root, active_atom)?;
    if id == 0 { None } else { Some(id) }
}

pub fn list_windows() -> AppResult<Vec<WindowInfo>> {
    let client = X11Client::connect()?;
    let client_list_stacking = client.atom("_NET_CLIENT_LIST_STACKING")?;
    let client_list = client.atom("_NET_CLIENT_LIST")?;
    let net_wm_name = client.atom("_NET_WM_NAME")?;
    let net_wm_type = client.atom("_NET_WM_WINDOW_TYPE")?;
    let net_wm_state = client.atom("_NET_WM_STATE")?;
    let net_wm_desktop = client.atom("_NET_WM_DESKTOP")?;

    let state_hidden = client.atom("_NET_WM_STATE_HIDDEN")?;
    let state_fullscreen = client.atom("_NET_WM_STATE_FULLSCREEN")?;
    let state_skip_taskbar = client.atom("_NET_WM_STATE_SKIP_TASKBAR")?;

    let ignored_types = [
        client.atom("_NET_WM_WINDOW_TYPE_DOCK")?,
        client.atom("_NET_WM_WINDOW_TYPE_DESKTOP")?,
        client.atom("_NET_WM_WINDOW_TYPE_NOTIFICATION")?,
        client.atom("_NET_WM_WINDOW_TYPE_SPLASH")?,
        client.atom("_NET_WM_WINDOW_TYPE_TOOLBAR")?,
        client.atom("_NET_WM_WINDOW_TYPE_MENU")?,
        client.atom("_NET_WM_WINDOW_TYPE_POPUP_MENU")?,
        client.atom("_NET_WM_WINDOW_TYPE_TOOLTIP")?,
        client.atom("_NET_WM_WINDOW_TYPE_COMBO")?,
        client.atom("_NET_WM_WINDOW_TYPE_DND")?,
    ];

    let mut raw_ids = client.get_u32_list(client.root, client_list_stacking);
    if raw_ids.is_empty() {
        raw_ids = client.get_u32_list(client.root, client_list);
    }
    raw_ids.reverse(); // Most recently focused/stacked first.

    let mut windows = Vec::new();
    for win in raw_ids {
        let types = client.get_u32_list(win, net_wm_type);
        if types.iter().any(|t| ignored_types.contains(t)) {
            continue;
        }
        let states = client.get_u32_list(win, net_wm_state);
        if states.contains(&state_skip_taskbar) {
            continue;
        }

        let app_class = client.get_wm_class(win);
        let lower_class = app_class.to_ascii_lowercase();
        if lower_class.contains("mintshell") || lower_class == "org.mintshell.app" {
            continue;
        }

        let title = client
            .get_string_prop(win, net_wm_name)
            .or_else(|| client.get_string_prop(win, AtomEnum::WM_NAME.into()))
            .unwrap_or_default();

        let desktop = client.get_u32_prop(win, net_wm_desktop).unwrap_or(0);
        let minimized = states.contains(&state_hidden);
        let fullscreen = states.contains(&state_fullscreen);

        windows.push(WindowInfo {
            id: win,
            title,
            app_class,
            desktop,
            minimized,
            fullscreen,
        });
    }

    Ok(windows)
}

pub fn activate_window(window_id: u32) -> AppResult<()> {
    let client = X11Client::connect()?;
    let net_wm_desktop = client.atom("_NET_WM_DESKTOP")?;
    let net_current_desktop = client.atom("_NET_CURRENT_DESKTOP")?;
    let net_active_window = client.atom("_NET_ACTIVE_WINDOW")?;

    let target_desktop = client.get_u32_prop(window_id, net_wm_desktop);
    let current_desktop = client.get_u32_prop(client.root, net_current_desktop);

    if let (Some(td), Some(cd)) = (target_desktop, current_desktop)
        && td != u32::MAX
        && td != cd
    {
        client.send_root_client_message(net_current_desktop, client.root, [td, 0, 0, 0, 0])?;
    }

    // Source indication = 2 (pager/direct user request).
    client.send_root_client_message(net_active_window, window_id, [2, 0, 0, 0, 0])?;
    log_info!("window_mgr", "Activated window 0x{window_id:x}");
    Ok(())
}

pub fn toggle_show_desktop() -> AppResult<bool> {
    let client = X11Client::connect()?;
    let showing_atom = client.atom("_NET_SHOWING_DESKTOP")?;
    let active_atom = client.atom("_NET_ACTIVE_WINDOW")?;
    let state_atom = client.atom("_NET_WM_STATE")?;
    let fullscreen_atom = client.atom("_NET_WM_STATE_FULLSCREEN")?;

    let current = client.get_u32_prop(client.root, showing_atom).unwrap_or(0);
    let next = if current == 0 { 1 } else { 0 };

    if next == 1
        && let Some(active) = client.get_u32_prop(client.root, active_atom)
        && active != 0
        && client.get_u32_list(active, state_atom).contains(&fullscreen_atom)
    {
        return Err(AppError::Unavailable(
            "A fullscreen window is active; Show Desktop was skipped to avoid interrupting it."
                .to_string(),
        ));
    }

    client.send_root_client_message(showing_atom, client.root, [next, 0, 0, 0, 0])?;
    log_info!("window_mgr", "Toggled _NET_SHOWING_DESKTOP -> {next}");
    Ok(next == 1)
}
