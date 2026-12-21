// Memora Bridge — GNOME Shell side of Memora: all of its code. extension.js
// only loads this file, and loads it again (Reload) after an update, so an
// update takes effect without logging out.
//
// Why this exists: on GNOME Wayland, Mutter exposes no data-control protocol,
// so an ordinary background client cannot observe or read the clipboard. The
// Shell can. This extension is intentionally small and has no UI or storage:
//
//   * observes CLIPBOARD ownership changes and reads text / images,
//   * forwards them to exactly one subscriber (the Memora app) as *unicast*
//     D-Bus signals; images are handed over through a private file in
//     $XDG_RUNTIME_DIR/memora (0700 dir, 0600 file) instead of the bus,
//   * writes text / images to the clipboard on request (the Shell then owns
//     the data, so the app does not need focus or to stay alive),
//   * registers the global shortcut and asks the app to toggle its popup,
//   * centers and focuses the popup window (Wayland clients cannot position
//     themselves and may be denied focus without an activation token),
//   * v4: shows a top-bar icon whose panel lists the items the app sends
//     (SetIndicator): search, pinned items, recent items; choosing one asks
//     the app to copy it,
//   * v4: on the app's request ("Paste after choosing", off by default),
//     presses Ctrl+V (Ctrl+Shift+V in terminals) in the window that gets
//     focus back after the popup or menu closes,
//   * v5: Reload loads an updated core.js and core.css in place.
//
// Clipboard contents are never logged.

import Clutter from 'gi://Clutter';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import GObject from 'gi://GObject';
import Meta from 'gi://Meta';
import Shell from 'gi://Shell';
import St from 'gi://St';

import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import * as PanelMenu from 'resource:///org/gnome/shell/ui/panelMenu.js';
import * as PopupMenu from 'resource:///org/gnome/shell/ui/popupMenu.js';

export const APP_ID = 'io.github.memora.Memora';

// extension.js loads this file again after an update, under a new URI
// (…/core.js?load=N). GObject never forgets a type name, so each load
// registers its classes under names of its own.
const LOAD_ID = (import.meta.url.split('?load=')[1] ?? '0').replace(/[^0-9A-Za-z]/g, '');
const APP_OBJECT_PATH = '/io/github/memora/Memora';
const POPUP_TITLE = 'Memora';
const BRIDGE_PATH = '/io/github/memora/Bridge';
const BRIDGE_IFACE = 'io.github.memora.Bridge1';
const BRIDGE_VERSION = 5;

const MAX_TEXT_BYTES = 4 * 1024 * 1024;
const MAX_IMAGE_BYTES = 64 * 1024 * 1024;

const TEXT_MIMES = ['text/plain;charset=utf-8', 'UTF8_STRING', 'text/plain', 'STRING', 'TEXT'];
const IMAGE_MIME_PREFERENCE = ['image/png', 'image/jpeg', 'image/webp', 'image/gif', 'image/bmp', 'image/tiff'];
// Set by KeePassXC, KDE apps and others for passwords. Presence alone means "do not read".
const SENSITIVE_MIMES = ['x-kde-passwordManagerHint'];

// A single link or path, as browsers offer next to a copied image. Ordinary
// text keeps priority (e.g. spreadsheet cells, which come with a bitmap too).
function isImageReference(text) {
    const t = text.trim();
    return t.length > 0 && !/\s/.test(t) &&
        ['http://', 'https://', 'data:image/', 'file://', '/'].some(p => t.startsWith(p));
}

const BRIDGE_XML = `
<node>
  <interface name="${BRIDGE_IFACE}">
    <method name="GetCapabilities">
      <arg type="a{sv}" name="capabilities" direction="out"/>
    </method>
    <method name="Subscribe"/>
    <method name="SetCaptureEnabled">
      <arg type="b" name="enabled" direction="in"/>
    </method>
    <method name="SetExcludedApps">
      <arg type="as" name="app_ids" direction="in"/>
    </method>
    <method name="SetShortcut">
      <arg type="as" name="accelerators" direction="in"/>
      <arg type="b" name="force" direction="in"/>
      <arg type="b" name="applied" direction="out"/>
      <arg type="as" name="conflicts" direction="out"/>
    </method>
    <method name="SuspendShortcut">
      <arg type="b" name="suspended" direction="in"/>
    </method>
    <method name="SetClipboardText">
      <arg type="s" name="text" direction="in"/>
    </method>
    <method name="SetClipboardImage">
      <arg type="s" name="path" direction="in"/>
      <arg type="s" name="mime_type" direction="in"/>
    </method>
    <!-- v4: top-bar icon. items: id (x), label (s), kind (s: text, link, email,
         color, path, code, image), thumbnail (s, optional path), pinned (b). -->
    <method name="SetIndicator">
      <arg type="b" name="visible" direction="in"/>
      <arg type="aa{sv}" name="items" direction="in"/>
    </method>
    <!-- v4: paste into the window that gets focus back (Ctrl+V, or
         Ctrl+Shift+V in terminals). Only the subscribed app may ask. -->
    <method name="Paste"/>
    <!-- v5: load the core.js and core.css now on disk (after an update)
         without restarting the Shell. Only the subscribed app may ask. -->
    <method name="Reload"/>
    <signal name="ClipboardChanged">
      <arg type="a{sv}" name="event"/>
    </signal>
    <signal name="Ready"/>
    <!-- v3: another window took focus from the popup (unicast to the subscriber).
         Not emitted while a Shell modal (layout switcher, menus, overview) is up. -->
    <signal name="PopupFocusLost"/>
  </interface>
</node>`;

// Keybinding schemas scanned for conflicts with our shortcut.
const KEYBINDING_SCHEMAS = [
    'org.gnome.desktop.wm.keybindings',
    'org.gnome.shell.keybindings',
    'org.gnome.mutter.keybindings',
    'org.gnome.mutter.wayland.keybindings',
    'org.gnome.settings-daemon.plugins.media-keys',
];

export function normalizeAccelerator(accel) {
    const mods = new Set();
    let rest = accel.trim();
    const re = /^<([^>]+)>/;
    let m;
    while ((m = re.exec(rest)) !== null) {
        let mod = m[1].toLowerCase();
        if (mod === 'ctrl' || mod === 'primary' || mod === 'control')
            mod = 'control';
        if (mod === 'mod4')
            mod = 'super';
        if (mod === 'mod1')
            mod = 'alt';
        mods.add(mod);
        rest = rest.slice(m[0].length);
    }
    return [...[...mods].sort(), rest.toLowerCase()].join('+');
}

const KIND_ICONS = {
    text: 'text-x-generic-symbolic',
    link: 'web-browser-symbolic',
    email: 'mail-unread-symbolic',
    color: 'color-select-symbolic',
    path: 'folder-symbolic',
    code: 'text-x-script-symbolic',
    image: 'image-x-generic-symbolic',
};

// The top-bar icon and its panel: a search field, the pinned items (always
// at the top, never scrolled away) and the recent items (scrolling). Holds no
// data of its own: the app sends the items, and searching, choosing or
// pinning an item asks the app to do it.
const MemoraIndicator = GObject.registerClass({
    GTypeName: `MemoraIndicator${LOAD_ID}`,
}, class MemoraIndicator extends PanelMenu.Button {
    _init(bridge) {
        super._init(0.5, 'Memora');
        this._bridge = bridge;
        this._items = [];
        this.add_child(new St.Icon({
            gicon: Gio.icon_new_for_string(
                GLib.build_filenamev([bridge._ext.path, 'icons', 'memora-symbolic.svg'])),
            style_class: 'system-status-icon',
        }));
        this.menu.box.add_style_class_name('memora-menu');

        // Search: the app searches the whole history.
        const searchItem = new PopupMenu.PopupBaseMenuItem({reactive: false, can_focus: false});
        this._search = new St.Entry({
            hint_text: 'Search history…', can_focus: true, x_expand: true,
            style_class: 'memora-search',
            primary_icon: new St.Icon({icon_name: 'edit-find-symbolic', style_class: 'memora-search-icon'}),
        });
        this._search.clutter_text.connect('text-changed', () => {
            this._bridge.searchIndicator(this._search.get_text().trim());
        });
        this._search.clutter_text.connect('key-press-event', (_a, event) => {
            const key = event.get_key_symbol();
            const first = this.rows[0];
            if (key === Clutter.KEY_Down && first) {
                first.grab_key_focus();
                return Clutter.EVENT_STOP;
            }
            if ((key === Clutter.KEY_Return || key === Clutter.KEY_KP_Enter) && first) {
                first.activate(event);
                return Clutter.EVENT_STOP;
            }
            return Clutter.EVENT_PROPAGATE;
        });
        searchItem.add_child(this._search);
        this.menu.addMenuItem(searchItem);

        [this._pinnedTitle, this._pinned, this._pinnedScroll] = this._section('Pinned', 'memora-pinned-scroll');
        [this._recentTitle, this._recent, this._recentScroll] = this._section('Recent', 'memora-recent-scroll');

        this.menu.addMenuItem(new PopupMenu.PopupSeparatorMenuItem());
        const open = new PopupMenu.PopupMenuItem('Open Memora');
        open.connect('activate', () => this._bridge._activateApp('show-library', []));
        this.menu.addMenuItem(open);

        this.menu.connect('open-state-changed', (_m, isOpen) => {
            if (isOpen) {
                // Type to search right away.
                GLib.idle_add(GLib.PRIORITY_DEFAULT, () => {
                    if (this.menu.isOpen)
                        this._search.grab_key_focus();
                    return GLib.SOURCE_REMOVE;
                });
            } else if (this._search.get_text() !== '') {
                this._search.set_text('');
            }
        });
        this._render();
    }

    // A title and a scrolling list. The list is a menu section (so its rows
    // behave like menu items) moved into a scroll view.
    _section(title, scrollClass) {
        const header = new PopupMenu.PopupBaseMenuItem({reactive: false, can_focus: false});
        header.add_child(new St.Label({text: title, style_class: 'memora-section-title'}));
        this.menu.addMenuItem(header);
        const section = new PopupMenu.PopupMenuSection();
        this.menu.addMenuItem(section);
        this.menu.box.remove_child(section.actor);
        const scroll = new St.ScrollView({
            style_class: `memora-scroll ${scrollClass}`,
            hscrollbar_policy: St.PolicyType.NEVER,
            vscrollbar_policy: St.PolicyType.AUTOMATIC,
            overlay_scrollbars: false,
        });
        if (scroll.set_child)
            scroll.set_child(section.actor);
        else
            scroll.add_actor(section.actor);
        this.menu.box.add_child(scroll);
        return [header, section, scroll];
    }

    setItems(items) {
        this._items = items;
        this._render();
    }

    // The rows shown now, pinned first (for keyboard use and tests).
    get rows() {
        return [...this._pinned._getMenuItems(), ...this._recent._getMenuItems()]
            .filter(i => i.memoraId !== undefined);
    }

    get searchEntry() {
        return this._search;
    }

    get pinnedScroll() {
        return this._pinnedScroll;
    }

    get recentScroll() {
        return this._recentScroll;
    }

    static adjustment(scroll) {
        return scroll.vadjustment ?? scroll.vscroll?.adjustment ?? null;
    }

    _render() {
        const pinned = this._items.filter(it => it.pinned);
        const recent = this._items.filter(it => !it.pinned && it.recent !== false);
        const searching = this._search.get_text().trim() !== '';
        this._fill(this._pinned, this._pinnedScroll, pinned, null);
        const showPinned = pinned.length > 0;
        this._pinnedTitle.visible = showPinned;
        this._pinnedScroll.visible = showPinned;
        this._fill(this._recent, this._recentScroll, recent,
            searching ? 'No matches' : 'Nothing copied yet');
        this._recentTitle.visible = showPinned || searching;
    }

    _fill(section, scroll, items, emptyText) {
        // Updates arrive while the panel is open (after pinning, or a new
        // copy): keep the place in the list.
        const adj = MemoraIndicator.adjustment(scroll);
        const at = adj ? adj.value : 0;
        section.removeAll();
        if (items.length === 0 && emptyText) {
            const empty = new PopupMenu.PopupMenuItem(emptyText, {reactive: false});
            empty.add_style_class_name('memora-empty');
            section.addMenuItem(empty);
        }
        for (const it of items)
            section.addMenuItem(this._row(it, scroll));
        if (adj) {
            GLib.idle_add(GLib.PRIORITY_DEFAULT, () => {
                adj.value = Math.min(at, Math.max(0, adj.upper - adj.page_size));
                return GLib.SOURCE_REMOVE;
            });
        }
    }

    _row(it, scroll) {
        const thumb = it.thumbnail && GLib.file_test(it.thumbnail, GLib.FileTest.EXISTS)
            ? Gio.FileIcon.new(Gio.File.new_for_path(it.thumbnail))
            : Gio.ThemedIcon.new(KIND_ICONS[it.kind] ?? KIND_ICONS.text);
        const item = new PopupMenu.PopupImageMenuItem(it.label, thumb);
        item.add_style_class_name('memora-row');
        item.label.clutter_text.ellipsize = 3; // Pango.EllipsizeMode.END
        item.label.x_expand = true;
        item.memoraId = it.id;
        item.memoraPinned = !!it.pinned;
        item.connect('activate', () => this._bridge._activateApp('copy-item',
            [new GLib.Variant('x', it.id)]));
        // Keyboard: keep the focused row in view.
        item.connect('key-focus-in', () => {
            const adj = MemoraIndicator.adjustment(scroll);
            if (!adj)
                return;
            const box = item.get_allocation_box();
            if (box.y1 < adj.value)
                adj.value = box.y1;
            else if (box.y2 > adj.value + adj.page_size)
                adj.value = box.y2 - adj.page_size;
        });

        // Pins or unpins in place; the panel stays open.
        const pin = new St.Button({
            style_class: `memora-pin ${it.pinned ? 'pinned' : 'unpinned'}`,
            can_focus: true,
            child: new St.Icon({icon_name: 'view-pin-symbolic', icon_size: 16}),
            y_align: Clutter.ActorAlign.CENTER,
        });
        pin.accessible_name = it.pinned ? 'Unpin' : 'Pin';
        pin.connect('clicked', () => this._bridge._activateApp('pin-item',
            [new GLib.Variant('(xb)', [it.id, !it.pinned])]));
        item.add_child(pin);
        item.memoraPin = pin;
        return item;
    }
});

// Terminals paste with Ctrl+Shift+V (Ctrl+V is a control character there).
const TERMINALS = ['terminal', 'ptyxis', 'console', 'kitty', 'alacritty', 'foot', 'wezterm',
    'ghostty', 'xterm', 'rxvt', 'konsole', 'tilix', 'terminator', 'blackbox', 'terminology',
    'sakura', 'guake', 'tilda', 'yakuake', 'contour', 'warp', 'tabby', 'hyper', 'cool-retro-term'];

export function isTerminal(wmClass) {
    const c = (wmClass ?? '').toLowerCase();
    return c === 'st' || c === 'st-256color' || TERMINALS.some(t => c.includes(t));
}

// Linux input event codes: physical keys, so pasting works whatever
// keyboard layout (e.g. Persian) is active.
const KEY_LEFTCTRL = 29;
const KEY_LEFTSHIFT = 42;
const KEY_V = 47;

function normalizeAppId(id) {
    return id.replace(/\.desktop$/, '').toLowerCase();
}

export class Bridge {
    // ext: the loader (extension.js): settings, path, reload().
    constructor(ext) {
        this._ext = ext;
    }

    enable() {
        this._settings = this._ext.getSettings();
        this._codeVersion = this._readCodeVersion();
        this._loadStyle();
        this._clipboard = St.Clipboard.get_default();
        this._selection = global.display.get_selection();
        this._subscriber = null;
        this._subscriberWatch = 0;
        this._captureEnabled = true;
        this._excluded = new Set();
        this._suspendTimeout = 0;
        this._settingClipboard = false;
        this._seq = 0;
        this._runtimeDir = GLib.build_filenamev([GLib.get_user_runtime_dir(), 'memora']);
        this._dataDir = GLib.build_filenamev([GLib.get_user_data_dir(), 'memora']);

        this._dbus = Gio.DBusExportedObject.wrapJSObject(BRIDGE_XML, this);
        this._dbus.export(Gio.DBus.session, BRIDGE_PATH);

        this._ownerChangedId = this._selection.connect('owner-changed',
            (_sel, type, _source) => this._onOwnerChanged(type));
        this._windowCreatedId = global.display.connect('window-created',
            (_d, win) => this._onWindowCreated(win));
        this._popup = null;
        this._focusId = global.display.connect('notify::focus-window',
            () => this._onFocusChanged());

        this._shortcutRegistered = this._registerShortcut();
        this._settingsChangedId = this._settings.connect('changed::toggle-popup', () => {
            Main.wm.removeKeybinding('toggle-popup');
            this._shortcutRegistered = this._registerShortcut();
        });

        this._indicator = null;
        this._searchSource = 0;
        this._pasteSource = 0;
        this._keyboard = null;

        // Tell an already-running app (e.g. after unlock re-enables us) to re-subscribe.
        this._dbus.emit_signal('Ready', null);
    }

    disable() {
        this._unloadStyle();
        if (this._searchSource)
            GLib.source_remove(this._searchSource);
        this._searchSource = 0;
        if (this._suspendTimeout)
            GLib.source_remove(this._suspendTimeout);
        this._suspendTimeout = 0;
        Main.wm.removeKeybinding('toggle-popup');
        this._settings.disconnect(this._settingsChangedId);
        this._selection.disconnect(this._ownerChangedId);
        global.display.disconnect(this._windowCreatedId);
        global.display.disconnect(this._focusId);
        this._popup = null;
        this._indicator?.destroy();
        this._indicator = null;
        if (this._pasteSource)
            GLib.source_remove(this._pasteSource);
        this._pasteSource = 0;
        this._keyboard?.run_dispose();
        this._keyboard = null;
        if (this._subscriberWatch)
            Gio.bus_unwatch_name(this._subscriberWatch);
        this._dbus.unexport();
        this._dbus = null;
        this._settings = null;
        this._clipboard = null;
        this._selection = null;
        this._subscriber = null;
        this._subscriberWatch = 0;
    }

    // ---- shortcut -------------------------------------------------------

    _registerShortcut() {
        const action = Main.wm.addKeybinding('toggle-popup', this._settings,
            Meta.KeyBindingFlags.NONE,
            // Deliberately NOT ActionMode.ALL: never reachable from the lock screen.
            Shell.ActionMode.NORMAL | Shell.ActionMode.OVERVIEW,
            () => this._onShortcut());
        return action !== Meta.KeyBindingAction.NONE;
    }

    _shortcutConflicts(accels = this._settings.get_strv('toggle-popup')) {
        const ours = new Set(accels.map(normalizeAccelerator));
        const conflicts = [];
        const source = Gio.SettingsSchemaSource.get_default();
        for (const id of KEYBINDING_SCHEMAS) {
            const schema = source.lookup(id, true);
            if (!schema)
                continue;
            const settings = new Gio.Settings({settings_schema: schema});
            for (const key of schema.list_keys()) {
                const type = schema.get_key(key).get_value_type().dup_string();
                let accels = [];
                if (type === 'as')
                    accels = settings.get_strv(key);
                else if (type === 's' && id.endsWith('media-keys'))
                    accels = [settings.get_string(key)];
                if (accels.some(a => a && ours.has(normalizeAccelerator(a))))
                    conflicts.push(`${id}:${key}`);
            }
        }
        return conflicts;
    }

    _onShortcut() {
        // Focusing the popup while the overview animates out loses the race:
        // the overview restores focus to the previous window when it is done.
        if (Main.overview.visible) {
            const id = Main.overview.connect('hidden', () => {
                Main.overview.disconnect(id);
                this._requestPopup();
            });
            Main.overview.hide();
            return;
        }
        this._requestPopup();
    }

    _requestPopup() {
        this._activateApp('toggle-popup', []);
    }

    _activateApp(action, params) {
        Gio.DBus.session.call(APP_ID, APP_OBJECT_PATH, 'org.freedesktop.Application',
            'ActivateAction',
            new GLib.Variant('(sava{sv})', [action, params, {}]),
            null, Gio.DBusCallFlags.NONE, 2000, null,
            (conn, res) => {
                try {
                    conn.call_finish(res);
                } catch (e) {
                    Main.notify('Memora is not running',
                        'Start Memora to use the clipboard history shortcut.');
                    console.warn(`Memora Bridge: could not reach app: ${e.message}`);
                }
            });
    }

    // ---- popup placement -------------------------------------------------

    _isPopup(win) {
        return win.get_wm_class() === APP_ID && win.get_title() === POPUP_TITLE;
    }

    _onWindowCreated(win) {
        // On Wayland, app_id and title are not known yet at creation time;
        // they are by the time the window is first shown.
        const id = win.connect('shown', () => {
            win.disconnect(id);
            if (win.get_window_type() !== Meta.WindowType.NORMAL || !this._isPopup(win))
                return;
            this._centerWindow(win);
            win.make_above();
            this._popup = win;
            win.connect('unmanaged', () => {
                if (this._popup === win)
                    this._popup = null;
            });
            // The popup is only ever mapped on explicit user request, so it is
            // always activated (bypasses focus-stealing prevention).
            Main.activateWindow(win);
        });
    }

    _onFocusChanged() {
        if (!this._popup || !this._subscriber || !this._dbus)
            return;
        // The keyboard layout switcher, Shell menus and the overview grab the
        // keyboard modally but don't move window focus; never treat them as
        // the user leaving the popup.
        if (Main.modalCount > 0)
            return;
        const focus = global.display.focus_window;
        if (focus === this._popup || focus?.get_wm_class() === APP_ID)
            return;
        Gio.DBus.session.emit_signal(this._subscriber, BRIDGE_PATH, BRIDGE_IFACE,
            'PopupFocusLost', null);
    }

    _centerWindow(win) {
        const monitor = global.display.get_current_monitor();
        const area = Main.layoutManager.getWorkAreaForMonitor(monitor);
        const frame = win.get_frame_rect();
        if (frame.width <= 0 || frame.height <= 0)
            return;
        const x = area.x + Math.round((area.width - frame.width) / 2);
        const y = area.y + Math.round((area.height - frame.height) / 2);
        win.move_frame(false, x, y);
    }

    // ---- D-Bus methods ---------------------------------------------------

    GetCapabilities() {
        return {
            bridge_version: new GLib.Variant('u', BRIDGE_VERSION),
            read_text: new GLib.Variant('b', true),
            read_image: new GLib.Variant('b', true),
            write_text: new GLib.Variant('b', true),
            write_image: new GLib.Variant('b', true),
            capture_enabled: new GLib.Variant('b', this._captureEnabled),
            shortcut: new GLib.Variant('as', this._settings.get_strv('toggle-popup')),
            shortcut_registered: new GLib.Variant('b', this._shortcutRegistered),
            shortcut_conflicts: new GLib.Variant('as', this._shortcutConflicts()),
            popup_placement: new GLib.Variant('b', true),
            // v5: the version of this code, and that Reload is available.
            code_version: new GLib.Variant('s', this._codeVersion),
            reload: new GLib.Variant('b', true),
            // Which load of core.js is running (changes on each reload).
            code_load: new GLib.Variant('s', LOAD_ID),
        };
    }

    ReloadAsync(_params, invocation) {
        if (invocation.get_sender() !== this._subscriber) {
            invocation.return_dbus_error('org.freedesktop.DBus.Error.AccessDenied',
                'Only the subscribed app may reload the bridge');
            return;
        }
        invocation.return_value(null);
        // After the reply has gone out: this object is replaced.
        GLib.idle_add(GLib.PRIORITY_DEFAULT, () => {
            this._ext.reload();
            return GLib.SOURCE_REMOVE;
        });
    }

    // The version on disk now (metadata.json is read again on each load;
    // the Shell's copy is from login).
    _readCodeVersion() {
        try {
            const [, bytes] = GLib.file_get_contents(
                GLib.build_filenamev([this._ext.path, 'metadata.json']));
            return JSON.parse(new TextDecoder().decode(bytes))['version-name'] ?? '';
        } catch (e) {
            return '';
        }
    }

    // core.css goes with core.js (the Shell's own stylesheet.css would only
    // be read at login). The Shell rebuilds its theme when the system theme
    // changes: load it into the new theme then.
    _loadStyle() {
        this._css = Gio.File.new_for_path(GLib.build_filenamev([this._ext.path, 'core.css']));
        this._themeContext = St.ThemeContext.get_for_stage(global.stage);
        const apply = () => {
            const theme = this._themeContext.get_theme();
            if (!theme || theme === this._theme)
                return;
            // Loading a stylesheet emits 'changed' again: mark it first.
            this._theme = theme;
            try {
                theme.load_stylesheet(this._css);
            } catch (e) {
                console.warn(`Memora Bridge: could not load core.css: ${e.message}`);
            }
        };
        this._themeChangedId = this._themeContext.connect('changed', apply);
        apply();
    }

    _unloadStyle() {
        if (this._themeChangedId)
            this._themeContext.disconnect(this._themeChangedId);
        this._themeChangedId = 0;
        try {
            this._theme?.unload_stylesheet(this._css);
        } catch (e) {}
        this._theme = null;
    }

    // From the panel's search field: the app answers with SetIndicator.
    searchIndicator(text) {
        if (this._searchSource)
            GLib.source_remove(this._searchSource);
        this._searchSource = GLib.timeout_add(GLib.PRIORITY_DEFAULT, 150, () => {
            this._searchSource = 0;
            this._activateApp('indicator-search', [new GLib.Variant('s', text)]);
            return GLib.SOURCE_REMOVE;
        });
    }

    SubscribeAsync(_params, invocation) {
        const sender = invocation.get_sender();
        if (this._subscriberWatch)
            Gio.bus_unwatch_name(this._subscriberWatch);
        this._subscriber = sender;
        this._subscriberWatch = Gio.bus_watch_name_on_connection(Gio.DBus.session,
            sender, Gio.BusNameWatcherFlags.NONE, null, () => {
                if (this._subscriber === sender) {
                    if (this._suspendTimeout)
                        this.SuspendShortcut(false);
                    this._subscriber = null;
                    Gio.bus_unwatch_name(this._subscriberWatch);
                    this._subscriberWatch = 0;
                    // The app quit: its icon goes with it.
                    this._showIndicator(false, []);
                }
            });
        invocation.return_value(null);
    }

    SetIndicatorAsync([visible, items], invocation) {
        // Only the subscribed app may fill the menu.
        if (invocation.get_sender() === this._subscriber) {
            // a{sv} values arrive as GLib.Variant: unpack them.
            this._showIndicator(visible, items.map(it => Object.fromEntries(
                Object.entries(it).map(([k, v]) => [k, v instanceof GLib.Variant ? v.recursiveUnpack() : v]))));
        }
        invocation.return_value(null);
    }

    PasteAsync(_params, invocation) {
        if (invocation.get_sender() === this._subscriber)
            this._pasteWhenFocused();
        invocation.return_value(null);
    }

    // Waits (up to a second) until another window has focus and no Shell
    // menu or overview is up, then presses the paste keys there.
    _pasteWhenFocused() {
        if (this._pasteSource)
            GLib.source_remove(this._pasteSource);
        const deadline = GLib.get_monotonic_time() + 1000000;
        let seen = null;
        this._pasteSource = GLib.timeout_add(GLib.PRIORITY_DEFAULT, 25, () => {
            const win = global.display.focus_window;
            const ready = win && win.get_wm_class() !== APP_ID && Main.modalCount === 0 &&
                !Main.overview.visible;
            // The same window on two polls: it has had time to take focus.
            if (ready && seen === win) {
                this._pasteSource = 0;
                this._pressPaste(isTerminal(win.get_wm_class()));
                return GLib.SOURCE_REMOVE;
            }
            seen = ready ? win : null;
            if (GLib.get_monotonic_time() > deadline) {
                this._pasteSource = 0;
                return GLib.SOURCE_REMOVE;
            }
            return GLib.SOURCE_CONTINUE;
        });
    }

    _pressPaste(terminal) {
        if (!this._keyboard) {
            // GNOME 47+: the stage's context; GNOME 46: the default backend
            // (removed in GNOME 50).
            const backend = global.stage.get_context?.()?.get_backend() ??
                Clutter.get_default_backend();
            const seat = backend.get_default_seat();
            this._keyboard = seat.create_virtual_device(Clutter.InputDeviceType.KEYBOARD_DEVICE);
        }
        const keys = terminal ? [KEY_LEFTCTRL, KEY_LEFTSHIFT, KEY_V] : [KEY_LEFTCTRL, KEY_V];
        const t = GLib.get_monotonic_time();
        for (const k of keys)
            this._keyboard.notify_key(t, k, Clutter.KeyState.PRESSED);
        for (const k of [...keys].reverse())
            this._keyboard.notify_key(t, k, Clutter.KeyState.RELEASED);
    }

    _showIndicator(visible, items) {
        if (!visible) {
            this._indicator?.destroy();
            this._indicator = null;
            return;
        }
        if (!this._indicator) {
            this._indicator = new MemoraIndicator(this);
            // The Shell may destroy the panel (and us) first, e.g. at logout.
            this._indicator.connect('destroy', () => {
                this._indicator = null;
            });
            Main.panel.addToStatusArea('memora-indicator', this._indicator);
        }
        this._indicator.setItems(items.filter(it => typeof it.id === 'number' &&
            typeof it.label === 'string'));
    }

    SetExcludedApps(appIds) {
        this._excluded = new Set(appIds.map(normalizeAppId).filter(id => id));
    }

    SetShortcut(accels, force) {
        accels = accels.map(a => a.trim()).filter(a => a);
        if (accels.length === 0)
            return [false, ['invalid']];
        const conflicts = this._shortcutConflicts(accels);
        if (conflicts.length > 0 && !force)
            return [false, conflicts];
        const previous = this._settings.get_strv('toggle-popup');
        // The 'changed' handler re-registers the binding synchronously.
        this._settings.set_strv('toggle-popup', accels);
        if (!this._shortcutRegistered) {
            this._settings.set_strv('toggle-popup', previous);
            return [false, ['invalid']];
        }
        return [true, conflicts];
    }

    // While the app records a new shortcut, our own binding must not fire.
    // Restored automatically after 30 s or when the subscriber goes away.
    SuspendShortcut(suspended) {
        if (this._suspendTimeout) {
            GLib.source_remove(this._suspendTimeout);
            this._suspendTimeout = 0;
        }
        Main.wm.removeKeybinding('toggle-popup');
        if (suspended) {
            this._shortcutRegistered = false;
            this._suspendTimeout = GLib.timeout_add_seconds(GLib.PRIORITY_DEFAULT, 30, () => {
                this._suspendTimeout = 0;
                this.SuspendShortcut(false);
                return GLib.SOURCE_REMOVE;
            });
        } else {
            this._shortcutRegistered = this._registerShortcut();
        }
    }

    SetCaptureEnabled(enabled) {
        this._captureEnabled = enabled;
    }

    SetClipboardText(text) {
        this._setClipboard(() => this._clipboard.set_text(St.ClipboardType.CLIPBOARD, text));
    }

    SetClipboardImageAsync([path, mime], invocation) {
        const allowed = [this._dataDir, this._runtimeDir].some(d => path.startsWith(`${d}/`));
        if (!allowed || path.includes('/../') || !mime.startsWith('image/')) {
            invocation.return_dbus_error(`${BRIDGE_IFACE}.Error.InvalidArgs`,
                'Image must be an image/* file inside the Memora data directory');
            return;
        }
        const file = Gio.File.new_for_path(path);
        file.load_bytes_async(null, (f, res) => {
            try {
                const [bytes] = f.load_bytes_finish(res);
                if (bytes.get_size() > MAX_IMAGE_BYTES)
                    throw new Error('Image is too large');
                this._setClipboard(() =>
                    this._clipboard.set_content(St.ClipboardType.CLIPBOARD, mime, bytes));
                invocation.return_value(null);
            } catch (e) {
                invocation.return_dbus_error(`${BRIDGE_IFACE}.Error.Failed`, e.message);
            }
        });
    }

    _setClipboard(fn) {
        // owner-changed is emitted synchronously from within set_*; the flag
        // keeps our own write from being reported as a new capture.
        this._settingClipboard = true;
        try {
            fn();
        } finally {
            this._settingClipboard = false;
        }
    }

    // ---- capture -----------------------------------------------------------

    _emit(event) {
        if (!this._subscriber || !this._dbus)
            return;
        const dict = {};
        for (const [k, [sig, v]] of Object.entries(event))
            dict[k] = new GLib.Variant(sig, v);
        Gio.DBus.session.emit_signal(this._subscriber, BRIDGE_PATH, BRIDGE_IFACE,
            'ClipboardChanged', new GLib.Variant('(a{sv})', [dict]));
    }

    _sourceApp() {
        // Best effort: the focused window is almost always the one that copied.
        const win = global.display.focus_window;
        if (!win)
            return '';
        const app = Shell.WindowTracker.get_default().get_window_app(win);
        if (app && !app.is_window_backed())
            return app.get_id().replace(/\.desktop$/, '');
        return win.get_sandboxed_app_id() || win.get_gtk_application_id() || win.get_wm_class() || '';
    }

    _onOwnerChanged(type) {
        if (type !== Meta.SelectionType.SELECTION_CLIPBOARD)
            return;
        if (this._settingClipboard)
            return;
        if (!this._subscriber || !this._captureEnabled)
            return; // Do not even read the clipboard when nobody listens or capture is paused.

        const seq = ++this._seq;
        const sourceApp = this._sourceApp();
        const base = {
            seq: ['u', seq],
            source_app: ['s', sourceApp],
            timestamp_us: ['x', GLib.get_real_time()],
        };
        if (this._excluded.has(normalizeAppId(sourceApp))) {
            this._emit({...base, kind: ['s', 'excluded']});
            return; // Excluded apps: the content is never read.
        }
        const mimes = this._clipboard.get_mimetypes(St.ClipboardType.CLIPBOARD);
        if (mimes.length === 0)
            return; // Clipboard cleared; nothing to capture.
        if (mimes.some(m => SENSITIVE_MIMES.includes(m))) {
            this._emit({...base, kind: ['s', 'sensitive']});
            return;
        }

        const hasText = mimes.some(m => TEXT_MIMES.includes(m));
        const imageMime = IMAGE_MIME_PREFERENCE.find(m => mimes.includes(m)) ??
            mimes.find(m => m.startsWith('image/'));

        if (hasText) {
            this._clipboard.get_text(St.ClipboardType.CLIPBOARD, (_c, text) => {
                if (seq !== this._seq || !text)
                    return;
                // "Copy image" in browsers also offers the image's address as
                // text: the picture is what the user meant.
                if (imageMime && isImageReference(text)) {
                    this._readImage(imageMime, seq, base);
                    return;
                }
                const bytes = new TextEncoder().encode(text).length;
                if (bytes > MAX_TEXT_BYTES)
                    this._emit({...base, kind: ['s', 'too_large'], size: ['t', bytes]});
                else
                    this._emit({...base, kind: ['s', 'text'], text: ['s', text]});
            });
        } else if (imageMime) {
            this._readImage(imageMime, seq, base);
        }
        // Other formats (file lists without a text form, rich-only data) are out of scope.
    }

    _readImage(imageMime, seq, base) {
        this._clipboard.get_content(St.ClipboardType.CLIPBOARD, imageMime, (_c, bytes) => {
            if (seq !== this._seq || !bytes || bytes.get_size() === 0)
                return;
            if (bytes.get_size() > MAX_IMAGE_BYTES) {
                this._emit({...base, kind: ['s', 'too_large'], size: ['t', bytes.get_size()]});
                return;
            }
            this._handOverImage(bytes, imageMime, base);
        });
    }

    _handOverImage(bytes, mime, base) {
        GLib.mkdir_with_parents(this._runtimeDir, 0o700);
        const name = `capture-${base.seq[1]}-${GLib.uuid_string_random()}`;
        const file = Gio.File.new_for_path(GLib.build_filenamev([this._runtimeDir, name]));
        file.replace_contents_bytes_async(bytes, null, false,
            Gio.FileCreateFlags.PRIVATE | Gio.FileCreateFlags.REPLACE_DESTINATION, null,
            (f, res) => {
                try {
                    f.replace_contents_finish(res);
                    this._emit({...base, kind: ['s', 'image'], path: ['s', f.get_path()],
                        mime_type: ['s', mime], size: ['t', bytes.get_size()]});
                } catch (e) {
                    console.warn(`Memora Bridge: image hand-over failed: ${e.message}`);
                }
            });
    }
}
