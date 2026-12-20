//! The preview "stage": shows the selected clip as itself (a colour as a
//! swatch, a link as a card, code with line numbers, an image large) above a
//! short list of facts about it. Shared by the popup and the library.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use gtk::{gdk, gio, glib, pango};
use memora_core::{Clip, ClipId, ContentKind, Flavor, flavor, text};

use crate::ui::{self, AppNames};

/// Text shown in the stage is capped; editing (→) shows everything.
const TEXT_CHARS: usize = 3000;
const CODE_LINES: usize = 200;
const CODE_LINE_CHARS: usize = 400;
/// Lines longer than this are not wrapped while editing: GTK takes over a
/// minute to wrap a single 200 KB line.
const LONG_LINE_CHARS: usize = 5_000;

/// How an inline edit ended.
pub enum EditResult {
    /// Save the text; `copy` also puts it on the clipboard.
    Save {
        text: String,
        copy: bool,
    },
    Cancel,
}

struct Editing {
    on_done: Rc<dyn Fn(EditResult)>,
    /// Page to return to on cancel.
    previous: String,
}

pub struct Stage {
    stack: gtk::Stack,
    serial: Rc<Cell<u64>>,
    shown: Cell<Option<ClipId>>,
    /// The clip on display (full text), for editing.
    clip: RefCell<Option<Clip>>,
    editing: RefCell<Option<Editing>>,
    names: Rc<AppNames>,
}

impl Stage {
    pub fn new(names: Rc<AppNames>) -> Rc<Self> {
        let stack = gtk::Stack::builder()
            .transition_type(gtk::StackTransitionType::Crossfade)
            .transition_duration(110)
            .hexpand(true)
            .vexpand(true)
            .build();
        stack.add_css_class("m-stage");
        stack.add_named(&gtk::Box::new(gtk::Orientation::Vertical, 0), Some("blank"));
        Rc::new(Stage {
            stack,
            serial: Rc::new(Cell::new(0)),
            shown: Cell::new(None),
            clip: RefCell::default(),
            editing: RefCell::default(),
            names,
        })
    }

    pub fn widget(&self) -> &gtk::Stack {
        &self.stack
    }

    pub fn shown(&self) -> Option<ClipId> {
        self.shown.get()
    }

    pub fn clear(&self) {
        if self.is_editing() {
            return;
        }
        self.shown.set(None);
        *self.clip.borrow_mut() = None;
        self.stack.set_visible_child_name("blank");
        drop_pages_except(&self.stack, "blank", "blank");
    }

    pub fn is_editing(&self) -> bool {
        self.editing.borrow().is_some()
    }

    /// Shows `clip`. The previous page crossfades out and is then dropped.
    /// Ignored while editing: refreshes must not throw away typed text.
    pub fn show(&self, clip: &Clip, now_ms: i64) {
        if self.is_editing() {
            return;
        }
        *self.clip.borrow_mut() = Some(clip.clone());
        let n = self.serial.get() + 1;
        self.serial.set(n);
        let name = format!("p{n}");
        let page = self.page(clip, now_ms);
        self.stack.add_named(&page, Some(&name));
        // Same item re-shown (after an edit or pin): no fade.
        let same = self.shown.get() == Some(clip.id);
        if same {
            self.stack
                .set_transition_type(gtk::StackTransitionType::None);
        }
        self.stack.set_visible_child_name(&name);
        self.stack
            .set_transition_type(gtk::StackTransitionType::Crossfade);
        self.shown.set(Some(clip.id));
        // After the fade, drop pages that are no longer visible. (Not "all
        // but this one": a newer page may already be showing.)
        let stack = self.stack.downgrade();
        let serial = self.serial.clone();
        glib::timeout_add_local_once(Duration::from_millis(250), move || {
            if let Some(stack) = stack.upgrade() {
                if let Some(visible) = stack.visible_child_name() {
                    // Keep the newest preview too: an edit may be on top.
                    drop_pages_except(&stack, &visible, &format!("p{}", serial.get()));
                }
            }
        });
    }

    /// Turns the preview into an editor for the clip on display. Returns
    /// false for images (or when nothing is shown). `on_done` runs once.
    pub fn begin_edit(self: &Rc<Self>, on_done: impl Fn(EditResult) + 'static) -> bool {
        if self.is_editing() {
            return true;
        }
        let Some(clip) = self.clip.borrow().clone() else {
            return false;
        };
        let Some(text) = clip.text.filter(|_| clip.kind == ContentKind::Text) else {
            return false;
        };
        let code = flavor::classify(&text) == Flavor::Code;
        let rtl = text::is_rtl(&text);

        let view = gtk::TextView::builder()
            .wrap_mode(gtk::WrapMode::WordChar)
            .top_margin(14)
            .bottom_margin(14)
            .left_margin(16)
            .right_margin(16)
            .pixels_inside_wrap(2)
            .accepts_tab(true)
            .build();
        view.add_css_class("m-edit-view");
        if code {
            view.add_css_class("code");
            view.set_monospace(true);
        }
        if rtl {
            view.add_css_class("rtl");
        }
        view.update_property(&[gtk::accessible::Property::Label("Edit item text")]);
        let longest = text.lines().map(|l| l.chars().count()).max().unwrap_or(0);
        if longest > LONG_LINE_CHARS {
            view.set_wrap_mode(gtk::WrapMode::None);
        }
        let buffer = view.buffer();
        buffer.set_text(&text);
        buffer.place_cursor(&buffer.end_iter());

        let dot = gtk::Box::builder().valign(gtk::Align::Center).build();
        dot.add_css_class("m-edit-dot");
        let title = gtk::Label::new(Some("Editing"));
        title.add_css_class("m-edit-title");
        let count = gtk::Label::builder().hexpand(true).xalign(1.0).build();
        count.add_css_class("m-edit-count");
        let update_count = {
            let count = count.clone();
            move |b: &gtk::TextBuffer| {
                let chars = b.char_count().max(0) as usize;
                let lines = b.line_count().max(1) as usize;
                count.set_text(&format!(
                    "{} character{} · {} line{}",
                    group_digits(chars),
                    if chars == 1 { "" } else { "s" },
                    group_digits(lines),
                    if lines == 1 { "" } else { "s" },
                ));
            }
        };
        update_count(&buffer);
        buffer.connect_changed(update_count);
        let bar = gtk::Box::builder().spacing(8).build();
        bar.append(&dot);
        bar.append(&title);
        bar.append(&count);

        let scroller = gtk::ScrolledWindow::builder()
            .child(&view)
            .hexpand(true)
            .vexpand(true)
            .build();
        let sheet = gtk::Box::builder().vexpand(true).build();
        sheet.add_css_class("m-edit-sheet");
        sheet.set_overflow(gtk::Overflow::Hidden);
        sheet.append(&scroller);

        let page = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .build();
        page.add_css_class("m-stage-page");
        page.append(&bar);
        page.append(&sheet);

        let previous = self
            .stack
            .visible_child_name()
            .map(|n| n.to_string())
            .unwrap_or_else(|| "blank".into());
        if let Some(old) = self.stack.child_by_name("edit") {
            self.stack.remove(&old);
        }
        self.stack.add_named(&page, Some("edit"));
        *self.editing.borrow_mut() = Some(Editing {
            on_done: Rc::new(on_done),
            previous,
        });
        self.stack.set_visible_child_name("edit");

        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        let v = view.clone();
        keys.connect_key_pressed(move |_, key, _, mods| {
            let Some(stage) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            let ctrl = mods.contains(gdk::ModifierType::CONTROL_MASK);
            let shift = mods.contains(gdk::ModifierType::SHIFT_MASK);
            let text = || {
                let b = v.buffer();
                b.text(&b.start_iter(), &b.end_iter(), false).to_string()
            };
            match key {
                gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::ISO_Enter if !shift => {
                    stage.finish(EditResult::Save {
                        text: text(),
                        copy: true,
                    });
                }
                gdk::Key::s if ctrl => {
                    stage.finish(EditResult::Save {
                        text: text(),
                        copy: false,
                    });
                }
                gdk::Key::Escape => stage.finish(EditResult::Cancel),
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
        view.add_controller(keys);
        view.grab_focus();
        true
    }

    /// Ends an edit in progress without saving (no-op when not editing).
    pub fn cancel_edit(&self) {
        self.finish(EditResult::Cancel);
    }

    fn finish(&self, result: EditResult) {
        let Some(editing) = self.editing.borrow_mut().take() else {
            return;
        };
        match &result {
            EditResult::Cancel => {
                let back = if self.stack.child_by_name(&editing.previous).is_some() {
                    editing.previous.as_str()
                } else {
                    "blank"
                };
                self.stack.set_visible_child_name(back);
            }
            // Back to the preview at once, showing the new text; the saved
            // item from the database replaces it moments later (no fade).
            EditResult::Save { text, .. } => {
                let edited = self.clip.borrow().clone().map(|mut clip| {
                    clip.text = Some(text.clone());
                    clip
                });
                let now_ms = glib::real_time() / 1000;
                match edited {
                    Some(mut clip) => {
                        clip.updated_at = now_ms;
                        self.show(&clip, now_ms);
                    }
                    None => self.stack.set_visible_child_name("blank"),
                }
            }
        }
        (editing.on_done)(result);
    }

    fn page(&self, clip: &Clip, now_ms: i64) -> gtk::Widget {
        let text = clip.text.as_deref().unwrap_or("");
        let flavor = match clip.kind {
            ContentKind::Image => Flavor::Image,
            ContentKind::Text => flavor::classify(text),
        };
        let page = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(16)
            .build();
        page.add_css_class("m-stage-page");
        let hero = match flavor {
            Flavor::Image => image_hero(clip),
            Flavor::Color => color_hero(text),
            Flavor::Link => link_hero(clip.id, text),
            Flavor::Email => email_hero(text),
            Flavor::Path => path_hero(text),
            Flavor::Code => code_hero(text),
            Flavor::Text => text_hero(text),
        };
        hero.set_vexpand(true);
        page.append(&hero);
        page.append(&self.facts(clip, flavor, text, now_ms));
        page.upcast()
    }

    fn facts(&self, clip: &Clip, flavor: Flavor, text: &str, now_ms: i64) -> gtk::Grid {
        let grid = gtk::Grid::builder()
            .row_spacing(7)
            .column_spacing(14)
            .build();
        grid.add_css_class("m-meta");
        let mut row = 0;
        let mut add = |key: &str, value: gtk::Widget| {
            let k = gtk::Label::builder().label(key).xalign(0.0).build();
            k.add_css_class("m-meta-key");
            grid.attach(&k, 0, row, 1, 1);
            grid.attach(&value, 1, row, 1, 1);
            row += 1;
        };
        let value = |s: &str| -> gtk::Widget {
            let v = gtk::Label::builder()
                .label(s)
                .xalign(0.0)
                .hexpand(true)
                .ellipsize(pango::EllipsizeMode::End)
                .build();
            v.add_css_class("m-meta-value");
            v.upcast()
        };

        let content = match &clip.image {
            Some(meta) => {
                let format = meta
                    .mime_type
                    .strip_prefix("image/")
                    .unwrap_or(&meta.mime_type)
                    .trim_start_matches("x-")
                    .trim_start_matches("vnd.microsoft.")
                    .trim_end_matches("+xml")
                    .replace("icon", "ico")
                    .to_uppercase();
                match (meta.width, meta.height) {
                    (Some(w), Some(h)) => format!(
                        "{format} image, {w} × {h}, {}",
                        text::format_size(meta.file_size)
                    ),
                    _ => format!("{format} image, {}", text::format_size(meta.file_size)),
                }
            }
            None => {
                let chars = text.chars().count();
                let lines = text.lines().count().max(1);
                let chars = match chars {
                    1 => "1 character".to_string(),
                    n => format!("{} characters", group_digits(n)),
                };
                match (flavor, lines) {
                    (Flavor::Text, 1) | (Flavor::Code, 1) => format!("{}, {chars}", flavor.label()),
                    (Flavor::Text, n) | (Flavor::Code, n) => {
                        format!("{}, {chars}, {} lines", flavor.label(), group_digits(n))
                    }
                    _ => flavor.label().to_string(),
                }
            }
        };
        add("Content", value(&content));

        let app = self.names.get(&clip.source_app);
        if !app.is_empty() {
            let b = gtk::Box::builder().spacing(6).hexpand(true).build();
            if let Some(icon) = self.names.icon(&clip.source_app) {
                let img = gtk::Image::from_gicon(&icon);
                img.set_pixel_size(16);
                b.append(&img);
            }
            let l = value(&app);
            b.append(&l);
            add("From", b.upcast());
        }
        add("Copied", value(&ui::when_label(now_ms, clip.created_at)));
        if clip.updated_at > clip.created_at + 1000 {
            add("Edited", value(&ui::when_label(now_ms, clip.updated_at)));
        }
        if clip.last_used_at > clip.created_at + 1000 {
            add(
                "Last used",
                value(&ui::when_label(now_ms, clip.last_used_at)),
            );
        }
        if clip.pinned {
            let b = gtk::Box::builder().spacing(6).hexpand(true).build();
            let pin = gtk::Image::from_icon_name("view-pin-symbolic");
            pin.add_css_class("m-pin");
            b.append(&pin);
            b.append(&value("Kept until you unpin it"));
            add("Pinned", b.upcast());
        }
        grid
    }
}

fn drop_pages_except(stack: &gtk::Stack, keep: &str, newest: &str) {
    let editing = stack.visible_child_name().as_deref() == Some("edit");
    let mut child = stack.first_child();
    while let Some(c) = child {
        child = c.next_sibling();
        let name = stack.page(&c).name();
        let name = name.as_deref().unwrap_or("");
        let keep_it = name == keep
            || name == "blank"
            || (name == newest && editing)
            || (name == "edit" && editing);
        if !keep_it {
            stack.remove(&c);
        }
    }
}

fn group_digits(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn truncate(text: &str, max: usize) -> String {
    let mut out: String = text.chars().take(max).collect();
    if out.len() < text.len() {
        out.push_str(" …");
    }
    out
}

fn scroller(child: &impl IsA<gtk::Widget>, horizontal: bool) -> gtk::ScrolledWindow {
    gtk::ScrolledWindow::builder()
        .hscrollbar_policy(if horizontal {
            gtk::PolicyType::Automatic
        } else {
            gtk::PolicyType::Never
        })
        .vexpand(true)
        .child(child)
        .build()
}

fn centered(children: &[&gtk::Widget]) -> gtk::Widget {
    let b = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(10)
        .valign(gtk::Align::Center)
        .build();
    for c in children {
        b.append(*c);
    }
    b.upcast()
}

fn label(text: &str, class: &str) -> gtk::Label {
    let l = gtk::Label::builder()
        .label(text)
        .xalign(0.0)
        .wrap(true)
        .wrap_mode(pango::WrapMode::WordChar)
        .selectable(false)
        .build();
    l.add_css_class(class);
    l
}

fn text_hero(text: &str) -> gtk::Widget {
    let rtl = text::is_rtl(text);
    let l = label(&truncate(text.trim(), TEXT_CHARS), "m-hero-text");
    l.set_yalign(0.0);
    l.set_valign(gtk::Align::Start);
    if rtl {
        l.add_css_class("rtl");
        l.set_xalign(1.0);
        l.set_justify(gtk::Justification::Right);
    }
    scroller(&l, false).upcast()
}

fn code_hero(text: &str) -> gtk::Widget {
    let lines: Vec<String> = text
        .trim_end()
        .lines()
        .take(CODE_LINES)
        .map(|l| truncate(&l.replace('\t', "    "), CODE_LINE_CHARS))
        .collect();
    let total = text.trim_end().lines().count();
    let mut body = lines.join("\n");
    if total > CODE_LINES {
        body.push_str(&format!("\n… {} more lines", total - CODE_LINES));
    }
    let numbers: String = (1..=lines.len())
        .map(|n| n.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    let gutter = gtk::Label::builder()
        .label(numbers)
        .xalign(1.0)
        .yalign(0.0)
        .valign(gtk::Align::Start)
        .build();
    gutter.add_css_class("m-code-gutter");
    let code = gtk::Label::builder()
        .use_markup(true)
        .label(code_markup(&body))
        .xalign(0.0)
        .yalign(0.0)
        .valign(gtk::Align::Start)
        .build();
    code.add_css_class("m-code-text");
    let b = gtk::Box::builder().valign(gtk::Align::Start).build();
    b.append(&gutter);
    b.append(&code);
    // The sheet hugs short snippets and scrolls long ones.
    let frame = gtk::Box::builder().valign(gtk::Align::Start).build();
    frame.add_css_class("m-code");
    frame.set_overflow(gtk::Overflow::Hidden);
    let s = scroller(&b, true);
    s.set_hexpand(true);
    s.set_vexpand(false);
    s.set_propagate_natural_height(true);
    frame.append(&s);
    let holder = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .vexpand(true)
        .build();
    holder.append(&frame);
    holder.upcast()
}

const KEYWORDS: &[&str] = &[
    "def",
    "return",
    "fn",
    "let",
    "mut",
    "const",
    "var",
    "if",
    "else",
    "elif",
    "for",
    "while",
    "in",
    "import",
    "from",
    "class",
    "function",
    "async",
    "await",
    "pub",
    "use",
    "impl",
    "struct",
    "enum",
    "match",
    "true",
    "false",
    "None",
    "null",
    "nil",
    "self",
    "this",
    "new",
    "try",
    "except",
    "catch",
    "finally",
    "with",
    "as",
    "export",
    "package",
    "func",
    "type",
    "interface",
    "public",
    "private",
    "static",
    "void",
    "int",
    "SELECT",
    "FROM",
    "WHERE",
    "INSERT",
    "INTO",
    "UPDATE",
    "SET",
    "DELETE",
    "CREATE",
    "TABLE",
    "AND",
    "OR",
    "NOT",
    "JOIN",
    "ORDER",
    "BY",
    "LIMIT",
    "sudo",
];

/// Light syntax colouring for the code sheet: commands, flags, strings,
/// keywords, numbers and comments. A tokenizer, not a parser; it only has
/// to look right for snippets.
fn code_markup(code: &str) -> String {
    let dark = ui::is_dark();
    let pick = |d: &'static str, l: &'static str| if dark { d } else { l };
    let (kw, string, number, comment, command, flag) = (
        pick("#C79BFF", "#8A3FD8"),
        pick("#8FD9A8", "#1C8A52"),
        pick("#FFB65C", "#B5650D"),
        pick("#6E6A80", "#9A96A8"),
        pick("#6CB2FF", "#2F6FDB"),
        pick("#FF9EC4", "#C23C7E"),
    );
    let span = |out: &mut String, color: &str, text: &str| {
        out.push_str(&format!(
            "<span foreground=\"{color}\">{}</span>",
            glib::markup_escape_text(text)
        ));
    };
    let mut out = String::with_capacity(code.len() * 2);
    for (li, line) in code.split('\n').enumerate() {
        if li > 0 {
            out.push('\n');
        }
        let chars: Vec<char> = line.chars().collect();
        let mut i = 0;
        let mut first_word = true;
        while i < chars.len() {
            let c = chars[i];
            let rest: String = chars[i..].iter().collect();
            if (c == '#' && (i == 0 || chars[i - 1].is_whitespace()))
                || rest.starts_with("//")
                || rest.starts_with("--") && first_word
            {
                span(&mut out, comment, &rest);
                break;
            }
            if c == '"' || c == '\'' || c == '`' {
                let mut j = i + 1;
                while j < chars.len() && chars[j] != c {
                    if chars[j] == '\\' {
                        j += 1;
                    }
                    j += 1;
                }
                let end = (j + 1).min(chars.len());
                span(&mut out, string, &chars[i..end].iter().collect::<String>());
                i = end;
                first_word = false;
                continue;
            }
            if c.is_alphanumeric()
                || c == '_'
                || (c == '-'
                    && i + 1 < chars.len()
                    && (chars[i + 1] == '-' || chars[i + 1].is_alphanumeric())
                    && (i == 0 || chars[i - 1].is_whitespace()))
            {
                let mut j = i + 1;
                while j < chars.len() && (chars[j].is_alphanumeric() || "_-.".contains(chars[j])) {
                    j += 1;
                }
                let word: String = chars[i..j].iter().collect();
                let color = if word.starts_with('-') {
                    Some(flag)
                } else if word.chars().all(|ch| ch.is_ascii_digit() || ch == '.') {
                    Some(number)
                } else if KEYWORDS.contains(&word.as_str()) {
                    Some(kw)
                } else if j < chars.len()
                    && (chars[j] == '(' || (first_word && li == 0 && chars[j] == ' '))
                {
                    // A call, or the command at the start of a snippet.
                    Some(command)
                } else {
                    None
                };
                match color {
                    Some(col) => span(&mut out, col, &word),
                    None => out.push_str(&glib::markup_escape_text(&word)),
                }
                i = j;
                first_word = false;
                continue;
            }
            if !c.is_whitespace() {
                first_word = false;
            }
            out.push_str(&glib::markup_escape_text(&c.to_string()));
            i += 1;
        }
    }
    out
}

fn link_hero(id: memora_core::ClipId, text: &str) -> gtk::Widget {
    let t = text.trim();
    let without_scheme = t.split_once("://").map_or(t, |(_, r)| r);
    let host = match without_scheme.find(['/', '?', '#']) {
        Some(i) => &without_scheme[..i],
        None => without_scheme,
    };
    let host = host.strip_prefix("www.").unwrap_or(host);
    let tile = ui::glyph_tile(Flavor::Link, false, true);
    let title = label(host, "m-hero-title");
    let full = label(&truncate(t, 600), "m-hero-sub");
    full.add_css_class("m-hero-link");
    // Click the link to open it in the browser (the `item.open-link`
    // action of the popup or library window this preview is in).
    if memora_core::flavor::link_url(t).is_some() {
        full.add_css_class("m-clickable");
        full.set_cursor_from_name(Some("pointer"));
        let click = gtk::GestureClick::builder().button(1).build();
        click.connect_released(move |gesture, _, _, _| {
            gesture.set_state(gtk::EventSequenceState::Claimed);
            // After the click is fully handled: opening closes the popup,
            // which must not happen in the middle of its pointer events.
            if let Some(w) = gesture.widget() {
                glib::idle_add_local_once(move || {
                    let _ = w.activate_action("item.open-link", Some(&id.to_variant()));
                });
            }
        });
        full.add_controller(click);
    }
    centered(&[&tile, title.upcast_ref(), full.upcast_ref()])
}

fn email_hero(text: &str) -> gtk::Widget {
    let t = text.trim().trim_start_matches("mailto:");
    let (user, domain) = t.split_once('@').unwrap_or((t, ""));
    let tile = ui::glyph_tile(Flavor::Email, false, true);
    let title = label(user, "m-hero-title");
    let sub = label(&format!("@{domain}"), "m-hero-sub");
    centered(&[&tile, title.upcast_ref(), sub.upcast_ref()])
}

fn path_hero(text: &str) -> gtk::Widget {
    let t = text.trim().trim_end_matches('/');
    let (dir, name) = match t.rfind('/') {
        Some(i) => (&t[..=i], &t[i + 1..]),
        None => ("", t),
    };
    let tile = ui::glyph_tile(Flavor::Path, false, true);
    let title = label(if name.is_empty() { t } else { name }, "m-hero-title");
    let sub = label(dir, "m-hero-sub");
    centered(&[&tile, title.upcast_ref(), sub.upcast_ref()])
}

fn color_hero(text: &str) -> gtk::Widget {
    let Some(c) = flavor::parse_color(text) else {
        return text_hero(text);
    };
    let sw = ui::swatch(c, 320, 170, 18.0);
    sw.set_hexpand(true);
    sw.set_valign(gtk::Align::Fill);
    sw.set_vexpand(true);
    let (hex, rgb, hsl) = flavor::color_formats(c);
    let grid = gtk::Grid::builder()
        .row_spacing(6)
        .column_spacing(14)
        .build();
    for (i, (k, v)) in [("HEX", hex), ("RGB", rgb), ("HSL", hsl)]
        .into_iter()
        .enumerate()
    {
        let kl = gtk::Label::builder().label(k).xalign(0.0).build();
        kl.add_css_class("m-color-key");
        let vl = gtk::Label::builder()
            .label(v)
            .xalign(0.0)
            .selectable(true)
            .build();
        vl.add_css_class("m-color-value");
        grid.attach(&kl, 0, i as i32, 1, 1);
        grid.attach(&vl, 1, i as i32, 1, 1);
    }
    let b = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(16)
        .build();
    b.append(&sw);
    b.append(&grid);
    b.upcast()
}

fn image_hero(clip: &Clip) -> gtk::Widget {
    let picture = gtk::Picture::builder()
        .content_fit(gtk::ContentFit::ScaleDown)
        .can_shrink(true)
        .hexpand(true)
        .vexpand(true)
        .build();
    let frame = gtk::Box::builder().vexpand(true).build();
    frame.add_css_class("m-image-frame");
    frame.append(&picture);
    let Some(meta) = clip.image.as_ref() else {
        return frame.upcast();
    };
    // Show the thumbnail at once, then the full image decoded off the UI
    // thread (a large screenshot takes tens of milliseconds to decode).
    if let Some(thumb) = &meta.thumbnail {
        picture.set_filename(Some(thumb));
    }
    let path = meta.path.clone();
    let weak = picture.downgrade();
    glib::spawn_future_local(async move {
        let loaded = gio::spawn_blocking(move || gdk::Texture::from_filename(&path).ok()).await;
        if let (Ok(Some(texture)), Some(picture)) = (loaded, weak.upgrade()) {
            picture.set_paintable(Some(&texture));
        }
    });
    frame.upcast()
}
