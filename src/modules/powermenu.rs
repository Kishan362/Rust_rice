use crate::audio::{mic_icon, read_volume, sink_icon, DEFAULT_SINK, DEFAULT_SOURCE};
use crate::layer::{spawn_backdrop, spawn_notch, NotchConfig, NotchShape};
use crate::theme::SharedTheme;
use gtk4::prelude::*;
use gtk4::{
    gdk, glib, Align, Application, Box as GtkBox, Button, EventControllerKey, Label, Orientation,
    PropagationPhase, Revealer, RevealerTransitionType, Scale, Separator, Switch,
};
use gtk4_layer_shell::{Edge, KeyboardMode, LayerShell};
use std::cell::{Cell, RefCell};
use std::process::Command;
use std::rc::Rc;
use std::time::{Duration, Instant};

fn read_battery() -> Option<(u8, String)> {
    let base = std::path::Path::new("/sys/class/power_supply");
    for entry in std::fs::read_dir(base).ok()?.flatten() {
        let p = entry.path();
        let kind = std::fs::read_to_string(p.join("type")).unwrap_or_default();
        if kind.trim() != "Battery" {
            continue;
        }
        let Ok(cap) = std::fs::read_to_string(p.join("capacity")) else {
            continue;
        };
        let Ok(cap) = cap.trim().parse::<u8>() else {
            continue;
        };
        let status = std::fs::read_to_string(p.join("status"))
            .unwrap_or_default()
            .trim()
            .to_string();
        return Some((cap, status));
    }
    None
}

fn battery_text(cap: u8, status: &str) -> String {
    let icon = if status.eq_ignore_ascii_case("Charging") {
        "󰂄"
    } else if cap >= 90 {
        "󰁹"
    } else if cap >= 70 {
        "󰂁"
    } else if cap >= 50 {
        "󰂀"
    } else if cap >= 30 {
        "󰁾"
    } else if cap >= 15 {
        "󰁼"
    } else {
        "󰁺"
    };
    format!("{icon} {cap}%")
}

fn read_brightness_pct() -> Option<i32> {
    let cur = Command::new("brightnessctl").arg("get").output().ok()?;
    let max = Command::new("brightnessctl").arg("max").output().ok()?;
    let cur: f64 = String::from_utf8_lossy(&cur.stdout).trim().parse().ok()?;
    let max: f64 = String::from_utf8_lossy(&max.stdout).trim().parse().ok()?;
    if max <= 0.0 {
        None
    } else {
        Some(((cur / max) * 100.0).round() as i32)
    }
}

fn wifi_status() -> Option<(bool, Option<String>)> {
    let out = Command::new("nmcli").args(["radio", "wifi"]).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let enabled = String::from_utf8_lossy(&out.stdout)
        .trim()
        .eq_ignore_ascii_case("enabled");
    let ssid = if enabled {
        Command::new("nmcli")
            .args(["-t", "-f", "active,ssid", "dev", "wifi"])
            .output()
            .ok()
            .and_then(|o| {
                String::from_utf8_lossy(&o.stdout)
                    .lines()
                    .find_map(|l| l.strip_prefix("yes:").map(String::from))
            })
            .filter(|s| !s.is_empty())
    } else {
        None
    };
    Some((enabled, ssid))
}

fn bt_status() -> Option<bool> {
    let out = Command::new("bluetoothctl").arg("show").output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    if !text.contains("Controller") {
        return None;
    }
    Some(
        text.lines()
            .any(|l| l.trim().eq_ignore_ascii_case("Powered: yes")),
    )
}

struct QuickSnapshot {
    sink: Option<(f64, bool)>,
    source: Option<(f64, bool)>,
    brightness: Option<i32>,
    wifi: Option<(bool, Option<String>)>,
    bt: Option<bool>,
}

fn collect_snapshot() -> QuickSnapshot {
    QuickSnapshot {
        sink: read_volume(DEFAULT_SINK).map(|v| (v.level, v.muted)),
        source: read_volume(DEFAULT_SOURCE).map(|v| (v.level, v.muted)),
        brightness: read_brightness_pct(),
        wifi: wifi_status(),
        bt: bt_status(),
    }
}

fn toggle_mute_async(
    target: &'static str,
    on_done: impl Fn(f64, bool) + 'static,
) {
    let (tx, rx) = std::sync::mpsc::channel::<Option<(f64, bool)>>();
    std::thread::spawn(move || {
        let _ = Command::new("wpctl")
            .args(["set-mute", target, "toggle"])
            .status();
        let _ = tx.send(read_volume(target).map(|v| (v.level, v.muted)));
    });
    glib::timeout_add_local(Duration::from_millis(20), move || match rx.try_recv() {
        Ok(Some((level, muted))) => {
            on_done(level, muted);
            glib::ControlFlow::Break
        }
        Ok(None) | Err(std::sync::mpsc::TryRecvError::Disconnected) => glib::ControlFlow::Break,
        Err(std::sync::mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
    });
}

fn quick_icon_row(icon_text: &str, name: &str, sub: Option<&str>) -> (GtkBox, Label, Label) {
    let row = GtkBox::new(Orientation::Horizontal, 8);
    row.add_css_class("quick-row");
    let icon = Label::new(Some(icon_text));
    icon.add_css_class("quick-icon");
    row.append(&icon);

    let text = GtkBox::new(Orientation::Vertical, 0);
    text.set_hexpand(true);
    let name_l = Label::new(Some(name));
    name_l.add_css_class("quick-name");
    name_l.set_xalign(0.0);
    text.append(&name_l);
    let sub_l = Label::new(Some(sub.unwrap_or("")));
    sub_l.add_css_class("quick-sub");
    sub_l.set_xalign(0.0);
    text.append(&sub_l);
    row.append(&text);
    (row, icon, sub_l)
}

fn debounce_volume(
    pending: &Rc<Cell<i32>>,
    scheduled: &Rc<Cell<bool>>,
    target: &'static str,
    limit: &'static str,
    pct: i32,
) {
    pending.set(pct);
    if scheduled.get() {
        return;
    }
    scheduled.set(true);
    let pending = pending.clone();
    let scheduled = scheduled.clone();
    glib::timeout_add_local_once(Duration::from_millis(80), move || {
        let pct = pending.get();
        let _ = Command::new("wpctl")
            .args(["set-volume", "-l", limit, target, &format!("{pct}%")])
            .spawn();
        scheduled.set(false);
    });
}

fn debounce_brightness(pending: &Rc<Cell<i32>>, scheduled: &Rc<Cell<bool>>, pct: i32) {
    pending.set(pct);
    if scheduled.get() {
        return;
    }
    scheduled.set(true);
    let pending = pending.clone();
    let scheduled = scheduled.clone();
    glib::timeout_add_local_once(Duration::from_millis(80), move || {
        let pct = pending.get();
        let _ = Command::new("brightnessctl")
            .args(["set", &format!("{pct}%")])
            .spawn();
        scheduled.set(false);
    });
}

fn show_confirm(
    actions_box: &GtkBox,
    confirm_row: &GtkBox,
    prompt: &str,
    cmd: &'static [&'static str],
    after: Option<Rc<dyn Fn()>>,
) {
    while let Some(c) = confirm_row.first_child() {
        confirm_row.remove(&c);
    }
    let prompt_l = Label::new(Some(prompt));
    prompt_l.add_css_class("confirm-label");
    prompt_l.set_hexpand(true);
    prompt_l.set_xalign(0.0);
    confirm_row.append(&prompt_l);

    let cancel = Button::with_label("Cancel");
    cancel.add_css_class("shell-btn");
    confirm_row.append(&cancel);

    let ok = Button::with_label("Confirm");
    ok.add_css_class("shell-btn");
    ok.add_css_class("confirm-btn");
    confirm_row.append(&ok);

    actions_box.set_visible(false);
    confirm_row.set_visible(true);

    let actions_c = actions_box.clone();
    let confirm_c = confirm_row.clone();
    cancel.connect_clicked(move |_| {
        actions_c.set_visible(true);
        confirm_c.set_visible(false);
    });

    ok.connect_clicked(move |_| {
        let _ = Command::new(cmd[0]).args(&cmd[1..]).spawn();
        if let Some(f) = &after {
            f();
        }
    });
}

fn reset_confirm(actions_box: &GtkBox, confirm_row: &GtkBox) {
    while let Some(c) = confirm_row.first_child() {
        confirm_row.remove(&c);
    }
    confirm_row.set_visible(false);
    actions_box.set_visible(true);
}

pub fn mount(app: &Application, theme: &SharedTheme) {
    let lock_open = Rc::new(Cell::new(false));
    let root = GtkBox::new(Orientation::Vertical, 6);
    root.set_margin_start(12);
    root.set_margin_end(10);
    root.set_margin_top(8);
    root.set_margin_bottom(6);

    // ----- Quick controls card (revealed above the pill) -----
    let card = GtkBox::new(Orientation::Vertical, 5);
    card.add_css_class("quick-panel");
    card.set_size_request(280, -1);

    // Volume
    let vol_row = GtkBox::new(Orientation::Horizontal, 8);
    vol_row.add_css_class("quick-row");
    let mute_btn = Button::new();
    mute_btn.add_css_class("shell-btn");
    mute_btn.set_tooltip_text(Some("Mute / unmute"));
    let vol_icon = Label::new(Some("󰕾"));
    vol_icon.add_css_class("quick-icon");
    mute_btn.set_child(Some(&vol_icon));
    vol_row.append(&mute_btn);

    let vol_scale = Scale::with_range(Orientation::Horizontal, 0.0, 150.0, 1.0);
    vol_scale.add_css_class("quick-scale");
    vol_scale.set_hexpand(true);
    vol_scale.set_draw_value(false);
    vol_row.append(&vol_scale);

    let vol_val = Label::new(None);
    vol_val.add_css_class("quick-value");
    vol_val.set_width_chars(5);
    vol_val.set_xalign(1.0);
    vol_row.append(&vol_val);
    card.append(&vol_row);

    // Microphone volume
    let mic_row = GtkBox::new(Orientation::Horizontal, 8);
    mic_row.add_css_class("quick-row");
    let mic_mute_btn = Button::new();
    mic_mute_btn.add_css_class("shell-btn");
    mic_mute_btn.set_tooltip_text(Some("Mute / unmute microphone"));
    let mic_icon_lbl = Label::new(Some("󰍬"));
    mic_icon_lbl.add_css_class("quick-icon");
    mic_mute_btn.set_child(Some(&mic_icon_lbl));
    mic_row.append(&mic_mute_btn);

    let mic_scale = Scale::with_range(Orientation::Horizontal, 0.0, 100.0, 1.0);
    mic_scale.add_css_class("quick-scale");
    mic_scale.set_hexpand(true);
    mic_scale.set_draw_value(false);
    mic_row.append(&mic_scale);

    let mic_val = Label::new(None);
    mic_val.add_css_class("quick-value");
    mic_val.set_width_chars(5);
    mic_val.set_xalign(1.0);
    mic_row.append(&mic_val);
    card.append(&mic_row);

    // Brightness
    let bright_row = GtkBox::new(Orientation::Horizontal, 8);
    bright_row.add_css_class("quick-row");
    let bright_icon = Label::new(Some("󰃠"));
    bright_icon.add_css_class("quick-icon");
    let bright_icon_box = GtkBox::new(Orientation::Horizontal, 0);
    bright_icon_box.set_size_request(24, -1);
    bright_icon_box.set_halign(Align::Center);
    bright_icon_box.append(&bright_icon);
    bright_row.append(&bright_icon_box);

    let bright_scale = Scale::with_range(Orientation::Horizontal, 0.0, 100.0, 1.0);
    bright_scale.add_css_class("quick-scale");
    bright_scale.set_hexpand(true);
    bright_scale.set_draw_value(false);
    bright_row.append(&bright_scale);

    let bright_val = Label::new(None);
    bright_val.add_css_class("quick-value");
    bright_val.set_width_chars(5);
    bright_val.set_xalign(1.0);
    bright_row.append(&bright_val);
    card.append(&bright_row);

    // Initial volume/mic/brightness state (fast local reads omitted; populated async on open).
    let updating = Rc::new(Cell::new(false));
    let muted_state = Rc::new(Cell::new(false));
    let mic_muted_state = Rc::new(Cell::new(false));

    let pending_vol = Rc::new(Cell::new(0));
    let vol_scheduled = Rc::new(Cell::new(false));
    {
        let updating = updating.clone();
        let muted_state = muted_state.clone();
        let vol_val = vol_val.clone();
        let vol_icon = vol_icon.clone();
        let pending = pending_vol.clone();
        let scheduled = vol_scheduled.clone();
        vol_scale.connect_value_changed(move |s| {
            let pct = s.value().round() as i32;
            vol_val.set_text(&format!("{pct}%"));
            vol_icon.set_text(sink_icon(s.value() / 100.0, muted_state.get()));
            if updating.get() {
                return;
            }
            debounce_volume(&pending, &scheduled, DEFAULT_SINK, "1.5", pct);
        });
    }
    {
        let refreshing = updating.clone();
        let muted_state = muted_state.clone();
        let vol_scale = vol_scale.clone();
        let vol_val = vol_val.clone();
        let vol_icon = vol_icon.clone();
        mute_btn.connect_clicked(move |_| {
            let refreshing = refreshing.clone();
            let muted_state = muted_state.clone();
            let vol_scale = vol_scale.clone();
            let vol_val = vol_val.clone();
            let vol_icon = vol_icon.clone();
            toggle_mute_async(DEFAULT_SINK, move |level, muted| {
                muted_state.set(muted);
                refreshing.set(true);
                vol_scale.set_value((level * 100.0).round());
                refreshing.set(false);
                vol_val.set_text(&format!("{:.0}%", (level * 100.0).round()));
                vol_icon.set_text(sink_icon(level, muted));
            });
        });
    }

    let pending_mic = Rc::new(Cell::new(0));
    let mic_scheduled = Rc::new(Cell::new(false));
    {
        let updating = updating.clone();
        let mic_muted_state = mic_muted_state.clone();
        let mic_val = mic_val.clone();
        let mic_icon_lbl = mic_icon_lbl.clone();
        let pending = pending_mic.clone();
        let scheduled = mic_scheduled.clone();
        mic_scale.connect_value_changed(move |s| {
            let pct = s.value().round() as i32;
            mic_val.set_text(&format!("{pct}%"));
            mic_icon_lbl.set_text(mic_icon(mic_muted_state.get()));
            if updating.get() {
                return;
            }
            debounce_volume(&pending, &scheduled, DEFAULT_SOURCE, "1.0", pct);
        });
    }
    {
        let refreshing = updating.clone();
        let mic_muted_state = mic_muted_state.clone();
        let mic_scale = mic_scale.clone();
        let mic_val = mic_val.clone();
        let mic_icon_lbl = mic_icon_lbl.clone();
        mic_mute_btn.connect_clicked(move |_| {
            let refreshing = refreshing.clone();
            let mic_muted_state = mic_muted_state.clone();
            let mic_scale = mic_scale.clone();
            let mic_val = mic_val.clone();
            let mic_icon_lbl = mic_icon_lbl.clone();
            toggle_mute_async(DEFAULT_SOURCE, move |level, muted| {
                mic_muted_state.set(muted);
                refreshing.set(true);
                mic_scale.set_value((level * 100.0).round());
                refreshing.set(false);
                mic_val.set_text(&format!("{:.0}%", (level * 100.0).round()));
                mic_icon_lbl.set_text(mic_icon(muted));
            });
        });
    }

    let pending_bright = Rc::new(Cell::new(0));
    let bright_scheduled = Rc::new(Cell::new(false));
    {
        let updating = updating.clone();
        let bright_val = bright_val.clone();
        let pending = pending_bright.clone();
        let scheduled = bright_scheduled.clone();
        bright_scale.connect_value_changed(move |s| {
            let pct = s.value().round() as i32;
            bright_val.set_text(&format!("{pct}%"));
            if updating.get() {
                return;
            }
            debounce_brightness(&pending, &scheduled, pct);
        });
    }

    // ----- Wi-Fi (always created; hidden if unavailable) -----
    let (wifi_row, wifi_icon, wifi_status_l) = quick_icon_row("󰤭", "Wi-Fi", Some("Off"));
    let wifi_sw = Switch::new();
    wifi_sw.add_css_class("quick-switch");
    wifi_sw.set_valign(Align::Center);
    wifi_row.append(&wifi_sw);
    wifi_row.set_visible(false);
    card.append(&wifi_row);
    {
        let icon = wifi_icon.clone();
        let status_l = wifi_status_l.clone();
        let updating = updating.clone();
        wifi_sw.connect_state_set(move |_, active| {
            if updating.get() {
                return glib::Propagation::Proceed;
            }
            let _ = Command::new("nmcli")
                .args(["radio", "wifi", if active { "on" } else { "off" }])
                .spawn();
            icon.set_text(if active { "󰖩" } else { "󰤭" });
            status_l.set_text(if active { "On" } else { "Off" });
            glib::Propagation::Proceed
        });
    }

    // ----- Bluetooth (always created; hidden if unavailable) -----
    let (bt_row, bt_icon, bt_status_l) = quick_icon_row("󰂲", "Bluetooth", Some("Off"));
    let bt_sw = Switch::new();
    bt_sw.add_css_class("quick-switch");
    bt_sw.set_valign(Align::Center);
    bt_row.append(&bt_sw);
    bt_row.set_visible(false);
    card.append(&bt_row);
    {
        let icon = bt_icon.clone();
        let status_l = bt_status_l.clone();
        let updating = updating.clone();
        bt_sw.connect_state_set(move |_, active| {
            if updating.get() {
                return glib::Propagation::Proceed;
            }
            let _ = Command::new("bluetoothctl")
                .args(["power", if active { "on" } else { "off" }])
                .spawn();
            icon.set_text(if active { "󰂯" } else { "󰂲" });
            status_l.set_text(if active { "On" } else { "Off" });
            glib::Propagation::Proceed
        });
    }

    // ----- Do Not Disturb -----
    let dnd_init = crate::modules::notifications::is_dnd();
    let (dnd_row, dnd_icon, dnd_sub) = quick_icon_row(
        if dnd_init { "󰂛" } else { "󰂚" },
        "Do Not Disturb",
        Some(if dnd_init { "Silencing popups" } else { "Off" }),
    );
    let dnd_sw = Switch::new();
    dnd_sw.add_css_class("quick-switch");
    dnd_sw.set_active(dnd_init);
    dnd_sw.set_valign(Align::Center);
    dnd_row.append(&dnd_sw);
    card.append(&dnd_row);
    {
        let icon = dnd_icon.clone();
        let sub = dnd_sub.clone();
        dnd_sw.connect_state_set(move |_, active| {
            crate::modules::notifications::set_dnd(active);
            icon.set_text(if active { "󰂛" } else { "󰂚" });
            sub.set_text(if active { "Silencing popups" } else { "Off" });
            glib::Propagation::Proceed
        });
    }

    let apply_snapshot: Rc<dyn Fn(QuickSnapshot)> = {
        let updating = updating.clone();
        let muted_state = muted_state.clone();
        let vol_scale = vol_scale.clone();
        let vol_val = vol_val.clone();
        let vol_icon = vol_icon.clone();
        let mic_muted_state = mic_muted_state.clone();
        let mic_scale = mic_scale.clone();
        let mic_val = mic_val.clone();
        let mic_icon_lbl = mic_icon_lbl.clone();
        let bright_scale = bright_scale.clone();
        let bright_val = bright_val.clone();
        let wifi_row = wifi_row.clone();
        let wifi_icon = wifi_icon.clone();
        let wifi_status_l = wifi_status_l.clone();
        let wifi_sw = wifi_sw.clone();
        let bt_row = bt_row.clone();
        let bt_icon = bt_icon.clone();
        let bt_status_l = bt_status_l.clone();
        let bt_sw = bt_sw.clone();
        Rc::new(move |snap: QuickSnapshot| {
            updating.set(true);
            if let Some((level, muted)) = snap.sink {
                muted_state.set(muted);
                vol_scale.set_value((level * 100.0).round());
                vol_icon.set_text(sink_icon(level, muted));
                vol_val.set_text(&format!("{:.0}%", (level * 100.0).round()));
            }
            if let Some((level, muted)) = snap.source {
                mic_muted_state.set(muted);
                mic_scale.set_value((level * 100.0).round());
                mic_icon_lbl.set_text(mic_icon(muted));
                mic_val.set_text(&format!("{:.0}%", (level * 100.0).round()));
            }
            if let Some(pct) = snap.brightness {
                bright_scale.set_value(pct as f64);
                bright_val.set_text(&format!("{pct}%"));
            }
            if let Some((enabled, ssid)) = snap.wifi {
                wifi_row.set_visible(true);
                wifi_icon.set_text(if enabled { "󰖩" } else { "󰤭" });
                let sub = ssid.unwrap_or_else(|| if enabled { "On".into() } else { "Off".into() });
                wifi_status_l.set_text(&sub);
                wifi_sw.set_active(enabled);
            } else {
                wifi_row.set_visible(false);
            }
            if let Some(powered) = snap.bt {
                bt_row.set_visible(true);
                bt_icon.set_text(if powered { "󰂯" } else { "󰂲" });
                bt_status_l.set_text(if powered { "On" } else { "Off" });
                bt_sw.set_active(powered);
            } else {
                bt_row.set_visible(false);
            }
            updating.set(false);
        })
    };

    let refresh_all_async: Rc<dyn Fn()> = {
        let apply_snapshot = apply_snapshot.clone();
        Rc::new(move || {
            let (tx, rx) = std::sync::mpsc::channel::<QuickSnapshot>();
            std::thread::spawn(move || {
                let _ = tx.send(collect_snapshot());
            });
            let apply_snapshot = apply_snapshot.clone();
            glib::timeout_add_local(Duration::from_millis(25), move || match rx.try_recv() {
                Ok(snap) => {
                    apply_snapshot(snap);
                    glib::ControlFlow::Break
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => glib::ControlFlow::Break,
                Err(std::sync::mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
            });
        })
    };
    refresh_all_async();

    card.append(&Separator::new(Orientation::Horizontal));

    // ----- Power actions -----
    let actions_box = GtkBox::new(Orientation::Vertical, 2);
    let confirm_row = GtkBox::new(Orientation::Horizontal, 6);
    confirm_row.add_css_class("confirm-row");
    confirm_row.set_visible(false);
    // Filled in once the panel's close handler exists, so acting on a power
    // action also collapses the panel.
    let action_close_slot: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::new(RefCell::new(None));
    let actions: [(&str, &str, &'static [&'static str]); 5] = [
        (" Lock", "Lock now?", &["swaylock"]),
        ("󰍃 Logout", "Logout from niri?", &["niri", "msg", "action", "quit"]),
        ("󰤄 Suspend", "Suspend the system?", &["systemctl", "suspend"]),
        (" Reboot", "Reboot the system?", &["systemctl", "reboot"]),
        ("⏻ Shutdown", "Shut down the system?", &["systemctl", "poweroff"]),
    ];
    for (label, prompt, cmd) in actions {
        let item = Button::new();
        item.add_css_class("shell-btn");
        item.add_css_class("power-action");
        item.set_halign(Align::Fill);
        let item_label = Label::new(Some(label));
        item_label.set_xalign(0.0);
        item_label.set_hexpand(true);
        item.set_child(Some(&item_label));
        if label.contains("Lock") {
            let slot = action_close_slot.clone();
            item.connect_clicked(move |_| {
                let _ = Command::new(cmd[0]).args(&cmd[1..]).spawn();
                if let Some(f) = slot.borrow().as_ref() {
                    f();
                }
            });
        } else {
            let actions_c = actions_box.clone();
            let confirm_c = confirm_row.clone();
            let slot = action_close_slot.clone();
            item.connect_clicked(move |_| {
                let after: Option<Rc<dyn Fn()>> = slot.borrow().as_ref().cloned();
                show_confirm(&actions_c, &confirm_c, prompt, cmd, after);
            });
        }
        actions_box.append(&item);
    }
    card.append(&actions_box);
    card.append(&confirm_row);

    let panel_revealer = Revealer::new();
    panel_revealer.set_transition_type(RevealerTransitionType::SlideUp);
    panel_revealer.set_transition_duration(170);
    panel_revealer.set_reveal_child(false);
    panel_revealer.set_child(Some(&card));
    // A hidden vertical revealer still reports its child's width, stretching
    // the collapsed bottom-right notch to the full quick-settings width.
    // Hide the revealer until opened so the collapsed pill stays compact.
    panel_revealer.set_visible(false);
    root.append(&panel_revealer);

    // ----- Always-visible pill: battery + power button -----
    let pill = GtkBox::new(Orientation::Horizontal, 2);
    pill.set_halign(Align::End);
    let battery = Label::new(None);
    battery.add_css_class("battery-label");
    pill.append(&battery);

    let trigger = Button::with_label("⏻");
    trigger.add_css_class("shell-btn");
    trigger.add_css_class("power-btn");
    trigger.set_tooltip_text(Some("Quick settings & power"));
    pill.append(&trigger);
    root.append(&pill);

    let update_battery = {
        let battery = battery.clone();
        move || match read_battery() {
            Some((cap, status)) => {
                battery.set_text(&battery_text(cap, &status));
                battery.set_tooltip_text(Some(&format!("Battery: {cap}% ({status})")));
                battery.set_visible(true);
            }
            None => {
                battery.set_visible(false);
            }
        }
    };
    update_battery();
    glib::timeout_add_seconds_local(10, move || {
        update_battery();
        glib::ControlFlow::Continue
    });

    let notch = spawn_notch(
        app,
        theme,
        NotchConfig {
            namespace: "niri-shell-power",
            shape: NotchShape::PowerNotch,
            anchors: &[Edge::Bottom, Edge::Right],
            margins: &[],
            keyboard: KeyboardMode::OnDemand,
            auto_hide: true,
        },
        &root,
        lock_open.clone(),
    );

    let open = Rc::new(Cell::new(false));
    let open_since = Rc::new(Cell::new(Instant::now() - Duration::from_secs(5)));
    let close_slot: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::new(RefCell::new(None));
    let backdrop = spawn_backdrop(
        app,
        {
            let slot = close_slot.clone();
            Rc::new(move || {
                if let Some(f) = slot.borrow().as_ref() {
                    f();
                }
            })
        },
    );

    let hide_timer: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));

    let close_panel: Rc<dyn Fn()> = {
        let open = open.clone();
        let revealer = panel_revealer.clone();
        let notch = notch.clone();
        let lock_open = lock_open.clone();
        let backdrop = backdrop.clone();
        let actions_box = actions_box.clone();
        let confirm_row = confirm_row.clone();
        let trigger = trigger.clone();
        let hide_timer = hide_timer.clone();
        Rc::new(move || {
            if !open.replace(false) {
                return;
            }
            if let Some(id) = hide_timer.borrow_mut().take() {
                id.remove();
            }
            revealer.set_reveal_child(false);
            notch.window.set_keyboard_mode(KeyboardMode::OnDemand);
            lock_open.set(false);
            backdrop.hide();
            notch.set_revealed(false);
            trigger.remove_css_class("active");
            reset_confirm(&actions_box, &confirm_row);
            // Collapse the notch back to the compact pill once the slide-up
            // transition finishes.
            let revealer_t = revealer.clone();
            let open_t = open.clone();
            let timer_t = hide_timer.clone();
            let id = glib::timeout_add_local_once(Duration::from_millis(190), move || {
                *timer_t.borrow_mut() = None;
                if !open_t.get() {
                    revealer_t.set_visible(false);
                }
            });
            *hide_timer.borrow_mut() = Some(id);
        })
    };
    *close_slot.borrow_mut() = Some(close_panel.clone());
    *action_close_slot.borrow_mut() = Some(close_panel.clone());

    let open_panel: Rc<dyn Fn()> = {
        let open = open.clone();
        let open_since = open_since.clone();
        let revealer = panel_revealer.clone();
        let notch = notch.clone();
        let lock_open = lock_open.clone();
        let backdrop = backdrop.clone();
        let actions_box = actions_box.clone();
        let confirm_row = confirm_row.clone();
        let trigger = trigger.clone();
        let refresh_all_async = refresh_all_async.clone();
        let hide_timer = hide_timer.clone();
        Rc::new(move || {
            if let Some(id) = hide_timer.borrow_mut().take() {
                id.remove();
            }
            open.set(true);
            open_since.set(Instant::now());
            reset_confirm(&actions_box, &confirm_row);
            refresh_all_async();
            lock_open.set(true);
            notch.set_revealed(true);
            backdrop.show();
            revealer.set_visible(true);
            revealer.set_reveal_child(true);
            notch.window.set_keyboard_mode(KeyboardMode::Exclusive);
            trigger.add_css_class("active");
            let _ = trigger.grab_focus();
        })
    };

    {
        let open = open.clone();
        let open_panel = open_panel.clone();
        let close_panel = close_panel.clone();
        trigger.connect_clicked(move |_| {
            if open.get() {
                close_panel();
            } else {
                open_panel();
            }
        });
    }

    let key_ctrl = EventControllerKey::new();
    key_ctrl.set_propagation_phase(PropagationPhase::Capture);
    {
        let open = open.clone();
        let close_panel = close_panel.clone();
        key_ctrl.connect_key_pressed(move |_, key, _, _| {
            if key == gdk::Key::Escape && open.get() {
                close_panel();
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
    }
    notch.window.add_controller(key_ctrl);

    {
        let open = open.clone();
        let open_since = open_since.clone();
        let close_panel = close_panel.clone();
        crate::niri::subscribe_focus_changes(move |_| {
            if open.get() && open_since.get().elapsed() > Duration::from_millis(250) {
                close_panel();
            }
        });
    }
}
