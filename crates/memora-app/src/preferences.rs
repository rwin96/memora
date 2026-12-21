//! Preferences.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, glib};
use memora_core::Theme;
use memora_core::store::{MAX_CAPACITY, MIN_CAPACITY};

use crate::app::{Memora, UpdateState, with};
use crate::autostart;
use crate::ui;
use crate::update;

const DEFAULT_SHORTCUT: &str = "<Super><Shift>v";

/// Opens Preferences over `parent` (the popup or the library).
pub fn open(m: &Rc<Memora>, parent: &adw::Window) {
    let settings = m.settings();
    let dialog = adw::PreferencesDialog::builder()
        .title("Preferences")
        .build();
    let page = adw::PreferencesPage::new();
    dialog.add(&page);

    // -- General
    let general = adw::PreferencesGroup::builder().title("General").build();
    let shortcut_row = adw::ActionRow::builder().title("Open Memora").build();
    let change = gtk::Button::builder()
        .label("Change…")
        .valign(gtk::Align::Center)
        .build();
    shortcut_row.add_suffix(&change);
    shortcut_row.set_activatable_widget(Some(&change));
    match m.bridge().filter(|b| b.version() >= 2) {
        // i3/X11: the window manager owns the binding.
        _ if m.is_x11() => {
            shortcut_row.set_subtitle(&format!(
                "{} · change it in ~/.config/i3/memora.conf",
                ui::shortcut_label(&[crate::x11::SHORTCUT.to_string()])
            ));
            change.set_sensitive(false);
        }
        Some(bridge) => {
            shortcut_row.set_subtitle(&ui::shortcut_label(&bridge.capabilities().shortcut))
        }
        None => {
            shortcut_row
                .set_subtitle("Changing it needs the updated Memora bridge: log out and back in");
            change.set_sensitive(false);
        }
    }
    let (weak, d, row) = (Rc::downgrade(m), dialog.clone(), shortcut_row.clone());
    change.connect_clicked(move |_| with(&weak, |m| record_shortcut(&m, &d, &row)));
    general.add(&shortcut_row);

    let autostart_row = adw::SwitchRow::builder()
        .title("Start at login")
        .active(autostart::is_enabled())
        .build();
    let d = dialog.clone();
    autostart_row.connect_active_notify(move |row| {
        if let Err(e) = autostart::set_enabled(row.is_active()) {
            eprintln!("[memora] autostart: {e}");
            d.add_toast(adw::Toast::new("Could not change the login setting"));
            row.set_active(autostart::is_enabled());
        }
    });
    general.add(&autostart_row);

    let paste_row = adw::SwitchRow::builder()
        .title("Paste after choosing")
        .subtitle(
            "Choosing an item in the popup or the top-bar menu also pastes it into the \
             window you came from (Ctrl+V; Ctrl+Shift+V in terminals)",
        )
        .active(settings.paste_on_copy)
        .build();
    if m.bridge()
        .is_some_and(|b| b.is_available() && b.version() < 4)
    {
        paste_row.set_subtitle("Log out and back in to update the Memora extension first");
        paste_row.set_sensitive(false);
    }
    let weak = Rc::downgrade(m);
    paste_row.connect_active_notify(move |row| {
        let on = row.is_active();
        with(&weak, |m| m.update_settings(|s| s.paste_on_copy = on));
    });
    general.add(&paste_row);

    // GNOME only: the bridge draws the icon (i3/X11 has no such panel).
    if !m.is_x11() {
        let indicator_row = adw::SwitchRow::builder()
            .title("Show icon in the top bar")
            .subtitle("Click it for your recent copies")
            .active(settings.show_indicator)
            .build();
        if m.bridge()
            .is_some_and(|b| b.is_available() && b.version() < 4)
        {
            indicator_row.set_subtitle("Log out and back in to update the Memora extension first");
            indicator_row.set_sensitive(false);
        }
        let weak = Rc::downgrade(m);
        indicator_row.connect_active_notify(move |row| {
            let on = row.is_active();
            with(&weak, |m| m.update_settings(|s| s.show_indicator = on));
        });
        general.add(&indicator_row);
    }

    page.add(&general);

    // -- Appearance
    let appearance = adw::PreferencesGroup::builder().title("Appearance").build();
    let themes = [Theme::System, Theme::Light, Theme::Dark];
    let theme_row = adw::ComboRow::builder()
        .title("Light or dark")
        .model(&gtk::StringList::new(&["Follow System", "Light", "Dark"]))
        .selected(
            themes
                .iter()
                .position(|t| *t == settings.theme)
                .unwrap_or(0) as u32,
        )
        .build();
    let weak = Rc::downgrade(m);
    theme_row.connect_selected_notify(move |row| {
        let theme = themes
            .get(row.selected() as usize)
            .copied()
            .unwrap_or_default();
        with(&weak, |m| m.update_settings(|s| s.theme = theme));
    });
    appearance.add(&theme_row);
    appearance.add(&palette_picker(m, &settings.palette));
    page.add(&appearance);

    // -- History
    let history = adw::PreferencesGroup::builder().title("History").build();
    let capacity_row = adw::SpinRow::builder()
        .title("Maximum items")
        .subtitle("When full, the oldest unpinned items are removed. Pinned items are never removed automatically.")
        .adjustment(&gtk::Adjustment::new(
            f64::from(MAX_CAPACITY),
            f64::from(MIN_CAPACITY),
            f64::from(MAX_CAPACITY),
            100.0,
            500.0,
            0.0,
        ))
        .numeric(true)
        .build();
    let usage_row = adw::ActionRow::builder()
        .title("Stored items")
        .subtitle("…")
        .build();
    history.add(&capacity_row);
    history.add(&usage_row);
    let clear_row = adw::ActionRow::builder().title("Clear history").build();
    let clear = gtk::Button::builder()
        .label("Clear…")
        .valign(gtk::Align::Center)
        .build();
    clear.add_css_class("destructive-action");
    clear_row.add_suffix(&clear);
    let (weak, d) = (Rc::downgrade(m), dialog.clone());
    clear.connect_clicked(move |_| {
        d.close();
        with(&weak, |m| m.confirm_clear());
    });
    history.add(&clear_row);
    page.add(&history);

    // Load usage, then apply capacity changes (debounced: arrow keys step by 100).
    let this = m.clone();
    glib::spawn_future_local(async move {
        let Some((counts, capacity)) = this.counts_and_capacity().await else {
            return;
        };
        usage_row.set_subtitle(&format!(
            "{} items · {} pinned",
            counts.total, counts.pinned
        ));
        capacity_row.set_value(f64::from(capacity));
        let pending: Rc<RefCell<Option<glib::SourceId>>> = Rc::default();
        let weak = Rc::downgrade(&this);
        capacity_row.connect_value_notify(move |row| {
            if let Some(id) = pending.borrow_mut().take() {
                id.remove();
            }
            let value = row.value() as u32;
            let (weak, pending_inner) = (weak.clone(), pending.clone());
            *pending.borrow_mut() = Some(glib::timeout_add_local_once(
                std::time::Duration::from_millis(700),
                move || {
                    pending_inner.borrow_mut().take();
                    with(&weak, |m| m.set_capacity(value));
                },
            ));
        });
    });

    // -- Privacy
    let privacy = adw::PreferencesGroup::builder()
        .title("Privacy")
        .description("Your clipboard history stays on this computer and is never sent anywhere.")
        .build();
    let pause_row = adw::SwitchRow::builder()
        .title("Pause capture")
        .active(!settings.capture_enabled)
        .build();
    let weak = Rc::downgrade(m);
    pause_row.connect_active_notify(move |row| {
        let paused = row.is_active();
        with(&weak, |m| {
            m.update_settings(|s| s.capture_enabled = !paused)
        });
    });
    privacy.add(&pause_row);
    let secrets_row = adw::SwitchRow::builder()
        .title("Skip passwords and keys")
        .subtitle(
            "Best effort: recognizes password-manager copies and common key and token formats",
        )
        .active(settings.skip_secrets)
        .build();
    let weak = Rc::downgrade(m);
    secrets_row.connect_active_notify(move |row| {
        let skip = row.is_active();
        with(&weak, |m| m.update_settings(|s| s.skip_secrets = skip));
    });
    privacy.add(&secrets_row);
    page.add(&privacy);
    page.add(&updates_group(m));

    // -- Excluded apps
    let excluded = adw::PreferencesGroup::builder()
        .title("Excluded Apps")
        .description("Copies made in these apps are never saved.")
        .build();
    let add_row = adw::EntryRow::builder()
        .title("Add app ID, e.g. org.keepassxc.KeePassXC")
        .show_apply_button(true)
        .build();
    for app_id in &settings.excluded_apps {
        excluded.add(&excluded_app_row(m, &excluded, app_id));
    }
    excluded.add(&add_row);
    let (weak, group) = (Rc::downgrade(m), excluded.clone());
    add_row.connect_apply(move |entry| {
        let app_id = entry.text().trim().trim_end_matches(".desktop").to_string();
        if app_id.is_empty() {
            return;
        }
        with(&weak, |m| {
            if m.settings().is_excluded(&app_id) {
                return;
            }
            m.update_settings(|s| s.excluded_apps.push(app_id.clone()));
            group.remove(entry);
            group.add(&excluded_app_row(&m, &group, &app_id));
            group.add(entry);
        });
        entry.set_text("");
    });
    page.add(&excluded);

    dialog.present(Some(parent));
}

fn excluded_app_row(m: &Rc<Memora>, group: &adw::PreferencesGroup, app_id: &str) -> adw::ActionRow {
    let name =
        gio_unix::DesktopAppInfo::new(&format!("{app_id}.desktop")).map(|i| i.name().to_string());
    let row = adw::ActionRow::builder()
        .title(name.as_deref().unwrap_or(app_id))
        .build();
    if name.is_some() {
        row.set_subtitle(app_id);
    }
    let remove = gtk::Button::builder()
        .icon_name("user-trash-symbolic")
        .valign(gtk::Align::Center)
        .tooltip_text("Remove")
        .build();
    remove.add_css_class("flat");
    row.add_suffix(&remove);
    let (weak, group, r, id) = (
        Rc::downgrade(m),
        group.clone(),
        row.clone(),
        app_id.to_string(),
    );
    remove.connect_clicked(move |_| {
        with(&weak, |m| {
            m.update_settings(|s| s.excluded_apps.retain(|a| !a.eq_ignore_ascii_case(&id)))
        });
        group.remove(&r);
    });
    row
}

fn is_modifier(key: gdk::Key) -> bool {
    use gdk::Key;
    matches!(
        key,
        Key::Shift_L
            | Key::Shift_R
            | Key::Control_L
            | Key::Control_R
            | Key::Alt_L
            | Key::Alt_R
            | Key::Super_L
            | Key::Super_R
            | Key::Meta_L
            | Key::Meta_R
            | Key::Hyper_L
            | Key::Hyper_R
            | Key::ISO_Level3_Shift
            | Key::Caps_Lock
            | Key::Num_Lock
    )
}

/// Records a new global shortcut. Our current binding is suspended while
/// recording so pressing it reaches this dialog instead of the Shell.
fn record_shortcut(m: &Rc<Memora>, parent: &adw::PreferencesDialog, row: &adw::ActionRow) {
    let Some(bridge) = m.bridge().filter(|b| b.version() >= 2) else {
        return;
    };
    bridge.suspend_shortcut(true);

    let status = adw::StatusPage::builder()
        .icon_name("preferences-desktop-keyboard-shortcuts-symbolic")
        .title("Press the new shortcut")
        .description("Esc cancels · Backspace restores Super+Shift+V")
        .build();
    status.add_css_class("compact");
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&adw::HeaderBar::new());
    toolbar.set_content(Some(&status));
    let dialog = adw::Dialog::builder()
        .title("Shortcut")
        .content_width(420)
        .content_height(300)
        .child(&toolbar)
        .build();

    let b = bridge.clone();
    dialog.connect_closed(move |_| b.suspend_shortcut(false));

    let apply = {
        let (dialog, status, row, bridge, weak) = (
            dialog.clone(),
            status.clone(),
            row.clone(),
            bridge.clone(),
            Rc::downgrade(m),
        );
        Rc::new(move |accel: String| {
            let (dialog, status, row, b2, weak) = (
                dialog.clone(),
                status.clone(),
                row.clone(),
                bridge.clone(),
                weak.clone(),
            );
            let label = ui::shortcut_label(std::slice::from_ref(&accel));
            bridge.set_shortcut(
                std::slice::from_ref(&accel),
                false,
                Box::new(move |res| match res {
                    Ok((true, _)) => {
                        row.set_subtitle(&label);
                        // Also updates the popup's shortcut hint.
                        b2.refresh_capabilities(move || with(&weak, |m| m.on_bridge_status()));
                        dialog.close();
                    }
                    Ok((false, conflicts)) if conflicts.iter().any(|c| c == "invalid") => {
                        status.set_description(Some("That shortcut can't be used. Try another."));
                    }
                    Ok((false, conflicts)) => status.set_description(Some(&format!(
                        "Already used by GNOME ({}). Try another.",
                        conflicts
                            .iter()
                            .map(|c| c.rsplit(':').next().unwrap_or(c))
                            .collect::<Vec<_>>()
                            .join(", ")
                    ))),
                    Err(e) => status
                        .set_description(Some(&format!("Could not change it: {}", e.message()))),
                }),
            );
        })
    };
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let d = dialog.clone();
    keys.connect_key_pressed(move |_, key, _, state| {
        let mods = state & gtk::accelerator_get_default_mod_mask();
        match key {
            gdk::Key::Escape if mods.is_empty() => {
                d.close();
            }
            gdk::Key::BackSpace if mods.is_empty() => apply(DEFAULT_SHORTCUT.to_string()),
            k if is_modifier(k) => return glib::Propagation::Proceed,
            k => {
                let needs = gdk::ModifierType::CONTROL_MASK
                    | gdk::ModifierType::ALT_MASK
                    | gdk::ModifierType::SUPER_MASK;
                if !mods.intersects(needs) {
                    return glib::Propagation::Stop; // a bare key would break typing everywhere
                }
                apply(gtk::accelerator_name(k.to_lower(), mods).to_string());
            }
        }
        glib::Propagation::Stop
    });
    dialog.add_controller(keys);
    dialog.present(Some(parent));
}

/// "Updates": the automatic check, the installed version and what's new.
fn updates_group(m: &Rc<Memora>) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder()
        .title("Updates")
        .description(
            "Once a day, while this window is open, Memora asks GitHub for the latest \
             release. Nothing about you or your clipboard is sent.",
        )
        .build();
    let auto = adw::SwitchRow::builder()
        .title("Check for updates")
        .active(m.settings().check_updates)
        .build();
    let weak = Rc::downgrade(m);
    auto.connect_active_notify(move |row| {
        let on = row.is_active();
        with(&weak, |m| {
            m.update_settings(|s| s.check_updates = on);
            if on {
                m.check_updates(false);
            }
        });
    });
    group.add(&auto);

    let row = adw::ActionRow::builder()
        .title(format!("Memora {}", update::CURRENT))
        .build();
    let button = gtk::Button::builder().valign(gtk::Align::Center).build();
    row.add_suffix(&button);
    group.add(&row);

    let refresh = {
        let (row, button, weak) = (row.downgrade(), button.downgrade(), Rc::downgrade(m));
        move || -> bool {
            let (Some(row), Some(button), Some(m)) =
                (row.upgrade(), button.upgrade(), weak.upgrade())
            else {
                return false; // dialog closed: stop listening
            };
            let source = update::install_kind() == update::Kind::Source;
            let (subtitle, label, action, sensitive, suggested) = match m.update_state() {
                UpdateState::Unknown => (
                    "Not checked yet".to_string(),
                    "Check Now",
                    "app.check-updates",
                    true,
                    false,
                ),
                UpdateState::Checking => (
                    "Checking…".into(),
                    "Check Now",
                    "app.check-updates",
                    false,
                    false,
                ),
                UpdateState::UpToDate => (
                    "You have the latest version".into(),
                    "Check Now",
                    "app.check-updates",
                    true,
                    false,
                ),
                UpdateState::Available(r) if source => (
                    format!(
                        "Memora {} is available. This copy was built from source: update it with git",
                        r.version
                    ),
                    "Download Page",
                    "app.install-update",
                    true,
                    true,
                ),
                UpdateState::Available(r) => (
                    format!("Memora {} is available", r.version),
                    "Update",
                    "app.install-update",
                    true,
                    true,
                ),
                UpdateState::Busy(what) => (what, "Update", "app.install-update", false, true),
                UpdateState::Failed(e) => (e, "Check Again", "app.check-updates", true, false),
            };
            row.set_subtitle(&glib::markup_escape_text(&subtitle));
            button.set_label(label);
            button.set_action_name(Some(action));
            button.set_sensitive(sensitive);
            if suggested {
                button.add_css_class("suggested-action");
            } else {
                button.remove_css_class("suggested-action");
            }
            true
        }
    };
    refresh();
    m.on_update_change(refresh);
    group
}

/// A grid of colour palettes; choosing one restyles Memora at once.
fn palette_picker(m: &Rc<Memora>, current: &str) -> gtk::FlowBox {
    let flow = gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .homogeneous(true)
        .min_children_per_line(3)
        .max_children_per_line(5)
        .row_spacing(6)
        .column_spacing(6)
        .margin_top(12)
        .build();
    let current = crate::theme::find(current).id;
    let mut group: Option<gtk::ToggleButton> = None;
    for p in crate::theme::PALETTES {
        let dot = gtk::Box::builder()
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .build();
        dot.add_css_class("m-swatch-dot");
        let swatch = gtk::Box::builder().halign(gtk::Align::Center).build();
        swatch.add_css_class("m-swatch-preview");
        swatch.add_css_class(&format!("m-swatch-{}", p.id));
        swatch.append(&dot);
        dot.set_hexpand(true);
        let label = gtk::Label::new(Some(p.name));
        label.add_css_class("caption");
        let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
        content.append(&swatch);
        content.append(&label);
        let button = gtk::ToggleButton::builder()
            .child(&content)
            .tooltip_text(format!("{} palette", p.name))
            .active(p.id == current)
            .build();
        button.add_css_class("flat");
        button.add_css_class("m-palette");
        button.update_property(&[gtk::accessible::Property::Label(p.name)]);
        if let Some(first) = &group {
            button.set_group(Some(first));
        } else {
            group = Some(button.clone());
        }
        let (weak, id) = (Rc::downgrade(m), p.id);
        button.connect_toggled(move |b| {
            if b.is_active() {
                with(&weak, |m| m.update_settings(|s| s.palette = id.to_string()));
            }
        });
        flow.append(&button);
    }
    flow
}
