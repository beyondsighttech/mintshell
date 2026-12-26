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
use crate::config::AppConfig;
use crate::launcher;
use crate::network::{self, NetworkSnapshot, WifiNetwork};
use crate::system_status::{self, BluetoothDevice, SystemSnapshot};
use crate::tray::{self, TrayItem};
use crate::ui;
use crate::window_mgr;

pub fn open(app: &Application) {
    let prev_window = Rc::new(RefCell::new(window_mgr::get_active_window()));

    if let Some(existing) = app
        .windows()
        .into_iter()
        .find(|w| w.widget_name() == "mintshell-quick-settings")
    {
        existing.present();
        return;
    }

    let cfg = AppConfig::load();
    let vol_step = cfg.clamped_volume_step() as f64;

    let window = ApplicationWindow::builder()
        .application(app)
        .name("mintshell-quick-settings")
        .title("Quick Settings and Notification Area")
        .default_width(500)
        .default_height(700)
        .build();
    a11y::set_label(&window, "MintShell Quick Settings and Notification Area");
    a11y::set_description(
        &window,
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
    a11y::set_description(&refresh_btn, "Refresh Wi-Fi, volume, battery, Bluetooth, and tray status");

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
    a11y::set_description(&scan_btn, "Scan asynchronously for available Wi-Fi networks");

    let disconnect_btn = Button::with_label("Disconnect");
    disconnect_btn.set_sensitive(false);
    a11y::set_description(
        &disconnect_btn,
        "Disconnect from the active Wi-Fi network after confirmation",
    );

    wifi_btn_row.append(&wifi_toggle_btn);
    wifi_btn_row.append(&scan_btn);
    wifi_btn_row.append(&disconnect_btn);

    let wifi_list = ListBox::builder()
        .selection_mode(SelectionMode::Single)
        .activate_on_single_click(false)
        .build();
    a11y::set_label(&wifi_list, "Available Wi-Fi networks");
    a11y::set_description(
        &wifi_list,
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

    let adj = Adjustment::new(50.0, 0.0, 100.0, vol_step, 10.0, 0.0);
    let vol_scale = Scale::new(Orientation::Horizontal, Some(&adj));
    vol_scale.set_hexpand(true);
    vol_scale.set_draw_value(true);
    vol_scale.set_digits(0);
    a11y::set_label(&vol_scale, "Output volume percent");
    a11y::labelled_by(&vol_scale, &vol_status_label);

    let mute_btn = Button::with_label("Mute");
    a11y::set_label(&mute_btn, "Mute or unmute speaker volume");

    let mic_mute_btn = Button::with_label("Mute Mic");
    a11y::set_label(&mic_mute_btn, "Mute or unmute microphone");

    let sound_settings_btn = Button::with_label("Sound Settings");
    a11y::set_description(&sound_settings_btn, "Open MATE Volume Control");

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
    a11y::labelled_by(&bright_scale, &bright_label);

    content.append(&bright_label);
    content.append(&bright_scale);
    content.append(&Separator::new(Orientation::Horizontal));

    // --- Battery & Power Section ---
    content.append(&ui::make_heading("Battery & Power"));

    let battery_label = Label::builder()
        .label("Checking battery status...")
        .halign(Align::Start)
        .wrap(true)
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
        .build();

    let bt_row = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(8)
        .build();

    let bt_toggle_btn = Button::with_label("Bluetooth");
    bt_toggle_btn.set_sensitive(false);
    a11y::set_label(&bt_toggle_btn, "Toggle Bluetooth");

    let bt_mgr_btn = Button::with_label("Bluetooth Manager");
    a11y::set_description(&bt_mgr_btn, "Open Blueman Bluetooth Manager");

    bt_row.append(&bt_toggle_btn);
    bt_row.append(&bt_mgr_btn);

    let bt_devices_list = ListBox::builder()
        .selection_mode(SelectionMode::Single)
        .activate_on_single_click(false)
        .build();
    a11y::set_label(&bt_devices_list, "Paired Bluetooth devices");
    a11y::set_description(
        &bt_devices_list,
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
        .build();
    tray_hint.add_css_class("mintshell-status");

    let tray_list = ListBox::builder()
        .selection_mode(SelectionMode::Single)
        .activate_on_single_click(false)
        .build();
    a11y::set_label(&tray_list, "System tray notification area items");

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
    let close_btn = Button::with_label("Close");

    links_row.append(&net_settings_btn);
    links_row.append(&sys_settings_btn);
    links_row.append(&lock_btn);
    links_row.append(&close_btn);
    content.append(&links_row);

    scroll.set_child(Some(&content));
    window.set_child(Some(&scroll));

    // Shared mutable UI state.
    let net_state: Rc<RefCell<Option<NetworkSnapshot>>> = Rc::new(RefCell::new(None));
    let networks_vec: Rc<RefCell<Vec<WifiNetwork>>> = Rc::new(RefCell::new(Vec::new()));
    let tray_items_vec: Rc<RefCell<Vec<TrayItem>>> = Rc::new(RefCell::new(Vec::new()));
    let bt_adapter_path: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let bt_powered: Rc<Cell<bool>> = Rc::new(Cell::new(false));
    let bt_devices_vec: Rc<RefCell<Vec<BluetoothDevice>>> = Rc::new(RefCell::new(Vec::new()));
    let bright_device: Rc<RefCell<(String, u32)>> = Rc::new(RefCell::new((String::new(), 0)));
    let updating_vol_slider: Rc<Cell<bool>> = Rc::new(Cell::new(false));
    let updating_bright_slider: Rc<Cell<bool>> = Rc::new(Cell::new(false));

    let announce = {
        let lbl = announcement_label.clone();
        let win_w = window.downgrade();
        move |msg: &str, urgent: bool| {
            lbl.set_text(msg);
            if urgent {
                a11y::announce_assertive(&lbl, msg);
                if let Some(w) = win_w.upgrade() {
                    ui::show_error_dialog(&w, "Quick Settings Error", msg, || {});
                }
            } else {
                a11y::announce_polite(&lbl, msg);
            }
        }
    };

    let apply_network = {
        let wifi_status_label = wifi_status_label.clone();
        let wifi_toggle_btn = wifi_toggle_btn.clone();
        let scan_btn = scan_btn.clone();
        let disconnect_btn = disconnect_btn.clone();
        let wifi_list = wifi_list.clone();
        let net_state = net_state.clone();
        let networks_vec = networks_vec.clone();
        move |snap: NetworkSnapshot| {
            let summary = snap.summary_text();
            wifi_status_label.set_text(&summary);

            let can_toggle = snap.nm_available && snap.wifi_device_present && snap.wifi_hw_enabled;
            wifi_toggle_btn.set_sensitive(can_toggle);
            if snap.wifi_enabled {
                wifi_toggle_btn.set_label("Turn Wi-Fi Off");
                a11y::set_label(&wifi_toggle_btn, "Wi-Fi is on. Activate to turn Wi-Fi off.");
            } else {
                wifi_toggle_btn.set_label("Turn Wi-Fi On");
                a11y::set_label(&wifi_toggle_btn, "Wi-Fi is off. Activate to turn Wi-Fi on.");
            }

            scan_btn.set_sensitive(can_toggle && snap.wifi_enabled);
            disconnect_btn.set_sensitive(snap.active_ssid.is_some());

            while let Some(child) = wifi_list.first_child() {
                wifi_list.remove(&child);
            }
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
                } else {
                    "No Wi-Fi networks found yet. Use Scan Networks to refresh."
                };
                let lbl = Label::builder()
                    .label(empty_text)
                    .halign(Align::Start)
                    .build();
                lbl.add_css_class("mintshell-row");
                let row = ListBoxRow::builder().child(&lbl).selectable(false).activatable(false).build();
                a11y::set_label(&row, empty_text);
                wifi_list.append(&row);
            } else {
                for net in &snap.networks {
                    list_data.push(net.clone());
                }
                let snapshot_for_ui = list_data.clone();
                drop(list_data);
                for net in &snapshot_for_ui {
                    let text = net.accessible_label();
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
            }
            *net_state.borrow_mut() = Some(snap);
        }
    };

    let apply_volume = {
        let vol_status_label = vol_status_label.clone();
        let mic_status_label = mic_status_label.clone();
        let vol_scale = vol_scale.clone();
        let mute_btn = mute_btn.clone();
        let mic_mute_btn = mic_mute_btn.clone();
        let updating = updating_vol_slider.clone();
        move |vol: VolumeStatus| {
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
                a11y::set_label(&mute_btn, "Speaker is muted. Activate to unmute.");
            } else {
                mute_btn.set_label("Mute");
                a11y::set_label(&mute_btn, "Speaker is unmuted. Activate to mute.");
            }
            if vol.mic_muted {
                mic_mute_btn.set_label("Unmute Mic");
                a11y::set_label(&mic_mute_btn, "Microphone is muted. Activate to unmute.");
            } else {
                mic_mute_btn.set_label("Mute Mic");
                a11y::set_label(&mic_mute_btn, "Microphone is active. Activate to mute.");
            }
        }
    };

    let apply_bt_devices = {
        let bt_devices_list = bt_devices_list.clone();
        let bt_devices_vec = bt_devices_vec.clone();
        move |devices: Vec<BluetoothDevice>| {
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
            for dev in &devices {
                let text = dev.accessible_label();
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
        }
    };

    let apply_system = {
        let battery_label = battery_label.clone();
        let power_profile_row = power_profile_row.clone();
        let bright_label = bright_label.clone();
        let bright_scale = bright_scale.clone();
        let bright_device = bright_device.clone();
        let updating_bright = updating_bright_slider.clone();
        let bt_label = bt_label.clone();
        let bt_toggle_btn = bt_toggle_btn.clone();
        let bt_adapter_path = bt_adapter_path.clone();
        let bt_powered = bt_powered.clone();
        let apply_bt_devices = apply_bt_devices.clone();
        let announce = announce.clone();
        move |sys: SystemSnapshot| {
            battery_label.set_text(&sys.battery.summary_text());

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
                    btn.connect_clicked(move |_| {
                        let p = prof_c.clone();
                        let announce_d = announce_c.clone();
                        let p_row_w = p_row_weak.clone();
                        let profiles_d = profiles_c.clone();
                        ui::spawn_bg(
                            move || system_status::set_power_profile(&p).map(|msg| (msg, p)),
                            move |res| match res {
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
                            },
                        );
                    });
                    power_profile_row.append(&btn);
                }
            }

            bt_label.set_text(&sys.bluetooth.summary_text());
            *bt_adapter_path.borrow_mut() = sys.bluetooth.adapter_path.clone();
            bt_powered.set(sys.bluetooth.powered);
            bt_toggle_btn.set_sensitive(sys.bluetooth.available);
            if sys.bluetooth.powered {
                bt_toggle_btn.set_label("Turn Bluetooth Off");
            } else {
                bt_toggle_btn.set_label("Turn Bluetooth On");
            }
            apply_bt_devices(sys.bluetooth.devices);
        }
    };

    let apply_tray = {
        let tray_list = tray_list.clone();
        let tray_items_vec = tray_items_vec.clone();
        move |items: Vec<TrayItem>| {
            while let Some(child) = tray_list.first_child() {
                tray_list.remove(&child);
            }
            let mut stored = tray_items_vec.borrow_mut();
            stored.clear();
            if items.is_empty() {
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
                tray_list.append(&row);
                return;
            }
            for item in items {
                let text = item.accessible_label();
                stored.push(item);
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
        }
    };

    let refresh_all = {
        let clock_label = clock_label.clone();
        let apply_network = apply_network.clone();
        let apply_volume = apply_volume.clone();
        let apply_system = apply_system.clone();
        let apply_tray = apply_tray.clone();
        let announce = announce.clone();
        move |say_refreshed: bool| {
            let now_str = current_clock_string();
            clock_label.set_text(&now_str);
            a11y::set_label(&clock_label, &format!("Date and time: {now_str}"));

            let apply_net = apply_network.clone();
            let announce_net = announce.clone();
            ui::spawn_bg(network::get_snapshot, move |snap| {
                let summary = snap.summary_text();
                apply_net(snap);
                if say_refreshed {
                    announce_net(&format!("Refreshed. {summary}"), false);
                }
            });

            let apply_vol = apply_volume.clone();
            ui::spawn_bg(audio::get_status, move |vol| {
                apply_vol(vol);
            });

            let apply_sys = apply_system.clone();
            ui::spawn_bg(system_status::get_system_snapshot, move |sys| {
                apply_sys(sys);
            });

            let apply_tr = apply_tray.clone();
            ui::spawn_bg(tray::list_tray_items, move |items| {
                apply_tr(items);
            });
        }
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
        let apply_network = apply_network.clone();
        let announce = announce.clone();
        wifi_toggle_btn.connect_clicked(move |_| {
            let currently_on = net_state
                .borrow()
                .as_ref()
                .map(|s| s.wifi_enabled)
                .unwrap_or(false);
            let target = !currently_on;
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
                move |res| match res {
                    Ok(snap) => {
                        let summary = snap.summary_text();
                        apply_network(snap);
                        announce(&summary, false);
                    }
                    Err(e) => announce(&e.to_string(), true),
                },
            );
        });
    }
    {
        let apply_network = apply_network.clone();
        let announce = announce.clone();
        scan_btn.connect_clicked(move |_| {
            announce("Scanning for Wi-Fi networks...", false);
            let apply_network = apply_network.clone();
            let announce = announce.clone();
            ui::spawn_bg(network::request_scan_and_snapshot, move |res| match res {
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
            });
        });
    }
    {
        let window_c = window.clone();
        let net_state = net_state.clone();
        let apply_network = apply_network.clone();
        let announce = announce.clone();
        disconnect_btn.connect_clicked(move |_| {
            let ssid = net_state
                .borrow()
                .as_ref()
                .and_then(|s| s.active_ssid.clone())
                .unwrap_or_else(|| "current network".to_string());
            show_disconnect_confirm(&window_c, &ssid, apply_network.clone(), announce.clone());
        });
    }
    {
        let window_c = window.clone();
        let networks_vec = networks_vec.clone();
        let apply_network = apply_network.clone();
        let announce = announce.clone();
        wifi_list.connect_row_activated(move |_, row| {
            let maybe_net = networks_vec.borrow().get(row.index() as usize).cloned();
            let Some(net) = maybe_net else {
                return;
            };
            if net.connected {
                announce(&format!("Already connected to {}.", net.ssid), false);
                return;
            }
            if net.security.requires_password() && net.saved_connection_path.is_none() {
                show_password_dialog(&window_c, net, apply_network.clone(), announce.clone());
            } else {
                connect_async(net, None, apply_network.clone(), announce.clone());
            }
        });
    }
    {
        let networks_vec = networks_vec.clone();
        wifi_list.connect_row_selected(move |lb, row| {
            if let Some(r) = row
                && let Some(net) = networks_vec.borrow().get(r.index() as usize)
            {
                a11y::announce_polite(lb, &net.accessible_label());
            }
        });
    }
    {
        let updating = updating_vol_slider.clone();
        let vol_req_gen = Rc::new(Cell::new(0u64));
        let vol_status_label = vol_status_label.clone();
        let announce = announce.clone();
        vol_scale.connect_value_changed(move |scale| {
            if updating.get() {
                return;
            }
            let target = scale.value().round().clamp(0.0, 100.0) as u8;
            let generation = vol_req_gen.get().wrapping_add(1);
            vol_req_gen.set(generation);
            let vol_req_gen_c = vol_req_gen.clone();
            let vsl = vol_status_label.clone();
            let announce = announce.clone();
            vsl.set_text(&format!("Speaker volume {target}%"));
            // Debounce rapid arrow-key repeats and ignore stale replies so the slider never snaps back.
            gtk4::glib::timeout_add_local_once(std::time::Duration::from_millis(80), move || {
                if vol_req_gen_c.get() != generation {
                    return;
                }
                let vol_req_gen_d = vol_req_gen_c.clone();
                ui::spawn_bg(
                    move || audio::set_volume(target),
                    move |res| {
                        if vol_req_gen_d.get() != generation {
                            return;
                        }
                        match res {
                            Ok(vol) => {
                                let s = vol.summary_text();
                                vsl.set_text(&s);
                                announce(&s, false);
                            }
                            Err(e) => announce(&e.to_string(), true),
                        }
                    },
                );
            });
        });
    }
    {
        let apply_volume = apply_volume.clone();
        let announce = announce.clone();
        mute_btn.connect_clicked(move |_| {
            let apply_volume = apply_volume.clone();
            let announce = announce.clone();
            ui::spawn_bg(audio::toggle_mute, move |res| match res {
                Ok(vol) => {
                    let s = vol.summary_text();
                    apply_volume(vol);
                    announce(&s, false);
                }
                Err(e) => announce(&e.to_string(), true),
            });
        });
    }
    {
        let apply_volume = apply_volume.clone();
        let announce = announce.clone();
        mic_mute_btn.connect_clicked(move |_| {
            let apply_volume = apply_volume.clone();
            let announce = announce.clone();
            ui::spawn_bg(audio::toggle_mic_mute, move |res| match res {
                Ok(vol) => {
                    let s = vol.mic_summary_text();
                    apply_volume(vol);
                    announce(&s, false);
                }
                Err(e) => announce(&e.to_string(), true),
            });
        });
    }
    {
        let updating_bright = updating_bright_slider.clone();
        let bright_req_gen = Rc::new(Cell::new(0u64));
        let bright_device = bright_device.clone();
        let bright_label = bright_label.clone();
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
            let generation = bright_req_gen.get().wrapping_add(1);
            bright_req_gen.set(generation);
            let bright_req_gen_c = bright_req_gen.clone();
            let bl = bright_label.clone();
            let an = announce.clone();
            bl.set_text(&format!("Screen brightness {pct}%"));
            gtk4::glib::timeout_add_local_once(std::time::Duration::from_millis(80), move || {
                if bright_req_gen_c.get() != generation {
                    return;
                }
                let bright_req_gen_d = bright_req_gen_c.clone();
                ui::spawn_bg(
                    move || system_status::set_brightness(&dev, max_raw, pct),
                    move |res| {
                        if bright_req_gen_d.get() != generation {
                            return;
                        }
                        match res {
                            Ok(st) => {
                                bl.set_text(&st.summary_text());
                            }
                            Err(e) => an(&e.to_string(), true),
                        }
                    },
                );
            });
        });
    }
    {
        let bt_devices_vec = bt_devices_vec.clone();
        let apply_bt_devices = apply_bt_devices.clone();
        let announce = announce.clone();
        bt_devices_list.connect_row_activated(move |_, row| {
            let maybe = bt_devices_vec.borrow().get(row.index() as usize).cloned();
            let Some(dev) = maybe else {
                return;
            };
            let target_connect = !dev.connected;
            let an = announce.clone();
            let abd = apply_bt_devices.clone();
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
                move |res| match res {
                    Ok((st, msg)) => {
                        abd(st.devices);
                        an(&msg, false);
                    }
                    Err(e) => an(&e.to_string(), true),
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
        let bt_label = bt_label.clone();
        let bt_toggle_btn = bt_toggle_btn.clone();
        let apply_bt_devices = apply_bt_devices.clone();
        let announce = announce.clone();
        bt_toggle_btn.clone().connect_clicked(move |_| {
            let Some(path) = bt_adapter_path.borrow().clone() else {
                announce("No Bluetooth adapter available.", true);
                return;
            };
            let target = !bt_powered.get();
            let bt_label = bt_label.clone();
            let bt_toggle_btn = bt_toggle_btn.clone();
            let bt_powered = bt_powered.clone();
            let apply_bt_devices = apply_bt_devices.clone();
            let announce = announce.clone();
            ui::spawn_bg(
                move || system_status::set_bluetooth_powered(&path, target),
                move |res| match res {
                    Ok(st) => {
                        let summary = st.summary_text();
                        bt_label.set_text(&summary);
                        bt_powered.set(st.powered);
                        bt_toggle_btn.set_label(if st.powered {
                            "Turn Bluetooth Off"
                        } else {
                            "Turn Bluetooth On"
                        });
                        apply_bt_devices(st.devices);
                        announce(&summary, false);
                    }
                    Err(e) => announce(&e.to_string(), true),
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
        let tray_items_vec = tray_items_vec.clone();
        let announce = announce.clone();
        tray_list.connect_row_activated(move |_, row| {
            let maybe_item = tray_items_vec.borrow().get(row.index() as usize).cloned();
            if let Some(item) = maybe_item {
                let announce = announce.clone();
                let title = item.title.clone();
                ui::spawn_bg(
                    move || tray::activate_tray_item(&item, false),
                    move |res| match res {
                        Ok(()) => announce(&format!("Activated {title}."), false),
                        Err(e) => announce(&e.to_string(), true),
                    },
                );
            }
        });
    }
    {
        let key_ctrl = EventControllerKey::new();
        let tray_list_c = tray_list.clone();
        let tray_items_vec = tray_items_vec.clone();
        let announce = announce.clone();
        key_ctrl.connect_key_pressed(move |_, key, _, state| {
            let is_menu = key == Key::Menu
                || (key == Key::F10 && state.contains(gtk4::gdk::ModifierType::SHIFT_MASK));
            if is_menu
                && let Some(row) = tray_list_c.selected_row()
                && let Some(item) = tray_items_vec.borrow().get(row.index() as usize).cloned()
            {
                let announce = announce.clone();
                let title = item.title.clone();
                ui::spawn_bg(
                    move || tray::activate_tray_item(&item, true),
                    move |res| match res {
                        Ok(()) => announce(&format!("Opened menu for {title}."), false),
                        Err(e) => announce(&e.to_string(), true),
                    },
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
            if let Err(e) = launcher::launch_direct_command(&cfg.settings_cmd) {
                announce(&e.to_string(), true);
            }
        });
    }
    {
        let announce = announce.clone();
        lock_btn.connect_clicked(move |_| {
            if let Err(e) = system_status::lock_screen() {
                announce(&e.to_string(), true);
            }
        });
    }
    {
        let win_weak = window.downgrade();
        let prev = prev_window.clone();
        close_btn.connect_clicked(move |_| {
            if let Some(w) = win_weak.upgrade() {
                let p = *prev.borrow();
                w.close();
                ui::restore_focus(p);
            }
        });
    }

    ui::attach_listbox_single_tab_stop(
        &wifi_list,
        {
            let d = disconnect_btn.clone();
            let s = scan_btn.clone();
            let t = wifi_toggle_btn.clone();
            let r = refresh_btn.clone();
            move || {
                ui::focus_first_sensitive(&[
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
    refresh_all(true);
}

fn connect_async<A, N>(net: WifiNetwork, password: Option<String>, apply_network: A, announce: N)
where
    A: Fn(NetworkSnapshot) + 'static,
    N: Fn(&str, bool) + 'static,
{
    let ssid = net.ssid.clone();
    announce(&format!("Connecting to {ssid}..."), false);
    ui::spawn_bg(
        move || {
            let res = network::connect_network(
                &net.ssid,
                &net.ap_path,
                &net.security,
                password.as_deref(),
                net.saved_connection_path.as_deref(),
            );
            let snap = network::get_snapshot();
            (res, snap)
        },
        move |(res, snap)| {
            apply_network(snap);
            match res {
                Ok(msg) => announce(&msg, false),
                Err(e) => announce(&e.to_string(), true),
            }
        },
    );
}

fn show_password_dialog<A, N>(
    parent: &ApplicationWindow,
    net: WifiNetwork,
    apply_network: A,
    announce: N,
) where
    A: Fn(NetworkSnapshot) + 'static,
    N: Fn(&str, bool) + 'static,
{
    let dlg = gtk4::Window::builder()
        .title(format!("Connect to {}", net.ssid))
        .transient_for(parent)
        .modal(true)
        .default_width(380)
        .resizable(false)
        .build();
    a11y::set_label(&dlg, &format!("Wi-Fi password dialog for {}", net.ssid));

    let root = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(10)
        .margin_top(16)
        .margin_bottom(16)
        .margin_start(16)
        .margin_end(16)
        .build();

    let prompt = Label::builder()
        .label(format!("Enter password for Wi-Fi network '{}':", net.ssid))
        .halign(Align::Start)
        .wrap(true)
        .build();
    a11y::described_by(&dlg, &prompt);

    let pw_entry = PasswordEntry::builder()
        .show_peek_icon(true)
        .hexpand(true)
        .build();
    a11y::set_label(&pw_entry, "Wi-Fi password");
    a11y::labelled_by(&pw_entry, &prompt);

    let err_label = ui::make_alert_label();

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

    let submit = {
        let pw_entry = pw_entry.clone();
        let err_label = err_label.clone();
        let dlg_weak = dlg.downgrade();
        let net_rc = Rc::new(RefCell::new(Some(net)));
        let apply_rc = Rc::new(RefCell::new(Some(apply_network)));
        let announce_rc = Rc::new(RefCell::new(Some(announce)));
        move || {
            let pw = pw_entry.text().to_string();
            if pw.len() < 8 {
                let msg = "Password must be at least 8 characters.".to_string();
                err_label.set_text(&msg);
                err_label.set_visible(true);
                a11y::announce_assertive(&err_label, &msg);
                return;
            }
            if let (Some(n), Some(a), Some(an)) = (
                net_rc.borrow_mut().take(),
                apply_rc.borrow_mut().take(),
                announce_rc.borrow_mut().take(),
            ) {
                pw_entry.set_text("");
                if let Some(d) = dlg_weak.upgrade() {
                    d.close();
                }
                connect_async(n, Some(pw), a, an);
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

fn show_disconnect_confirm<A, N>(
    parent: &ApplicationWindow,
    ssid: &str,
    apply_network: A,
    announce: N,
) where
    A: Fn(NetworkSnapshot) + 'static,
    N: Fn(&str, bool) + 'static,
{
    let dlg = gtk4::Window::builder()
        .title("Confirm Wi-Fi Disconnect")
        .transient_for(parent)
        .modal(true)
        .default_width(360)
        .resizable(false)
        .build();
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

    let apply_rc = Rc::new(RefCell::new(Some(apply_network)));
    let announce_rc = Rc::new(RefCell::new(Some(announce)));
    let dlg_weak = dlg.downgrade();
    confirm_btn.connect_clicked(move |_| {
        if let Some(d) = dlg_weak.upgrade() {
            d.close();
        }
        if let (Some(a), Some(an)) = (
            apply_rc.borrow_mut().take(),
            announce_rc.borrow_mut().take(),
        ) {
            an("Disconnecting Wi-Fi...", false);
            ui::spawn_bg(
                || {
                    let r = network::disconnect_wifi();
                    let snap = network::get_snapshot();
                    (r, snap)
                },
                move |(res, snap)| {
                    a(snap);
                    match res {
                        Ok(m) => an(&m, false),
                        Err(e) => an(&e.to_string(), true),
                    }
                },
            );
        }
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
