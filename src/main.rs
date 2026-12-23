mod audio;
mod layer;
mod modules;
mod niri;
mod theme;

use gtk4::prelude::*;
use gtk4::{gio, glib, Application};
use std::cell::Cell;
use std::rc::Rc;

fn main() -> glib::ExitCode {
    let app = Application::builder()
        .application_id("dev.niri.notch-shell")
        .flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();

    // The first instance owns the D-Bus name; later invocations (e.g. from
    // niri keybindings: `niri-notch-shell wallpaper`) forward their arguments
    // here and exit, so shortcuts toggle tabs in the already-running shell.
    app.connect_command_line(|app, cmdline| {
        app.activate();
        let args = cmdline.arguments();
        if let Some(arg) = args.get(1).and_then(|a| a.to_str()) {
            if !modules::osd::handle_cli(arg) {
                modules::notch::open_from_cli(arg);
            }
        }
        glib::ExitCode::SUCCESS
    });

    // `activate` fires on every remote invocation too; mount the shell once.
    let mounted = Rc::new(Cell::new(false));
    app.connect_activate(move |app| {
        if mounted.replace(true) {
            return;
        }
        let theme = theme::init_theme();
        theme::watch_wallpaper(&theme);
        modules::clock::mount(app, &theme);
        modules::mpris::mount(app, &theme);
        modules::notifications::mount(app, &theme);
        modules::tray::mount(app, &theme);
        modules::workspaces::mount(app, &theme);
        modules::notch::mount(app, &theme);
        modules::osd::mount(app, &theme);
        modules::powermenu::mount(app, &theme);
    });

    app.run()
}
