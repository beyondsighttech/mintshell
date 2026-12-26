use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk4::gdk::{Key, ModifierType, Rectangle};
use gtk4::gio::{Menu, SimpleAction};
use gtk4::glib::Propagation;
use gtk4::prelude::*;
use gtk4::{
    AccessibleRole, Align, Application, ApplicationWindow, Box as GtkBox, Button, Entry,
    EventControllerKey, GestureClick, Label, ListBox, ListBoxRow, Orientation, Paned,
    PasswordEntry, PopoverMenu, PopoverMenuBar, ScrolledWindow, SearchEntry, SelectionMode,
    Separator, Window,
};

use crate::a11y;
use crate::error::AppError;
use crate::files::archive::{self, ArchiveFormat};
use crate::files::{
    ClipboardMode, ClipboardState, FileItem, SidebarPlace, SortColumn, SortOrder, TrashEntry,
    fs_ops,
};
use crate::launcher;
use crate::ui;

#[derive(Debug, Clone)]
struct HistoryEntry {
    path: PathBuf,
    is_trash: bool,
}

struct ExplorerState {
    current_dir: PathBuf,
    back_stack: Vec<HistoryEntry>,
    forward_stack: Vec<HistoryEntry>,
    items: Vec<FileItem>,
    in_trash: bool,
    trash_items: Vec<TrashEntry>,
    sidebar: Vec<SidebarPlace>,
    clipboard: Option<ClipboardState>,
    show_hidden: bool,
    sort_col: SortColumn,
    sort_order: SortOrder,
    filter: String,
    active_popover: Option<PopoverMenu>,
}

pub fn open(app: &Application, initial_path: Option<PathBuf>) {
    let start_dir = initial_path
        .filter(|p| p.is_dir())
        .unwrap_or_else(fs_ops::home_dir);

    let window = ApplicationWindow::builder()
        .application(app)
        .name("mintshell-files-window")
        .title(format!("MintShell Files — {}", start_dir.display()))
        .default_width(920)
        .default_height(600)
        .build();
    a11y::set_label(&window, "MintShell Files");
    a11y::set_description(
        &window,
        "Classic keyboard-accessible file manager. Use arrows to browse, Enter to open, Shift+F10 or Menu for context menu, Backspace to go up, F2 to rename, Delete for Recycle Bin.",
    );

    let root = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(4)
        .build();

    // 1. Classic Menu Bar (File, Edit, View, Help)
    let menu_model = build_menubar_model();
    let menubar = PopoverMenuBar::from_model(Some(&menu_model));
    a11y::set_label(&menubar, "Main menu bar");
    root.append(&menubar);

    // 2. Navigation Toolbar + Address Bar + Search Box
    let toolbar = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(6)
        .margin_top(4)
        .margin_bottom(4)
        .margin_start(8)
        .margin_end(8)
        .build();

    let back_btn = Button::with_label("Back");
    a11y::set_label(&back_btn, "Back (Alt+Left)");
    back_btn.set_sensitive(false);

    let forward_btn = Button::with_label("Forward");
    a11y::set_label(&forward_btn, "Forward (Alt+Right)");
    forward_btn.set_sensitive(false);

    let up_btn = Button::with_label("Up");
    a11y::set_label(&up_btn, "Up one folder (Alt+Up or Backspace)");

    let refresh_btn = Button::with_label("Refresh");
    a11y::set_label(&refresh_btn, "Refresh folder (F5)");

    let addr_entry = Entry::builder()
        .hexpand(true)
        .text(start_dir.to_string_lossy().as_ref())
        .build();
    a11y::set_label(&addr_entry, "Address bar (Alt+D)");

    let search_entry = SearchEntry::builder()
        .width_chars(18)
        .placeholder_text("Filter folder...")
        .build();
    a11y::set_label(&search_entry, "Filter current folder (Ctrl+F)");

    toolbar.append(&back_btn);
    toolbar.append(&forward_btn);
    toolbar.append(&up_btn);
    toolbar.append(&refresh_btn);
    toolbar.append(&addr_entry);
    toolbar.append(&search_entry);
    root.append(&toolbar);

    let error_label = ui::make_alert_label();
    error_label.set_margin_start(10);
    error_label.set_margin_end(10);
    root.append(&error_label);

    root.append(&Separator::new(Orientation::Horizontal));

    // 3. Split View: Quick Access Sidebar | File List
    let paned = Paned::builder()
        .orientation(Orientation::Horizontal)
        .position(200)
        .vexpand(true)
        .hexpand(true)
        .build();

    let sidebar_box = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(2)
        .margin_start(6)
        .margin_end(6)
        .margin_top(6)
        .margin_bottom(6)
        .build();
    sidebar_box.append(&ui::make_heading("Quick Access"));

    let sidebar_list = ListBox::builder()
        .selection_mode(SelectionMode::Single)
        .activate_on_single_click(true)
        .build();
    a11y::set_label(&sidebar_list, "Quick Access and Drives");

    let sidebar_scroll = ScrolledWindow::builder()
        .child(&sidebar_list)
        .vexpand(true)
        .build();
    sidebar_box.append(&sidebar_scroll);
    paned.set_start_child(Some(&sidebar_box));

    let main_box = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(2)
        .margin_start(6)
        .margin_end(6)
        .margin_top(6)
        .margin_bottom(6)
        .build();

    let column_header = Label::builder()
        .label("Name — Type — Size — Modified")
        .halign(Align::Start)
        .build();
    column_header.add_css_class("mintshell-status");
    main_box.append(&column_header);

    let file_list = ListBox::builder()
        .selection_mode(SelectionMode::Multiple)
        .activate_on_single_click(false)
        .build();
    a11y::set_label(&file_list, "Files and folders");
    a11y::set_description(
        &file_list,
        "Single Tab stop. Use Up and Down arrows to move between files, Enter to open, Shift+F10 or Menu for context menu, Delete for Recycle Bin, F2 to rename.",
    );

    let file_scroll = ScrolledWindow::builder()
        .child(&file_list)
        .vexpand(true)
        .hexpand(true)
        .build();
    main_box.append(&file_scroll);
    paned.set_end_child(Some(&main_box));
    root.append(&paned);

    // 4. Status Bar
    root.append(&Separator::new(Orientation::Horizontal));
    let status_label = Label::builder()
        .label("Loading folder...")
        .halign(Align::Start)
        .margin_top(4)
        .margin_bottom(4)
        .margin_start(10)
        .margin_end(10)
        .accessible_role(AccessibleRole::Status)
        .build();
    status_label.add_css_class("mintshell-status");
    root.append(&status_label);

    window.set_child(Some(&root));

    let state = Rc::new(RefCell::new(ExplorerState {
        current_dir: start_dir.clone(),
        back_stack: Vec::new(),
        forward_stack: Vec::new(),
        items: Vec::new(),
        in_trash: false,
        trash_items: Vec::new(),
        sidebar: fs_ops::sidebar_places(),
        clipboard: None,
        show_hidden: false,
        sort_col: SortColumn::Name,
        sort_order: SortOrder::Asc,
        filter: String::new(),
        active_popover: None,
    }));
    let load_gen = Rc::new(Cell::new(0u64));

    // Populate Quick Access sidebar.
    {
        let st = state.borrow();
        for place in &st.sidebar {
            let lbl = Label::builder()
                .label(&place.label)
                .halign(Align::Start)
                .build();
            lbl.add_css_class("mintshell-row");
            let row = ListBoxRow::builder().child(&lbl).build();
            a11y::set_label(&row, &format!("{}, {}", place.label, place.path.display()));
            sidebar_list.append(&row);
        }
    }

    let announce_status = {
        let status_label = status_label.clone();
        let error_label = error_label.clone();
        let win_w = window.downgrade();
        move |msg: &str, is_error: bool| {
            status_label.set_text(msg);
            if is_error {
                error_label.set_text(msg);
                error_label.set_visible(true);
                a11y::announce_assertive(&error_label, msg);
                if let Some(w) = win_w.upgrade() {
                    ui::show_error_dialog(&w, "MintShell Files Error", msg, || {});
                }
            } else {
                error_label.set_visible(false);
                a11y::announce_polite(&status_label, msg);
            }
        }
    };

    let update_status_summary = {
        let state = state.clone();
        let file_list = file_list.clone();
        let status_label = status_label.clone();
        move || {
            let st = state.borrow();
            let total = st.items.len();
            let selected = file_list.selected_rows().len();
            let clip_text = match &st.clipboard {
                Some(c) if !c.paths.is_empty() => format!(
                    " | Clipboard: {} ({})",
                    c.paths.len(),
                    if c.mode == ClipboardMode::Copy {
                        "Copy"
                    } else {
                        "Cut"
                    }
                ),
                _ => String::new(),
            };
            let hidden_text = if st.show_hidden { " | Hidden shown" } else { "" };
            let text = format!(
                "{total} item{} | {selected} selected{clip_text}{hidden_text}",
                if total == 1 { "" } else { "s" }
            );
            status_label.set_text(&text);
        }
    };

    let refresh_dir: Rc<RefCell<Option<Rc<dyn Fn(bool, Option<PathBuf>)>>>> =
        Rc::new(RefCell::new(None));

    let do_refresh: Rc<dyn Fn(bool, Option<PathBuf>)> = {
        let state = state.clone();
        let window = window.clone();
        let addr_entry = addr_entry.clone();
        let back_btn = back_btn.clone();
        let forward_btn = forward_btn.clone();
        let up_btn = up_btn.clone();
        let file_list = file_list.clone();
        let error_label = error_label.clone();
        let status_label = status_label.clone();
        let load_gen = load_gen.clone();
        let update_status_summary = update_status_summary.clone();
        Rc::new(move |announce_loaded: bool, focus_path: Option<PathBuf>| {
            let (dir, in_trash, show_hidden, filter, sort_col, sort_order, has_back, has_fwd) = {
                let st = state.borrow();
                (
                    st.current_dir.clone(),
                    st.in_trash,
                    st.show_hidden,
                    st.filter.clone(),
                    st.sort_col,
                    st.sort_order,
                    !st.back_stack.is_empty(),
                    !st.forward_stack.is_empty(),
                )
            };

            if in_trash {
                window.set_title(Some("Recycle Bin — MintShell Files"));
                addr_entry.set_text("trash:///");
                back_btn.set_sensitive(has_back);
                forward_btn.set_sensitive(has_fwd);
                up_btn.set_sensitive(false);

                let generation = load_gen.get().wrapping_add(1);
                load_gen.set(generation);
                let load_gen_c = load_gen.clone();
                let state_c = state.clone();
                let file_list_c = file_list.clone();
                let error_label_c = error_label.clone();
                let status_label_c = status_label.clone();
                ui::spawn_bg(fs_ops::list_trash, move |trash_items| {
                    if load_gen_c.get() != generation {
                        return;
                    }
                    if let Some(pop) = state_c.borrow_mut().active_popover.take() {
                        pop.unparent();
                    }
                    file_list_c.remove_all();
                    error_label_c.set_visible(false);
                    let count = trash_items.len();
                    for item in &trash_items {
                        let text = item.accessible_label();
                        let lbl = Label::builder()
                            .label(&text)
                            .halign(Align::Start)
                            .wrap(true)
                            .build();
                        lbl.add_css_class("mintshell-row");
                        let row = ListBoxRow::builder().child(&lbl).build();
                        a11y::set_label(&row, &text);
                        file_list_c.append(&row);
                    }
                    if trash_items.is_empty() {
                        let empty_lbl = Label::builder()
                            .label("Recycle Bin is empty.")
                            .halign(Align::Start)
                            .build();
                        empty_lbl.add_css_class("mintshell-row");
                        let row = ListBoxRow::builder()
                            .child(&empty_lbl)
                            .selectable(false)
                            .activatable(false)
                            .build();
                        a11y::set_label(&row, "Recycle Bin is empty.");
                        file_list_c.append(&row);
                    }
                    {
                        let mut st = state_c.borrow_mut();
                        st.items.clear();
                        st.trash_items = trash_items;
                    }
                    if count > 0
                        && let Some(r) = file_list_c.row_at_index(0)
                    {
                        file_list_c.select_row(Some(&r));
                        if announce_loaded {
                            r.grab_focus();
                        }
                    }
                    status_label_c.set_text(&format!(
                        "Recycle Bin: {count} item{}. Enter restores, Delete removes permanently.",
                        if count == 1 { "" } else { "s" }
                    ));
                });
                return;
            }

            let folder_title = dir
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| dir.display().to_string());
            window.set_title(Some(&format!("{folder_title} — MintShell Files")));
            addr_entry.set_text(&dir.to_string_lossy());
            back_btn.set_sensitive(has_back);
            forward_btn.set_sensitive(has_fwd);
            up_btn.set_sensitive(dir.parent().is_some());

            let generation = load_gen.get().wrapping_add(1);
            load_gen.set(generation);
            let load_gen_c = load_gen.clone();
            let state_c = state.clone();
            let file_list_c = file_list.clone();
            let error_label_c = error_label.clone();
            let status_label_c = status_label.clone();
            let update_summary_c = update_status_summary.clone();

            ui::spawn_bg(
                move || fs_ops::list_directory(&dir, show_hidden, &filter, sort_col, sort_order),
                move |res| {
                    if load_gen_c.get() != generation {
                        return;
                    }
                    if let Some(pop) = state_c.borrow_mut().active_popover.take() {
                        pop.unparent();
                    }
                    file_list_c.remove_all();
                    match res {
                        Ok(items) => {
                            error_label_c.set_visible(false);
                            let count = items.len();
                            let focus_idx = focus_path
                                .as_ref()
                                .and_then(|fp| items.iter().position(|it| it.path == *fp))
                                .unwrap_or(0);

                            for item in &items {
                                let row_box = GtkBox::builder()
                                    .orientation(Orientation::Horizontal)
                                    .spacing(12)
                                    .build();
                                row_box.add_css_class("mintshell-row");

                                let name_lbl = Label::builder()
                                    .label(&item.name)
                                    .halign(Align::Start)
                                    .hexpand(true)
                                    .ellipsize(gtk4::pango::EllipsizeMode::End)
                                    .build();
                                let type_lbl = Label::builder()
                                    .label(&item.type_label)
                                    .halign(Align::Start)
                                    .width_chars(18)
                                    .build();
                                type_lbl.add_css_class("mintshell-status");
                                let size_lbl = Label::builder()
                                    .label(item.display_size())
                                    .halign(Align::End)
                                    .width_chars(10)
                                    .build();
                                size_lbl.add_css_class("mintshell-status");
                                let mod_lbl = Label::builder()
                                    .label(&item.modified_text)
                                    .halign(Align::End)
                                    .width_chars(16)
                                    .build();
                                mod_lbl.add_css_class("mintshell-status");

                                row_box.append(&name_lbl);
                                row_box.append(&type_lbl);
                                row_box.append(&size_lbl);
                                row_box.append(&mod_lbl);

                                let row = ListBoxRow::builder().child(&row_box).build();
                                a11y::set_label(&row, &item.accessible_label());
                                file_list_c.append(&row);
                            }

                            if items.is_empty() {
                                let empty_lbl = Label::builder()
                                    .label("This folder is empty.")
                                    .halign(Align::Start)
                                    .build();
                                empty_lbl.add_css_class("mintshell-row");
                                let row = ListBoxRow::builder()
                                    .child(&empty_lbl)
                                    .selectable(false)
                                    .activatable(false)
                                    .build();
                                a11y::set_label(&row, "This folder is empty.");
                                file_list_c.append(&row);
                            }

                            state_c.borrow_mut().items = items;

                            if count > 0
                                && let Some(r) = file_list_c.row_at_index(focus_idx as i32)
                            {
                                file_list_c.select_row(Some(&r));
                                if announce_loaded {
                                    r.grab_focus();
                                }
                            }
                            update_summary_c();
                            if announce_loaded {
                                a11y::announce_polite(
                                    &status_label_c,
                                    &format!(
                                        "{folder_title}, {count} item{}",
                                        if count == 1 { "" } else { "s" }
                                    ),
                                );
                            }
                        }
                        Err(e) => {
                            state_c.borrow_mut().items.clear();
                            let msg = e.to_string();
                            error_label_c.set_text(&msg);
                            error_label_c.set_visible(true);
                            status_label_c.set_text(&msg);
                            a11y::announce_assertive(&error_label_c, &msg);
                        }
                    }
                },
            );
        })
    };
    *refresh_dir.borrow_mut() = Some(do_refresh.clone());

    let navigate_to = {
        let state = state.clone();
        let search_entry = search_entry.clone();
        let do_refresh = do_refresh.clone();
        let announce_status = announce_status.clone();
        Rc::new(move |dest: PathBuf| {
            if !dest.is_dir() {
                announce_status(&format!("Folder does not exist: {}", dest.display()), true);
                return;
            }
            {
                let mut st = state.borrow_mut();
                if st.in_trash || st.current_dir != dest {
                    let prev = HistoryEntry {
                        path: st.current_dir.clone(),
                        is_trash: st.in_trash,
                    };
                    st.back_stack.push(prev);
                    st.forward_stack.clear();
                    st.in_trash = false;
                    st.current_dir = dest;
                }
                st.filter.clear();
            }
            search_entry.set_text("");
            do_refresh(true, None);
        })
    };

    let navigate_to_trash = {
        let state = state.clone();
        let search_entry = search_entry.clone();
        let do_refresh = do_refresh.clone();
        Rc::new(move || {
            {
                let mut st = state.borrow_mut();
                if !st.in_trash {
                    let prev = HistoryEntry {
                        path: st.current_dir.clone(),
                        is_trash: false,
                    };
                    st.back_stack.push(prev);
                    st.forward_stack.clear();
                    st.in_trash = true;
                }
                st.filter.clear();
            }
            search_entry.set_text("");
            do_refresh(true, None);
        })
    };

    let selected_paths = {
        let file_list = file_list.clone();
        let state = state.clone();
        Rc::new(move || -> Vec<PathBuf> {
            let st = state.borrow();
            file_list
                .selected_rows()
                .into_iter()
                .filter_map(|r| st.items.get(r.index() as usize).map(|i| i.path.clone()))
                .collect()
        })
    };

    let do_restore_trash = {
        let state = state.clone();
        let file_list = file_list.clone();
        let do_refresh = do_refresh.clone();
        let announce_status = announce_status.clone();
        Rc::new(move || {
            let entries: Vec<TrashEntry> = {
                let st = state.borrow();
                file_list
                    .selected_rows()
                    .into_iter()
                    .filter_map(|r| st.trash_items.get(r.index() as usize).cloned())
                    .collect()
            };
            if entries.is_empty() {
                announce_status("Select an item in Recycle Bin to restore.", true);
                return;
            }
            let do_r = do_refresh.clone();
            let an = announce_status.clone();
            ui::spawn_bg(
                move || {
                    for e in &entries {
                        fs_ops::restore_trash_entry(e)?;
                    }
                    Ok::<usize, AppError>(entries.len())
                },
                move |res| match res {
                    Ok(n) => {
                        do_r(true, None);
                        an(&format!("Restored {n} item(s) from Recycle Bin."), false);
                    }
                    Err(e) => an(&e.to_string(), true),
                },
            );
        })
    };

    let do_empty_trash = {
        let window = window.clone();
        let do_refresh = do_refresh.clone();
        let announce_status = announce_status.clone();
        Rc::new(move || {
            let do_r = do_refresh.clone();
            let an = announce_status.clone();
            show_confirm_dialog(
                &window,
                "Empty Recycle Bin",
                "Permanently delete all items in the Recycle Bin? This cannot be undone.",
                "Empty Recycle Bin",
                true,
                move || {
                    let do_r2 = do_r.clone();
                    let an2 = an.clone();
                    ui::spawn_bg(fs_ops::empty_trash, move |res| match res {
                        Ok(n) => {
                            do_r2(true, None);
                            an2(&format!("Emptied Recycle Bin ({n} item(s) removed)."), false);
                        }
                        Err(e) => an2(&e.to_string(), true),
                    });
                },
            );
        })
    };

    let do_view_archive = {
        let window = window.clone();
        let selected_paths = selected_paths.clone();
        let announce_status = announce_status.clone();
        Rc::new(move || {
            let Some(arch) = selected_paths().first().cloned() else {
                return;
            };
            let win_c = window.clone();
            let an = announce_status.clone();
            let title = format!(
                "Archive Contents — {}",
                arch.file_name().unwrap_or_default().to_string_lossy()
            );
            ui::spawn_bg(
                move || archive::list_archive_contents(&arch, 500),
                move |res| match res {
                    Ok(entries) => {
                        let body = if entries.is_empty() {
                            "Archive is empty.".to_string()
                        } else {
                            entries.join("\n")
                        };
                        show_scrollable_list_dialog(&win_c, &title, &entries, &body);
                    }
                    Err(e) => an(&e.to_string(), true),
                },
            );
        })
    };

    let do_open_with = {
        let window = window.clone();
        let selected_paths = selected_paths.clone();
        let announce_status = announce_status.clone();
        Rc::new(move || {
            let Some(target) = selected_paths().first().cloned() else {
                announce_status("Select a file first.", true);
                return;
            };
            show_open_with_dialog(&window, target, announce_status.clone());
        })
    };

    let do_find_recursive = {
        let window = window.clone();
        let state = state.clone();
        let navigate_to = navigate_to.clone();
        let do_refresh = do_refresh.clone();
        Rc::new(move || {
            let root_dir = state.borrow().current_dir.clone();
            show_recursive_search_dialog(&window, root_dir, navigate_to.clone(), do_refresh.clone());
        })
    };

    // --- Reusable operations ---
    let open_selected = {
        let state = state.clone();
        let selected_paths = selected_paths.clone();
        let navigate_to = navigate_to.clone();
        let do_restore_trash = do_restore_trash.clone();
        let announce_status = announce_status.clone();
        Rc::new(move || {
            if state.borrow().in_trash {
                do_restore_trash();
                return;
            }
            let paths = selected_paths();
            let Some(first) = paths.first() else {
                return;
            };
            if first.is_dir() {
                navigate_to(first.clone());
            } else if let Err(e) = fs_ops::open_with_default_app(first) {
                announce_status(&e.to_string(), true);
            } else {
                announce_status(
                    &format!(
                        "Opening {}",
                        first.file_name().unwrap_or_default().to_string_lossy()
                    ),
                    false,
                );
            }
        })
    };

    let go_back = {
        let state = state.clone();
        let do_refresh = do_refresh.clone();
        Rc::new(move || {
            let changed = {
                let mut st = state.borrow_mut();
                if let Some(prev) = st.back_stack.pop() {
                    let cur = HistoryEntry {
                        path: st.current_dir.clone(),
                        is_trash: st.in_trash,
                    };
                    st.forward_stack.push(cur);
                    st.current_dir = prev.path;
                    st.in_trash = prev.is_trash;
                    true
                } else {
                    false
                }
            };
            if changed {
                do_refresh(true, None);
            }
        })
    };

    let go_forward = {
        let state = state.clone();
        let do_refresh = do_refresh.clone();
        Rc::new(move || {
            let changed = {
                let mut st = state.borrow_mut();
                if let Some(next) = st.forward_stack.pop() {
                    let cur = HistoryEntry {
                        path: st.current_dir.clone(),
                        is_trash: st.in_trash,
                    };
                    st.back_stack.push(cur);
                    st.current_dir = next.path;
                    st.in_trash = next.is_trash;
                    true
                } else {
                    false
                }
            };
            if changed {
                do_refresh(true, None);
            }
        })
    };

    let go_up = {
        let state = state.clone();
        let navigate_to = navigate_to.clone();
        Rc::new(move || {
            let (in_trash, parent) = {
                let st = state.borrow();
                (st.in_trash, st.current_dir.parent().map(Path::to_path_buf))
            };
            if in_trash {
                return;
            }
            if let Some(p) = parent {
                navigate_to(p);
            }
        })
    };

    let do_copy_cut = {
        let selected_paths = selected_paths.clone();
        let state = state.clone();
        let update_status_summary = update_status_summary.clone();
        let announce_status = announce_status.clone();
        Rc::new(move |mode: ClipboardMode| {
            let paths = selected_paths();
            if paths.is_empty() {
                announce_status("Select one or more items first.", true);
                return;
            }
            let count = paths.len();
            state.borrow_mut().clipboard = Some(ClipboardState { mode, paths });
            update_status_summary();
            let verb = if mode == ClipboardMode::Copy {
                "Copied"
            } else {
                "Cut"
            };
            announce_status(
                &format!(
                    "{verb} {count} item{} to clipboard.",
                    if count == 1 { "" } else { "s" }
                ),
                false,
            );
        })
    };

    let do_paste = {
        let state = state.clone();
        let do_refresh = do_refresh.clone();
        let announce_status = announce_status.clone();
        Rc::new(move || {
            let (in_trash, clip, dest) = {
                let st = state.borrow();
                (st.in_trash, st.clipboard.clone(), st.current_dir.clone())
            };
            if in_trash {
                announce_status("Cannot paste inside Recycle Bin. Open a folder first.", true);
                return;
            }
            let Some(clip) = clip.filter(|c| !c.paths.is_empty()) else {
                announce_status("Clipboard is empty.", true);
                return;
            };
            let is_cut = clip.mode == ClipboardMode::Cut;
            let verb = if is_cut { "Moving" } else { "Copying" };
            announce_status(&format!("{verb} {} item(s)...", clip.paths.len()), false);

            let state_c = state.clone();
            let do_refresh_c = do_refresh.clone();
            let announce_c = announce_status.clone();
            ui::spawn_bg(
                move || fs_ops::paste_items(&clip.paths, &dest, is_cut),
                move |res| match res {
                    Ok(pasted) => {
                        if is_cut {
                            state_c.borrow_mut().clipboard = None;
                        }
                        let focus = pasted.first().cloned();
                        do_refresh_c(false, focus);
                        announce_c(
                            &format!(
                                "Pasted {} item{}.",
                                pasted.len(),
                                if pasted.len() == 1 { "" } else { "s" }
                            ),
                            false,
                        );
                    }
                    Err(e) => announce_c(&e.to_string(), true),
                },
            );
        })
    };

    let do_trash = {
        let selected_paths = selected_paths.clone();
        let do_refresh = do_refresh.clone();
        let announce_status = announce_status.clone();
        Rc::new(move || {
            let paths = selected_paths();
            if paths.is_empty() {
                announce_status("Select an item to move to Recycle Bin.", true);
                return;
            }
            announce_status(&format!("Moving {} item(s) to Recycle Bin...", paths.len()), false);
            let do_refresh_c = do_refresh.clone();
            let announce_c = announce_status.clone();
            ui::spawn_bg(
                move || fs_ops::move_to_trash(&paths),
                move |res| match res {
                    Ok(n) => {
                        do_refresh_c(false, None);
                        announce_c(
                            &format!(
                                "Moved {n} item{} to Recycle Bin.",
                                if n == 1 { "" } else { "s" }
                            ),
                            false,
                        );
                    }
                    Err(e) => announce_c(&e.to_string(), true),
                },
            );
        })
    };

    let do_perm_delete = {
        let window = window.clone();
        let state = state.clone();
        let file_list = file_list.clone();
        let selected_paths = selected_paths.clone();
        let do_refresh = do_refresh.clone();
        let announce_status = announce_status.clone();
        Rc::new(move || {
            if state.borrow().in_trash {
                let entries: Vec<TrashEntry> = {
                    let st = state.borrow();
                    file_list
                        .selected_rows()
                        .into_iter()
                        .filter_map(|r| st.trash_items.get(r.index() as usize).cloned())
                        .collect()
                };
                if entries.is_empty() {
                    announce_status("Select an item in Recycle Bin to delete permanently.", true);
                    return;
                }
                let summary = if entries.len() == 1 {
                    format!(
                        "Permanently delete '{}' from Recycle Bin? This cannot be undone.",
                        entries[0].name
                    )
                } else {
                    format!(
                        "Permanently delete {} items from Recycle Bin? This cannot be undone.",
                        entries.len()
                    )
                };
                let do_refresh_c = do_refresh.clone();
                let announce_c = announce_status.clone();
                show_confirm_dialog(&window, "Delete Permanently", &summary, "Delete", true, move || {
                    let entries = entries.clone();
                    let do_refresh_d = do_refresh_c.clone();
                    let announce_d = announce_c.clone();
                    ui::spawn_bg(
                        move || {
                            for e in &entries {
                                fs_ops::delete_trash_entry(e)?;
                            }
                            Ok::<usize, AppError>(entries.len())
                        },
                        move |res| match res {
                            Ok(n) => {
                                do_refresh_d(false, None);
                                announce_d(&format!("Permanently deleted {n} item(s) from Recycle Bin."), false);
                            }
                            Err(e) => announce_d(&e.to_string(), true),
                        },
                    );
                });
                return;
            }
            let paths = selected_paths();
            if paths.is_empty() {
                announce_status("Select an item to delete permanently.", true);
                return;
            }
            let summary = if paths.len() == 1 {
                format!(
                    "Permanently delete '{}' ? This cannot be undone.",
                    paths[0].file_name().unwrap_or_default().to_string_lossy()
                )
            } else {
                format!(
                    "Permanently delete {} selected items? This cannot be undone.",
                    paths.len()
                )
            };
            let do_refresh_c = do_refresh.clone();
            let announce_c = announce_status.clone();
            show_confirm_dialog(&window, "Delete Permanently", &summary, "Delete", true, move || {
                let paths = paths.clone();
                let do_refresh_d = do_refresh_c.clone();
                let announce_d = announce_c.clone();
                ui::spawn_bg(
                    move || fs_ops::delete_permanently(&paths),
                    move |res| match res {
                        Ok(n) => {
                            do_refresh_d(false, None);
                            announce_d(&format!("Permanently deleted {n} item(s)."), false);
                        }
                        Err(e) => announce_d(&e.to_string(), true),
                    },
                );
            });
        })
    };

    let do_new_folder = {
        let window = window.clone();
        let state = state.clone();
        let do_refresh = do_refresh.clone();
        let announce_status = announce_status.clone();
        Rc::new(move || {
            let (in_trash, parent) = {
                let st = state.borrow();
                (st.in_trash, st.current_dir.clone())
            };
            if in_trash {
                announce_status("Cannot create folders inside Recycle Bin.", true);
                return;
            }
            let default_name = fs_ops::default_new_folder_name(&parent);
            let do_refresh_c = do_refresh.clone();
            let announce_c = announce_status.clone();
            show_text_prompt(
                &window,
                "New Folder",
                "Enter folder name:",
                &default_name,
                "Create",
                move |name| match fs_ops::create_folder(&parent, &name) {
                    Ok(created) => {
                        do_refresh_c(false, Some(created));
                        announce_c(&format!("Created folder '{name}'."), false);
                    }
                    Err(e) => announce_c(&e.to_string(), true),
                },
            );
        })
    };

    let do_new_text = {
        let window = window.clone();
        let state = state.clone();
        let do_refresh = do_refresh.clone();
        let announce_status = announce_status.clone();
        Rc::new(move || {
            let (in_trash, parent) = {
                let st = state.borrow();
                (st.in_trash, st.current_dir.clone())
            };
            if in_trash {
                announce_status("Cannot create files inside Recycle Bin.", true);
                return;
            }
            let default_name = fs_ops::default_new_text_name(&parent);
            let do_refresh_c = do_refresh.clone();
            let announce_c = announce_status.clone();
            show_text_prompt(
                &window,
                "New Text Document",
                "Enter file name:",
                &default_name,
                "Create",
                move |name| match fs_ops::create_text_file(&parent, &name) {
                    Ok(created) => {
                        do_refresh_c(false, Some(created));
                        announce_c(&format!("Created '{name}'."), false);
                    }
                    Err(e) => announce_c(&e.to_string(), true),
                },
            );
        })
    };

    let do_rename = {
        let window = window.clone();
        let state = state.clone();
        let selected_paths = selected_paths.clone();
        let do_refresh = do_refresh.clone();
        let announce_status = announce_status.clone();
        Rc::new(move || {
            if state.borrow().in_trash {
                announce_status("Cannot rename items inside Recycle Bin. Restore first.", true);
                return;
            }
            let paths = selected_paths();
            let Some(target) = paths.first().cloned() else {
                announce_status("Select an item to rename.", true);
                return;
            };
            let current_name = target
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default();
            let do_refresh_c = do_refresh.clone();
            let announce_c = announce_status.clone();
            show_text_prompt(
                &window,
                "Rename",
                "Enter new name:",
                &current_name,
                "Rename",
                move |new_name| match fs_ops::rename_item(&target, &new_name) {
                    Ok(renamed) => {
                        do_refresh_c(false, Some(renamed));
                        announce_c(&format!("Renamed to '{new_name}'."), false);
                    }
                    Err(e) => announce_c(&e.to_string(), true),
                },
            );
        })
    };

    let do_properties = {
        let window = window.clone();
        let selected_paths = selected_paths.clone();
        let state = state.clone();
        let announce_status = announce_status.clone();
        Rc::new(move || {
            let target = selected_paths()
                .first()
                .cloned()
                .unwrap_or_else(|| state.borrow().current_dir.clone());
            let win_c = window.clone();
            let announce_c = announce_status.clone();
            ui::spawn_bg(
                move || fs_ops::properties_summary(&target),
                move |res| match res {
                    Ok(text) => show_info_dialog(&win_c, "Properties", &text),
                    Err(e) => announce_c(&e.to_string(), true),
                },
            );
        })
    };

    let do_compress = {
        let window = window.clone();
        let selected_paths = selected_paths.clone();
        let state = state.clone();
        let do_refresh = do_refresh.clone();
        let announce_status = announce_status.clone();
        Rc::new(move |format: ArchiveFormat| {
            let paths = selected_paths();
            if paths.is_empty() {
                announce_status("Select one or more items to compress.", true);
                return;
            }
            let parent = state.borrow().current_dir.clone();
            let suggested = archive::suggest_archive_path(&parent, &paths, format);
            let default_name = suggested
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| format!("Archive{}", format.extension()));
            let do_refresh_c = do_refresh.clone();
            let announce_c = announce_status.clone();
            show_text_prompt(
                &window,
                &format!("Compress to {}", format.display_name()),
                &format!("Archive name ({}):", format.extension()),
                &default_name,
                "Compress",
                move |raw_name| {
                    let clean_name = match fs_ops::validate_single_name(&raw_name) {
                        Ok(n) => {
                            if n.to_ascii_lowercase().ends_with(format.extension()) {
                                n
                            } else {
                                format!("{n}{}", format.extension())
                            }
                        }
                        Err(e) => {
                            announce_c(&e.to_string(), true);
                            return;
                        }
                    };
                    let out_path = parent.join(&clean_name);
                    announce_c(&format!("Creating '{clean_name}'..."), false);
                    let paths_c = paths.clone();
                    let do_refresh_d = do_refresh_c.clone();
                    let announce_d = announce_c.clone();
                    ui::spawn_bg(
                        move || archive::compress_items(&parent, &paths_c, format, &out_path),
                        move |res| match res {
                            Ok(created) => {
                                let name = created
                                    .file_name()
                                    .unwrap_or_default()
                                    .to_string_lossy()
                                    .to_string();
                                do_refresh_d(false, Some(created));
                                announce_d(&format!("Created archive '{name}'."), false);
                            }
                            Err(e) => announce_d(&e.to_string(), true),
                        },
                    );
                },
            );
        })
    };

    let do_extract = {
        let window = window.clone();
        let selected_paths = selected_paths.clone();
        let state = state.clone();
        let do_refresh = do_refresh.clone();
        let announce_status = announce_status.clone();
        Rc::new(move |into_subfolder: bool| {
            let paths = selected_paths();
            let Some(arch) = paths.first().cloned() else {
                announce_status("Select an archive to extract.", true);
                return;
            };
            if !archive::is_supported_archive(&arch) {
                announce_status("Selected file is not a supported archive.", true);
                return;
            }
            let parent = state.borrow().current_dir.clone();
            let dest = if into_subfolder {
                let stem = archive::archive_stem(&arch);
                let unique = fs_ops::unique_entry_name(&parent, &stem, "");
                parent.join(unique)
            } else {
                parent
            };

            run_extract_with_password_retry(
                window.clone(),
                arch,
                dest,
                None,
                do_refresh.clone(),
                announce_status.clone(),
            );
        })
    };

    let do_open_terminal = {
        let selected_paths = selected_paths.clone();
        let state = state.clone();
        let announce_status = announce_status.clone();
        Rc::new(move || {
            let dir = selected_paths()
                .first()
                .filter(|p| p.is_dir())
                .cloned()
                .unwrap_or_else(|| state.borrow().current_dir.clone());
            if let Err(e) = fs_ops::open_terminal_here(&dir) {
                announce_status(&e.to_string(), true);
            }
        })
    };

    let do_open_engrampa = {
        let selected_paths = selected_paths.clone();
        let announce_status = announce_status.clone();
        Rc::new(move || {
            if let Some(p) = selected_paths().first()
                && let Err(e) = fs_ops::open_in_engrampa(p)
            {
                announce_status(&e.to_string(), true);
            }
        })
    };

    let do_toggle_hidden = {
        let state = state.clone();
        let do_refresh = do_refresh.clone();
        let announce_status = announce_status.clone();
        Rc::new(move || {
            let now_hidden = {
                let mut st = state.borrow_mut();
                st.show_hidden = !st.show_hidden;
                st.show_hidden
            };
            do_refresh(false, None);
            announce_status(
                if now_hidden {
                    "Hidden files shown."
                } else {
                    "Hidden files hidden."
                },
                false,
            );
        })
    };

    let do_sort = {
        let state = state.clone();
        let do_refresh = do_refresh.clone();
        let announce_status = announce_status.clone();
        Rc::new(move |col: SortColumn| {
            let (order, name) = {
                let mut st = state.borrow_mut();
                if st.sort_col == col {
                    st.sort_order = match st.sort_order {
                        SortOrder::Asc => SortOrder::Desc,
                        SortOrder::Desc => SortOrder::Asc,
                    };
                } else {
                    st.sort_col = col;
                    st.sort_order = SortOrder::Asc;
                }
                let label = match col {
                    SortColumn::Name => "Name",
                    SortColumn::Modified => "Date Modified",
                    SortColumn::Type => "Type",
                    SortColumn::Size => "Size",
                };
                let ord = if st.sort_order == SortOrder::Asc {
                    "ascending"
                } else {
                    "descending"
                };
                (ord, label)
            };
            do_refresh(false, None);
            announce_status(&format!("Sorted by {name} ({order})."), false);
        })
    };

    // --- Register window GActions for menu bar & context menu ---
    let add_action = |name: &str, f: Rc<dyn Fn()>| {
        let act = SimpleAction::new(name, None);
        act.connect_activate(move |_, _| f());
        window.add_action(&act);
    };
    add_action("open", open_selected.clone());
    add_action("open-with", do_open_with.clone());
    add_action("find-subfolders", do_find_recursive.clone());
    add_action("view-archive", do_view_archive.clone());
    add_action("restore-trash", do_restore_trash.clone());
    add_action("empty-trash", do_empty_trash.clone());
    add_action("new-folder", do_new_folder.clone());
    add_action("new-text", do_new_text.clone());
    add_action("rename", do_rename.clone());
    add_action("trash", do_trash.clone());
    add_action("delete-perm", do_perm_delete.clone());
    add_action("properties", do_properties.clone());
    add_action("terminal", do_open_terminal.clone());
    add_action("open-engrampa", do_open_engrampa.clone());
    add_action("extract-all", {
        let f = do_extract.clone();
        Rc::new(move || f(true))
    });
    add_action("extract-here", {
        let f = do_extract.clone();
        Rc::new(move || f(false))
    });
    add_action("compress-zip", {
        let f = do_compress.clone();
        Rc::new(move || f(ArchiveFormat::Zip))
    });
    add_action("compress-7z", {
        let f = do_compress.clone();
        Rc::new(move || f(ArchiveFormat::SevenZ))
    });
    add_action("compress-targz", {
        let f = do_compress.clone();
        Rc::new(move || f(ArchiveFormat::TarGz))
    });
    add_action("cut", {
        let f = do_copy_cut.clone();
        Rc::new(move || f(ClipboardMode::Cut))
    });
    add_action("copy", {
        let f = do_copy_cut.clone();
        Rc::new(move || f(ClipboardMode::Copy))
    });
    add_action("paste", do_paste.clone());
    add_action("select-all", {
        let fl = file_list.clone();
        let upd = update_status_summary.clone();
        Rc::new(move || {
            fl.select_all();
            upd();
        })
    });
    add_action("refresh", {
        let r = do_refresh.clone();
        Rc::new(move || r(true, None))
    });
    add_action("toggle-hidden", do_toggle_hidden.clone());
    add_action("sort-name", {
        let s = do_sort.clone();
        Rc::new(move || s(SortColumn::Name))
    });
    add_action("sort-modified", {
        let s = do_sort.clone();
        Rc::new(move || s(SortColumn::Modified))
    });
    add_action("sort-type", {
        let s = do_sort.clone();
        Rc::new(move || s(SortColumn::Type))
    });
    add_action("sort-size", {
        let s = do_sort.clone();
        Rc::new(move || s(SortColumn::Size))
    });
    add_action("shortcuts-help", {
        let win = window.clone();
        Rc::new(move || {
            show_info_dialog(
                &win,
                "MintShell Files Keyboard Shortcuts",
                "Enter: Open folder or file\n\
                 Shift+F10 or Menu key: Context menu\n\
                 Backspace or Alt+Up: Parent folder\n\
                 Alt+Left / Alt+Right: Back / Forward\n\
                 Alt+D or Ctrl+L: Focus Address Bar\n\
                 Ctrl+F: Filter current folder\n\
                 F5: Refresh\n\
                 F2: Rename\n\
                 Delete: Move to Recycle Bin\n\
                 Shift+Delete: Delete permanently\n\
                 Ctrl+C / Ctrl+X / Ctrl+V: Copy / Cut / Paste\n\
                 Ctrl+A: Select all\n\
                 Ctrl+Shift+N: New folder\n\
                 Ctrl+H: Show or hide hidden files\n\
                 Alt+Enter: Properties\n\
                 F10: Focus menu bar\n\
                 Ctrl+Q: Exit MintShell Files",
            );
        })
    });
    add_action("exit", {
        let win_weak = window.downgrade();
        Rc::new(move || {
            if let Some(w) = win_weak.upgrade() {
                w.close();
            }
        })
    });

    // Context menu helper.
    let show_context_menu = {
        let file_list = file_list.clone();
        let state = state.clone();
        let selected_paths = selected_paths.clone();
        Rc::new(move |rect: Option<Rectangle>| {
            if let Some(old) = state.borrow_mut().active_popover.take() {
                old.unparent();
            }
            let paths = selected_paths();
            let in_trash = state.borrow().in_trash;
            let has_selection = if in_trash {
                file_list.selected_rows().first().is_some()
            } else {
                !paths.is_empty()
            };
            let has_archive = !in_trash && paths.len() == 1 && archive::is_supported_archive(&paths[0]);
            let has_clip = state
                .borrow()
                .clipboard
                .as_ref()
                .map(|c| !c.paths.is_empty())
                .unwrap_or(false);

            let model = build_context_menu_model(in_trash, has_selection, has_archive, has_clip);
            let popover = PopoverMenu::from_model(Some(&model));
            popover.set_parent(&file_list);
            popover.set_has_arrow(false);
            if let Some(r) = rect {
                popover.set_pointing_to(Some(&r));
            }
            state.borrow_mut().active_popover = Some(popover.clone());
            popover.popup();
        })
    };

    // Wire toolbar & sidebar signals.
    {
        let gb = go_back.clone();
        back_btn.connect_clicked(move |_| gb());
    }
    {
        let gf = go_forward.clone();
        forward_btn.connect_clicked(move |_| gf());
    }
    {
        let gu = go_up.clone();
        up_btn.connect_clicked(move |_| gu());
    }
    {
        let dr = do_refresh.clone();
        refresh_btn.connect_clicked(move |_| dr(true, None));
    }
    {
        let nav = navigate_to.clone();
        addr_entry.connect_activate(move |e| {
            let expanded = expand_tilde(e.text().trim());
            nav(PathBuf::from(expanded));
        });
    }
    {
        let state = state.clone();
        let dr = do_refresh.clone();
        search_entry.connect_search_changed(move |e| {
            state.borrow_mut().filter = e.text().to_string();
            dr(false, None);
        });
    }
    {
        let key_ctrl = EventControllerKey::new();
        let fl = file_list.clone();
        let se = search_entry.clone();
        key_ctrl.connect_key_pressed(move |_, key, _, _| {
            if key == Key::Escape {
                se.set_text("");
                fl.grab_focus();
                return Propagation::Stop;
            }
            Propagation::Proceed
        });
        search_entry.add_controller(key_ctrl);
    }
    {
        let state = state.clone();
        let nav = navigate_to.clone();
        let nav_trash = navigate_to_trash.clone();
        sidebar_list.connect_row_activated(move |_, row| {
            let entry = state
                .borrow()
                .sidebar
                .get(row.index() as usize)
                .cloned();
            if let Some(p) = entry {
                if p.is_trash {
                    nav_trash();
                } else {
                    nav(p.path);
                }
            }
        });
    }
    {
        let os = open_selected.clone();
        file_list.connect_row_activated(move |_, _| os());
    }
    {
        let upd = update_status_summary.clone();
        file_list.connect_selected_rows_changed(move |_| upd());
    }

    // Right-click context menu.
    {
        let gesture = GestureClick::new();
        gesture.set_button(3);
        let show_ctx = show_context_menu.clone();
        let file_list_c = file_list.clone();
        gesture.connect_pressed(move |_, _, x, y| {
            if let Some(row) = file_list_c.row_at_y(y as i32) {
                file_list_c.unselect_all();
                file_list_c.select_row(Some(&row));
            }
            show_ctx(Some(Rectangle::new(x as i32, y as i32, 1, 1)));
        });
        file_list.add_controller(gesture);
    }

    // Keep both lists as single Tab stops: Up/Down navigate items, Tab leaves the list.
    {
        let se = search_entry.clone();
        let fl = file_list.clone();
        ui::attach_listbox_single_tab_stop(
            &sidebar_list,
            move || {
                se.grab_focus();
            },
            move || {
                ui::focus_list_active_row(&fl);
            },
        );
    }
    {
        let sl = sidebar_list.clone();
        let bb = back_btn.clone();
        let fb = forward_btn.clone();
        let ub = up_btn.clone();
        let rb = refresh_btn.clone();
        let ae = addr_entry.clone();
        ui::attach_listbox_single_tab_stop(
            &file_list,
            move || {
                ui::focus_list_active_row(&sl);
            },
            move || {
                let candidates: Vec<gtk4::Widget> = vec![
                    bb.clone().upcast(),
                    fb.clone().upcast(),
                    ub.clone().upcast(),
                    rb.clone().upcast(),
                    ae.clone().upcast(),
                ];
                ui::focus_first_sensitive(&candidates);
            },
        );
    }

    // First-letter type-ahead jump inside file list (Windows Explorer style).
    let typeahead_buf = Rc::new(RefCell::new(String::new()));
    let typeahead_ts = Rc::new(Cell::new(std::time::Instant::now()));

    // File list specific keys (Enter, Backspace, Delete, Shift+Delete, F2, Shift+F10, Menu, type-ahead).
    {
        let key_ctrl = EventControllerKey::new();
        let os = open_selected.clone();
        let gu = go_up.clone();
        let tr = do_trash.clone();
        let pd = do_perm_delete.clone();
        let rn = do_rename.clone();
        let pr = do_properties.clone();
        let show_ctx = show_context_menu.clone();
        let state_ta = state.clone();
        let fl_ta = file_list.clone();
        let buf_ta = typeahead_buf.clone();
        let ts_ta = typeahead_ts.clone();
        key_ctrl.connect_key_pressed(move |_, key, _, mods| {
            let shift = mods.contains(ModifierType::SHIFT_MASK);
            let alt = mods.contains(ModifierType::ALT_MASK);
            let ctrl = mods.contains(ModifierType::CONTROL_MASK);
            match key {
                Key::Return | Key::KP_Enter if alt => {
                    pr();
                    Propagation::Stop
                }
                Key::Return | Key::KP_Enter => {
                    os();
                    Propagation::Stop
                }
                Key::BackSpace => {
                    gu();
                    Propagation::Stop
                }
                Key::Delete if shift => {
                    pd();
                    Propagation::Stop
                }
                Key::Delete => {
                    if state_ta.borrow().in_trash {
                        pd();
                    } else {
                        tr();
                    }
                    Propagation::Stop
                }
                Key::F2 => {
                    rn();
                    Propagation::Stop
                }
                Key::Menu => {
                    show_ctx(None);
                    Propagation::Stop
                }
                Key::F10 if shift => {
                    show_ctx(None);
                    Propagation::Stop
                }
                other if !ctrl && !alt => {
                    if let Some(ch) = other.to_unicode()
                        && ch.is_alphanumeric()
                    {
                        let now = std::time::Instant::now();
                        let mut buf = buf_ta.borrow_mut();
                        if now.duration_since(ts_ta.get()).as_millis() > 800 {
                            buf.clear();
                        }
                        ts_ta.set(now);
                        buf.push(ch.to_ascii_lowercase());
                        let prefix = buf.clone();
                        drop(buf);

                        let st = state_ta.borrow();
                        let names: Vec<String> = if st.in_trash {
                            st.trash_items.iter().map(|t| t.name.to_ascii_lowercase()).collect()
                        } else {
                            st.items.iter().map(|i| i.name.to_ascii_lowercase()).collect()
                        };
                        drop(st);

                        if !names.is_empty() {
                            let cur = fl_ta.selected_row().map(|r| r.index() as usize).unwrap_or(0);
                            let start = if prefix.len() == 1 {
                                (cur + 1) % names.len()
                            } else {
                                cur
                            };
                            let found = (0..names.len())
                                .map(|off| (start + off) % names.len())
                                .find(|&idx| names[idx].starts_with(&prefix));
                            if let Some(idx) = found
                                && let Some(row) = fl_ta.row_at_index(idx as i32)
                            {
                                fl_ta.unselect_all();
                                fl_ta.select_row(Some(&row));
                                row.grab_focus();
                                return Propagation::Stop;
                            }
                        }
                    }
                    Propagation::Proceed
                }
                _ => Propagation::Proceed,
            }
        });
        file_list.add_controller(key_ctrl);
    }

    // Window-wide Windows Explorer shortcuts.
    {
        let key_ctrl = EventControllerKey::new();
        let gb = go_back.clone();
        let gf = go_forward.clone();
        let gu = go_up.clone();
        let dr = do_refresh.clone();
        let cp = do_copy_cut.clone();
        let ps = do_paste.clone();
        let nf = do_new_folder.clone();
        let th = do_toggle_hidden.clone();
        let addr = addr_entry.clone();
        let search = search_entry.clone();
        let fl = file_list.clone();
        let upd = update_status_summary.clone();
        let win_weak = window.downgrade();

        key_ctrl.connect_key_pressed(move |_, key, _, mods| {
            let ctrl = mods.contains(ModifierType::CONTROL_MASK);
            let shift = mods.contains(ModifierType::SHIFT_MASK);
            let alt = mods.contains(ModifierType::ALT_MASK);

            if key == Key::F5 {
                dr(true, None);
                return Propagation::Stop;
            }
            if alt && key == Key::Left {
                gb();
                return Propagation::Stop;
            }
            if alt && key == Key::Right {
                gf();
                return Propagation::Stop;
            }
            if alt && key == Key::Up {
                gu();
                return Propagation::Stop;
            }
            if (alt && matches!(key, Key::d | Key::D)) || (ctrl && matches!(key, Key::l | Key::L)) {
                addr.grab_focus();
                addr.select_region(0, -1);
                return Propagation::Stop;
            }
            if ctrl && shift && matches!(key, Key::f | Key::F) {
                if let Some(w) = win_weak.upgrade()
                    && let Some(act) = w.lookup_action("find-subfolders")
                {
                    act.activate(None);
                }
                return Propagation::Stop;
            }
            if ctrl && matches!(key, Key::f | Key::F) {
                search.grab_focus();
                return Propagation::Stop;
            }
            if ctrl && shift && matches!(key, Key::n | Key::N) {
                nf();
                return Propagation::Stop;
            }
            if ctrl && matches!(key, Key::h | Key::H) {
                th();
                return Propagation::Stop;
            }
            if ctrl && matches!(key, Key::q | Key::Q) {
                if let Some(w) = win_weak.upgrade() {
                    w.close();
                }
                return Propagation::Stop;
            }
            // Only intercept clipboard/select-all when the file list has focus,
            // so typing inside the Address bar or Search box keeps native editing.
            if fl.has_focus() || fl.focus_child().is_some() {
                if ctrl && matches!(key, Key::c | Key::C) {
                    cp(ClipboardMode::Copy);
                    return Propagation::Stop;
                }
                if ctrl && matches!(key, Key::x | Key::X) {
                    cp(ClipboardMode::Cut);
                    return Propagation::Stop;
                }
                if ctrl && matches!(key, Key::v | Key::V) {
                    ps();
                    return Propagation::Stop;
                }
                if ctrl && matches!(key, Key::a | Key::A) {
                    fl.select_all();
                    upd();
                    return Propagation::Stop;
                }
            }
            Propagation::Proceed
        });
        window.add_controller(key_ctrl);
    }

    window.present();
    file_list.grab_focus();
    do_refresh(true, None);
}

fn build_menubar_model() -> Menu {
    let bar = Menu::new();

    let file_menu = Menu::new();
    file_menu.append(Some("New Folder (Ctrl+Shift+N)"), Some("win.new-folder"));
    file_menu.append(Some("New Text Document"), Some("win.new-text"));
    file_menu.append(Some("Open (Enter)"), Some("win.open"));
    file_menu.append(Some("Open With..."), Some("win.open-with"));
    file_menu.append(Some("Find in Subfolders (Ctrl+Shift+F)"), Some("win.find-subfolders"));
    file_menu.append(Some("Open Terminal Here"), Some("win.terminal"));
    let arch_sub = Menu::new();
    arch_sub.append(Some("View Archive Contents"), Some("win.view-archive"));
    arch_sub.append(Some("Compress to ZIP"), Some("win.compress-zip"));
    arch_sub.append(Some("Compress to 7z"), Some("win.compress-7z"));
    arch_sub.append(Some("Compress to tar.gz"), Some("win.compress-targz"));
    arch_sub.append(Some("Extract All..."), Some("win.extract-all"));
    arch_sub.append(Some("Extract Here"), Some("win.extract-here"));
    file_menu.append_submenu(Some("Archive"), &arch_sub);
    file_menu.append(Some("Rename (F2)"), Some("win.rename"));
    file_menu.append(Some("Move to Recycle Bin (Delete)"), Some("win.trash"));
    file_menu.append(Some("Empty Recycle Bin..."), Some("win.empty-trash"));
    file_menu.append(Some("Properties (Alt+Enter)"), Some("win.properties"));
    file_menu.append(Some("Exit (Ctrl+Q)"), Some("win.exit"));
    bar.append_submenu(Some("_File"), &file_menu);

    let edit_menu = Menu::new();
    edit_menu.append(Some("Cut (Ctrl+X)"), Some("win.cut"));
    edit_menu.append(Some("Copy (Ctrl+C)"), Some("win.copy"));
    edit_menu.append(Some("Paste (Ctrl+V)"), Some("win.paste"));
    edit_menu.append(Some("Select All (Ctrl+A)"), Some("win.select-all"));
    bar.append_submenu(Some("_Edit"), &edit_menu);

    let view_menu = Menu::new();
    view_menu.append(Some("Refresh (F5)"), Some("win.refresh"));
    view_menu.append(Some("Show/Hide Hidden Files (Ctrl+H)"), Some("win.toggle-hidden"));
    let sort_sub = Menu::new();
    sort_sub.append(Some("Name"), Some("win.sort-name"));
    sort_sub.append(Some("Date Modified"), Some("win.sort-modified"));
    sort_sub.append(Some("Type"), Some("win.sort-type"));
    sort_sub.append(Some("Size"), Some("win.sort-size"));
    view_menu.append_submenu(Some("Sort By"), &sort_sub);
    bar.append_submenu(Some("_View"), &view_menu);

    let help_menu = Menu::new();
    help_menu.append(Some("Keyboard Shortcuts"), Some("win.shortcuts-help"));
    bar.append_submenu(Some("_Help"), &help_menu);

    bar
}

fn build_context_menu_model(
    in_trash: bool,
    has_selection: bool,
    has_archive: bool,
    has_clip: bool,
) -> Menu {
    let menu = Menu::new();

    if in_trash {
        if has_selection {
            menu.append(Some("Restore"), Some("win.restore-trash"));
            menu.append(Some("Delete Permanently..."), Some("win.delete-perm"));
        }
        menu.append(Some("Empty Recycle Bin..."), Some("win.empty-trash"));
        menu.append(Some("Refresh"), Some("win.refresh"));
        return menu;
    }

    if has_selection {
        let primary = Menu::new();
        primary.append(Some("Open"), Some("win.open"));
        primary.append(Some("Open With..."), Some("win.open-with"));
        primary.append(Some("Open Terminal Here"), Some("win.terminal"));
        menu.append_section(None, &primary);

        let arch_sec = Menu::new();
        if has_archive {
            arch_sec.append(Some("View Archive Contents"), Some("win.view-archive"));
            arch_sec.append(Some("Extract All..."), Some("win.extract-all"));
            arch_sec.append(Some("Extract Here"), Some("win.extract-here"));
            arch_sec.append(Some("Open Archive (Engrampa)"), Some("win.open-engrampa"));
        }
        arch_sec.append(Some("Compress to ZIP"), Some("win.compress-zip"));
        arch_sec.append(Some("Compress to 7z"), Some("win.compress-7z"));
        arch_sec.append(Some("Compress to tar.gz"), Some("win.compress-targz"));
        menu.append_section(None, &arch_sec);

        let clip_sec = Menu::new();
        clip_sec.append(Some("Cut"), Some("win.cut"));
        clip_sec.append(Some("Copy"), Some("win.copy"));
        if has_clip {
            clip_sec.append(Some("Paste"), Some("win.paste"));
        }
        menu.append_section(None, &clip_sec);

        let edit_sec = Menu::new();
        edit_sec.append(Some("Delete (Recycle Bin)"), Some("win.trash"));
        edit_sec.append(Some("Delete Permanently..."), Some("win.delete-perm"));
        edit_sec.append(Some("Rename"), Some("win.rename"));
        menu.append_section(None, &edit_sec);

        let props_sec = Menu::new();
        props_sec.append(Some("Properties"), Some("win.properties"));
        menu.append_section(None, &props_sec);
    } else {
        let new_sec = Menu::new();
        new_sec.append(Some("New Folder"), Some("win.new-folder"));
        new_sec.append(Some("New Text Document"), Some("win.new-text"));
        menu.append_section(None, &new_sec);

        let nav_sec = Menu::new();
        if has_clip {
            nav_sec.append(Some("Paste"), Some("win.paste"));
        }
        nav_sec.append(Some("Refresh"), Some("win.refresh"));
        nav_sec.append(Some("Open Terminal Here"), Some("win.terminal"));
        nav_sec.append(Some("Show/Hide Hidden Files"), Some("win.toggle-hidden"));
        menu.append_section(None, &nav_sec);

        let sort_sub = Menu::new();
        sort_sub.append(Some("Name"), Some("win.sort-name"));
        sort_sub.append(Some("Date Modified"), Some("win.sort-modified"));
        sort_sub.append(Some("Type"), Some("win.sort-type"));
        sort_sub.append(Some("Size"), Some("win.sort-size"));
        menu.append_submenu(Some("Sort By"), &sort_sub);

        menu.append(Some("Properties"), Some("win.properties"));
    }

    menu
}

fn run_extract_with_password_retry<A>(
    parent: ApplicationWindow,
    arch: PathBuf,
    dest: PathBuf,
    password: Option<String>,
    do_refresh: Rc<dyn Fn(bool, Option<PathBuf>)>,
    announce: A,
) where
    A: Fn(&str, bool) + Clone + 'static,
{
    let arch_name = arch
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_string();
    announce(&format!("Extracting '{arch_name}'..."), false);

    let arch_c = arch.clone();
    let dest_c = dest.clone();
    let announce_c = announce.clone();
    ui::spawn_bg(
        move || archive::extract_archive(&arch_c, &dest_c, password.as_deref()),
        move |res| match res {
            Ok(out_dir) => {
                do_refresh(false, Some(out_dir.clone()));
                announce_c(
                    &format!("Extracted '{arch_name}' into '{}'.", out_dir.display()),
                    false,
                );
            }
            Err(AppError::AuthFailed(msg)) => {
                announce_c(&msg, true);
                let parent_c = parent.clone();
                show_password_prompt(&parent, &arch_name, move |pw| {
                    run_extract_with_password_retry(
                        parent_c.clone(),
                        arch.clone(),
                        dest.clone(),
                        Some(pw),
                        do_refresh.clone(),
                        announce_c.clone(),
                    );
                });
            }
            Err(e) => announce_c(&e.to_string(), true),
        },
    );
}

fn show_text_prompt<F>(
    parent: &ApplicationWindow,
    title: &str,
    prompt_text: &str,
    default_value: &str,
    ok_label: &str,
    on_ok: F,
) where
    F: FnOnce(String) + 'static,
{
    let dlg = Window::builder()
        .title(title)
        .transient_for(parent)
        .modal(true)
        .default_width(400)
        .resizable(false)
        .build();
    a11y::set_label(&dlg, title);

    let root = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(10)
        .margin_top(16)
        .margin_bottom(16)
        .margin_start(16)
        .margin_end(16)
        .build();

    let lbl = Label::builder()
        .label(prompt_text)
        .halign(Align::Start)
        .wrap(true)
        .build();
    let entry = Entry::builder().text(default_value).hexpand(true).build();
    a11y::labelled_by(&entry, &lbl);

    let btn_row = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(8)
        .halign(Align::End)
        .build();
    let cancel_btn = Button::with_label("Cancel");
    let ok_btn = Button::with_label(ok_label);
    ok_btn.add_css_class("suggested-action");
    btn_row.append(&cancel_btn);
    btn_row.append(&ok_btn);

    root.append(&lbl);
    root.append(&entry);
    root.append(&btn_row);
    dlg.set_child(Some(&root));

    let cb = Rc::new(RefCell::new(Some(on_ok)));
    let submit = {
        let cb = cb.clone();
        let entry = entry.clone();
        let dlg_w = dlg.downgrade();
        move || {
            let val = entry.text().to_string();
            if let Some(d) = dlg_w.upgrade() {
                d.close();
            }
            if let Some(f) = cb.borrow_mut().take() {
                f(val);
            }
        }
    };
    {
        let s = submit.clone();
        entry.connect_activate(move |_| s());
    }
    {
        let s = submit.clone();
        ok_btn.connect_clicked(move |_| s());
    }
    {
        let dlg_w = dlg.downgrade();
        cancel_btn.connect_clicked(move |_| {
            if let Some(d) = dlg_w.upgrade() {
                d.close();
            }
        });
    }
    attach_dialog_escape(&dlg);
    dlg.present();
    entry.grab_focus();
    entry.select_region(0, -1);
}

fn show_password_prompt<F>(parent: &ApplicationWindow, archive_name: &str, on_submit: F)
where
    F: FnOnce(String) + 'static,
{
    let dlg = Window::builder()
        .title("Archive Password")
        .transient_for(parent)
        .modal(true)
        .default_width(380)
        .resizable(false)
        .build();
    a11y::set_label(&dlg, "Archive password dialog");

    let root = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(10)
        .margin_top(16)
        .margin_bottom(16)
        .margin_start(16)
        .margin_end(16)
        .build();

    let lbl = Label::builder()
        .label(format!("Enter password for '{archive_name}':"))
        .halign(Align::Start)
        .wrap(true)
        .build();
    let pw = PasswordEntry::builder()
        .show_peek_icon(true)
        .hexpand(true)
        .build();
    a11y::labelled_by(&pw, &lbl);

    let btn_row = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(8)
        .halign(Align::End)
        .build();
    let cancel_btn = Button::with_label("Cancel");
    let ok_btn = Button::with_label("Extract");
    ok_btn.add_css_class("suggested-action");
    btn_row.append(&cancel_btn);
    btn_row.append(&ok_btn);

    root.append(&lbl);
    root.append(&pw);
    root.append(&btn_row);
    dlg.set_child(Some(&root));

    let cb = Rc::new(RefCell::new(Some(on_submit)));
    let submit = {
        let cb = cb.clone();
        let pw = pw.clone();
        let dlg_w = dlg.downgrade();
        move || {
            let val = pw.text().to_string();
            pw.set_text("");
            if let Some(d) = dlg_w.upgrade() {
                d.close();
            }
            if let Some(f) = cb.borrow_mut().take() {
                f(val);
            }
        }
    };
    {
        let s = submit.clone();
        pw.connect_activate(move |_| s());
    }
    {
        let s = submit.clone();
        ok_btn.connect_clicked(move |_| s());
    }
    {
        let dlg_w = dlg.downgrade();
        cancel_btn.connect_clicked(move |_| {
            if let Some(d) = dlg_w.upgrade() {
                d.close();
            }
        });
    }
    attach_dialog_escape(&dlg);
    dlg.present();
    pw.grab_focus();
}

fn show_confirm_dialog<F>(
    parent: &ApplicationWindow,
    title: &str,
    message: &str,
    confirm_label: &str,
    destructive: bool,
    on_confirm: F,
) where
    F: FnOnce() + 'static,
{
    let dlg = Window::builder()
        .title(title)
        .transient_for(parent)
        .modal(true)
        .default_width(400)
        .resizable(false)
        .build();
    a11y::set_label(&dlg, title);

    let root = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(12)
        .margin_top(16)
        .margin_bottom(16)
        .margin_start(16)
        .margin_end(16)
        .build();

    let lbl = Label::builder()
        .label(message)
        .halign(Align::Start)
        .wrap(true)
        .build();
    a11y::described_by(&dlg, &lbl);

    let btn_row = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(8)
        .halign(Align::End)
        .build();
    let cancel_btn = Button::with_label("Cancel");
    a11y::described_by(&cancel_btn, &lbl);
    let ok_btn = Button::with_label(confirm_label);
    if destructive {
        ok_btn.add_css_class("destructive-action");
    }
    btn_row.append(&cancel_btn);
    btn_row.append(&ok_btn);

    root.append(&lbl);
    root.append(&btn_row);
    dlg.set_child(Some(&root));

    let cb = Rc::new(RefCell::new(Some(on_confirm)));
    {
        let dlg_w = dlg.downgrade();
        cancel_btn.connect_clicked(move |_| {
            if let Some(d) = dlg_w.upgrade() {
                d.close();
            }
        });
    }
    {
        let dlg_w = dlg.downgrade();
        ok_btn.connect_clicked(move |_| {
            if let Some(d) = dlg_w.upgrade() {
                d.close();
            }
            if let Some(f) = cb.borrow_mut().take() {
                f();
            }
        });
    }
    attach_dialog_escape(&dlg);
    dlg.present();
    cancel_btn.grab_focus();
}

fn show_info_dialog(parent: &ApplicationWindow, title: &str, body: &str) {
    let dlg = Window::builder()
        .title(title)
        .transient_for(parent)
        .modal(true)
        .default_width(440)
        .resizable(false)
        .build();
    a11y::set_label(&dlg, title);

    let root = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(12)
        .margin_top(16)
        .margin_bottom(16)
        .margin_start(16)
        .margin_end(16)
        .build();

    let lbl = Label::builder()
        .label(body)
        .halign(Align::Start)
        .wrap(true)
        .selectable(true)
        .build();
    a11y::described_by(&dlg, &lbl);

    let close_btn = Button::with_label("Close");
    a11y::described_by(&close_btn, &lbl);
    close_btn.set_halign(Align::End);
    let dlg_w = dlg.downgrade();
    close_btn.connect_clicked(move |_| {
        if let Some(d) = dlg_w.upgrade() {
            d.close();
        }
    });

    root.append(&lbl);
    root.append(&close_btn);
    dlg.set_child(Some(&root));
    attach_dialog_escape(&dlg);
    dlg.present();
    close_btn.grab_focus();
}

fn attach_dialog_escape(dlg: &Window) {
    let key_ctrl = EventControllerKey::new();
    let dlg_w = dlg.downgrade();
    key_ctrl.connect_key_pressed(move |_, key, _, _| {
        if key == Key::Escape {
            if let Some(d) = dlg_w.upgrade() {
                d.close();
            }
            return Propagation::Stop;
        }
        Propagation::Proceed
    });
    dlg.add_controller(key_ctrl);
}

fn expand_tilde(s: &str) -> String {
    if s == "~" {
        return fs_ops::home_dir().to_string_lossy().to_string();
    }
    if let Some(rest) = s.strip_prefix("~/") {
        return fs_ops::home_dir().join(rest).to_string_lossy().to_string();
    }
    s.to_string()
}

fn show_scrollable_list_dialog(
    parent: &ApplicationWindow,
    title: &str,
    entries: &[String],
    fallback_body: &str,
) {
    let dlg = Window::builder()
        .title(title)
        .transient_for(parent)
        .modal(true)
        .default_width(520)
        .default_height(420)
        .build();
    a11y::set_label(&dlg, title);

    let root = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(10)
        .margin_top(16)
        .margin_bottom(16)
        .margin_start(16)
        .margin_end(16)
        .build();

    let count_lbl = Label::builder()
        .label(format!("{} item(s)", entries.len()))
        .halign(Align::Start)
        .build();

    let lb = ListBox::builder()
        .selection_mode(SelectionMode::Single)
        .build();
    a11y::set_label(&lb, title);

    if entries.is_empty() {
        let lbl = Label::builder().label(fallback_body).halign(Align::Start).build();
        lb.append(&lbl);
    } else {
        for e in entries {
            let lbl = Label::builder().label(e).halign(Align::Start).wrap(true).build();
            lbl.add_css_class("mintshell-row");
            let row = ListBoxRow::builder().child(&lbl).build();
            a11y::set_label(&row, e);
            lb.append(&row);
        }
    }

    let scroll = ScrolledWindow::builder()
        .child(&lb)
        .vexpand(true)
        .hexpand(true)
        .build();

    let close_btn = Button::with_label("Close");
    close_btn.set_halign(Align::End);
    let dlg_w = dlg.downgrade();
    close_btn.connect_clicked(move |_| {
        if let Some(d) = dlg_w.upgrade() {
            d.close();
        }
    });

    let cb = close_btn.clone();
    ui::attach_listbox_single_tab_stop(
        &lb,
        move || {
            cb.grab_focus();
        },
        {
            let cb2 = close_btn.clone();
            move || {
                cb2.grab_focus();
            }
        },
    );

    root.append(&count_lbl);
    root.append(&scroll);
    root.append(&close_btn);
    dlg.set_child(Some(&root));
    attach_dialog_escape(&dlg);
    dlg.present();
    ui::focus_list_active_row(&lb);
}

fn show_open_with_dialog<A>(parent: &ApplicationWindow, target: PathBuf, announce: A)
where
    A: Fn(&str, bool) + Clone + 'static,
{
    let dlg = Window::builder()
        .title("Open With")
        .transient_for(parent)
        .modal(true)
        .default_width(480)
        .default_height(420)
        .build();
    a11y::set_label(&dlg, "Open With dialog");

    let root = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(10)
        .margin_top(16)
        .margin_bottom(16)
        .margin_start(16)
        .margin_end(16)
        .build();

    let search = SearchEntry::builder()
        .hexpand(true)
        .placeholder_text("Filter applications...")
        .build();
    a11y::set_label(&search, "Filter applications");

    let lb = ListBox::builder()
        .selection_mode(SelectionMode::Single)
        .activate_on_single_click(false)
        .build();
    a11y::set_label(&lb, "Installed applications");

    let scroll = ScrolledWindow::builder()
        .child(&lb)
        .vexpand(true)
        .hexpand(true)
        .build();

    let btns = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(8)
        .halign(Align::End)
        .build();
    let cancel_btn = Button::with_label("Cancel");
    let open_btn = Button::with_label("Open");
    open_btn.add_css_class("suggested-action");
    btns.append(&cancel_btn);
    btns.append(&open_btn);

    root.append(&search);
    root.append(&scroll);
    root.append(&btns);
    dlg.set_child(Some(&root));

    let all_apps = Rc::new(launcher::scan_applications());
    let shown: Rc<RefCell<Vec<launcher::DesktopApp>>> = Rc::new(RefCell::new(Vec::new()));

    let populate = {
        let lb = lb.clone();
        let all_apps = all_apps.clone();
        let shown = shown.clone();
        move |q: &str| {
            lb.remove_all();
            let matches = launcher::search_apps(&all_apps, q, 60);
            let mut s = shown.borrow_mut();
            s.clear();
            for m in matches {
                s.push(m.clone());
                let text = m.accessible_summary();
                let lbl = Label::builder().label(&text).halign(Align::Start).wrap(true).build();
                lbl.add_css_class("mintshell-row");
                let row = ListBoxRow::builder().child(&lbl).build();
                a11y::set_label(&row, &text);
                lb.append(&row);
            }
            drop(s);
            if let Some(first) = lb.row_at_index(0) {
                lb.select_row(Some(&first));
            }
        }
    };
    populate("");

    let launch_sel = {
        let lb = lb.clone();
        let shown = shown.clone();
        let dlg_w = dlg.downgrade();
        let target = target.clone();
        let announce = announce.clone();
        move || {
            let Some(row) = lb.selected_row() else {
                return;
            };
            let maybe = shown.borrow().get(row.index() as usize).cloned();
            if let Some(app) = maybe {
                if let Some(d) = dlg_w.upgrade() {
                    d.close();
                }
                if let Err(e) = fs_ops::open_with_app(&app.path, &target) {
                    announce(&e.to_string(), true);
                }
            }
        }
    };

    {
        let p = populate.clone();
        search.connect_search_changed(move |e| p(&e.text()));
    }
    {
        let l = launch_sel.clone();
        lb.connect_row_activated(move |_, _| l());
    }
    {
        let l = launch_sel.clone();
        open_btn.connect_clicked(move |_| l());
    }
    {
        let dlg_w = dlg.downgrade();
        cancel_btn.connect_clicked(move |_| {
            if let Some(d) = dlg_w.upgrade() {
                d.close();
            }
        });
    }
    ui::attach_listbox_single_tab_stop(
        &lb,
        {
            let s = search.clone();
            move || {
                s.grab_focus();
            }
        },
        {
            let c = cancel_btn.clone();
            move || {
                c.grab_focus();
            }
        },
    );
    attach_dialog_escape(&dlg);
    dlg.present();
    search.grab_focus();
}

fn show_recursive_search_dialog(
    parent: &ApplicationWindow,
    root_dir: PathBuf,
    navigate_to: Rc<dyn Fn(PathBuf)>,
    do_refresh: Rc<dyn Fn(bool, Option<PathBuf>)>,
) {
    let dlg = Window::builder()
        .title(format!("Find in Subfolders — {}", root_dir.display()))
        .transient_for(parent)
        .modal(true)
        .default_width(580)
        .default_height(460)
        .build();
    a11y::set_label(&dlg, "Find in Subfolders");

    let root = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(10)
        .margin_top(16)
        .margin_bottom(16)
        .margin_start(16)
        .margin_end(16)
        .build();

    let bar = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(8)
        .build();
    let entry = SearchEntry::builder()
        .hexpand(true)
        .placeholder_text("File or folder name (press Enter to search)...")
        .build();
    a11y::set_label(&entry, "Search term");
    let find_btn = Button::with_label("Search");
    find_btn.add_css_class("suggested-action");
    bar.append(&entry);
    bar.append(&find_btn);

    let status = Label::builder()
        .label("Enter a name and press Enter or Search.")
        .halign(Align::Start)
        .accessible_role(AccessibleRole::Status)
        .build();
    status.add_css_class("mintshell-status");

    let lb = ListBox::builder()
        .selection_mode(SelectionMode::Single)
        .activate_on_single_click(false)
        .build();
    a11y::set_label(&lb, "Search results");

    let scroll = ScrolledWindow::builder()
        .child(&lb)
        .vexpand(true)
        .hexpand(true)
        .build();

    let btns = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(8)
        .halign(Align::End)
        .build();
    let close_btn = Button::with_label("Close");
    let open_loc_btn = Button::with_label("Open Location");
    btns.append(&close_btn);
    btns.append(&open_loc_btn);

    root.append(&bar);
    root.append(&status);
    root.append(&scroll);
    root.append(&btns);
    dlg.set_child(Some(&root));

    let results: Rc<RefCell<Vec<PathBuf>>> = Rc::new(RefCell::new(Vec::new()));

    let run_search = {
        let entry = entry.clone();
        let status = status.clone();
        let lb = lb.clone();
        let results = results.clone();
        let root_dir = root_dir.clone();
        move || {
            let q = entry.text().to_string();
            if q.trim().is_empty() {
                return;
            }
            status.set_text("Searching subfolders...");
            lb.remove_all();
            let rd = root_dir.clone();
            let lb_c = lb.clone();
            let st_c = status.clone();
            let res_c = results.clone();
            ui::spawn_bg(
                move || fs_ops::search_recursive(&rd, &q, 200, 10),
                move |hits| {
                    let count = hits.len();
                    for h in &hits {
                        let text = h.display().to_string();
                        let lbl = Label::builder().label(&text).halign(Align::Start).wrap(true).build();
                        lbl.add_css_class("mintshell-row");
                        let row = ListBoxRow::builder().child(&lbl).build();
                        a11y::set_label(&row, &text);
                        lb_c.append(&row);
                    }
                    *res_c.borrow_mut() = hits;
                    if let Some(first) = lb_c.row_at_index(0) {
                        lb_c.select_row(Some(&first));
                    }
                    st_c.set_text(&format!(
                        "{count} result{} found.",
                        if count == 1 { "" } else { "s" }
                    ));
                },
            );
        }
    };

    let open_selected_hit = {
        let lb = lb.clone();
        let results = results.clone();
        let dlg_w = dlg.downgrade();
        let nav = navigate_to.clone();
        let refr = do_refresh.clone();
        move || {
            let Some(row) = lb.selected_row() else {
                return;
            };
            let maybe = results.borrow().get(row.index() as usize).cloned();
            if let Some(p) = maybe {
                let target_dir = if p.is_dir() {
                    p.clone()
                } else {
                    p.parent().map(Path::to_path_buf).unwrap_or_else(|| p.clone())
                };
                if let Some(d) = dlg_w.upgrade() {
                    d.close();
                }
                nav(target_dir);
                if !p.is_dir() {
                    refr(false, Some(p));
                }
            }
        }
    };

    {
        let r = run_search.clone();
        entry.connect_activate(move |_| r());
    }
    {
        let r = run_search.clone();
        find_btn.connect_clicked(move |_| r());
    }
    {
        let o = open_selected_hit.clone();
        lb.connect_row_activated(move |_, _| o());
    }
    {
        let o = open_selected_hit.clone();
        open_loc_btn.connect_clicked(move |_| o());
    }
    {
        let dlg_w = dlg.downgrade();
        close_btn.connect_clicked(move |_| {
            if let Some(d) = dlg_w.upgrade() {
                d.close();
            }
        });
    }
    ui::attach_listbox_single_tab_stop(
        &lb,
        {
            let fb = find_btn.clone();
            move || {
                fb.grab_focus();
            }
        },
        {
            let cb = close_btn.clone();
            move || {
                cb.grab_focus();
            }
        },
    );
    attach_dialog_escape(&dlg);
    dlg.present();
    entry.grab_focus();
}
