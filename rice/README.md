# Niri Notch Rice

Self-contained installer folder for this Niri desktop rice. Keep this folder
inside the `niri-notch-shell` checkout (or set `NIRI_SHELL_SRC` to the checkout
path), then run the installer.

## What gets installed

| Rice file | Target |
| --- | --- |
| `config/niri/config.kdl`, `colors.kdl` | `~/.config/niri/` |
| `config/kitty/` | `~/.config/kitty/` |
| `config/rofi/` | `~/.config/rofi/` |
| `config/matugen/` | `~/.config/matugen/` |
| `config/swayidle/config` | `~/.config/swayidle/config` |
| `config/quickshell/lock.sh` | `~/.config/quickshell/lock.sh` |
| `config/gtk-3.0/`, `config/gtk-4.0/` | `~/.config/gtk-3.0/`, `~/.config/gtk-4.0/` |
| `config/starship.toml` | `~/.config/starship.toml` |
| `config/fish/conf.d/colors.fish` | `~/.config/fish/conf.d/colors.fish` |
| `config/zshrc` | `~/.zshrc` |
| `wallpapers/land.jpg` | `~/Pictures/Wallpapers/land.jpg` |
| Shell binary built from repo | `~/.local/bin/niri-notch-shell` |

The installer also expands the `@HOME@` and `@SHELL_BIN@` placeholders in
`config.kdl`, `rofi/config.rasi`, and `zshrc`, so the rice works for any user
and any checkout location. Any files it replaces are backed up first to
`~/.config-backup-niri-rice-<timestamp>/`.

## Install

### Arch Linux (all dependencies)

```bash
cd ~/niri-notch-shell/rice
./install.sh --packages
```

### If dependencies are already installed

```bash
cd ~/niri-notch-shell/rice
./install.sh
```

The installer:

1. Installs missing Arch packages (only with `--packages`).
2. Builds `niri-notch-shell` in release mode and installs it to
   `~/.local/bin/niri-notch-shell`.
3. Installs all configs with backups.
4. Copies the wallpaper and generates the matugen palette.
5. Starts the shell and sets the wallpaper if running in a Wayland session.

### Options

```text
--packages    Install required Arch packages with pacman first
--skip-build  Do not build; install the existing target/release binary
--dry-run     Preview all changes without writing anything
-h, --help    Show usage
```

## Finish setup

1. Check `~/.config/niri/config.kdl`, especially the monitor output block
   (`output "eDP-1"`); change it to your monitor name with `niri msg outputs`.
2. Reload niri with `Super+Shift+R`, or log out and back into niri.
3. If the notch shell is not running yet, start it once:
   ```bash
   ~/.local/bin/niri-notch-shell &
   ```
4. Wallpaper is at `~/Pictures/Wallpapers/land.jpg`; regenerate colors anytime
   with:
   ```bash
   matugen image ~/Pictures/Wallpapers/land.jpg --source-color-index 0
   ```

## Keybindings

- `Alt+Space` — Apps tab in the bottom-center notch
- `Alt+W` — Wallpaper picker
- `Alt+V` — Clipboard history
- `Super+L` — Lock screen
- `Super+Space` — Rofi launcher
- `Super+Return` — Kitty terminal
- `Super+1..5` — Switch workspaces
- Media/brightness keys — Notch OSD and `playerctl`

## Notes

- Optional apps referenced by `config.kdl` (Nautilus, Zen Browser, Discord,
  mpv, qt6ct) are not installed automatically; install them separately if you
  want those keybindings to launch them.
- Fonts: the config expects JetBrains Mono Nerd Font, Iosevka Nerd Font Thin
  Italic, and Futura Icon Pack (the last two are used by GTK apps if present).
- The top-left MPRIS notch requires `playerctl` and appears automatically when
  a player is active.
