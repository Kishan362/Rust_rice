use crate::layer::{spawn_notch, NotchConfig, NotchShape};
use crate::theme::SharedTheme;
use gtk4::prelude::*;
use gtk4::{
    gdk, glib, Application, Box as GtkBox, Button, Image, Label, Orientation, Popover, Separator,
    Widget,
};
use gtk4_layer_shell::{Edge, KeyboardMode};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::mpsc;
use std::thread;
use system_tray::client::{ActivateRequest, Client};
use system_tray::item::StatusNotifierItem;
use system_tray::menu::{MenuItem, MenuType, TrayMenu};
use tokio::sync::mpsc as tokio_mpsc;

type TraySnapshot = Vec<(String, StatusNotifierItem, Option<TrayMenu>)>;

fn item_icon(item: &StatusNotifierItem) -> Widget {
    if let Some(name) = item.icon_name.as_deref().filter(|s| !s.is_empty()) {
        let img = Image::from_icon_name(name);
        img.set_pixel_size(18);
        return img.upcast();
    }
    if let Some(px) = item.icon_pixmap.as_ref().and_then(|v| v.first()) {
        let bytes = glib::Bytes::from(&px.pixels);
        let tex = gdk::MemoryTexture::new(
            px.width,
            px.height,
            gdk::MemoryFormat::A8r8g8b8,
            &bytes,
            (px.width * 4) as usize,
        );
        let img = Image::from_paintable(Some(&tex));
        img.set_pixel_size(18);
        return img.upcast();
    }
    Label::new(Some(item.title.as_deref().unwrap_or("•"))).upcast()
}

fn append_menu_items(
    vbox: &GtkBox,
    items: &[MenuItem],
    address: &str,
    menu_path: &str,
    act_tx: &tokio_mpsc::UnboundedSender<ActivateRequest>,
    pop: &Popover,
) {
    for mi in items {
        if !mi.visible {
            continue;
        }
        if matches!(mi.menu_type, MenuType::Separator) {
            vbox.append(&Separator::new(Orientation::Horizontal));
            continue;
        }
        let label = mi.label.as_deref().unwrap_or("").replace('_', "");
        if label.is_empty() {
            continue;
        }
        let btn = Button::with_label(&label);
        btn.add_css_class("shell-btn");
        btn.set_sensitive(mi.enabled);

        let (tx, addr, mp, id, pop_c) = (
            act_tx.clone(),
            address.to_string(),
            menu_path.to_string(),
            mi.id,
            pop.clone(),
        );
        btn.connect_clicked(move |_| {
            let _ = tx.send(ActivateRequest::MenuItem {
                address: addr.clone(),
                menu_path: mp.clone(),
                submenu_id: id,
            });
            pop_c.popdown();
        });
        vbox.append(&btn);

        if !mi.submenu.is_empty() {
            append_menu_items(vbox, &mi.submenu, address, menu_path, act_tx, pop);
        }
    }
}

fn rebuild_tray(
    container: &GtkBox,
    items: &TraySnapshot,
    act_tx: &tokio_mpsc::UnboundedSender<ActivateRequest>,
    lock_open: &Rc<Cell<bool>>,
) {
    while let Some(c) = container.first_child() {
        container.remove(&c);
    }
    if items.is_empty() {
        container.append(&Label::new(Some("Tray")));
        return;
    }

    for (addr, item, menu) in items {
        let btn = Button::new();
        btn.add_css_class("shell-btn");
        btn.set_tooltip_text(item.title.as_deref());
        btn.set_child(Some(&item_icon(item)));

        let (addr_c, menu_path, menu_c, tx_c, lock_c) = (
            addr.clone(),
            item.menu.clone(),
            menu.clone(),
            act_tx.clone(),
            lock_open.clone(),
        );
        btn.connect_clicked(move |b| {
            if let (Some(mp), Some(tm)) = (menu_path.as_deref(), menu_c.as_ref()) {
                if !tm.submenus.is_empty() {
                    lock_c.set(true);
                    let pop = Popover::builder().autohide(true).has_arrow(false).build();
                    pop.add_css_class("shell-popover");
                    pop.set_parent(b);

                    let vbox = GtkBox::new(Orientation::Vertical, 2);
                    append_menu_items(&vbox, &tm.submenus, &addr_c, mp, &tx_c, &pop);
                    pop.set_child(Some(&vbox));

                    let lock_end = lock_c.clone();
                    pop.connect_closed(move |p| {
                        lock_end.set(false);
                        p.unparent();
                    });
                    pop.popup();
                    return;
                }
            }
            let _ = tx_c.send(ActivateRequest::Default {
                address: addr_c.clone(),
                x: 0,
                y: 0,
            });
        });
        container.append(&btn);
    }
}

pub fn mount(app: &Application, theme: &SharedTheme) {
    let lock_open = Rc::new(Cell::new(false));
    let container = GtkBox::new(Orientation::Horizontal, 6);
    container.set_margin_start(12);
    container.set_margin_end(12);
    container.set_margin_top(6);
    container.set_margin_bottom(6);
    container.append(&Label::new(Some("Tray")));

    let (ui_tx, ui_rx) = mpsc::channel::<TraySnapshot>();
    let (act_tx, mut act_rx) = tokio_mpsc::unbounded_channel::<ActivateRequest>();

    thread::spawn(move || {
        let Ok(rt) = tokio::runtime::Builder::new_multi_thread().enable_all().build() else {
            return;
        };
        rt.block_on(async move {
            let Ok(client) = Client::new().await else {
                eprintln!("system-tray Client::new failed");
                return;
            };
            let mut rx = client.subscribe();
            let snapshot = || -> TraySnapshot {
                client
                    .items()
                    .lock()
                    .map(|m| m.iter().map(|(k, v)| (k.clone(), v.0.clone(), v.1.clone())).collect())
                    .unwrap_or_default()
            };
            let _ = ui_tx.send(snapshot());

            loop {
                tokio::select! {
                    Ok(_) = rx.recv() => { let _ = ui_tx.send(snapshot()); }
                    Some(req) = act_rx.recv() => { let _ = client.activate(req).await; }
                }
            }
        });
    });

    let (cont_c, lock_c) = (container.clone(), lock_open.clone());
    glib::timeout_add_local(std::time::Duration::from_millis(100), move || {
        while let Ok(items) = ui_rx.try_recv() {
            rebuild_tray(&cont_c, &items, &act_tx, &lock_c);
        }
        glib::ControlFlow::Continue
    });

    spawn_notch(
        app,
        theme,
        NotchConfig {
            namespace: "niri-shell-tray",
            shape: NotchShape::TopRightNotch,
            anchors: &[Edge::Top, Edge::Right],
            margins: &[],
            keyboard: KeyboardMode::OnDemand,
            auto_hide: true,
        },
        &container,
        lock_open,
    );
}
