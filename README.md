<p align="center">
  <img src="data/icons/hicolor/scalable/apps/io.github.memora.Memora.svg" width="96" alt="Memora icon">
</p>

<h1 align="center">Memora</h1>

<p align="center"><em>Your clipboard, remembered.</em><br>
A Raycast-style clipboard history for Linux (GNOME), that stays on your computer.</p>

<p align="center">
  <img src="assets/screenshots/popup-dark.png" width="760" alt="The Memora popup: a search field, the clipboard history on the left and a preview of the selected item on the right">
</p>

If you've used the Clipboard History in [Raycast](https://www.raycast.com) on macOS, Memora will feel familiar: one shortcut opens a search-first launcher with your history on the left and a live preview on the right. Memora brings that to the Linux desktop, built natively with GTK 4 and libadwaita for GNOME. (Memora is an independent project, not affiliated with Raycast.)

Press **Super+Shift+V**, type a few letters, press **Enter**. Whatever you copied, an hour or a month ago, is back on the clipboard, ready for Ctrl+V.

- **Finds things fast.** Search matches any part of a word, in English and Persian, across up to 5,000 items.
- **Shows what you copied as it is.** Code gets line numbers and colours, colours get a swatch with HEX/RGB/HSL, links and paths are labelled, images open full size, Persian reads right to left.
- **Lets you fix it before you paste.** Press → and edit the item right in the preview. Enter saves and copies it.
- **Opens links.** A copied link shows in blue in the preview: click it to open it in your default browser.
- **Keeps what matters.** Pin items so they're never removed. Delete with undo.
- **Private by design.** No account, no sync, no telemetry. The only network request is a daily check for a new Memora version, which you can turn off. History lives in one private folder on your disk. Passwords and tokens that look like secrets are skipped, and you can exclude apps such as password managers.
- **Pastes only if you want it to.** By default Memora puts the item on the clipboard and closes; you press Ctrl+V where you want it. Turn on Preferences → General → *Paste after choosing* and it pastes for you into the window you came from (Ctrl+V, or Ctrl+Shift+V in terminals), from the popup and the top-bar menu.

## Where it runs

| Environment | Status |
|---|---|
| **Ubuntu 26.04, GNOME 50, Wayland** | ✅ Tested. [Install](#install-or-update) with one command |
| **Ubuntu 24.04 LTS, GNOME 46, Wayland** | 🧪 Passes the full GNOME test suite in a headless Ubuntu 24.04, and the installer works there; not yet tried on a real 24.04 desktop |
| **Debian 13, GNOME 48, Wayland** | 🧪 Passes the full GNOME test suite in a headless Debian 13, and the installer works there; not yet tried on a real desktop |
| **Fedora 45, GNOME 51, Wayland** | 🧪 Passes the full headless GNOME test suite, and the installer works there; not yet tried on a real Fedora GNOME desktop |
| **Fedora 44, GNOME 50, Wayland** | 🧪 The installer works there, and GNOME 50 passes the test suite (on Ubuntu 26.04); not yet tried on a real Fedora 44 desktop |
| Other distributions with **GNOME 46 to 51 on Wayland** (Arch, openSUSE…) | Should work when built from source: every GNOME version from 46 to 51 passes the test suite |
| **Fedora 45, i3 4.25 on X11** | 🧪 Built from source, passes the headless X11 test suite; real-desktop testing in progress. See [i3 on X11](#i3-on-x11) |
| GNOME 45 or older (Ubuntu 22.04…) | ❌ Not supported: the bridge extension needs GNOME 46 or newer |
| Other X11 window managers | Should work like i3 (bind a key to `memora --toggle`). Not tested yet |
| KDE Plasma, Sway, Hyprland and other Wayland desktops | ❌ Not supported |

Why a bridge on GNOME? On Wayland, an ordinary app can't read the clipboard in the background or register a global shortcut. Memora therefore ships a small GNOME Shell extension, **Memora Bridge**, which watches the clipboard, owns the shortcut and passes everything to the app over D-Bus on your machine. On X11 none of that is needed: Memora watches the clipboard itself, and your window manager owns the shortcut.

## Install or update

Open a terminal in your desktop session and run:

```sh
curl -fsSL https://github.com/rwin96/memora/releases/latest/download/install.sh | bash
```

It works on **Ubuntu** and **Fedora** (x86_64). The script:
1. checks your system: GNOME Shell 46 to 51 on Wayland, or an X11 window manager such as i3;
2. downloads the newest `.deb` or `.rpm` from the [latest release](https://github.com/rwin96/memora/releases/latest) and verifies its SHA-256 checksum;
3. asks for your password once and installs it with `apt` or `dnf`, or updates an older Memora;
4. sets it up for you: starts Memora at login, turns on the Memora Bridge extension on GNOME, or binds **Super+Shift+V** on i3.

On GNOME, **log out and back in once** after the first install (GNOME only loads new extensions at login). Then copy something and press **Super+Shift+V**.

Run the same command again any time to update. Memora also tells you about new versions in its window, and Preferences → Updates can install them.

Options go after `bash -s --`, for example `… | bash -s -- --no-autostart`:
- `--yes` answers every question with the default;
- `--no-autostart` doesn't start Memora at login;
- `--uninstall` removes Memora. Your history is kept in `~/.local/share/memora`; delete that folder to erase it.

You can also download the packages from the release page and install them yourself (`sudo apt install ./memora_*.deb` or `sudo dnf install ./memora-*.rpm`).

## Build from source

You need Rust 1.85 or newer and the GTK 4 (≥ 4.14) and libadwaita (≥ 1.5) development files.

**1. Install the build tools.** Pick your distribution:

```sh
# Ubuntu / Debian
sudo apt install build-essential pkgconf libgtk-4-dev libadwaita-1-dev git curl

# Fedora
sudo dnf install gcc pkgconf-pkg-config gtk4-devel libadwaita-devel git

# Arch Linux
sudo pacman -S --needed base-devel gtk4 libadwaita git

# openSUSE Tumbleweed
sudo zypper install gcc pkgconf gtk4-devel libadwaita-devel git
```

Then install Rust if you don't have it (from [rustup.rs](https://rustup.rs)):
```sh
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
source "$HOME/.cargo/env"
```

**2. Build and install for your user.** This runs Memora from the folder you cloned, so keep the folder:
```sh
git clone https://github.com/rwin96/memora.git
cd memora
scripts/install-dev-extension.sh   # installs and enables Memora Bridge
scripts/install-dev-app.sh         # builds Memora, adds it to the app grid and to login
```

**3. Log out and back in**, then open Memora and press **Super+Shift+V**.

To check that the bridge and the app see each other:
```sh
scripts/check-session.sh
```

To remove a source install:
```sh
scripts/install-dev-app.sh --uninstall
gnome-extensions uninstall memora-bridge@memora.github.io
```

### Build the packages yourself
```sh
scripts/build-packages.sh   # .deb on Ubuntu 24.04 and .rpm on Fedora 44, in containers → target/packages/
scripts/build-deb.sh        # or directly on Ubuntu: target/release/deb/
scripts/build-rpm.sh        # or directly on Fedora: target/release/rpm/
tests/install/run.sh        # tests install.sh with those packages in clean containers
```
Each package requires the library versions of the system it was built on, so it is built on the oldest release it supports: the `.deb` from Ubuntu 24.04 also installs on Ubuntu 26.04 and Debian 13, the `.rpm` from Fedora 44 also on Fedora 45.

## i3 on X11

Tested on Fedora 45 with i3 4.25. Memora reads and sets the X11 clipboard itself, so there is no extension to install. The installer above sets everything up: it writes `~/.config/i3/memora.conf` (Super+Shift+V, and a floating, centred popup) and adds one `include` line to your i3 config (i3 4.20 or newer); change the key there. "Start at login" uses an XDG autostart entry, which i3 runs through `dex-autostart` (Fedora's i3 config does this by default).

From a source checkout instead: `scripts/install-dev-app.sh` then `scripts/install-i3.sh` (`--uninstall` removes its i3 setup).

Differences from GNOME:
- Memora names the source app from the focused window's `WM_CLASS`, matched to its desktop entry.
- The popup closes when another window takes focus, except while you edit or a dialog is open.
- Like on any X11 desktop, what an app copied disappears when that app quits, unless you copy it back from Memora.

## Using Memora

Memora has two windows:
- **The popup** (Super+Shift+V) for quick picks. It closes as soon as you copy.
- **The history library** for browsing and tidying up. It stays open when you copy. Open it by launching Memora from the app grid, or with Ctrl+H in the popup.

On GNOME, Memora also puts an icon in the **top bar**. Its panel has a **search** field (it searches your whole history), your **pinned** items at the top, where they stay when you scroll, and your 50 most recent copies below them, in a list with a scrollbar. Click a row to copy it; its pin button pins or unpins it without closing the panel. Turn the icon off in Preferences → General → Show icon in the top bar.

**Updates without logging out.** From 0.3.2 on, an update to Memora's GNOME extension takes effect as soon as Memora restarts: no need to log out. Updating *to* 0.3.2 from an older version still needs one last logout, because GNOME only loads the new extension loader at login.

**Colour palettes.** Preferences → Appearance lets you pick light, dark or follow the system, and one of ten colour palettes: Violet (the default), Ocean, Teal, Forest, Sunset, Crimson, Rose, Arctic, Solar and Graphite. Each palette has a light and a dark version, and Memora changes as soon as you click one. The top-bar panel follows your GNOME Shell theme, not these palettes.

<p align="center">
  <img src="assets/screenshots/inline-editing.png" width="49%" alt="Editing a code snippet in the preview pane">
  <img src="assets/screenshots/preview-persian.png" width="49%" alt="A Persian note shown right to left">
</p>
<p align="center">
  <img src="assets/screenshots/preview-color.png" width="49%" alt="A copied colour with HEX, RGB and HSL values">
  <img src="assets/screenshots/popup-light.png" width="49%" alt="The popup in the light theme">
</p>

### Popup keys

| Key | What it does |
|---|---|
| Super+Shift+V | Open or close Memora (change it in Preferences) |
| Type anything | Search, in English or Persian, any part of a word |
| ↑ ↓, Page Up/Down | Move through the list |
| Enter | Copy the item and close. Then press Ctrl+V yourself |
| Esc | Close without changing the clipboard |
| → or Ctrl+E | Edit the selected text in the preview. → starts editing once the cursor is at the end of your search text |
| Tab / Shift+Tab, Alt+1…4 | Switch between All, Text, Images and Pinned |
| Ctrl+P | Pin or unpin |
| Shift+Delete | Delete. Plain Delete also works when the cursor is at the end of the search text |
| Ctrl+Z | Undo the last delete |
| Ctrl+Space | Show an image full size |
| Ctrl+K, Menu key, right-click | More actions for the item |
| Ctrl+H | Open the history library |
| Ctrl+, | Preferences |

### While editing

| Key | What it does |
|---|---|
| Enter | Save, copy and close |
| Shift+Enter | New line |
| Ctrl+S | Save and go back to search |
| Esc | Go back to search without saving |

The library uses the same keys. There, Enter copies without closing the window, and Ctrl+W closes it.

<p align="center">
  <img src="assets/screenshots/library-dark.png" width="760" alt="The history library window with the list of items and the details pane">
</p>

## Privacy

- History is stored only in `~/.local/share/memora/`: the folder is readable by you alone, and deleted items are wiped from the database file.
- Your clipboard never leaves your computer. There are no accounts, no sync and no telemetry.
- The only network request: when you open the Memora window (never the shortcut popup), at most once a day, Memora asks GitHub for its latest release (`api.github.com/repos/rwin96/memora/releases/latest`). It sends nothing about you. Turn it off in Preferences → Updates → Check for updates.
- Updating downloads the package from GitHub, checks its SHA-256 and installs it with `apt-get` or `dnf`. The password prompt comes from your desktop (polkit) or, where there is none (e.g. i3), from Memora itself; the password goes straight to `sudo` and is never stored.
- Text that looks like a password, API key or token is not saved. You can also exclude whole apps, and pause history from the menu.
- The bridge extension only talks to the Memora app on your own D-Bus session.

## Troubleshooting

**"Memora can't see the clipboard."** The bridge isn't running. Check `gnome-extensions info memora-bridge@memora.github.io`: it should say *State: ACTIVE*. If it says it doesn't exist, log out and back in. If extensions are switched off globally, turn them on in the Extensions app.

**Super+Shift+V does nothing.** Another app may own that shortcut. Pick a different one in Memora's Preferences: it shows which apps are using a shortcut before you take it over.

**The icon looks like a generic one.** Log out and back in once after installing; GNOME caches app icons.

## For developers

```
extension/memora-bridge@memora.github.io/  GNOME Shell bridge (clipboard read/write, shortcut, popup placement)
crates/memora-core/                        Storage, search, retention and privacy rules (plain Rust, no GTK)
crates/memora-app/                         The app (GTK 4 + libadwaita), binary `memora`; `x11.rs` is the X11 backend
data/                                      Desktop entry and icons
scripts/                                   Install, packaging and session-check scripts
tests/testbed/                             End-to-end tests and screenshots in a headless GNOME Shell
tests/x11/                                 End-to-end tests in a headless X server running i3
assets/screenshots/                        Screenshots used in this README
```

```sh
cargo test                                                       # unit tests
cargo clippy --all-targets                                       # lints
cargo test --release -p memora-core -- --ignored --nocapture     # 5,000-item performance check
tests/testbed/run-e2e.sh                                         # end-to-end, in a private headless GNOME Shell
tests/testbed/run-matrix.sh [46 … 51]                            # the same on every GNOME version, in containers
tests/x11/e2e.sh                                                 # end-to-end on X11, in a private Xvfb + i3
```
`tests/x11/e2e.sh` needs `Xvfb`, `i3`, `xclip`, `xdotool`, `mousepad` and ImageMagick (`sudo dnf install xorg-x11-server-Xvfb xdotool xclip mousepad ImageMagick`). It uses its own display, D-Bus session and data folder.
The end-to-end run needs GNOME Shell 46 or newer and `python3-gi`. It drives a separate headless GNOME Shell with real key presses, so it never touches your own session, settings or clipboard. `run-matrix.sh` needs Docker or Podman: it runs that suite on GNOME 46 (Ubuntu 24.04), 47 (Fedora 41), 48 (Debian 13), 49 (Fedora 43), 50 (Ubuntu 26.04) and 51 (Fedora 45), each with Memora built inside the container. GitHub runs it on every push (`.github/workflows/tests.yml`).

## Licence

Memora is free software under the [GNU General Public License v3.0 or later](LICENSE).
