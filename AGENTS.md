# AGENTS.md

Guidance for working in `niri-notch-shell`, a Wayland desktop shell for the **niri** compositor built with Rust, GTK4, and `gtk4-layer-shell`.

## Build & Run

```bash
cargo check               # fast type/compile check
cargo build               # debug build (target/debug/niri-notch-shell)
cargo build --release     # release build
cargo run                 # start the shell (single-instance)
NOTCH_DEBUG_CLOCK=1 cargo run  # log top clock geometry/mapping diagnostics after 800 ms
NOTCH_DISABLE_BLUR=1 cargo run # force solid translucent fallback (disable backdrop-filter)
NOTCH_BLUR_RADIUS=24 cargo run # override GLASS_BLUR_RADIUS_PX at runtime
```

Because the app is a single-instance `gio::Application` (`dev.niri.notch-shell`, `HANDLES_COMMAND_LINE`), running it with arguments forwards them to the already-running process and exits:

```bash
niri-notch-shell apps             # aliases: app-launcher, launcher
niri-notch-shell wallpaper        # aliases: wallpapers, wallpaper-picker
niri-notch-shell clipboard        # aliases: clip
niri-notch-shell notifications    # aliases: notification, notif, alerts
niri-notch-shell volume-up        # also: volume-down, volume-mute, mic-mute
niri-notch-shell brightness-up    # also: brightness-down
```

Stop the existing instance before starting a newly built binary; invoking without arguments on a running instance is a no-op.

## Architecture

- **`src/main.rs`**: Builds the `Application`, wires `connect_command_line` to `modules::osd::handle_cli` then `modules::notch::open_from_cli`, and mounts theme + all modules once on the first `activate`.
- **`src/audio.rs`**: Shared `wpctl` volume reader and Nerd Font icon helpers (`DEFAULT_SINK`, `DEFAULT_SOURCE`, `read_volume`, `sink_icon`, `mic_icon`) used by `osd.rs` and `powermenu.rs`.
- **`src/layer.rs`**: Shared layer-shell primitives:
  - `spawn_notch(app, theme, cfg, child, lock_open) -> NotchHandle` — creates a `Layer::Overlay` window wrapping `child` in a CSS-styled frosted glass container (`.glass-surface.notch-surface` with `TopNotch`, `TopRightNotch`, `LeftTab`, `BottomNotch`, `PowerNotch` rounding/edge rules and transparent shadow margins on floating edges). When `cfg.auto_hide` is true, wraps content in a `Revealer` with a hover strip/pill, `peek(duration)`, and a shared pointer-leave hide timer gated by `lock_open` and hover state.
  - `spawn_backdrop(app, on_dismiss) -> Backdrop` — full-screen transparent `Layer::Bottom` window used behind expanded panels to dismiss on desktop clicks.
- **`src/niri.rs`**: `niri-ipc` event stream helpers (`subscribe_workspaces`, `focus_workspace`, and a single shared fan-out `subscribe_focus_changes`) running on background threads and polled via `std::sync::mpsc` + `glib::timeout_add_local` (40 ms).
- **`src/theme.rs`**: `SharedTheme` (`Rc<RefCell<ThemeState>>`) holding colors, `GlassConfig` (defaults at the top of the file, optional overrides in `~/.config/niri-notch-shell/glass.json`, plus `NOTCH_DISABLE_BLUR` / `NOTCH_BLUR_RADIUS` env overrides), detected `blur_supported` state, and a display-level `CssProvider`. Uses GTK 4.22+ `backdrop-filter: blur(...)` (`ext-background-effect-v1` on `niri` >= 26.04) with automatic fallback to `GLASS_FALLBACK_OPACITY`. Parses `matugen` JSON (cached at `~/.cache/niri-notch-shell-matugen.json`) and polls `awww query` every 2 s in a background thread to follow wallpaper changes. Also provides `apply_matugen_image_async`.
- **`src/modules/`**:
  - `clock.rs` — Top-center always-visible clock (`niri-shell-clock`); clicking toggles the `vitals` panel.
  - `mpris.rs` — Top-left auto-hiding MPRIS now-playing notch (`niri-shell-mpris`) with title/artist and previous/play-pause/next controls; polls `playerctl`, peeks on track changes, and hides when no player is active.
  - `vitals.rs` — Calendar widget + live system stats from `/proc/{stat,net/dev,meminfo,loadavg,uptime}`, `/sys/class/{thermal,power_supply}`, and async `df -B1 /` (cached every 5 ticks).
  - `notch.rs` — Bottom-center auto-hiding tabbed hub (`niri-shell-notch`) with `Apps` (`gio::AppInfo`), `Wallpaper` (`~/Pictures/Wallpapers`, cached tiles + parallel `magick` thumbnails at `~/.cache/niri-notch-shell/wall-thumbs`), `Clipboard` (async `cliphist` + `wl-copy`, `Delete` removes selected entry), and `Alerts` (notification history with unread badge, click/`Enter` to copy). Handles `Alt+Space`/`Alt+W`/`Alt+V`/`Alt+N`/`Alt+A`, `Tab`/`Shift+Tab`, and media/brightness keys while holding exclusive keyboard focus.
  - `notifications.rs` — `org.freedesktop.Notifications` D-Bus server (`zbus` on a `notif-dbus` tokio thread), overlay toast stack (`niri-shell-notifications`, max 4 visible, 5 s default timeout), Do Not Disturb state (`is_dnd`/`set_dnd`), unread counter, and in-memory history (max 60) with a listener hook for `notch.rs`.
  - `osd.rs` — Bottom overlay pill (`niri-shell-osd`, 1.5 s auto-hide) driven by `wpctl` and `brightnessctl`.
  - `powermenu.rs` — Bottom-right auto-hiding battery + power notch (`niri-shell-power`) expanding quick settings (async snapshot refresh on open, 80 ms debounced speaker/mic/brightness sliders, Wi-Fi via `nmcli`, Bluetooth via `bluetoothctl`, Do Not Disturb switch) and power actions (`swaylock`, `niri msg action quit`, `systemctl suspend|reboot|poweroff`).
  - `tray.rs` — Top-right auto-hiding StatusNotifierItem tray (`niri-shell-tray`) using `system-tray` on a tokio thread with arrowless glass `Popover` menus.
  - `workspaces.rs` — Left auto-hiding tab (`niri-shell-workspaces`) showing all niri workspaces and peeking briefly on workspace switches.

## External Runtime Dependencies

- Compositor / desktop: `niri` (`$NIRI_SOCKET`), `awww`, `matugen`, `swaylock`, `systemctl`
- Media / utilities: `wpctl`, `brightnessctl`, `nmcli`, `bluetoothctl`, `playerctl`, `cliphist`, `wl-copy`, `magick`, `df`
- Font: `JetBrainsMono Nerd Font`

## Conventions & Gotchas

- **Active CSS is in `src/theme.rs::apply_css`**: Add or edit styles inside `apply_css` using `{tint}`, `{on_s}`, `{pri}`, `{err}`, and `{border_col}` theme placeholders.
- **No GTK access from background threads**: Spawn blocking/async work on `std::thread` or a `tokio` runtime, send snapshots over `std::sync::mpsc`, and drain them on the main loop with `glib::timeout_add_local`. Share GTK-thread state via `Rc<RefCell<...>>` / `Rc<Cell<...>>`.
- **Expanded panel pattern**: When opening an interactive panel, set `lock_open.set(true)` (for `auto_hide: true` notches), call `notch.set_revealed(true)` and `backdrop.show()`, switch to `KeyboardMode::Exclusive`, handle `Escape` in `PropagationPhase::Capture`, and subscribe to `niri::subscribe_focus_changes` with a ~250 ms grace period after open.
- **Hidden vertical `Revealer` width**: A hidden vertical `Revealer` still reports its child's width and stretches the collapsed notch (see `src/modules/clock.rs`). Call `revealer.set_visible(false)` after the hide transition when collapsed width must stay compact.
- **Pinned `niri-ipc`**: `Cargo.toml` pins `niri-ipc = "=26.4.0"` to match the target niri compositor IPC protocol version.
