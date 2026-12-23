use crate::theme::{SharedTheme, GLASS_SHADOW_EXTENT_PX};
use gtk4::prelude::*;
use gtk4::{
    glib, Application, ApplicationWindow, Box as GtkBox, DrawingArea, EventControllerMotion,
    GestureClick, Orientation, Revealer, RevealerTransitionType, Widget,
};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

#[derive(Clone, Copy)]
pub enum NotchShape {
    TopNotch,
    TopLeftNotch,
    TopRightNotch,
    LeftTab,
    BottomNotch,
    PowerNotch,
}

impl NotchShape {
    fn css_class(self) -> &'static str {
        match self {
            NotchShape::TopNotch => "notch-top",
            NotchShape::TopLeftNotch => "notch-top-left",
            NotchShape::TopRightNotch => "notch-top-right",
            NotchShape::LeftTab => "notch-left",
            NotchShape::BottomNotch => "notch-bottom",
            NotchShape::PowerNotch => "notch-power",
        }
    }

    /// Leave transparent space on floating edges so CSS box-shadows don't clip
    /// at the layer-surface boundary while keeping screen-anchored edges flush.
    fn apply_shadow_margins(self, surface: &GtkBox) {
        let m = GLASS_SHADOW_EXTENT_PX;
        match self {
            NotchShape::TopNotch => {
                surface.set_margin_start(m);
                surface.set_margin_end(m);
                surface.set_margin_bottom(m);
            }
            NotchShape::TopLeftNotch => {
                surface.set_margin_end(m);
                surface.set_margin_bottom(m);
            }
            NotchShape::TopRightNotch => {
                surface.set_margin_start(m);
                surface.set_margin_bottom(m);
            }
            NotchShape::LeftTab => {
                surface.set_margin_top(m);
                surface.set_margin_bottom(m);
                surface.set_margin_end(m);
            }
            NotchShape::BottomNotch => {
                surface.set_margin_start(m);
                surface.set_margin_end(m);
                surface.set_margin_top(m);
            }
            NotchShape::PowerNotch => {
                surface.set_margin_start(m);
                surface.set_margin_top(m);
            }
        }
    }
}

pub struct NotchConfig {
    pub namespace: &'static str,
    pub shape: NotchShape,
    pub anchors: &'static [Edge],
    pub margins: &'static [(Edge, i32)],
    pub keyboard: KeyboardMode,
    pub auto_hide: bool,
}

#[derive(Clone)]
pub struct NotchHandle {
    pub window: ApplicationWindow,
    reveal: Option<Rc<dyn Fn(bool)>>,
    peek: Option<Rc<dyn Fn(std::time::Duration)>>,
}

impl NotchHandle {
    /// Programmatically show/hide an auto-hiding notch (no-op otherwise).
    pub fn set_revealed(&self, revealed: bool) {
        if let Some(reveal) = &self.reveal {
            reveal(revealed);
        }
    }

    /// Briefly reveal an auto-hiding notch, then auto-hide it after `duration`
    /// unless the pointer is hovering over it or `lock_open` is set.
    pub fn peek(&self, duration: std::time::Duration) {
        if let Some(peek) = &self.peek {
            peek(duration);
        }
    }
}

pub fn spawn_notch(
    app: &Application,
    _theme: &SharedTheme,
    cfg: NotchConfig,
    child: &impl IsA<Widget>,
    lock_open: Rc<Cell<bool>>,
) -> NotchHandle {
    let win = ApplicationWindow::builder()
        .application(app)
        .default_width(1)
        .default_height(1)
        .build();
    win.add_css_class("notch-window");
    win.init_layer_shell();
    win.set_namespace(Some(cfg.namespace));
    win.set_layer(Layer::Overlay);
    win.set_exclusive_zone(0);
    win.set_keyboard_mode(cfg.keyboard);

    for &edge in cfg.anchors {
        win.set_anchor(edge, true);
    }
    for &(edge, margin) in cfg.margins {
        win.set_margin(edge, margin);
    }

    child.add_css_class("notch-content");
    let surface = GtkBox::new(Orientation::Vertical, 0);
    surface.add_css_class("glass-surface");
    surface.add_css_class("notch-surface");
    surface.add_css_class(cfg.shape.css_class());
    surface.set_overflow(gtk4::Overflow::Hidden);
    cfg.shape.apply_shadow_margins(&surface);
    surface.append(child);

    let reveal_ctl: Option<Rc<dyn Fn(bool)>>;
    let peek_ctl: Option<Rc<dyn Fn(std::time::Duration)>>;

    if cfg.auto_hide {
        let transition = match cfg.shape {
            NotchShape::TopNotch | NotchShape::TopLeftNotch | NotchShape::TopRightNotch => {
                RevealerTransitionType::SlideDown
            }
            NotchShape::LeftTab => RevealerTransitionType::SlideRight,
            NotchShape::BottomNotch | NotchShape::PowerNotch => RevealerTransitionType::SlideUp,
        };
        let revealer = Revealer::builder()
            .transition_type(transition)
            .transition_duration(180)
            .reveal_child(false)
            .child(&surface)
            .build();

        let strip = GtkBox::new(
            if matches!(cfg.shape, NotchShape::LeftTab) {
                Orientation::Vertical
            } else {
                Orientation::Horizontal
            },
            0,
        );
        strip.add_css_class("hover-strip");

        let pill = GtkBox::new(Orientation::Horizontal, 0);
        pill.add_css_class("hover-pill");

        match cfg.shape {
            NotchShape::LeftTab => {
                strip.set_size_request(12, 120);
                pill.set_size_request(4, 48);
                pill.set_valign(gtk4::Align::Center);
                pill.set_vexpand(true);
                pill.set_halign(gtk4::Align::Start);
            }
            NotchShape::PowerNotch => {
                strip.set_size_request(64, 12);
                pill.set_size_request(28, 4);
                pill.set_halign(gtk4::Align::End);
                pill.set_hexpand(true);
                pill.set_valign(gtk4::Align::End);
            }
            NotchShape::TopLeftNotch => {
                strip.set_size_request(72, 12);
                pill.set_size_request(36, 4);
                pill.set_halign(gtk4::Align::Start);
                pill.set_hexpand(true);
                pill.set_valign(gtk4::Align::Start);
            }
            NotchShape::TopRightNotch => {
                strip.set_size_request(72, 12);
                pill.set_size_request(36, 4);
                pill.set_halign(gtk4::Align::End);
                pill.set_hexpand(true);
                pill.set_valign(gtk4::Align::Start);
            }
            NotchShape::TopNotch => {
                strip.set_size_request(160, 12);
                pill.set_size_request(56, 4);
                pill.set_halign(gtk4::Align::Center);
                pill.set_hexpand(true);
                pill.set_valign(gtk4::Align::Start);
            }
            NotchShape::BottomNotch => {
                strip.set_size_request(160, 12);
                pill.set_size_request(72, 4);
                pill.set_halign(gtk4::Align::Center);
                pill.set_hexpand(true);
                pill.set_valign(gtk4::Align::End);
            }
        }
        strip.append(&pill);

        let wrapper = GtkBox::new(
            if matches!(cfg.shape, NotchShape::LeftTab) {
                Orientation::Horizontal
            } else {
                Orientation::Vertical
            },
            0,
        );

        match cfg.shape {
            NotchShape::BottomNotch | NotchShape::PowerNotch => {
                wrapper.append(&revealer);
                wrapper.append(&strip);
            }
            _ => {
                wrapper.append(&strip);
                wrapper.append(&revealer);
            }
        }

        let hide_timer: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));
        let hovered: Rc<Cell<bool>> = Rc::new(Cell::new(false));
        let motion = EventControllerMotion::new();
        motion.set_propagation_phase(gtk4::PropagationPhase::Capture);

        let (rev_enter, timer_enter, strip_enter, hov_enter) = (
            revealer.clone(),
            hide_timer.clone(),
            strip.clone(),
            hovered.clone(),
        );
        motion.connect_enter(move |_, _, _| {
            hov_enter.set(true);
            if let Some(id) = timer_enter.borrow_mut().take() {
                id.remove();
            }
            strip_enter.set_visible(false);
            rev_enter.set_reveal_child(true);
        });

        let (rev_leave, timer_leave, strip_leave, hov_leave, lock_leave) = (
            revealer.clone(),
            hide_timer.clone(),
            strip.clone(),
            hovered.clone(),
            lock_open.clone(),
        );
        motion.connect_leave(move |_| {
            hov_leave.set(false);
            if lock_leave.get() {
                return;
            }
            if let Some(id) = timer_leave.borrow_mut().take() {
                id.remove();
            }
            let (rev_t, timer_t, lock_t, strip_t, hov_t) = (
                rev_leave.clone(),
                timer_leave.clone(),
                lock_leave.clone(),
                strip_leave.clone(),
                hov_leave.clone(),
            );
            let id = glib::timeout_add_local_once(
                std::time::Duration::from_millis(220),
                move || {
                    *timer_t.borrow_mut() = None;
                    if !lock_t.get() && !hov_t.get() {
                        rev_t.set_reveal_child(false);
                        strip_t.set_visible(true);
                    }
                },
            );
            *timer_leave.borrow_mut() = Some(id);
        });

        wrapper.add_controller(motion);
        win.set_child(Some(&wrapper));

        let (rev_ctl, strip_ctl, timer_ctl) = (
            revealer.clone(),
            strip.clone(),
            hide_timer.clone(),
        );
        reveal_ctl = Some(Rc::new(move |on: bool| {
            if let Some(id) = timer_ctl.borrow_mut().take() {
                id.remove();
            }
            rev_ctl.set_reveal_child(on);
            strip_ctl.set_visible(!on);
        }));

        let (rev_peek, strip_peek, timer_peek, lock_peek, hov_peek) = (
            revealer.clone(),
            strip.clone(),
            hide_timer.clone(),
            lock_open.clone(),
            hovered.clone(),
        );
        peek_ctl = Some(Rc::new(move |duration: std::time::Duration| {
            if let Some(id) = timer_peek.borrow_mut().take() {
                id.remove();
            }
            strip_peek.set_visible(false);
            rev_peek.set_reveal_child(true);
            let (rev_t, strip_t, timer_t, lock_t, hov_t) = (
                rev_peek.clone(),
                strip_peek.clone(),
                timer_peek.clone(),
                lock_peek.clone(),
                hov_peek.clone(),
            );
            let id = glib::timeout_add_local_once(duration, move || {
                *timer_t.borrow_mut() = None;
                if !lock_t.get() && !hov_t.get() {
                    rev_t.set_reveal_child(false);
                    strip_t.set_visible(true);
                }
            });
            *timer_peek.borrow_mut() = Some(id);
        }));
    } else {
        win.set_child(Some(&surface));
        reveal_ctl = None;
        peek_ctl = None;
    }

    win.present();
    NotchHandle {
        window: win,
        reveal: reveal_ctl,
        peek: peek_ctl,
    }
}

/// Invisible full-screen layer-surface shown behind an open notch/panel so
/// clicks anywhere outside the panel dismiss it.
#[derive(Clone)]
pub struct Backdrop {
    window: ApplicationWindow,
}

impl Backdrop {
    pub fn show(&self) {
        self.window.present();
    }

    pub fn hide(&self) {
        self.window.set_visible(false);
    }
}

pub fn spawn_backdrop(app: &Application, on_dismiss: Rc<dyn Fn()>) -> Backdrop {
    let win = ApplicationWindow::builder()
        .application(app)
        .default_width(1)
        .default_height(1)
        .build();
    win.add_css_class("backdrop-window");
    win.init_layer_shell();
    win.set_namespace(Some("niri-shell-backdrop"));
    // Below normal windows so clicks on the open panel still reach it; clicks
    // on the desktop/background hit the backdrop and dismiss the panel.
    win.set_layer(Layer::Bottom);
    win.set_exclusive_zone(0);
    win.set_keyboard_mode(KeyboardMode::None);
    for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
        win.set_anchor(edge, true);
    }

    let area = DrawingArea::new();
    area.set_hexpand(true);
    area.set_vexpand(true);
    area.set_draw_func(|_, cr, w, h| {
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.0);
        let _ = cr.paint();
        let _ = (w, h);
    });
    let click = GestureClick::new();
    click.connect_pressed(move |_, _, _, _| on_dismiss());
    area.add_controller(click);
    win.set_child(Some(&area));
    win.set_visible(false);

    Backdrop { window: win }
}
