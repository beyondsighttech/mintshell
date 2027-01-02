use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk4::gdk::Key;
use gtk4::glib::Propagation;
use gtk4::prelude::*;
use gtk4::{
    AccessibleRole, Align, Application, ApplicationWindow, Box as GtkBox, Button, CheckButton,
    EventControllerKey, Label, ListBox, ListBoxRow, Orientation, ScrolledWindow, SearchEntry,
    SelectionMode, Window,
};

use crate::a11y;
use crate::proc_mgr::{self, ProcessInfo};
use crate::ui;
use crate::window_mgr;

pub fn open(app: &Application) {
    let prev_window = Rc::new(RefCell::new(window_mgr::get_active_window()));

    if let Some(existing) = app
        .windows()
        .into_iter()
        .find(|w| w.widget_name() == "mintshell-task-manager")
    {
        existing.present();
        return;
    }

    let window = ApplicationWindow::builder()
        .application(app)
        .name("mintshell-task-manager")
        .title("Task Manager")
        .default_width(580)
        .default_height(500)
        .build();
    let cfg = crate::config::AppConfig::load();
    a11y::set_label(&window, "MintShell Task Manager");
    a11y::set_hint_description(
        &window,
        cfg.show_hints,
        "View running apps and processes. Use Up and Down arrows in the process list, Tab to reach End Task, Force End, and Refresh buttons, Escape to close.",
    );

    let root = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(8)
        .margin_top(14)
        .margin_bottom(14)
        .margin_start(16)
        .margin_end(16)
        .build();

    let top_row = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(8)
        .build();
    let filter_entry = SearchEntry::builder()
        .hexpand(true)
        .placeholder_text("Filter by name or PID...")
        .build();
    a11y::set_label(&filter_entry, "Filter processes");

    let all_users_check = CheckButton::with_label("Show all users");
    a11y::set_hint_description(
        &all_users_check,
        cfg.show_hints,
        "Include system processes owned by other users",
    );

    let refresh_btn = Button::with_label("Refresh");
    a11y::set_hint_description(&refresh_btn, cfg.show_hints, "Refresh process list (F5)");

    top_row.append(&filter_entry);
    top_row.append(&all_users_check);
    top_row.append(&refresh_btn);

    let status_label = Label::builder()
        .label("Loading processes...")
        .halign(Align::Start)
        .accessible_role(AccessibleRole::Status)
        .build();
    status_label.add_css_class("mintshell-status");

    let list_box = ListBox::builder()
        .selection_mode(SelectionMode::Single)
        .activate_on_single_click(false)
        .build();
    a11y::set_label(&list_box, "Running processes sorted by memory");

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

    let end_btn = Button::with_label("End Task");
    a11y::set_hint_description(
        &end_btn,
        cfg.show_hints,
        "Send graceful close signal (SIGTERM) to selected process",
    );

    let kill_btn = Button::with_label("Force End");
    kill_btn.add_css_class("destructive-action");
    a11y::set_hint_description(
        &kill_btn,
        cfg.show_hints,
        "Force terminate selected process immediately (SIGKILL)",
    );

    let close_btn = Button::with_label("Close");

    btn_row.append(&end_btn);
    btn_row.append(&kill_btn);
    btn_row.append(&close_btn);

    root.append(&top_row);
    root.append(&status_label);
    root.append(&scroll);
    root.append(&btn_row);
    window.set_child(Some(&root));

    let procs: Rc<RefCell<Vec<ProcessInfo>>> = Rc::new(RefCell::new(Vec::new()));
    let show_all: Rc<Cell<bool>> = Rc::new(Cell::new(false));
    let load_gen: Rc<Cell<u64>> = Rc::new(Cell::new(0));

    let refresh: Rc<dyn Fn()> = {
        let filter_entry = filter_entry.clone();
        let show_all = show_all.clone();
        let list_box = list_box.clone();
        let status_label = status_label.clone();
        let procs = procs.clone();
        let load_gen = load_gen.clone();
        Rc::new(move || {
            let query = filter_entry.text().to_string();
            let all = show_all.get();
            let generation = load_gen.get().wrapping_add(1);
            load_gen.set(generation);
            let load_gen_c = load_gen.clone();
            let lb = list_box.clone();
            let sl = status_label.clone();
            let procs_c = procs.clone();
            ui::spawn_bg(
                move || proc_mgr::list_processes(all, &query),
                move |items| {
                    if load_gen_c.get() != generation {
                        return;
                    }
                    lb.remove_all();
                    let count = items.len();
                    for p in &items {
                        let text = p.accessible_label();
                        let lbl = Label::builder()
                            .label(&text)
                            .halign(Align::Start)
                            .wrap(true)
                            .build();
                        lbl.add_css_class("mintshell-row");
                        let row = ListBoxRow::builder().child(&lbl).build();
                        a11y::set_label(&row, &text);
                        lb.append(&row);
                    }
                    *procs_c.borrow_mut() = items;
                    if let Some(first) = lb.row_at_index(0) {
                        lb.select_row(Some(&first));
                    }
                    sl.set_text(&format!(
                        "{count} process{} shown (sorted by memory).",
                        if count == 1 { "" } else { "es" }
                    ));
                },
            );
        })
    };

    let confirm_signal = {
        let window = window.clone();
        let list_box = list_box.clone();
        let procs = procs.clone();
        let status_label = status_label.clone();
        let refresh = refresh.clone();
        Rc::new(move |force: bool| {
            let Some(row) = list_box.selected_row() else {
                ui::show_error_dialog(&window, "Task Manager", "Select a process first.", || {});
                return;
            };
            let maybe = procs.borrow().get(row.index() as usize).cloned();
            let Some(proc_info) = maybe else {
                return;
            };
            let title = if force { "Force End Process" } else { "End Task" };
            let msg = if force {
                format!(
                    "Force terminate '{}' (PID {}) immediately? Unsaved work will be lost.",
                    proc_info.name, proc_info.pid
                )
            } else {
                format!(
                    "Ask '{}' (PID {}) to close?",
                    proc_info.name, proc_info.pid
                )
            };
            let win_c = window.clone();
            let sl = status_label.clone();
            let refresh_c = refresh.clone();
            let dlg = Window::builder()
                .title(title)
                .transient_for(&window)
                .modal(true)
                .default_width(400)
                .resizable(false)
                .build();
            a11y::set_label(&dlg, title);
            let box_v = GtkBox::builder()
                .orientation(Orientation::Vertical)
                .spacing(12)
                .margin_top(16)
                .margin_bottom(16)
                .margin_start(16)
                .margin_end(16)
                .build();
            let lbl = Label::builder().label(&msg).halign(Align::Start).wrap(true).build();
            a11y::described_by(&dlg, &lbl);
            let btns = GtkBox::builder()
                .orientation(Orientation::Horizontal)
                .spacing(8)
                .halign(Align::End)
                .build();
            let cancel_btn = Button::with_label("Cancel");
            a11y::described_by(&cancel_btn, &lbl);
            let confirm_btn = Button::with_label(if force { "Force End" } else { "End Task" });
            if force {
                confirm_btn.add_css_class("destructive-action");
            }
            btns.append(&cancel_btn);
            btns.append(&confirm_btn);
            box_v.append(&lbl);
            box_v.append(&btns);
            dlg.set_child(Some(&box_v));

            let dlg_w = dlg.downgrade();
            cancel_btn.connect_clicked(move |_| {
                if let Some(d) = dlg_w.upgrade() {
                    d.close();
                }
            });
            let dlg_w = dlg.downgrade();
            let pid = proc_info.pid;
            confirm_btn.connect_clicked(move |_| {
                if let Some(d) = dlg_w.upgrade() {
                    d.close();
                }
                match proc_mgr::signal_process(pid, force) {
                    Ok(m) => {
                        sl.set_text(&m);
                        let r = refresh_c.clone();
                        gtk4::glib::timeout_add_local_once(
                            std::time::Duration::from_millis(300),
                            move || r(),
                        );
                    }
                    Err(e) => {
                        ui::show_error_dialog(&win_c, "Task Manager Error", &e.to_string(), || {});
                    }
                }
            });
            let kc = EventControllerKey::new();
            let dlg_w = dlg.downgrade();
            kc.connect_key_pressed(move |_, key, _, _| {
                if key == Key::Escape {
                    if let Some(d) = dlg_w.upgrade() {
                        d.close();
                    }
                    return Propagation::Stop;
                }
                Propagation::Proceed
            });
            dlg.add_controller(kc);
            dlg.present();
            cancel_btn.grab_focus();
        })
    };

    {
        let r = refresh.clone();
        filter_entry.connect_search_changed(move |_| r());
    }
    {
        let sa = show_all.clone();
        let r = refresh.clone();
        all_users_check.connect_toggled(move |cb| {
            sa.set(cb.is_active());
            r();
        });
    }
    {
        let r = refresh.clone();
        refresh_btn.connect_clicked(move |_| r());
    }
    {
        let cs = confirm_signal.clone();
        end_btn.connect_clicked(move |_| cs(false));
    }
    {
        let cs = confirm_signal.clone();
        kill_btn.connect_clicked(move |_| cs(true));
    }
    {
        let win_w = window.downgrade();
        let prev = prev_window.clone();
        close_btn.connect_clicked(move |_| {
            if let Some(w) = win_w.upgrade() {
                let p = *prev.borrow();
                w.close();
                ui::restore_focus(p);
            }
        });
    }
    {
        let kc = EventControllerKey::new();
        let r = refresh.clone();
        kc.connect_key_pressed(move |_, key, _, _| {
            if key == Key::F5 {
                r();
                return Propagation::Stop;
            }
            Propagation::Proceed
        });
        window.add_controller(kc);
    }

    ui::attach_listbox_single_tab_stop(
        &list_box,
        {
            let rb = refresh_btn.clone();
            move || {
                rb.grab_focus();
            }
        },
        {
            let eb = end_btn.clone();
            move || {
                eb.grab_focus();
            }
        },
    );

    ui::attach_escape_to_close(&window, prev_window);
    window.present();
    filter_entry.grab_focus();
    refresh();
}
