use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk4::gdk::Key;
use gtk4::glib::Propagation;
use gtk4::prelude::*;
use gtk4::{
    AccessibleRole, Adjustment, Align, Application, ApplicationWindow, Box as GtkBox, Button,
    EventControllerKey, Label, ListBox, ListBoxRow, Orientation, PasswordEntry, Scale,
    ScrolledWindow, SelectionMode, Separator,
};

use crate::a11y;
use crate::audio::{self, VolumeStatus};
use crate::config::{AppConfig, Verbosity};
use crate::error::AppError;
use crate::launcher;
use crate::network::{self, NetworkSnapshot, WifiNetwork};
use crate::system_status::{self, BluetoothDevice, BrightnessStatus, SystemSnapshot};
use crate::tray::{self, TrayActivateOutcome, TrayItem, TrayMenuEntry};
use crate::ui::{self, updater_ui};
use crate::updater;
use crate::window_mgr;

pub fn open(app: &Application) {
    if let Some(existing) = app
        .windows()
        .into_iter()
        .find(|w| w.widget_name() == "mintshell-quick-settings")
    {
        existing.present();
        return;
    }

    let prev_window = Rc::new(RefCell::new(window_mgr::get_active_window()));
    let focus_restored = Rc::new(Cell::new(false));
    let restore_once = {
        let prev = prev_window.clone();
        let done = focus_restored.clone();
        Rc::new(move || {
            if !done.replace(true) {
                ui::restore_focus(*prev.borrow());
            }
        })
    };

    let cfg = AppConfig::load();
    let vol_step = cfg.clamped_volume_step() as f64;
    let show_hints = cfg.show_hints;
    let verbosity = cfg.verbosity;
    let settings_cmd = cfg.settings_cmd.clone();
    let lock_cmd = cfg.lock_cmd.clone();

    let window = ApplicationWindow::builder()
        .application(app)
        .name("mintshell-quick-settings")
        .title("Quick Settings and Notification Area")
        .default_width(520)
        .default_height(720)
        .build();
    a11y::set_label(&window, "MintShell Quick Settings and Notification Area");
    a11y::set_hint_description(
        &window,
        show_hints,
        "Keyboard-accessible control hub for Wi-Fi, Volume, Battery, Bluetooth, and System Tray items. Press Tab to navigate, Enter to activate, Escape to close.",
    );

    let scroll = ScrolledWindow::builder()
        .hexpand(true)
        .vexpand(true)
        .build();

    let content = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(10)
        .margin_top(14)
        .margin_bottom(14)
        .margin_start(16)
        .margin_end(16)
        .build();

    // Header row: Clock + Refresh
    let header_row = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(8)
        .build();
    let title_label = Label::builder()
        .label("Quick Settings & Notification Area")
        .halign(Align::Start)
        .hexpand(true)
        .accessible_role(AccessibleRole::Heading)
        .build();
    title_label.add_css_class("mintshell-title");

    let clock_label = Label::builder()
        .label(current_clock_string())
        .halign(Align::End)
        .build();
    a11y::set_label(&clock_label, &format!("Date and time: {}", current_clock_string()));

    let refresh_btn = Button::with_label("Refresh");
    a11y::set_hint_description(
        &refresh_btn,
        show_hints,
        "Refresh Wi-Fi, volume, battery, Bluetooth, and tray status",
    );

    header_row.append(&title_label);
    header_row.append(&clock_label);
    header_row.append(&refresh_btn);

    let announcement_label = Label::builder()
        .label("Loading system status...")
        .halign(Align::Start)
        .wrap(true)
        .accessible_role(AccessibleRole::Status)
        .build();
    announcement_label.add_css_class("mintshell-status");

    content.append(&header_row);
    content.append(&announcement_label);
    content.append(&Separator::new(Orientation::Horizontal));

    // --- Wi-Fi & Network Section ---
    content.append(&ui::make_heading("Wi-Fi & Network"));

    let wifi_status_label = Label::builder()
        .label("Checking NetworkManager...")
        .halign(Align::Start)
        .wrap(true)
        .accessible_role(AccessibleRole::Status)
        .build();

    let wifi_btn_row = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(8)
        .build();

    let wifi_toggle_btn = Button::with_label("Wi-Fi");
    wifi_toggle_btn.set_sensitive(false);
    a11y::set_label(&wifi_toggle_btn, "Toggle Wi-Fi");

    let scan_btn = Button::with_label("Scan Networks");
    scan_btn.set_sensitive(false);
    a11y::set_hint_description(
        &scan_btn,
        show_hints,
        "Scan asynchronously for available Wi-Fi networks",
    );

    let disconnect_btn = Button::with_label("Disconnect");
    disconnect_btn.set_sensitive(false);
    a11y::set_hint_description(
        &disconnect_btn,
        show_hints,
        "Disconnect from the active Wi-Fi network after confirmation",
    );

    let forget_btn = Button::with_label("Forget");
    forget_btn.set_sensitive(false);
    a11y::set_hint_description(
        &forget_btn,
        show_hints,
        "Remove the saved profile for the selected Wi-Fi network",
    );

    wifi_btn_row.append(&wifi_toggle_btn);
    wifi_btn_row.append(&scan_btn);
    wifi_btn_row.append(&disconnect_btn);
    wifi_btn_row.append(&forget_btn);

    let wifi_list = ListBox::builder()
        .selection_mode(SelectionMode::Single)
        .activate_on_single_click(false)
        .build();
    a11y::set_label(&wifi_list, "Available Wi-Fi networks");
    a11y::set_hint_description(
        &wifi_list,
        show_hints,
        "Use Up and Down arrows to choose a Wi-Fi network, then press Enter to connect.",
    );

    let wifi_scroll = ScrolledWindow::builder()
        .child(&wifi_list)
        .min_content_height(130)
        .max_content_height(190)
        .propagate_natural_height(true)
        .build();

    content.append(&wifi_status_label);
    content.append(&wifi_btn_row);
    content.append(&wifi_scroll);
    content.append(&Separator::new(Orientation::Horizontal));

    // --- Volume & Sound Section ---
    content.append(&ui::make_heading("Volume & Sound"));

    let vol_status_label = Label::builder()
        .label("Checking volume...")
        .halign(Align::Start)
        .accessible_role(AccessibleRole::Status)
        .build();

    let vol_row = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(8)
        .build();

    let adj = Adjustment::new(50.0, 0.0, 150.0, vol_step, 10.0, 0.0);
    let vol_scale = Scale::new(Orientation::Horizontal, Some(&adj));
    vol_scale.set_hexpand(true);
    vol_scale.set_draw_value(true);
    vol_scale.set_digits(0);
    vol_scale.set_sensitive(false);
    a11y::set_label(&vol_scale, "Output volume percent");

    let mute_btn = Button::with_label("Mute");
    mute_btn.set_sensitive(false);
    a11y::set_label(&mute_btn, "Mute speaker");

    let mic_mute_btn = Button::with_label("Mute Mic");
    mic_mute_btn.set_sensitive(false);
    a11y::set_label(&mic_mute_btn, "Mute microphone");

    let sound_settings_btn = Button::with_label("Sound Settings");
    a11y::set_hint_description(&sound_settings_btn, show_hints, "Open MATE Volume Control");

    vol_row.append(&vol_scale);
    vol_row.append(&mute_btn);
    vol_row.append(&mic_mute_btn);
    vol_row.append(&sound_settings_btn);

    let mic_status_label = Label::builder()
        .label("Checking microphone...")
        .halign(Align::Start)
        .accessible_role(AccessibleRole::Status)
        .build();
    mic_status_label.add_css_class("mintshell-status");

    content.append(&vol_status_label);
    content.append(&vol_row);
    content.append(&mic_status_label);
    content.append(&Separator::new(Orientation::Horizontal));

    // --- Display Brightness Section ---
    content.append(&ui::make_heading("Display Brightness"));

    let bright_label = Label::builder()
        .label("Checking screen brightness...")
        .halign(Align::Start)
        .accessible_role(AccessibleRole::Status)
        .build();
    let bright_adj = Adjustment::new(50.0, 5.0, 100.0, 5.0, 10.0, 0.0);
    let bright_scale = Scale::new(Orientation::Horizontal, Some(&bright_adj));
    bright_scale.set_hexpand(true);
    bright_scale.set_draw_value(true);
    bright_scale.set_digits(0);
    bright_scale.set_sensitive(false);
    a11y::set_label(&bright_scale, "Screen brightness percent");

    content.append(&bright_label);
    content.append(&bright_scale);
    content.append(&Separator::new(Orientation::Horizontal));

    // --- Battery & Power Section ---
    content.append(&ui::make_heading("Battery & Power"));

    let battery_label = Label::builder()
        .label("Checking battery status...")
        .halign(Align::Start)
        .wrap(true)
        .accessible_role(AccessibleRole::Status)
        .build();

    let power_profile_row = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(8)
        .build();

    content.append(&battery_label);
    content.append(&power_profile_row);
    content.append(&Separator::new(Orientation::Horizontal));

    // --- Bluetooth Section ---
    content.append(&ui::make_heading("Bluetooth"));

    let bt_label = Label::builder()
        .label("Checking Bluetooth...")
        .halign(Align::Start)
        .accessible_role(AccessibleRole::Status)
        .build();

    let bt_row = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(8)
        .build();

    let bt_toggle_btn = Button::with_label("Bluetooth");
    bt_toggle_btn.set_sensitive(false);
    a11y::set_label(&bt_toggle_btn, "Bluetooth");

    let bt_mgr_btn = Button::with_label("Bluetooth Manager");
    a11y::set_hint_description(&bt_mgr_btn, show_hints, "Open Blueman Bluetooth Manager");

    bt_row.append(&bt_toggle_btn);
    bt_row.append(&bt_mgr_btn);

    let bt_devices_list = ListBox::builder()
        .selection_mode(SelectionMode::Single)
        .activate_on_single_click(false)
        .build();
    a11y::set_label(&bt_devices_list, "Paired Bluetooth devices");
    a11y::set_hint_description(
        &bt_devices_list,
        show_hints,
        "Single Tab stop. Use Up and Down arrows to select a paired device, Enter to connect or disconnect.",
    );

    content.append(&bt_label);
    content.append(&bt_row);
    content.append(&bt_devices_list);
    content.append(&Separator::new(Orientation::Horizontal));

    // --- Notification Area / System Tray Items Section ---
    content.append(&ui::make_heading("Notification Area Items"));

    let tray_hint = Label::builder()
        .label("Press Enter to activate an item, or Shift+F10 for its menu.")
        .halign(Align::Start)
        .wrap(true)
        .visible(show_hints)
        .build();
    tray_hint.add_css_class("mintshell-status");

    let tray_list = ListBox::builder()
        .selection_mode(SelectionMode::Single)
        .activate_on_single_click(false)
        .build();
    a11y::set_label(&tray_list, "System tray notification area items");
    if show_hints {
        a11y::described_by(&tray_list, &tray_hint);
    }

    let tray_scroll = ScrolledWindow::builder()
        .child(&tray_list)
        .min_content_height(90)
        .max_content_height(150)
        .propagate_natural_height(true)
        .build();

    content.append(&tray_hint);
    content.append(&tray_scroll);
    content.append(&Separator::new(Orientation::Horizontal));

    // --- Quick Links ---
    let links_row = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(8)
        .halign(Align::Start)
        .build();

    let net_settings_btn = Button::with_label("Network Settings");
    let sys_settings_btn = Button::with_label("System Settings");
    let lock_btn = Button::with_label("Lock Screen");
    let update_btn = Button::with_label("Updates");
    a11y::set_hint_description(&update_btn, show_hints, "Check GitHub Releases for MintShell updates");
    let close_btn = Button::with_label("Close");

    links_row.append(&net_settings_btn);
    links_row.append(&sys_settings_btn);
    links_row.append(&lock_btn);
    links_row.append(&update_btn);
    links_row.append(&close_btn);
    content.append(&links_row);

    scroll.set_child(Some(&content));
    window.set_child(Some(&scroll));

    // Shared mutable state & generation counters (prevent out-of-order races!).
    let net_state: Rc<RefCell<Option<NetworkSnapshot>>> = Rc::new(RefCell::new(None));
    let networks_vec: Rc<RefCell<Vec<WifiNetwork>>> = Rc::new(RefCell::new(Vec::new()));
    let bt_devices_vec: Rc<RefCell<Vec<BluetoothDevice>>> = Rc::new(RefCell::new(Vec::new()));
    let tray_items_vec: Rc<RefCell<Vec<TrayItem>>> = Rc::new(RefCell::new(Vec::new()));
    let bt_adapter_path: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let bt_powered: Rc<Cell<bool>> = Rc::new(Cell::new(false));
    let bt_busy: Rc<Cell<bool>> = Rc::new(Cell::new(false));
    let connect_in_flight: Rc<Cell<bool>> = Rc::new(Cell::new(false));
    let error_dialog_open: Rc<Cell<bool>> = Rc::new(Cell::new(false));
    let bright_device: Rc<RefCell<(String, u32)>> = Rc::new(RefCell::new((String::new(), 0)));
    let last_vol: Rc<RefCell<Option<VolumeStatus>>> = Rc::new(RefCell::new(None));
    let last_bright: Rc<RefCell<Option<BrightnessStatus>>> = Rc::new(RefCell::new(None));
    let updating_vol_slider = Rc::new(Cell::new(false));
    let updating_bright_slider = Rc::new(Cell::new(false));

    let net_gen = Rc::new(Cell::new(0u64));
    let vol_gen = Rc::new(Cell::new(0u64));
    let sys_gen = Rc::new(Cell::new(0u64));
    let bright_gen = Rc::new(Cell::new(0u64));
    let power_gen = Rc::new(Cell::new(0u64));
    let bt_gen = Rc::new(Cell::new(0u64));
    let tray_gen = Rc::new(Cell::new(0u64));

    let announce: Rc<dyn Fn(&str, bool)> = {
        let lbl = announcement_label.clone();
        let win_w = window.downgrade();
        let err_open = error_dialog_open.clone();
        Rc::new(move |msg: &str, is_error: bool| {
            lbl.set_text(msg);
            if is_error {
                lbl.set_accessible_role(AccessibleRole::Alert);
                a11y::announce_assertive(&lbl, msg);
                if !err_open.replace(true)
                    && let Some(w) = win_w.upgrade()
                {
                    let err_done = err_open.clone();
                    ui::show_error_dialog(&w, "Quick Settings Error", msg, move || {
                        err_done.set(false);
                    });
                } else if win_w.upgrade().is_none() {
                    err_open.set(false);
                }
            } else {
                lbl.set_accessible_role(AccessibleRole::Status);
                a11y::announce_polite(&lbl, msg);
            }
        })
    };

    let update_forget_sensitivity = {
        let wifi_list = wifi_list.clone();
        let networks_vec = networks_vec.clone();
        let forget_btn = forget_btn.clone();
        Rc::new(move || {
            let can_forget = wifi_list
                .selected_row()
                .and_then(|r| usize::try_from(r.index()).ok())
                .and_then(|idx| networks_vec.borrow().get(idx).cloned())
                .is_some_and(|n| n.saved_connection_path.is_some());
            forget_btn.set_sensitive(can_forget);
        })
    };

    let apply_network: Rc<dyn Fn(NetworkSnapshot)> = {
        let wifi_status_label = wifi_status_label.clone();
        let wifi_toggle_btn = wifi_toggle_btn.clone();
        let scan_btn = scan_btn.clone();
        let disconnect_btn = disconnect_btn.clone();
        let wifi_list = wifi_list.clone();
        let networks_vec = networks_vec.clone();
        let net_state = net_state.clone();
        let upd_forget = update_forget_sensitivity.clone();
        Rc::new(move |snap: NetworkSnapshot| {
            let prev_key = wifi_list
                .selected_row()
                .and_then(|r| usize::try_from(r.index()).ok())
                .and_then(|idx| networks_vec.borrow().get(idx).map(|n| n.ssid_bytes.clone()));
            let had_focus = wifi_list.has_focus() || wifi_list.focus_child().is_some();

            wifi_status_label.set_text(&snap.summary_text());
            wifi_toggle_btn.set_sensitive(snap.nm_available && snap.wifi_device_present);
            if snap.wifi_enabled {
                wifi_toggle_btn.set_label("Turn Wi-Fi Off");
                a11y::set_label(
                    &wifi_toggle_btn,
                    if show_hints {
                        "Wi-Fi is on. Activate to turn off."
                    } else {
                        "Turn Wi-Fi off"
                    },
                );
            } else {
                wifi_toggle_btn.set_label("Turn Wi-Fi On");
                a11y::set_label(
                    &wifi_toggle_btn,
                    if show_hints {
                        "Wi-Fi is off. Activate to turn on."
                    } else {
                        "Turn Wi-Fi on"
                    },
                );
            }

            scan_btn.set_sensitive(
                snap.nm_available
                    && snap.wifi_device_present
                    && snap.wifi_hw_enabled
                    && snap.wifi_enabled,
            );
            disconnect_btn.set_sensitive(snap.active_ssid.is_some());

            wifi_list.remove_all();
            let mut list_data = networks_vec.borrow_mut();
            list_data.clear();

            if snap.networks.is_empty() {
                drop(list_data);
                let empty_text = if !snap.nm_available {
                    "NetworkManager is unavailable."
                } else if !snap.wifi_device_present {
                    "No Wi-Fi adapter detected."
                } else if !snap.wifi_hw_enabled {
                    "Wi-Fi hardware switch is disabled."
                } else if !snap.wifi_enabled {
                    "Wi-Fi is turned off."
                } else if show_hints {
                    "No Wi-Fi networks found yet. Use Scan Networks to refresh."
                } else {
                    "No Wi-Fi networks found."
                };
                let lbl = Label::builder()
                    .label(empty_text)
                    .halign(Align::Start)
                    .build();
                lbl.add_css_class("mintshell-row");
                let row = ListBoxRow::builder()
                    .child(&lbl)
                    .selectable(false)
                    .activatable(false)
                    .build();
                a11y::set_label(&row, empty_text);
                wifi_list.append(&row);
            } else {
                for net in &snap.networks {
                    list_data.push(net.clone());
                }
                drop(list_data);
                let mut restore_idx: Option<i32> = None;
                for (i, net) in snap.networks.iter().enumerate() {
                    if prev_key.as_deref() == Some(net.ssid_bytes.as_slice()) {
                        restore_idx = Some(i as i32);
                    }
                    let text = format_wifi_label(net, verbosity);
                    let lbl = Label::builder()
                        .label(&text)
                        .halign(Align::Start)
                        .wrap(true)
                        .build();
                    lbl.add_css_class("mintshell-row");
                    let row = ListBoxRow::builder().child(&lbl).build();
                    a11y::set_label(&row, &text);
                    wifi_list.append(&row);
                }
                if let Some(idx) = restore_idx
                    && let Some(row) = wifi_list.row_at_index(idx)
                {
                    wifi_list.select_row(Some(&row));
                    if had_focus {
                        row.grab_focus();
                    }
                }
            }
            *net_state.borrow_mut() = Some(snap);
            upd_forget();
        })
    };

    let apply_volume = {
        let vol_status_label = vol_status_label.clone();
        let mic_status_label = mic_status_label.clone();
        let vol_scale = vol_scale.clone();
        let mute_btn = mute_btn.clone();
        let mic_mute_btn = mic_mute_btn.clone();
        let updating = updating_vol_slider.clone();
        let last_vol = last_vol.clone();
        Rc::new(move |vol: VolumeStatus| {
            vol_status_label.set_text(&vol.summary_text());
            mic_status_label.set_text(&vol.mic_summary_text());
            vol_scale.set_sensitive(vol.available);
            mute_btn.set_sensitive(vol.available);
            mic_mute_btn.set_sensitive(vol.mic_available);
            updating.set(true);
            vol_scale.set_value(vol.percent as f64);
            updating.set(false);
            if vol.muted {
                mute_btn.set_label("Unmute");
                a11y::set_label(
                    &mute_btn,
                    if show_hints {
                        "Speaker is muted. Activate to unmute."
                    } else {
                        "Unmute speaker"
                    },
                );
            } else {
                mute_btn.set_label("Mute");
                a11y::set_label(
                    &mute_btn,
                    if show_hints {
                        "Speaker is unmuted. Activate to mute."
                    } else {
                        "Mute speaker"
                    },
                );
            }
            if vol.mic_muted {
                mic_mute_btn.set_label("Unmute Mic");
                a11y::set_label(
                    &mic_mute_btn,
                    if show_hints {
                        "Microphone is muted. Activate to unmute."
                    } else {
                        "Unmute microphone"
                    },
                );
            } else {
                mic_mute_btn.set_label("Mute Mic");
                a11y::set_label(
                    &mic_mute_btn,
                    if show_hints {
                        "Microphone is active. Activate to mute."
                    } else {
                        "Mute microphone"
                    },
                );
            }
            *last_vol.borrow_mut() = Some(vol);
        })
    };

    let apply_bt_devices = {
        let bt_devices_list = bt_devices_list.clone();
        let bt_devices_vec = bt_devices_vec.clone();
        Rc::new(move |devices: Vec<BluetoothDevice>| {
            let prev_path = bt_devices_list
                .selected_row()
                .and_then(|r| usize::try_from(r.index()).ok())
                .and_then(|idx| bt_devices_vec.borrow().get(idx).map(|d| d.path.clone()));
            let had_focus = bt_devices_list.has_focus() || bt_devices_list.focus_child().is_some();

            bt_devices_list.remove_all();
            let mut stored = bt_devices_vec.borrow_mut();
            stored.clear();
            if devices.is_empty() {
                drop(stored);
                let lbl = Label::builder()
                    .label("No paired Bluetooth devices.")
                    .halign(Align::Start)
                    .build();
                lbl.add_css_class("mintshell-row");
                let row = ListBoxRow::builder()
                    .child(&lbl)
                    .selectable(false)
                    .activatable(false)
                    .build();
                a11y::set_label(&row, "No paired Bluetooth devices.");
                bt_devices_list.append(&row);
                return;
            }
            for dev in &devices {
                stored.push(dev.clone());
            }
            drop(stored);
            let mut restore_idx: Option<i32> = None;
            for (i, dev) in devices.iter().enumerate() {
                if prev_path.as_deref() == Some(dev.path.as_str()) {
                    restore_idx = Some(i as i32);
                }
                let text = format_bt_label(dev, verbosity);
                let lbl = Label::builder()
                    .label(&text)
                    .halign(Align::Start)
                    .wrap(true)
                    .build();
                lbl.add_css_class("mintshell-row");
                let row = ListBoxRow::builder().child(&lbl).build();
                a11y::set_label(&row, &text);
                bt_devices_list.append(&row);
            }
            if let Some(idx) = restore_idx
                && let Some(row) = bt_devices_list.row_at_index(idx)
            {
                bt_devices_list.select_row(Some(&row));
                if had_focus {
                    row.grab_focus();
                }
            }
        })
    };

    let apply_bt_label_and_button = {
        let bt_label = bt_label.clone();
        let bt_toggle_btn = bt_toggle_btn.clone();
        let bt_adapter_path = bt_adapter_path.clone();
        let bt_powered = bt_powered.clone();
        let apply_bt_devices = apply_bt_devices.clone();
        Rc::new(move |bt: system_status::BluetoothStatus| {
            bt_label.set_text(&bt.summary_text());
            *bt_adapter_path.borrow_mut() = bt.adapter_path.clone();
            bt_powered.set(bt.powered);
            bt_toggle_btn.set_sensitive(bt.available);
            let (vis, acc) = if bt.powered {
                ("Turn Bluetooth Off", "Turn Bluetooth off")
            } else {
                ("Turn Bluetooth On", "Turn Bluetooth on")
            };
            bt_toggle_btn.set_label(vis);
            a11y::set_label(&bt_toggle_btn, acc);
            apply_bt_devices(bt.devices);
        })
    };

    let apply_system = {
        let battery_label = battery_label.clone();
        let power_profile_row = power_profile_row.clone();
        let bright_label = bright_label.clone();
        let bright_scale = bright_scale.clone();
        let bright_device = bright_device.clone();
        let last_bright = last_bright.clone();
        let updating_bright = updating_bright_slider.clone();
        let apply_bt = apply_bt_label_and_button.clone();
        let announce = announce.clone();
        let power_gen = power_gen.clone();
        let bright_gen = bright_gen.clone();
        let bt_gen = bt_gen.clone();
        Rc::new(move |sys: SystemSnapshot, expected_bg: u64, expected_pg: u64, expected_btg: u64| {
            battery_label.set_text(&sys.battery.summary_text());

            if bright_gen.get() == expected_bg {
                bright_label.set_text(&sys.brightness.summary_text());
                bright_scale.set_sensitive(sys.brightness.available);
                *bright_device.borrow_mut() = (
                    sys.brightness.device_name.clone(),
                    sys.brightness.max_raw,
                );
                if sys.brightness.available {
                    updating_bright.set(true);
                    bright_scale.set_value(sys.brightness.percent as f64);
                    updating_bright.set(false);
                }
                *last_bright.borrow_mut() = Some(sys.brightness);
            }

            if power_gen.get() == expected_pg {
                while let Some(child) = power_profile_row.first_child() {
                    power_profile_row.remove(&child);
                }
                if sys.power_profile.available {
                    let profiles_list = sys.power_profile.profiles.clone();
                    for prof in sys.power_profile.profiles {
                        let active = prof == sys.power_profile.active_profile;
                        let pretty = pretty_profile(&prof);
                        let btn_lbl = if active {
                            format!("{pretty} (active)")
                        } else {
                            pretty.clone()
                        };
                        let btn = Button::with_label(&btn_lbl);
                        a11y::set_label(&btn, &format!("Power mode: {btn_lbl}"));
                        let prof_c = prof.clone();
                        let announce_c = announce.clone();
                        let p_row_weak = power_profile_row.downgrade();
                        let profiles_c = profiles_list.clone();
                        let pgen = power_gen.clone();
                        btn.connect_clicked(move |_| {
                            let g = pgen.get().wrapping_add(1);
                            pgen.set(g);
                            let p = prof_c.clone();
                            let announce_d = announce_c.clone();
                            let p_row_w = p_row_weak.clone();
                            let profiles_d = profiles_c.clone();
                            let pgen_c = pgen.clone();
                            ui::spawn_bg(
                                move || system_status::set_power_profile(&p).map(|msg| (msg, p)),
                                move |res| {
                                    if pgen_c.get() != g {
                                        return;
                                    }
                                    match res {
                                        Ok((msg, selected)) => {
                                            announce_d(&msg, false);
                                            if let Some(row) = p_row_w.upgrade() {
                                                let mut child = row.first_child();
                                                let mut idx = 0usize;
                                                while let Some(w) = child {
                                                    if let Some(b) = w.downcast_ref::<Button>()
                                                        && let Some(pname) = profiles_d.get(idx)
                                                    {
                                                        let lbl = if *pname == selected {
                                                            format!("{} (active)", pretty_profile(pname))
                                                        } else {
                                                            pretty_profile(pname)
                                                        };
                                                        b.set_label(&lbl);
                                                        a11y::set_label(b, &format!("Power mode: {lbl}"));
                                                    }
                                                    idx += 1;
                                                    child = w.next_sibling();
                                                }
                                            }
                                        }
                                        Err(e) => announce_d(&e.to_string(), true),
                                    }
                                },
                            );
                        });
                        power_profile_row.append(&btn);
                    }
                }
            }

            if bt_gen.get() == expected_btg {
                apply_bt(sys.bluetooth);
            }
        })
    };

    let apply_tray = {
        let tray_list = tray_list.clone();
        let tray_items_vec = tray_items_vec.clone();
        Rc::new(move |items: Vec<TrayItem>| {
            let prev_key = tray_list
                .selected_row()
                .and_then(|r| usize::try_from(r.index()).ok())
                .and_then(|idx| {
                    tray_items_vec
                        .borrow()
                        .get(idx)
                        .map(|t| (t.bus_name.clone(), t.object_path.clone()))
                });
            let had_focus = tray_list.has_focus() || tray_list.focus_child().is_some();

            tray_list.remove_all();
            let mut stored = tray_items_vec.borrow_mut();
            stored.clear();
            if items.is_empty() {
                drop(stored);
                let lbl = Label::builder()
                    .label("No active system tray items exposed over D-Bus.")
                    .halign(Align::Start)
                    .build();
                lbl.add_css_class("mintshell-row");
                let row = ListBoxRow::builder()
                    .child(&lbl)
                    .selectable(false)
                    .activatable(false)
                    .build();
                a11y::set_label(&row, "No active system tray items.");
                tray_list.append(&row);
                return;
            }
            for item in &items {
                stored.push(item.clone());
            }
            // Drop RefMut before appending GTK rows so signals can safely read tray_items_vec.
            drop(stored);

            let mut restore_idx: Option<i32> = None;
            for (i, item) in items.iter().enumerate() {
                if prev_key.as_ref() == Some(&(item.bus_name.clone(), item.object_path.clone())) {
                    restore_idx = Some(i as i32);
                }
                let text = format_tray_label(item, verbosity);
                let lbl = Label::builder()
                    .label(&text)
                    .halign(Align::Start)
                    .wrap(true)
                    .build();
                lbl.add_css_class("mintshell-row");
                let row = ListBoxRow::builder().child(&lbl).build();
                a11y::set_label(&row, &text);
                tray_list.append(&row);
            }
            if let Some(idx) = restore_idx
                && let Some(row) = tray_list.row_at_index(idx)
            {
                tray_list.select_row(Some(&row));
                if had_focus {
                    row.grab_focus();
                }
            }
        })
    };

    let refresh_all = {
        let clock_label = clock_label.clone();
        let apply_network = apply_network.clone();
        let apply_volume = apply_volume.clone();
        let apply_system = apply_system.clone();
        let apply_tray = apply_tray.clone();
        let announce = announce.clone();
        let net_gen = net_gen.clone();
        let vol_gen = vol_gen.clone();
        let sys_gen = sys_gen.clone();
        let bright_gen = bright_gen.clone();
        let power_gen = power_gen.clone();
        let bt_gen = bt_gen.clone();
        let tray_gen = tray_gen.clone();
        Rc::new(move |say_refreshed: bool| {
            let now_str = current_clock_string();
            clock_label.set_text(&now_str);
            a11y::set_label(&clock_label, &format!("Date and time: {now_str}"));

            let ng = net_gen.get().wrapping_add(1);
            net_gen.set(ng);
            let net_gen_c = net_gen.clone();
            let apply_net = apply_network.clone();
            let announce_net = announce.clone();
            ui::spawn_bg(network::get_snapshot, move |snap| {
                if net_gen_c.get() != ng {
                    return;
                }
                let summary = snap.summary_text();
                apply_net(snap);
                if say_refreshed {
                    announce_net(&format!("Refreshed. {summary}"), false);
                } else {
                    announce_net(&summary, false);
                }
            });

            let vg = vol_gen.get().wrapping_add(1);
            vol_gen.set(vg);
            let vol_gen_c = vol_gen.clone();
            let apply_vol = apply_volume.clone();
            ui::spawn_bg(audio::get_status, move |vol| {
                if vol_gen_c.get() != vg {
                    return;
                }
                apply_vol(vol);
            });

            let sg = sys_gen.get().wrapping_add(1);
            sys_gen.set(sg);
            let bg = bright_gen.get().wrapping_add(1);
            bright_gen.set(bg);
            let pg = power_gen.get().wrapping_add(1);
            power_gen.set(pg);
            let btg = bt_gen.get().wrapping_add(1);
            bt_gen.set(btg);
            let sys_gen_c = sys_gen.clone();
            let apply_sys = apply_system.clone();
            ui::spawn_bg(system_status::get_system_snapshot, move |sys| {
                if sys_gen_c.get() != sg {
                    return;
                }
                apply_sys(sys, bg, pg, btg);
            });

            let tg = tray_gen.get().wrapping_add(1);
            tray_gen.set(tg);
            let tray_gen_c = tray_gen.clone();
            let apply_tr = apply_tray.clone();
            ui::spawn_bg(tray::list_tray_items, move |items| {
                if tray_gen_c.get() != tg {
                    return;
                }
                apply_tr(items);
            });
        })
    };

    // Wire buttons & events.
    {
        let refresh_all = refresh_all.clone();
        let announce = announce.clone();
        refresh_btn.connect_clicked(move |_| {
            announce("Refreshing Quick Settings...", false);
            refresh_all(true);
        });
    }
    {
        let net_state = net_state.clone();
        let net_gen = net_gen.clone();
        let apply_network = apply_network.clone();
        let announce = announce.clone();
        wifi_toggle_btn.connect_clicked(move |_| {
            let currently_on = net_state
                .borrow()
                .as_ref()
                .map(|s| s.wifi_enabled)
                .unwrap_or(false);
            let target = !currently_on;
            let ng = net_gen.get().wrapping_add(1);
            net_gen.set(ng);
            let net_gen_c = net_gen.clone();
            announce(
                if target {
                    "Turning Wi-Fi on..."
                } else {
                    "Turning Wi-Fi off..."
                },
                false,
            );
            let apply_network = apply_network.clone();
            let announce = announce.clone();
            ui::spawn_bg(
                move || network::set_wifi_enabled(target),
                move |res| {
                    if net_gen_c.get() != ng {
                        return;
                    }
                    match res {
                        Ok(snap) => {
                            let summary = snap.summary_text();
                            apply_network(snap);
                            announce(&summary, false);
                        }
                        Err(e) => announce(&e.to_string(), true),
                    }
                },
            );
        });
    }
    {
        let net_gen = net_gen.clone();
        let apply_network = apply_network.clone();
        let announce = announce.clone();
        scan_btn.connect_clicked(move |_| {
            let ng = net_gen.get().wrapping_add(1);
            net_gen.set(ng);
            let net_gen_c = net_gen.clone();
            announce("Scanning for Wi-Fi networks...", false);
            let apply_network = apply_network.clone();
            let announce = announce.clone();
            ui::spawn_bg(network::request_scan_and_snapshot, move |res| {
                if net_gen_c.get() != ng {
                    return;
                }
                match res {
                    Ok(snap) => {
                        let count = snap.networks.len();
                        apply_network(snap);
                        announce(
                            &format!(
                                "Scan complete. {count} Wi-Fi network{} found.",
                                if count == 1 { "" } else { "s" }
                            ),
                            false,
                        );
                    }
                    Err(e) => announce(&e.to_string(), true),
                }
            });
        });
    }
    {
        let window_c = window.clone();
        let net_state = net_state.clone();
        let net_gen = net_gen.clone();
        let apply_network = apply_network.clone();
        let announce = announce.clone();
        disconnect_btn.connect_clicked(move |_| {
            let ssid = net_state
                .borrow()
                .as_ref()
                .and_then(|s| s.active_ssid.clone())
                .unwrap_or_else(|| "current network".to_string());
            show_disconnect_confirm(
                &window_c,
                &ssid,
                net_gen.clone(),
                apply_network.clone(),
                announce.clone(),
            );
        });
    }
    {
        let window_c = window.clone();
        let wifi_list = wifi_list.clone();
        let networks_vec = networks_vec.clone();
        let net_gen = net_gen.clone();
        let apply_network = apply_network.clone();
        let announce = announce.clone();
        forget_btn.connect_clicked(move |_| {
            let maybe_net = wifi_list
                .selected_row()
                .and_then(|r| usize::try_from(r.index()).ok())
                .and_then(|idx| networks_vec.borrow().get(idx).cloned());
            if let Some(net) = maybe_net
                && let Some(conn_path) = net.saved_connection_path
            {
                show_forget_confirm(
                    &window_c,
                    net.ssid,
                    conn_path,
                    net_gen.clone(),
                    apply_network.clone(),
                    announce.clone(),
                );
            }
        });
    }
    {
        let upd_forget = update_forget_sensitivity.clone();
        wifi_list.connect_row_selected(move |_, _| {
            upd_forget();
        });
    }
    {
        let window_c = window.clone();
        let networks_vec = networks_vec.clone();
        let net_gen = net_gen.clone();
        let in_flight = connect_in_flight.clone();
        let apply_network = apply_network.clone();
        let announce = announce.clone();
        wifi_list.connect_row_activated(move |_, row| {
            let maybe_net = usize::try_from(row.index())
                .ok()
                .and_then(|idx| networks_vec.borrow().get(idx).cloned());
            let Some(net) = maybe_net else {
                return;
            };
            if net.connected {
                announce(&format!("Already connected to {}.", net.ssid), false);
                return;
            }
            if in_flight.get() {
                announce("A Wi-Fi connection attempt is already in progress.", false);
                return;
            }
            if net.security.requires_password() && net.saved_connection_path.is_none() {
                show_password_dialog(
                    &window_c,
                    net,
                    None,
                    net_gen.clone(),
                    in_flight.clone(),
                    apply_network.clone(),
                    announce.clone(),
                );
            } else {
                connect_async(
                    window_c.clone(),
                    net,
                    None,
                    net_gen.clone(),
                    in_flight.clone(),
                    apply_network.clone(),
                    announce.clone(),
                );
            }
        });
    }
    {
        let updating = updating_vol_slider.clone();
        let vol_gen = vol_gen.clone();
        let last_vol = last_vol.clone();
        let vol_status_label = vol_status_label.clone();
        let apply_volume = apply_volume.clone();
        let announce = announce.clone();
        let vol_scale_c = vol_scale.clone();
        vol_scale.connect_value_changed(move |scale| {
            if updating.get() {
                return;
            }
            let target = scale.value().round().clamp(0.0, 150.0) as u8;
            let generation = vol_gen.get().wrapping_add(1);
            vol_gen.set(generation);
            let vol_gen_c = vol_gen.clone();
            let vsl = vol_status_label.clone();
            let muted_now = last_vol.borrow().as_ref().is_some_and(|v| v.muted);
            vsl.set_text(&if muted_now {
                format!("Speaker muted ({target}%)")
            } else {
                format!("Speaker volume {target}%")
            });
            let apply_v = apply_volume.clone();
            let announce_c = announce.clone();
            let last_v = last_vol.clone();
            let scale_revert = vol_scale_c.clone();
            let updating_revert = updating.clone();
            gtk4::glib::timeout_add_local_once(std::time::Duration::from_millis(80), move || {
                if vol_gen_c.get() != generation {
                    return;
                }
                let vol_gen_d = vol_gen_c.clone();
                ui::spawn_bg(
                    move || audio::set_volume(target),
                    move |res| {
                        if vol_gen_d.get() != generation {
                            return;
                        }
                        match res {
                            Ok(vol) => {
                                let s = vol.summary_text();
                                apply_v(vol);
                                announce_c(&s, false);
                            }
                            Err(e) => {
                                if let Some(prev) = last_v.borrow().clone() {
                                    updating_revert.set(true);
                                    scale_revert.set_value(prev.percent as f64);
                                    updating_revert.set(false);
                                    vsl.set_text(&prev.summary_text());
                                }
                                announce_c(&e.to_string(), true);
                            }
                        }
                    },
                );
            });
        });
    }
    {
        let vol_gen = vol_gen.clone();
        let apply_volume = apply_volume.clone();
        let announce = announce.clone();
        mute_btn.connect_clicked(move |_| {
            let vg = vol_gen.get().wrapping_add(1);
            vol_gen.set(vg);
            let vol_gen_c = vol_gen.clone();
            let apply_volume = apply_volume.clone();
            let announce = announce.clone();
            ui::spawn_bg(audio::toggle_mute, move |res| {
                if vol_gen_c.get() != vg {
                    return;
                }
                match res {
                    Ok(vol) => {
                        let s = vol.summary_text();
                        apply_volume(vol);
                        announce(&s, false);
                    }
                    Err(e) => announce(&e.to_string(), true),
                }
            });
        });
    }
    {
        let vol_gen = vol_gen.clone();
        let apply_volume = apply_volume.clone();
        let announce = announce.clone();
        mic_mute_btn.connect_clicked(move |_| {
            let vg = vol_gen.get().wrapping_add(1);
            vol_gen.set(vg);
            let vol_gen_c = vol_gen.clone();
            let apply_volume = apply_volume.clone();
            let announce = announce.clone();
            ui::spawn_bg(audio::toggle_mic_mute, move |res| {
                if vol_gen_c.get() != vg {
                    return;
                }
                match res {
                    Ok(vol) => {
                        let s = vol.mic_summary_text();
                        apply_volume(vol);
                        announce(&s, false);
                    }
                    Err(e) => announce(&e.to_string(), true),
                }
            });
        });
    }
    {
        let updating_bright = updating_bright_slider.clone();
        let bright_gen = bright_gen.clone();
        let bright_device = bright_device.clone();
        let last_bright = last_bright.clone();
        let bright_label = bright_label.clone();
        let bright_scale_c = bright_scale.clone();
        let announce = announce.clone();
        bright_scale.connect_value_changed(move |scale| {
            if updating_bright.get() {
                return;
            }
            let (dev, max_raw) = bright_device.borrow().clone();
            if dev.is_empty() || max_raw == 0 {
                return;
            }
            let pct = scale.value().round().clamp(5.0, 100.0) as u8;
            let generation = bright_gen.get().wrapping_add(1);
            bright_gen.set(generation);
            let bright_gen_c = bright_gen.clone();
            let bl = bright_label.clone();
            let an = announce.clone();
            let lb = last_bright.clone();
            let bs = bright_scale_c.clone();
            let ub = updating_bright.clone();
            bl.set_text(&format!("Screen brightness {pct}%"));
            gtk4::glib::timeout_add_local_once(std::time::Duration::from_millis(80), move || {
                if bright_gen_c.get() != generation {
                    return;
                }
                let bright_gen_d = bright_gen_c.clone();
                ui::spawn_bg(
                    move || system_status::set_brightness(&dev, max_raw, pct),
                    move |res| {
                        if bright_gen_d.get() != generation {
                            return;
                        }
                        match res {
                            Ok(st) => {
                                let msg = st.summary_text();
                                ub.set(true);
                                bs.set_value(st.percent as f64);
                                ub.set(false);
                                bl.set_text(&msg);
                                *lb.borrow_mut() = Some(st);
                                an(&msg, false);
                            }
                            Err(e) => {
                                if let Some(prev) = lb.borrow().clone() {
                                    ub.set(true);
                                    bs.set_value(prev.percent as f64);
                                    ub.set(false);
                                    bl.set_text(&prev.summary_text());
                                }
                                an(&e.to_string(), true);
                            }
                        }
                    },
                );
            });
        });
    }
    {
        let bt_devices_vec = bt_devices_vec.clone();
        let bt_powered = bt_powered.clone();
        let bt_busy = bt_busy.clone();
        let bt_gen = bt_gen.clone();
        let apply_bt_devices = apply_bt_devices.clone();
        let announce = announce.clone();
        bt_devices_list.connect_row_activated(move |_, row| {
            if !bt_powered.get() {
                announce("Turn Bluetooth on before connecting a device.", true);
                return;
            }
            if bt_busy.get() {
                announce("A Bluetooth operation is already in progress.", false);
                return;
            }
            let maybe = usize::try_from(row.index())
                .ok()
                .and_then(|idx| bt_devices_vec.borrow().get(idx).cloned());
            let Some(dev) = maybe else {
                return;
            };
            bt_busy.set(true);
            let btg = bt_gen.get().wrapping_add(1);
            bt_gen.set(btg);
            let bt_gen_c = bt_gen.clone();
            let target_connect = !dev.connected;
            let an = announce.clone();
            let abd = apply_bt_devices.clone();
            let busy_done = bt_busy.clone();
            an(
                &format!(
                    "{} {}...",
                    if target_connect { "Connecting to" } else { "Disconnecting" },
                    dev.name
                ),
                false,
            );
            ui::spawn_bg(
                move || {
                    system_status::set_bluetooth_device_connected(&dev.path, &dev.name, target_connect)
                },
                move |res| {
                    busy_done.set(false);
                    if bt_gen_c.get() != btg {
                        return;
                    }
                    match res {
                        Ok((st, msg)) => {
                            abd(st.devices);
                            an(&msg, false);
                        }
                        Err(e) => an(&e.to_string(), true),
                    }
                },
            );
        });
    }
    {
        let announce = announce.clone();
        sound_settings_btn.connect_clicked(move |_| {
            if let Err(e) = launcher::launch_direct_command("mate-volume-control") {
                announce(&e.to_string(), true);
            }
        });
    }
    {
        let bt_adapter_path = bt_adapter_path.clone();
        let bt_powered = bt_powered.clone();
        let bt_busy = bt_busy.clone();
        let bt_gen = bt_gen.clone();
        let apply_bt = apply_bt_label_and_button.clone();
        let announce = announce.clone();
        bt_toggle_btn.connect_clicked(move |_| {
            if bt_busy.get() {
                return;
            }
            let Some(path) = bt_adapter_path.borrow().clone() else {
                announce("No Bluetooth adapter available.", true);
                return;
            };
            bt_busy.set(true);
            let btg = bt_gen.get().wrapping_add(1);
            bt_gen.set(btg);
            let bt_gen_c = bt_gen.clone();
            let target = !bt_powered.get();
            let apply_bt = apply_bt.clone();
            let announce = announce.clone();
            let busy_done = bt_busy.clone();
            ui::spawn_bg(
                move || system_status::set_bluetooth_powered(&path, target),
                move |res| {
                    busy_done.set(false);
                    if bt_gen_c.get() != btg {
                        return;
                    }
                    match res {
                        Ok(st) => {
                            let summary = st.summary_text();
                            apply_bt(st);
                            announce(&summary, false);
                        }
                        Err(e) => announce(&e.to_string(), true),
                    }
                },
            );
        });
    }
    {
        let announce = announce.clone();
        bt_mgr_btn.connect_clicked(move |_| {
            if let Err(e) = launcher::launch_direct_command("blueman-manager") {
                announce(&e.to_string(), true);
            }
        });
    }
    {
        let window_c = window.clone();
        let tray_items_vec = tray_items_vec.clone();
        let announce = announce.clone();
        tray_list.connect_row_activated(move |_, row| {
            let maybe_item = usize::try_from(row.index())
                .ok()
                .and_then(|idx| tray_items_vec.borrow().get(idx).cloned());
            if let Some(item) = maybe_item {
                let win_d = window_c.clone();
                let announce = announce.clone();
                ui::spawn_bg(
                    move || tray::activate_tray_item(&item, false),
                    move |res| handle_tray_outcome(&win_d, res, &announce),
                );
            }
        });
    }
    {
        let key_ctrl = EventControllerKey::new();
        let window_c = window.clone();
        let tray_list_c = tray_list.clone();
        let tray_items_vec = tray_items_vec.clone();
        let announce = announce.clone();
        key_ctrl.connect_key_pressed(move |_, key, _, state| {
            let is_menu = key == Key::Menu
                || (key == Key::F10 && state.contains(gtk4::gdk::ModifierType::SHIFT_MASK));
            if is_menu
                && let Some(row) = tray_list_c.selected_row()
                && let Some(idx) = usize::try_from(row.index()).ok()
                && let Some(item) = tray_items_vec.borrow().get(idx).cloned()
            {
                let win_d = window_c.clone();
                let announce = announce.clone();
                ui::spawn_bg(
                    move || tray::activate_tray_item(&item, true),
                    move |res| handle_tray_outcome(&win_d, res, &announce),
                );
                return Propagation::Stop;
            }
            Propagation::Proceed
        });
        tray_list.add_controller(key_ctrl);
    }
    {
        let announce = announce.clone();
        net_settings_btn.connect_clicked(move |_| {
            if let Err(e) = launcher::launch_direct_command("nm-connection-editor") {
                announce(&e.to_string(), true);
            }
        });
    }
    {
        let announce = announce.clone();
        sys_settings_btn.connect_clicked(move |_| {
            if let Err(e) = launcher::launch_direct_command(&settings_cmd) {
                announce(&e.to_string(), true);
            }
        });
    }
    {
        let announce = announce.clone();
        lock_btn.connect_clicked(move |_| {
            let cmd = lock_cmd.clone();
            let an = announce.clone();
            ui::spawn_bg(
                move || system_status::lock_screen_with_cmd(&cmd),
                move |res| {
                    if let Err(e) = res {
                        an(&e.to_string(), true);
                    }
                },
            );
        });
    }
    {
        let win_c = window.clone();
        update_btn.connect_clicked(move |_| {
            updater_ui::open_update_check(&win_c);
        });
    }
    {
        let win_weak = window.downgrade();
        let restore = restore_once.clone();
        close_btn.connect_clicked(move |_| {
            if let Some(w) = win_weak.upgrade() {
                w.close();
            }
            restore();
        });
    }
    {
        let restore = restore_once.clone();
        window.connect_close_request(move |_| {
            restore();
            Propagation::Proceed
        });
    }

    ui::attach_listbox_single_tab_stop(
        &wifi_list,
        {
            let f = forget_btn.clone();
            let d = disconnect_btn.clone();
            let s = scan_btn.clone();
            let t = wifi_toggle_btn.clone();
            let r = refresh_btn.clone();
            move || {
                ui::focus_first_sensitive(&[
                    f.clone().upcast(),
                    d.clone().upcast(),
                    s.clone().upcast(),
                    t.clone().upcast(),
                    r.clone().upcast(),
                ]);
            }
        },
        {
            let v = vol_scale.clone();
            let m = mute_btn.clone();
            let ss = sound_settings_btn.clone();
            move || {
                ui::focus_first_sensitive(&[
                    v.clone().upcast(),
                    m.clone().upcast(),
                    ss.clone().upcast(),
                ]);
            }
        },
    );
    ui::attach_listbox_single_tab_stop(
        &bt_devices_list,
        {
            let bm = bt_mgr_btn.clone();
            let bt = bt_toggle_btn.clone();
            move || {
                ui::focus_first_sensitive(&[bm.clone().upcast(), bt.clone().upcast()]);
            }
        },
        {
            let tl = tray_list.clone();
            move || {
                ui::focus_list_active_row(&tl);
            }
        },
    );
    ui::attach_listbox_single_tab_stop(
        &tray_list,
        {
            let bdl = bt_devices_list.clone();
            move || {
                ui::focus_list_active_row(&bdl);
            }
        },
        {
            let ns = net_settings_btn.clone();
            move || {
                ns.grab_focus();
            }
        },
    );

    ui::attach_escape_to_close(&window, prev_window);
    window.present();
    refresh_btn.grab_focus();
    refresh_all(false);

    // Non-intrusive daily update check: updates button label and status without stealing focus.
    if cfg.auto_check_updates && updater::should_auto_check() {
        let upd_btn_w = update_btn.downgrade();
        let ann_lbl_w = announcement_label.downgrade();
        ui::spawn_bg(
            || {
                let res = updater::check_for_updates();
                if res.is_ok() {
                    updater::mark_checked_now();
                }
                res
            },
            move |res| {
                if let Ok(info) = res
                    && info.update_available
                {
                    if let Some(btn) = upd_btn_w.upgrade() {
                        btn.set_label(&format!("Update ({})", info.latest_tag));
                        a11y::set_label(&btn, &format!("Update available: MintShell {}", info.latest_tag));
                    }
                    if let Some(lbl) = ann_lbl_w.upgrade() {
                        lbl.set_text(&format!("MintShell update {} is available.", info.latest_tag));
                    }
                }
            },
        );
    }
}

fn format_wifi_label(net: &WifiNetwork, verbosity: Verbosity) -> String {
    match verbosity {
        Verbosity::Minimal => {
            if net.connected {
                format!("{}, Connected", net.ssid)
            } else {
                net.ssid.clone()
            }
        }
        Verbosity::Normal | Verbosity::Verbose => net.accessible_label(),
    }
}

fn format_bt_label(dev: &BluetoothDevice, verbosity: Verbosity) -> String {
    match verbosity {
        Verbosity::Minimal => {
            if dev.connected {
                format!("{}, Connected", dev.name)
            } else {
                dev.name.clone()
            }
        }
        Verbosity::Normal | Verbosity::Verbose => dev.accessible_label(),
    }
}

fn format_tray_label(item: &TrayItem, verbosity: Verbosity) -> String {
    match verbosity {
        Verbosity::Minimal => {
            if item.needs_attention {
                format!("{}, Needs attention", item.title)
            } else {
                item.title.clone()
            }
        }
        Verbosity::Normal | Verbosity::Verbose => item.accessible_label(),
    }
}

fn handle_tray_outcome(
    window: &ApplicationWindow,
    res: crate::error::AppResult<TrayActivateOutcome>,
    announce: &Rc<dyn Fn(&str, bool)>,
) {
    match res {
        Ok(TrayActivateOutcome::Done(msg)) => announce(&msg, false),
        Ok(TrayActivateOutcome::OpenMenu {
            bus_name,
            menu_path,
            title,
        }) => {
            let win_c = window.clone();
            let an_c = announce.clone();
            let bus_c = bus_name.clone();
            let path_c = menu_path.clone();
            ui::spawn_bg(
                move || tray::fetch_dbusmenu_items(&bus_c, &path_c),
                move |menu_res| match menu_res {
                    Ok(entries) => {
                        show_tray_menu_dialog(&win_c, &title, bus_name, menu_path, entries, an_c)
                    }
                    Err(e) => an_c(&e.to_string(), true),
                },
            );
        }
        Err(e) => announce(&e.to_string(), true),
    }
}

fn show_tray_menu_dialog(
    parent: &ApplicationWindow,
    title: &str,
    bus_name: String,
    menu_path: String,
    entries: Vec<TrayMenuEntry>,
    announce: Rc<dyn Fn(&str, bool)>,
) {
    if entries.is_empty() {
        announce(&format!("No menu items reported for {title}."), true);
        return;
    }

    let dlg = gtk4::Window::builder()
        .title(format!("{title} Menu"))
        .transient_for(parent)
        .modal(true)
        .default_width(380)
        .default_height(340)
        .build();
    dlg.set_accessible_role(AccessibleRole::Dialog);
    a11y::set_label(&dlg, &format!("{title} menu"));

    let root = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(10)
        .margin_top(14)
        .margin_bottom(14)
        .margin_start(14)
        .margin_end(14)
        .build();

    let list_box = ListBox::builder()
        .selection_mode(SelectionMode::Single)
        .activate_on_single_click(false)
        .build();
    a11y::set_label(&list_box, &format!("{title} menu items"));

    for entry in &entries {
        let lbl = Label::builder()
            .label(&entry.label)
            .halign(Align::Start)
            .wrap(true)
            .build();
        lbl.add_css_class("mintshell-row");
        let row = ListBoxRow::builder()
            .child(&lbl)
            .sensitive(entry.enabled)
            .build();
        a11y::set_label(&row, &entry.label);
        list_box.append(&row);
    }

    let scroll = ScrolledWindow::builder()
        .child(&list_box)
        .vexpand(true)
        .build();

    let close_btn = Button::with_label("Close");
    close_btn.set_halign(Align::End);
    root.append(&scroll);
    root.append(&close_btn);
    dlg.set_child(Some(&root));

    let entries_rc = Rc::new(entries);
    let dlg_w = dlg.downgrade();
    close_btn.connect_clicked(move |_| {
        if let Some(d) = dlg_w.upgrade() {
            d.close();
        }
    });

    let dlg_w = dlg.downgrade();
    list_box.connect_row_activated(move |_, row| {
        let Some(entry) = usize::try_from(row.index())
            .ok()
            .and_then(|idx| entries_rc.get(idx).cloned())
        else {
            return;
        };
        if !entry.enabled {
            return;
        }
        if let Some(d) = dlg_w.upgrade() {
            d.close();
        }
        let b = bus_name.clone();
        let p = menu_path.clone();
        let label = entry.label.clone();
        let an = announce.clone();
        ui::spawn_bg(
            move || tray::trigger_dbusmenu_item(&b, &p, entry.id),
            move |res| match res {
                Ok(()) => an(&format!("Selected {label}."), false),
                Err(e) => an(&e.to_string(), true),
            },
        );
    });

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

    dlg.present();
    let mut focused_row = false;
    let mut idx = 0i32;
    while let Some(row) = list_box.row_at_index(idx) {
        if row.is_sensitive() {
            list_box.select_row(Some(&row));
            row.grab_focus();
            focused_row = true;
            break;
        }
        idx += 1;
    }
    if !focused_row {
        close_btn.grab_focus();
    }
}

fn connect_async(
    parent: ApplicationWindow,
    net: WifiNetwork,
    password: Option<String>,
    net_gen: Rc<Cell<u64>>,
    in_flight: Rc<Cell<bool>>,
    apply_network: Rc<dyn Fn(NetworkSnapshot)>,
    announce: Rc<dyn Fn(&str, bool)>,
) {
    let ng = net_gen.get().wrapping_add(1);
    net_gen.set(ng);
    in_flight.set(true);

    let ssid = net.ssid.clone();
    let expected_bytes = net.ssid_bytes.clone();
    let net_retry = net.clone();
    let parent_w = parent.downgrade();
    announce(&format!("Connecting to {ssid}..."), false);

    ui::spawn_bg(
        move || {
            let res = network::connect_network(&net, password.as_deref());
            let snap = network::get_snapshot();
            (res, snap)
        },
        move |(res, snap)| {
            in_flight.set(false);
            if net_gen.get() != ng {
                return;
            }
            let really_connected = snap.active_ssid_bytes.as_deref() == Some(expected_bytes.as_slice());
            apply_network(snap);
            if really_connected {
                announce(&format!("Connected to {ssid}"), false);
                return;
            }
            match res {
                Ok(msg) => announce(&msg, false),
                Err(AppError::AuthFailed(msg)) if net_retry.security.requires_password() => {
                    announce(&msg, false);
                    if let Some(p) = parent_w.upgrade() {
                        show_password_dialog(
                            &p,
                            net_retry,
                            Some(msg),
                            net_gen,
                            in_flight,
                            apply_network,
                            announce,
                        );
                    }
                }
                Err(e) => announce(&e.to_string(), true),
            }
        },
    );
}

fn show_password_dialog(
    parent: &ApplicationWindow,
    net: WifiNetwork,
    auth_error: Option<String>,
    net_gen: Rc<Cell<u64>>,
    in_flight: Rc<Cell<bool>>,
    apply_network: Rc<dyn Fn(NetworkSnapshot)>,
    announce: Rc<dyn Fn(&str, bool)>,
) {
    let dlg = gtk4::Window::builder()
        .title(format!("Connect to {}", net.ssid))
        .transient_for(parent)
        .modal(true)
        .default_width(400)
        .resizable(false)
        .build();
    dlg.set_accessible_role(AccessibleRole::Dialog);
    a11y::set_label(&dlg, &format!("Wi-Fi password dialog for {}", net.ssid));

    let root = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(10)
        .margin_top(16)
        .margin_bottom(16)
        .margin_start(16)
        .margin_end(16)
        .build();

    let prompt_text = if let Some(ref err) = auth_error {
        format!("{err}\nEnter the password for '{}':", net.ssid)
    } else if net.saved_connection_path.is_some() {
        format!("Enter the updated password for saved network '{}':", net.ssid)
    } else {
        format!("Enter password for Wi-Fi network '{}':", net.ssid)
    };
    let prompt = Label::builder()
        .label(&prompt_text)
        .halign(Align::Start)
        .wrap(true)
        .build();
    a11y::described_by(&dlg, &prompt);

    let pw_entry = PasswordEntry::builder()
        .show_peek_icon(true)
        .hexpand(true)
        .build();
    a11y::labelled_by(&pw_entry, &prompt);

    let err_label = ui::make_alert_label();
    a11y::described_by(&pw_entry, &err_label);

    let btn_row = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(8)
        .halign(Align::End)
        .build();
    let cancel_btn = Button::with_label("Cancel");
    let connect_btn = Button::with_label("Connect");
    connect_btn.add_css_class("suggested-action");
    btn_row.append(&cancel_btn);
    btn_row.append(&connect_btn);

    root.append(&prompt);
    root.append(&pw_entry);
    root.append(&err_label);
    root.append(&btn_row);
    dlg.set_child(Some(&root));
    dlg.set_default_widget(Some(&connect_btn));

    {
        let err_c = err_label.clone();
        pw_entry.connect_changed(move |_| {
            err_c.set_visible(false);
        });
    }
    {
        let pw_clear = pw_entry.clone();
        dlg.connect_close_request(move |_| {
            pw_clear.set_text("");
            Propagation::Proceed
        });
    }

    let submit = {
        let parent_c = parent.clone();
        let pw_entry = pw_entry.clone();
        let err_label = err_label.clone();
        let dlg_c = dlg.clone();
        let net_rc = Rc::new(RefCell::new(Some(net)));
        move || {
            let pw = pw_entry.text().to_string();
            if !network::is_valid_wpa_psk(&pw) {
                let msg =
                    "Password must be 8 to 63 printable ASCII characters (or 64 hex digits).";
                err_label.set_text(msg);
                err_label.set_visible(true);
                let pw_focus = pw_entry.clone();
                let dlg_modal = gtk4::Window::builder()
                    .title("Invalid Wi-Fi Password")
                    .transient_for(&dlg_c)
                    .modal(true)
                    .default_width(360)
                    .resizable(false)
                    .build();
                dlg_modal.set_accessible_role(AccessibleRole::Dialog);
                a11y::set_label(&dlg_modal, "Invalid Wi-Fi Password");
                let mroot = GtkBox::builder()
                    .orientation(Orientation::Vertical)
                    .spacing(12)
                    .margin_top(16)
                    .margin_bottom(16)
                    .margin_start(16)
                    .margin_end(16)
                    .build();
                let mlbl = Label::builder().label(msg).halign(Align::Start).wrap(true).build();
                a11y::described_by(&dlg_modal, &mlbl);
                let ok = Button::with_label("OK");
                ok.set_halign(Align::End);
                ok.add_css_class("suggested-action");
                a11y::described_by(&ok, &mlbl);
                mroot.append(&mlbl);
                mroot.append(&ok);
                dlg_modal.set_child(Some(&mroot));
                let dw = dlg_modal.downgrade();
                ok.connect_clicked(move |_| {
                    if let Some(d) = dw.upgrade() {
                        d.close();
                    }
                    pw_focus.grab_focus();
                });
                let kc = EventControllerKey::new();
                let dw2 = dlg_modal.downgrade();
                let pw_focus2 = pw_entry.clone();
                kc.connect_key_pressed(move |_, key, _, _| {
                    if matches!(key, Key::Escape | Key::Return | Key::KP_Enter) {
                        if let Some(d) = dw2.upgrade() {
                            d.close();
                        }
                        pw_focus2.grab_focus();
                        return Propagation::Stop;
                    }
                    Propagation::Proceed
                });
                dlg_modal.add_controller(kc);
                dlg_modal.present();
                ok.grab_focus();
                return;
            }
            if let Some(n) = net_rc.borrow_mut().take() {
                pw_entry.set_text("");
                dlg_c.close();
                connect_async(
                    parent_c.clone(),
                    n,
                    Some(pw),
                    net_gen.clone(),
                    in_flight.clone(),
                    apply_network.clone(),
                    announce.clone(),
                );
            }
        }
    };

    {
        let submit = submit.clone();
        pw_entry.connect_activate(move |_| submit());
    }
    {
        let submit = submit.clone();
        connect_btn.connect_clicked(move |_| submit());
    }
    {
        let dlg_weak = dlg.downgrade();
        cancel_btn.connect_clicked(move |_| {
            if let Some(d) = dlg_weak.upgrade() {
                d.close();
            }
        });
    }

    let key_ctrl = EventControllerKey::new();
    let dlg_weak = dlg.downgrade();
    key_ctrl.connect_key_pressed(move |_, key, _, _| {
        if key == Key::Escape {
            if let Some(d) = dlg_weak.upgrade() {
                d.close();
            }
            return Propagation::Stop;
        }
        Propagation::Proceed
    });
    dlg.add_controller(key_ctrl);

    dlg.present();
    pw_entry.grab_focus();
}

fn show_disconnect_confirm(
    parent: &ApplicationWindow,
    ssid: &str,
    net_gen: Rc<Cell<u64>>,
    apply_network: Rc<dyn Fn(NetworkSnapshot)>,
    announce: Rc<dyn Fn(&str, bool)>,
) {
    let dlg = gtk4::Window::builder()
        .title("Confirm Wi-Fi Disconnect")
        .transient_for(parent)
        .modal(true)
        .default_width(360)
        .resizable(false)
        .build();
    dlg.set_accessible_role(AccessibleRole::Dialog);
    a11y::set_label(&dlg, "Confirm Wi-Fi Disconnect");

    let root = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(12)
        .margin_top(16)
        .margin_bottom(16)
        .margin_start(16)
        .margin_end(16)
        .build();

    let msg = Label::builder()
        .label(format!("Disconnect from Wi-Fi network '{ssid}'?"))
        .halign(Align::Start)
        .wrap(true)
        .build();
    a11y::described_by(&dlg, &msg);

    let btn_row = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(8)
        .halign(Align::End)
        .build();
    let cancel_btn = Button::with_label("Cancel");
    a11y::described_by(&cancel_btn, &msg);
    let confirm_btn = Button::with_label("Disconnect");
    confirm_btn.add_css_class("destructive-action");
    btn_row.append(&cancel_btn);
    btn_row.append(&confirm_btn);

    root.append(&msg);
    root.append(&btn_row);
    dlg.set_child(Some(&root));

    let dlg_weak = dlg.downgrade();
    cancel_btn.connect_clicked(move |_| {
        if let Some(d) = dlg_weak.upgrade() {
            d.close();
        }
    });

    let dlg_weak = dlg.downgrade();
    confirm_btn.connect_clicked(move |_| {
        if let Some(d) = dlg_weak.upgrade() {
            d.close();
        }
        let ng = net_gen.get().wrapping_add(1);
        net_gen.set(ng);
        let net_gen_c = net_gen.clone();
        let a = apply_network.clone();
        let an = announce.clone();
        an("Disconnecting Wi-Fi...", false);
        ui::spawn_bg(
            || {
                let r = network::disconnect_wifi();
                let snap = network::get_snapshot();
                (r, snap)
            },
            move |(res, snap)| {
                if net_gen_c.get() == ng {
                    a(snap);
                }
                match res {
                    Ok(m) => an(&m, false),
                    Err(e) => an(&e.to_string(), true),
                }
            },
        );
    });

    let key_ctrl = EventControllerKey::new();
    let dlg_weak = dlg.downgrade();
    key_ctrl.connect_key_pressed(move |_, key, _, _| {
        if key == Key::Escape {
            if let Some(d) = dlg_weak.upgrade() {
                d.close();
            }
            return Propagation::Stop;
        }
        Propagation::Proceed
    });
    dlg.add_controller(key_ctrl);

    dlg.present();
    cancel_btn.grab_focus();
}

fn show_forget_confirm(
    parent: &ApplicationWindow,
    ssid: String,
    conn_path: String,
    net_gen: Rc<Cell<u64>>,
    apply_network: Rc<dyn Fn(NetworkSnapshot)>,
    announce: Rc<dyn Fn(&str, bool)>,
) {
    let dlg = gtk4::Window::builder()
        .title("Forget Wi-Fi Network")
        .transient_for(parent)
        .modal(true)
        .default_width(380)
        .resizable(false)
        .build();
    dlg.set_accessible_role(AccessibleRole::Dialog);
    a11y::set_label(&dlg, "Forget Wi-Fi Network");

    let root = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(12)
        .margin_top(16)
        .margin_bottom(16)
        .margin_start(16)
        .margin_end(16)
        .build();

    let msg = Label::builder()
        .label(format!(
            "Forget saved password and settings for Wi-Fi network '{ssid}'?"
        ))
        .halign(Align::Start)
        .wrap(true)
        .build();
    a11y::described_by(&dlg, &msg);

    let btn_row = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(8)
        .halign(Align::End)
        .build();
    let cancel_btn = Button::with_label("Cancel");
    a11y::described_by(&cancel_btn, &msg);
    let confirm_btn = Button::with_label("Forget");
    confirm_btn.add_css_class("destructive-action");
    btn_row.append(&cancel_btn);
    btn_row.append(&confirm_btn);

    root.append(&msg);
    root.append(&btn_row);
    dlg.set_child(Some(&root));

    let dlg_weak = dlg.downgrade();
    cancel_btn.connect_clicked(move |_| {
        if let Some(d) = dlg_weak.upgrade() {
            d.close();
        }
    });

    let dlg_weak = dlg.downgrade();
    confirm_btn.connect_clicked(move |_| {
        if let Some(d) = dlg_weak.upgrade() {
            d.close();
        }
        let ng = net_gen.get().wrapping_add(1);
        net_gen.set(ng);
        let net_gen_c = net_gen.clone();
        let a = apply_network.clone();
        let an = announce.clone();
        let cp = conn_path.clone();
        let ss = ssid.clone();
        ui::spawn_bg(
            move || {
                let r = network::forget_network(&cp, &ss);
                let snap = network::get_snapshot();
                (r, snap)
            },
            move |(res, snap)| {
                if net_gen_c.get() == ng {
                    a(snap);
                }
                match res {
                    Ok(m) => an(&m, false),
                    Err(e) => an(&e.to_string(), true),
                }
            },
        );
    });

    let key_ctrl = EventControllerKey::new();
    let dlg_weak = dlg.downgrade();
    key_ctrl.connect_key_pressed(move |_, key, _, _| {
        if key == Key::Escape {
            if let Some(d) = dlg_weak.upgrade() {
                d.close();
            }
            return Propagation::Stop;
        }
        Propagation::Proceed
    });
    dlg.add_controller(key_ctrl);

    dlg.present();
    cancel_btn.grab_focus();
}

fn pretty_profile(profile: &str) -> String {
    match profile {
        "power-saver" => "Power Saver".to_string(),
        "balanced" => "Balanced".to_string(),
        "performance" => "Performance".to_string(),
        other => other.to_string(),
    }
}

fn current_clock_string() -> String {
    gtk4::glib::DateTime::now_local()
        .ok()
        .and_then(|dt| dt.format("%a %d %b, %H:%M").ok())
        .map(|g| g.to_string())
        .unwrap_or_default()
}
