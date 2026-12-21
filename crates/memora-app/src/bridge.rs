//! Client for the Memora Bridge GNOME Shell extension
//! (`io.github.memora.Bridge1` on `org.gnome.Shell`).
//!
//! The bridge pushes clipboard events to us as unicast signals and performs
//! clipboard writes on our behalf, so the Shell owns the written data.
//! Bridge v1 lacks exclusions and shortcut control; callers check
//! [`Bridge::version`] and degrade gracefully.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::gio;
use gtk::glib::{self, Variant, VariantDict, VariantTy, prelude::*};

const BRIDGE_NAME: &str = "org.gnome.Shell";
const BRIDGE_PATH: &str = "/io/github/memora/Bridge";
const BRIDGE_IFACE: &str = "io.github.memora.Bridge1";
const CALL_TIMEOUT_MS: i32 = 3000;

/// A clipboard event from the bridge. Contents are never logged.
#[derive(Debug)]
pub enum BridgeEvent {
    Text {
        text: String,
        source_app: String,
    },
    Image {
        path: String,
        mime_type: String,
        source_app: String,
    },
    /// X11 backend: image bytes read directly (no hand-over file).
    ImageData {
        bytes: Vec<u8>,
        mime_type: String,
        source_app: String,
    },
    Sensitive {
        source_app: String,
    },
    Excluded {
        source_app: String,
    },
    TooLarge {
        size: u64,
    },
}

impl BridgeEvent {
    fn from_dict(dict: &VariantDict) -> Option<Self> {
        let s = |key: &str| dict.lookup::<String>(key).ok().flatten();
        let source_app = s("source_app").unwrap_or_default();
        Some(match s("kind")?.as_str() {
            "text" => BridgeEvent::Text {
                text: s("text")?,
                source_app,
            },
            "image" => BridgeEvent::Image {
                path: s("path")?,
                mime_type: s("mime_type").unwrap_or_else(|| "image/png".into()),
                source_app,
            },
            "sensitive" => BridgeEvent::Sensitive { source_app },
            "excluded" => BridgeEvent::Excluded { source_app },
            "too_large" => BridgeEvent::TooLarge {
                size: dict.lookup::<u64>("size").ok().flatten().unwrap_or(0),
            },
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Default)]
pub struct Capabilities {
    pub version: u32,
    pub shortcut: Vec<String>,
    pub shortcut_registered: bool,
    pub shortcut_conflicts: Vec<String>,
    /// v5: the version of the extension code running in the Shell.
    pub code_version: String,
    /// v5: the extension can load updated code without a logout.
    pub reload: bool,
}

pub type Done<T> = Box<dyn FnOnce(Result<T, glib::Error>)>;

/// One entry of the top-bar menu (bridge v4).
#[derive(Debug, Clone)]
pub struct IndicatorItem {
    pub id: i64,
    pub label: String,
    /// text, link, email, color, path, code or image
    pub kind: String,
    pub thumbnail: Option<String>,
    pub pinned: bool,
    /// Among the newest items (the All tab); pinned items can be older.
    pub recent: bool,
}

pub struct Bridge {
    conn: gio::DBusConnection,
    available: Cell<bool>,
    caps: RefCell<Capabilities>,
    /// Reload was asked for once in this run (never loop on it).
    reload_asked: Cell<bool>,
}

impl Bridge {
    /// Connects to the session bus and starts listening. `on_status` runs
    /// whenever availability changes; after a (re)subscription the extension
    /// has default state, so the app should push its settings again then.
    pub fn connect(
        on_event: impl Fn(BridgeEvent) + 'static,
        on_status: impl Fn() + 'static,
    ) -> Result<Rc<Self>, glib::Error> {
        let conn = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE)?;
        let bridge = Rc::new(Bridge {
            conn: conn.clone(),
            available: Cell::new(false),
            caps: RefCell::default(),
            reload_asked: Cell::new(false),
        });
        let on_status: Rc<dyn Fn()> = Rc::new(on_status);

        // Unicast signal from the Shell; sender None also matches its unique name.
        #[allow(deprecated)]
        conn.signal_subscribe(
            None,
            Some(BRIDGE_IFACE),
            Some("ClipboardChanged"),
            Some(BRIDGE_PATH),
            None,
            gio::DBusSignalFlags::NONE,
            move |_, _, _, _, _, params| {
                let dict = VariantDict::new(Some(&params.child_value(0)));
                match BridgeEvent::from_dict(&dict) {
                    Some(ev) => on_event(ev),
                    None => eprintln!("[memora] bridge: ignored malformed event"),
                }
            },
        );

        // `Ready` is emitted when the extension is (re-)enabled, e.g. after unlock.
        let weak = Rc::downgrade(&bridge);
        let status = on_status.clone();
        #[allow(deprecated)]
        conn.signal_subscribe(
            Some(BRIDGE_NAME),
            Some(BRIDGE_IFACE),
            Some("Ready"),
            Some(BRIDGE_PATH),
            None,
            gio::DBusSignalFlags::NONE,
            move |_, _, _, _, _, _| {
                if let Some(b) = weak.upgrade() {
                    b.subscribe(status.clone());
                }
            },
        );

        let weak_appear = Rc::downgrade(&bridge);
        let weak_vanish = Rc::downgrade(&bridge);
        let status_appear = on_status.clone();
        let status_vanish = on_status;
        gio::bus_watch_name_on_connection(
            &conn,
            BRIDGE_NAME,
            gio::BusNameWatcherFlags::NONE,
            move |_, _, _| {
                if let Some(b) = weak_appear.upgrade() {
                    b.subscribe(status_appear.clone());
                }
            },
            move |_, _| {
                if let Some(b) = weak_vanish.upgrade() {
                    b.available.set(false);
                    status_vanish();
                    eprintln!("[memora] bridge: GNOME Shell is not on the bus");
                }
            },
        );
        Ok(bridge)
    }

    pub fn is_available(&self) -> bool {
        self.available.get()
    }

    pub fn capabilities(&self) -> Capabilities {
        self.caps.borrow().clone()
    }

    /// Bridge protocol version (0 when unavailable).
    pub fn version(&self) -> u32 {
        if self.is_available() {
            self.caps.borrow().version
        } else {
            0
        }
    }

    fn call(
        &self,
        method: &str,
        params: Option<Variant>,
        reply: Option<&VariantTy>,
        done: impl FnOnce(Result<Variant, glib::Error>) + 'static,
    ) {
        self.conn.call(
            Some(BRIDGE_NAME),
            BRIDGE_PATH,
            BRIDGE_IFACE,
            method,
            params.as_ref(),
            reply,
            gio::DBusCallFlags::NONE,
            CALL_TIMEOUT_MS,
            gio::Cancellable::NONE,
            done,
        );
    }

    /// Bridge v3+: runs when another window takes focus from the popup.
    pub fn connect_popup_focus_lost(&self, f: impl Fn() + 'static) {
        #[allow(deprecated)]
        self.conn.signal_subscribe(
            None,
            Some(BRIDGE_IFACE),
            Some("PopupFocusLost"),
            Some(BRIDGE_PATH),
            None,
            gio::DBusSignalFlags::NONE,
            move |_, _, _, _, _, _| f(),
        );
    }

    fn subscribe(self: Rc<Self>, on_status: Rc<dyn Fn()>) {
        let this = self.clone();
        self.call("Subscribe", None, None, move |res| {
            if res.is_err() {
                this.available.set(false);
                on_status();
                eprintln!(
                    "[memora] bridge: extension not available \
                     (is memora-bridge@memora.github.io enabled?)"
                );
                return;
            }
            let ready = this.clone();
            this.refresh_capabilities(move || {
                let use_as_is = {
                    let (b, status) = (ready.clone(), on_status.clone());
                    move || {
                        b.available.set(true);
                        status();
                    }
                };
                // If asked, the new code announces itself with Ready, and the
                // app subscribes again then.
                if !ready.reload_if_outdated(use_as_is.clone()) {
                    use_as_is();
                }
            });
        });
    }

    /// After an update the Shell still runs the extension code it loaded at
    /// login: ask it (bridge v5) to load the new code from disk, once per
    /// run. Returns whether it was asked.
    /// `on_failed` runs if the reload cannot be done: the old code is used.
    fn reload_if_outdated(&self, on_failed: impl FnOnce() + 'static) -> bool {
        let caps = self.caps.borrow().clone();
        let ours = env!("CARGO_PKG_VERSION");
        if !caps.reload || caps.code_version == ours || self.reload_asked.replace(true) {
            return false;
        }
        eprintln!(
            "[memora] bridge: extension code {} is older than the app ({ours}); reloading it",
            caps.code_version
        );
        self.call("Reload", None, None, |res| {
            if let Err(e) = res {
                eprintln!("[memora] bridge: Reload failed: {}", e.message());
                on_failed();
            }
        });
        true
    }

    /// Re-reads capabilities (shortcut, version), then runs `then`.
    pub fn refresh_capabilities(self: &Rc<Self>, then: impl FnOnce() + 'static) {
        let this = self.clone();
        let ty = VariantTy::new("(a{sv})").expect("valid type");
        self.call("GetCapabilities", None, Some(ty), move |res| {
            if let Ok(v) = res {
                let d = VariantDict::new(Some(&v.child_value(0)));
                let strv = |k: &str| {
                    d.lookup::<Vec<String>>(k)
                        .ok()
                        .flatten()
                        .unwrap_or_default()
                };
                let caps = Capabilities {
                    version: d
                        .lookup::<u32>("bridge_version")
                        .ok()
                        .flatten()
                        .unwrap_or(1),
                    shortcut: strv("shortcut"),
                    shortcut_registered: d
                        .lookup::<bool>("shortcut_registered")
                        .ok()
                        .flatten()
                        .unwrap_or(false),
                    shortcut_conflicts: strv("shortcut_conflicts"),
                    code_version: d
                        .lookup::<String>("code_version")
                        .ok()
                        .flatten()
                        .unwrap_or_default(),
                    reload: d.lookup::<bool>("reload").ok().flatten().unwrap_or(false),
                };
                eprintln!(
                    "[memora] bridge: v{} code={} shortcut={:?} registered={} conflicts={:?}",
                    caps.version,
                    caps.code_version,
                    caps.shortcut,
                    caps.shortcut_registered,
                    caps.shortcut_conflicts
                );
                *this.caps.borrow_mut() = caps;
            }
            then();
        });
    }

    pub fn set_capture_enabled(&self, enabled: bool) {
        self.call(
            "SetCaptureEnabled",
            Some((enabled,).to_variant()),
            None,
            |res| {
                if let Err(e) = res {
                    eprintln!("[memora] bridge: SetCaptureEnabled failed: {}", e.message());
                }
            },
        );
    }

    /// Bridge v2+: copies from these apps are not even read by the Shell.
    pub fn set_excluded_apps(&self, app_ids: &[String]) {
        if self.version() < 2 {
            return; // v1: the app still drops them, but the Shell reads them.
        }
        self.call(
            "SetExcludedApps",
            Some((app_ids.to_vec(),).to_variant()),
            None,
            |res| {
                if let Err(e) = res {
                    eprintln!("[memora] bridge: SetExcludedApps failed: {}", e.message());
                }
            },
        );
    }

    /// Bridge v2+: changes the global shortcut. Without `force`, a shortcut
    /// that conflicts with a GNOME binding is not applied. Returns
    /// (applied, conflicting GNOME settings keys or `invalid`).
    pub fn set_shortcut(&self, accels: &[String], force: bool, done: Done<(bool, Vec<String>)>) {
        let ty = VariantTy::new("(bas)").expect("valid type");
        self.call(
            "SetShortcut",
            Some((accels.to_vec(), force).to_variant()),
            Some(ty),
            move |res| {
                done(res.map(|v| {
                    v.get::<(bool, Vec<String>)>()
                        .unwrap_or((false, Vec::new()))
                }))
            },
        );
    }

    /// Bridge v2+: temporarily releases our global shortcut while the user
    /// records a new one (otherwise the Shell swallows the key press).
    pub fn suspend_shortcut(&self, suspended: bool) {
        if self.version() < 2 {
            return;
        }
        self.call(
            "SuspendShortcut",
            Some((suspended,).to_variant()),
            None,
            |_| {},
        );
    }

    /// Bridge v4+: shows or hides the top-bar icon and fills its menu.
    pub fn set_indicator(&self, visible: bool, items: &[IndicatorItem]) {
        if self.version() < 4 {
            return;
        }
        let items: Vec<std::collections::HashMap<String, Variant>> = items
            .iter()
            .map(|it| {
                let mut d = std::collections::HashMap::new();
                d.insert("id".into(), it.id.to_variant());
                d.insert("label".into(), it.label.to_variant());
                d.insert("kind".into(), it.kind.to_variant());
                d.insert("pinned".into(), it.pinned.to_variant());
                d.insert("recent".into(), it.recent.to_variant());
                if let Some(t) = &it.thumbnail {
                    d.insert("thumbnail".into(), t.to_variant());
                }
                d
            })
            .collect();
        self.call(
            "SetIndicator",
            Some((visible, items).to_variant()),
            None,
            |res| {
                if let Err(e) = res {
                    eprintln!("[memora] bridge: SetIndicator failed: {}", e.message());
                }
            },
        );
    }

    /// Bridge v4+: once focus is back on another window, presses Ctrl+V
    /// there (Ctrl+Shift+V in terminals).
    pub fn paste(&self) {
        if self.version() < 4 {
            return;
        }
        self.call("Paste", None, None, |res| {
            if let Err(e) = res {
                eprintln!("[memora] bridge: Paste failed: {}", e.message());
            }
        });
    }

    pub fn set_text(&self, text: &str, done: Done<()>) {
        self.call(
            "SetClipboardText",
            Some((text,).to_variant()),
            None,
            move |r| done(r.map(|_| ())),
        );
    }

    pub fn set_image(&self, path: &str, mime: &str, done: Done<()>) {
        self.call(
            "SetClipboardImage",
            Some((path, mime).to_variant()),
            None,
            move |r| done(r.map(|_| ())),
        );
    }
}
