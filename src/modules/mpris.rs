use crate::layer::{spawn_notch, NotchConfig, NotchShape};
use crate::theme::SharedTheme;
use gtk4::prelude::*;
use gtk4::{glib, Application, Box as GtkBox, Button, Label, Orientation};
use gtk4_layer_shell::{Edge, KeyboardMode};
use std::cell::RefCell;
use std::process::Command;
use std::rc::Rc;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

#[derive(Clone, PartialEq, Eq)]
struct MediaState {
    title: String,
    artist: String,
    playing: bool,
}

fn read_media_state() -> Option<MediaState> {
    let status_out = Command::new("playerctl").arg("status").output().ok()?;
    if !status_out.status.success() {
        return None;
    }
    let status = String::from_utf8_lossy(&status_out.stdout)
        .trim()
        .to_string();
    if status.is_empty() || status.eq_ignore_ascii_case("Stopped") {
        return None;
    }
    let playing = status.eq_ignore_ascii_case("Playing");

    let meta = Command::new("playerctl")
        .args(["metadata", "--format", "{{title}}\t{{artist}}"])
        .output()
        .ok()?;
    if !meta.status.success() {
        return None;
    }
    let line = String::from_utf8_lossy(&meta.stdout);
    let (title, artist) = line
        .trim()
        .split_once('\t')
        .map(|(t, a)| (t.trim().to_string(), a.trim().to_string()))
        .unwrap_or_else(|| (line.trim().to_string(), String::new()));
    if title.is_empty() {
        return None;
    }
    Some(MediaState {
        title,
        artist,
        playing,
    })
}

pub fn mount(app: &Application, theme: &SharedTheme) {
    let container = GtkBox::new(Orientation::Horizontal, 6);
    container.add_css_class("mpris-box");
    container.set_margin_start(10);
    container.set_margin_end(8);
    container.set_margin_top(6);
    container.set_margin_bottom(6);

    let icon = Label::new(Some("󰎆"));
    icon.add_css_class("mpris-icon");
    container.append(&icon);

    let text = GtkBox::new(Orientation::Vertical, 0);
    text.set_hexpand(true);
    let title = Label::new(None);
    title.add_css_class("mpris-title");
    title.set_xalign(0.0);
    title.set_width_chars(24);
    title.set_max_width_chars(24);
    title.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    let artist = Label::new(None);
    artist.add_css_class("mpris-artist");
    artist.set_xalign(0.0);
    artist.set_width_chars(24);
    artist.set_max_width_chars(24);
    artist.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    artist.set_visible(false);
    text.append(&title);
    text.append(&artist);
    container.append(&text);

    let prev = Button::with_label("󰒮");
    let play = Button::with_label("󰐊");
    let next = Button::with_label("󰒭");
    prev.set_tooltip_text(Some("Previous"));
    play.set_tooltip_text(Some("Play/Pause"));
    next.set_tooltip_text(Some("Next"));
    for b in [&prev, &play, &next] {
        b.add_css_class("shell-btn");
        b.add_css_class("mpris-btn");
        container.append(b);
    }
    play.add_css_class("mpris-play");

    prev.connect_clicked(|_| {
        let _ = Command::new("playerctl").arg("previous").spawn();
    });
    next.connect_clicked(|_| {
        let _ = Command::new("playerctl").arg("next").spawn();
    });
    {
        let play_btn = play.clone();
        play.connect_clicked(move |_| {
            let is_pause_icon = play_btn.label().as_deref() == Some("󰏤");
            let _ = Command::new("playerctl").arg("play-pause").spawn();
            play_btn.set_label(if is_pause_icon { "󰐊" } else { "󰏤" });
        });
    }

    let notch = spawn_notch(
        app,
        theme,
        NotchConfig {
            namespace: "niri-shell-mpris",
            shape: NotchShape::TopLeftNotch,
            anchors: &[Edge::Top, Edge::Left],
            margins: &[],
            keyboard: KeyboardMode::OnDemand,
            auto_hide: true,
        },
        &container,
        Rc::new(std::cell::Cell::new(false)),
    );

    let (tx, rx) = mpsc::channel::<Option<MediaState>>();
    thread::spawn(move || {
        let mut last: Option<Option<MediaState>> = None;
        loop {
            let snap = read_media_state();
            if last.as_ref() != Some(&snap) {
                last = Some(snap.clone());
                if tx.send(snap).is_err() {
                    break;
                }
            }
            thread::sleep(Duration::from_millis(1000));
        }
    });

    let last_track: Rc<RefCell<Option<(String, String)>>> = Rc::new(RefCell::new(None));
    let win = notch.window.clone();
    glib::timeout_add_local(Duration::from_millis(100), move || {
        while let Ok(snap) = rx.try_recv() {
            match snap {
                Some(media) => {
                    let track = (media.title.clone(), media.artist.clone());
                    let new_track = last_track.borrow().as_ref() != Some(&track);
                    title.set_text(&media.title);
                    artist.set_text(&media.artist);
                    artist.set_visible(!media.artist.is_empty());
                    play.set_label(if media.playing { "󰏤" } else { "󰐊" });
                    if !win.is_visible() {
                        win.present();
                    }
                    if new_track {
                        notch.peek(Duration::from_millis(2600));
                    }
                    *last_track.borrow_mut() = Some(track);
                }
                None => {
                    win.set_visible(false);
                    *last_track.borrow_mut() = None;
                }
            }
        }
        glib::ControlFlow::Continue
    });
}
