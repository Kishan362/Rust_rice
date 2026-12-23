use crate::audio::{mic_icon, read_volume, sink_icon, DEFAULT_SINK, DEFAULT_SOURCE};
use crate::theme::{SharedTheme, GLASS_SHADOW_EXTENT_PX};
use gtk4::prelude::*;
use gtk4::{glib, Application, Box as GtkBox, Label, Orientation, ProgressBar};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use std::cell::RefCell;
use std::process::Command;
use std::rc::Rc;
use std::time::Duration;

struct OsdUi {
    window: gtk4::ApplicationWindow,
    icon: Label,
    label: Label,
    bar: ProgressBar,
    timer: Rc<RefCell<Option<glib::SourceId>>>,
}

thread_local! {
    static OSD: RefCell<Option<OsdUi>> = const { RefCell::new(None) };
}

pub fn mount(app: &Application, _theme: &SharedTheme) {
    let window = gtk4::ApplicationWindow::builder()
        .application(app)
        .default_width(1)
        .default_height(1)
        .build();
    window.add_css_class("osd-window");
    window.init_layer_shell();
    window.set_namespace(Some("niri-shell-osd"));
    window.set_layer(Layer::Overlay);
    window.set_exclusive_zone(0);
    window.set_keyboard_mode(KeyboardMode::None);
    window.set_anchor(Edge::Bottom, true);
    // Combined with the pill's bottom margin below, keeps the pill 64 px above
    // the screen edge while reserving room for its drop shadow.
    window.set_margin(Edge::Bottom, 34);

    let pill = GtkBox::new(Orientation::Horizontal, 12);
    pill.add_css_class("glass-surface");
    pill.add_css_class("osd-pill");
    pill.set_halign(gtk4::Align::Center);
    // Leave space inside the transparent layer window so the glass shadow fades out.
    let shadow = GLASS_SHADOW_EXTENT_PX;
    pill.set_margin_start(shadow);
    pill.set_margin_end(shadow);
    pill.set_margin_top(shadow - 4);
    pill.set_margin_bottom(shadow + 4);

    let icon = Label::new(None);
    icon.add_css_class("osd-icon");
    pill.append(&icon);

    let bar = ProgressBar::new();
    bar.add_css_class("osd-bar");
    bar.set_valign(gtk4::Align::Center);
    bar.set_hexpand(true);
    bar.set_size_request(170, -1);
    pill.append(&bar);

    let label = Label::new(None);
    label.add_css_class("osd-value");
    label.set_width_chars(5);
    label.set_xalign(1.0);
    pill.append(&label);

    window.set_child(Some(&pill));
    window.set_visible(false);

    OSD.with(|o| {
        *o.borrow_mut() = Some(OsdUi {
            window,
            icon,
            label,
            bar,
            timer: Rc::new(RefCell::new(None)),
        });
    });
}

fn show_osd(icon_text: &str, value_text: &str, fraction: f64) {
    OSD.with(|o| {
        let borrow = o.borrow();
        let Some(ui) = borrow.as_ref() else {
            return;
        };
        ui.icon.set_text(icon_text);
        ui.label.set_text(value_text);
        ui.bar.set_fraction(fraction.clamp(0.0, 1.0));
        ui.window.present();

        if let Some(id) = ui.timer.borrow_mut().take() {
            id.remove();
        }
        let win = ui.window.clone();
        let timer = ui.timer.clone();
        let id = glib::timeout_add_local_once(Duration::from_millis(1500), move || {
            *timer.borrow_mut() = None;
            win.set_visible(false);
        });
        *ui.timer.borrow_mut() = Some(id);
    });
}

fn run_wpctl(args: &[&str]) {
    let _ = Command::new("wpctl").args(args).status();
}

fn show_volume(target: &str, mic: bool) {
    let Some(st) = read_volume(target) else {
        return;
    };
    let pct = (st.level * 100.0).round() as i32;
    let icon = if mic {
        mic_icon(st.muted)
    } else {
        sink_icon(st.level, st.muted)
    };
    if st.muted {
        show_osd(icon, "Muted", 0.0);
    } else {
        show_osd(icon, &format!("{pct}%"), st.level.clamp(0.0, 1.0));
    }
}

fn read_brightness() -> Option<f64> {
    let cur = Command::new("brightnessctl").arg("get").output().ok()?;
    let max = Command::new("brightnessctl").arg("max").output().ok()?;
    let cur: f64 = String::from_utf8_lossy(&cur.stdout).trim().parse().ok()?;
    let max: f64 = String::from_utf8_lossy(&max.stdout).trim().parse().ok()?;
    if max <= 0.0 {
        None
    } else {
        Some((cur / max).clamp(0.0, 1.0))
    }
}

fn show_brightness() {
    let Some(frac) = read_brightness() else {
        return;
    };
    let pct = (frac * 100.0).round() as i32;
    let icon = if pct < 34 {
        "󰃞"
    } else if pct < 67 {
        "󰃟"
    } else {
        "󰃠"
    };
    show_osd(icon, &format!("{pct}%"), frac);
}

/// Handle OSD-related CLI commands forwarded from niri keybindings.
/// Returns true when `arg` was recognized.
pub fn handle_cli(arg: &str) -> bool {
    match arg.trim().to_ascii_lowercase().as_str() {
        "volume-up" => {
            run_wpctl(&["set-volume", "-l", "1.5", DEFAULT_SINK, "5%+"]);
            show_volume(DEFAULT_SINK, false);
            true
        }
        "volume-down" => {
            run_wpctl(&["set-volume", DEFAULT_SINK, "5%-"]);
            show_volume(DEFAULT_SINK, false);
            true
        }
        "volume-mute" => {
            run_wpctl(&["set-mute", DEFAULT_SINK, "toggle"]);
            show_volume(DEFAULT_SINK, false);
            true
        }
        "mic-mute" => {
            run_wpctl(&["set-mute", DEFAULT_SOURCE, "toggle"]);
            show_volume(DEFAULT_SOURCE, true);
            true
        }
        "brightness-up" => {
            let _ = Command::new("brightnessctl").args(["set", "+5%"]).status();
            show_brightness();
            true
        }
        "brightness-down" => {
            let _ = Command::new("brightnessctl").args(["set", "5%-"]).status();
            show_brightness();
            true
        }
        _ => false,
    }
}
