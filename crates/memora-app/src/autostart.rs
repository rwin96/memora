//! "Start at login" via an XDG autostart entry (works on any desktop).

use std::fs;
use std::path::PathBuf;

use gtk::glib;

use crate::app::APP_ID;

fn entry_path() -> PathBuf {
    glib::user_config_dir()
        .join("autostart")
        .join(format!("{APP_ID}.desktop"))
}

pub fn is_enabled() -> bool {
    fs::read_to_string(entry_path())
        .map(|s| {
            !s.lines()
                .any(|l| l.trim() == "Hidden=true" || l.trim() == "X-GNOME-Autostart-enabled=false")
        })
        .unwrap_or(false)
}

pub fn set_enabled(enabled: bool) -> std::io::Result<()> {
    let path = entry_path();
    if !enabled {
        return match fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
    }
    let exe = std::env::current_exe()?;
    fs::create_dir_all(path.parent().expect("autostart dir has a parent"))?;
    fs::write(
        &path,
        format!(
            "[Desktop Entry]\nType=Application\nName=Memora\nComment=Your clipboard, remembered\n\
             Exec={} --background\nIcon=io.github.memora.Memora\nTerminal=false\nNoDisplay=true\nX-GNOME-Autostart-enabled=true\n",
            exe.display()
        ),
    )
}
