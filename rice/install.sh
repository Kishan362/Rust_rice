#!/usr/bin/env bash
# Install the Niri Notch rice from this folder.
set -euo pipefail

RICE_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
DEFAULT_REPO_DIR="$(cd -- "$RICE_DIR/.." && pwd)"
SHELL_SRC="${NIRI_SHELL_SRC:-$DEFAULT_REPO_DIR}"
CONFIG_SRC="$RICE_DIR/config"
INSTALL_BIN="$HOME/.local/bin/niri-notch-shell"
WALLPAPER_SRC="$RICE_DIR/wallpapers/land.jpg"
WALLPAPER_DST="$HOME/Pictures/Wallpapers/land.jpg"
BACKUP_DIR="$HOME/.config-backup-niri-rice-$(date +%Y%m%d-%H%M%S)"

INSTALL_PACKAGES=0
DRY_RUN=0
SKIP_BUILD=0

# Arch packages required by the shell and its keybindings.
ARCH_PACKAGES=(
    base-devel pkgconf rust
    niri awww matugen gtk4 gtk4-layer-shell
    kitty fish zsh starship
    rofi swaylock swayidle
    wireplumber brightnessctl networkmanager bluez bluez-utils
    playerctl cliphist wl-clipboard
    grim slurp imagemagick
    papirus-icon-theme adw-gtk-theme ttf-jetbrains-mono-nerd
    btop
)

log() { printf '\033[1;36m==>\033[0m %s\n' "$*"; }
warn() { printf '\033[1;33m==>\033[0m %s\n' "$*" >&2; }
die() { printf '\033[1;31merror:\033[0m %s\n' "$*" >&2; exit 1; }

usage() {
    cat <<'EOF'
Usage: ./install.sh [options]

Installs the Niri Notch rice configs, wallpaper, and the niri-notch-shell binary.

Options:
  --packages    Install required Arch packages with pacman before installing.
  --skip-build  Do not run cargo build; install an existing release binary.
  --dry-run     Print what would be done without changing files.
  -h, --help    Show this help.

Environment:
  NIRI_SHELL_SRC  Path to the niri-notch-shell source checkout
                  (default: parent of this rice folder).
EOF
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --packages) INSTALL_PACKAGES=1 ;;
        --skip-build) SKIP_BUILD=1 ;;
        --dry-run) DRY_RUN=1 ;;
        -h|--help) usage; exit 0 ;;
        *) die "Unknown option: $1 (try --help)" ;;
    esac
    shift
done

run() {
    if (( DRY_RUN )); then
        printf '    [dry-run]'
        printf ' %q' "$@"
        printf '\n'
    else
        "$@"
    fi
}

escape_sed() {
    printf '%s' "$1" | sed -e 's/[\\&|]/\\&/g'
}

backup_existing() {
    local target="$1"
    [[ -e "$target" || -L "$target" ]] || return 0
    local rel="${target#"$HOME"/}"
    local dest="$BACKUP_DIR/$rel"
    if (( DRY_RUN )); then
        printf '    [dry-run] backup %s -> %s\n' "$target" "$dest"
        return 0
    fi
    mkdir -p "$(dirname "$dest")"
    cp -a "$target" "$dest"
}

# Copy a config file to its destination, expanding @HOME@ / @SHELL_BIN@
# placeholders and backing up any existing file first.
render_file() {
    local src="$1" dest="$2" mode="${3:-0644}"
    if (( DRY_RUN )); then
        printf '    [dry-run] install %s -> %s\n' "$src" "$dest"
        return 0
    fi
    backup_existing "$dest"
    mkdir -p "$(dirname "$dest")"
    local tmp home_re bin_re
    tmp="$(mktemp)"
    home_re="$(escape_sed "$HOME")"
    bin_re="$(escape_sed "$INSTALL_BIN")"
    sed -e "s|@HOME@|$home_re|g" -e "s|@SHELL_BIN@|$bin_re|g" "$src" > "$tmp"
    install -m "$mode" "$tmp" "$dest"
    rm -f "$tmp"
}

install_packages() {
    if ! command -v pacman >/dev/null 2>&1; then
        warn "pacman not found; install the packages listed in packages-arch.txt manually."
        return 0
    fi
    log "Installing Arch packages..."
    if (( DRY_RUN )); then
        printf '    [dry-run] sudo pacman -S --needed'
        printf ' %q' "${ARCH_PACKAGES[@]}"
        printf '\n'
        return 0
    fi
    sudo pacman -S --needed "${ARCH_PACKAGES[@]}"
}

check_dependencies() {
    local -a missing=()
    local pair cmd pkg
    for pair in \
        "niri:niri" "awww:awww" "matugen:matugen" "wpctl:wireplumber" \
        "brightnessctl:brightnessctl" "nmcli:networkmanager" "bluetoothctl:bluez-utils" \
        "playerctl:playerctl" "cliphist:cliphist" "wl-copy:wl-clipboard" \
        "grim:grim" "slurp:slurp" "magick:imagemagick" \
        "kitty:kitty" "rofi:rofi" "swaylock:swaylock" "swayidle:swayidle" \
        "fish:fish" "starship:starship"; do
        cmd="${pair%%:*}"
        pkg="${pair##*:}"
        if ! command -v "$cmd" >/dev/null 2>&1; then
            missing+=("$cmd (package: $pkg)")
        fi
    done
    if (( ${#missing[@]} > 0 )); then
        warn "Some dependencies were not found:"
        printf '    - %s\n' "${missing[@]}" >&2
        warn "On Arch, rerun with --packages or install packages-arch.txt."
    fi
}

build_and_install_shell() {
    local binary="$SHELL_SRC/target/release/niri-notch-shell"
    if [[ ! -f "$SHELL_SRC/Cargo.toml" ]]; then
        die "niri-notch-shell source not found at $SHELL_SRC (set NIRI_SHELL_SRC)."
    fi
    if (( ! SKIP_BUILD )); then
        command -v cargo >/dev/null 2>&1 || die "cargo not found; install rust or pass --skip-build."
        log "Building niri-notch-shell (release)..."
        if (( DRY_RUN )); then
            printf '    [dry-run] (cd %q && cargo build --release)\n' "$SHELL_SRC"
        else
            (cd "$SHELL_SRC" && cargo build --release)
        fi
    fi
    [[ -f "$binary" || $DRY_RUN -eq 1 ]] || die "Missing $binary; run without --skip-build first."
    log "Installing shell binary to $INSTALL_BIN"
    run mkdir -p "$(dirname "$INSTALL_BIN")"
    if (( DRY_RUN )); then
        printf '    [dry-run] install -m 0755 %q %q\n' "$binary" "$INSTALL_BIN"
    else
        install -m 0755 "$binary" "$INSTALL_BIN"
    fi
}

install_configs() {
    log "Installing configuration files into $HOME/.config..."
    run mkdir -p \
        "$HOME/.config/niri" \
        "$HOME/.config/kitty" \
        "$HOME/.config/rofi/type-2" \
        "$HOME/.config/matugen/templates" \
        "$HOME/.config/swayidle" \
        "$HOME/.config/quickshell" \
        "$HOME/.config/gtk-3.0" \
        "$HOME/.config/gtk-4.0" \
        "$HOME/.config/fish/conf.d" \
        "$HOME/.config/hypr" \
        "$HOME/.cache/quickshell"

    render_file "$CONFIG_SRC/niri/config.kdl" "$HOME/.config/niri/config.kdl"
    render_file "$CONFIG_SRC/niri/colors.kdl" "$HOME/.config/niri/colors.kdl"

    render_file "$CONFIG_SRC/kitty/kitty.conf" "$HOME/.config/kitty/kitty.conf"
    render_file "$CONFIG_SRC/kitty/theme.conf" "$HOME/.config/kitty/theme.conf"

    render_file "$CONFIG_SRC/rofi/config.rasi" "$HOME/.config/rofi/config.rasi"
    render_file "$CONFIG_SRC/rofi/type-2/colors.rasi" "$HOME/.config/rofi/type-2/colors.rasi"
    render_file "$CONFIG_SRC/rofi/type-2/style-15.rasi" "$HOME/.config/rofi/type-2/style-15.rasi"

    render_file "$CONFIG_SRC/matugen/config.toml" "$HOME/.config/matugen/config.toml"
    local tpl
    for tpl in "$CONFIG_SRC"/matugen/templates/*; do
        render_file "$tpl" "$HOME/.config/matugen/templates/$(basename "$tpl")"
    done

    render_file "$CONFIG_SRC/swayidle/config" "$HOME/.config/swayidle/config"
    render_file "$CONFIG_SRC/quickshell/lock.sh" "$HOME/.config/quickshell/lock.sh" 0755

    render_file "$CONFIG_SRC/gtk-3.0/settings.ini" "$HOME/.config/gtk-3.0/settings.ini"
    render_file "$CONFIG_SRC/gtk-4.0/settings.ini" "$HOME/.config/gtk-4.0/settings.ini"

    render_file "$CONFIG_SRC/starship.toml" "$HOME/.config/starship.toml"
    render_file "$CONFIG_SRC/fish/conf.d/colors.fish" "$HOME/.config/fish/conf.d/colors.fish"
    render_file "$CONFIG_SRC/zshrc" "$HOME/.zshrc"

    # Match the native GTK4 theme setup used by the rice.
    local gtk4_theme="/usr/share/themes/adw-gtk3-dark/gtk-4.0"
    if [[ -d "$gtk4_theme" ]]; then
        local item target
        for item in assets gtk.css gtk-dark.css; do
            target="$HOME/.config/gtk-4.0/$item"
            [[ -e "$gtk4_theme/$item" ]] || continue
            backup_existing "$target"
            if (( DRY_RUN )); then
                printf '    [dry-run] link %s -> %s\n' "$target" "$gtk4_theme/$item"
            else
                ln -sfn "$gtk4_theme/$item" "$target"
            fi
        done
    else
        warn "GTK4 theme adw-gtk3-dark not found; skipping GTK4 theme symlinks."
    fi
}

install_wallpaper() {
    [[ -f "$WALLPAPER_SRC" ]] || return 0
    if [[ -e "$WALLPAPER_DST" ]]; then
        log "Keeping existing wallpaper at $WALLPAPER_DST"
    else
        log "Installing wallpaper to $WALLPAPER_DST"
        run mkdir -p "$(dirname "$WALLPAPER_DST")"
        run install -m 0644 "$WALLPAPER_SRC" "$WALLPAPER_DST"
    fi

    if (( DRY_RUN )); then
        return 0
    fi

    # Initialize the matugen palette from the wallpaper when possible.
    if command -v matugen >/dev/null 2>&1 && [[ -f "$WALLPAPER_DST" ]]; then
        log "Generating matugen palette from wallpaper..."
        if ! matugen image "$WALLPAPER_DST" --source-color-index 0 >/dev/null 2>&1; then
            warn "matugen palette generation failed; shipped fallback colors were installed."
        fi
    fi

    if command -v awww >/dev/null 2>&1 \
        && [[ -n "${WAYLAND_DISPLAY:-}${NIRI_SOCKET:-}" ]] \
        && [[ -f "$WALLPAPER_DST" ]]; then
        awww img "$WALLPAPER_DST" >/dev/null 2>&1 || true
    fi
}

main() {
    if (( INSTALL_PACKAGES )); then
        install_packages
    fi
    if (( ! INSTALL_PACKAGES )); then
        check_dependencies
    fi

    build_and_install_shell
    install_configs
    install_wallpaper

    log "Done."
    printf '\n'
    printf 'Next steps:\n'
    printf '  1. Review ~/.config/niri/config.kdl (especially the eDP-1 output block).\n'
    printf '  2. Reload niri with Super+Shift+R, or log out and back into niri.\n'
    printf '  3. If the shell was not started by niri yet: %s &\n' "$INSTALL_BIN"
    printf '  4. Wallpaper: %s (or use the Wallpaper tab in the notch shell).\n' "$WALLPAPER_DST"
    if [[ -d "$BACKUP_DIR" ]]; then
        printf '\nPrevious configs were backed up to:\n  %s\n' "$BACKUP_DIR"
    fi
}

main
