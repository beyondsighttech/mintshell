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
use crate::clipboard;
use crate::ui;
use crate::window_mgr;

pub fn open(app: &Application) {
    let prev_window = Rc::new(RefCell::new(window_mgr::get_active_window()));

    if let Some(existing) = app
        .windows()
        .into_iter()
        .find(|w| w.widget_name() == "mintshell-clipboard")
    {
        existing.present();
        return;
    }

    let window = ApplicationWindow::builder()
        .application(app)
        .name("mintshell-clipboard")
        .title("Clipboard History")
        .default_width(520)
        .default_height(440)
        .build();
    let cfg = crate::config::AppConfig::load();
    let show_hints = cfg.show_hints;
    a11y::set_label(&window, "Clipboard History");
    a11y::set_hint_description(
        &window,
        cfg.show_hints,
        "Saved text clipboard entries (private, local only). Use Up and Down arrows to select, Enter to copy back to clipboard, Delete to remove, Escape to close.",
    );

    let root = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(10)
        .margin_top(14)
        .margin_bottom(14)
        .margin_start(16)
        .margin_end(16)
        .build();

    let status_label = Label::builder()
        .label("Reading current clipboard...")
        .halign(Align::Start)
        .wrap(true)
        .accessible_role(AccessibleRole::Status)
        .build();
    status_label.add_css_class("mintshell-status");

    let list_box = ListBox::builder()
        .selection_mode(SelectionMode::Single)
        .activate_on_single_click(false)
        .build();
    a11y::set_label(&list_box, "Clipboard entries");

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

    let copy_btn = Button::with_label("Copy Selected");
    copy_btn.add_css_class("suggested-action");
    let remove_btn = Button::with_label("Delete");
    let clear_btn = Button::with_label("Clear All");
    let close_btn = Button::with_label("Close");

    btn_row.append(&copy_btn);
    btn_row.append(&remove_btn);
    btn_row.append(&clear_btn);
    btn_row.append(&close_btn);

    root.append(&status_label);
    root.append(&scroll);
    root.append(&btn_row);
    window.set_child(Some(&root));

    let items: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(clipboard::load_history()));

    let render = {
        let list_box = list_box.clone();
        let status_label = status_label.clone();
        let items = items.clone();
        let copy_btn = copy_btn.clone();
        let remove_btn = remove_btn.clone();
        Rc::new(move || {
            list_box.remove_all();
            let list = items.borrow();
            if list.is_empty() {
                let empty_text = if show_hints {
                    "Clipboard history is empty. Copy text anywhere and press Super+V to save it."
                } else {
                    "Clipboard history is empty."
                };
                let lbl = Label::builder()
                    .label(empty_text)
                    .halign(Align::Start)
                    .wrap(true)
                    .build();
                lbl.add_css_class("mintshell-row");
                let row = ListBoxRow::builder()
                    .child(&lbl)
                    .selectable(false)
                    .activatable(false)
                    .build();
                a11y::set_label(&row, "Clipboard history is empty.");
                list_box.append(&row);
                copy_btn.set_sensitive(false);
                remove_btn.set_sensitive(false);
                status_label.set_text(if show_hints {
                    "0 saved items. Text is stored locally in private config and never logged."
                } else {
                    "0 saved items"
                });
            } else {
                for entry in list.iter() {
                    let preview = clipboard::preview_label(entry);
                    let lbl = Label::builder()
                        .label(&preview)
                        .halign(Align::Start)
                        .wrap(true)
                        .build();
                    lbl.add_css_class("mintshell-row");
                    let row = ListBoxRow::builder().child(&lbl).build();
                    a11y::set_label(
                        &row,
                        &format!("{preview} ({} characters)", entry.chars().count()),
                    );
                    list_box.append(&row);
                }
                copy_btn.set_sensitive(true);
                remove_btn.set_sensitive(true);
                let plural = if list.len() == 1 { "" } else { "s" };
                let msg = if show_hints {
                    format!(
                        "{} saved item{plural}. Enter copies back, Delete removes.",
                        list.len()
                    )
                } else {
                    format!("{} saved item{plural}", list.len())
                };
                status_label.set_text(&msg);
                if let Some(first) = list_box.row_at_index(0) {
                    list_box.select_row(Some(&first));
                }
            }
        })
    };

    let copy_selected = {
        let list_box = list_box.clone();
        let items = items.clone();
        let win_w = window.downgrade();
        let prev = prev_window.clone();
        Rc::new(move || {
            let Some(row) = list_box.selected_row() else {
                return;
            };
            let maybe = items.borrow().get(row.index() as usize).cloned();
            if let Some(text) = maybe {
                if let Some(display) = gtk4::gdk::Display::default() {
                    display.clipboard().set_text(&text);
                }
                let _ = clipboard::push_clip(&text);
                if let Some(w) = win_w.upgrade() {
                    let p = *prev.borrow();
                    w.close();
                    ui::restore_focus(p);
                }
            }
        })
    };

    let remove_selected = {
        let list_box = list_box.clone();
        let items = items.clone();
        let render = render.clone();
        Rc::new(move || {
            if let Some(row) = list_box.selected_row()
                && let Ok(updated) = clipboard::remove_clip(row.index() as usize)
            {
                *items.borrow_mut() = updated;
                render();
                ui::focus_list_active_row(&list_box);
            }
        })
    };

    {
        let cs = copy_selected.clone();
        list_box.connect_row_activated(move |_, _| cs());
    }
    {
        let cs = copy_selected.clone();
        copy_btn.connect_clicked(move |_| cs());
    }
    {
        let rs = remove_selected.clone();
        remove_btn.connect_clicked(move |_| rs());
    }
    {
        let items = items.clone();
        let render = render.clone();
        clear_btn.connect_clicked(move |_| {
            let _ = clipboard::clear_history();
            items.borrow_mut().clear();
            render();
        });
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
        let rs = remove_selected.clone();
        kc.connect_key_pressed(move |_, key, _, _| {
            if key == Key::Delete {
                rs();
                return Propagation::Stop;
            }
            Propagation::Proceed
        });
        list_box.add_controller(kc);
    }

    ui::attach_listbox_single_tab_stop(
        &list_box,
        {
            let cb = close_btn.clone();
            move || {
                cb.grab_focus();
            }
        },
        {
            let cp = copy_btn.clone();
            let cl = close_btn.clone();
            move || {
                ui::focus_first_sensitive(&[cp.clone().upcast(), cl.clone().upcast()]);
            }
        },
    );

    ui::attach_escape_to_close(&window, prev_window);
    window.present();
    render();
    ui::focus_list_active_row(&list_box);

    // Capture current system clipboard text automatically when opened.
    if let Some(display) = gtk4::gdk::Display::default() {
        let items_c = items.clone();
        let render_c = render.clone();
        let lb_c = list_box.clone();
        display.clipboard().read_text_async(gtk4::gio::Cancellable::NONE, move |res| {
            if let Ok(Some(gstr)) = res {
                let text = gstr.to_string();
                if let Ok(updated) = clipboard::push_clip(&text) {
                    let changed = *items_c.borrow() != updated;
                    if changed {
                        *items_c.borrow_mut() = updated;
                        render_c();
                        ui::focus_list_active_row(&lb_c);
                    }
                }
            }
        });
    }
}
