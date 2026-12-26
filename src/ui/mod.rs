pub mod app_search;
pub mod quick_settings;
pub mod run_dialog;
pub mod window_switcher;

use std::cell::RefCell;
use std::rc::Rc;

use gtk4::gdk::Key;
use gtk4::glib::Propagation;
use gtk4::prelude::*;
use gtk4::{AccessibleRole, ApplicationWindow, CssProvider, EventControllerKey, Label};

use crate::window_mgr;

const MINTSHELL_CSS: &str = r#"
.mintshell-heading {
    font-weight: 700;
    font-size: 1.05em;
    margin-top: 8px;
    margin-bottom: 2px;
}
.mintshell-title {
    font-weight: 700;
    font-size: 1.2em;
}
.mintshell-status {
    font-size: 0.95em;
    opacity: 0.92;
}
.mintshell-error {
    font-weight: 600;
    color: @error_color;
    padding: 4px 6px;
}
.mintshell-row {
    padding: 6px 8px;
}
"#;

pub fn install_css() {
    let Some(display) = gtk4::gdk::Display::default() else {
        return;
    };
    let provider = CssProvider::new();
    provider.load_from_string(MINTSHELL_CSS);
    gtk4::style_context_add_provider_for_display(
        &display,
        &provider,
        gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
}

pub fn make_heading(text: &str) -> Label {
    let label = Label::builder()
        .label(text)
        .halign(gtk4::Align::Start)
        .accessible_role(AccessibleRole::Heading)
        .build();
    label.add_css_class("mintshell-heading");
    label
}

pub fn make_alert_label() -> Label {
    let label = Label::builder()
        .halign(gtk4::Align::Start)
        .wrap(true)
        .visible(false)
        .accessible_role(AccessibleRole::Alert)
        .build();
    label.add_css_class("mintshell-error");
    label
}

pub fn attach_escape_to_close(window: &ApplicationWindow, prev_window: Rc<RefCell<Option<u32>>>) {
    let key_ctrl = EventControllerKey::new();
    let win_weak = window.downgrade();
    key_ctrl.connect_key_pressed(move |_, key, _, _| {
        if key == Key::Escape {
            if let Some(w) = win_weak.upgrade() {
                let prev = *prev_window.borrow();
                w.close();
                restore_focus(prev);
            }
            return Propagation::Stop;
        }
        Propagation::Proceed
    });
    window.add_controller(key_ctrl);
}

pub fn restore_focus(prev_window: Option<u32>) {
    if let Some(id) = prev_window {
        gtk4::glib::timeout_add_local_once(std::time::Duration::from_millis(60), move || {
            let _ = window_mgr::activate_window(id);
        });
    }
}

/// Runs blocking work on a worker thread and invokes `on_done` on the GTK main loop.
pub fn spawn_bg<T, W, F>(work: W, on_done: F)
where
    T: Send + 'static,
    W: FnOnce() -> T + Send + 'static,
    F: FnOnce(T) + 'static,
{
    let (tx, rx) = async_channel::bounded::<T>(1);
    std::thread::spawn(move || {
        let value = work();
        let _ = tx.send_blocking(value);
    });
    gtk4::glib::spawn_future_local(async move {
        if let Ok(value) = rx.recv().await {
            on_done(value);
        }
    });
}
