use gtk4::{gdk, glib, CssProvider};
use niri_ipc::socket::Socket;
use niri_ipc::{Request, Response};
use serde_json::Value;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::mpsc;
use std::thread;

// ---------------------------------------------------------------------------
// Frosted glass (glassmorphism) configuration — tweak these to taste.
// ---------------------------------------------------------------------------

/// Enable compositor-backed backdrop blur (`ext-background-effect-v1` via GTK 4.22+
/// `backdrop-filter`). Automatically falls back to a solid translucent tint when
/// unsupported or when `NOTCH_DISABLE_BLUR=1` is set.
pub const GLASS_BLUR_ENABLED: bool = true;

/// Gaussian/Kawase blur radius in pixels passed to GTK's `backdrop-filter: blur(...)`.
/// Can also be overridden at runtime with `NOTCH_BLUR_RADIUS=<px>`.
/// Note: on compositors using `ext-background-effect-v1` (such as niri 26.04),
/// the compositor controls the final GPU blur strength via its global `blur {}` block.
pub const GLASS_BLUR_RADIUS_PX: u32 = 20;

/// Optional fixed tint hex (e.g. `Some("#12121b")` for dark or `Some("#f4f4f8")` for light).
/// Leave as `None` to follow matugen's dynamic `surface` color automatically.
pub const GLASS_TINT_OVERRIDE: Option<&str> = None;

/// Tint opacity layered over the live backdrop blur (0.15–0.28 keeps text crisp).
pub const GLASS_TINT_OPACITY: f64 = 0.24;

/// Solid translucent fallback opacity used when backdrop blur is unavailable.
pub const GLASS_FALLBACK_OPACITY: f64 = 0.86;

/// Subtle glass rim border color (hex) and opacity (~0.10–0.15 for a soft floating edge).
pub const GLASS_BORDER_COLOR_HEX: &str = "#ffffff";
pub const GLASS_BORDER_OPACITY: f64 = 0.14;
pub const GLASS_BORDER_WIDTH_PX: u32 = 1;

/// Soft corner radius for glass notches (cards/OSD scale slightly around this).
pub const GLASS_CORNER_RADIUS_PX: u32 = 18;

/// Subtle top specular sheen / inset highlight opacity for depth.
pub const GLASS_INNER_HIGHLIGHT_OPACITY: f64 = 0.08;

/// Outer drop-shadow opacity for the broad, soft shadow layer behind floating glass surfaces.
/// A tighter ambient/contact layer is derived from this value in `apply_css`.
pub const GLASS_SHADOW_OPACITY: f64 = 0.30;

/// Transparent gutter reserved around floating surfaces so layered CSS
/// box-shadows can fade out without clipping at layer-surface bounds.
pub const GLASS_SHADOW_EXTENT_PX: i32 = 26;

#[derive(Clone, Debug)]
pub struct GlassConfig {
    pub blur_enabled: bool,
    pub blur_radius_px: u32,
    pub tint_override: Option<String>,
    pub tint_opacity: f64,
    pub fallback_opacity: f64,
    pub border_color_hex: String,
    pub border_opacity: f64,
    pub border_width_px: u32,
    pub corner_radius_px: u32,
    pub inner_highlight_opacity: f64,
    pub shadow_opacity: f64,
}

fn glass_config_path() -> PathBuf {
    let base = std::env::var("XDG_CONFIG_HOME").unwrap_or_else(|_| {
        let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
        format!("{home}/.config")
    });
    PathBuf::from(base).join("niri-notch-shell/glass.json")
}

impl Default for GlassConfig {
    fn default() -> Self {
        let mut cfg = Self {
            blur_enabled: GLASS_BLUR_ENABLED,
            blur_radius_px: GLASS_BLUR_RADIUS_PX,
            tint_override: GLASS_TINT_OVERRIDE.map(String::from),
            tint_opacity: GLASS_TINT_OPACITY,
            fallback_opacity: GLASS_FALLBACK_OPACITY,
            border_color_hex: GLASS_BORDER_COLOR_HEX.into(),
            border_opacity: GLASS_BORDER_OPACITY,
            border_width_px: GLASS_BORDER_WIDTH_PX,
            corner_radius_px: GLASS_CORNER_RADIUS_PX,
            inner_highlight_opacity: GLASS_INNER_HIGHLIGHT_OPACITY,
            shadow_opacity: GLASS_SHADOW_OPACITY,
        };

        // Optional external overrides in ~/.config/niri-notch-shell/glass.json.
        if let Ok(text) = std::fs::read_to_string(glass_config_path()) {
            if let Ok(v) = serde_json::from_str::<Value>(&text) {
                if let Some(b) = v.get("blur_enabled").and_then(|x| x.as_bool()) {
                    cfg.blur_enabled = b;
                }
                if let Some(n) = v.get("blur_radius_px").and_then(|x| x.as_u64()) {
                    cfg.blur_radius_px = n as u32;
                }
                if let Some(s) = v.get("tint_override") {
                    cfg.tint_override = s.as_str().map(String::from);
                }
                if let Some(f) = v.get("tint_opacity").and_then(|x| x.as_f64()) {
                    cfg.tint_opacity = f;
                }
                if let Some(f) = v.get("fallback_opacity").and_then(|x| x.as_f64()) {
                    cfg.fallback_opacity = f;
                }
                if let Some(s) = v.get("border_color_hex").and_then(|x| x.as_str()) {
                    cfg.border_color_hex = s.to_string();
                }
                if let Some(f) = v.get("border_opacity").and_then(|x| x.as_f64()) {
                    cfg.border_opacity = f;
                }
                if let Some(n) = v.get("border_width_px").and_then(|x| x.as_u64()) {
                    cfg.border_width_px = n as u32;
                }
                if let Some(n) = v.get("corner_radius_px").and_then(|x| x.as_u64()) {
                    cfg.corner_radius_px = n as u32;
                }
                if let Some(f) = v.get("inner_highlight_opacity").and_then(|x| x.as_f64()) {
                    cfg.inner_highlight_opacity = f;
                }
                if let Some(f) = v.get("shadow_opacity").and_then(|x| x.as_f64()) {
                    cfg.shadow_opacity = f;
                }
            }
        }

        // Environment overrides take precedence for quick testing.
        let env_disable = std::env::var("NOTCH_DISABLE_BLUR")
            .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
            .unwrap_or(false);
        if env_disable {
            cfg.blur_enabled = false;
        }
        if let Some(px) = std::env::var("NOTCH_BLUR_RADIUS")
            .ok()
            .and_then(|v| v.trim().parse::<u32>().ok())
        {
            cfg.blur_radius_px = px;
        }
        cfg
    }
}

/// Checks whether the current GTK runtime and Wayland/compositor session can
/// render compositor-backed `backdrop-filter` blur via `ext-background-effect-v1`.
fn detect_blur_support() -> bool {
    let gtk_ok = gtk4::major_version() > 4
        || (gtk4::major_version() == 4 && gtk4::minor_version() >= 22);
    if !gtk_ok {
        return false;
    }

    let is_wayland = std::env::var("WAYLAND_DISPLAY")
        .map(|v| !v.is_empty())
        .unwrap_or(false);
    if !is_wayland {
        return false;
    }

    if let Ok(disabled) = std::env::var("GDK_WAYLAND_DISABLE") {
        if disabled
            .split([',', ':', ' '])
            .any(|tok| tok.trim() == "ext_background_effect_manager_v1")
        {
            return false;
        }
    }

    // On niri, verify the compositor is >= 26.04 (first release with
    // `ext-background-effect-v1`). On other Wayland compositors, let GTK try.
    if std::env::var_os("NIRI_SOCKET").is_some() {
        if let Ok(mut socket) = Socket::connect() {
            if let Ok(Ok(Response::Version(ver))) = socket.send(Request::Version) {
                let mut parts = ver.split(|c: char| !c.is_ascii_digit()).filter(|s| !s.is_empty());
                if let (Some(maj), Some(min)) = (
                    parts.next().and_then(|s| s.parse::<u32>().ok()),
                    parts.next().and_then(|s| s.parse::<u32>().ok()),
                ) {
                    if (maj, min) < (26, 4) {
                        eprintln!(
                            "glass blur: niri {ver} is older than 26.04; using solid translucent fallback"
                        );
                        return false;
                    }
                }
            }
        }
    }

    true
}

#[derive(Clone)]
pub struct Theme {
    pub surface_hex: String,
    pub on_surface_hex: String,
    pub primary_hex: String,
    pub error_hex: String,
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            surface_hex: "#181825".into(),
            on_surface_hex: "#cdd6f4".into(),
            primary_hex: "#89b4fa".into(),
            error_hex: "#f38ba8".into(),
        }
    }
}

pub type SharedTheme = Rc<RefCell<ThemeState>>;

pub struct ThemeState {
    pub colors: Theme,
    pub glass: GlassConfig,
    pub blur_supported: bool,
    pub provider: CssProvider,
}

fn cache_path() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
    PathBuf::from(home).join(".cache/niri-notch-shell-matugen.json")
}

fn extract_str(v: Option<&Value>) -> Option<String> {
    let val = v?;
    val.as_str()
        .or_else(|| val.get("color").and_then(|c| c.as_str()))
        .or_else(|| val.get("hex").and_then(|h| h.as_str()))
        .map(String::from)
}

fn parse_matugen(json_str: &str) -> Option<Theme> {
    let v: Value = serde_json::from_str(json_str).ok()?;
    let colors = v.get("colors")?;

    let pick = |k: &str, fb: &str| -> String {
        if let Some(dark) = colors.get("dark") {
            if let Some(s) = extract_str(dark.get(k)) {
                return s;
            }
        }
        if let Some(s) = extract_str(colors.get(k).and_then(|t| t.get("dark"))) {
            return s;
        }
        fb.to_string()
    };

    let surface_hex = pick("surface_container", &pick("surface", "#181825"));
    let on_surface_hex = pick("on_surface", "#cdd6f4");
    let primary_hex = pick("primary", "#89b4fa");
    let error_hex = pick("error", "#f38ba8");

    Some(Theme {
        surface_hex,
        on_surface_hex,
        primary_hex,
        error_hex,
    })
}

fn run_matugen(image_path: &Path) -> Option<Theme> {
    let attempts: [&[&str]; 3] = [
        &["--json", "hex", "--source-color-index", "0"],
        &["--json", "hex", "--source-color-index", "0", "--old-json-output"],
        &["--json", "hex"],
    ];
    for flags in attempts {
        match Command::new("matugen").arg("image").arg(image_path).args(flags).output() {
            Ok(o) => {
                let json = String::from_utf8_lossy(&o.stdout);
                if let Some(parsed) = parse_matugen(&json) {
                    let _ = std::fs::write(cache_path(), json.as_bytes());
                    return Some(parsed);
                }
                eprintln!("matugen {:?} failed: {}", flags, String::from_utf8_lossy(&o.stderr));
            }
            Err(e) => eprintln!("failed to spawn matugen: {e}"),
        }
    }
    None
}

fn update_theme_state(theme: &SharedTheme, parsed: Theme) {
    eprintln!(
        "Applied matugen theme: surface={}, primary={}",
        parsed.surface_hex, parsed.primary_hex
    );
    let mut st = theme.borrow_mut();
    st.colors = parsed;
    apply_css(&st);
}

#[allow(dead_code)]
pub fn update_glass(theme: &SharedTheme, glass: GlassConfig) {
    let mut st = theme.borrow_mut();
    st.glass = glass;
    apply_css(&st);
}

pub fn init_theme() -> SharedTheme {
    let colors = std::fs::read_to_string(cache_path())
        .ok()
        .and_then(|s| parse_matugen(&s))
        .unwrap_or_default();

    let glass = GlassConfig::default();
    let blur_supported = detect_blur_support();
    eprintln!(
        "glass theme: blur_enabled={} blur_supported={} radius={}px tint_opacity={:.2} fallback_opacity={:.2}",
        glass.blur_enabled,
        blur_supported,
        glass.blur_radius_px,
        glass.tint_opacity,
        glass.fallback_opacity,
    );

    let provider = CssProvider::new();
    provider.connect_parsing_error(|_, section, error| {
        eprintln!(
            "CSS parse error at {}:{}: {}",
            section.start_location().lines() + 1,
            section.start_location().line_chars() + 1,
            error.message()
        );
    });
    if let Some(display) = gdk::Display::default() {
        gtk4::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }

    let state = Rc::new(RefCell::new(ThemeState {
        colors,
        glass,
        blur_supported,
        provider,
    }));
    apply_css(&state.borrow());
    state
}

pub fn apply_matugen_image_async(theme: &SharedTheme, image_path: PathBuf) {
    let (tx, rx) = mpsc::channel::<Theme>();
    thread::spawn(move || {
        if let Some(parsed) = run_matugen(&image_path) {
            let _ = tx.send(parsed);
        }
    });
    let theme_c = theme.clone();
    glib::timeout_add_local(std::time::Duration::from_millis(30), move || {
        match rx.try_recv() {
            Ok(parsed) => {
                update_theme_state(&theme_c, parsed);
                glib::ControlFlow::Break
            }
            Err(mpsc::TryRecvError::Disconnected) => glib::ControlFlow::Break,
            Err(mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
        }
    });
}

pub fn watch_wallpaper(theme: &SharedTheme) {
    let (tx, rx) = mpsc::channel::<Theme>();
    thread::spawn(move || {
        let mut last_path = String::new();
        loop {
            if let Ok(o) = Command::new("awww").arg("query").output() {
                let text = String::from_utf8_lossy(&o.stdout);
                if let Some(pos) = text.find("image:") {
                    let img = text[pos + 6..].lines().next().unwrap_or("").trim().to_string();
                    if !img.is_empty() && img != last_path {
                        last_path = img.clone();
                        if let Some(parsed) = run_matugen(Path::new(&img)) {
                            let _ = tx.send(parsed);
                        }
                    }
                }
            }
            thread::sleep(std::time::Duration::from_secs(2));
        }
    });

    let theme_c = theme.clone();
    glib::timeout_add_local(std::time::Duration::from_millis(250), move || {
        while let Ok(parsed) = rx.try_recv() {
            update_theme_state(&theme_c, parsed);
        }
        glib::ControlFlow::Continue
    });
}

fn apply_css(st: &ThemeState) {
    let c = &st.colors;
    let g = &st.glass;
    let use_blur = g.blur_enabled && st.blur_supported;
    let tint = g.tint_override.as_deref().unwrap_or(&c.surface_hex);
    let tint_a = if use_blur {
        g.tint_opacity.clamp(0.0, 1.0)
    } else {
        g.fallback_opacity.clamp(0.0, 1.0)
    };
    let blur_decl = if use_blur && g.blur_radius_px > 0 {
        format!("backdrop-filter: blur({}px);", g.blur_radius_px)
    } else {
        String::new()
    };
    let border_col = g.border_color_hex.as_str();
    let border_a = if use_blur {
        g.border_opacity.clamp(0.0, 1.0)
    } else {
        (g.border_opacity + 0.04).clamp(0.0, 1.0)
    };
    let bw = g.border_width_px;
    let r = g.corner_radius_px;
    let r_card = r.saturating_sub(2).max(8);
    let r_osd = r.saturating_add(4);
    let hi_a = g.inner_highlight_opacity.clamp(0.0, 1.0);
    let hi_dim = (hi_a * 0.2).clamp(0.0, 1.0);
    let sh_a = g.shadow_opacity.clamp(0.0, 1.0);
    let sh_amb = (sh_a * 0.45).clamp(0.0, 1.0);
    let crit_sh_a = (sh_a * 0.9).clamp(0.0, 1.0);
    let crit_amb = (sh_amb * 0.9).clamp(0.0, 1.0);

    let css = format!(
        r#"
window.notch-window {{ background-color: transparent; }}
window.backdrop-window {{ background-color: transparent; }}

.glass-surface {{
    background-color: alpha({tint}, {tint_a:.3});
    background-image: linear-gradient(
        180deg,
        alpha(#ffffff, {hi_a:.3}),
        alpha(#ffffff, {hi_dim:.3})
    );
    border: {bw}px solid alpha({border_col}, {border_a:.3});
    box-shadow:
        0 1px 3px rgba(0, 0, 0, {sh_amb:.3}),
        0 6px 18px rgba(0, 0, 0, {sh_a:.3}),
        inset 0 1px 0 alpha(#ffffff, {hi_a:.3});
    {blur_decl}
}}

.notch-surface.notch-top {{
    border-radius: 0 0 {r}px {r}px;
    border-top: none;
    box-shadow:
        0 1px 3px rgba(0, 0, 0, {sh_amb:.3}),
        0 7px 18px rgba(0, 0, 0, {sh_a:.3}),
        inset 0 -1px 0 alpha(#ffffff, {hi_dim:.3});
}}
.notch-surface.notch-top-left {{
    border-radius: 0 0 {r}px 0;
    border-top: none;
    border-left: none;
    box-shadow:
        1px 1px 3px rgba(0, 0, 0, {sh_amb:.3}),
        5px 7px 18px rgba(0, 0, 0, {sh_a:.3}),
        inset 0 -1px 0 alpha(#ffffff, {hi_dim:.3});
}}
.notch-surface.notch-top-right {{
    border-radius: 0 0 0 {r}px;
    border-top: none;
    border-right: none;
    box-shadow:
        -1px 1px 3px rgba(0, 0, 0, {sh_amb:.3}),
        -5px 7px 18px rgba(0, 0, 0, {sh_a:.3}),
        inset 0 -1px 0 alpha(#ffffff, {hi_dim:.3});
}}
.notch-surface.notch-left {{
    border-radius: 0 {r}px {r}px 0;
    border-left: none;
    box-shadow:
        1px 1px 3px rgba(0, 0, 0, {sh_amb:.3}),
        5px 5px 18px rgba(0, 0, 0, {sh_a:.3}),
        inset -1px 0 0 alpha(#ffffff, {hi_dim:.3});
}}
.notch-surface.notch-bottom {{
    border-radius: {r}px {r}px 0 0;
    border-bottom: none;
    box-shadow:
        0 -1px 3px rgba(0, 0, 0, {sh_amb:.3}),
        0 -7px 18px rgba(0, 0, 0, {sh_a:.3}),
        inset 0 1px 0 alpha(#ffffff, {hi_a:.3});
}}
.notch-surface.notch-power {{
    border-radius: {r}px 0 0 0;
    border-bottom: none;
    border-right: none;
    box-shadow:
        -1px -1px 3px rgba(0, 0, 0, {sh_amb:.3}),
        -5px -7px 18px rgba(0, 0, 0, {sh_a:.3}),
        inset 0 1px 0 alpha(#ffffff, {hi_a:.3});
}}

.hover-strip {{ background-color: rgba(255, 255, 255, 0.01); }}
.hover-pill {{
    background-color: alpha({border_col}, 0.42);
    border: 1px solid alpha({pri}, 0.35);
    border-radius: 99px;
    box-shadow: 0 0 10px alpha({pri}, 0.25);
}}
.notch-content {{
    color: {on_s};
    font-family: "JetBrainsMono Nerd Font", monospace;
    font-size: 12px;
    font-weight: 600;
    text-shadow: 0 1px 2px rgba(0, 0, 0, 0.35);
}}
separator {{
    background-color: alpha({border_col}, 0.11);
    min-width: 1px;
    min-height: 1px;
}}
button.shell-btn {{
    background: transparent;
    border: 1px solid transparent;
    box-shadow: none;
    color: {on_s};
    padding: 4px 8px;
    border-radius: 8px;
    transition: background-color 140ms ease, border-color 140ms ease, color 140ms ease;
}}
button.shell-btn:hover {{
    background-color: alpha({border_col}, 0.11);
    border-color: alpha({border_col}, 0.10);
}}
button.power-btn {{ color: {err}; }}
button.power-btn:hover {{
    background-color: alpha({err}, 0.16);
    border-color: alpha({err}, 0.25);
}}
button.power-btn.active {{
    background-color: alpha({pri}, 0.22);
    border-color: alpha({pri}, 0.38);
}}
label.battery-label {{
    color: alpha({on_s}, 0.92);
    padding: 0 6px;
}}
button.ws-btn {{
    background: transparent;
    border: 1px solid transparent;
    box-shadow: none;
    color: alpha({on_s}, 0.58);
    padding: 3px 6px;
    font-weight: bold;
    border-radius: 8px;
    transition: background-color 140ms ease, border-color 140ms ease, color 140ms ease;
}}
button.ws-btn:hover {{
    color: {on_s};
    background-color: alpha({border_col}, 0.10);
}}
button.ws-btn.active {{
    color: {pri};
    background-color: alpha({pri}, 0.22);
    border-color: alpha({pri}, 0.38);
}}
popover.shell-popover contents {{
    background-color: alpha({tint}, {tint_a:.3});
    background-image: linear-gradient(
        180deg,
        alpha(#ffffff, {hi_a:.3}),
        alpha(#ffffff, {hi_dim:.3})
    );
    color: {on_s};
    border: {bw}px solid alpha({border_col}, {border_a:.3});
    border-radius: {r_card}px;
    padding: 8px;
    box-shadow:
        0 2px 5px rgba(0, 0, 0, {sh_amb:.3}),
        0 10px 22px rgba(0, 0, 0, {sh_a:.3}),
        inset 0 1px 0 alpha(#ffffff, {hi_a:.3});
    text-shadow: 0 1px 2px rgba(0, 0, 0, 0.35);
    {blur_decl}
}}
popover.shell-popover list,
popover.shell-popover row,
popover.shell-popover scrolledwindow {{
    background-color: transparent;
    color: {on_s};
}}
popover.shell-popover row:hover {{
    background-color: alpha({border_col}, 0.10);
    border-radius: 8px;
}}
.quick-panel {{ min-width: 280px; }}
.quick-row {{ padding: 3px 4px; }}
.quick-row label.quick-icon {{ color: {pri}; font-size: 16px; }}
.quick-row label.quick-name {{ color: {on_s}; font-weight: 600; }}
.quick-row label.quick-sub {{ color: alpha({on_s}, 0.62); font-size: 11px; }}
.mpris-icon {{ color: {pri}; font-size: 17px; }}
.mpris-title {{ color: {on_s}; font-weight: 700; }}
.mpris-artist {{ color: alpha({on_s}, 0.62); font-size: 11px; font-weight: 500; }}
button.mpris-btn {{ padding: 3px 6px; font-size: 14px; }}
button.mpris-btn.mpris-play {{ color: {pri}; }}
.quick-panel label.quick-value {{ color: alpha({on_s}, 0.85); font-weight: 600; }}
scale.quick-scale trough {{
    min-height: 6px;
    border-radius: 99px;
    background-color: alpha({border_col}, 0.14);
    border: none;
}}
scale.quick-scale highlight {{
    border-radius: 99px;
    background-color: {pri};
}}
scale.quick-scale slider {{
    background-color: #ffffff;
    border: none;
    box-shadow:
        0 1px 2px rgba(0, 0, 0, 0.45),
        0 2px 6px rgba(0, 0, 0, 0.22);
    min-width: 14px;
    min-height: 14px;
    border-radius: 99px;
    margin: -4px;
}}
switch.quick-switch {{
    background-color: alpha({border_col}, 0.14);
    border: 1px solid alpha({border_col}, 0.14);
    border-radius: 99px;
}}
switch.quick-switch:checked {{
    background-color: {pri};
    border-color: alpha({pri}, 0.65);
}}
button.power-action {{ padding: 6px 10px; }}
button.confirm-btn {{
    background-color: alpha({err}, 0.85);
    border-color: alpha({err}, 0.9);
    color: {tint};
    text-shadow: none;
}}
.confirm-row label.confirm-label {{ color: {on_s}; font-weight: 600; }}
popover.shell-popover entry {{
    background-color: rgba(0, 0, 0, 0.20);
    color: {on_s};
    border: 1px solid alpha({border_col}, 0.12);
    border-radius: 9px;
}}
.tab-bar {{ padding: 0; }}
button.tab-btn {{
    background: transparent;
    border: 1px solid transparent;
    box-shadow: none;
    color: alpha({on_s}, 0.66);
    padding: 5px 12px;
    border-radius: 10px;
    font-weight: 600;
    transition: background-color 140ms ease, border-color 140ms ease, color 140ms ease;
}}
button.tab-btn:hover {{
    color: {on_s};
    background-color: alpha({border_col}, 0.10);
}}
button.tab-btn.active {{
    color: {pri};
    background-color: alpha({pri}, 0.20);
    border-color: alpha({pri}, 0.34);
}}
.tab-body {{ padding: 0 4px; }}
.tab-body entry {{
    background-color: rgba(0, 0, 0, 0.22);
    color: {on_s};
    border: 1px solid alpha({border_col}, 0.14);
    border-radius: 10px;
    padding: 5px 9px;
    transition: border-color 140ms ease, background-color 140ms ease;
}}
.tab-body entry:focus {{
    background-color: rgba(0, 0, 0, 0.28);
    border-color: alpha({pri}, 0.72);
}}
.tab-body scrolledwindow,
.tab-body list,
.tab-body row {{
    background-color: transparent;
    color: {on_s};
}}
.tab-body button.shell-btn {{ padding: 5px 9px; }}
.tab-body button.list-row.selected {{
    background-color: alpha({pri}, 0.24);
    border-color: alpha({pri}, 0.32);
    color: {on_s};
}}
.tab-body scrollbar slider {{
    background-color: alpha({border_col}, 0.24);
    border-radius: 99px;
    min-height: 6px;
    min-width: 6px;
}}
.tab-body scrollbar slider:hover {{
    background-color: alpha({pri}, 0.55);
}}
button.wall-tile {{
    background: alpha(#000000, 0.22);
    border: 3px solid transparent;
    padding: 3px;
    border-radius: 13px;
    opacity: 0.65;
    transition: border-color 90ms ease, background-color 90ms ease, box-shadow 90ms ease, opacity 90ms ease;
}}
button.wall-tile picture {{
    border-radius: 9px;
}}
button.wall-tile:hover {{
    opacity: 0.92;
    border-color: alpha({pri}, 0.60);
    background-color: alpha({pri}, 0.14);
}}
button.wall-tile.active {{
    opacity: 0.92;
    border-color: alpha({pri}, 0.92);
    background-color: alpha({pri}, 0.22);
}}
button.wall-tile.selected {{
    opacity: 1.0;
    border-color: #ffffff;
    background-color: alpha({pri}, 0.34);
    box-shadow:
        0 0 0 2px {pri},
        0 2px 6px rgba(0, 0, 0, {sh_amb:.3}),
        0 6px 16px alpha({pri}, 0.38);
}}
.wall-title {{ color: alpha({on_s}, 0.72); font-weight: 600; }}
button.clip-del {{ color: alpha({err}, 0.9); padding: 5px 8px; }}
button.clip-del:hover {{
    background-color: alpha({err}, 0.20);
    border-color: alpha({err}, 0.30);
}}
.empty-hint {{
    color: alpha({on_s}, 0.58);
    padding: 12px 6px;
    font-weight: 500;
}}
button.clock-btn {{
    background: transparent;
    border: 1px solid transparent;
    box-shadow: none;
    color: {on_s};
    padding: 2px 10px;
    font-size: 11px;
    border-radius: 10px;
    transition: background-color 140ms ease, border-color 140ms ease;
}}
button.clock-btn:hover {{
    background-color: alpha({border_col}, 0.11);
    border-color: alpha({border_col}, 0.12);
}}
.vitals-panel {{
    padding: 10px 6px 6px 6px;
}}
.vitals-panel label.vital-icon {{ color: {pri}; font-size: 14px; }}
.vitals-panel label.vital-name {{ color: alpha({on_s}, 0.66); font-weight: 600; }}
.vitals-panel label.vital-value {{ color: {on_s}; font-weight: 600; }}
progressbar.vital-bar trough {{
    min-height: 6px;
    border-radius: 99px;
    background-color: alpha({border_col}, 0.14);
    border: none;
}}
progressbar.vital-bar progress {{
    min-height: 6px;
    border-radius: 99px;
    background-color: {pri};
}}
.vitals-panel label.vital-warn {{ color: #f9e2af; }}
.vitals-panel label.vital-crit {{ color: {err}; }}
.calendar {{ padding: 2px 4px; }}
.calendar label.cal-title {{ color: {on_s}; font-weight: 700; }}
.calendar label.cal-weekday {{ color: alpha({on_s}, 0.55); font-size: 11px; font-weight: 600; }}
.calendar label.cal-day {{
    color: {on_s};
    font-size: 12px;
    min-width: 26px;
    min-height: 22px;
    border-radius: 99px;
    padding: 1px 2px;
}}
.calendar label.cal-other {{ color: alpha({on_s}, 0.30); }}
.calendar label.cal-today {{
    background-color: {pri};
    color: {tint};
    font-weight: 700;
    text-shadow: none;
    box-shadow: 0 0 10px alpha({pri}, 0.35);
}}
.calendar button.cal-nav {{
    background: transparent;
    border: 1px solid transparent;
    box-shadow: none;
    color: {on_s};
    padding: 1px 8px;
    border-radius: 8px;
    min-height: 0;
    transition: background-color 140ms ease, border-color 140ms ease;
}}
.calendar button.cal-nav:hover {{
    background-color: alpha({border_col}, 0.12);
    border-color: alpha({border_col}, 0.12);
}}
.notif-history-title {{ color: {on_s}; font-weight: 700; }}
.notif-history-sub {{ color: alpha({on_s}, 0.65); font-size: 11px; }}
window.notif-window {{ background-color: transparent; }}
.notif-stack {{ padding: 10px 10px 30px 24px; }}
.notif-card {{
    border-radius: {r_card}px;
    padding: 11px 13px;
    color: {on_s};
    font-family: "JetBrainsMono Nerd Font", monospace;
    font-size: 12px;
    text-shadow: 0 1px 2px rgba(0, 0, 0, 0.35);
    box-shadow:
        -1px 2px 4px rgba(0, 0, 0, {sh_amb:.3}),
        -4px 10px 16px -4px rgba(0, 0, 0, {sh_a:.3}),
        inset 0 1px 0 alpha(#ffffff, {hi_a:.3});
}}
.notif-card.notif-critical {{
    border-color: alpha({err}, 0.55);
    box-shadow:
        -1px 2px 4px rgba(0, 0, 0, {crit_amb:.3}),
        -4px 10px 16px -4px rgba(0, 0, 0, {crit_sh_a:.3}),
        0 0 0 1px alpha({err}, 0.22),
        inset 0 1px 0 alpha({err}, 0.24);
}}
.notif-card label.notif-app {{
    color: alpha({on_s}, 0.58);
    font-size: 10px;
    font-weight: 600;
}}
.notif-card label.notif-summary {{
    color: {on_s};
    font-weight: 700;
    font-size: 13px;
}}
.notif-card label.notif-body {{
    color: alpha({on_s}, 0.86);
    font-weight: 500;
}}
.notif-card button.notif-close {{ color: alpha({on_s}, 0.70); padding: 2px 6px; }}
.notif-card button.notif-action {{
    background-color: alpha({border_col}, 0.12);
    color: {on_s};
    border: 1px solid alpha({border_col}, 0.16);
    border-radius: 8px;
    padding: 3px 10px;
    font-weight: 600;
    transition: background-color 140ms ease, border-color 140ms ease;
}}
.notif-card button.notif-action:hover {{
    background-color: alpha({pri}, 0.28);
    border-color: alpha({pri}, 0.42);
}}
window.osd-window {{ background-color: transparent; }}
.osd-pill {{
    border-radius: {r_osd}px;
    padding: 11px 18px;
    color: {on_s};
    font-family: "JetBrainsMono Nerd Font", monospace;
    font-size: 13px;
    font-weight: 700;
    text-shadow: 0 1px 2px rgba(0, 0, 0, 0.35);
}}
.osd-icon {{ color: {pri}; font-size: 16px; }}
.osd-value {{ color: {on_s}; }}
progressbar.osd-bar trough {{
    min-height: 8px;
    border-radius: 99px;
    background-color: alpha({border_col}, 0.16);
    border: none;
}}
progressbar.osd-bar progress {{
    min-height: 8px;
    border-radius: 99px;
    background-color: {pri};
}}
"#,
        tint = tint,
        tint_a = tint_a,
        blur_decl = blur_decl,
        border_col = border_col,
        border_a = border_a,
        bw = bw,
        r = r,
        r_card = r_card,
        r_osd = r_osd,
        hi_a = hi_a,
        hi_dim = hi_dim,
        sh_a = sh_a,
        sh_amb = sh_amb,
        crit_sh_a = crit_sh_a,
        crit_amb = crit_amb,
        on_s = c.on_surface_hex,
        pri = c.primary_hex,
        err = c.error_hex,
    );
    st.provider.load_from_string(&css);
}
