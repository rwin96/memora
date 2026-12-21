//! Memora — your clipboard, remembered.

mod app;
mod autostart;
mod bridge;
mod db;
mod images;
mod library;
mod popup;
mod preferences;
mod preview;
mod stage;
mod theme;
mod ui;
mod update;
mod x11;

use std::collections::HashMap;

use adw::prelude::*;
use gtk::gio;
use gtk::glib::{self, Variant};

use app::{APP_ID, Memora};

fn main() -> glib::ExitCode {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--toggle") {
        return toggle_running_instance();
    }
    // `--background`: start silently (used by "Start at login"). Otherwise
    // launching Memora opens the history library.
    let background = args.iter().any(|a| a == "--background");
    let app = adw::Application::builder().application_id(APP_ID).build();
    let _memora = Memora::new(&app, background);
    // GApplication must not try to parse our flags.
    app.run_with_args(&args[..1])
}

/// `memora --toggle`: for desktops without the GNOME bridge (i3: see
/// `scripts/install-i3.sh`), bind a custom shortcut to this command.
fn toggle_running_instance() -> glib::ExitCode {
    let res = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE).and_then(|bus| {
        let params = (
            "toggle-popup",
            Vec::<Variant>::new(),
            HashMap::<String, Variant>::new(),
        );
        bus.call_sync(
            Some(APP_ID),
            &format!("/{}", APP_ID.replace('.', "/")),
            "org.freedesktop.Application",
            "ActivateAction",
            Some(&params.to_variant()),
            None,
            gio::DBusCallFlags::NONE,
            2000,
            gio::Cancellable::NONE,
        )
    });
    match res {
        Ok(_) => glib::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("memora: is Memora running? {}", e.message());
            glib::ExitCode::FAILURE
        }
    }
}
