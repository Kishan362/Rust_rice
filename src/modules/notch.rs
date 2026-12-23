use crate::layer::{spawn_backdrop, spawn_notch, NotchConfig, NotchShape};
use crate::theme::{apply_matugen_image_async, SharedTheme};
use gtk4::prelude::*;
use gtk4::{
    gdk, gio, glib, Application, Box as GtkBox, Button, EventControllerKey, Image, Label, ListBox,
    Orientation, Picture, PropagationPhase, Revealer, RevealerTransitionType, ScrolledWindow,
    SearchEntry, Stack, StackTransitionType,
};
use gtk4_layer_shell::{Edge, KeyboardMode, LayerShell};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Apps,
    Wallpaper,
    Clipboard,
    Notifications,
}

thread_local! {
    /// Set once the notch is mounted; receives tab names from CLI invocations
    /// forwarded by the primary GApplication instance.
    static CLI_HANDLER: RefCell<Option<Rc<dyn Fn(&str)>>> = const { RefCell::new(None) };
}

/// Called from the GApplication `command-line` handler with e.g.
/// `apps`, `wallpaper` or `clipboard`.
pub fn open_from_cli(arg: &str) {
    let arg = arg.trim().to_ascii_lowercase();
    CLI_HANDLER.with(|h| {
        if let Some(handler) = h.borrow().as_ref() {
            handler(&arg);
        }
    });
}

fn clear_list(list: &ListBox) {
    while let Some(c) = list.first_child() {
        list.remove(&c);
    }
}

fn empty_hint(text: &str) -> Label {
    let label = Label::new(Some(text));
    label.add_css_class("empty-hint");
    label
}

fn list_button(text: &str) -> Button {
    let label = Label::new(Some(text));
    label.set_xalign(0.0);
    label.set_hexpand(true);
    label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    let btn = Button::new();
    btn.add_css_class("shell-btn");
    btn.add_css_class("list-row");
    btn.set_halign(gtk4::Align::Fill);
    btn.set_child(Some(&label));
    btn
}

fn collect_classed_buttons(
    widget: &impl IsA<gtk4::Widget>,
    class: &str,
    out: &mut Vec<Button>,
) {
    let mut child = widget.first_child();
    while let Some(c) = child {
        if let Ok(btn) = c.clone().downcast::<Button>() {
            if btn.has_css_class(class) {
                out.push(btn);
            }
        }
        collect_classed_buttons(&c, class, out);
        child = c.next_sibling();
    }
}

fn list_buttons(list: &ListBox) -> Vec<Button> {
    // GtkListBox may wrap children in rows, so walk all descendants.
    let mut rows = Vec::new();
    collect_classed_buttons(list, "list-row", &mut rows);
    rows
}

fn highlight_buttons(rows: &[Button], selected: usize) {
    for (i, row) in rows.iter().enumerate() {
        if i == selected {
            row.add_css_class("selected");
        } else {
            row.remove_css_class("selected");
        }
    }
}

/// Scroll `scroll` just enough to make `widget` visible with a small margin
/// so selection rings/shadows aren't clipped at the viewport edge.
fn scroll_into_view(widget: &impl IsA<gtk4::Widget>, scroll: &ScrolledWindow, horizontal: bool) {
    let Some(rect) = widget.compute_bounds(scroll) else {
        return;
    };
    let adj = if horizontal {
        scroll.hadjustment()
    } else {
        scroll.vadjustment()
    };
    let page = if horizontal {
        scroll.width()
    } else {
        scroll.height()
    } as f64;
    if page <= 0.0 {
        return;
    }
    // `compute_bounds(scroll)` is in viewport coordinates: visible range is [0, page].
    let (pos, size) = if horizontal {
        (rect.x() as f64, rect.width() as f64)
    } else {
        (rect.y() as f64, rect.height() as f64)
    };
    let pad = 14.0_f64.min(page * 0.1);
    let target = if pos < pad {
        adj.value() + pos - pad
    } else if pos + size > page - pad {
        adj.value() + (pos + size - page) + pad
    } else {
        return;
    };
    let max = (adj.upper() - adj.page_size()).max(adj.lower());
    adj.set_value(target.clamp(adj.lower(), max));
}

fn center_in_scroll(widget: &impl IsA<gtk4::Widget>, scroll: &ScrolledWindow) {
    let Some(rect) = widget.compute_bounds(scroll) else {
        return;
    };
    let adj = scroll.hadjustment();
    let target = adj.value() + rect.x() as f64
        - (scroll.width() as f64 - rect.width() as f64) / 2.0;
    let max = (adj.upper() - adj.page_size()).max(adj.lower());
    adj.set_value(target.clamp(adj.lower(), max));
}

fn app_button(name: &str, icon: Option<&gio::Icon>) -> Button {
    let content = GtkBox::new(Orientation::Horizontal, 8);
    if let Some(icon) = icon {
        let img = Image::from_gicon(icon);
        img.set_pixel_size(18);
        content.append(&img);
    }
    let label = Label::new(Some(name));
    label.set_xalign(0.0);
    label.set_hexpand(true);
    label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    content.append(&label);
    let btn = Button::new();
    btn.add_css_class("shell-btn");
    btn.add_css_class("list-row");
    btn.set_halign(gtk4::Align::Fill);
    btn.set_child(Some(&content));
    btn
}

struct AppEntry {
    name: String,
    info: gio::AppInfo,
}

fn copy_text(text: &str) {
    if let Ok(mut child) = Command::new("wl-copy").stdin(Stdio::piped()).spawn() {
        if let Some(mut stdin) = child.stdin.take() {
            use std::io::Write;
            let _ = stdin.write_all(text.as_bytes());
        }
    }
}

fn notif_history_button(
    n: &crate::modules::notifications::Notif,
    collapse: &Rc<dyn Fn()>,
) -> Button {
    let content = GtkBox::new(Orientation::Vertical, 2);
    let summary = n.summary.trim();
    let title_text = if summary.is_empty() {
        "(no summary)"
    } else {
        summary
    };
    let top = Label::new(Some(&format!("{title_text}  ·  {}", n.time)));
    top.set_xalign(0.0);
    top.set_hexpand(true);
    top.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    top.add_css_class("notif-history-title");
    content.append(&top);

    let body = n.body.split_whitespace().collect::<Vec<_>>().join(" ");
    let sub_text = match (n.app_name.trim().is_empty(), body.is_empty()) {
        (true, true) => String::new(),
        (true, false) => body.clone(),
        (false, true) => n.app_name.clone(),
        (false, false) => format!("{} — {body}", n.app_name),
    };
    let sub = Label::new(Some(&sub_text));
    sub.set_xalign(0.0);
    sub.set_hexpand(true);
    sub.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    sub.add_css_class("notif-history-sub");
    content.append(&sub);

    let btn = Button::new();
    btn.add_css_class("shell-btn");
    btn.add_css_class("list-row");
    btn.set_halign(gtk4::Align::Fill);
    btn.set_tooltip_text(Some("Click or press Enter to copy"));
    btn.set_child(Some(&content));
    let copy_payload = if body.is_empty() {
        title_text.to_string()
    } else if summary.is_empty() {
        body
    } else {
        format!("{summary}\n{body}")
    };
    let collapse_c = collapse.clone();
    btn.connect_clicked(move |_| {
        copy_text(&copy_payload);
        collapse_c();
    });
    btn
}

fn load_desktop_apps() -> Vec<AppEntry> {
    let mut apps: Vec<AppEntry> = gio::AppInfo::all()
        .into_iter()
        .filter(|a| a.should_show())
        .map(|a| AppEntry {
            name: a.display_name().to_string(),
            info: a,
        })
        .collect();
    apps.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    apps.dedup_by(|a, b| a.name.eq_ignore_ascii_case(&b.name));
    apps
}

fn launch_app(info: &gio::AppInfo) {
    if let Err(e) = info.launch(&[], None::<&gio::AppLaunchContext>) {
        eprintln!("failed to launch {}: {e}", info.display_name());
    }
}

fn copy_clipboard(line: &str) {
    if let Ok(mut dec) = Command::new("cliphist")
        .arg("decode")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
    {
        if let Some(mut stdin) = dec.stdin.take() {
            use std::io::Write;
            let _ = stdin.write_all(line.as_bytes());
        }
        if let Some(stdout) = dec.stdout.take() {
            let _ = Command::new("wl-copy").stdin(stdout).spawn();
        }
    }
}

fn delete_clipboard(line: &str) {
    if let Ok(mut child) = Command::new("cliphist")
        .arg("delete")
        .stdin(Stdio::piped())
        .spawn()
    {
        if let Some(mut stdin) = child.stdin.take() {
            use std::io::Write;
            let _ = stdin.write_all(line.as_bytes());
            let _ = stdin.write_all(b"\n");
        }
        let _ = child.wait();
    }
}

fn clip_display(line: &str) -> String {
    let content = line.split_once('\t').map(|(_, c)| c).unwrap_or(line);
    if content.starts_with("[[ binary data") {
        let inner = content
            .trim_start_matches("[[ binary data")
            .trim_end_matches("]]")
            .trim();
        let parts: Vec<&str> = inner.split_whitespace().collect();
        // Typical shape: "<size> <unit> <mime> <width>x<height>".
        let rest: Vec<&str> = parts
            .iter()
            .enumerate()
            .filter(|(i, p)| {
                if *i == 0 {
                    return false;
                }
                if *i == 1
                    && matches!(
                        **p,
                        "B" | "KiB" | "MiB" | "GiB" | "bytes" | "kB" | "KB" | "MB"
                    )
                {
                    return false;
                }
                true
            })
            .map(|(_, p)| *p)
            .collect();
        if rest.is_empty() {
            return "[image]".into();
        }
        return format!("[image] {}", rest.join(" "));
    }
    let mut s = content.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.chars().count() > 60 {
        s = s.chars().take(59).collect::<String>() + "…";
    }
    if s.is_empty() {
        s = "(empty)".into();
    }
    s
}

fn thumb_dir() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_default())
        .join(".cache/niri-notch-shell/wall-thumbs")
}

fn thumb_path_for(src: &Path) -> PathBuf {
    let mtime = std::fs::metadata(src)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let stem = src
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("wall")
        .replace(' ', "_");
    thumb_dir().join(format!("{stem}-{mtime}.jpg"))
}

fn generate_thumb(src: &Path, dst: &Path) -> bool {
    if let Some(parent) = dst.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let tmp = dst.with_extension("tmp.jpg");
    let status = Command::new("magick")
        .arg(src)
        .args([
            "-auto-orient",
            "-thumbnail",
            "232x132^",
            "-gravity",
            "center",
            "-extent",
            "232x132",
            "-strip",
            "-quality",
            "82",
        ])
        .arg(&tmp)
        .status();
    match status {
        Ok(s) if s.success() => std::fs::rename(&tmp, dst).is_ok(),
        _ => {
            let _ = std::fs::remove_file(&tmp);
            false
        }
    }
}

fn random_index(len: usize) -> usize {
    if len <= 1 {
        return 0;
    }
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as usize)
        .unwrap_or(0);
    // Mix a little process entropy so rapid clicks still differ.
    (nanos ^ (std::process::id() as usize)).wrapping_mul(2654435761) % len
}

fn load_wallpapers() -> Vec<PathBuf> {
    let dir = PathBuf::from(std::env::var("HOME").unwrap_or_default()).join("Pictures/Wallpapers");
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && matches!(
                    p.extension()
                        .and_then(|e| e.to_str())
                        .map(|s| s.to_ascii_lowercase())
                        .as_deref(),
                    Some("jpg" | "jpeg" | "png" | "webp" | "avif" | "bmp")
                )
        })
        .collect();
    files.sort();
    files
}

fn current_wallpaper() -> Option<PathBuf> {
    let out = Command::new("awww").arg("query").output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let pos = text.find("image:")?;
    let img = text[pos + 6..].lines().next().unwrap_or("").trim();
    if img.is_empty() {
        None
    } else {
        Some(PathBuf::from(img))
    }
}

fn set_wallpaper(path: &Path) {
    let _ = Command::new("awww")
        .arg("img")
        .arg(path)
        .args(["--transition-type", "fade"])
        .spawn();
}

pub fn mount(app: &Application, theme: &SharedTheme) {
    // ----- Apps page -----
    let apps_page = GtkBox::new(Orientation::Vertical, 8);
    apps_page.add_css_class("tab-body");
    let apps_search = SearchEntry::new();
    apps_search.set_placeholder_text(Some("Search apps…"));
    let apps_list = ListBox::new();
    apps_list.set_selection_mode(gtk4::SelectionMode::None);
    let apps_scroll = ScrolledWindow::builder()
        .min_content_width(420)
        .min_content_height(250)
        .hscrollbar_policy(gtk4::PolicyType::Automatic)
        .child(&apps_list)
        .build();
    apps_page.append(&apps_search);
    apps_page.append(&apps_scroll);

    // ----- Clipboard page -----
    let clip_page = GtkBox::new(Orientation::Vertical, 8);
    clip_page.add_css_class("tab-body");
    let clip_search = SearchEntry::new();
    clip_search.set_placeholder_text(Some("Search clipboard…"));
    clip_search.set_hexpand(true);
    let clip_clear = Button::with_label("Clear all");
    clip_clear.add_css_class("shell-btn");
    clip_clear.add_css_class("clip-clear");
    clip_clear.set_tooltip_text(Some("Clear the whole clipboard history"));
    let clip_header = GtkBox::new(Orientation::Horizontal, 6);
    clip_header.append(&clip_search);
    clip_header.append(&clip_clear);
    let clip_list = ListBox::new();
    clip_list.set_selection_mode(gtk4::SelectionMode::None);
    let clip_scroll = ScrolledWindow::builder()
        .min_content_width(420)
        .min_content_height(250)
        .hscrollbar_policy(gtk4::PolicyType::Automatic)
        .child(&clip_list)
        .build();
    clip_page.append(&clip_header);
    clip_page.append(&clip_scroll);

    // ----- Notifications history page -----
    let notif_page = GtkBox::new(Orientation::Vertical, 8);
    notif_page.add_css_class("tab-body");
    let notif_header = GtkBox::new(Orientation::Horizontal, 6);
    let notif_title = Label::new(Some("Recent notifications"));
    notif_title.add_css_class("wall-title");
    notif_title.set_xalign(0.0);
    notif_title.set_hexpand(true);
    notif_header.append(&notif_title);
    let notif_clear = Button::with_label("Clear all");
    notif_clear.add_css_class("shell-btn");
    notif_clear.set_tooltip_text(Some("Clear notification history"));
    notif_header.append(&notif_clear);
    let notif_list = ListBox::new();
    notif_list.set_selection_mode(gtk4::SelectionMode::None);
    let notif_scroll = ScrolledWindow::builder()
        .min_content_width(420)
        .min_content_height(250)
        .hscrollbar_policy(gtk4::PolicyType::Automatic)
        .child(&notif_list)
        .build();
    notif_page.append(&notif_header);
    notif_page.append(&notif_scroll);

    // ----- Wallpaper page: one horizontal row of thumbnails -----
    let wall_page = GtkBox::new(Orientation::Vertical, 4);
    wall_page.add_css_class("tab-body");
    let wall_row = GtkBox::new(Orientation::Horizontal, 12);
    wall_row.add_css_class("wall-row");
    wall_row.set_margin_start(10);
    wall_row.set_margin_end(10);
    wall_row.set_margin_top(8);
    wall_row.set_margin_bottom(12);
    let wall_scroll = ScrolledWindow::builder()
        .min_content_width(420)
        .vscrollbar_policy(gtk4::PolicyType::Never)
        .hscrollbar_policy(gtk4::PolicyType::Automatic)
        .propagate_natural_height(true)
        .child(&wall_row)
        .build();
    let wall_header = GtkBox::new(Orientation::Horizontal, 6);
    let wall_title = Label::new(Some("Wallpapers"));
    wall_title.add_css_class("wall-title");
    wall_title.set_xalign(0.0);
    wall_title.set_hexpand(true);
    wall_header.append(&wall_title);
    let wall_random = Button::with_label("󰒺 Random");
    wall_random.add_css_class("shell-btn");
    wall_random.add_css_class("wall-random");
    wall_random.set_tooltip_text(Some("Apply a random wallpaper"));
    wall_header.append(&wall_random);
    wall_page.append(&wall_header);
    wall_page.append(&wall_scroll);

    // ----- Body stack + revealer -----
    let body_stack = Stack::new();
    body_stack.set_hhomogeneous(false);
    body_stack.set_vhomogeneous(false);
    body_stack.set_transition_type(StackTransitionType::Crossfade);
    body_stack.set_transition_duration(140);
    body_stack.set_margin_bottom(8);
    body_stack.add_named(&apps_page, Some("apps"));
    body_stack.add_named(&wall_page, Some("wallpaper"));
    body_stack.add_named(&clip_page, Some("clipboard"));
    body_stack.add_named(&notif_page, Some("notifications"));

    let body_revealer = Revealer::new();
    body_revealer.set_transition_type(RevealerTransitionType::SlideUp);
    body_revealer.set_transition_duration(180);
    body_revealer.set_reveal_child(false);
    body_revealer.set_child(Some(&body_stack));

    // ----- Persistent tab bar -----
    let tab_bar = GtkBox::new(Orientation::Horizontal, 4);
    tab_bar.add_css_class("tab-bar");
    tab_bar.set_halign(gtk4::Align::Center);

    let apps_tab = Button::with_label("󰀻 Apps");
    let wall_tab = Button::with_label("󰸉 Wallpaper");
    let clip_tab = Button::with_label("󰅍 Clipboard");
    let notif_tab = Button::with_label("󰂚 Alerts");
    for b in [&apps_tab, &wall_tab, &clip_tab, &notif_tab] {
        b.add_css_class("tab-btn");
        tab_bar.append(b);
    }
    let tab_buttons: Rc<Vec<(Tab, Button)>> = Rc::new(vec![
        (Tab::Apps, apps_tab),
        (Tab::Wallpaper, wall_tab),
        (Tab::Clipboard, clip_tab),
        (Tab::Notifications, notif_tab.clone()),
    ]);

    let root = GtkBox::new(Orientation::Vertical, 0);
    root.set_margin_start(14);
    root.set_margin_end(14);
    root.set_margin_top(10);
    root.set_margin_bottom(6);
    root.append(&body_revealer);
    root.append(&tab_bar);

    // Create the layer-shell window before wiring tab logic so the notch can
    // grab the keyboard while a tab is open and release it when collapsed.
    let lock_open = Rc::new(Cell::new(false));
    let notch = spawn_notch(
        app,
        theme,
        NotchConfig {
            namespace: "niri-shell-notch",
            shape: NotchShape::BottomNotch,
            anchors: &[Edge::Bottom],
            margins: &[],
            keyboard: KeyboardMode::OnDemand,
            auto_hide: true,
        },
        &root,
        lock_open.clone(),
    );

    // ----- State -----
    // Some(tab) means the body is expanded showing that tab; None means collapsed.
    let active: Rc<RefCell<Option<Tab>>> = Rc::new(RefCell::new(None));
    let apps_sel: Rc<Cell<usize>> = Rc::new(Cell::new(0));
    let clip_sel: Rc<Cell<usize>> = Rc::new(Cell::new(0));
    let notif_sel: Rc<Cell<usize>> = Rc::new(Cell::new(0));
    let wall_sel: Rc<Cell<usize>> = Rc::new(Cell::new(0));
    let wall_paths: Rc<RefCell<Vec<PathBuf>>> = Rc::new(RefCell::new(Vec::new()));
    let wall_tiles_cache: Rc<RefCell<Vec<Button>>> = Rc::new(RefCell::new(Vec::new()));
    let wall_active_idx: Rc<Cell<Option<usize>>> = Rc::new(Cell::new(None));
    let wall_user_moved: Rc<Cell<bool>> = Rc::new(Cell::new(false));
    let open_since = Rc::new(Cell::new(Instant::now() - Duration::from_secs(5)));
    let collapse_slot: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::new(RefCell::new(None));
    let backdrop = spawn_backdrop(
        app,
        {
            let slot = collapse_slot.clone();
            Rc::new(move || {
                if let Some(f) = slot.borrow().as_ref() {
                    f();
                }
            })
        },
    );

    let collapse: Rc<dyn Fn()> = {
        let revealer = body_revealer.clone();
        let active = active.clone();
        let tab_buttons = tab_buttons.clone();
        let notch = notch.clone();
        let lock_open = lock_open.clone();
        let backdrop = backdrop.clone();
        Rc::new(move || {
            revealer.set_reveal_child(false);
            notch.window.set_keyboard_mode(KeyboardMode::OnDemand);
            lock_open.set(false);
            notch.set_revealed(false);
            backdrop.hide();
            *active.borrow_mut() = None;
            for (_, b) in tab_buttons.iter() {
                b.remove_css_class("active");
            }
        })
    };
    *collapse_slot.borrow_mut() = Some(collapse.clone());

    // Collapse when focus moves to another window (e.g. via a niri shortcut).
    {
        let active = active.clone();
        let collapse_focus = collapse.clone();
        let open_since = open_since.clone();
        crate::niri::subscribe_focus_changes(move |_| {
            if active.borrow().is_some()
                && open_since.get().elapsed() > Duration::from_millis(250)
            {
                collapse_focus();
            }
        });
    }

    // ----- Apps data -----
    let apps: Rc<Vec<AppEntry>> = Rc::new(load_desktop_apps());

    let populate_apps: Rc<dyn Fn(&str)> = {
        let list = apps_list.clone();
        let apps = apps.clone();
        let collapse = collapse.clone();
        let sel = apps_sel.clone();
        let scroll = apps_scroll.clone();
        Rc::new(move |q: &str| {
            clear_list(&list);
            let q = q.to_lowercase();
            let mut any = false;
            for entry in apps
                .iter()
                .filter(|a| a.name.to_lowercase().contains(&q))
            {
                any = true;
                let row = app_button(&entry.name, entry.info.icon().as_ref());
                let info = entry.info.clone();
                let collapse = collapse.clone();
                row.connect_clicked(move |_| {
                    launch_app(&info);
                    collapse();
                });
                list.append(&row);
            }
            if !any {
                let msg = if q.is_empty() {
                    "No applications found"
                } else {
                    "No matching applications"
                };
                list.append(&empty_hint(msg));
            }
            let rows = list_buttons(&list);
            sel.set(0);
            highlight_buttons(&rows, 0);
            scroll.vadjustment().set_value(0.0);
        })
    };

    let refresh_apps: Rc<dyn Fn()> = {
        let search = apps_search.clone();
        let populate = populate_apps.clone();
        Rc::new(move || {
            search.set_text("");
            populate("");
        })
    };

    // ----- Clipboard data -----
    let clip_items: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    let clip_visible_lines: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    let refresh_clip_slot: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::new(RefCell::new(None));

    let populate_clip: Rc<dyn Fn(&str)> = {
        let list = clip_list.clone();
        let items = clip_items.clone();
        let visible_lines = clip_visible_lines.clone();
        let collapse = collapse.clone();
        let sel = clip_sel.clone();
        let scroll = clip_scroll.clone();
        let refresh_slot = refresh_clip_slot.clone();
        Rc::new(move |q: &str| {
            clear_list(&list);
            let q = q.to_lowercase();
            let items = items.borrow();
            let mut vis = Vec::new();
            let mut any = false;
            for line in items
                .iter()
                .filter(|l| clip_display(l).to_lowercase().contains(&q))
            {
                any = true;
                vis.push(line.clone());
                let row_box = GtkBox::new(Orientation::Horizontal, 2);
                let row = list_button(&clip_display(line));
                row.set_hexpand(true);
                let line_c = line.clone();
                let collapse_c = collapse.clone();
                row.connect_clicked(move |_| {
                    copy_clipboard(&line_c);
                    collapse_c();
                });

                let del = Button::with_label("✕");
                del.add_css_class("shell-btn");
                del.add_css_class("clip-del");
                del.set_tooltip_text(Some("Delete entry (Del)"));
                let line_d = line.clone();
                let refresh_d = refresh_slot.clone();
                del.connect_clicked(move |_| {
                    delete_clipboard(&line_d);
                    if let Some(f) = refresh_d.borrow().as_ref() {
                        f();
                    }
                });
                row_box.append(&row);
                row_box.append(&del);
                list.append(&row_box);
            }
            *visible_lines.borrow_mut() = vis;
            if !any {
                let msg = if items.is_empty() {
                    "Clipboard is empty"
                } else {
                    "No matching entries"
                };
                list.append(&empty_hint(msg));
            }
            let rows = list_buttons(&list);
            sel.set(0);
            highlight_buttons(&rows, 0);
            scroll.vadjustment().set_value(0.0);
        })
    };

    let refresh_clip: Rc<dyn Fn()> = {
        let items = clip_items.clone();
        let search = clip_search.clone();
        let populate = populate_clip.clone();
        Rc::new(move || {
            search.set_text("");
            let (tx, rx) = mpsc::channel::<Vec<String>>();
            std::thread::spawn(move || {
                let out = Command::new("cliphist").arg("list").output().ok();
                let lines: Vec<String> = out
                    .map(|o| {
                        String::from_utf8_lossy(&o.stdout)
                            .lines()
                            .take(100)
                            .map(String::from)
                            .collect()
                    })
                    .unwrap_or_default();
                let _ = tx.send(lines);
            });
            let items = items.clone();
            let search = search.clone();
            let populate = populate.clone();
            glib::timeout_add_local(Duration::from_millis(25), move || match rx.try_recv() {
                Ok(lines) => {
                    *items.borrow_mut() = lines;
                    populate(&search.text());
                    glib::ControlFlow::Break
                }
                Err(mpsc::TryRecvError::Disconnected) => glib::ControlFlow::Break,
                Err(mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
            });
        })
    };
    *refresh_clip_slot.borrow_mut() = Some(refresh_clip.clone());
    {
        let refresh_clear = refresh_clip.clone();
        clip_clear.connect_clicked(move |_| {
            let _ = Command::new("cliphist").arg("wipe").status();
            refresh_clear();
        });
    }

    // ----- Notification history data + unread badge -----
    let update_notif_badge: Rc<dyn Fn()> = {
        let notif_tab = notif_tab.clone();
        Rc::new(move || {
            let n = crate::modules::notifications::unread_count();
            if n > 0 {
                notif_tab.set_label(&format!("󰂚 Alerts ({n})"));
            } else {
                notif_tab.set_label("󰂚 Alerts");
            }
        })
    };

    let populate_notifs: Rc<dyn Fn()> = {
        let list = notif_list.clone();
        let sel = notif_sel.clone();
        let scroll = notif_scroll.clone();
        let collapse = collapse.clone();
        Rc::new(move || {
            clear_list(&list);
            let items = crate::modules::notifications::history();
            if items.is_empty() {
                list.append(&empty_hint("No notifications yet"));
            }
            for n in &items {
                list.append(&notif_history_button(n, &collapse));
            }
            let rows = list_buttons(&list);
            sel.set(0);
            highlight_buttons(&rows, 0);
            scroll.vadjustment().set_value(0.0);
        })
    };
    {
        let populate_clear = populate_notifs.clone();
        notif_clear.connect_clicked(move |_| {
            crate::modules::notifications::clear_history();
            populate_clear();
        });
    }
    {
        let active_l = active.clone();
        let populate_l = populate_notifs.clone();
        let update_badge = update_notif_badge.clone();
        crate::modules::notifications::set_history_listener(Rc::new(move || {
            if *active_l.borrow() == Some(Tab::Notifications) {
                populate_l();
            }
            update_badge();
        }));
    }

    // ----- Wallpaper row (cached tiles, parallel thumbnails, async matugen) -----
    let set_wall_selected: Rc<dyn Fn(usize, bool)> = {
        let tiles_cache = wall_tiles_cache.clone();
        let sel = wall_sel.clone();
        let scroll = wall_scroll.clone();
        Rc::new(move |idx: usize, scroll_to: bool| {
            let tiles = tiles_cache.borrow();
            if tiles.is_empty() {
                sel.set(0);
                return;
            }
            let prev = sel.get().min(tiles.len() - 1);
            let next = idx.min(tiles.len() - 1);
            if prev != next {
                tiles[prev].remove_css_class("selected");
            }
            tiles[next].add_css_class("selected");
            sel.set(next);
            if scroll_to {
                scroll_into_view(&tiles[next], &scroll, true);
            }
        })
    };

    let set_wall_active: Rc<dyn Fn(Option<usize>)> = {
        let tiles_cache = wall_tiles_cache.clone();
        let active_idx = wall_active_idx.clone();
        Rc::new(move |idx: Option<usize>| {
            let tiles = tiles_cache.borrow();
            if let Some(prev) = active_idx.replace(idx) {
                if let Some(t) = tiles.get(prev) {
                    t.remove_css_class("active");
                }
            }
            if let Some(i) = idx {
                if let Some(t) = tiles.get(i) {
                    t.add_css_class("active");
                }
            }
        })
    };

    let refresh_active_wall_async: Rc<dyn Fn(bool)> = {
        let wall_paths = wall_paths.clone();
        let tiles_cache = wall_tiles_cache.clone();
        let set_wall_active = set_wall_active.clone();
        let set_wall_selected = set_wall_selected.clone();
        let wall_scroll = wall_scroll.clone();
        let wall_user_moved = wall_user_moved.clone();
        Rc::new(move |center: bool| {
            let (tx, rx) = mpsc::channel::<Option<PathBuf>>();
            std::thread::spawn(move || {
                let _ = tx.send(current_wallpaper());
            });
            let wall_paths = wall_paths.clone();
            let tiles_cache = tiles_cache.clone();
            let set_wall_active = set_wall_active.clone();
            let set_wall_selected = set_wall_selected.clone();
            let wall_scroll = wall_scroll.clone();
            let wall_user_moved = wall_user_moved.clone();
            glib::timeout_add_local(Duration::from_millis(25), move || {
                match rx.try_recv() {
                    Ok(cur) => {
                        let idx = cur.and_then(|c| {
                            wall_paths.borrow().iter().position(|p| p == &c)
                        });
                        set_wall_active(idx);
                        if !wall_user_moved.get() {
                            if let Some(i) = idx {
                                set_wall_selected(i, false);
                                if center {
                                    if let Some(tile) = tiles_cache.borrow().get(i).cloned() {
                                        center_in_scroll(&tile, &wall_scroll);
                                    }
                                }
                            }
                        }
                        glib::ControlFlow::Break
                    }
                    Err(mpsc::TryRecvError::Disconnected) => glib::ControlFlow::Break,
                    Err(mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
                }
            });
        })
    };

    let populate_walls: Rc<dyn Fn()> = {
        let wall_row = wall_row.clone();
        let wall_scroll = wall_scroll.clone();
        let theme = theme.clone();
        let collapse = collapse.clone();
        let sel = wall_sel.clone();
        let wall_paths = wall_paths.clone();
        let wall_tiles_cache = wall_tiles_cache.clone();
        let set_wall_selected = set_wall_selected.clone();
        let set_wall_active = set_wall_active.clone();
        let refresh_active_wall_async = refresh_active_wall_async.clone();
        let wall_user_moved = wall_user_moved.clone();
        Rc::new(move || {
            wall_user_moved.set(false);
            let files = load_wallpapers();
            if files.is_empty() {
                while let Some(c) = wall_row.first_child() {
                    wall_row.remove(&c);
                }
                wall_paths.borrow_mut().clear();
                wall_tiles_cache.borrow_mut().clear();
                set_wall_active(None);
                wall_row.append(&empty_hint("No wallpapers in ~/Pictures/Wallpapers"));
                sel.set(0);
                return;
            }

            // Fast path: reuse already-built thumbnail widgets when the folder hasn't changed.
            if *wall_paths.borrow() == files && !wall_tiles_cache.borrow().is_empty() {
                refresh_active_wall_async(true);
                return;
            }

            while let Some(c) = wall_row.first_child() {
                wall_row.remove(&c);
            }
            wall_tiles_cache.borrow_mut().clear();
            set_wall_active(None);

            // Generate missing thumbnails in parallel without blocking the UI
            // thread decoding full-resolution wallpapers.
            let pending: Rc<RefCell<HashMap<PathBuf, Picture>>> =
                Rc::new(RefCell::new(HashMap::new()));
            let mut missing: Vec<(PathBuf, PathBuf)> = Vec::new();
            let mut built_tiles: Vec<Button> = Vec::with_capacity(files.len());

            for (idx, path) in files.iter().enumerate() {
                let tile = Button::new();
                tile.add_css_class("wall-tile");
                tile.set_tooltip_text(path.file_name().and_then(|n| n.to_str()));
                tile.set_overflow(gtk4::Overflow::Hidden);

                let thumb = thumb_path_for(path);
                let thumb_ready = thumb.is_file()
                    && std::fs::metadata(&thumb)
                        .map(|m| m.len() > 0)
                        .unwrap_or(false);
                let pic = if thumb_ready {
                    Picture::for_filename(&thumb)
                } else {
                    let p = Picture::new();
                    pending.borrow_mut().insert(path.clone(), p.clone());
                    missing.push((path.clone(), thumb));
                    p
                };
                pic.set_content_fit(gtk4::ContentFit::Cover);
                pic.set_can_shrink(true);
                pic.set_size_request(116, 66);
                tile.set_child(Some(&pic));

                let (path_c, theme_c, collapse_c, set_active_c, set_sel_c) = (
                    path.clone(),
                    theme.clone(),
                    collapse.clone(),
                    set_wall_active.clone(),
                    set_wall_selected.clone(),
                );
                tile.connect_clicked(move |_| {
                    set_wallpaper(&path_c);
                    apply_matugen_image_async(&theme_c, path_c.clone());
                    set_active_c(Some(idx));
                    set_sel_c(idx, false);
                    collapse_c();
                });
                wall_row.append(&tile);
                built_tiles.push(tile);
            }

            *wall_paths.borrow_mut() = files;
            *wall_tiles_cache.borrow_mut() = built_tiles;
            sel.set(0);
            set_wall_selected(0, false);

            // Highlight and center the active wallpaper once `awww query` completes.
            refresh_active_wall_async(true);
            let scroll_init = wall_scroll.clone();
            let tiles_init = wall_tiles_cache.clone();
            let sel_init = sel.clone();
            glib::timeout_add_local_once(Duration::from_millis(60), move || {
                if let Some(tile) = tiles_init.borrow().get(sel_init.get()).cloned() {
                    center_in_scroll(&tile, &scroll_init);
                }
            });

            if !missing.is_empty() {
                let (tx, rx) = mpsc::channel::<(PathBuf, PathBuf)>();
                let workers = missing.len().min(4);
                let chunk_size = (missing.len() + workers - 1) / workers;
                for chunk in missing.chunks(chunk_size) {
                    let chunk = chunk.to_vec();
                    let tx = tx.clone();
                    std::thread::spawn(move || {
                        for (src, dst) in chunk {
                            if generate_thumb(&src, &dst) {
                                let _ = tx.send((src, dst));
                            }
                        }
                    });
                }
                drop(tx);
                glib::timeout_add_local(Duration::from_millis(30), move || {
                    loop {
                        match rx.try_recv() {
                            Ok((src, dst)) => {
                                if let Some(pic) = pending.borrow().get(&src) {
                                    pic.set_filename(Some(&dst));
                                }
                            }
                            Err(mpsc::TryRecvError::Disconnected) => {
                                return glib::ControlFlow::Break;
                            }
                            Err(mpsc::TryRecvError::Empty) => {
                                return glib::ControlFlow::Continue;
                            }
                        }
                    }
                });
            }
        })
    };

    {
        let theme_r = theme.clone();
        let collapse_r = collapse.clone();
        wall_random.connect_clicked(move |_| {
            let all = load_wallpapers();
            if all.is_empty() {
                return;
            }
            let current = current_wallpaper();
            let candidates: Vec<PathBuf> = all
                .iter()
                .filter(|p| current.as_deref() != Some(p.as_path()))
                .cloned()
                .collect();
            let pool = if candidates.is_empty() { all } else { candidates };
            let pick = &pool[random_index(pool.len())];
            set_wallpaper(pick);
            apply_matugen_image_async(&theme_r, pick.clone());
            collapse_r();
        });
    }

    // ----- Keyboard navigation -----
    let apps_move: Rc<dyn Fn(i32)> = {
        let list = apps_list.clone();
        let sel = apps_sel.clone();
        let scroll = apps_scroll.clone();
        Rc::new(move |delta: i32| {
            let rows = list_buttons(&list);
            if rows.is_empty() {
                return;
            }
            let cur = sel.get().min(rows.len() - 1);
            let next = (cur as i32 + delta).clamp(0, rows.len() as i32 - 1) as usize;
            sel.set(next);
            highlight_buttons(&rows, next);
            scroll_into_view(&rows[next], &scroll, false);
        })
    };
    let apps_activate: Rc<dyn Fn()> = {
        let list = apps_list.clone();
        let sel = apps_sel.clone();
        Rc::new(move || {
            let rows = list_buttons(&list);
            if let Some(row) = rows.get(sel.get()) {
                row.emit_clicked();
            }
        })
    };

    let clip_move: Rc<dyn Fn(i32)> = {
        let list = clip_list.clone();
        let sel = clip_sel.clone();
        let scroll = clip_scroll.clone();
        Rc::new(move |delta: i32| {
            let rows = list_buttons(&list);
            if rows.is_empty() {
                return;
            }
            let cur = sel.get().min(rows.len() - 1);
            let next = (cur as i32 + delta).clamp(0, rows.len() as i32 - 1) as usize;
            sel.set(next);
            highlight_buttons(&rows, next);
            scroll_into_view(&rows[next], &scroll, false);
        })
    };
    let clip_activate: Rc<dyn Fn()> = {
        let list = clip_list.clone();
        let sel = clip_sel.clone();
        Rc::new(move || {
            let rows = list_buttons(&list);
            if let Some(row) = rows.get(sel.get()) {
                row.emit_clicked();
            }
        })
    };
    let clip_delete_selected: Rc<dyn Fn()> = {
        let visible_lines = clip_visible_lines.clone();
        let sel = clip_sel.clone();
        let refresh_clip = refresh_clip.clone();
        Rc::new(move || {
            let line = visible_lines.borrow().get(sel.get()).cloned();
            if let Some(line) = line {
                delete_clipboard(&line);
                refresh_clip();
            }
        })
    };

    let notif_move: Rc<dyn Fn(i32)> = {
        let list = notif_list.clone();
        let sel = notif_sel.clone();
        let scroll = notif_scroll.clone();
        Rc::new(move |delta: i32| {
            let rows = list_buttons(&list);
            if rows.is_empty() {
                return;
            }
            let cur = sel.get().min(rows.len() - 1);
            let next = (cur as i32 + delta).clamp(0, rows.len() as i32 - 1) as usize;
            sel.set(next);
            highlight_buttons(&rows, next);
            scroll_into_view(&rows[next], &scroll, false);
        })
    };
    let notif_activate: Rc<dyn Fn()> = {
        let list = notif_list.clone();
        let sel = notif_sel.clone();
        Rc::new(move || {
            let rows = list_buttons(&list);
            if let Some(row) = rows.get(sel.get()) {
                row.emit_clicked();
            }
        })
    };

    let wall_select: Rc<dyn Fn(usize)> = {
        let set_wall_selected = set_wall_selected.clone();
        let wall_user_moved = wall_user_moved.clone();
        Rc::new(move |idx: usize| {
            wall_user_moved.set(true);
            set_wall_selected(idx, true);
        })
    };
    let wall_move: Rc<dyn Fn(i32)> = {
        let sel = wall_sel.clone();
        let set_wall_selected = set_wall_selected.clone();
        let tiles_cache = wall_tiles_cache.clone();
        let wall_user_moved = wall_user_moved.clone();
        Rc::new(move |delta: i32| {
            let len = tiles_cache.borrow().len();
            if len == 0 {
                return;
            }
            wall_user_moved.set(true);
            let cur = sel.get().min(len - 1) as i32;
            let next = (cur + delta).clamp(0, len as i32 - 1) as usize;
            set_wall_selected(next, true);
        })
    };
    let wall_activate: Rc<dyn Fn()> = {
        let tiles_cache = wall_tiles_cache.clone();
        let sel = wall_sel.clone();
        Rc::new(move || {
            let tile = tiles_cache.borrow().get(sel.get()).cloned();
            if let Some(tile) = tile {
                tile.emit_clicked();
            }
        })
    };

    // ----- Signals -----
    let pop_apps = populate_apps.clone();
    apps_search.connect_search_changed(move |s| pop_apps(&s.text()));
    let pop_clip = populate_clip.clone();
    clip_search.connect_search_changed(move |s| pop_clip(&s.text()));

    let show_tab: Rc<dyn Fn(Tab)> = {
        let revealer = body_revealer.clone();
        let stack = body_stack.clone();
        let active = active.clone();
        let tab_buttons = tab_buttons.clone();
        let apps_search = apps_search.clone();
        let clip_search = clip_search.clone();
        let refresh_apps = refresh_apps.clone();
        let refresh_clip = refresh_clip.clone();
        let refresh_walls = populate_walls.clone();
        let refresh_notifs = populate_notifs.clone();
        let notch = notch.clone();
        let notif_list = notif_list.clone();
        let lock_open = lock_open.clone();
        let wall_tiles_cache = wall_tiles_cache.clone();
        let wall_sel = wall_sel.clone();
        let backdrop = backdrop.clone();
        let open_since = open_since.clone();
        Rc::new(move |tab: Tab| {
            let page = match tab {
                Tab::Apps => {
                    refresh_apps();
                    "apps"
                }
                Tab::Wallpaper => {
                    refresh_walls();
                    "wallpaper"
                }
                Tab::Clipboard => {
                    refresh_clip();
                    "clipboard"
                }
                Tab::Notifications => {
                    crate::modules::notifications::mark_all_read();
                    refresh_notifs();
                    "notifications"
                }
            };
            stack.set_visible_child_name(page);
            *active.borrow_mut() = Some(tab);
            for (t, b) in tab_buttons.iter() {
                if *t == tab {
                    b.add_css_class("active");
                } else {
                    b.remove_css_class("active");
                }
            }
            // Keep the notch revealed while a tab is open so the auto-hide
            // pointer-leave timer cannot collapse it, and reveal it if opened
            // through a shortcut while hidden.
            lock_open.set(true);
            notch.set_revealed(true);
            backdrop.show();
            open_since.set(Instant::now());
            revealer.set_reveal_child(true);
            // Grab the keyboard so typing/search/navigation works right after
            // opening via the Alt+... shortcuts (no click required).
            notch.window.set_keyboard_mode(KeyboardMode::Exclusive);
            match tab {
                Tab::Apps => {
                    let _ = apps_search.grab_focus();
                }
                Tab::Clipboard => {
                    let _ = clip_search.grab_focus();
                }
                Tab::Notifications => {
                    let rows = list_buttons(&notif_list);
                    if let Some(row) = rows.first() {
                        let _ = row.grab_focus();
                    }
                }
                Tab::Wallpaper => {
                    let tile = wall_tiles_cache.borrow().get(wall_sel.get()).cloned();
                    if let Some(tile) = tile {
                        let _ = tile.grab_focus();
                    }
                }
            }
        })
    };

    let toggle_tab: Rc<dyn Fn(Tab)> = {
        let active = active.clone();
        let show_tab = show_tab.clone();
        let collapse = collapse.clone();
        Rc::new(move |tab: Tab| {
            if *active.borrow() == Some(tab) {
                collapse();
            } else {
                show_tab(tab);
            }
        })
    };

    for (tab, btn) in tab_buttons.iter() {
        let tab = *tab;
        let toggle_tab = toggle_tab.clone();
        btn.connect_clicked(move |_| toggle_tab(tab));
    }

    // CLI shortcuts: `niri-notch-shell apps|wallpaper|clipboard` toggles the
    // matching tab in the running instance (forwarded via GApplication).
    CLI_HANDLER.with(|h| {
        let toggle_tab = toggle_tab.clone();
        *h.borrow_mut() = Some(Rc::new(move |arg: &str| {
            let tab = match arg {
                "apps" | "app-launcher" | "launcher" => Some(Tab::Apps),
                "wallpaper" | "wallpapers" | "wallpaper-picker" => Some(Tab::Wallpaper),
                "clipboard" | "clip" => Some(Tab::Clipboard),
                "notifications" | "notification" | "notif" | "alerts" => Some(Tab::Notifications),
                _ => None,
            };
            if let Some(tab) = tab {
                toggle_tab(tab);
            }
        }));
    });

    let key_ctrl = EventControllerKey::new();
    key_ctrl.set_propagation_phase(PropagationPhase::Capture);
    let active_key = active.clone();
    let collapse_key = collapse.clone();
    let toggle_key = toggle_tab.clone();
    let apps_move_k = apps_move.clone();
    let apps_activate_k = apps_activate.clone();
    let clip_move_k = clip_move.clone();
    let clip_activate_k = clip_activate.clone();
    let clip_delete_k = clip_delete_selected.clone();
    let notif_move_k = notif_move.clone();
    let notif_activate_k = notif_activate.clone();
    let show_tab_k = show_tab.clone();
    let wall_select_k = wall_select.clone();
    let wall_move_k = wall_move.clone();
    let wall_activate_k = wall_activate.clone();
    key_ctrl.connect_key_pressed(move |_, key, _, state| {
        // Alt+Space / Alt+W / Alt+V / Alt+N (or Alt+A) switch tabs even while
        // the keyboard is grabbed.
        if state.contains(gdk::ModifierType::ALT_MASK) {
            if key == gdk::Key::space {
                toggle_key(Tab::Apps);
                return glib::Propagation::Stop;
            }
            if key == gdk::Key::w || key == gdk::Key::W {
                toggle_key(Tab::Wallpaper);
                return glib::Propagation::Stop;
            }
            if key == gdk::Key::v || key == gdk::Key::V {
                toggle_key(Tab::Clipboard);
                return glib::Propagation::Stop;
            }
            if key == gdk::Key::n
                || key == gdk::Key::N
                || key == gdk::Key::a
                || key == gdk::Key::A
            {
                toggle_key(Tab::Notifications);
                return glib::Propagation::Stop;
            }
        }
        // Media/brightness keys keep working while the notch holds the keyboard.
        let key_name = key.name();
        let osd_cmd = match key_name.as_ref().map(|s| s.as_str()) {
            Some("XF86AudioRaiseVolume") => Some("volume-up"),
            Some("XF86AudioLowerVolume") => Some("volume-down"),
            Some("XF86AudioMute") => Some("volume-mute"),
            Some("XF86AudioMicMute") => Some("mic-mute"),
            Some("XF86MonBrightnessUp") => Some("brightness-up"),
            Some("XF86MonBrightnessDown") => Some("brightness-down"),
            _ => None,
        };
        if let Some(cmd) = osd_cmd {
            crate::modules::osd::handle_cli(cmd);
            return glib::Propagation::Stop;
        }
        let Some(tab) = *active_key.borrow() else {
            return glib::Propagation::Proceed;
        };
        if key == gdk::Key::Escape {
            collapse_key();
            return glib::Propagation::Stop;
        }
        // Tab / Shift+Tab cycle across notch tabs.
        if key == gdk::Key::Tab || key == gdk::Key::ISO_Left_Tab {
            const ORDER: [Tab; 4] = [Tab::Apps, Tab::Wallpaper, Tab::Clipboard, Tab::Notifications];
            let idx = ORDER.iter().position(|t| *t == tab).unwrap_or(0);
            let backward = key == gdk::Key::ISO_Left_Tab
                || state.contains(gdk::ModifierType::SHIFT_MASK);
            let next = if backward {
                (idx + ORDER.len() - 1) % ORDER.len()
            } else {
                (idx + 1) % ORDER.len()
            };
            show_tab_k(ORDER[next]);
            return glib::Propagation::Stop;
        }
        let is_enter = key == gdk::Key::Return || key == gdk::Key::KP_Enter;
        match tab {
            Tab::Apps => {
                if key == gdk::Key::Up {
                    apps_move_k(-1);
                    glib::Propagation::Stop
                } else if key == gdk::Key::Down {
                    apps_move_k(1);
                    glib::Propagation::Stop
                } else if is_enter {
                    apps_activate_k();
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                }
            }
            Tab::Clipboard => {
                if key == gdk::Key::Up {
                    clip_move_k(-1);
                    glib::Propagation::Stop
                } else if key == gdk::Key::Down {
                    clip_move_k(1);
                    glib::Propagation::Stop
                } else if key == gdk::Key::Delete {
                    clip_delete_k();
                    glib::Propagation::Stop
                } else if is_enter {
                    clip_activate_k();
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                }
            }
            Tab::Notifications => {
                if key == gdk::Key::Up {
                    notif_move_k(-1);
                    glib::Propagation::Stop
                } else if key == gdk::Key::Down {
                    notif_move_k(1);
                    glib::Propagation::Stop
                } else if is_enter {
                    notif_activate_k();
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                }
            }
            Tab::Wallpaper => {
                if key == gdk::Key::Left || key == gdk::Key::Up {
                    wall_move_k(-1);
                    glib::Propagation::Stop
                } else if key == gdk::Key::Right || key == gdk::Key::Down {
                    wall_move_k(1);
                    glib::Propagation::Stop
                } else if key == gdk::Key::Home {
                    wall_select_k(0);
                    glib::Propagation::Stop
                } else if key == gdk::Key::End {
                    wall_select_k(usize::MAX);
                    glib::Propagation::Stop
                } else if is_enter || key == gdk::Key::space {
                    wall_activate_k();
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                }
            }
        }
    });
    root.add_controller(key_ctrl);
}
