//! Quick popup: a launcher-style window. A large search field and filter
//! pills on top, the history list on the left, a live preview "stage" of the
//! selected clip on the right, and a footer with the main menu and key hints.
//!
//! The window title must stay `POPUP_TITLE`: the GNOME bridge recognises the
//! popup by app id + title to center and focus it. The popup never touches
//! the database; it emits [`Command`]s and receives results.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, gio, glib, pango};
use memora_core::{Clip, ClipId, ClipSummary, Filter, Flavor, Query, text};

use crate::stage::{EditResult, Stage};
use crate::ui::{self, AppNames, Command, OnCommand};

pub const POPUP_TITLE: &str = "Memora";
/// Results shown; search itself covers the whole history.
const POPUP_LIMIT: usize = 100;

const FILTERS: [(Filter, &str); 4] = [
    (Filter::All, "All"),
    (Filter::Text, "Text"),
    (Filter::Image, "Images"),
    (Filter::Pinned, "Pinned"),
];

pub struct Popup {
    window: adw::Window,
    toasts: adw::ToastOverlay,
    banner: adw::Banner,
    search: gtk::SearchEntry,
    pills: Vec<gtk::ToggleButton>,
    filter: Cell<Filter>,
    listbox: gtk::ListBox,
    content: gtk::Stack,
    empty_icon: gtk::Image,
    empty_title: gtk::Label,
    empty_body: gtk::Box,
    count: gtk::Label,
    actions: gtk::Button,
    stage: Rc<Stage>,
    listpane: gtk::ScrolledWindow,
    hints_view: gtk::Box,
    hints_edit: gtk::Box,
    /// Edit as soon as this item's full text has loaded into the stage.
    pending_edit: Cell<Option<ClipId>>,
    items: RefCell<Vec<ClipSummary>>,
    now_ms: Cell<i64>,
    /// Query the displayed results belong to.
    shown_query: RefCell<Option<Query>>,
    /// Enter was pressed before results for the typed query arrived.
    pending_enter: Cell<bool>,
    /// Label of the global shortcut, for the first-run hint.
    shortcut: RefCell<String>,
    on_command: OnCommand,
}

impl Popup {
    pub fn new(app: &adw::Application, on_command: impl Fn(Command) + 'static) -> Rc<Self> {
        // ---- header
        let search = gtk::SearchEntry::builder()
            .placeholder_text("Search your clipboard")
            .hexpand(true)
            .search_delay(60)
            .build();
        search.add_css_class("m-search");
        let pill_box = gtk::Box::builder()
            .spacing(2)
            .valign(gtk::Align::Center)
            .build();
        pill_box.add_css_class("m-pills");
        let mut pills: Vec<gtk::ToggleButton> = Vec::new();
        for (i, (_, name)) in FILTERS.iter().enumerate() {
            let pill = gtk::ToggleButton::builder()
                .label(*name)
                .tooltip_text(format!("Alt+{}", i + 1))
                .focusable(false)
                .build();
            pill.add_css_class("m-pill");
            if let Some(first) = pills.first() {
                pill.set_group(Some(first));
            }
            pill_box.append(&pill);
            pills.push(pill);
        }
        pills[0].set_active(true);
        let header = gtk::Box::builder().spacing(10).build();
        header.add_css_class("m-header");
        header.append(&search);
        header.append(&pill_box);

        // ---- body: list | stage
        let listbox = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::Single)
            .build();
        listbox.add_css_class("m-list");
        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .width_request(340)
            .child(&listbox)
            .build();
        scroller.add_css_class("m-listpane");
        let names = Rc::new(AppNames::default());
        let stage = Stage::new(names);
        let split = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        split.append(&scroller);
        split.append(stage.widget());

        let empty_icon = gtk::Image::new();
        empty_icon.set_pixel_size(56);
        let empty_title = gtk::Label::new(None);
        empty_title.add_css_class("m-empty-title");
        let empty_body = gtk::Box::builder()
            .spacing(5)
            .halign(gtk::Align::Center)
            .build();
        let empty = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .valign(gtk::Align::Center)
            .halign(gtk::Align::Center)
            .build();
        empty.append(&empty_icon);
        empty.append(&empty_title);
        empty.append(&empty_body);

        let content = gtk::Stack::builder()
            .transition_type(gtk::StackTransitionType::Crossfade)
            .transition_duration(120)
            .vexpand(true)
            .build();
        content.add_named(&split, Some("split"));
        content.add_named(&empty, Some("empty"));

        // ---- footer: brand menu, count | key hints, actions
        let menu = gio::Menu::new();
        menu.append(Some("Open _History"), Some("app.show-library"));
        menu.append(Some("_Pause Capture"), Some("app.capture-paused"));
        menu.append(Some("_Preferences"), Some("app.preferences"));
        let danger = gio::Menu::new();
        danger.append(Some("_Clear History…"), Some("app.clear-history"));
        menu.append_section(None, &danger);
        let brand_inner = gtk::Box::builder().spacing(7).build();
        brand_inner.append(&ui::logo(16));
        brand_inner.append(&gtk::Label::new(Some("Memora")));
        let brand = gtk::MenuButton::builder()
            .child(&brand_inner)
            .menu_model(&menu)
            .tooltip_text("Main Menu (F10)")
            .primary(true)
            .focusable(false)
            .direction(gtk::ArrowType::Up)
            .build();
        brand.add_css_class("m-brand");
        let count = gtk::Label::new(None);
        count.add_css_class("m-count");
        let spacer = gtk::Box::builder().hexpand(true).build();
        let actions = gtk::Button::builder()
            .child(&ui::key_hint(&["Ctrl", "K"], "Actions"))
            .focusable(false)
            .tooltip_text("All actions for this item")
            .build();
        actions.add_css_class("m-actions");
        let divider = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        divider.add_css_class("m-divider");
        divider.set_valign(gtk::Align::Center);
        let footer = gtk::Box::builder().spacing(12).build();
        footer.add_css_class("m-footer");
        footer.append(&brand);
        footer.append(&count);
        footer.append(&spacer);
        let hints_view = gtk::Box::builder().spacing(12).build();
        hints_view.append(&ui::key_hint(&["↵"], "Copy"));
        hints_view.append(&ui::key_hint(&["→"], "Edit"));
        hints_view.append(&ui::key_hint(&["Ctrl", "P"], "Pin"));
        hints_view.append(&divider);
        hints_view.append(&actions);
        let hints_edit = gtk::Box::builder().spacing(12).visible(false).build();
        hints_edit.append(&ui::key_hint(&["↵"], "Save and copy"));
        hints_edit.append(&ui::key_hint(&["Shift", "↵"], "New line"));
        hints_edit.append(&ui::key_hint(&["Ctrl", "S"], "Save"));
        hints_edit.append(&ui::key_hint(&["Esc"], "Back"));
        footer.append(&hints_view);
        footer.append(&hints_edit);

        let banner = adw::Banner::new("");
        let body = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .build();
        body.append(&banner);
        body.append(&header);
        body.append(&content);
        body.append(&footer);
        let toasts = adw::ToastOverlay::new();
        toasts.set_child(Some(&body));
        let window = adw::Window::builder()
            .application(app)
            .title(POPUP_TITLE)
            .default_width(880)
            .default_height(540)
            // Must stay resizable: libadwaita shows dialogs of a non-resizable
            // window as separate windows instead of inside it.
            .resizable(true)
            .hide_on_close(true)
            .content(&toasts)
            .build();
        ui::style_window(&window, "memora-popup");

        let on_command: OnCommand = Rc::new(on_command);
        ui::install_item_actions(&window, &on_command);
        let popup = Rc::new(Popup {
            window,
            toasts,
            banner,
            search,
            pills,
            filter: Cell::new(Filter::All),
            listbox,
            content,
            empty_icon,
            empty_title,
            empty_body,
            count,
            actions,
            stage,
            listpane: scroller,
            hints_view,
            hints_edit,
            pending_edit: Cell::new(None),
            items: RefCell::default(),
            now_ms: Cell::new(0),
            shown_query: RefCell::default(),
            pending_enter: Cell::new(false),
            shortcut: RefCell::new("Super+Shift+V".into()),
            on_command,
        });
        popup.connect_signals();
        popup.show_empty_state();
        popup
    }

    fn connect_signals(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.search.connect_search_changed(move |_| {
            if let Some(p) = weak.upgrade() {
                p.request();
            }
        });
        for (i, pill) in self.pills.iter().enumerate() {
            let weak = Rc::downgrade(self);
            pill.connect_toggled(move |b| {
                if let (true, Some(p)) = (b.is_active(), weak.upgrade()) {
                    p.filter.set(FILTERS[i].0);
                    p.request();
                }
            });
        }
        let weak = Rc::downgrade(self);
        self.listbox.connect_row_activated(move |_, row| {
            if let Some(p) = weak.upgrade() {
                if let Some(id) = p.id_at(row.index()) {
                    (p.on_command)(Command::Copy(id));
                }
            }
        });
        let weak = Rc::downgrade(self);
        self.listbox.connect_row_selected(move |_, row| {
            let Some(p) = weak.upgrade() else { return };
            if p.stage.is_editing() {
                return;
            }
            match row.and_then(|r| p.id_at(r.index())) {
                Some(id) if p.stage.shown() != Some(id) => (p.on_command)(Command::Details(id)),
                Some(_) => {}
                None => p.stage.clear(),
            }
        });
        let weak = Rc::downgrade(self);
        self.listbox.set_header_func(move |row, before| {
            let Some(p) = weak.upgrade() else { return };
            row.set_header(p.section_header(row, before).as_ref());
        });
        let weak = Rc::downgrade(self);
        self.actions.connect_clicked(move |_| {
            if let Some(p) = weak.upgrade() {
                p.open_actions();
            }
        });

        let weak = Rc::downgrade(self);
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        keys.connect_key_pressed(move |_, key, _, mods| match weak.upgrade() {
            Some(p) => p.on_key(key, mods),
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

    pub fn open(&self) {
        self.stage.cancel_edit();
        self.pending_edit.set(None);
        self.search.set_text("");
        self.pending_enter.set(false);
        self.pills[0].set_active(true);
        self.filter.set(Filter::All);
        // A fresh open always starts at the newest item; only refreshes
        // while open (pin, undo, ...) keep the current selection.
        self.listbox.unselect_all();
        self.request();
        self.window.present();
        self.search.grab_focus();
    }

    pub fn close(&self) {
        self.stage.cancel_edit();
        if let Some(dialog) = self.window.visible_dialog() {
            dialog.force_close();
        }
        self.window.close();
    }

    /// Another window took focus (reported by the bridge, which ignores the
    /// keyboard layout switcher and other Shell popups). Closing avoids a
    /// popup that stays on top without keyboard focus. While editing, or
    /// while a dialog is open, it stays, so no work is lost.
    pub fn on_focus_lost(&self) {
        if self.window.is_visible()
            && self.window.visible_dialog().is_none()
            && !self.stage.is_editing()
        {
            eprintln!("[memora] another window took focus; closing the popup");
            self.window.close();
        }
    }

    pub fn toast(&self, toast: adw::Toast) {
        self.toasts.add_toast(toast);
    }

    pub fn set_notice(&self, notice: Option<&ui::Notice>) {
        ui::apply_notice(&self.banner, notice);
    }

    /// Human-readable global shortcut, shown in the first-run empty state.
    pub fn set_shortcut_label(&self, label: &str) {
        *self.shortcut.borrow_mut() = label.to_string();
        if self.items.borrow().is_empty() {
            self.show_empty_state();
        }
    }

    fn query(&self) -> Query {
        Query {
            text: self.search.text().to_string(),
            filter: self.filter.get(),
            limit: POPUP_LIMIT,
        }
    }

    fn request(&self) {
        (self.on_command)(Command::Search(self.query()));
    }

    /// Re-runs the current search (after the history changed).
    pub fn refresh(&self) {
        if self.is_visible() {
            self.request();
        }
    }

    fn results_current(&self) -> bool {
        let q = self.query();
        self.shown_query
            .borrow()
            .as_ref()
            .is_some_and(|s| s.text == q.text && s.filter == q.filter)
    }

    /// Displays results for `query`. Stale results (the user typed on) are
    /// ignored. The selection is kept on the same item when possible.
    pub fn show_results(self: &Rc<Self>, query: &Query, items: Vec<ClipSummary>, now_ms: i64) {
        let current = self.query();
        if query.text != current.text || query.filter != current.filter {
            return;
        }
        let selected = self.selected_id();
        // Same query as on screen: a refresh (after a pin, an edit, a new
        // copy), so the selection stays on the same item.
        let refresh = self
            .shown_query
            .borrow()
            .as_ref()
            .is_some_and(|q| q.text == query.text && q.filter == query.filter);
        while let Some(row) = self.listbox.row_at_index(0) {
            self.listbox.remove(&row);
        }
        self.now_ms.set(now_ms);
        let keep = selected.and_then(|id| items.iter().position(|i| i.id == id));
        let rows: Vec<gtk::ListBoxRow> = items
            .iter()
            .map(|item| self.make_row(item, &query.text, now_ms))
            .collect();
        // Items first: the header function looks them up as rows are added.
        *self.items.borrow_mut() = items;
        *self.shown_query.borrow_mut() = Some(query.clone());
        for row in &rows {
            self.listbox.append(row);
        }
        let browsing = query.text.trim().is_empty();
        let index = if browsing || refresh || self.pending_enter.get() {
            keep.unwrap_or(0)
        } else {
            0
        };
        // A refresh can show the same item with new details (pin, edit).
        let refresh_stage = self.stage.shown().is_some() && keep == Some(index);
        if let Some(row) = self.listbox.row_at_index(index as i32) {
            self.listbox.select_row(Some(&row));
            self.scroll_to(&row);
            if refresh_stage {
                if let Some(id) = self.id_at(index as i32) {
                    (self.on_command)(Command::Details(id));
                }
            }
        }
        let n = self.items.borrow().len();
        self.count.set_text(&match (browsing, n) {
            (true, 1) => "1 item".to_string(),
            (true, n) => format!("{n} items"),
            (false, 1) => "1 match".to_string(),
            (false, n) => format!("{n} matches"),
        });
        if n == 0 {
            self.show_empty_state();
        } else {
            self.content.set_visible_child_name("split");
        }
        if self.pending_enter.replace(false) {
            if let Some(id) = self.selected_id() {
                (self.on_command)(Command::Copy(id));
            }
        }
    }

    /// Full item for the stage (requested on selection).
    pub fn show_clip(self: &Rc<Self>, clip: Clip, now_ms: i64) {
        if self.selected_id() == Some(clip.id) {
            self.stage.show(&clip, now_ms);
            if self.pending_edit.get() == Some(clip.id) {
                self.pending_edit.set(None);
                self.start_edit();
            }
        }
    }

    /// Edit item `id` in place (from the item menu): selects it first.
    pub fn edit_item(self: &Rc<Self>, id: ClipId) {
        let index = self.items.borrow().iter().position(|i| i.id == id);
        if let Some(row) = index.and_then(|i| self.listbox.row_at_index(i as i32)) {
            self.listbox.select_row(Some(&row));
        }
        self.begin_edit();
    }

    /// Turns the preview into an editor for the selected text item.
    fn begin_edit(self: &Rc<Self>) {
        let Some(item) = self.selected() else { return };
        if item.kind != memora_core::ContentKind::Text {
            self.toast(adw::Toast::new("Images can't be edited"));
            return;
        }
        if self.stage.shown() == Some(item.id) {
            self.start_edit();
        } else {
            // Full text not loaded yet: edit when it arrives.
            self.pending_edit.set(Some(item.id));
            (self.on_command)(Command::Details(item.id));
        }
    }

    fn start_edit(self: &Rc<Self>) {
        let Some(id) = self.stage.shown() else { return };
        let weak = Rc::downgrade(self);
        let started = self.stage.begin_edit(move |result| {
            let Some(p) = weak.upgrade() else { return };
            p.set_edit_chrome(false);
            match result {
                EditResult::Save { text, copy } => {
                    (p.on_command)(Command::SaveEdit(id, text, copy));
                }
                EditResult::Cancel => {}
            }
            p.search.grab_focus();
        });
        if started {
            self.set_edit_chrome(true);
        }
    }

    /// While editing, the list dims and the footer shows the editor's keys.
    fn set_edit_chrome(&self, editing: bool) {
        self.listpane.set_sensitive(!editing);
        if editing {
            self.listpane.add_css_class("m-dimmed");
        } else {
            self.listpane.remove_css_class("m-dimmed");
        }
        self.hints_view.set_visible(!editing);
        self.hints_edit.set_visible(editing);
    }

    fn show_empty_state(&self) {
        while let Some(c) = self.empty_body.first_child() {
            self.empty_body.remove(&c);
        }
        let body_text = |s: &str| {
            let l = gtk::Label::new(Some(s));
            l.add_css_class("m-empty-body");
            l
        };
        let query = self.query();
        if query.text.trim().is_empty() && query.filter == Filter::All {
            self.empty_icon.set_icon_name(Some("edit-paste-symbolic"));
            self.empty_title.set_text("Nothing copied yet");
            self.empty_body
                .append(&body_text("Copy some text or an image, then press"));
            let keys = self.shortcut.borrow().clone();
            for k in keys.split('+') {
                self.empty_body.append(&ui::keycap(k));
            }
        } else if query.text.trim().is_empty() {
            self.empty_icon.set_icon_name(Some("edit-find-symbolic"));
            self.empty_title.set_text(match query.filter {
                Filter::Image => "No images yet",
                Filter::Pinned => "Nothing pinned yet",
                _ => "No text yet",
            });
            self.empty_body.append(&body_text(match query.filter {
                Filter::Pinned => "Pinned items stay until you unpin them. Pin one with",
                _ => "Show everything with",
            }));
            let keys: &[&str] = if query.filter == Filter::Pinned {
                &["Ctrl", "P"]
            } else {
                &["Alt", "1"]
            };
            for k in keys {
                self.empty_body.append(&ui::keycap(k));
            }
        } else {
            self.empty_icon.set_icon_name(Some("edit-find-symbolic"));
            self.empty_title.set_text(&format!(
                "No matches for “{}”",
                text::preview(&query.text, 40)
            ));
            if query.filter == Filter::All {
                self.empty_body
                    .append(&body_text("Try fewer letters, or part of a word"));
            } else {
                self.empty_body
                    .append(&body_text("Try fewer letters, or search all types with"));
                self.empty_body.append(&ui::keycap("Alt"));
                self.empty_body.append(&ui::keycap("1"));
            }
        }
        self.empty_icon.add_css_class("dim-label");
        self.content.set_visible_child_name("empty");
    }

    fn section_header(
        &self,
        row: &gtk::ListBoxRow,
        before: Option<&gtk::ListBoxRow>,
    ) -> Option<gtk::Widget> {
        let browsing = self
            .shown_query
            .borrow()
            .as_ref()
            .is_some_and(|q| q.text.trim().is_empty());
        let items = self.items.borrow();
        let now = self.now_ms.get();
        let label_of = |r: &gtk::ListBoxRow| {
            items
                .get(usize::try_from(r.index()).ok()?)
                .map(|i| ui::section_label(now, i.last_used_at))
        };
        let this = label_of(row)?;
        if !browsing {
            return None;
        }
        if before.and_then(label_of) == Some(this) {
            return None;
        }
        let l = gtk::Label::builder().label(this).xalign(0.0).build();
        l.add_css_class("m-section");
        Some(l.upcast())
    }

    fn id_at(&self, index: i32) -> Option<ClipId> {
        self.items
            .borrow()
            .get(usize::try_from(index).ok()?)
            .map(|i| i.id)
    }

    fn selected(&self) -> Option<ClipSummary> {
        let row = self.listbox.selected_row()?;
        self.items
            .borrow()
            .get(usize::try_from(row.index()).ok()?)
            .cloned()
    }

    fn selected_id(&self) -> Option<ClipId> {
        self.selected().map(|i| i.id)
    }

    fn move_selection(&self, delta: i32) {
        let count = self.items.borrow().len() as i32;
        if count == 0 {
            return;
        }
        let current = self.listbox.selected_row().map_or(-1, |r| r.index());
        let next = (current + delta).clamp(0, count - 1);
        if let Some(row) = self.listbox.row_at_index(next) {
            self.listbox.select_row(Some(&row));
            self.scroll_to(&row);
        }
    }

    fn scroll_to(&self, row: &gtk::ListBoxRow) {
        // Keyboard focus deliberately stays in the search field; just scroll.
        if let (Some(adj), Some(rect)) =
            (self.listbox.adjustment(), row.compute_bounds(&self.listbox))
        {
            // Include the section header above the first row of a section.
            let top = row
                .header()
                .and_then(|h| h.compute_bounds(&self.listbox))
                .map_or(rect.y(), |h| h.y());
            adj.clamp_page(f64::from(top), f64::from(rect.y() + rect.height()));
        }
    }

    fn set_filter_index(&self, i: usize) {
        if let Some(pill) = self.pills.get(i) {
            pill.set_active(true);
        }
    }

    fn open_actions(&self) {
        if let Some(item) = self.selected() {
            ui::popup_item_menu(&self.actions, &item, None);
        }
    }

    fn on_key(self: &Rc<Self>, key: gdk::Key, mods: gdk::ModifierType) -> glib::Propagation {
        // Dialogs (preview, preferences) and the inline editor handle their
        // own keys.
        if self.window.visible_dialog().is_some() || self.stage.is_editing() {
            return glib::Propagation::Proceed;
        }
        let ctrl = mods.contains(gdk::ModifierType::CONTROL_MASK);
        let shift = mods.contains(gdk::ModifierType::SHIFT_MASK);
        let alt = mods.contains(gdk::ModifierType::ALT_MASK);
        let cmd = |c: Command| (self.on_command)(c);
        let on_selected = |f: &dyn Fn(ClipSummary) -> Command| {
            if let Some(item) = self.selected() {
                cmd(f(item));
            }
        };
        let filter_index = FILTERS
            .iter()
            .position(|(f, _)| *f == self.filter.get())
            .unwrap_or(0);
        match key {
            gdk::Key::Escape => self.close(),
            gdk::Key::Down => self.move_selection(1),
            gdk::Key::Up => self.move_selection(-1),
            gdk::Key::Page_Down => self.move_selection(5),
            gdk::Key::Page_Up => self.move_selection(-5),
            gdk::Key::Return | gdk::Key::KP_Enter
                if ctrl && self.selected().is_some_and(|i| i.flavor == Flavor::Link) =>
            {
                on_selected(&|i| Command::OpenLink(i.id))
            }
            gdk::Key::Return | gdk::Key::KP_Enter => {
                if self.results_current() {
                    on_selected(&|i| Command::Copy(i.id));
                } else {
                    // search-changed is debounced: act once results for the
                    // typed query are in, never on a stale list.
                    self.pending_enter.set(true);
                    self.request();
                }
            }
            gdk::Key::Tab => self.set_filter_index((filter_index + 1) % FILTERS.len()),
            gdk::Key::ISO_Left_Tab => {
                self.set_filter_index((filter_index + FILTERS.len() - 1) % FILTERS.len())
            }
            gdk::Key::_1 if alt => self.set_filter_index(0),
            gdk::Key::_2 if alt => self.set_filter_index(1),
            gdk::Key::_3 if alt => self.set_filter_index(2),
            gdk::Key::_4 if alt => self.set_filter_index(3),
            gdk::Key::f if ctrl => {
                self.search.grab_focus();
                self.search.select_region(0, -1);
            }
            gdk::Key::e if ctrl => self.begin_edit(),
            gdk::Key::Right | gdk::Key::KP_Right if !ctrl && !shift && !alt => {
                // → edits once the caret is at the end of the search text
                // (until then it moves the caret, as usual).
                let len = self.search.text().chars().count() as i32;
                if self.search.position() < len {
                    return glib::Propagation::Proceed;
                }
                self.begin_edit();
            }
            gdk::Key::p if ctrl => on_selected(&|i| Command::SetPinned(i.id, !i.pinned)),
            gdk::Key::z if ctrl => cmd(Command::Undo),
            gdk::Key::space if ctrl => on_selected(&|i| Command::Preview(i.id)),
            gdk::Key::comma if ctrl => cmd(Command::Preferences),
            gdk::Key::h if ctrl => cmd(Command::ShowLibrary),
            gdk::Key::k if ctrl => self.open_actions(),
            gdk::Key::Menu => {
                if let (Some(item), Some(row)) = (self.selected(), self.listbox.selected_row()) {
                    let at = ui::bounds_in(&row, &self.listbox);
                    ui::popup_item_menu(&self.listbox, &item, at);
                }
            }
            gdk::Key::Delete | gdk::Key::KP_Delete => {
                // Plain Delete edits the search text unless the caret is at
                // its end; Shift+Delete always deletes the item.
                let at_end = self.search.position() >= self.search.text().chars().count() as i32;
                if !(shift || at_end) {
                    return glib::Propagation::Proceed;
                }
                on_selected(&|i| Command::Delete(i.id));
            }
            _ => return glib::Propagation::Proceed,
        }
        glib::Propagation::Stop
    }

    fn make_row(self: &Rc<Self>, item: &ClipSummary, query: &str, now_ms: i64) -> gtk::ListBoxRow {
        let row_box = gtk::Box::builder().spacing(11).build();
        row_box.append(&ui::type_tile(item, false));
        let title = gtk::Label::builder()
            .hexpand(true)
            .xalign(0.0)
            .ellipsize(pango::EllipsizeMode::End)
            .single_line_mode(true)
            .build();
        title.add_css_class("m-row-title");
        match item.kind {
            memora_core::ContentKind::Image => title.set_text(&image_title(item)),
            memora_core::ContentKind::Text => {
                title.set_markup(&ui::accent_markup(&item.preview, query));
                if text::is_rtl(&item.preview) {
                    title.set_xalign(1.0);
                }
            }
        }
        row_box.append(&title);
        if item.pinned {
            let pin = gtk::Image::from_icon_name("view-pin-symbolic");
            pin.add_css_class("m-pin");
            pin.set_tooltip_text(Some("Pinned"));
            pin.update_property(&[gtk::accessible::Property::Label("Pinned")]);
            row_box.append(&pin);
        }
        let time = gtk::Label::new(Some(&ui::short_age(now_ms, item.last_used_at)));
        time.add_css_class("m-time");
        row_box.append(&time);

        let row = gtk::ListBoxRow::builder().child(&row_box).build();
        let (summary, weak_row, weak) = (item.clone(), row.downgrade(), Rc::downgrade(self));
        ui::add_context_click(
            &row,
            &self.listbox,
            move || Some(summary.clone()),
            move || {
                if let (Some(p), Some(r)) = (weak.upgrade(), weak_row.upgrade()) {
                    p.listbox.select_row(Some(&r));
                }
            },
        );
        row
    }
}

/// "Image 1920 × 1080" (the tile already says it is an image).
fn image_title(item: &ClipSummary) -> String {
    match item.image.as_ref().map(|m| (m.width, m.height)) {
        Some((Some(w), Some(h))) => format!("Image {w} × {h}"),
        _ => "Image".to_string(),
    }
}
