pub mod app_search;
pub mod clipboard_ui;
pub mod quick_settings;
pub mod run_dialog;
pub mod task_manager;
pub mod updater_ui;
pub mod window_switcher;

use std::cell::RefCell;
use std::rc::Rc;

use gtk4::gdk::{Key, ModifierType};
use gtk4::glib::Propagation;
use gtk4::prelude::*;
use gtk4::{
    AccessibleRole, Align, ApplicationWindow, Box as GtkBox, Button, CssProvider,
    EventControllerKey, Label, ListBox, ListBoxRow, Orientation, PropagationPhase, Widget, Window,
};

use crate::a11y;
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
            std::thread::spawn(move || {
                let _ = window_mgr::activate_window(id);
            });
        });
    }
}

/// Shows a modal accessible error dialog so screen readers (including Linda,
/// which does not handle GTK4's `object:announcement` signal) reliably announce
/// errors when focus moves to the dialog's OK button.
pub fn show_error_dialog<F>(parent: &ApplicationWindow, title: &str, message: &str, on_close: F)
where
    F: FnOnce() + 'static,
{
    let dlg = Window::builder()
        .title(title)
        .transient_for(parent)
        .modal(true)
        .default_width(420)
        .resizable(false)
        .build();
    dlg.set_accessible_role(AccessibleRole::Dialog);
    a11y::set_label(&dlg, title);

    let root = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(12)
        .margin_top(16)
        .margin_bottom(16)
        .margin_start(16)
        .margin_end(16)
        .build();

    let safe_message = crate::logging::redact_secrets(message);
    let msg_label = Label::builder()
        .label(&safe_message)
        .halign(Align::Start)
        .wrap(true)
        .selectable(true)
        .build();
    a11y::described_by(&dlg, &msg_label);

    let ok_btn = Button::with_label("OK");
    ok_btn.set_halign(Align::End);
    ok_btn.add_css_class("suggested-action");
    a11y::described_by(&ok_btn, &msg_label);

    root.append(&msg_label);
    root.append(&ok_btn);
    dlg.set_child(Some(&root));

    let cb = Rc::new(RefCell::new(Some(on_close)));
    let dismiss = {
        let dlg_w = dlg.downgrade();
        let cb = cb.clone();
        move || {
            if let Some(d) = dlg_w.upgrade() {
                d.close();
            }
            if let Some(f) = cb.borrow_mut().take() {
                f();
            }
        }
    };

    {
        let dismiss = dismiss.clone();
        ok_btn.connect_clicked(move |_| dismiss());
    }

    let key_ctrl = EventControllerKey::new();
    {
        let dismiss = dismiss.clone();
        key_ctrl.connect_key_pressed(move |_, key, _, _| {
            if matches!(key, Key::Escape | Key::Return | Key::KP_Enter) {
                dismiss();
                return Propagation::Stop;
            }
            Propagation::Proceed
        });
    }
    dlg.add_controller(key_ctrl);

    {
        let cb_close = cb.clone();
        dlg.connect_close_request(move |_| {
            if let Some(f) = cb_close.borrow_mut().take() {
                f();
            }
            Propagation::Proceed
        });
    }

    dlg.present();
    ok_btn.grab_focus();
}

/// Makes a `ListBox` act as a single Tab stop (Windows / WAI-ARIA listbox pattern):
/// Up/Down arrows navigate items inside the list, while Tab / Shift+Tab exit
/// straight to the next or previous control outside the list.
pub fn attach_listbox_single_tab_stop<P, N>(list_box: &ListBox, focus_prev: P, focus_next: N)
where
    P: Fn() + 'static,
    N: Fn() + 'static,
{
    let ctrl = EventControllerKey::new();
    ctrl.set_propagation_phase(PropagationPhase::Capture);
    let lb_weak = list_box.downgrade();
    ctrl.connect_key_pressed(move |_, key, _, mods| {
        if mods.contains(ModifierType::CONTROL_MASK) || mods.contains(ModifierType::ALT_MASK) {
            return Propagation::Proceed;
        }
        let is_tab = key == Key::Tab || key == Key::ISO_Left_Tab;
        if !is_tab {
            return Propagation::Proceed;
        }
        // Only intercept when focus is on a row (or the list itself), never inside an open popover.
        if let Some(lb) = lb_weak.upgrade()
            && let Some(fc) = lb.focus_child()
            && !fc.is::<ListBoxRow>()
        {
            return Propagation::Proceed;
        }
        let go_prev = key == Key::ISO_Left_Tab || mods.contains(ModifierType::SHIFT_MASK);
        if go_prev {
            focus_prev();
        } else {
            focus_next();
        }
        Propagation::Stop
    });
    list_box.add_controller(ctrl);
}

/// Focuses the selected row (or row 0) inside a `ListBox`.
pub fn focus_list_active_row(list_box: &ListBox) -> bool {
    if let Some(row) = list_box.selected_row() {
        return row.grab_focus();
    }
    if let Some(first) = list_box.row_at_index(0) {
        if first.is_selectable() {
            list_box.select_row(Some(&first));
        }
        return first.grab_focus();
    }
    list_box.grab_focus()
}

/// Focuses the first sensitive widget from `candidates`.
pub fn focus_first_sensitive(candidates: &[Widget]) -> bool {
    for w in candidates {
        if w.is_sensitive() && w.is_visible() && w.grab_focus() {
            return true;
        }
    }
    false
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
