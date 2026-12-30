//! History library: the complete history with search, type
//! filters, pin/delete actions and item details.
//!
//! The list is a `GtkListView`, so all 5,000 items scroll smoothly: only the
//! visible rows exist as widgets. Like the popup, this window never touches
//! the database; it sends [`Command`]s and receives results.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, gio, glib, pango};
use memora_core::{Clip, ClipSummary, ContentKind, Filter, Query, text};

use crate::stage::{EditResult, Stage};
use crate::ui::{self, AppNames, Command, OnCommand};

pub const LIBRARY_TITLE: &str = "Clipboard History";
/// The whole history fits (capacity is at most 5,000).
const LIBRARY_LIMIT: usize = 5_000;
const FILTERS: [(Filter, &str); 4] = [
    (Filter::All, "All"),
    (Filter::Text, "Text"),
    (Filter::Image, "Images"),
    (Filter::Pinned, "Pinned"),
];

pub struct Library {
    window: adw::Window,
    toasts: adw::ToastOverlay,
    banner: adw::Banner,
    /// "A new version is available": only in this window, never the popup.
    update_banner: adw::Banner,
    split: adw::NavigationSplitView,
    title: adw::WindowTitle,
    search: gtk::SearchEntry,
    filter_buttons: Vec<gtk::ToggleButton>,
    filter: Cell<Filter>,
    model: gio::ListStore,
    selection: gtk::SingleSelection,
    list: gtk::ListView,
    list_stack: gtk::Stack,
    list_status: adw::StatusPage,
    /// Query the displayed results belong to.
    shown: RefCell<Option<Query>>,
    /// Enter was pressed before results for the typed query arrived.
    pending_enter: Cell<bool>,
    /// Edit as soon as this item's full text has loaded into the stage.
    pending_edit: Cell<Option<memora_core::ClipId>>,
    details: Details,
    now_ms: Rc<Cell<i64>>,
    on_command: OnCommand,
}

struct Details {
    stack: gtk::Stack,
    copy: gtk::Button,
    edit: gtk::Button,
    pin: gtk::ToggleButton,
    delete: gtk::Button,
    stage: Rc<Stage>,
    /// Item shown, for the header buttons.
    current: RefCell<Option<ClipSummary>>,
    /// Suppresses the pin toggle's handler while it is updated from data.
    syncing: Cell<bool>,
}

impl Library {
    pub fn new(app: &adw::Application, on_command: impl Fn(Command) + 'static) -> Rc<Self> {
        let on_command: OnCommand = Rc::new(on_command);
        let names = Rc::new(AppNames::default());
        let now_ms = Rc::new(Cell::new(0));

        // ---- sidebar: search, filters, list
        let search = gtk::SearchEntry::builder()
            .placeholder_text("Search history")
            .hexpand(true)
            .search_delay(120)
            .build();
        search.add_css_class("m-lib-search");
        let filters = gtk::Box::builder().homogeneous(true).spacing(2).build();
        filters.add_css_class("m-pills");
        let mut filter_buttons: Vec<gtk::ToggleButton> = Vec::new();
        for (i, (_, label)) in FILTERS.iter().enumerate() {
            let b = gtk::ToggleButton::builder()
                .label(*label)
                .tooltip_text(format!("Show {} (Alt+{})", label.to_lowercase(), i + 1))
                .build();
            b.add_css_class("m-pill");
            if let Some(first) = filter_buttons.first() {
                b.set_group(Some(first));
            }
            filters.append(&b);
            filter_buttons.push(b);
        }
        filter_buttons[0].set_active(true);
        let controls = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .margin_start(12)
            .margin_end(12)
            .margin_bottom(6)
            .build();
        controls.append(&search);
        controls.append(&filters);

        let model = gio::ListStore::new::<glib::BoxedAnyObject>();
        let selection = gtk::SingleSelection::builder()
            .model(&model)
            .autoselect(true)
            .build();
        let factory = gtk::SignalListItemFactory::new();
        let list = gtk::ListView::builder()
            .model(&selection)
            .factory(&factory)
            .build();
        list.add_css_class("m-list");
        list.update_property(&[gtk::accessible::Property::Label("Clipboard history")]);
        let list_scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&list)
            .build();
        let list_status = adw::StatusPage::builder().vexpand(true).build();
        list_status.add_css_class("compact");
        let list_stack = gtk::Stack::builder()
            .transition_type(gtk::StackTransitionType::Crossfade)
            .build();
        list_stack.add_named(&list_scroller, Some("list"));
        list_stack.add_named(&list_status, Some("status"));

        let menu = gio::Menu::new();
        menu.append(Some("_Pause Capture"), Some("app.capture-paused"));
        menu.append(Some("_Preferences"), Some("app.preferences"));
        let danger = gio::Menu::new();
        danger.append(Some("_Clear History…"), Some("app.clear-history"));
        menu.append_section(None, &danger);
        let menu_button = gtk::MenuButton::builder()
            .icon_name("open-menu-symbolic")
            .menu_model(&menu)
            .tooltip_text("Main Menu")
            .primary(true)
            .build();
        let title = adw::WindowTitle::new("History", "");
        let side_header = adw::HeaderBar::builder().title_widget(&title).build();
        side_header.pack_end(&menu_button);
        let settings = gtk::Button::builder()
            .icon_name("memora-settings-symbolic")
            .action_name("app.preferences")
            .tooltip_text("Preferences (Ctrl+,)")
            .build();
        settings.update_property(&[gtk::accessible::Property::Label("Preferences")]);
        side_header.pack_end(&settings);
        let side = adw::ToolbarView::new();
        side.add_top_bar(&side_header);
        side.add_top_bar(&controls);
        let hints = gtk::Box::builder()
            .spacing(12)
            .halign(gtk::Align::Center)
            .build();
        hints.add_css_class("m-lib-hints");
        hints.append(&ui::key_hint(&["↵"], "Copy"));
        hints.append(&ui::key_hint(&["Ctrl", "E"], "Edit"));
        hints.append(&ui::key_hint(&["Ctrl", "P"], "Pin"));
        hints.append(&ui::key_hint(&["Del"], "Delete"));
        side.add_bottom_bar(&hints);
        side.set_content(Some(&list_stack));

        // ---- content: item details
        let details = Details::new(names);
        let details_header = adw::HeaderBar::new();
        details_header.pack_end(&details.copy);
        details_header.pack_end(&details.delete);
        details_header.pack_end(&details.pin);
        details_header.pack_end(&details.edit);
        let content = adw::ToolbarView::new();
        content.add_top_bar(&details_header);
        content.set_content(Some(&details.stack));

        let split = adw::NavigationSplitView::builder()
            .sidebar(&adw::NavigationPage::new(&side, "History"))
            .content(&adw::NavigationPage::new(&content, "Details"))
            .min_sidebar_width(320.0)
            .max_sidebar_width(460.0)
            .sidebar_width_fraction(0.42)
            .build();

        let banner = adw::Banner::new("");
        let update_banner = adw::Banner::new("");
        let body = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .build();
        body.append(&update_banner);
        body.append(&banner);
        body.append(&split);
        split.set_vexpand(true);
        let toasts = adw::ToastOverlay::new();
        toasts.set_child(Some(&body));

        let window = adw::Window::builder()
            .application(app)
            .title(LIBRARY_TITLE)
            .default_width(980)
            .default_height(640)
            .width_request(360)
            .height_request(360)
            .hide_on_close(true)
            .content(&toasts)
            .build();
        ui::style_window(&window, "memora-library");
        let narrow = adw::Breakpoint::new(
            adw::BreakpointCondition::parse("max-width: 640sp").expect("valid breakpoint"),
        );
        narrow.add_setter(&split, "collapsed", Some(&true.to_value()));
        window.add_breakpoint(narrow);
        search.set_key_capture_widget(Some(&window));
        ui::install_item_actions(&window, &on_command);

        let lib = Rc::new(Library {
            window,
            toasts,
            banner,
            update_banner,
            split,
            title,
            search,
            filter_buttons,
            filter: Cell::new(Filter::All),
            model,
            selection,
            list,
            list_stack,
            list_status,
            shown: RefCell::default(),
            pending_enter: Cell::new(false),
            pending_edit: Cell::new(None),
            details,
            now_ms,
            on_command,
        });
        lib.setup_factory(&factory);
        lib.connect_signals();
        lib.show_list_status();
        lib.show_details_for(None);
        lib
    }

    fn setup_factory(self: &Rc<Self>, factory: &gtk::SignalListItemFactory) {
        let weak = Rc::downgrade(self);
        factory.connect_setup(move |_, obj| {
            let Some(list_item) = obj.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            let row = Row::new();
            if let Some(lib) = weak.upgrade() {
                let li = list_item.downgrade();
                let item = move || li.upgrade().and_then(|li| item_of(li.item()));
                let (li, weak) = (list_item.downgrade(), Rc::downgrade(&lib));
                ui::add_context_click(&row.root, &lib.list, item, move || {
                    if let (Some(li), Some(lib)) = (li.upgrade(), weak.upgrade()) {
                        lib.selection.set_selected(li.position());
                    }
                });
            }
            list_item.set_child(Some(&row.root));
        });
        let weak = Rc::downgrade(self);
        factory.connect_bind(move |_, obj| {
            let (Some(list_item), Some(lib)) =
                (obj.downcast_ref::<gtk::ListItem>(), weak.upgrade())
            else {
                return;
            };
            let (Some(item), Some(root)) = (item_of(list_item.item()), list_item.child()) else {
                return;
            };
            let query = lib
                .shown
                .borrow()
                .as_ref()
                .map(|q| q.text.clone())
                .unwrap_or_default();
            Row::from_root(&root).fill(&item, &query, lib.now_ms.get());
        });
    }

    fn connect_signals(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.window.connect_hide(move |_| {
            if let Some(lib) = weak.upgrade() {
                lib.details.stage.cancel_edit();
            }
        });
        // Typing elsewhere (e.g. on the list) reaches the entry through key
        // capture, but focus would stay put — and Space on the list activates
        // (copies) the selected row. Move focus into the entry at once.
        self.search.connect_changed(|entry| {
            if !entry.state_flags().contains(gtk::StateFlags::FOCUS_WITHIN) {
                entry.grab_focus();
                entry.set_position(-1);
            }
        });
        let weak = Rc::downgrade(self);
        self.search.connect_search_changed(move |_| {
            if let Some(lib) = weak.upgrade() {
                lib.request();
            }
        });
        for (i, b) in self.filter_buttons.iter().enumerate() {
            let weak = Rc::downgrade(self);
            b.connect_toggled(move |b| {
                if let (true, Some(lib)) = (b.is_active(), weak.upgrade()) {
                    lib.filter.set(FILTERS[i].0);
                    lib.request();
                }
            });
        }
        let weak = Rc::downgrade(self);
        self.selection.connect_selected_item_notify(move |sel| {
            if let Some(lib) = weak.upgrade() {
                if lib.details.stage.is_editing() {
                    return;
                }
                let item = item_of(sel.selected_item());
                lib.show_details_for(item.clone());
                if let Some(item) = item {
                    (lib.on_command)(Command::Details(item.id));
                }
            }
        });
        let weak = Rc::downgrade(self);
        self.list.connect_activate(move |_, _| {
            if let Some(lib) = weak.upgrade() {
                if lib.split.is_collapsed() {
                    lib.split.set_show_content(true);
                } else if let Some(item) = lib.selected() {
                    (lib.on_command)(Command::Copy(item.id));
                }
            }
        });

        // Header buttons of the details pane.
        let d = &self.details;
        let weak = Rc::downgrade(self);
        d.copy.connect_clicked(move |_| {
            if let Some(lib) = weak.upgrade() {
                lib.with_current(|i| Command::Copy(i.id));
            }
        });
        let weak = Rc::downgrade(self);
        d.edit.connect_clicked(move |_| {
            if let Some(lib) = weak.upgrade() {
                let image = lib
                    .details
                    .current
                    .borrow()
                    .as_ref()
                    .is_some_and(|i| i.kind == ContentKind::Image);
                if image {
                    lib.with_current(|i| Command::Preview(i.id));
                } else {
                    lib.begin_edit();
                }
            }
        });
        let weak = Rc::downgrade(self);
        d.pin.connect_toggled(move |b| {
            if let Some(lib) = weak.upgrade() {
                if !lib.details.syncing.get() {
                    let pinned = b.is_active();
                    lib.with_current(|i| Command::SetPinned(i.id, pinned));
                }
            }
        });
        let weak = Rc::downgrade(self);
        d.delete.connect_clicked(move |_| {
            if let Some(lib) = weak.upgrade() {
                lib.with_current(|i| Command::Delete(i.id));
            }
        });

        let weak = Rc::downgrade(self);
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        keys.connect_key_pressed(move |_, key, _, mods| match weak.upgrade() {
            Some(lib) => lib.on_key(key, mods),
            None => glib::Propagation::Proceed,
        });
        self.window.add_controller(keys);
    }

    pub fn window(&self) -> &adw::Window {
        &self.window
    }

    pub fn is_visible(&self) -> bool {
        self.window.is_visible()
    }

    /// The filter shown now (All, Text, Images or Pinned).
    pub fn filter(&self) -> Filter {
        self.filter.get()
    }

    pub fn present(&self, filter: Option<Filter>) {
        if let Some(f) = filter {
            if let Some(i) = FILTERS.iter().position(|(x, _)| *x == f) {
                self.filter_buttons[i].set_active(true);
            }
        }
        let was_visible = self.is_visible();
        self.window.present();
        if !was_visible {
            self.request();
            self.list.grab_focus();
        }
    }

    pub fn toast(&self, toast: adw::Toast) {
        self.toasts.add_toast(toast);
    }

    pub fn set_notice(&self, notice: Option<&ui::Notice>) {
        ui::apply_notice(&self.banner, notice);
    }

    pub fn set_update(&self, notice: Option<&ui::Notice>) {
        ui::apply_notice(&self.update_banner, notice);
    }

    /// Re-runs the current query (after the history changed).
    pub fn refresh(&self) {
        if self.is_visible() {
            self.request();
        }
    }

    fn query(&self) -> Query {
        Query {
            text: self.search.text().to_string(),
            filter: self.filter.get(),
            limit: LIBRARY_LIMIT,
        }
    }

    fn request(&self) {
        (self.on_command)(Command::Search(self.query()));
    }

    /// Displays results; ignored when the user changed the query meanwhile.
    pub fn show_results(&self, query: &Query, items: Vec<ClipSummary>, now_ms: i64) {
        let current = self.query();
        if query.text != current.text || query.filter != current.filter {
            return;
        }
        let keep = self.selected().map(|i| i.id);
        self.now_ms.set(now_ms);
        *self.shown.borrow_mut() = Some(query.clone());
        let count = items.len();
        let objects: Vec<glib::BoxedAnyObject> =
            items.into_iter().map(glib::BoxedAnyObject::new).collect();
        let position = keep.and_then(|id| {
            objects
                .iter()
                .position(|o| o.borrow::<ClipSummary>().id == id)
        });
        self.model.splice(0, self.model.n_items(), &objects);
        let index = position.unwrap_or(0) as u32;
        if count > 0 {
            self.selection.set_selected(index);
            self.list.scroll_to(index, gtk::ListScrollFlags::NONE, None);
        }
        self.title.set_subtitle(&match count {
            1 => "1 item".to_string(),
            n => format!("{n} items"),
        });
        self.show_list_status();
        // Only while still shown: the window may have closed meanwhile.
        if self.pending_enter.replace(false) && self.is_visible() {
            if let Some(item) = self.selected() {
                (self.on_command)(Command::Copy(item.id));
            }
        }
    }

    /// Whether the list shows results for exactly what is typed now.
    fn results_current(&self) -> bool {
        let current = self.query();
        self.shown
            .borrow()
            .as_ref()
            .is_some_and(|q| q.text == current.text && q.filter == current.filter)
    }

    /// Full item for the details pane (if it is still the selected one).
    pub fn show_clip(self: &Rc<Self>, clip: Clip) {
        if self.selected().map(|i| i.id) != Some(clip.id) {
            return;
        }
        self.details.show_clip(&clip, self.now_ms.get());
        if self.pending_edit.get() == Some(clip.id) {
            self.pending_edit.set(None);
            self.start_edit();
        }
    }

    /// Edit item `id` in place (from the item menu): selects it first.
    pub fn edit_item(self: &Rc<Self>, id: memora_core::ClipId) {
        let position = (0..self.model.n_items())
            .find(|&i| item_of(self.model.item(i)).is_some_and(|it| it.id == id));
        if let Some(p) = position {
            self.selection.set_selected(p);
        }
        self.begin_edit();
    }

    fn begin_edit(self: &Rc<Self>) {
        let Some(item) = self.selected() else { return };
        if item.kind != ContentKind::Text {
            self.toast(adw::Toast::new("Images can't be edited"));
            return;
        }
        if self.split.is_collapsed() {
            self.split.set_show_content(true);
        }
        if self.details.stage.shown() == Some(item.id) {
            self.start_edit();
        } else {
            self.pending_edit.set(Some(item.id));
            (self.on_command)(Command::Details(item.id));
        }
    }

    fn start_edit(self: &Rc<Self>) {
        let Some(id) = self.details.stage.shown() else {
            return;
        };
        let weak = Rc::downgrade(self);
        let started = self.details.stage.begin_edit(move |result| {
            let Some(lib) = weak.upgrade() else { return };
            lib.set_edit_chrome(false);
            if let EditResult::Save { text, copy } = result {
                (lib.on_command)(Command::SaveEdit(id, text, copy));
            }
            lib.search.grab_focus();
        });
        if started {
            self.set_edit_chrome(true);
        }
    }

    fn set_edit_chrome(&self, editing: bool) {
        self.list_stack.set_sensitive(!editing);
        self.search.set_sensitive(!editing);
        for b in &self.filter_buttons {
            b.set_sensitive(!editing);
        }
        for w in [
            self.details.copy.upcast_ref::<gtk::Widget>(),
            self.details.edit.upcast_ref(),
            self.details.pin.upcast_ref(),
            self.details.delete.upcast_ref(),
        ] {
            w.set_sensitive(!editing);
        }
        if editing {
            self.list_stack.add_css_class("m-dimmed");
        } else {
            self.list_stack.remove_css_class("m-dimmed");
        }
    }

    fn show_list_status(&self) {
        if self.model.n_items() > 0 {
            self.list_stack.set_visible_child_name("list");
            return;
        }
        let searching = !self.search.text().trim().is_empty();
        let (icon, title, description) = match (searching, self.filter.get()) {
            (true, _) => (
                "edit-find-symbolic",
                "No results",
                "Try a different search or filter.",
            ),
            (false, Filter::Pinned) => (
                "view-pin-symbolic",
                "No pinned items",
                "Pin items with Ctrl+P to keep them; pinned items are never removed automatically.",
            ),
            (false, Filter::Image) => (
                "image-x-generic-symbolic",
                "No images",
                "Copied images appear here.",
            ),
            (false, Filter::Text) => (
                "edit-paste-symbolic",
                "No text",
                "Copied text appears here.",
            ),
            (false, Filter::All) => (
                "edit-paste-symbolic",
                "No clipboard history yet",
                "Copied text and images appear here.",
            ),
        };
        self.list_status.set_icon_name(Some(icon));
        self.list_status.set_title(title);
        self.list_status.set_description(Some(description));
        self.list_stack.set_visible_child_name("status");
    }

    fn selected(&self) -> Option<ClipSummary> {
        item_of(self.selection.selected_item())
    }

    fn with_current(&self, f: impl FnOnce(&ClipSummary) -> Command) {
        let command = self.details.current.borrow().as_ref().map(f);
        if let Some(c) = command {
            (self.on_command)(c);
        }
    }

    fn show_details_for(&self, item: Option<ClipSummary>) {
        self.details.show_summary(item);
    }

    fn move_selection(&self, delta: i32) {
        let n = self.model.n_items() as i32;
        if n == 0 {
            return;
        }
        let current = self.selection.selected();
        let current = if current == gtk::INVALID_LIST_POSITION {
            -1
        } else {
            current as i32
        };
        let next = (current + delta).clamp(0, n - 1) as u32;
        self.selection.set_selected(next);
        self.list.scroll_to(next, gtk::ListScrollFlags::FOCUS, None);
    }

    fn focus_in(&self, widget: &impl IsA<gtk::Widget>) -> bool {
        gtk::prelude::GtkWindowExt::focus(&self.window)
            .is_some_and(|f| f == *widget.as_ref() || f.is_ancestor(widget))
    }

    fn on_key(self: &Rc<Self>, key: gdk::Key, mods: gdk::ModifierType) -> glib::Propagation {
        if self.window.visible_dialog().is_some() || self.details.stage.is_editing() {
            return glib::Propagation::Proceed;
        }
        let ctrl = mods.contains(gdk::ModifierType::CONTROL_MASK);
        let shift = mods.contains(gdk::ModifierType::SHIFT_MASK);
        let alt = mods.contains(gdk::ModifierType::ALT_MASK);
        let in_search = self.focus_in(&self.search);
        let in_list = self.focus_in(&self.list);
        let cmd = |c: Command| (self.on_command)(c);
        let on_selected = |f: &dyn Fn(&ClipSummary) -> Command| {
            if let Some(item) = self.selected() {
                cmd(f(&item));
            }
        };
        match key {
            gdk::Key::Escape => {
                if self.split.is_collapsed() && self.split.shows_content() {
                    self.split.set_show_content(false);
                } else if !self.search.text().is_empty() {
                    self.search.set_text("");
                    self.list.grab_focus();
                } else {
                    self.window.close();
                }
            }
            gdk::Key::w if ctrl => self.window.close(),
            gdk::Key::f if ctrl => {
                self.search.grab_focus();
                self.search.select_region(0, -1);
            }
            gdk::Key::Down | gdk::Key::Page_Down if in_search => {
                self.move_selection(if key == gdk::Key::Down { 1 } else { 10 });
            }
            gdk::Key::Up | gdk::Key::Page_Up if in_search => {
                self.move_selection(if key == gdk::Key::Up { -1 } else { -10 });
            }
            gdk::Key::Return | gdk::Key::KP_Enter if in_search && !ctrl => {
                if self.results_current() {
                    on_selected(&|i| Command::Copy(i.id));
                } else {
                    // The search is debounced: copy once the typed query's
                    // results are in, never from a stale list.
                    self.pending_enter.set(true);
                    self.request();
                }
            }
            gdk::Key::e if ctrl => self.begin_edit(),
            gdk::Key::p if ctrl => on_selected(&|i| Command::SetPinned(i.id, !i.pinned)),
            gdk::Key::z if ctrl => cmd(Command::Undo),
            gdk::Key::space if ctrl => on_selected(&|i| Command::Preview(i.id)),
            gdk::Key::comma if ctrl => cmd(Command::Preferences),
            gdk::Key::Delete | gdk::Key::KP_Delete if in_list || (in_search && shift) => {
                on_selected(&|i| Command::Delete(i.id));
            }
            gdk::Key::Menu => {
                if let Some(item) = self.selected() {
                    // The focused row (keyboard), if any, to point the menu at.
                    let at = gtk::prelude::GtkWindowExt::focus(&self.window)
                        .filter(|f| f.is_ancestor(&self.list))
                        .and_then(|f| ui::bounds_in(&f, &self.list));
                    ui::popup_item_menu(&self.list, &item, at);
                }
            }
            k if alt && !ctrl => {
                let Some(i) = k.to_unicode().and_then(ui::digit) else {
                    return glib::Propagation::Proceed;
                };
                match self.filter_buttons.get((i as usize).wrapping_sub(1)) {
                    Some(b) => b.set_active(true),
                    None => return glib::Propagation::Proceed,
                }
            }
            _ => return glib::Propagation::Proceed,
        }
        glib::Propagation::Stop
    }
}

fn item_of(obj: Option<glib::Object>) -> Option<ClipSummary> {
    obj.and_downcast::<glib::BoxedAnyObject>()
        .map(|b| b.borrow::<ClipSummary>().clone())
}

/// Row widgets: [type tile] [title] [pin] [age] — same as the popup.
struct Row {
    root: gtk::Box,
    tile: gtk::Box,
    title: gtk::Label,
    pin: gtk::Image,
    time: gtk::Label,
}

impl Row {
    fn new() -> Row {
        let root = gtk::Box::builder().spacing(11).build();
        let tile = gtk::Box::builder().valign(gtk::Align::Center).build();
        let title = gtk::Label::builder()
            .hexpand(true)
            .xalign(0.0)
            .single_line_mode(true)
            .ellipsize(pango::EllipsizeMode::End)
            .build();
        title.add_css_class("m-row-title");
        let pin = gtk::Image::from_icon_name("view-pin-symbolic");
        pin.add_css_class("m-pin");
        pin.set_tooltip_text(Some("Pinned"));
        pin.update_property(&[gtk::accessible::Property::Label("Pinned")]);
        let time = gtk::Label::new(None);
        time.add_css_class("m-time");
        root.append(&tile);
        root.append(&title);
        root.append(&pin);
        root.append(&time);
        Row {
            root,
            tile,
            title,
            pin,
            time,
        }
    }

    /// The widgets of a row built by [`Row::new`], found by position.
    fn from_root(root: &gtk::Widget) -> Row {
        let child = |w: Option<gtk::Widget>| w.expect("row layout");
        let tile = child(root.first_child());
        let title = child(tile.next_sibling());
        let pin = child(title.next_sibling());
        let time = child(pin.next_sibling());
        Row {
            root: root.clone().downcast().expect("row box"),
            tile: tile.downcast().expect("tile"),
            title: title.downcast().expect("title"),
            pin: pin.downcast().expect("pin"),
            time: time.downcast().expect("time"),
        }
    }

    fn fill(&self, item: &ClipSummary, query: &str, now_ms: i64) {
        while let Some(c) = self.tile.first_child() {
            self.tile.remove(&c);
        }
        self.tile.append(&ui::type_tile(item, false));
        match item.kind {
            ContentKind::Image => {
                let title = match item.image.as_ref().map(|m| (m.width, m.height)) {
                    Some((Some(w), Some(h))) => format!("Image {w} × {h}"),
                    _ => "Image".to_string(),
                };
                self.title.set_text(&title);
                self.title.set_xalign(0.0);
            }
            ContentKind::Text => {
                self.title
                    .set_markup(&ui::accent_markup(&item.preview, query));
                self.title.set_xalign(if text::is_rtl(&item.preview) {
                    1.0
                } else {
                    0.0
                });
            }
        }
        self.pin.set_visible(item.pinned);
        self.time
            .set_text(&ui::short_age(now_ms, item.last_used_at));
        let _ = &self.root;
    }
}

impl Details {
    fn new(names: Rc<AppNames>) -> Details {
        let copy = gtk::Button::builder()
            .label("_Copy")
            .use_underline(true)
            .tooltip_text("Copy to the clipboard (Enter)")
            .build();
        copy.add_css_class("suggested-action");
        let edit = gtk::Button::builder()
            .icon_name("document-edit-symbolic")
            .tooltip_text("Edit (Ctrl+E)")
            .build();
        let pin = gtk::ToggleButton::builder()
            .icon_name("view-pin-symbolic")
            .tooltip_text("Pin (Ctrl+P)")
            .build();
        let delete = gtk::Button::builder()
            .icon_name("user-trash-symbolic")
            .tooltip_text("Delete (Delete)")
            .build();

        let stage = Stage::new(names);
        let empty = adw::StatusPage::builder()
            .icon_name("edit-paste-symbolic")
            .title("No item selected")
            .build();
        empty.add_css_class("compact");
        let stack = gtk::Stack::builder()
            .transition_type(gtk::StackTransitionType::Crossfade)
            .build();
        stack.add_named(&empty, Some("empty"));
        stack.add_named(stage.widget(), Some("item"));
        Details {
            stack,
            copy,
            edit,
            pin,
            delete,
            stage,
            current: RefCell::default(),
            syncing: Cell::new(false),
        }
    }

    /// Updates the header from the list data; the body follows in
    /// [`Details::show_clip`] once the full item is loaded.
    fn show_summary(&self, item: Option<ClipSummary>) {
        let has = item.is_some();
        for b in [&self.copy, &self.edit, &self.delete] {
            b.set_sensitive(has);
        }
        self.pin.set_sensitive(has);
        if let Some(i) = &item {
            self.syncing.set(true);
            self.pin.set_active(i.pinned);
            self.syncing.set(false);
            self.pin.set_tooltip_text(Some(if i.pinned {
                "Unpin (Ctrl+P)"
            } else {
                "Pin (Ctrl+P)"
            }));
            let (icon, tip) = match i.kind {
                ContentKind::Text => ("document-edit-symbolic", "Edit (Ctrl+E)"),
                ContentKind::Image => ("view-fullscreen-symbolic", "Preview (Ctrl+Space)"),
            };
            self.edit.set_icon_name(icon);
            self.edit.set_tooltip_text(Some(tip));
        } else {
            self.stack.set_visible_child_name("empty");
        }
        *self.current.borrow_mut() = item;
    }

    fn show_clip(&self, clip: &Clip, now_ms: i64) {
        self.stage.show(clip, now_ms);
        self.stack.set_visible_child_name("item");
    }
}
