use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk4::gdk::Key;
use gtk4::glib::Propagation;
use gtk4::prelude::*;
use gtk4::{
    Align, Application, ApplicationWindow, Box as GtkBox, Button, Entry, EventControllerKey,
    Label, Orientation,
};

use crate::a11y;
use crate::config;
use crate::launcher;
use crate::ui::{self, app_search};
use crate::window_mgr;

pub fn open(app: &Application) {
    let prev_window = Rc::new(RefCell::new(window_mgr::get_active_window()));

    // Reuse existing Run window if already open.
    if let Some(existing) = app
        .windows()
        .into_iter()
        .find(|w| w.widget_name() == "mintshell-run-window")
    {
        existing.present();
        return;
    }

    let cfg = config::AppConfig::load();

    let window = ApplicationWindow::builder()
        .application(app)
        .name("mintshell-run-window")
        .title("Run")
        .default_width(480)
        .resizable(false)
        .build();
    a11y::set_label(&window, "Run dialog");
    a11y::set_hint_description(
        &window,
        cfg.show_hints,
        "Type a program name, command, folder path, or web address and press Enter to launch.",
    );

    let root = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(10)
        .margin_top(16)
        .margin_bottom(16)
        .margin_start(16)
        .margin_end(16)
        .build();

    let prompt = Label::builder()
        .label("Type the name of a program, folder, or web address:")
        .halign(Align::Start)
        .wrap(true)
        .build();

    let entry = Entry::builder()
        .hexpand(true)
        .placeholder_text(if cfg.show_hints {
            "Examples: firefox, caja, xterm, https://..."
        } else {
            ""
        })
        .activates_default(false)
        .build();
    a11y::set_label(&entry, "Command or application");
    a11y::labelled_by(&entry, &prompt);

    let error_label = ui::make_alert_label();
    a11y::described_by(&entry, &error_label);

    let hint = Label::builder()
        .label("Up and Down browse history. Enter runs. Escape cancels.")
        .halign(Align::Start)
        .wrap(true)
        .visible(cfg.show_hints)
        .build();
    hint.add_css_class("mintshell-status");

    let btn_row = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(8)
        .halign(Align::End)
        .build();

    let search_btn = Button::with_label("Search Apps...");
    a11y::set_hint_description(&search_btn, cfg.show_hints, "Open MintShell Application Search");

    let cancel_btn = Button::with_label("Cancel");
    a11y::set_hint_description(
        &cancel_btn,
        cfg.show_hints,
        "Close Run dialog without launching anything",
    );

    let run_btn = Button::with_label("Run");
    run_btn.add_css_class("suggested-action");
    a11y::set_hint_description(
        &run_btn,
        cfg.show_hints,
        "Launch the entered command or application",
    );

    btn_row.append(&search_btn);
    btn_row.append(&cancel_btn);
    btn_row.append(&run_btn);

    root.append(&prompt);
    root.append(&entry);
    root.append(&error_label);
    root.append(&hint);
    root.append(&btn_row);
    window.set_child(Some(&root));

    // Command history state.
    let history = Rc::new(RefCell::new(config::load_history()));
    let hist_index: Rc<Cell<Option<usize>>> = Rc::new(Cell::new(None));
    let draft = Rc::new(RefCell::new(String::new()));

    let key_ctrl = EventControllerKey::new();
    {
        let entry = entry.clone();
        let history = history.clone();
        let hist_index = hist_index.clone();
        let draft = draft.clone();
        key_ctrl.connect_key_pressed(move |_, key, _, _| {
            let items = history.borrow();
            match key {
                Key::Up => {
                    if items.is_empty() {
                        a11y::announce_polite(&entry, "Command history is empty");
                        return Propagation::Stop;
                    }
                    let next = match hist_index.get() {
                        None => {
                            *draft.borrow_mut() = entry.text().to_string();
                            0
                        }
                        Some(i) if i + 1 < items.len() => i + 1,
                        Some(i) => i,
                    };
                    hist_index.set(Some(next));
                    let text = &items[next];
                    entry.set_text(text);
                    entry.set_position(-1);
                    a11y::announce_polite(&entry, text);
                    Propagation::Stop
                }
                Key::Down => {
                    let Some(i) = hist_index.get() else {
                        return Propagation::Stop;
                    };
                    if i == 0 {
                        hist_index.set(None);
                        let restore = draft.borrow().clone();
                        entry.set_text(&restore);
                        entry.set_position(-1);
                    } else {
                        let next = i - 1;
                        hist_index.set(Some(next));
                        let text = &items[next];
                        entry.set_text(text);
                        entry.set_position(-1);
                        a11y::announce_polite(&entry, text);
                    }
                    Propagation::Stop
                }
                _ => Propagation::Proceed,
            }
        });
    }
    entry.add_controller(key_ctrl);

    let do_run = {
        let entry = entry.clone();
        let error_label = error_label.clone();
        let window_weak = window.downgrade();
        let history = history.clone();
        move || {
            let raw = entry.text().to_string();
            match launcher::run_entry(&raw) {
                Ok(msg) => {
                    error_label.set_visible(false);
                    let _ = config::push_history(&raw);
                    *history.borrow_mut() = config::load_history();
                    if let Some(w) = window_weak.upgrade() {
                        a11y::announce_polite(&entry, &msg);
                        w.close();
                    }
                }
                Err(err) => {
                    let msg = err.to_string();
                    error_label.set_text(&msg);
                    error_label.set_visible(true);
                    a11y::announce_assertive(&error_label, &msg);
                    if let Some(w) = window_weak.upgrade() {
                        let entry_c = entry.clone();
                        let dialog_msg = if cfg.show_hints {
                            format!(
                                "{msg}\n\nCheck the spelling and try again, or choose Search Apps."
                            )
                        } else {
                            msg.clone()
                        };
                        ui::show_error_dialog(&w, "Run Error", &dialog_msg, move || {
                            entry_c.grab_focus();
                            entry_c.select_region(0, -1);
                        });
                    } else {
                        entry.grab_focus();
                    }
                }
            }
        }
    };

    {
        let do_run = do_run.clone();
        entry.connect_activate(move |_| do_run());
    }
    {
        let do_run = do_run.clone();
        run_btn.connect_clicked(move |_| do_run());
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
    {
        let app = app.clone();
        let win_weak = window.downgrade();
        search_btn.connect_clicked(move |_| {
            if let Some(w) = win_weak.upgrade() {
                w.close();
            }
            app_search::open(&app);
        });
    }

    ui::attach_escape_to_close(&window, prev_window);
    window.present();
    entry.grab_focus();
    let open_msg = if cfg.show_hints {
        "Run dialog. Type a command or application name."
    } else {
        "Run"
    };
    a11y::announce_polite(&entry, open_msg);
}
