//! Application state: wires the bridge, the store and the UI together.

use std::cell::{Cell, OnceCell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::time::{SystemTime, UNIX_EPOCH};

use adw::prelude::*;
use gtk::{gio, glib};
use memora_core::{
    Clip, ClipId, Counts, Deleted, EditOutcome, Filter, InsertOutcome, Query, Settings, Store,
    StoreError, Theme, secrets,
};

use crate::bridge::{Bridge, BridgeEvent, IndicatorItem};
use crate::db::Db;
use crate::library::Library;
use crate::popup::Popup;
use crate::ui::{self, Command, Notice, Surface};
use crate::update::{self, Release};
use crate::x11::{self, X11Clipboard};
use crate::{autostart, images, preferences, preview};

pub const APP_ID: &str = "io.github.memora.Memora";
/// Items listed in the GNOME top-bar menu.
/// The top-bar menu: this many recent items (it scrolls), plus every
/// pinned one for its Pinned tab.
const INDICATOR_ITEMS: usize = 50;
const INDICATOR_PINNED: usize = 500;

/// One line, at most 60 characters, for the top-bar menu.
fn menu_label(preview: &str) -> String {
    let line = preview.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out: String = line.chars().take(60).collect();
    if line.chars().count() > 60 {
        out.push('…');
    }
    out
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// Where the update check and install stand (shown in the library banner
/// and in Preferences; never in the popup).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum UpdateState {
    #[default]
    Unknown,
    Checking,
    UpToDate,
    Available(Release),
    Busy(String),
    Failed(String),
}

pub struct Memora {
    app: adw::Application,
    db: OnceCell<Db>,
    settings: RefCell<Settings>,
    popup: OnceCell<Rc<Popup>>,
    library: OnceCell<Rc<Library>>,
    bridge: OnceCell<Rc<Bridge>>,
    /// X11 sessions (i3): the app reads and writes the clipboard itself.
    x11: OnceCell<Rc<X11Clipboard>>,
    /// Started with `--background` (autostart): no window on launch.
    background: bool,
    /// Deletions made while a window is open, newest last. Ctrl+Z restores
    /// them one by one; they become final once both windows are closed.
    pending_delete: RefCell<Vec<Deleted>>,
    /// The "N items deleted" toast while it is on screen.
    delete_toast: RefCell<Option<adw::Toast>>,
    /// Whether "history is full" was already reported since the last success.
    full_reported: Cell<bool>,
    /// What is typed in the top-bar panel's search field.
    indicator_query: RefCell<String>,
    /// Counts panel updates, so an older search result never replaces a newer.
    indicator_seq: Rc<Cell<u64>>,
    /// Saving captured copies is failing (e.g. disk full); cleared by the
    /// next successful save. Reported once, then shown as a banner.
    save_failing: Cell<bool>,
    /// Test hook only: dump history as JSON here (MEMORA_TEST_STATE).
    state_path: Option<PathBuf>,
    started: Cell<bool>,
    update: RefCell<UpdateState>,
    /// Open Preferences dialogs; each returns false once gone.
    update_listeners: RefCell<Vec<Box<dyn Fn() -> bool>>>,
    hold: RefCell<Option<gio::ApplicationHoldGuard>>,
}

impl Memora {
    pub fn new(app: &adw::Application, background: bool) -> Rc<Self> {
        let this = Rc::new(Memora {
            app: app.clone(),
            db: OnceCell::new(),
            settings: RefCell::default(),
            popup: OnceCell::new(),
            library: OnceCell::new(),
            bridge: OnceCell::new(),
            x11: OnceCell::new(),
            background,
            pending_delete: RefCell::default(),
            delete_toast: RefCell::default(),
            full_reported: Cell::new(false),
            indicator_query: RefCell::default(),
            indicator_seq: Rc::new(Cell::new(0)),
            save_failing: Cell::new(false),
            state_path: std::env::var_os("MEMORA_TEST_STATE").map(PathBuf::from),
            started: Cell::new(false),
            update: RefCell::default(),
            update_listeners: RefCell::default(),
            hold: RefCell::default(),
        });
        let weak = Rc::downgrade(&this);
        app.connect_startup(move |_| with(&weak, |m| m.startup()));
        let weak = Rc::downgrade(&this);
        app.connect_activate(move |_| with(&weak, |m| m.activate()));
        this
    }

    fn startup(self: Rc<Self>) {
        let dir = glib::user_data_dir().join("memora");
        let (db, settings) = match Db::open(dir, |store| Settings::load(store)) {
            Ok((db, Ok(settings))) => (db, settings),
            Ok((db, Err(e))) => {
                eprintln!("[memora] settings unreadable, using defaults: {e}");
                (db, Settings::default())
            }
            Err(e) => {
                eprintln!("[memora] cannot open the history database: {e}");
                let n = gio::Notification::new("Memora can't start");
                n.set_body(Some(&format!(
                    "The clipboard history could not be opened: {e}"
                )));
                self.app.send_notification(Some("startup-failed"), &n);
                return; // Without a hold, the application exits.
            }
        };
        let _ = self.db.set(db);
        apply_theme(settings.theme);
        crate::theme::init(&settings.palette);
        ui::install_icons();
        // Window and dialog icon: the Memora mark (installed into the hicolor
        // theme by the .deb package or scripts/install-dev-app.sh).
        gtk::Window::set_default_icon_name(APP_ID);
        *self.settings.borrow_mut() = settings;

        // Stay resident so the popup opens warm.
        *self.hold.borrow_mut() = Some(self.app.hold());
        self.install_actions();

        let weak = Rc::downgrade(&self);
        let popup = Popup::new(&self.app, move |c| {
            with(&weak, |m| m.command(Surface::Popup, c))
        });
        let weak = Rc::downgrade(&self);
        let library = Library::new(&self.app, move |c| {
            with(&weak, |m| m.command(Surface::Library, c))
        });
        for window in [popup.window(), library.window()] {
            let weak = Rc::downgrade(&self);
            window.connect_hide(move |_| with(&weak, |m| m.on_window_hidden()));
        }
        let _ = self.popup.set(popup);
        let _ = self.library.set(library);

        // Keep the login entry pointing at this binary (and silent).
        if autostart::is_enabled() {
            if let Err(e) = autostart::set_enabled(true) {
                eprintln!("[memora] could not refresh the autostart entry: {e}");
            }
        }

        if x11::is_x11_session() {
            self.start_x11();
            self.update_notice();
            self.dump_state();
            return;
        }
        let weak_ev = Rc::downgrade(&self);
        let weak_st = Rc::downgrade(&self);
        match Bridge::connect(
            move |ev| with(&weak_ev, |m| m.on_capture(ev)),
            move || with(&weak_st, |m| m.on_bridge_status()),
        ) {
            Ok(b) => {
                let weak = Rc::downgrade(&self);
                b.connect_popup_focus_lost(move || with(&weak, |m| m.popup().on_focus_lost()));
                let _ = self.bridge.set(b);
            }
            Err(e) => eprintln!(
                "[memora] cannot connect to the session bus: {}",
                e.message()
            ),
        }
        self.update_notice();
        self.dump_state();
    }

    /// X11 (i3): no Shell extension. The window manager binds the shortcut
    /// to `memora --toggle` and floats the popup (`scripts/install-i3.sh`).
    fn start_x11(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        let Some(clip) = X11Clipboard::connect(move |ev| with(&weak, |m| m.on_capture(ev))) else {
            return;
        };
        let _ = self.x11.set(clip);
        self.push_settings_to_bridge();
        self.popup()
            .set_shortcut_label(&ui::shortcut_label(&[x11::SHORTCUT.to_string()]));
        // No compositor-side focus tracking here: the popup closes when it
        // stays inactive briefly (X11 layout switching never steals focus;
        // the delay rides out transient focus moves such as menu grabs).
        let weak = Rc::downgrade(self);
        self.popup().window().connect_is_active_notify(move |w| {
            if w.is_active() {
                return;
            }
            let weak = weak.clone();
            glib::timeout_add_local_once(std::time::Duration::from_millis(150), move || {
                with(&weak, |m| {
                    if !m.popup().window().is_active() && !m.library().window().is_active() {
                        m.popup().on_focus_lost();
                    }
                })
            });
        });
    }

    /// Whether some backend can read and write the clipboard.
    fn clipboard_available(&self) -> bool {
        self.x11.get().is_some() || self.bridge.get().is_some_and(|b| b.is_available())
    }

    pub fn is_x11(&self) -> bool {
        self.x11.get().is_some()
    }

    fn install_actions(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        let toggle = gio::SimpleAction::new("toggle-popup", None);
        toggle.connect_activate(move |_, _| with(&weak, |m| m.toggle_popup()));
        self.app.add_action(&toggle);

        let paused = !self.settings.borrow().capture_enabled;
        let weak = Rc::downgrade(self);
        let pause = gio::SimpleAction::new_stateful("capture-paused", None, &paused.to_variant());
        pause.connect_change_state(move |action, value| {
            let Some(value) = value else { return };
            action.set_state(value);
            let paused = value.get::<bool>().unwrap_or(false);
            with(&weak, |m| {
                m.update_settings(|s| s.capture_enabled = !paused)
            });
        });
        self.app.add_action(&pause);

        // GNOME top-bar icon on/off (Preferences, or `gapplication action`).
        let shown = self.settings.borrow().show_indicator;
        let weak = Rc::downgrade(self);
        let indicator =
            gio::SimpleAction::new_stateful("show-indicator", None, &shown.to_variant());
        indicator.connect_change_state(move |action, value| {
            let Some(value) = value else { return };
            action.set_state(value);
            let on = value.get::<bool>().unwrap_or(true);
            with(&weak, |m| m.update_settings(|s| s.show_indicator = on));
        });
        self.app.add_action(&indicator);

        let paste = self.settings.borrow().paste_on_copy;
        let weak = Rc::downgrade(self);
        let paste = gio::SimpleAction::new_stateful("paste-on-copy", None, &paste.to_variant());
        paste.connect_change_state(move |action, value| {
            let Some(value) = value else { return };
            action.set_state(value);
            let on = value.get::<bool>().unwrap_or(false);
            with(&weak, |m| m.update_settings(|s| s.paste_on_copy = on));
        });
        self.app.add_action(&paste);

        let weak = Rc::downgrade(self);
        let prefs = gio::SimpleAction::new("preferences", None);
        prefs.connect_activate(move |_, _| {
            with(&weak, |m| {
                let s = m.active_surface();
                m.command(s, Command::Preferences)
            })
        });
        self.app.add_action(&prefs);

        let weak = Rc::downgrade(self);
        let library = gio::SimpleAction::new("show-library", None);
        library.connect_activate(move |_, _| with(&weak, |m| m.show_library(None)));
        self.app.add_action(&library);

        let weak = Rc::downgrade(self);
        let pinned = gio::SimpleAction::new("show-pinned", None);
        pinned.connect_activate(move |_, _| with(&weak, |m| m.show_library(Some(Filter::Pinned))));
        self.app.add_action(&pinned);

        let weak = Rc::downgrade(self);
        let help = gio::SimpleAction::new("bridge-help", None);
        help.connect_activate(move |_, _| with(&weak, |m| m.bridge_help()));
        self.app.add_action(&help);

        let weak = Rc::downgrade(self);
        let clear = gio::SimpleAction::new("clear-history", None);
        clear.connect_activate(move |_, _| with(&weak, |m| m.confirm_clear()));
        self.app.add_action(&clear);

        // From the GNOME top-bar menu: copy the chosen item.
        let weak = Rc::downgrade(self);
        let copy_item = gio::SimpleAction::new("copy-item", Some(glib::VariantTy::INT64));
        copy_item.connect_activate(move |_, id| {
            if let Some(id) = id.and_then(|v| v.get::<i64>()) {
                with(&weak, |m| {
                    let paste = m.settings.borrow().paste_on_copy;
                    m.copy(id, None, paste)
                });
            }
        });
        self.app.add_action(&copy_item);

        // From the GNOME top-bar panel's search field.
        let weak = Rc::downgrade(self);
        let search = gio::SimpleAction::new("indicator-search", Some(glib::VariantTy::STRING));
        search.connect_activate(move |_, param| {
            if let Some(text) = param.and_then(|v| v.get::<String>()) {
                with(&weak, |m| {
                    *m.indicator_query.borrow_mut() = text;
                    m.push_indicator();
                });
            }
        });
        self.app.add_action(&search);

        // From the GNOME top-bar menu: pin or unpin an item.
        let weak = Rc::downgrade(self);
        let pin_item =
            gio::SimpleAction::new("pin-item", Some(glib::VariantTy::new("(xb)").unwrap()));
        pin_item.connect_activate(move |_, param| {
            if let Some((id, pinned)) = param.and_then(|v| v.get::<(i64, bool)>()) {
                with(&weak, |m| {
                    m.command(Surface::Library, Command::SetPinned(id, pinned))
                });
            }
        });
        self.app.add_action(&pin_item);

        let weak = Rc::downgrade(self);
        let install = gio::SimpleAction::new("install-update", None);
        install.connect_activate(move |_, _| with(&weak, |m| m.install_update()));
        self.app.add_action(&install);

        let weak = Rc::downgrade(self);
        let check = gio::SimpleAction::new("check-updates", None);
        check.connect_activate(move |_, _| with(&weak, |m| m.check_updates(true)));
        self.app.add_action(&check);

        let weak = Rc::downgrade(self);
        let undo = gio::SimpleAction::new("undo-delete", None);
        undo.connect_activate(move |_, _| with(&weak, |m| m.undo_delete()));
        self.app.add_action(&undo);
    }

    fn activate(self: Rc<Self>) {
        // Launching Memora (app grid, terminal) shows the history library.
        // `--background` (start at login) only starts the service.
        let first = !self.started.replace(true);
        if first {
            eprintln!("[memora] running; press the Memora shortcut to open the popup");
            if self.background {
                return;
            }
        }
        if self.db.get().is_some() {
            self.show_library(None);
        }
    }

    fn show_library(self: Rc<Self>, filter: Option<Filter>) {
        if self.popup().is_visible() {
            self.popup().close();
        }
        self.library().present(filter);
        // The app was opened (not the shortcut popup): look for updates.
        self.check_updates(false);
    }

    // ---- updates ----------------------------------------------------------------

    pub fn update_state(&self) -> UpdateState {
        self.update.borrow().clone()
    }

    pub fn on_update_change(&self, f: impl Fn() -> bool + 'static) {
        self.update_listeners.borrow_mut().push(Box::new(f));
    }

    fn set_update_state(&self, state: UpdateState) {
        *self.update.borrow_mut() = state.clone();
        let banner = match &state {
            UpdateState::Available(r) => Some(Notice {
                title: format!("Memora {} is available", r.version),
                button: Some(("Update", "app.install-update")),
            }),
            UpdateState::Busy(what) => Some(Notice {
                title: what.clone(),
                button: None,
            }),
            UpdateState::Failed(e) => Some(Notice {
                title: format!("Update failed: {e}"),
                button: Some(("Try Again", "app.check-updates")),
            }),
            _ => None,
        };
        self.library().set_update(banner.as_ref());
        // Listeners may register new ones while running: take them out first.
        let listeners = std::mem::take(&mut *self.update_listeners.borrow_mut());
        let kept: Vec<_> = listeners.into_iter().filter(|f| f()).collect();
        self.update_listeners.borrow_mut().splice(0..0, kept);
        self.dump_state();
    }

    /// Looks for a newer release: from the daily cache unless `force` (the
    /// user asked) or the cache is older than a day.
    pub fn check_updates(self: Rc<Self>, force: bool) {
        if !force && !self.settings.borrow().check_updates {
            return;
        }
        if matches!(
            self.update_state(),
            UpdateState::Checking | UpdateState::Busy(_)
        ) {
            return;
        }
        glib::spawn_future_local(async move {
            let cached = self
                .db()
                .run(|s: &mut Store| {
                    Ok::<_, StoreError>((
                        s.setting("update_checked_at")?,
                        s.setting("update_release")?,
                    ))
                })
                .await
                .unwrap_or((None, None));
            let fresh = cached
                .0
                .and_then(|t| t.parse::<i64>().ok())
                .is_some_and(|t| now_ms() - t < update::CHECK_INTERVAL_MS && t <= now_ms());
            let release = if fresh && !force {
                cached.1.as_deref().and_then(update::parse_release)
            } else {
                self.set_update_state(UpdateState::Checking);
                match gio::spawn_blocking(update::fetch_latest).await {
                    Ok(Ok(r)) => {
                        let json = update::to_json(&r);
                        let _ = self
                            .db()
                            .run(move |s| {
                                s.set_setting("update_checked_at", &now_ms().to_string())?;
                                s.set_setting("update_release", &json)
                            })
                            .await;
                        Some(r)
                    }
                    Ok(Err(e)) => {
                        eprintln!("[memora] update check failed: {e}");
                        // Only bother the user when they asked.
                        self.set_update_state(if force {
                            UpdateState::Failed(e)
                        } else {
                            UpdateState::Unknown
                        });
                        return;
                    }
                    Err(_) => return self.set_update_state(UpdateState::Unknown),
                }
            };
            self.set_update_state(match release {
                Some(r) if update::is_newer(&r.version, update::CURRENT) => {
                    eprintln!("[memora] update available: {}", r.version);
                    UpdateState::Available(r)
                }
                Some(_) => UpdateState::UpToDate,
                None => UpdateState::Unknown,
            });
        });
    }

    /// Downloads, verifies and installs the available update, asking for the
    /// password as needed, then restarts Memora.
    pub fn install_update(self: Rc<Self>) {
        let UpdateState::Available(release) = self.update_state() else {
            return;
        };
        let kind = update::install_kind();
        let Some(((name, url), sha)) = update::package_for(&release, kind) else {
            // Built from source (or no package for this system): show the page.
            gtk::UriLauncher::new(&release.page).launch(
                Some(self.library().window()),
                gio::Cancellable::NONE,
                |_| {},
            );
            return;
        };
        let version = release.version.clone();
        glib::spawn_future_local(async move {
            self.set_update_state(UpdateState::Busy(format!("Downloading Memora {version}…")));
            let path =
                match gio::spawn_blocking(move || update::download(&name, &url, sha.as_deref()))
                    .await
                {
                    Ok(Ok(p)) => p,
                    Ok(Err(e)) => return self.update_failed(e),
                    Err(_) => return self.update_failed("download worker stopped".into()),
                };
            let cmd = update::install_command(kind, &path);
            let mut wrong = false;
            loop {
                let password = if update::has_polkit_agent() {
                    None
                } else {
                    match self.ask_password(wrong).await {
                        Some(p) if p.is_empty() => {
                            wrong = true;
                            continue;
                        }
                        Some(p) => Some(p),
                        None => return self.set_update_state(UpdateState::Available(release)),
                    }
                };
                self.set_update_state(UpdateState::Busy(format!("Installing Memora {version}…")));
                match update::run_as_root(cmd.clone(), password).await {
                    Ok(()) => break,
                    Err(update::RootError::WrongPassword) => wrong = true,
                    Err(update::RootError::Cancelled) => {
                        return self.set_update_state(UpdateState::Available(release));
                    }
                    Err(update::RootError::Failed(e)) => return self.update_failed(e),
                }
            }
            let _ = std::fs::remove_file(&path);
            eprintln!("[memora] updated to {version}; restarting");
            self.set_update_state(UpdateState::Busy(format!(
                "Memora {version} is installed. Restarting…"
            )));
            update::relaunch_after_exit();
            glib::timeout_add_local_once(std::time::Duration::from_millis(600), move || {
                self.app.quit();
            });
        });
    }

    /// The banner's Try Again re-checks, which offers the update again.
    fn update_failed(&self, error: String) {
        eprintln!("[memora] update failed: {error}");
        self.set_update_state(UpdateState::Failed(error));
    }

    /// Memora's own password prompt, for desktops without a polkit agent
    /// (i3 and other bare window managers). The password goes to sudo
    /// through a pipe and is never stored.
    async fn ask_password(&self, wrong: bool) -> Option<String> {
        let body = if wrong {
            "That password was not accepted. Try again."
        } else {
            "Installing the update needs administrator rights. Enter your password."
        };
        let dialog = adw::AlertDialog::new(Some("Authentication Required"), Some(body));
        let entry = gtk::PasswordEntry::builder()
            .show_peek_icon(true)
            .activates_default(true)
            .placeholder_text("Password")
            .build();
        dialog.set_extra_child(Some(&entry));
        dialog.add_responses(&[("cancel", "_Cancel"), ("install", "_Install")]);
        dialog.set_response_appearance("install", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("install"));
        dialog.set_close_response("cancel");
        let parent = self.window(self.active_surface()).clone();
        // Typing goes straight into the field once the dialog is shown.
        entry.connect_map(|e| {
            e.grab_focus();
        });
        let response = dialog.choose_future(Some(&parent)).await;
        let password = entry.text().to_string();
        entry.set_text("");
        (response == "install").then_some(password)
    }

    // ---- accessors used by the preferences UI ---------------------------------

    pub fn db(&self) -> &Db {
        self.db.get().expect("database is open after startup")
    }

    pub fn popup(&self) -> &Rc<Popup> {
        self.popup.get().expect("popup is created at startup")
    }

    pub fn library(&self) -> &Rc<Library> {
        self.library.get().expect("library is created at startup")
    }

    fn window(&self, s: Surface) -> &adw::Window {
        match s {
            Surface::Popup => self.popup().window(),
            Surface::Library => self.library().window(),
        }
    }

    fn is_shown(&self, s: Surface) -> bool {
        self.window(s).is_visible()
    }

    /// The window the user is working in: the library if it is focused or
    /// the only one open, otherwise the popup.
    fn active_surface(&self) -> Surface {
        let lib = self.library().window();
        if lib.is_visible() && (lib.is_active() || !self.popup().is_visible()) {
            Surface::Library
        } else {
            Surface::Popup
        }
    }

    fn toast(&self, s: Surface, toast: adw::Toast) {
        match s {
            Surface::Popup => self.popup().toast(toast),
            Surface::Library => self.library().toast(toast),
        }
    }

    fn refresh_views(&self) {
        self.popup().refresh();
        self.library().refresh();
        self.push_indicator();
    }

    /// GNOME: shows the top-bar icon with the newest items, or hides it.
    fn push_indicator(&self) {
        let Some(bridge) = self
            .bridge()
            .filter(|b| b.is_available() && b.version() >= 4)
        else {
            return;
        };
        if !self.settings.borrow().show_indicator {
            return bridge.set_indicator(false, &[]);
        }
        let db = self.db().clone();
        let text = self.indicator_query.borrow().clone();
        let seq = self.indicator_seq.get() + 1;
        self.indicator_seq.set(seq);
        let latest = self.indicator_seq.clone();
        glib::spawn_future_local(async move {
            let query = |filter, limit| Query {
                text: text.clone(),
                filter,
                limit,
            };
            let (recent, pinned) = (
                query(Filter::All, INDICATOR_ITEMS),
                query(Filter::Pinned, INDICATOR_PINNED),
            );
            let Ok((recent, pinned)) = db
                .run(move |s| {
                    Ok::<_, StoreError>((
                        s.search(&recent, now_ms())?,
                        s.search(&pinned, now_ms())?,
                    ))
                })
                .await
            else {
                return;
            };
            // Recent items in order, then pinned ones too old to be among them.
            let recent_ids: std::collections::HashSet<_> = recent.iter().map(|c| c.id).collect();
            let older_pinned = pinned.into_iter().filter(|c| !recent_ids.contains(&c.id));
            let items: Vec<IndicatorItem> = recent
                .into_iter()
                .chain(older_pinned)
                .map(|c| IndicatorItem {
                    recent: recent_ids.contains(&c.id),
                    id: c.id,
                    label: match &c.image {
                        Some(img) => match (img.width, img.height) {
                            (Some(w), Some(h)) => format!("Image {w} × {h}"),
                            _ => "Image".into(),
                        },
                        None => menu_label(&c.preview),
                    },
                    kind: format!("{:?}", c.flavor).to_lowercase(),
                    thumbnail: c
                        .image
                        .as_ref()
                        .and_then(|i| i.thumbnail.as_ref())
                        .map(|t| t.to_string_lossy().into_owned()),
                    pinned: c.pinned,
                })
                .collect();
            if latest.get() == seq {
                bridge.set_indicator(true, &items);
            }
        });
    }

    pub fn bridge(&self) -> Option<Rc<Bridge>> {
        self.bridge.get().cloned()
    }

    pub fn settings(&self) -> Settings {
        self.settings.borrow().clone()
    }

    /// Changes settings, persists them and applies them everywhere.
    pub fn update_settings(self: &Rc<Self>, change: impl FnOnce(&mut Settings)) {
        let before = self.settings();
        let mut after = before.clone();
        change(&mut after);
        if after == before {
            return;
        }
        *self.settings.borrow_mut() = after.clone();
        if after.theme != before.theme {
            apply_theme(after.theme);
        }
        if after.palette != before.palette {
            crate::theme::set_palette(&after.palette);
        }
        if after.capture_enabled != before.capture_enabled {
            if let Some(action) = self.app.lookup_action("capture-paused") {
                action.change_state(&(!after.capture_enabled).to_variant());
            }
        }
        self.push_settings_to_bridge();
        if after.paste_on_copy != before.paste_on_copy {
            if let Some(action) = self.app.lookup_action("paste-on-copy") {
                action.change_state(&after.paste_on_copy.to_variant());
            }
        }
        if after.show_indicator != before.show_indicator {
            if let Some(action) = self.app.lookup_action("show-indicator") {
                action.change_state(&after.show_indicator.to_variant());
            }
            self.push_indicator();
        }
        self.update_notice();
        let this = self.clone();
        glib::spawn_future_local(async move {
            if let Err(e) = this.db().run(move |s| after.save(s)).await {
                this.report_error("Settings could not be saved", &e);
            }
        });
    }

    fn push_settings_to_bridge(&self) {
        if let Some(x) = self.x11.get() {
            let settings = self.settings.borrow();
            x.set_capture_enabled(settings.capture_enabled);
            x.set_excluded_apps(&settings.excluded_apps);
            return;
        }
        let Some(bridge) = self.bridge.get().filter(|b| b.is_available()) else {
            return;
        };
        let settings = self.settings.borrow();
        bridge.set_capture_enabled(settings.capture_enabled);
        bridge.set_excluded_apps(&settings.excluded_apps);
    }

    pub fn on_bridge_status(self: Rc<Self>) {
        // A (re)subscribed bridge starts with defaults: send ours again.
        self.push_settings_to_bridge();
        self.push_indicator();
        if let Some(b) = self.bridge().filter(|b| b.is_available()) {
            self.popup()
                .set_shortcut_label(&ui::shortcut_label(&b.capabilities().shortcut));
        }
        self.update_notice();
        self.dump_state();
    }

    /// The most important persistent problem or state, shown as a banner in
    /// both windows.
    fn notice(&self) -> Option<Notice> {
        if !self.clipboard_available() {
            return Some(Notice {
                title: "Memora can't see the clipboard: its GNOME Shell extension isn't running"
                    .into(),
                button: Some(("Help", "app.bridge-help")),
            });
        }
        if !self.settings.borrow().capture_enabled {
            return Some(Notice {
                title: "Clipboard capture is paused".into(),
                button: Some(("Resume", "app.capture-paused")),
            });
        }
        if self.save_failing.get() {
            return Some(Notice {
                title: "New copies can't be saved right now (is the disk full?)".into(),
                button: None,
            });
        }
        if self.full_reported.get() {
            return Some(Notice {
                title: "History is full of pinned items: new copies aren't being saved".into(),
                button: Some(("Show Pinned", "app.show-pinned")),
            });
        }
        None
    }

    fn update_notice(&self) {
        let (Some(popup), Some(library)) = (self.popup.get(), self.library.get()) else {
            return;
        };
        let notice = self.notice();
        popup.set_notice(notice.as_ref());
        library.set_notice(notice.as_ref());
    }

    fn bridge_help(self: Rc<Self>) {
        let gnome = std::env::var("XDG_CURRENT_DESKTOP")
            .is_ok_and(|d| d.split(':').any(|p| p.eq_ignore_ascii_case("GNOME")));
        let wayland = std::env::var("XDG_SESSION_TYPE").is_ok_and(|t| t == "wayland");
        let x11 = std::env::var("XDG_SESSION_TYPE").is_ok_and(|t| t == "x11");
        let body = if x11 {
            "Memora could not open the X11 clipboard. Make sure it runs inside your \
             X11 session (DISPLAY is set), then start it again."
                .to_string()
        } else if !gnome || !wayland {
            "Memora works on GNOME with Wayland and on X11 (tested with i3). It needs \
             its GNOME Shell extension to read and set the clipboard on GNOME."
                .to_string()
        } else {
            "Memora reads and sets the clipboard through its GNOME Shell extension, \
             \u{201c}Memora Bridge\u{201d}.\n\n\
             1. Make sure it's turned on in the Extensions app.\n\
             2. If you just installed or updated it, log out and back in. GNOME only \
             loads extensions at login."
                .to_string()
        };
        let dialog = adw::AlertDialog::new(Some("Clipboard access unavailable"), Some(&body));
        dialog.add_response("ok", "_OK");
        let s = self.active_surface();
        if !self.is_shown(s) {
            self.library().present(None);
        }
        dialog.present(Some(self.window(self.active_surface())));
    }

    fn toggle_popup(self: Rc<Self>) {
        if self.popup().is_visible() {
            self.popup().close();
        } else {
            self.popup().open();
        }
    }

    // ---- capture ------------------------------------------------------------

    fn on_capture(self: Rc<Self>, ev: BridgeEvent) {
        let settings = self.settings();
        let allowed = |app: &str, what: &str| {
            if !settings.capture_enabled {
                return false;
            }
            if settings.is_excluded(app) {
                eprintln!("[memora] skipped {what} from excluded app {app}");
                return false;
            }
            true
        };
        match ev {
            BridgeEvent::Text { text, source_app } => {
                if !allowed(&source_app, "text") || text.trim().is_empty() {
                    return;
                }
                let skip_secrets = settings.skip_secrets;
                // A file manager copied an image file: save the picture.
                if let Some((path, mime)) = images::image_path_in(&text) {
                    glib::spawn_future_local(async move {
                        match gio::spawn_blocking(move || images::load_file(&path, mime)).await {
                            Ok(Some(image)) => self.store_image(image, source_app).await,
                            // Gone, too big or undecodable: keep the path as text.
                            _ => self.store_text(text, source_app, skip_secrets).await,
                        }
                    });
                    return;
                }
                glib::spawn_future_local(async move {
                    self.store_text(text, source_app, skip_secrets).await
                });
            }
            BridgeEvent::Image {
                path,
                mime_type,
                source_app,
            } => {
                if !allowed(&source_app, "an image") {
                    let _ = std::fs::remove_file(&path);
                    return;
                }
                glib::spawn_future_local(async move {
                    let prepared =
                        gio::spawn_blocking(move || images::prepare(Path::new(&path), &mime_type))
                            .await;
                    match prepared {
                        Ok(Ok(image)) => self.store_image(image, source_app).await,
                        Ok(Err(e)) => eprintln!("[memora] image capture failed: {e}"),
                        Err(_) => eprintln!("[memora] image capture worker panicked"),
                    }
                });
            }
            BridgeEvent::ImageData {
                bytes,
                mime_type,
                source_app,
            } => {
                if !allowed(&source_app, "an image") {
                    return;
                }
                glib::spawn_future_local(async move {
                    match gio::spawn_blocking(move || images::prepare_bytes(bytes, &mime_type))
                        .await
                    {
                        Ok(image) => self.store_image(image, source_app).await,
                        Err(_) => eprintln!("[memora] image capture worker panicked"),
                    }
                });
            }
            BridgeEvent::Sensitive { source_app } => {
                eprintln!("[memora] skipped content marked as a password by {source_app}");
            }
            BridgeEvent::Excluded { source_app } => {
                eprintln!("[memora] skipped copy from excluded app {source_app}")
            }
            BridgeEvent::TooLarge { size } => {
                eprintln!(
                    "[memora] skipped clipboard content larger than the limit ({size} bytes)"
                );
            }
        }
    }

    async fn store_text(self: Rc<Self>, text: String, source_app: String, skip_secrets: bool) {
        let chars = text.chars().count();
        let res = self
            .db()
            .run(move |store| {
                if skip_secrets {
                    if let Some(kind) = secrets::detect(&text) {
                        return Ok(Err(kind));
                    }
                }
                store.insert_text(&text, &source_app, now_ms()).map(Ok)
            })
            .await;
        match res {
            Ok(Err(kind)) => eprintln!("[memora] skipped text that looks like a {kind}"),
            Ok(Ok(outcome)) => {
                eprintln!("[memora] captured text ({chars} chars)");
                self.after_insert(Ok(outcome));
            }
            Err(e) => self.after_insert(Err(e)),
        }
    }

    async fn store_image(self: Rc<Self>, image: memora_core::NewImage, source_app: String) {
        eprintln!(
            "[memora] captured image ({} bytes, {})",
            image.bytes.len(),
            image.mime_type
        );
        let res = self
            .db()
            .run(move |s| s.insert_image(&image, &source_app, now_ms()))
            .await;
        self.after_insert(res);
    }

    fn after_insert(self: &Rc<Self>, res: Result<InsertOutcome, StoreError>) {
        let saved = res.is_ok();
        match res {
            Ok(InsertOutcome::RejectedFull) => {
                if !self.full_reported.replace(true) {
                    self.update_notice();
                    let n = gio::Notification::new("Clipboard history is full");
                    n.set_body(Some(
                        "Every item is pinned, so new copies are not saved. Unpin items or raise the limit in Preferences.",
                    ));
                    self.app.send_notification(Some("history-full"), &n);
                }
            }
            Ok(_) => self.clear_full(),
            Err(e) => {
                eprintln!("[memora] a copied item could not be saved: {e}");
                if !self.save_failing.replace(true) {
                    self.notify("Memora can't save new copies", &e.to_string());
                    self.update_notice();
                }
            }
        }
        if saved && self.save_failing.replace(false) {
            self.update_notice();
        }
        self.refresh_views();
        self.dump_state();
    }

    /// Room may have been made (success, unpin, delete, clear, new limit).
    fn clear_full(&self) {
        if self.full_reported.replace(false) {
            self.update_notice();
        }
    }

    // ---- commands from the windows -------------------------------------------

    fn command(self: Rc<Self>, from: Surface, command: Command) {
        match command {
            Command::Search(query) => self.search(from, query),
            Command::Details(id) => {
                glib::spawn_future_local(async move {
                    if let Some(clip) = self.get(id).await {
                        match from {
                            Surface::Popup => self.popup().show_clip(clip, now_ms()),
                            Surface::Library => self.library().show_clip(clip),
                        }
                    }
                });
            }
            Command::Copy(id) => self.copy_from(from, id),
            Command::Edit(id) => match from {
                Surface::Popup => self.popup().edit_item(id),
                Surface::Library => self.library().edit_item(id),
            },
            Command::SaveEdit(id, text, copy) => self.save_edit(from, id, text, copy),
            Command::SetPinned(id, pinned) => {
                glib::spawn_future_local(async move {
                    match self.db().run(move |s| s.set_pinned(id, pinned)).await {
                        Ok(()) if !pinned => self.clear_full(),
                        Ok(()) => {}
                        Err(e) => self.report_error("Could not change the pin", &e),
                    }
                    self.refresh_views();
                    self.dump_state();
                });
            }
            Command::Delete(id) => self.delete(from, id),
            Command::Undo => self.undo_delete(),
            Command::Preview(id) => self.preview(from, id),
            Command::OpenLink(id) => self.open_link(from, id),
            Command::Preferences => preferences::open(&self, self.window(from)),
            Command::ShowLibrary => self.show_library(None),
        }
    }

    fn search(self: Rc<Self>, from: Surface, query: Query) {
        glib::spawn_future_local(async move {
            let q = query.clone();
            match self.db().run(move |s| s.search(&q, now_ms())).await {
                Ok(items) => match from {
                    Surface::Popup => self.popup().show_results(&query, items, now_ms()),
                    Surface::Library => {
                        self.library().show_results(&query, items, now_ms());
                        // Lets the tests see which filter the library shows.
                        if self.state_path.is_some() {
                            self.dump_state();
                        }
                    }
                },
                Err(e) => self.report_error("Search failed", &e),
            }
        });
    }

    async fn get(&self, id: ClipId) -> Option<Clip> {
        match self.db().run(move |s| s.get(id)).await {
            Ok(Some(clip)) => Some(clip),
            Ok(None) => None,
            Err(e) => {
                self.report_error("Could not read the item", &e);
                None
            }
        }
    }

    /// From the popup: close it and copy (the user pastes next, or Memora
    /// does with "Paste after choosing"). From the library: copy and
    /// confirm; the library stays open and never pastes.
    fn copy_from(self: Rc<Self>, from: Surface, id: ClipId) {
        if from == Surface::Popup {
            self.popup().close();
        }
        let paste = from == Surface::Popup && self.settings.borrow().paste_on_copy;
        self.copy(
            id,
            (from == Surface::Library).then_some("Copied to the clipboard"),
            paste,
        );
    }

    /// Writes an item to the system clipboard (through the bridge) and moves
    /// it to the top. `confirm` is toasted in the library. With `paste`,
    /// then pastes it into the window that gets focus back.
    fn copy(self: Rc<Self>, id: ClipId, confirm: Option<&'static str>, paste: bool) {
        glib::spawn_future_local(async move {
            let Some(clip) = self.get(id).await else {
                return;
            };
            let x11 = self.x11.get().cloned();
            let bridge = self.bridge().filter(|b| b.is_available());
            if x11.is_none() && bridge.is_none() {
                return self.notify(
                    "Memora can't reach the clipboard",
                    "The GNOME Shell bridge is not active.",
                );
            }
            let this = self.clone();
            let (x11_paste, bridge_paste) = (x11.clone(), bridge.clone());
            let done = Box::new(move |res: Result<(), glib::Error>| match res {
                Err(e) => this.notify("Copy failed", e.message()),
                Ok(()) => {
                    if paste {
                        match (x11_paste, bridge_paste) {
                            (Some(x), _) => x.paste_into_focused(),
                            (None, Some(b)) => b.paste(),
                            _ => {}
                        }
                    }
                    if let Some(message) = confirm {
                        this.library().toast(adw::Toast::new(message));
                    }
                    glib::spawn_future_local(async move {
                        let _ = this.db().run(move |s| s.mark_used(id, now_ms())).await;
                        this.refresh_views();
                        this.dump_state();
                    });
                }
            });
            match (&clip.text, &clip.image, x11, bridge) {
                (Some(text), _, Some(x), _) => x.set_text(text, done),
                (Some(text), _, None, Some(b)) => b.set_text(text, done),
                (None, Some(image), Some(x), _) => {
                    x.set_image(&image.path.to_string_lossy(), &image.mime_type, done)
                }
                (None, Some(image), None, Some(b)) => {
                    b.set_image(&image.path.to_string_lossy(), &image.mime_type, done)
                }
                _ => {}
            }
        });
    }

    fn save_edit(self: Rc<Self>, from: Surface, id: ClipId, text: String, copy: bool) {
        glib::spawn_future_local(async move {
            match self
                .db()
                .run(move |s| s.update_text(id, &text, now_ms()))
                .await
            {
                Ok(_) if copy => {
                    if from == Surface::Popup {
                        self.popup().close();
                    }
                    let confirm = (from == Surface::Library).then_some("Saved and copied");
                    let paste = from == Surface::Popup && self.settings.borrow().paste_on_copy;
                    self.copy(id, confirm, paste);
                    return;
                }
                Ok(outcome) => {
                    let message = match outcome {
                        EditOutcome::Merged { .. } => "Saved — merged with an identical item",
                        _ => "Saved",
                    };
                    self.toast(from, adw::Toast::new(message));
                }
                Err(e) => self.report_error("The edit could not be saved", &e),
            }
            self.refresh_views();
            self.dump_state();
        });
    }

    fn delete(self: Rc<Self>, from: Surface, id: ClipId) {
        glib::spawn_future_local(async move {
            match self.db().run(move |s| s.delete(id)).await {
                Ok(deleted) => {
                    self.pending_delete.borrow_mut().push(deleted);
                    self.show_delete_toast(from);
                    self.clear_full();
                }
                Err(e) => self.report_error("The item could not be deleted", &e),
            }
            self.refresh_views();
            self.dump_state();
        });
    }

    /// One toast for all pending deletions, counting them.
    fn show_delete_toast(self: &Rc<Self>, from: Surface) {
        let n = self.pending_delete.borrow().len();
        if n == 0 {
            self.dismiss_delete_toast();
            return;
        }
        let title = if n == 1 {
            "Item deleted".to_string()
        } else {
            format!("{n} items deleted")
        };
        if let Some(toast) = self.delete_toast.borrow().as_ref() {
            toast.set_title(&title);
            return;
        }
        let toast = adw::Toast::builder()
            .title(title)
            .button_label("_Undo")
            .action_name("app.undo-delete")
            .timeout(8)
            .build();
        let weak = Rc::downgrade(self);
        toast.connect_dismissed(move |t| {
            with(&weak, |m| {
                let mut current = m.delete_toast.borrow_mut();
                if current.as_ref() == Some(t) {
                    current.take();
                }
            });
        });
        self.toast(from, toast.clone());
        *self.delete_toast.borrow_mut() = Some(toast);
    }

    /// Takes the toast out first: dismissing runs its handler right away,
    /// and that handler borrows `delete_toast` too.
    fn dismiss_delete_toast(&self) {
        let toast = self.delete_toast.borrow_mut().take();
        if let Some(toast) = toast {
            toast.dismiss();
        }
    }

    fn on_window_hidden(&self) {
        if !self.popup().is_visible() && !self.library().is_visible() {
            self.purge_pending_deletes();
        }
    }

    /// Makes deletions final (removes their files) once no window is open.
    fn purge_pending_deletes(&self) {
        let pending = std::mem::take(&mut *self.pending_delete.borrow_mut());
        self.dismiss_delete_toast();
        if pending.is_empty() {
            return;
        }
        let db = self.db().clone();
        glib::spawn_future_local(async move {
            db.run(move |s| pending.iter().for_each(|d| s.purge(d)))
                .await
        });
    }

    fn undo_delete(self: Rc<Self>) {
        let Some(deleted) = self.pending_delete.borrow_mut().pop() else {
            return;
        };
        glib::spawn_future_local(async move {
            if let Err(e) = self.db().run(move |s| s.restore(deleted)).await {
                self.report_error("The item could not be restored", &e);
            }
            let s = self.active_surface();
            self.show_delete_toast(s);
            self.refresh_views();
            self.dump_state();
        });
    }

    /// Opens a link item in the default browser. The popup closes first, so
    /// the browser comes to the front; the library stays open.
    fn open_link(self: Rc<Self>, from: Surface, id: ClipId) {
        glib::spawn_future_local(async move {
            let Some(clip) = self.get(id).await else {
                return;
            };
            let Some(url) = clip.text.as_deref().and_then(memora_core::flavor::link_url) else {
                return self.toast(from, adw::Toast::new("This item is not a link"));
            };
            let parent = match from {
                Surface::Popup => {
                    self.popup().close();
                    None
                }
                Surface::Library => Some(self.library().window().clone()),
            };
            // On X11, GTK's launcher announces a startup notification that
            // can briefly pull focus back when the popup reopens; there the
            // plain GIO launch is enough. Elsewhere (Wayland) the launcher
            // passes the activation token the browser needs to come forward.
            let result = if self.is_x11() {
                gio::AppInfo::launch_default_for_uri_future(&url, None::<&gio::AppLaunchContext>)
                    .await
            } else {
                gtk::UriLauncher::new(&url)
                    .launch_future(parent.as_ref())
                    .await
            };
            if let Err(e) = result {
                if !e.matches(gtk::DialogError::Dismissed) {
                    eprintln!("[memora] could not open {url}: {e}");
                    self.notify("Memora could not open the link", &e.to_string());
                }
            }
        });
    }

    fn preview(self: Rc<Self>, from: Surface, id: ClipId) {
        glib::spawn_future_local(async move {
            let Some(clip) = self.get(id).await else {
                return;
            };
            if !self.is_shown(from) {
                return; // closed while the item was loading
            }
            let Some(image) = clip.image else {
                return self.toast(from, adw::Toast::new("Preview is available for images"));
            };
            let weak = Rc::downgrade(&self);
            preview::open(self.window(from), &image, move || {
                with(&weak, |m| m.copy_from(from, id));
            });
        });
    }

    // ---- history management ----------------------------------------------------

    pub fn confirm_clear(self: Rc<Self>) {
        let host = self.active_surface();
        if !self.is_shown(host) {
            self.library().present(None);
        }
        let host = self.active_surface();
        let dialog = adw::AlertDialog::new(
            Some("Clear clipboard history?"),
            Some(
                "Pinned items are kept unless you choose to remove everything. This can't be undone.",
            ),
        );
        dialog.add_responses(&[
            ("cancel", "_Cancel"),
            ("all", "Remove _Everything"),
            ("unpinned", "_Clear"),
        ]);
        dialog.set_response_appearance("all", adw::ResponseAppearance::Destructive);
        dialog.set_response_appearance("unpinned", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");
        let weak = Rc::downgrade(&self);
        dialog.connect_response(None, move |_, response| {
            let include_pinned = match response {
                "all" => true,
                "unpinned" => false,
                _ => return,
            };
            with(&weak, |m| m.clear(include_pinned));
        });
        dialog.present(Some(self.window(host)));
    }

    fn clear(self: Rc<Self>, include_pinned: bool) {
        glib::spawn_future_local(async move {
            self.pending_delete.borrow_mut().clear(); // their files are purged by clear()
            self.dismiss_delete_toast();
            match self.db().run(move |s| s.clear(include_pinned)).await {
                Ok(n) => {
                    self.clear_full();
                    let s = self.active_surface();
                    self.toast(
                        s,
                        adw::Toast::new(&format!(
                            "Removed {n} item{}",
                            if n == 1 { "" } else { "s" }
                        )),
                    );
                }
                Err(e) => self.report_error("History could not be cleared", &e),
            }
            self.refresh_views();
            self.dump_state();
        });
    }

    pub async fn counts_and_capacity(&self) -> Option<(Counts, u32)> {
        self.db()
            .run(|s: &mut Store| s.counts().map(|c| (c, s.capacity())))
            .await
            .ok()
    }

    pub fn set_capacity(self: &Rc<Self>, capacity: u32) {
        let this = self.clone();
        glib::spawn_future_local(async move {
            match this.db().run(move |s| s.set_capacity(capacity)).await {
                Ok(0) => this.clear_full(),
                Ok(n) => {
                    this.clear_full();
                    let s = this.active_surface();
                    this.toast(s, adw::Toast::new(&format!("Removed {n} oldest items")));
                }
                Err(e) => this.report_error("The limit could not be changed", &e),
            }
            this.refresh_views();
        });
    }

    // ---- feedback ---------------------------------------------------------------

    fn report_error(&self, what: &str, e: &StoreError) {
        eprintln!("[memora] {what}: {e}");
        let s = self.active_surface();
        if self.is_shown(s) {
            self.toast(s, adw::Toast::new(what));
        } else {
            self.notify(what, &e.to_string());
        }
    }

    fn notify(&self, title: &str, body: &str) {
        let n = gio::Notification::new(title);
        n.set_body(Some(body));
        self.app.send_notification(None, &n);
    }

    // ---- test hook ------------------------------------------------------------------

    fn dump_state(&self) {
        let Some(path) = self.state_path.clone() else {
            return;
        };
        let available = self.clipboard_available();
        let notice = self.notice().map(|n| n.title);
        let library_filter = format!("{:?}", self.library().filter());
        let update_state = format!("{:?}", self.update.borrow())
            .split(['(', ' '])
            .next()
            .unwrap_or("")
            .to_string();
        let db = self.db().clone();
        glib::spawn_future_local(async move {
            let Ok(clips) = db.run(|s| s.recent(200)).await else {
                return;
            };
            let entries: Vec<_> = clips
                .iter()
                .map(|c| {
                    serde_json::json!({
                        "id": c.id,
                        "kind": c.kind.as_str(),
                        "text": c.text,
                        "pinned": c.pinned,
                        "path": c.image.as_ref().map(|i| i.path.to_string_lossy()),
                        "thumbnail": c.image.as_ref().and_then(|i| i.thumbnail.as_ref()).map(|t| t.to_string_lossy()),
                        "mime": c.image.as_ref().map(|i| i.mime_type.clone()),
                        "width": c.image.as_ref().and_then(|i| i.width),
                        "source_app": c.source_app,
                    })
                })
                .collect();
            let state = serde_json::json!({
                "update": update_state,
                "bridge_available": available,
                "notice": notice,
                "library_filter": library_filter,
                "entries": entries,
            });
            let tmp = path.with_extension("tmp");
            let res =
                std::fs::write(&tmp, state.to_string()).and_then(|()| std::fs::rename(&tmp, &path));
            if let Err(e) = res {
                eprintln!("[memora] test state dump failed: {e}");
            }
        });
    }
}

pub fn apply_theme(theme: Theme) {
    adw::StyleManager::default().set_color_scheme(match theme {
        Theme::System => adw::ColorScheme::Default,
        Theme::Light => adw::ColorScheme::ForceLight,
        Theme::Dark => adw::ColorScheme::ForceDark,
    });
}

pub fn with(weak: &Weak<Memora>, f: impl FnOnce(Rc<Memora>)) {
    if let Some(m) = weak.upgrade() {
        f(m);
    }
}
