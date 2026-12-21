//! User settings persisted in the store's `settings` table.
//! History capacity is owned by [`Store`] because it drives retention.

use crate::store::{Result, Store};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

impl Theme {
    pub fn as_str(self) -> &'static str {
        match self {
            Theme::System => "system",
            Theme::Light => "light",
            Theme::Dark => "dark",
        }
    }

    fn parse(s: &str) -> Theme {
        match s {
            "light" => Theme::Light,
            "dark" => Theme::Dark,
            _ => Theme::System,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// Manual pause/resume of capture.
    pub capture_enabled: bool,
    /// Do not store text that looks like a credential.
    pub skip_secrets: bool,
    /// App IDs whose copies are never captured.
    pub excluded_apps: Vec<String>,
    pub theme: Theme,
    /// Colour palette id (the app knows the list; unknown ids fall back).
    pub palette: String,
    /// Look for a newer release on GitHub (at most daily, only while the
    /// Memora window is open). The only network access Memora makes.
    pub check_updates: bool,
    /// GNOME: a Memora icon in the top bar with a menu of recent copies.
    pub show_indicator: bool,
    /// After choosing an item in the popup or the top-bar menu, paste it
    /// into the window the user came from (Ctrl+V; Ctrl+Shift+V in
    /// terminals). Off by default.
    pub paste_on_copy: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            capture_enabled: true,
            skip_secrets: true,
            excluded_apps: Vec::new(),
            theme: Theme::System,
            palette: "violet".into(),
            check_updates: true,
            show_indicator: true,
            paste_on_copy: false,
        }
    }
}

impl Settings {
    pub fn load(store: &Store) -> Result<Settings> {
        let d = Settings::default();
        let flag = |key: &str, default: bool| -> Result<bool> {
            Ok(store.setting(key)?.map_or(default, |v| v == "true"))
        };
        Ok(Settings {
            capture_enabled: flag("capture_enabled", d.capture_enabled)?,
            skip_secrets: flag("skip_secrets", d.skip_secrets)?,
            excluded_apps: store
                .setting("excluded_apps")?
                .map(|v| {
                    v.lines()
                        .map(str::trim)
                        .filter(|l| !l.is_empty())
                        .map(String::from)
                        .collect()
                })
                .unwrap_or_default(),
            theme: store
                .setting("theme")?
                .map_or(d.theme, |v| Theme::parse(&v)),
            palette: store.setting("palette")?.unwrap_or(d.palette),
            check_updates: flag("check_updates", d.check_updates)?,
            show_indicator: flag("show_indicator", d.show_indicator)?,
            paste_on_copy: flag("paste_on_copy", d.paste_on_copy)?,
        })
    }

    pub fn save(&self, store: &Store) -> Result<()> {
        store.set_setting("capture_enabled", &self.capture_enabled.to_string())?;
        store.set_setting("skip_secrets", &self.skip_secrets.to_string())?;
        store.set_setting("excluded_apps", &self.excluded_apps.join("\n"))?;
        store.set_setting("check_updates", &self.check_updates.to_string())?;
        store.set_setting("show_indicator", &self.show_indicator.to_string())?;
        store.set_setting("paste_on_copy", &self.paste_on_copy.to_string())?;
        store.set_setting("palette", &self.palette)?;
        store.set_setting("theme", self.theme.as_str())
    }

    /// True if copies from `app_id` must not be captured.
    pub fn is_excluded(&self, app_id: &str) -> bool {
        let app = app_id.trim_end_matches(".desktop");
        !app.is_empty()
            && self
                .excluded_apps
                .iter()
                .any(|e| e.trim_end_matches(".desktop").eq_ignore_ascii_case(app))
    }
}
