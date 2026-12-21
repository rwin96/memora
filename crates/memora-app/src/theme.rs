//! Colour palettes. style.css only names colours (@m_ink, @m_accent, …);
//! this module defines them for the chosen palette and the current
//! light/dark mode, and redefines them whenever either changes.

use std::cell::RefCell;
use std::fmt::Write as _;

/// The base colours of one palette in one mode.
pub struct Colors {
    pub canvas: &'static str,
    pub stage: &'static str,
    pub raised: &'static str,
    pub ink: &'static str,
    pub muted: &'static str,
    pub faint: &'static str,
    pub accent: &'static str,
}

pub struct Palette {
    pub id: &'static str,
    pub name: &'static str,
    pub light: Colors,
    pub dark: Colors,
}

pub const PALETTES: &[Palette] = &[
    Palette {
        id: "violet",
        name: "Violet",
        light: Colors {
            canvas: "#fbfafd",
            stage: "#f3f1f8",
            raised: "#e8e4f5",
            ink: "#1c1a24",
            muted: "#6c687c",
            faint: "#a19db1",
            accent: "#6a55f0",
        },
        dark: Colors {
            canvas: "#18171f",
            stage: "#1e1d27",
            raised: "#2d2a3c",
            ink: "#edebf3",
            muted: "#9591a6",
            faint: "#5f5b70",
            accent: "#a496ff",
        },
    },
    Palette {
        id: "ocean",
        name: "Ocean",
        light: Colors {
            canvas: "#ffffff",
            stage: "#f2f6fc",
            raised: "#dce8fa",
            ink: "#14213d",
            muted: "#5b6b86",
            faint: "#9aa7bd",
            accent: "#1f6feb",
        },
        dark: Colors {
            canvas: "#0f1724",
            stage: "#142033",
            raised: "#1f3350",
            ink: "#e6eef9",
            muted: "#8fa3bf",
            faint: "#51627c",
            accent: "#58a6ff",
        },
    },
    Palette {
        id: "teal",
        name: "Teal",
        light: Colors {
            canvas: "#f9fdfc",
            stage: "#eef7f5",
            raised: "#d4eeea",
            ink: "#12262a",
            muted: "#577074",
            faint: "#95adaf",
            accent: "#0c8a80",
        },
        dark: Colors {
            canvas: "#111a1b",
            stage: "#162224",
            raised: "#1f3638",
            ink: "#e2f2f1",
            muted: "#89a9a8",
            faint: "#4b6466",
            accent: "#38d9c4",
        },
    },
    Palette {
        id: "forest",
        name: "Forest",
        light: Colors {
            canvas: "#fbfdfa",
            stage: "#f0f6ef",
            raised: "#dcedd9",
            ink: "#18261a",
            muted: "#5f705f",
            faint: "#9cae9b",
            accent: "#2e9a4e",
        },
        dark: Colors {
            canvas: "#141a15",
            stage: "#19211a",
            raised: "#25352a",
            ink: "#e4efe5",
            muted: "#8fa792",
            faint: "#536656",
            accent: "#5fd17f",
        },
    },
    Palette {
        id: "sunset",
        name: "Sunset",
        light: Colors {
            canvas: "#fffbf7",
            stage: "#fbf2ea",
            raised: "#f8e0cc",
            ink: "#2a1d14",
            muted: "#7d6555",
            faint: "#b8a291",
            accent: "#e8590c",
        },
        dark: Colors {
            canvas: "#1c1612",
            stage: "#231b16",
            raised: "#3a2a20",
            ink: "#f5e9df",
            muted: "#b39c8b",
            faint: "#6b5849",
            accent: "#ff8c42",
        },
    },
    Palette {
        id: "crimson",
        name: "Crimson",
        light: Colors {
            canvas: "#fffafa",
            stage: "#fbf0f0",
            raised: "#f7dada",
            ink: "#2b1414",
            muted: "#805f5f",
            faint: "#bc9c9c",
            accent: "#d42a2a",
        },
        dark: Colors {
            canvas: "#1c1313",
            stage: "#241818",
            raised: "#3d2323",
            ink: "#f7e6e6",
            muted: "#b69494",
            faint: "#6e4f4f",
            accent: "#ff6b6b",
        },
    },
    Palette {
        id: "rose",
        name: "Rose",
        light: Colors {
            canvas: "#fffafc",
            stage: "#fbf0f4",
            raised: "#f6dbe6",
            ink: "#2a1520",
            muted: "#80606e",
            faint: "#bb9dab",
            accent: "#d6336c",
        },
        dark: Colors {
            canvas: "#1d1418",
            stage: "#24191e",
            raised: "#3c2430",
            ink: "#f6e6ed",
            muted: "#b495a3",
            faint: "#6c5059",
            accent: "#ff7aa8",
        },
    },
    Palette {
        id: "arctic",
        name: "Arctic",
        light: Colors {
            canvas: "#eceff4",
            stage: "#e5e9f0",
            raised: "#d8dee9",
            ink: "#2e3440",
            muted: "#4c566a",
            faint: "#8a93a5",
            accent: "#5e81ac",
        },
        dark: Colors {
            canvas: "#2e3440",
            stage: "#3b4252",
            raised: "#4c566a",
            ink: "#eceff4",
            muted: "#b6bfcf",
            faint: "#7b869b",
            accent: "#88c0d0",
        },
    },
    Palette {
        id: "solar",
        name: "Solar",
        light: Colors {
            canvas: "#fdf6e3",
            stage: "#f5eedb",
            raised: "#eadfbf",
            ink: "#073642",
            muted: "#586e75",
            faint: "#93a1a1",
            accent: "#268bd2",
        },
        dark: Colors {
            canvas: "#002b36",
            stage: "#073642",
            raised: "#0f4a58",
            ink: "#eee8d5",
            muted: "#93a1a1",
            faint: "#5b7a80",
            accent: "#2aa198",
        },
    },
    Palette {
        id: "graphite",
        name: "Graphite",
        light: Colors {
            canvas: "#ffffff",
            stage: "#f4f4f5",
            raised: "#e4e4e7",
            ink: "#18181b",
            muted: "#63636b",
            faint: "#a1a1aa",
            accent: "#3f3f46",
        },
        dark: Colors {
            canvas: "#161618",
            stage: "#1c1c1f",
            raised: "#2e2e33",
            ink: "#ededef",
            muted: "#9b9ba3",
            faint: "#5a5a62",
            accent: "#d4d4d8",
        },
    },
];

/// Content-type colours, shared by every palette.
const LIGHT_TYPES: &str = "@define-color m_text #7a768b;
@define-color m_link #2f7bea;
@define-color m_email #12a07c;
@define-color m_code #9454e0;
@define-color m_path #d07a1f;
@define-color m_image #e0507e;
@define-color m_hover alpha(@m_ink, 0.045);
@define-color m_line alpha(@m_ink, 0.08);
";
const DARK_TYPES: &str = "@define-color m_text #a7a3b8;
@define-color m_link #6cb2ff;
@define-color m_email #4fd6a6;
@define-color m_code #c79bff;
@define-color m_path #ffb65c;
@define-color m_image #ff8fae;
@define-color m_hover alpha(white, 0.035);
@define-color m_line alpha(white, 0.07);
";

pub fn find(id: &str) -> &'static Palette {
    PALETTES.iter().find(|p| p.id == id).unwrap_or(&PALETTES[0])
}

struct State {
    provider: gtk::CssProvider,
    palette: &'static Palette,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

/// Loads style.css and the colours of palette `id`; keeps them in step with
/// light/dark from then on.
pub fn init(id: &str) {
    let Some(display) = gtk::gdk::Display::default() else {
        return;
    };
    let base = gtk::CssProvider::new();
    base.load_from_string(include_str!("style.css"));
    gtk::style_context_add_provider_for_display(
        &display,
        &base,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
    let provider = gtk::CssProvider::new();
    gtk::style_context_add_provider_for_display(
        &display,
        &provider,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1,
    );
    STATE.with_borrow_mut(|s| {
        *s = Some(State {
            provider,
            palette: find(id),
        })
    });
    reload();
    adw::StyleManager::default().connect_dark_notify(|_| reload());
}

/// Switches to palette `id` (unknown ids fall back to the default).
pub fn set_palette(id: &str) {
    STATE.with_borrow_mut(|s| {
        if let Some(s) = s {
            s.palette = find(id);
        }
    });
    reload();
}

/// The current palette's accent for the current light/dark mode.
pub fn accent() -> &'static str {
    let palette = STATE.with_borrow(|s| s.as_ref().map_or(&PALETTES[0], |s| s.palette));
    colors(palette).accent
}

fn colors(p: &'static Palette) -> &'static Colors {
    if adw::StyleManager::default().is_dark() {
        &p.dark
    } else {
        &p.light
    }
}

fn reload() {
    STATE.with_borrow(|s| {
        if let Some(s) = s {
            s.provider.load_from_string(&palette_css(s.palette));
        }
    });
}

fn palette_css(p: &'static Palette) -> String {
    let dark = adw::StyleManager::default().is_dark();
    let c = colors(p);
    let mut css = String::new();
    for (name, value) in [
        ("canvas", c.canvas),
        ("stage", c.stage),
        ("raised", c.raised),
        ("ink", c.ink),
        ("muted", c.muted),
        ("faint", c.faint),
        ("accent", c.accent),
    ] {
        let _ = writeln!(css, "@define-color m_{name} {value};");
    }
    css.push_str(if dark { DARK_TYPES } else { LIGHT_TYPES });
    // Swatches for the palette picker in Preferences, in the current mode.
    for p in PALETTES {
        let s = colors(p);
        let _ = writeln!(
            css,
            ".m-swatch-{id} {{ background-image: linear-gradient(135deg, {a} 50%, {b} 50%); }}
.m-swatch-{id} .m-swatch-dot {{ background-color: {c}; }}",
            id = p.id,
            a = s.canvas,
            b = s.raised,
            c = s.accent,
        );
    }
    // libadwaita widgets (switches, Preferences) follow the palette's accent.
    let _ = writeln!(
        css,
        "@define-color accent_bg_color {a};
@define-color accent_color {a};
@define-color accent_fg_color {fg};",
        a = c.accent,
        fg = c.canvas,
    );
    // libadwaita 1.6+ reads CSS variables, which GTK only parses from 4.16.
    if (gtk::major_version(), gtk::minor_version()) >= (4, 16) {
        let _ = writeln!(
            css,
            ":root {{ --accent-bg-color: {a}; --accent-color: {a}; --accent-fg-color: {fg}; }}",
            a = c.accent,
            fg = c.canvas,
        );
    }
    css
}
