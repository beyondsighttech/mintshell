use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gtk4::gdk::Key;
use gtk4::glib::Propagation;
use gtk4::prelude::*;
use gtk4::{
    AccessibleRole, Align, Application, ApplicationWindow, Box as GtkBox, Button,
    EventControllerKey, Label, ListBox, ListBoxRow, Orientation, ScrolledWindow, SearchEntry,
    SelectionMode,
};

use crate::a11y;
use crate::config::AppConfig;
use crate::launcher::{self, DesktopApp};
use crate::ui;
use crate::window_mgr;

pub fn open(app: &Application) {
    let prev_window = Rc::new(RefCell::new(window_mgr::get_active_window()));

    if let Some(existing) = app
        .windows()
        .into_iter()
        .find(|w| w.widget_name() == "mintshell-search-window")
    {
        existing.present();
        return;
    }

    let cfg = AppConfig::load();
    let max_results = cfg.max_search_results.clamp(5, 100);

    let window = ApplicationWindow::builder()
        .application(app)
        .name("mintshell-search-window")
        .title("Application Search")
        .default_width(520)
        .default_height(460)
        .build();
    a11y::set_label(&window, "Application Search");
    a11y::set_hint_description(
        &window,
        cfg.show_hints,
        "Search installed applications. Use Up and Down arrows to browse results, Enter to launch, Escape to close.",
    );

    let root = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(10)
        .margin_top(16)
        .margin_bottom(16)
        .margin_start(16)
        .margin_end(16)
        .build();

    let heading = Label::builder()
        .label("Search installed applications:")
        .halign(Align::Start)
        .build();

    let search_entry = SearchEntry::builder()
        .hexpand(true)
        .placeholder_text(if cfg.show_hints {
            "Type application name or description..."
        } else {
            "Search..."
        })
        .build();
    a11y::set_label(&search_entry, "Search applications");
    a11y::labelled_by(&search_entry, &heading);

    let status_label = Label::builder()
        .label("Loading installed applications...")
        .halign(Align::Start)
        .accessible_role(AccessibleRole::Status)
        .build();
    status_label.add_css_class("mintshell-status");

    let error_label = ui::make_alert_label();

    let list_box = ListBox::builder()
        .selection_mode(SelectionMode::Single)
        .activate_on_single_click(false)
        .build();
    a11y::set_label(&list_box, "Matching applications");

    let scroll = ScrolledWindow::builder()
        .child(&list_box)
        .vexpand(true)
        .hexpand(true)
        .build();

    let bottom_row = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(8)
        .halign(Align::End)
        .build();

    let cancel_btn = Button::with_label("Close");
    a11y::set_hint_description(&cancel_btn, cfg.show_hints, "Close Application Search");

    let launch_btn = Button::with_label("Launch");
    launch_btn.add_css_class("suggested-action");
    a11y::set_hint_description(&launch_btn, cfg.show_hints, "Launch the selected application");

    bottom_row.append(&cancel_btn);
    bottom_row.append(&launch_btn);

    root.append(&heading);
    root.append(&search_entry);
    root.append(&status_label);
    root.append(&error_label);
    root.append(&scroll);
    root.append(&bottom_row);
    window.set_child(Some(&root));

    let all_apps: Rc<RefCell<Vec<DesktopApp>>> = Rc::new(RefCell::new(Vec::new()));
    let shown_apps: Rc<RefCell<Vec<DesktopApp>>> = Rc::new(RefCell::new(Vec::new()));
    let announce_gen: Rc<Cell<u64>> = Rc::new(Cell::new(0));

    let populate = {
        let list_box = list_box.clone();
        let status_label = status_label.clone();
        let all_apps = all_apps.clone();
        let shown_apps = shown_apps.clone();
        let announce_gen = announce_gen.clone();
        move |query: &str, should_announce: bool| {
            while let Some(child) = list_box.first_child() {
                list_box.remove(&child);
            }
            let all = all_apps.borrow();
            let matches = launcher::search_apps(&all, query, max_results);
            let total_count = all.len();
            let mut shown = shown_apps.borrow_mut();
            shown.clear();

            for app_entry in &matches {
                shown.push((*app_entry).clone());
                let row_box = GtkBox::builder()
                    .orientation(Orientation::Vertical)
                    .spacing(2)
                    .build();
                row_box.add_css_class("mintshell-row");

                let name_lbl = Label::builder()
                    .label(&app_entry.name)
                    .halign(Align::Start)
                    .build();
                row_box.append(&name_lbl);

                let subtitle = if !app_entry.comment.is_empty() {
                    app_entry.comment.as_str()
                } else if !app_entry.generic_name.is_empty() {
                    app_entry.generic_name.as_str()
                } else {
                    app_entry.exec_basename.as_str()
                };
                if !subtitle.is_empty() {
                    let sub_lbl = Label::builder()
                        .label(subtitle)
                        .halign(Align::Start)
                        .wrap(true)
                        .build();
                    sub_lbl.add_css_class("mintshell-status");
                    row_box.append(&sub_lbl);
                }

                let row = ListBoxRow::builder().child(&row_box).build();
                a11y::set_label(&row, &app_entry.accessible_summary());
                list_box.append(&row);
            }

            let shown_count = shown.len();
            let first_name = shown.first().map(|a| a.name.clone());
            // Release RefCell borrows before select_row fires connect_row_selected synchronously.
            drop(shown);
            drop(all);

            let msg = if total_count == 0 {
                "No installed applications found.".to_string()
            } else if shown_count == 0 {
                format!("No matching applications found for '{query}'.")
            } else if query.trim().is_empty() {
                format!("Showing {shown_count} of {total_count} applications.")
            } else {
                format!(
                    "{shown_count} matching application{}. First: {}.",
                    if shown_count == 1 { "" } else { "s" },
                    first_name.as_deref().unwrap_or("")
                )
            };
            status_label.set_text(&msg);

            if let Some(first) = list_box.row_at_index(0) {
                list_box.select_row(Some(&first));
            }

            if should_announce {
                let generation = announce_gen.get().wrapping_add(1);
                announce_gen.set(generation);
                let announce_gen_c = announce_gen.clone();
                let sl = status_label.clone();
                gtk4::glib::timeout_add_local_once(Duration::from_millis(220), move || {
                    if announce_gen_c.get() == generation {
                        a11y::announce_polite(&sl, &msg);
                    }
                });
            }
        }
    };

    let launch_selected = {
        let list_box = list_box.clone();
        let shown_apps = shown_apps.clone();
        let error_label = error_label.clone();
        let win_weak = window.downgrade();
        move || {
            let idx = list_box
                .selected_row()
                .map(|r| r.index())
                .unwrap_or(0);
            if idx < 0 {
                return;
            }
            let maybe_app = shown_apps.borrow().get(idx as usize).cloned();
            let Some(target) = maybe_app else {
                let msg = "No application selected to launch.".to_string();
                error_label.set_text(&msg);
                error_label.set_visible(true);
                a11y::announce_assertive(&error_label, &msg);
                return;
            };
            match launcher::launch_desktop_app(&target) {
                Ok(()) => {
                    if let Some(w) = win_weak.upgrade() {
                        a11y::announce_polite(&w, &format!("Launching {}", target.name));
                        w.close();
                    }
                }
                Err(err) => {
                    let msg = err.to_string();
                    error_label.set_text(&msg);
                    error_label.set_visible(true);
                    a11y::announce_assertive(&error_label, &msg);
                }
            }
        }
    };

    // Arrow key navigation straight from the SearchEntry so users never have to Tab first.
    let key_ctrl = EventControllerKey::new();
    {
        let list_box = list_box.clone();
        let shown_apps = shown_apps.clone();
        let launch_selected = launch_selected.clone();
        key_ctrl.connect_key_pressed(move |_, key, _, _| {
            let count = shown_apps.borrow().len() as i32;
            match key {
                Key::Down => {
                    if count == 0 {
                        return Propagation::Stop;
                    }
                    let cur = list_box.selected_row().map(|r| r.index()).unwrap_or(-1);
                    let next = (cur + 1).min(count - 1);
                    if let Some(row) = list_box.row_at_index(next) {
                        list_box.select_row(Some(&row));
                        if let Some(app_entry) = shown_apps.borrow().get(next as usize) {
                            a11y::announce_polite(&list_box, &app_entry.accessible_summary());
                        }
                    }
                    Propagation::Stop
                }
                Key::Up => {
                    if count == 0 {
                        return Propagation::Stop;
                    }
                    let cur = list_box.selected_row().map(|r| r.index()).unwrap_or(0);
                    let next = (cur - 1).max(0);
                    if let Some(row) = list_box.row_at_index(next) {
                        list_box.select_row(Some(&row));
                        if let Some(app_entry) = shown_apps.borrow().get(next as usize) {
                            a11y::announce_polite(&list_box, &app_entry.accessible_summary());
                        }
                    }
                    Propagation::Stop
                }
                Key::Return | Key::KP_Enter => {
                    launch_selected();
                    Propagation::Stop
                }
                _ => Propagation::Proceed,
            }
        });
    }
    search_entry.add_controller(key_ctrl);

    {
        let populate = populate.clone();
        search_entry.connect_search_changed(move |e| {
            populate(&e.text(), true);
        });
    }

    {
        let launch_selected = launch_selected.clone();
        list_box.connect_row_activated(move |_, _| launch_selected());
    }
    {
        let shown_apps = shown_apps.clone();
        list_box.connect_row_selected(move |lb, row| {
            if let Some(r) = row
                && let Some(a) = shown_apps.borrow().get(r.index() as usize)
            {
                a11y::announce_polite(lb, &a.accessible_summary());
            }
        });
    }
    {
        let launch_selected = launch_selected.clone();
        launch_btn.connect_clicked(move |_| launch_selected());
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
            let se = search_entry.clone();
            move || {
                se.grab_focus();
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
    search_entry.grab_focus();

    // Load `.desktop` files asynchronously so window opens instantaneously.
    let all_apps_bg = all_apps.clone();
    let search_entry_c = search_entry.clone();
    ui::spawn_bg(launcher::scan_applications, move |apps| {
        *all_apps_bg.borrow_mut() = apps;
        populate(&search_entry_c.text(), true);
    });
}
