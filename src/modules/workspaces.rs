use crate::layer::{spawn_notch, NotchConfig, NotchShape};
use crate::niri::{focus_workspace, subscribe_workspaces};
use crate::theme::SharedTheme;
use gtk4::prelude::*;
use gtk4::{Application, Box as GtkBox, Button, Orientation};
use gtk4_layer_shell::{Edge, KeyboardMode};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

pub fn mount(app: &Application, theme: &SharedTheme) {
    let container = GtkBox::new(Orientation::Vertical, 4);
    container.set_margin_top(12);
    container.set_margin_bottom(12);
    container.set_margin_start(6);
    container.set_margin_end(8);

    let notch = spawn_notch(
        app,
        theme,
        NotchConfig {
            namespace: "niri-shell-workspaces",
            shape: NotchShape::LeftTab,
            anchors: &[Edge::Left, Edge::Bottom],
            margins: &[(Edge::Bottom, 120)],
            keyboard: KeyboardMode::None,
            auto_hide: true,
        },
        &container,
        Rc::new(Cell::new(false)),
    );

    let container_c = container.clone();
    let last_active: Rc<Cell<Option<u64>>> = Rc::new(Cell::new(None));
    let last_sig: Rc<RefCell<Vec<(u64, String, bool)>>> = Rc::new(RefCell::new(Vec::new()));
    subscribe_workspaces(move |mut workspaces| {
        let current_active = workspaces
            .iter()
            .find(|w| w.is_focused)
            .or_else(|| workspaces.iter().find(|w| w.is_active))
            .map(|w| w.id);

        workspaces.sort_by_key(|w| w.idx);
        let sig: Vec<(u64, String, bool)> = workspaces
            .iter()
            .map(|w| {
                let label = w.name.clone().unwrap_or_else(|| w.idx.to_string());
                (w.id, label, w.is_focused || w.is_active)
            })
            .collect();

        if *last_sig.borrow() != sig {
            while let Some(child) = container_c.first_child() {
                container_c.remove(&child);
            }
            for (id, label, active) in &sig {
                let btn = Button::with_label(label);
                btn.add_css_class("ws-btn");
                if *active {
                    btn.add_css_class("active");
                }
                let id = *id;
                btn.connect_clicked(move |_| focus_workspace(id));
                container_c.append(&btn);
            }
            *last_sig.borrow_mut() = sig;
        }

        // Briefly reveal the tab whenever the active/focused workspace changes
        // (skipping the initial startup population).
        if let Some(new_id) = current_active {
            if let Some(prev_id) = last_active.replace(Some(new_id)) {
                if prev_id != new_id {
                    notch.peek(Duration::from_millis(1400));
                }
            }
        }
    });
}
