use gtk4::prelude::*;
use gtk4::{
    glib, pango, Application, ApplicationWindow, Box as GtkBox, Button, GestureClick, Image,
    Label, Orientation, Picture,
};
use gtk4_layer_shell::{Edge, KeyboardMode, LayerShell};
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;
use zbus::zvariant::OwnedValue;

const BUS_NAME: &str = "org.freedesktop.Notifications";
const OBJECT_PATH: &str = "/org/freedesktop/Notifications";
const MAX_VISIBLE: usize = 4;
const MAX_HISTORY: usize = 60;
const DEFAULT_TIMEOUT_MS: u64 = 5000;

#[derive(Clone)]
pub struct Notif {
    pub id: u32,
    pub app_name: String,
    pub app_icon: String,
    pub summary: String,
    pub body: String,
    /// (action key, human label) pairs.
    pub actions: Vec<(String, String)>,
    pub urgency: u8,
    pub expire_timeout: i32,
    pub time: String,
}

thread_local! {
    static HISTORY: RefCell<Vec<Notif>> = const { RefCell::new(Vec::new()) };
    static HISTORY_LISTENER: RefCell<Option<Rc<dyn Fn()>>> = const { RefCell::new(None) };
    static DND: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static UNREAD: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub fn is_dnd() -> bool {
    DND.with(|d| d.get())
}

pub fn set_dnd(enabled: bool) {
    DND.with(|d| d.set(enabled));
}

pub fn unread_count() -> usize {
    UNREAD.with(|u| u.get())
}

pub fn mark_all_read() {
    UNREAD.with(|u| u.set(0));
    notify_history_listener();
}

pub fn history() -> Vec<Notif> {
    HISTORY.with(|h| h.borrow().clone())
}

pub fn clear_history() {
    HISTORY.with(|h| h.borrow_mut().clear());
    UNREAD.with(|u| u.set(0));
    notify_history_listener();
}

pub fn set_history_listener(f: Rc<dyn Fn()>) {
    HISTORY_LISTENER.with(|l| *l.borrow_mut() = Some(f));
}

fn notify_history_listener() {
    HISTORY_LISTENER.with(|l| {
        if let Some(f) = l.borrow().as_ref() {
            f();
        }
    });
}

fn push_history(n: &Notif) {
    let mut replaced = false;
    HISTORY.with(|h| {
        let mut h = h.borrow_mut();
        if let Some(pos) = h.iter().position(|x| x.id == n.id) {
            h.remove(pos);
            replaced = true;
        }
        h.insert(0, n.clone());
        h.truncate(MAX_HISTORY);
    });
    if !replaced {
        UNREAD.with(|u| u.set(u.get().saturating_add(1).min(MAX_HISTORY)));
    }
    notify_history_listener();
}

// ---------------------------------------------------------------------------
// D-Bus side
// ---------------------------------------------------------------------------

enum Event {
    Notify(Notif),
    Close(u32),
}

enum Cmd {
    Closed { id: u32, reason: u32 },
    Action { id: u32, key: String },
}

struct NotifyIface {
    next_id: Arc<AtomicU32>,
    to_main: Mutex<mpsc::Sender<Event>>,
}

#[zbus::interface(name = "org.freedesktop.Notifications")]
impl NotifyIface {
    #[zbus(name = "Notify")]
    #[allow(clippy::too_many_arguments)]
    fn notify(
        &self,
        app_name: String,
        replaces_id: u32,
        app_icon: String,
        summary: String,
        body: String,
        actions: Vec<String>,
        hints: HashMap<String, OwnedValue>,
        expire_timeout: i32,
    ) -> u32 {
        let mut urgency = 1u8;
        if let Some(v) = hints.get("urgency") {
            if let Ok(u) = v.downcast_ref::<u8>() {
                urgency = u;
            }
        }
        let mut icon = app_icon;
        if icon.is_empty() {
            if let Some(v) = hints.get("desktop-entry") {
                if let Ok(s) = v.downcast_ref::<&str>() {
                    icon = (*s).to_string();
                }
            }
        }
        let id = if replaces_id != 0 {
            self.next_id
                .fetch_max(replaces_id.saturating_add(1), Ordering::Relaxed);
            replaces_id
        } else {
            self.next_id.fetch_add(1, Ordering::Relaxed)
        };
        let pairs: Vec<(String, String)> = actions
            .chunks(2)
            .filter_map(|c| {
                if c.len() == 2 {
                    Some((c[0].clone(), c[1].clone()))
                } else {
                    None
                }
            })
            .collect();
        let received = chrono::Local::now().format("%H:%M").to_string();
        let notif = Notif {
            id,
            app_name,
            app_icon: icon,
            summary,
            body,
            actions: pairs,
            urgency,
            expire_timeout,
            time: received,
        };
        if let Ok(tx) = self.to_main.lock() {
            let _ = tx.send(Event::Notify(notif));
        }
        id
    }

    #[zbus(name = "CloseNotification")]
    fn close_notification(&self, id: u32) {
        if let Ok(tx) = self.to_main.lock() {
            let _ = tx.send(Event::Close(id));
        }
    }

    #[zbus(name = "GetCapabilities")]
    fn get_capabilities(&self) -> Vec<String> {
        vec![
            "body".into(),
            "body-markup".into(),
            "actions".into(),
            "icon-static".into(),
            "persistence".into(),
        ]
    }

    #[zbus(name = "GetServerInformation")]
    fn get_server_information(&self) -> (String, String, String, String) {
        (
            "niri-notch-shell".into(),
            "niri-notch-shell".into(),
            env!("CARGO_PKG_VERSION").into(),
            "1.2".into(),
        )
    }
}

fn spawn_server(
    to_main: mpsc::Sender<Event>,
    mut cmd_rx: tokio::sync::mpsc::UnboundedReceiver<Cmd>,
) {
    std::thread::Builder::new()
        .name("notif-dbus".into())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => {
                    eprintln!("notifications: failed to start tokio runtime: {e}");
                    return;
                }
            };
            rt.block_on(async move {
                let next_id = Arc::new(AtomicU32::new(1));
                loop {
                    let iface = NotifyIface {
                        next_id: next_id.clone(),
                        to_main: Mutex::new(to_main.clone()),
                    };
                    let built = match zbus::connection::Builder::session() {
                        Ok(b) => match b.name(BUS_NAME) {
                            Ok(b) => match b.serve_at(OBJECT_PATH, iface) {
                                Ok(b) => b.build().await,
                                Err(e) => Err(e),
                            },
                            Err(e) => Err(e),
                        },
                        Err(e) => Err(e),
                    };
                    match built {
                        Ok(conn) => {
                            eprintln!("notifications: serving {BUS_NAME}");
                            while let Some(cmd) = cmd_rx.recv().await {
                                match cmd {
                                    Cmd::Closed { id, reason } => {
                                        let _ = conn
                                            .emit_signal(
                                                None::<&str>,
                                                OBJECT_PATH,
                                                BUS_NAME,
                                                "NotificationClosed",
                                                &(id, reason),
                                            )
                                            .await;
                                    }
                                    Cmd::Action { id, key } => {
                                        let _ = conn
                                            .emit_signal(
                                                None::<&str>,
                                                OBJECT_PATH,
                                                BUS_NAME,
                                                "ActionInvoked",
                                                &(id, key),
                                            )
                                            .await;
                                    }
                                }
                            }
                            break;
                        }
                        Err(e) => {
                            eprintln!("notifications: cannot own {BUS_NAME}: {e}; retrying");
                            tokio::time::sleep(Duration::from_secs(2)).await;
                        }
                    }
                }
            });
        })
        .expect("spawn notif-dbus thread");
}

// ---------------------------------------------------------------------------
// GTK toast UI
// ---------------------------------------------------------------------------

struct ActiveToast {
    id: u32,
    card: GtkBox,
    timer: Option<glib::SourceId>,
}

struct Ui {
    win: ApplicationWindow,
    stack: GtkBox,
    entries: RefCell<VecDeque<ActiveToast>>,
    cmd_tx: tokio::sync::mpsc::UnboundedSender<Cmd>,
}

impl Ui {
    fn hide_if_empty(&self) {
        if self.entries.borrow().is_empty() {
            self.win.set_visible(false);
        }
    }

    fn remove_entry(self: &Rc<Self>, id: u32, closed_reason: Option<u32>) {
        let removed = {
            let mut entries = self.entries.borrow_mut();
            entries
                .iter()
                .position(|e| e.id == id)
                .map(|pos| entries.remove(pos).unwrap())
        };
        if let Some(entry) = removed {
            if let Some(timer) = entry.timer {
                timer.remove();
            }
            entry.card.unparent();
            if let Some(reason) = closed_reason {
                let _ = self.cmd_tx.send(Cmd::Closed { id, reason });
            }
        }
        self.hide_if_empty();
    }

    fn dismiss(self: &Rc<Self>, id: u32) {
        self.remove_entry(id, Some(2));
    }

    fn expire(self: &Rc<Self>, id: u32) {
        self.remove_entry(id, Some(1));
    }

    fn close_from_client(self: &Rc<Self>, id: u32) {
        self.remove_entry(id, Some(3));
    }

    fn invoke(self: &Rc<Self>, id: u32, key: &str) {
        let _ = self.cmd_tx.send(Cmd::Action {
            id,
            key: key.to_string(),
        });
        self.remove_entry(id, Some(2));
    }

    fn show(self: &Rc<Self>, n: Notif) {
        push_history(&n);

        // In Do Not Disturb mode, suppress pop-up toasts while keeping history.
        if is_dnd() {
            return;
        }

        // Replaces_id: drop the previous toast with this id without emitting Closed.
        let exists = self.entries.borrow().iter().any(|e| e.id == n.id);
        if exists {
            self.remove_entry(n.id, None);
        }

        let card = build_card(self, &n);
        let timer = if n.expire_timeout == 0 || n.urgency >= 2 {
            None
        } else {
            let ms = if n.expire_timeout < 0 {
                DEFAULT_TIMEOUT_MS
            } else {
                n.expire_timeout as u64
            };
            let ui_c = self.clone();
            let id = n.id;
            Some(glib::timeout_add_local_once(Duration::from_millis(ms), move || {
                ui_c.expire(id);
            }))
        };

        self.stack.prepend(&card);
        self.entries.borrow_mut().push_front(ActiveToast {
            id: n.id,
            card,
            timer,
        });

        // Keep at most MAX_VISIBLE toasts on screen; drop the oldest.
        loop {
            let overflow = {
                let entries = self.entries.borrow();
                if entries.len() > MAX_VISIBLE {
                    entries.back().map(|e| e.id)
                } else {
                    None
                }
            };
            match overflow {
                Some(old_id) => self.remove_entry(old_id, Some(2)),
                None => break,
            }
        }

        if !self.win.is_visible() {
            self.win.present();
        }
    }
}

fn build_icon(n: &Notif) -> gtk4::Widget {
    let icon = n.app_icon.trim();
    if icon.starts_with('/') && std::path::Path::new(icon).is_file() {
        let pic = Picture::for_filename(icon);
        pic.set_content_fit(gtk4::ContentFit::Contain);
        pic.set_size_request(26, 26);
        return pic.upcast();
    }
    let name = if icon.is_empty() {
        // Try the app name as an icon name, then fall back to a generic bell.
        let guess = n.app_name.trim().to_lowercase().replace(' ', "-");
        if !guess.is_empty() && gtk4::IconTheme::for_display(&gtk4::gdk::Display::default().unwrap())
            .has_icon(&guess)
        {
            guess
        } else {
            "preferences-system-notifications-symbolic".into()
        }
    } else {
        icon.to_string()
    };
    let img = Image::from_icon_name(&name);
    img.set_pixel_size(26);
    img.upcast()
}

fn clickable<W: IsA<gtk4::Widget>>(widget: &W, ui: &Rc<Ui>, n: &Notif) {
    let click = GestureClick::new();
    let ui_c = ui.clone();
    let id = n.id;
    let default_key = n
        .actions
        .iter()
        .find(|(k, _)| k == "default")
        .map(|(k, _)| k.clone());
    click.connect_pressed(move |_, _, _, _| match &default_key {
        Some(key) => ui_c.invoke(id, key),
        None => ui_c.dismiss(id),
    });
    widget.add_controller(click);
}

fn build_card(ui: &Rc<Ui>, n: &Notif) -> GtkBox {
    let card = GtkBox::new(Orientation::Vertical, 6);
    card.add_css_class("glass-surface");
    card.add_css_class("notif-card");
    if n.urgency >= 2 {
        card.add_css_class("notif-critical");
    }

    let header = GtkBox::new(Orientation::Horizontal, 8);
    let icon = build_icon(n);
    icon.set_valign(gtk4::Align::Start);
    header.append(&icon);

    let title_col = GtkBox::new(Orientation::Vertical, 0);
    title_col.set_hexpand(true);
    let app_line = Label::new(Some(&format!(
        "{}  ·  {}",
        if n.app_name.is_empty() {
            "Notification"
        } else {
            n.app_name.as_str()
        },
        n.time
    )));
    app_line.add_css_class("notif-app");
    app_line.set_xalign(0.0);
    app_line.set_ellipsize(pango::EllipsizeMode::End);
    title_col.append(&app_line);
    let summary = Label::new(Some(&n.summary));
    summary.add_css_class("notif-summary");
    summary.set_xalign(0.0);
    summary.set_ellipsize(pango::EllipsizeMode::End);
    title_col.append(&summary);
    clickable(&summary, ui, n);
    header.append(&title_col);

    let close = Button::with_label("✕");
    close.add_css_class("shell-btn");
    close.add_css_class("notif-close");
    close.set_valign(gtk4::Align::Start);
    close.set_tooltip_text(Some("Dismiss"));
    {
        let ui_c = ui.clone();
        let id = n.id;
        close.connect_clicked(move |_| ui_c.dismiss(id));
    }
    header.append(&close);
    card.append(&header);

    if !n.body.trim().is_empty() {
        let body = Label::new(None);
        body.add_css_class("notif-body");
        body.set_xalign(0.0);
        body.set_wrap(true);
        body.set_wrap_mode(pango::WrapMode::WordChar);
        body.set_max_width_chars(40);
        if pango::parse_markup(&n.body, '\0').is_ok() {
            body.set_markup(&n.body);
        } else {
            body.set_text(&n.body);
        }
        clickable(&body, ui, n);
        card.append(&body);
    }

    if !n.actions.is_empty() {
        let act_row = GtkBox::new(Orientation::Horizontal, 6);
        act_row.set_halign(gtk4::Align::End);
        for (key, label) in &n.actions {
            let b = Button::with_label(label);
            b.add_css_class("notif-action");
            let ui_c = ui.clone();
            let id = n.id;
            let key_c = key.clone();
            b.connect_clicked(move |_| ui_c.invoke(id, &key_c));
            act_row.append(&b);
        }
        card.append(&act_row);
    }

    card
}

pub fn mount(app: &Application, _theme: &crate::theme::SharedTheme) {
    let (ev_tx, ev_rx) = mpsc::channel::<Event>();
    let (cmd_tx, cmd_rx) = tokio::sync::mpsc::unbounded_channel::<Cmd>();
    spawn_server(ev_tx, cmd_rx);

    let win = ApplicationWindow::builder()
        .application(app)
        .default_width(348)
        .default_height(1)
        .build();
    win.add_css_class("notif-window");
    win.init_layer_shell();
    win.set_namespace(Some("niri-shell-notifications"));
    win.set_layer(gtk4_layer_shell::Layer::Overlay);
    win.set_anchor(Edge::Top, true);
    win.set_anchor(Edge::Right, true);
    // Small window margin pairs with `.notif-stack` padding (down-left shadow
    // room) so glass shadows aren't clipped while keeping cards ~12 px from the
    // screen corner and preserving the card width.
    win.set_margin(Edge::Top, 2);
    win.set_margin(Edge::Right, 2);
    win.set_exclusive_zone(0);
    win.set_keyboard_mode(KeyboardMode::None);

    let stack = GtkBox::new(Orientation::Vertical, 8);
    stack.add_css_class("notif-stack");
    stack.set_size_request(348, -1);
    stack.set_halign(gtk4::Align::End);
    stack.set_valign(gtk4::Align::Start);
    win.set_child(Some(&stack));
    win.set_visible(false);

    let ui = Rc::new(Ui {
        win,
        stack,
        entries: RefCell::new(VecDeque::new()),
        cmd_tx,
    });

    glib::timeout_add_local(Duration::from_millis(50), move || {
        while let Ok(ev) = ev_rx.try_recv() {
            match ev {
                Event::Notify(n) => ui.show(n),
                Event::Close(id) => ui.close_from_client(id),
            }
        }
        glib::ControlFlow::Continue
    });
}
