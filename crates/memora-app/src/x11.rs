//! Clipboard backend for X11 sessions (i3 and other X11 window managers).
//!
//! X11 lets any client watch and own the CLIPBOARD selection, so no Shell
//! extension is needed: GDK reports owner changes (XFixes) and reads or
//! writes the data, and `x11rb` names the app that had focus when the copy
//! happened. Events are the same [`BridgeEvent`]s the GNOME bridge sends.
//! The global shortcut belongs to the window manager (`memora --toggle`).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use gtk::gio::prelude::*;
use gtk::glib::object::Cast;
use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{
    AtomEnum, ConnectionExt, KEY_PRESS_EVENT, KEY_RELEASE_EVENT, Window,
};
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;

use crate::bridge::{BridgeEvent, Done};

/// Same limits as the GNOME bridge.
const MAX_TEXT_BYTES: usize = 4 * 1024 * 1024;
const MAX_IMAGE_BYTES: usize = 64 * 1024 * 1024;
const TEXT_MIMES: &[&str] = &[
    "text/plain;charset=utf-8",
    "UTF8_STRING",
    "text/plain",
    "STRING",
    "TEXT",
];
const IMAGE_MIME_PREFERENCE: &[&str] = &[
    "image/png",
    "image/jpeg",
    "image/webp",
    "image/gif",
    "image/bmp",
    "image/tiff",
];
/// Set by KeePassXC, KDE apps and others for passwords: never read.
const SENSITIVE_MIMES: &[&str] = &["x-kde-passwordManagerHint"];

/// Shown in the UI; the binding itself lives in the i3 config
/// (`scripts/install-i3.sh`).
pub const SHORTCUT: &str = "<Super><Shift>v";

/// Whether GTK is running on an X11 display.
pub fn is_x11_session() -> bool {
    gdk::Display::default().is_some_and(|d| d.type_().name() == "GdkX11Display")
}

struct Focus {
    conn: RustConnection,
    root: Window,
    net_active_window: u32,
}

pub struct X11Clipboard {
    clipboard: gdk::Clipboard,
    focus: Option<Focus>,
    capture_enabled: Cell<bool>,
    excluded: RefCell<Vec<String>>,
    /// Owner changes counted, so a slow read never reports stale content.
    seq: Cell<u64>,
    /// WM_CLASS → desktop app id (without `.desktop`).
    app_ids: RefCell<HashMap<(String, String), String>>,
}

impl X11Clipboard {
    pub fn connect(on_event: impl Fn(BridgeEvent) + 'static) -> Option<Rc<Self>> {
        let display = gdk::Display::default()?;
        let focus = match RustConnection::connect(None) {
            Ok((conn, screen)) => {
                let root = conn.setup().roots[screen].root;
                let atom = conn
                    .intern_atom(false, b"_NET_ACTIVE_WINDOW")
                    .ok()
                    .and_then(|c| c.reply().ok())
                    .map(|r| r.atom);
                atom.map(|net_active_window| Focus {
                    conn,
                    root,
                    net_active_window,
                })
            }
            Err(e) => {
                eprintln!("[memora] x11: cannot name source apps: {e}");
                None
            }
        };
        let this = Rc::new(X11Clipboard {
            clipboard: display.clipboard(),
            focus,
            capture_enabled: Cell::new(true),
            excluded: RefCell::default(),
            seq: Cell::new(0),
            app_ids: RefCell::default(),
        });
        let on_event: Rc<dyn Fn(BridgeEvent)> = Rc::new(on_event);
        let weak = Rc::downgrade(&this);
        this.clipboard.connect_changed(move |cb| {
            // Our own writes (copying an item back) are not new captures.
            if cb.is_local() {
                return;
            }
            if let Some(this) = weak.upgrade() {
                this.on_owner_changed(on_event.clone());
            }
        });
        eprintln!("[memora] x11: watching the clipboard");
        Some(this)
    }

    pub fn set_capture_enabled(&self, enabled: bool) {
        self.capture_enabled.set(enabled);
    }

    pub fn set_excluded_apps(&self, app_ids: &[String]) {
        *self.excluded.borrow_mut() = app_ids.to_vec();
    }

    fn is_excluded(&self, app: &str) -> bool {
        let app = app.trim_end_matches(".desktop");
        !app.is_empty()
            && self
                .excluded
                .borrow()
                .iter()
                .any(|e| e.trim_end_matches(".desktop").eq_ignore_ascii_case(app))
    }

    fn on_owner_changed(self: Rc<Self>, on_event: Rc<dyn Fn(BridgeEvent)>) {
        if !self.capture_enabled.get() {
            return; // Paused: the clipboard is not even read.
        }
        let seq = self.seq.get() + 1;
        self.seq.set(seq);
        let source_app = self.source_app();
        if self.is_excluded(&source_app) {
            return on_event(BridgeEvent::Excluded { source_app });
        }
        let formats = self.clipboard.formats();
        let mimes: Vec<String> = formats.mime_types().iter().map(|m| m.to_string()).collect();
        if mimes.is_empty() {
            return; // Cleared; nothing to capture.
        }
        if mimes.iter().any(|m| SENSITIVE_MIMES.contains(&m.as_str())) {
            return on_event(BridgeEvent::Sensitive { source_app });
        }
        let has_text = mimes.iter().any(|m| TEXT_MIMES.contains(&m.as_str()));
        let image_mime = IMAGE_MIME_PREFERENCE
            .iter()
            .find(|p| mimes.iter().any(|m| m == *p))
            .map(|m| m.to_string())
            .or_else(|| mimes.iter().find(|m| m.starts_with("image/")).cloned());

        let clipboard = self.clipboard.clone();
        glib::spawn_future_local(async move {
            if has_text {
                let text = match clipboard.read_text_future().await {
                    Ok(Some(t)) => t.to_string(),
                    _ => return,
                };
                if self.seq.get() != seq || text.is_empty() {
                    return;
                }
                // "Copy image" in browsers also offers the image's address as
                // text: the picture is what the user meant.
                let image_wanted = image_mime.is_some() && is_image_reference(&text);
                if !image_wanted {
                    return on_event(if text.len() > MAX_TEXT_BYTES {
                        BridgeEvent::TooLarge {
                            size: text.len() as u64,
                        }
                    } else {
                        BridgeEvent::Text { text, source_app }
                    });
                }
            }
            let Some(mime) = image_mime else { return };
            let Ok((stream, _)) = clipboard
                .read_future(&[mime.as_str()], glib::Priority::DEFAULT)
                .await
            else {
                return;
            };
            let bytes = match read_limited(&stream, MAX_IMAGE_BYTES).await {
                Ok(b) => b,
                Err(size) => return on_event(BridgeEvent::TooLarge { size: size as u64 }),
            };
            if self.seq.get() != seq || bytes.is_empty() {
                return;
            }
            on_event(BridgeEvent::ImageData {
                bytes,
                mime_type: mime,
                source_app,
            });
        });
        // Other formats (file lists without text, rich-only data) are out of scope.
    }

    /// The desktop app id of the focused window, "" when unknown.
    fn source_app(&self) -> String {
        let Some(class) = self.focused_wm_class() else {
            return String::new();
        };
        if let Some(id) = self.app_ids.borrow().get(&class) {
            return id.clone();
        }
        let id = app_id_for(&class.0, &class.1);
        self.app_ids.borrow_mut().insert(class, id.clone());
        id
    }

    fn focused_wm_class(&self) -> Option<(String, String)> {
        let f = self.focus.as_ref()?;
        let active = f
            .conn
            .get_property(false, f.root, f.net_active_window, AtomEnum::WINDOW, 0, 1)
            .ok()?
            .reply()
            .ok()?;
        let win = active.value32()?.next().filter(|w| *w != 0)?;
        let class = x11rb::properties::WmClass::get(&f.conn, win)
            .ok()?
            .reply()
            .ok()??;
        Some((
            String::from_utf8_lossy(class.instance()).into_owned(),
            String::from_utf8_lossy(class.class()).into_owned(),
        ))
    }

    /// "Paste after choosing": waits (up to a second) until focus has moved
    /// from Memora back to another window, then presses Ctrl+V there, or
    /// Ctrl+Shift+V in a terminal, through XTest.
    pub fn paste_into_focused(self: &Rc<Self>) {
        let this = self.clone();
        let start = std::time::Instant::now();
        let mut seen: Option<(String, String)> = None;
        glib::timeout_add_local(std::time::Duration::from_millis(25), move || {
            let class = this.focused_wm_class();
            let other = class.as_ref().filter(|(i, c)| !is_memora(i, c)).cloned();
            match other {
                // Same window on two polls: it has had time to take focus.
                Some(c) if seen.as_ref() == Some(&c) => {
                    let terminal = is_terminal(&c.0, &c.1);
                    if let Err(e) = this.send_paste(terminal) {
                        eprintln!("[memora] x11: paste failed: {e}");
                    }
                    return glib::ControlFlow::Break;
                }
                Some(c) => seen = Some(c),
                None => seen = None,
            }
            if start.elapsed() > std::time::Duration::from_secs(1) {
                eprintln!("[memora] x11: no window took focus; not pasting");
                return glib::ControlFlow::Break;
            }
            glib::ControlFlow::Continue
        });
    }

    fn send_paste(&self, terminal: bool) -> Result<(), String> {
        let f = self.focus.as_ref().ok_or("no X connection")?;
        // Keycodes of the first layout: they are physical keys, so the paste
        // works whatever layout (e.g. Persian) is active.
        let (ctrl, shift, v) = (
            keycode_for(&f.conn, 0xffe3).ok_or("no Control_L key")?,
            keycode_for(&f.conn, 0xffe1).ok_or("no Shift_L key")?,
            keycode_for(&f.conn, 0x76).ok_or("no V key")?,
        );
        let keys: Vec<u8> = if terminal {
            vec![ctrl, shift, v]
        } else {
            vec![ctrl, v]
        };
        let fake = |kind: u8, key: u8| {
            f.conn
                .xtest_fake_input(kind, key, x11rb::CURRENT_TIME, f.root, 0, 0, 0)
                .map(|_| ())
                .map_err(|e| e.to_string())
        };
        for k in &keys {
            fake(KEY_PRESS_EVENT, *k)?;
        }
        for k in keys.iter().rev() {
            fake(KEY_RELEASE_EVENT, *k)?;
        }
        f.conn.flush().map_err(|e| e.to_string())
    }

    pub fn set_text(&self, text: &str, done: Done<()>) {
        self.clipboard.set_text(text);
        done(Ok(()));
    }

    /// Offers the stored bytes in their own format, plus a decoded texture
    /// so apps that only take PNG can paste it too.
    pub fn set_image(&self, path: &str, mime: &str, done: Done<()>) {
        let clipboard = self.clipboard.clone();
        let (path, mime) = (path.to_string(), mime.to_string());
        glib::spawn_future_local(async move {
            let file = gio::File::for_path(&path);
            let bytes = match file.load_bytes_future().await {
                Ok((bytes, _)) => bytes,
                Err(e) => return done(Err(e)),
            };
            let mut providers = vec![gdk::ContentProvider::for_bytes(&mime, &bytes)];
            if mime != "image/png" {
                if let Ok(texture) = gdk::Texture::from_bytes(&bytes) {
                    providers.push(gdk::ContentProvider::for_value(&texture.to_value()));
                }
            }
            let provider = gdk::ContentProvider::new_union(&providers);
            done(
                clipboard
                    .set_content(Some(&provider))
                    .map_err(|e| glib::Error::new(gio::IOErrorEnum::Failed, &e.to_string())),
            );
        });
    }
}

/// A single link or path, as browsers put next to a copied image (never
/// ordinary text, which keeps priority, e.g. spreadsheet cells + bitmap).
pub fn is_image_reference(text: &str) -> bool {
    let t = text.trim();
    !t.is_empty()
        && !t.chars().any(char::is_whitespace)
        && ["http://", "https://", "data:image/", "file://", "/"]
            .iter()
            .any(|p| t.starts_with(p))
}

fn is_memora(instance: &str, class: &str) -> bool {
    [instance, class]
        .iter()
        .any(|s| s.to_ascii_lowercase().contains("memora"))
}

/// Terminals paste with Ctrl+Shift+V (Ctrl+V is a control character there).
pub fn is_terminal(instance: &str, class: &str) -> bool {
    const TERMINALS: &[&str] = &[
        "terminal",
        "ptyxis",
        "console",
        "kitty",
        "alacritty",
        "foot",
        "wezterm",
        "ghostty",
        "xterm",
        "rxvt",
        "konsole",
        "tilix",
        "terminator",
        "blackbox",
        "terminology",
        "sakura",
        "guake",
        "tilda",
        "yakuake",
        "contour",
        "warp",
        "tabby",
        "hyper",
        "cool-retro-term",
    ];
    [instance, class].iter().any(|s| {
        let s = s.to_ascii_lowercase();
        s == "st" || s == "st-256color" || TERMINALS.iter().any(|t| s.contains(t))
    })
}

/// The keycode whose first keysym (no modifier, first layout) is `keysym`,
/// else any keycode that has it (e.g. when the only layout is Persian).
fn keycode_for(conn: &RustConnection, keysym: u32) -> Option<u8> {
    let setup = conn.setup();
    let (min, max) = (setup.min_keycode, setup.max_keycode);
    let map = conn
        .get_keyboard_mapping(min, max - min + 1)
        .ok()?
        .reply()
        .ok()?;
    let per = usize::from(map.keysyms_per_keycode).max(1);
    let codes = || map.keysyms.chunks(per);
    codes()
        .position(|syms| syms.first() == Some(&keysym))
        .or_else(|| codes().position(|syms| syms.contains(&keysym)))
        .map(|i| min + i as u8)
}

/// Reads a stream fully; `Err(size)` once it exceeds `limit` bytes.
async fn read_limited(stream: &gio::InputStream, limit: usize) -> Result<Vec<u8>, usize> {
    let mut out = Vec::new();
    loop {
        match stream
            .read_bytes_future(256 * 1024, glib::Priority::DEFAULT)
            .await
        {
            Ok(chunk) if chunk.is_empty() => return Ok(out),
            Ok(chunk) => {
                out.extend_from_slice(&chunk);
                if out.len() > limit {
                    return Err(out.len());
                }
            }
            Err(_) => return Ok(Vec::new()),
        }
    }
}

/// Maps an X11 WM_CLASS to a desktop app id, the way GNOME names apps, so
/// source labels, icons and exclusions work the same on both backends.
fn app_id_for(instance: &str, class: &str) -> String {
    let apps: Vec<gio_unix::DesktopAppInfo> = gio::AppInfo::all()
        .into_iter()
        .filter_map(|a| a.downcast::<gio_unix::DesktopAppInfo>().ok())
        .collect();
    let id = |a: &gio_unix::DesktopAppInfo| {
        a.id()
            .map(|s| s.trim_end_matches(".desktop").to_string())
            .unwrap_or_default()
    };
    let same = |a: &str, b: &str| !a.is_empty() && a.eq_ignore_ascii_case(b);
    // 1. StartupWMClass is the app's own declaration.
    if let Some(app) = apps.iter().find(|a| {
        a.startup_wm_class()
            .is_some_and(|w| same(&w, class) || same(&w, instance))
    }) {
        return id(app);
    }
    // 2. The id itself, or its last part (org.keepassxc.KeePassXC ~ KeePassXC).
    for app in &apps {
        let app_id = id(app);
        let last = app_id.rsplit('.').next().unwrap_or(&app_id);
        if same(&app_id, class)
            || same(&app_id, instance)
            || same(last, class)
            || same(last, instance)
        {
            return app_id;
        }
    }
    if class.is_empty() {
        instance.to_string()
    } else {
        class.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::is_image_reference;

    #[test]
    fn terminals() {
        use super::is_terminal;
        assert!(is_terminal("kitty", "kitty"));
        assert!(is_terminal("gnome-terminal-server", "Gnome-terminal"));
        assert!(is_terminal("org.gnome.Ptyxis", "org.gnome.Ptyxis"));
        assert!(is_terminal("st-256color", "st-256color"));
        assert!(is_terminal("Alacritty", "Alacritty"));
        assert!(!is_terminal("mousepad", "Mousepad"));
        assert!(!is_terminal("google-chrome", "Google-chrome"));
        assert!(!is_terminal("stremio", "Stremio"));
    }

    #[test]
    fn image_references() {
        assert!(is_image_reference("https://example.com/a/cat.png?x=1"));
        assert!(is_image_reference("data:image/png;base64,iVBOR"));
        assert!(is_image_reference("/home/u/a.png\n"));
        assert!(!is_image_reference("A1\tB1\n"));
        assert!(!is_image_reference("a cat picture"));
        assert!(!is_image_reference("https://a.com see this"));
    }
}
