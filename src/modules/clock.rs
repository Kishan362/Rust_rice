use crate::layer::{spawn_backdrop, spawn_notch, NotchConfig, NotchShape};
use crate::modules::vitals;
use crate::theme::SharedTheme;
use chrono::Local;
use gtk4::gdk;
use gtk4::prelude::*;
use gtk4::{
    glib, Align, Application, Box as GtkBox, Button, EventControllerKey, Label, Orientation,
    PropagationPhase, Revealer, RevealerTransitionType,
};
use gtk4_layer_shell::{Edge, KeyboardMode, LayerShell};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

pub fn mount(app: &Application, theme: &SharedTheme) {
    let root = GtkBox::new(Orientation::Vertical, 0);
    root.set_margin_start(12);
    root.set_margin_end(12);
    root.set_margin_top(4);
    root.set_margin_bottom(5);

    // Clock acts as the button that toggles the system-vitals panel.
    let label = Label::new(None);
    let clock_btn = Button::new();
    clock_btn.add_css_class("clock-btn");
    clock_btn.set_child(Some(&label));
    clock_btn.set_halign(Align::Center);
    clock_btn.set_tooltip_text(Some("System vitals"));
    root.append(&clock_btn);

    let vitals_revealer = Revealer::new();
    vitals_revealer.set_transition_type(RevealerTransitionType::SlideDown);
    vitals_revealer.set_transition_duration(180);
    vitals_revealer.set_reveal_child(false);
    let panel = vitals::build();
    vitals_revealer.set_child(Some(&panel.widget));
    // A hidden vertical revealer still reports its child's width, which would
    // stretch the collapsed top notch to the full vitals panel width. Hide the
    // whole revealer until the panel opens so the notch stays compact.
    vitals_revealer.set_visible(false);
    root.append(&vitals_revealer);

    let notch = spawn_notch(
        app,
        theme,
        NotchConfig {
            namespace: "niri-shell-clock",
            shape: NotchShape::TopNotch,
            anchors: &[Edge::Top],
            margins: &[],
            keyboard: KeyboardMode::OnDemand,
            auto_hide: false,
        },
        &root,
        Rc::new(Cell::new(false)),
    );

    let open = Rc::new(Cell::new(false));
    let open_since = Rc::new(Cell::new(
        std::time::Instant::now() - std::time::Duration::from_secs(5),
    ));
    let set_open_slot: Rc<RefCell<Option<Rc<dyn Fn(bool)>>>> = Rc::new(RefCell::new(None));
    let backdrop = spawn_backdrop(
        app,
        {
            let slot = set_open_slot.clone();
            Rc::new(move || {
                if let Some(f) = slot.borrow().as_ref() {
                    f(false);
                }
            })
        },
    );

    let hide_timer: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));
    let set_open: Rc<dyn Fn(bool)> = {
        let open = open.clone();
        let revealer = vitals_revealer.clone();
        let backdrop = backdrop.clone();
        let notch = notch.clone();
        let clock_btn = clock_btn.clone();
        let panel = panel.clone();
        let open_since = open_since.clone();
        let hide_timer = hide_timer.clone();
        Rc::new(move |on: bool| {
            if let Some(id) = hide_timer.borrow_mut().take() {
                id.remove();
            }
            open.set(on);
            panel.set_active(on);
            if on {
                revealer.set_visible(true);
                revealer.set_reveal_child(true);
                open_since.set(std::time::Instant::now());
                backdrop.show();
                // Grab the keyboard while the panel is open so Esc closes it.
                notch.window.set_keyboard_mode(KeyboardMode::Exclusive);
                let _ = clock_btn.grab_focus();
            } else {
                revealer.set_reveal_child(false);
                backdrop.hide();
                notch.window.set_keyboard_mode(KeyboardMode::OnDemand);
                // Collapse the window back to the compact clock once the
                // slide-down transition has finished.
                let revealer_t = revealer.clone();
                let open_t = open.clone();
                let timer_t = hide_timer.clone();
                let id = glib::timeout_add_local_once(
                    std::time::Duration::from_millis(200),
                    move || {
                        *timer_t.borrow_mut() = None;
                        if !open_t.get() {
                            revealer_t.set_visible(false);
                        }
                    },
                );
                *hide_timer.borrow_mut() = Some(id);
            }
        })
    };
    *set_open_slot.borrow_mut() = Some(set_open.clone());

    {
        let open = open.clone();
        let open_since = open_since.clone();
        let set_open = set_open.clone();
        crate::niri::subscribe_focus_changes(move |_| {
            if open.get() && open_since.get().elapsed() > std::time::Duration::from_millis(250) {
                set_open(false);
            }
        });
    }

    {
        let set_open = set_open.clone();
        let open = open.clone();
        clock_btn.connect_clicked(move |_| {
            set_open(!open.get());
        });
    }

    let key_ctrl = EventControllerKey::new();
    key_ctrl.set_propagation_phase(PropagationPhase::Capture);
    {
        let set_open = set_open.clone();
        let open = open.clone();
        key_ctrl.connect_key_pressed(move |_, key, _, _| {
            if key == gdk::Key::Escape && open.get() {
                set_open(false);
                glib::Propagation::Stop
            } else {
                gtk4::glib::Propagation::Proceed
            }
        });
    }
    notch.window.add_controller(key_ctrl);

    let update = {
        let label = label.clone();
        move || label.set_text(&Local::now().format("%a %d %b  %H:%M").to_string())
    };
    update();
    glib::timeout_add_seconds_local(1, move || {
        update();
        glib::ControlFlow::Continue
    });

    if std::env::var("NOTCH_DEBUG_CLOCK").is_ok() {
        let root_d = root.clone();
        let win_d = notch.window.clone();
        let label_d = label.clone();
        let btn_d = clock_btn.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(800), move || {
            let (min_w, nat_w, _, _) = root_d.measure(gtk4::Orientation::Horizontal, -1);
            let (min_h, nat_h, _, _) = root_d.measure(gtk4::Orientation::Vertical, -1);
            let surf = win_d.surface().map(|s| (s.width(), s.height()));
            eprintln!(
                "debug clock: root={}x{} measure_w={}/{} measure_h={}/{} btn={}x{} btn_vis={} label={}x{} win={}x{} mapped={} visible={} surf={:?} text={:?}",
                root_d.width(),
                root_d.height(),
                min_w,
                nat_w,
                min_h,
                nat_h,
                btn_d.width(),
                btn_d.height(),
                btn_d.is_visible(),
                label_d.width(),
                label_d.height(),
                win_d.width(),
                win_d.height(),
                win_d.is_mapped(),
                win_d.is_visible(),
                surf,
                label_d.text(),
            );
        });
    }
}
