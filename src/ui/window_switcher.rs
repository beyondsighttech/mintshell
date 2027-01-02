use std::cell::RefCell;
use std::rc::Rc;

use gtk4::gdk::Key;
use gtk4::glib::Propagation;
use gtk4::prelude::*;
use gtk4::{
    AccessibleRole, Align, Application, ApplicationWindow, Box as GtkBox, Button,
    EventControllerKey, Label, ListBox, ListBoxRow, Orientation, ScrolledWindow, SelectionMode,
};

use crate::a11y;
use crate::ui;
use crate::window_mgr::{self, WindowInfo};

pub fn open(app: &Application) {
    let prev_window = Rc::new(RefCell::new(window_mgr::get_active_window()));

    if let Some(existing) = app
        .windows()
        .into_iter()
        .find(|w| w.widget_name() == "mintshell-window-switcher")
    {
        existing.present();
        return;
    }

    let window = ApplicationWindow::builder()
        .application(app)
        .name("mintshell-window-switcher")
        .title("Window Switcher")
        .default_width(520)
        .default_height(380)
        .build();
    let cfg = crate::config::AppConfig::load();
    a11y::set_label(&window, "Window Switcher");
    a11y::set_hint_description(
        &window,
        cfg.show_hints,
        "Choose an open window with Up, Down, Left, or Right arrows. Press Enter to switch or Escape to cancel.",
    );

    let root = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(10)
        .margin_top(16)
        .margin_bottom(16)
        .margin_start(16)
        .margin_end(16)
        .build();

    let status_label = Label::builder()
        .label("Loading open windows...")
        .halign(Align::Start)
        .accessible_role(AccessibleRole::Status)
        .build();
    status_label.add_css_class("mintshell-status");

    let error_label = ui::make_alert_label();

    let list_box = ListBox::builder()
        .selection_mode(SelectionMode::Single)
        .activate_on_single_click(false)
        .build();
    a11y::set_label(&list_box, "Open windows");

    let scroll = ScrolledWindow::builder()
        .child(&list_box)
        .vexpand(true)
        .hexpand(true)
        .build();

    let btn_row = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(8)
        .halign(Align::End)
        .build();

    let cancel_btn = Button::with_label("Cancel");
    let switch_btn = Button::with_label("Switch");
    switch_btn.add_css_class("suggested-action");
    btn_row.append(&cancel_btn);
    btn_row.append(&switch_btn);

    root.append(&status_label);
    root.append(&error_label);
    root.append(&scroll);
    root.append(&btn_row);
    window.set_child(Some(&root));

    let windows_vec: Rc<RefCell<Vec<WindowInfo>>> = Rc::new(RefCell::new(Vec::new()));

    match window_mgr::list_windows() {
        Ok(list) => {
            if list.is_empty() {
                status_label.set_text("No open windows found.");
                switch_btn.set_sensitive(false);
            } else {
                let plural = if list.len() == 1 { "" } else { "s" };
                let msg = if cfg.show_hints {
                    format!(
                        "{} open window{}. Arrow keys navigate, Enter switches, Escape cancels.",
                        list.len(),
                        plural
                    )
                } else {
                    format!("{} open window{}", list.len(), plural)
                };
                status_label.set_text(&msg);
                for win in &list {
                    let text = win.display_label();
                    let lbl = Label::builder()
                        .label(&text)
                        .halign(Align::Start)
                        .wrap(true)
                        .build();
                    lbl.add_css_class("mintshell-row");
                    let row = ListBoxRow::builder().child(&lbl).build();
                    a11y::set_label(&row, &text);
                    list_box.append(&row);
                }
                let default_idx = if window_mgr::is_desktop_focused() || list.len() < 2 {
                    0
                } else {
                    1
                };
                *windows_vec.borrow_mut() = list;
                if let Some(row) = list_box.row_at_index(default_idx) {
                    list_box.select_row(Some(&row));
                }
            }
        }
        Err(e) => {
            let msg = e.to_string();
            error_label.set_text(&msg);
            error_label.set_visible(true);
            status_label.set_text("Unable to list open windows.");
            switch_btn.set_sensitive(false);
            a11y::announce_assertive(&error_label, &msg);
        }
    }

    let activate_selected = {
        let list_box = list_box.clone();
        let windows_vec = windows_vec.clone();
        let error_label = error_label.clone();
        let win_weak = window.downgrade();
        move || {
            let Some(row) = list_box.selected_row() else {
                return;
            };
            let maybe_win = windows_vec.borrow().get(row.index() as usize).cloned();
            let Some(target) = maybe_win else {
                return;
            };
            match window_mgr::activate_window(target.id) {
                Ok(()) => {
                    if let Some(w) = win_weak.upgrade() {
                        w.close();
                    }
                }
                Err(e) => {
                    let msg = e.to_string();
                    error_label.set_text(&msg);
                    error_label.set_visible(true);
                    a11y::announce_assertive(&error_label, &msg);
                }
            }
        }
    };

    // Support Left/Right alongside Up/Down and wrap cleanly.
    let key_ctrl = EventControllerKey::new();
    {
        let list_box = list_box.clone();
        let windows_vec = windows_vec.clone();
        let activate_selected = activate_selected.clone();
        key_ctrl.connect_key_pressed(move |_, key, _, _| {
            let len = windows_vec.borrow().len() as i32;
            if len == 0 {
                return Propagation::Proceed;
            }
            let cur = list_box.selected_row().map(|r| r.index()).unwrap_or(0);
            let target_idx = match key {
                Key::Down | Key::Right => Some((cur + 1).rem_euclid(len)),
                Key::Up | Key::Left => Some((cur - 1).rem_euclid(len)),
                Key::Return | Key::KP_Enter => {
                    activate_selected();
                    return Propagation::Stop;
                }
                _ => None,
            };
            if let Some(idx) = target_idx
                && let Some(row) = list_box.row_at_index(idx)
            {
                list_box.select_row(Some(&row));
                row.grab_focus();
                return Propagation::Stop;
            }
            Propagation::Proceed
        });
    }
    list_box.add_controller(key_ctrl);

    {
        let windows_vec = windows_vec.clone();
        list_box.connect_row_selected(move |lb, row| {
            if let Some(r) = row
                && let Some(w) = windows_vec.borrow().get(r.index() as usize)
            {
                a11y::announce_polite(lb, &w.display_label());
            }
        });
    }
    {
        let activate_selected = activate_selected.clone();
        list_box.connect_row_activated(move |_, _| activate_selected());
    }
    {
        let activate_selected = activate_selected.clone();
        switch_btn.connect_clicked(move |_| activate_selected());
    }
    {
        let win_weak = window.downgrade();
        let prev = prev_window.clone();
        cancel_btn.connect_clicked(move |_| {
            if let Some(w) = win_weak.upgrade() {
                let p = *prev.borrow();
                w.close();
                ui::restore_focus(p);
            }
        });
    }

    ui::attach_listbox_single_tab_stop(
        &list_box,
        {
            let sb = switch_btn.clone();
            let cb = cancel_btn.clone();
            move || {
                ui::focus_first_sensitive(&[sb.clone().upcast(), cb.clone().upcast()]);
            }
        },
        {
            let cb = cancel_btn.clone();
            move || {
                cb.grab_focus();
            }
        },
    );

    ui::attach_escape_to_close(&window, prev_window);
    window.present();
    if let Some(row) = list_box.selected_row() {
        row.grab_focus();
        if let Some(w) = windows_vec.borrow().get(row.index() as usize) {
            a11y::announce_polite(&list_box, &format!("Window Switcher. {}", w.display_label()));
        }
    } else {
        cancel_btn.grab_focus();
    }
}
