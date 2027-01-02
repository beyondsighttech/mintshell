use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk4::gdk::Key;
use gtk4::glib::Propagation;
use gtk4::prelude::*;
use gtk4::{
    AccessibleRole, Align, ApplicationWindow, Box as GtkBox, Button, EventControllerKey, Label,
    Orientation, Window,
};

use crate::a11y;
use crate::launcher;
use crate::ui;
use crate::updater::{self, UpdateInfo};

thread_local! {
    static CHECK_IN_FLIGHT: Cell<bool> = const { Cell::new(false) };
}

/// Checks GitHub Releases asynchronously and shows a Linda-accessible modal dialog.
pub fn open_update_check(parent: &ApplicationWindow) {
    if CHECK_IN_FLIGHT.with(|c| c.replace(true)) {
        return;
    }
    let parent_w = parent.downgrade();
    ui::spawn_bg(
        || {
            let res = updater::check_for_updates();
            if res.is_ok() {
                updater::mark_checked_now();
            }
            res
        },
        move |res| {
            CHECK_IN_FLIGHT.with(|c| c.set(false));
            let Some(parent_c) = parent_w.upgrade() else {
                return;
            };
            if !parent_c.is_visible() {
                return;
            }
            match res {
                Ok(info) => show_update_dialog(&parent_c, info),
                Err(e) => {
                    ui::show_error_dialog(&parent_c, "Update Check Failed", &e.to_string(), || {})
                }
            }
        },
    );
}

pub fn show_update_dialog(parent: &ApplicationWindow, info: UpdateInfo) {
    let dlg = Window::builder()
        .title(if info.update_available {
            "MintShell Update Available"
        } else {
            "MintShell Updates"
        })
        .transient_for(parent)
        .modal(true)
        .default_width(460)
        .resizable(false)
        .build();
    dlg.set_accessible_role(AccessibleRole::Dialog);
    a11y::set_label(&dlg, "MintShell Updates");

    let root = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(12)
        .margin_top(16)
        .margin_bottom(16)
        .margin_start(16)
        .margin_end(16)
        .build();

    let summary_text = if info.update_available {
        format!(
            "MintShell {} is available (you are using {}).",
            info.latest_tag, info.current_version
        )
    } else {
        format!(
            "MintShell {} is up to date (latest: {}).",
            info.current_version, info.latest_tag
        )
    };
    let summary_label = Label::builder()
        .label(&summary_text)
        .halign(Align::Start)
        .wrap(true)
        .selectable(true)
        .build();
    a11y::described_by(&dlg, &summary_label);
    root.append(&summary_label);

    if info.update_available && !info.notes.is_empty() {
        let notes_label = Label::builder()
            .label(&info.notes)
            .halign(Align::Start)
            .wrap(true)
            .selectable(true)
            .build();
        notes_label.add_css_class("mintshell-status");
        root.append(&notes_label);
    }

    let status_label = Label::builder()
        .halign(Align::Start)
        .wrap(true)
        .visible(false)
        .accessible_role(AccessibleRole::Status)
        .build();
    root.append(&status_label);

    let btn_row = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(8)
        .halign(Align::End)
        .build();

    let close_btn = Button::with_label("Close");
    btn_row.append(&close_btn);

    let release_btn = Button::with_label("Release Notes");
    btn_row.append(&release_btn);

    let install_btn_opt = if info.update_available {
        let b = Button::with_label("Update Now");
        b.add_css_class("suggested-action");
        btn_row.append(&b);
        Some(b)
    } else {
        None
    };

    root.append(&btn_row);
    dlg.set_child(Some(&root));

    let installing = Rc::new(Cell::new(false));

    let dlg_w = dlg.downgrade();
    close_btn.connect_clicked(move |_| {
        if let Some(d) = dlg_w.upgrade() {
            d.close();
        }
    });

    let url = info.release_url.clone();
    let parent_w = parent.downgrade();
    release_btn.connect_clicked(move |_| {
        if let Err(e) = launcher::run_entry(&url)
            && let Some(p) = parent_w.upgrade()
        {
            ui::show_error_dialog(&p, "Could Not Open Link", &e.to_string(), || {});
        }
    });

    if let Some(ref install_btn) = install_btn_opt {
        let info_rc = Rc::new(RefCell::new(Some(info)));
        let dlg_w = dlg.downgrade();
        let parent_w = parent.downgrade();
        let inst_btn_c = install_btn.clone();
        let rel_btn_c = release_btn.clone();
        let close_btn_c = close_btn.clone();
        let st_lbl = status_label.clone();
        let installing_c = installing.clone();
        install_btn.connect_clicked(move |_| {
            let Some(chosen) = info_rc.borrow_mut().take() else {
                return;
            };
            installing_c.set(true);
            inst_btn_c.set_sensitive(false);
            rel_btn_c.set_sensitive(false);
            close_btn_c.set_sensitive(false);
            st_lbl.set_text("Downloading and installing update. Please wait...");
            st_lbl.set_visible(true);
            let dlg_w2 = dlg_w.clone();
            let parent_w2 = parent_w.clone();
            let installing_done = installing_c.clone();
            ui::spawn_bg(
                move || updater::install_update(&chosen),
                move |res| {
                    installing_done.set(false);
                    if let Some(d) = dlg_w2.upgrade() {
                        d.close();
                    }
                    let Some(p) = parent_w2.upgrade() else {
                        return;
                    };
                    match res {
                        Ok(msg) => ui::show_error_dialog(&p, "Update Complete", &msg, || {}),
                        Err(e) => ui::show_error_dialog(&p, "Update Failed", &e.to_string(), || {}),
                    }
                },
            );
        });
    }

    let installing_close = installing.clone();
    dlg.connect_close_request(move |_| {
        if installing_close.get() {
            Propagation::Stop
        } else {
            Propagation::Proceed
        }
    });

    let key_ctrl = EventControllerKey::new();
    let dlg_w = dlg.downgrade();
    key_ctrl.connect_key_pressed(move |_, key, _, _| {
        if key == Key::Escape {
            if !installing.get()
                && let Some(d) = dlg_w.upgrade()
            {
                d.close();
            }
            return Propagation::Stop;
        }
        Propagation::Proceed
    });
    dlg.add_controller(key_ctrl);

    dlg.present();
    if let Some(ref b) = install_btn_opt {
        b.grab_focus();
    } else {
        close_btn.grab_focus();
    }
}
