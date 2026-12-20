//! Pieces shared by the quick popup and the history library: the command
//! type they send to the application, item presentation, and the item menu.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};
use memora_core::{ClipId, ClipSummary, ContentKind, Flavor, Query, flavor, highlight, text};

/// Which window a command came from; results, toasts and dialogs go back there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Surface {
    Popup,
    Library,
}

/// Requests from a window to the application. The windows never touch the
/// database themselves.
#[derive(Debug, Clone)]
pub enum Command {
    Search(Query),
    /// Full item for the library's details pane.
    Details(ClipId),
    Copy(ClipId),
    /// Edit in place (from the item menu); the window opens its editor.
    Edit(ClipId),
    /// Save edited text; `true` also copies it.
    SaveEdit(ClipId, String, bool),
    SetPinned(ClipId, bool),
    Delete(ClipId),
    Undo,
    Preview(ClipId),
    /// Open a copied link in the default browser.
    OpenLink(ClipId),
    Preferences,
    ShowLibrary,
}

pub type OnCommand = Rc<dyn Fn(Command)>;

/// Application names and icons by app id, looked up once from installed
/// desktop files.
#[derive(Default)]
pub struct AppNames(RefCell<HashMap<String, (String, Option<gio::Icon>)>>);

impl AppNames {
    fn lookup(&self, app_id: &str) -> (String, Option<gio::Icon>) {
        self.0
            .borrow_mut()
            .entry(app_id.to_string())
            .or_insert_with(
                || match gio_unix::DesktopAppInfo::new(&format!("{app_id}.desktop")) {
                    Some(info) => (info.name().to_string(), info.icon()),
                    None => (
                        app_id.rsplit('.').next().unwrap_or(app_id).to_string(),
                        None,
                    ),
                },
            )
            .clone()
    }

    pub fn get(&self, app_id: &str) -> String {
        if app_id.is_empty() {
            return String::new();
        }
        self.lookup(app_id).0
    }

    pub fn icon(&self, app_id: &str) -> Option<gio::Icon> {
        if app_id.is_empty() {
            return None;
        }
        self.lookup(app_id).1
    }
}

// ---- item menu (right click, Menu key) ---------------------------

/// Installs the `item.*` actions on `widget`. Each takes the item id.
pub fn install_item_actions(widget: &impl IsA<gtk::Widget>, on_command: &OnCommand) {
    let group = gio::SimpleActionGroup::new();
    let add = |name: &str, make: fn(ClipId) -> Command| {
        let action = gio::SimpleAction::new(name, Some(glib::VariantTy::INT64));
        let on_command = on_command.clone();
        action.connect_activate(move |_, param| {
            if let Some(id) = param.and_then(|p| p.get::<i64>()) {
                on_command(make(id));
            }
        });
        group.add_action(&action);
    };
    add("copy", Command::Copy);
    add("edit", Command::Edit);
    add("preview", Command::Preview);
    add("open-link", Command::OpenLink);
    add("pin", |id| Command::SetPinned(id, true));
    add("unpin", |id| Command::SetPinned(id, false));
    add("delete", Command::Delete);
    widget.insert_action_group("item", Some(&group));
}

pub fn item_menu(item: &ClipSummary) -> gio::Menu {
    let menu = gio::Menu::new();
    let entry = |m: &gio::Menu, label: &str, action: &str| {
        let it = gio::MenuItem::new(Some(label), None);
        it.set_action_and_target_value(Some(action), Some(&item.id.to_variant()));
        m.append_item(&it);
    };
    entry(&menu, "_Copy", "item.copy");
    if item.flavor == memora_core::Flavor::Link {
        entry(&menu, "_Open Link", "item.open-link");
    }
    match item.kind {
        ContentKind::Text => entry(&menu, "_Edit…", "item.edit"),
        ContentKind::Image => entry(&menu, "_Preview…", "item.preview"),
    }
    if item.pinned {
        entry(&menu, "_Unpin", "item.unpin");
    } else {
        entry(&menu, "_Pin", "item.pin");
    }
    let danger = gio::Menu::new();
    entry(&danger, "_Delete", "item.delete");
    menu.append_section(None, &danger);
    menu
}

/// Pops up the item menu on `host` (a list), pointing at `at` in its
/// coordinates: the click position, or the item's row for the keyboard.
pub fn popup_item_menu(
    host: &impl IsA<gtk::Widget>,
    item: &ClipSummary,
    at: Option<gtk::graphene::Rect>,
) {
    let popover = gtk::PopoverMenu::from_model(Some(&item_menu(item)));
    popover.set_parent(host);
    popover.set_has_arrow(false);
    if let Some(r) = at {
        popover.set_pointing_to(Some(&gtk::gdk::Rectangle::new(
            r.x() as i32,
            r.y() as i32,
            (r.width() as i32).max(1),
            (r.height() as i32).max(1),
        )));
    }
    popover.connect_closed(|p| {
        // Unparent after the activated action has run.
        let p = p.clone();
        glib::idle_add_local_once(move || p.unparent());
    });
    popover.popup();
}

/// Bounds of `widget` in `host` coordinates (for pointing a menu at a row).
pub fn bounds_in(
    widget: &impl IsA<gtk::Widget>,
    host: &impl IsA<gtk::Widget>,
) -> Option<gtk::graphene::Rect> {
    widget.compute_bounds(host)
}

/// Right click on `row` → item menu (parented to `host`, an ancestor list)
/// for whatever `item()` returns at that moment.
pub fn add_context_click(
    row: &impl IsA<gtk::Widget>,
    host: &impl IsA<gtk::Widget>,
    item: impl Fn() -> Option<ClipSummary> + 'static,
    on_open: impl Fn() + 'static,
) {
    let item: Rc<dyn Fn() -> Option<ClipSummary>> = Rc::new(item);
    let item_for_link = item.clone();
    let click = gtk::GestureClick::builder().button(3).build();
    let (row_w, host_w) = (row.as_ref().clone(), host.as_ref().clone());
    click.connect_pressed(move |gesture, _, x, y| {
        let Some(item) = item() else { return };
        gesture.set_state(gtk::EventSequenceState::Claimed);
        on_open();
        let point = row_w
            .compute_point(&host_w, &gtk::graphene::Point::new(x as f32, y as f32))
            .map(|p| gtk::graphene::Rect::new(p.x(), p.y(), 1.0, 1.0));
        popup_item_menu(&host_w, &item, point);
    });
    row.add_controller(click);
    add_link_click(row, item_for_link);
}

/// Ctrl+click on a link item opens it in the browser (through the
/// `item.open-link` action, found up the widget tree).
fn add_link_click(row: &impl IsA<gtk::Widget>, item: Rc<dyn Fn() -> Option<ClipSummary>>) {
    let click = gtk::GestureClick::builder().button(1).build();
    let row_w = row.as_ref().clone();
    click.connect_pressed(move |gesture, _, _, _| {
        let ctrl = gesture
            .current_event_state()
            .contains(gtk::gdk::ModifierType::CONTROL_MASK);
        let Some(item) = item().filter(|i| ctrl && i.flavor == memora_core::Flavor::Link) else {
            return;
        };
        // Claimed: the list neither selects nor copies the row.
        gesture.set_state(gtk::EventSequenceState::Claimed);
        let _ = row_w.activate_action("item.open-link", Some(&item.id.to_variant()));
    });
    row.add_controller(click);
}

// ---- status banner ---------------------------------------------------------

/// A persistent problem or state shown as a banner at the top of a window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub title: String,
    /// Button label and the application action it triggers, if any.
    pub button: Option<(&'static str, &'static str)>,
}

pub fn apply_notice(banner: &adw::Banner, notice: Option<&Notice>) {
    match notice {
        Some(n) => {
            banner.set_title(&n.title);
            banner.set_button_label(n.button.map(|b| b.0));
            banner.set_action_name(n.button.map(|b| b.1));
            banner.set_revealed(true);
        }
        None => banner.set_revealed(false),
    }
}

/// "Shift+Super+V" for `["<Super><Shift>v"]`.
pub fn shortcut_label(accels: &[String]) -> String {
    accels
        .first()
        .and_then(gtk::accelerator_parse)
        .map(|(key, mods)| gtk::accelerator_get_label(key, mods).to_string())
        .unwrap_or_else(|| "Not set".into())
}

#[cfg(test)]
mod tests {
    use super::markup_with;

    #[test]
    fn markup_highlights_and_escapes() {
        let m = |p, q| markup_with(p, q, "<b>", "</b>");
        assert_eq!(
            m("a <b> & Hello", "hello"),
            "a &lt;b&gt; &amp; <b>Hello</b>"
        );
        assert_eq!(m("سلام دنیا", "دنیا"), "سلام <b>دنیا</b>");
        assert_eq!(m("plain", ""), "plain");
    }
}

// ---- Memora look ------------------------------------------------------------

/// Loads the app stylesheet once for the display.
pub fn load_css() {
    let provider = gtk::CssProvider::new();
    provider.load_from_string(include_str!("style.css"));
    if let Some(display) = gtk::gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
}

/// Marks `window` as a Memora surface and keeps its `m-dark` class in step
/// with the app's light/dark style.
pub fn style_window(window: &impl IsA<gtk::Widget>, class: &str) {
    let window = window.as_ref().clone();
    window.add_css_class("memora");
    window.add_css_class(class);
    let manager = adw::StyleManager::default();
    let apply = {
        let window = window.clone();
        move |m: &adw::StyleManager| {
            if m.is_dark() {
                window.add_css_class("m-dark");
            } else {
                window.remove_css_class("m-dark");
            }
        }
    };
    apply(&manager);
    manager.connect_dark_notify(apply);
}

pub fn is_dark() -> bool {
    adw::StyleManager::default().is_dark()
}

/// Pango markup with query matches in bold accent colour.
pub fn accent_markup(preview: &str, query: &str) -> String {
    let color = if is_dark() { "#C4BAFF" } else { "#5B45E8" };
    let open = format!("<span foreground=\"{color}\" weight=\"bold\">");
    markup_with(preview, query, &open, "</span>")
}

/// Escapes `preview` for Pango, wrapping query matches in `open`/`close`.
fn markup_with(preview: &str, query: &str, open: &str, close: &str) -> String {
    let mut out = String::with_capacity(preview.len() + 32);
    let mut last = 0;
    for r in highlight::match_ranges(preview, query) {
        out.push_str(&glib::markup_escape_text(&preview[last..r.start]));
        out.push_str(open);
        out.push_str(&glib::markup_escape_text(&preview[r.clone()]));
        out.push_str(close);
        last = r.end;
    }
    out.push_str(&glib::markup_escape_text(&preview[last..]));
    out
}

/// CSS class suffix and glyph for a type tile.
fn tile_style(flavor: Flavor, rtl: bool) -> (&'static str, &'static str) {
    match flavor {
        Flavor::Text if rtl => ("text", "اب"),
        Flavor::Text => ("text", "Aa"),
        Flavor::Link => ("link", "://"),
        Flavor::Email => ("email", "@"),
        Flavor::Path => ("path", "~/"),
        Flavor::Code => ("code", "{ }"),
        Flavor::Color => ("text", ""),
        Flavor::Image => ("image", ""),
    }
}

/// The small square that says what an item is: a glyph on a tinted tile,
/// the colour itself for colours, or the thumbnail for images.
pub fn type_tile(item: &ClipSummary, big: bool) -> gtk::Widget {
    let size = if big { 64 } else { 28 };
    if item.flavor == Flavor::Color {
        if let Some(c) = flavor::parse_color(&item.preview) {
            return swatch(c, size, size, if big { 18.0 } else { 8.0 }).upcast();
        }
    }
    if item.flavor == Flavor::Image {
        let thumb = item.image.as_ref().and_then(|m| m.thumbnail.as_ref());
        if let Some(texture) = thumb.and_then(|p| square_thumbnail(p)) {
            let image = gtk::Image::from_paintable(Some(&texture));
            image.set_pixel_size(size);
            image.set_overflow(gtk::Overflow::Hidden);
            image.set_valign(gtk::Align::Center);
            image.add_css_class("m-thumb");
            if big {
                image.add_css_class("big");
            }
            return image.upcast();
        }
    }
    let rtl = item.flavor == Flavor::Text && text::is_rtl(&item.preview);
    glyph_tile(item.flavor, rtl, big)
}

thread_local! {
    static THUMBS: RefCell<HashMap<std::path::PathBuf, gtk::gdk::Texture>> =
        RefCell::new(HashMap::new());
}

/// Centre-cropped square of a thumbnail (128 px, so it stays sharp on
/// HiDPI), cached because rows are rebuilt on every keystroke.
fn square_thumbnail(path: &std::path::Path) -> Option<gtk::gdk::Texture> {
    if let Some(t) = THUMBS.with(|c| c.borrow().get(path).cloned()) {
        return Some(t);
    }
    let pb = gtk::gdk_pixbuf::Pixbuf::from_file(path).ok()?;
    let (w, h) = (pb.width(), pb.height());
    let side = w.min(h).max(1);
    let square = pb.new_subpixbuf((w - side) / 2, (h - side) / 2, side, side);
    let px = side.min(128);
    let scaled = square.scale_simple(px, px, gtk::gdk_pixbuf::InterpType::Bilinear)?;
    let texture = gtk::gdk::Texture::for_pixbuf(&scaled);
    THUMBS.with(|c| {
        let mut c = c.borrow_mut();
        if c.len() > 400 {
            c.clear();
        }
        c.insert(path.to_path_buf(), texture.clone());
    });
    Some(texture)
}

pub fn glyph_tile(flavor: Flavor, rtl: bool, big: bool) -> gtk::Widget {
    let (class, glyph) = tile_style(flavor, rtl);
    let tile: gtk::Widget = if flavor == Flavor::Image {
        let icon = gtk::Image::from_icon_name("image-x-generic-symbolic");
        icon.set_pixel_size(if big { 28 } else { 14 });
        icon.upcast()
    } else {
        gtk::Label::new(Some(glyph)).upcast()
    };
    tile.add_css_class("m-tile");
    tile.add_css_class(&format!("m-tile-{class}"));
    if rtl {
        tile.add_css_class("m-tile-rtl");
    }
    if big {
        tile.add_css_class("big");
    }
    tile.set_valign(gtk::Align::Center);
    tile.set_halign(gtk::Align::Start);
    tile
}

fn rounded_rect(cr: &gtk::cairo::Context, w: f64, h: f64, r: f64) {
    use std::f64::consts::PI;
    cr.new_sub_path();
    cr.arc(w - r, r, r, -PI / 2.0, 0.0);
    cr.arc(w - r, h - r, r, 0.0, PI / 2.0);
    cr.arc(r, h - r, r, PI / 2.0, PI);
    cr.arc(r, r, r, PI, 1.5 * PI);
    cr.close_path();
}

/// A rounded colour swatch (with a checkerboard under translucent colours).
pub fn swatch(rgba: [u8; 4], width: i32, height: i32, radius: f64) -> gtk::DrawingArea {
    let area = gtk::DrawingArea::builder()
        .content_width(width)
        .content_height(height)
        .valign(gtk::Align::Center)
        .build();
    area.set_draw_func(move |_, cr, w, h| {
        let (w, h) = (f64::from(w), f64::from(h));
        rounded_rect(cr, w, h, radius.min(w / 2.0).min(h / 2.0));
        cr.clip();
        if rgba[3] < 255 {
            let cell = 8.0;
            for yi in 0..=(h / cell) as i32 {
                for xi in 0..=(w / cell) as i32 {
                    let light = (xi + yi) % 2 == 0;
                    let v = if light { 0.92 } else { 0.78 };
                    cr.set_source_rgb(v, v, v);
                    cr.rectangle(f64::from(xi) * cell, f64::from(yi) * cell, cell, cell);
                    let _ = cr.fill();
                }
            }
        }
        cr.set_source_rgba(
            f64::from(rgba[0]) / 255.0,
            f64::from(rgba[1]) / 255.0,
            f64::from(rgba[2]) / 255.0,
            f64::from(rgba[3]) / 255.0,
        );
        let _ = cr.paint();
        // Hairline so white and near-background colours keep an edge.
        rounded_rect(cr, w, h, radius.min(w / 2.0).min(h / 2.0));
        cr.set_source_rgba(0.5, 0.5, 0.5, 0.25);
        cr.set_line_width(2.0);
        let _ = cr.stroke();
    });
    area.add_css_class("m-swatch");
    area
}

/// Memora's mark: two stacked, offset cards in an iris→rose gradient.
pub fn logo(size: i32) -> gtk::DrawingArea {
    let area = gtk::DrawingArea::builder()
        .content_width(size)
        .content_height(size)
        .valign(gtk::Align::Center)
        .build();
    area.set_draw_func(|_, cr, w, h| {
        let s = f64::from(w.min(h));
        let card = s * 0.68;
        let r = s * 0.18;
        let dark = is_dark();
        let (a, b) = if dark {
            ((0.64, 0.59, 1.0), (1.0, 0.56, 0.75))
        } else {
            ((0.42, 0.33, 0.94), (0.89, 0.35, 0.60))
        };
        // Back card.
        cr.save().ok();
        cr.translate(s - card, 0.0);
        rounded_rect(cr, card, card, r);
        cr.set_source_rgba(a.0, a.1, a.2, 0.40);
        let _ = cr.fill();
        cr.restore().ok();
        // Front card with gradient.
        cr.save().ok();
        cr.translate(0.0, s - card);
        rounded_rect(cr, card, card, r);
        let g = gtk::cairo::LinearGradient::new(0.0, 0.0, card, card);
        g.add_color_stop_rgb(0.0, a.0, a.1, a.2);
        g.add_color_stop_rgb(1.0, b.0, b.1, b.2);
        let _ = cr.set_source(&g);
        let _ = cr.fill();
        cr.restore().ok();
        let _ = h;
    });
    area
}

/// A keyboard key cap ("Ctrl", "K", "↵").
pub fn keycap(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.add_css_class("m-key");
    label
}

/// Key caps followed by what they do: [Ctrl][E] Edit.
pub fn key_hint(keys: &[&str], what: &str) -> gtk::Box {
    let b = gtk::Box::builder()
        .spacing(4)
        .valign(gtk::Align::Center)
        .build();
    for k in keys {
        b.append(&keycap(k));
    }
    let label = gtk::Label::new(Some(what));
    label.add_css_class("m-hint");
    label.set_margin_start(2);
    b.append(&label);
    b
}

fn local(ms: i64) -> Option<glib::DateTime> {
    glib::DateTime::from_unix_local(ms.div_euclid(1000)).ok()
}

/// Whole local calendar days between `then` and `now`.
fn days_between(now_ms: i64, then_ms: i64) -> Option<i64> {
    let (now, then) = (local(now_ms)?, local(then_ms)?);
    let day = |d: &glib::DateTime| {
        glib::DateTime::from_local(d.year(), d.month(), d.day_of_month(), 0, 0, 0.0).ok()
    };
    let span = day(&now)?.difference(&day(&then)?);
    Some(span.as_days())
}

/// List section for browsing: "Today", "Yesterday", "Last 7 days", "Older".
pub fn section_label(now_ms: i64, then_ms: i64) -> &'static str {
    match days_between(now_ms, then_ms).unwrap_or(0) {
        ..=0 => "Today",
        1 => "Yesterday",
        2..=6 => "Last 7 days",
        _ => "Older",
    }
}

/// Compact age for list rows: "now", "4m", "3h", "Mon", "12 Nov".
pub fn short_age(now_ms: i64, then_ms: i64) -> String {
    let secs = (now_ms - then_ms).max(0) / 1000;
    match secs {
        0..60 => "now".into(),
        60..3_600 => format!("{}m", secs / 60),
        _ if days_between(now_ms, then_ms).unwrap_or(0) == 0 => format!("{}h", secs / 3_600),
        _ => {
            let days = days_between(now_ms, then_ms).unwrap_or(0);
            let fmt = if days < 7 { "%a" } else { "%e %b" };
            local(then_ms)
                .and_then(|d| d.format(fmt).ok())
                .map(|s| s.trim().to_string())
                .unwrap_or_default()
        }
    }
}

/// "Today at 14:02", "Yesterday at 09:10", "Mon 12 Nov at 08:00".
pub fn when_label(now_ms: i64, then_ms: i64) -> String {
    let Some(then) = local(then_ms) else {
        return String::new();
    };
    let time = then
        .format("%H:%M")
        .map(|s| s.to_string())
        .unwrap_or_default();
    let day = match days_between(now_ms, then_ms).unwrap_or(0) {
        ..=0 => "Today".to_string(),
        1 => "Yesterday".to_string(),
        _ => {
            let same_year = local(now_ms).is_some_and(|n| n.year() == then.year());
            let fmt = if same_year { "%a %e %b" } else { "%e %b %Y" };
            then.format(fmt)
                .map(|s| s.to_string().replace("  ", " "))
                .unwrap_or_default()
        }
    };
    format!("{day} at {time}")
}
