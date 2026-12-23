# Niri Notch Shell — Rust Rice

A frosted-glass desktop shell and complete Niri rice written in **Rust** with **GTK4** and **gtk4-layer-shell**. It replaces the usual bar with slim, auto-hiding notch surfaces around the edges of the screen.

**Repository:** https://github.com/Kishan362/Rust_rice

## Features

- **Top-center clock** with expandable system vitals panel (CPU, memory, network, disk, temperatures, battery, calendar)
- **Top-left MPRIS media notch** — auto-hides, peeks on track changes, shows title/artist and previous / play-pause / next controls
- **Top-right system tray** — auto-hiding StatusNotifierItem tray with glass popover menus
- **Left workspace tab** — auto-hiding Niri workspace switcher with hover preview
- **Bottom-center notch hub** — Apps launcher, Wallpaper picker with live thumbnails, Clipboard history (`cliphist`), and notification history
- **Bottom-right power notch** — battery indicator, quick settings (volume, mic, brightness, Wi-Fi, Bluetooth, Do Not Disturb) and power actions
- **OSD overlay** for volume, microphone and brightness
- **Desktop notifications** via `org.freedesktop.Notifications` with toast stack, Do Not Disturb, and history
- **Matugen dynamic theming** — follows the wallpaper palette across the shell, Niri borders, Kitty, Rofi, Starship, and Fish
- **Frosted-glass styling** with `backdrop-filter` blur on Niri 26.04+ and solid translucent fallback
- **Layered, clipped-safe shadows** tuned per screen-anchored notch direction

## Quick Install

### Arch Linux (recommended)

```bash
git clone https://github.com/Kishan362/Rust_rice.git ~/niri-notch-shell
cd ~/niri-notch-shell/rice
./install.sh --packages
```

The installer builds the shell, installs it to `~/.local/bin/niri-notch-shell`, installs the Niri/Kitty/Rofi/Matugen/GTK/Swayidle configs with backups, copies the wallpaper, and generates the matugen palette.

If dependencies are already installed:

```bash
git clone https://github.com/Kishan362/Rust_rice.git ~/niri-notch-shell
cd ~/niri-notch-shell/rice
./install.sh
```

Preview changes first with:

```bash
./install.sh --dry-run
```

More installer details are in [`rice/README.md`](rice/README.md).

### After installing

1. Check `~/.config/niri/config.kdl` for your monitor output name (default is `eDP-1`). List yours with `niri msg outputs`.
2. Reload Niri with `Super+Shift+R`, or log out and back in.
3. The shell starts automatically from Niri's `spawn-at-startup`.

## Manual Build & Run

Requirements: Rust toolchain, GTK 4.22+, `gtk4-layer-shell`, and the runtime utilities listed in [`rice/packages-arch.txt`](rice/packages-arch.txt).

```bash
cargo check
cargo build --release
./target/release/niri-notch-shell
```

> The app is a single-instance `gio::Application` (`dev.niri.notch-shell`). Running it while already active forwards arguments to the existing instance. Stop the running instance before starting a newly built binary.

### CLI commands

```bash
niri-notch-shell apps          # bottom-center Apps tab
niri-notch-shell wallpaper     # Wallpaper picker
niri-notch-shell clipboard     # Clipboard history
niri-notch-shell notifications # Notification history
niri-notch-shell volume-up     # OSD helpers
niri-notch-shell volume-down
niri-notch-shell volume-mute
niri-notch-shell mic-mute
niri-notch-shell brightness-up
niri-notch-shell brightness-down
```

## Keybindings

| Shortcut | Action |
| --- | --- |
| `Alt+Space` | Toggle Apps tab |
| `Alt+W` | Toggle Wallpaper picker |
| `Alt+V` | Toggle Clipboard history |
| `Super+Return` | Kitty terminal |
| `Super+Space` | Rofi launcher |
| `Super+E` | Nautilus |
| `Super+B` | Zen Browser |
| `Super+L` | Lock screen (`swaylock`) |
| `Super+1..5` | Switch workspaces |
| `Super+Shift+1..5` | Move window to workspace |
| `Super+F` | Fullscreen |
| `Super+Q` | Close window |
| Media / brightness keys | Shell OSD via `wpctl` / `brightnessctl` |

## Configuration

- **Shell glass overrides:** `~/.config/niri-notch-shell/glass.json` (see constants at the top of `src/theme.rs`)
  - `blur_enabled`, `blur_radius_px`, `tint_override`, `tint_opacity`, `fallback_opacity`, `border_opacity`, `corner_radius_px`, `inner_highlight_opacity`, `shadow_opacity`
- **Environment overrides:**
  - `NOTCH_DISABLE_BLUR=1` — force solid translucent fallback
  - `NOTCH_BLUR_RADIUS=24` — override blur radius
  - `NOTCH_DEBUG_CLOCK=1` — log top clock geometry diagnostics
- **Rice configs:** `~/.config/niri/`, `~/.config/kitty/`, `~/.config/rofi/`, `~/.config/matugen/`, `~/.config/gtk-3.0/`, `~/.config/gtk-4.0/`
- **Wallpaper:** `~/Pictures/Wallpapers/land.jpg`

Regenerate colors after changing wallpaper:

```bash
matugen image ~/Pictures/Wallpapers/land.jpg --source-color-index 0
```

## Runtime Dependencies

- **Desktop:** `niri` (>= 26.04 for compositor blur), `awww`, `matugen`, `swaylock`, `swayidle`, `systemctl`
- **Utilities:** `wpctl`, `brightnessctl`, `nmcli`, `bluetoothctl`, `playerctl`, `cliphist`, `wl-copy`, `magick`, `df`, `grim`, `slurp`
- **Fonts:** JetBrains Mono Nerd Font (`ttf-jetbrains-mono-nerd`)

## Project Layout

```text
src/
  main.rs              Application entry and module mounting
  layer.rs             Layer-shell notch windows, auto-hide revealers, shadows
  theme.rs             Matugen palette, glass config, CSS generation
  audio.rs             Shared wpctl helpers
  niri.rs              Niri IPC event subscriptions
  modules/
    clock.rs           Top-center clock + vitals panel
    mpris.rs           Top-left MPRIS media notch
    tray.rs            Top-right system tray
    workspaces.rs      Left workspace tab
    notch.rs           Bottom-center Apps/Wallpaper/Clipboard/Alerts hub
    powermenu.rs       Bottom-right quick settings + power menu
    osd.rs             Volume/brightness OSD
    notifications.rs   Notification daemon + toast stack
    vitals.rs          Calendar + system stats
rice/
  install.sh           One-command rice installer
  config/              Niri, Kitty, Rofi, Matugen, GTK, Swayidle configs
  wallpapers/          Default wallpaper
  README.md            Rice installer details
```

## License

No license has been specified yet. Add one before redistributing.
