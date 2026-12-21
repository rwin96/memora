// TEST-ONLY: loaded exclusively inside the isolated headless GNOME Shell used
// by tests/testbed/e2e.py. Exposes compositor state so tests can assert on
// focus, geometry and clipboard ownership without screenshots.
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import Shell from 'gi://Shell';
import St from 'gi://St';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';
import {getInputSourceManager} from 'resource:///org/gnome/shell/ui/status/keyboard.js';

const XML = `<node><interface name="io.github.memora.TestProbe">
  <method name="GetState"><arg type="s" direction="out"/></method>
  <method name="ActivateWindow"><arg type="s" direction="in"/><arg type="b" direction="out"/></method>
  <method name="ShowOverview"/>
  <method name="HideOverview"/>
  <method name="GetClipboardText"><arg type="s" direction="out"/></method>
  <method name="Screenshot"><arg type="s" direction="in"/></method>
  <method name="GetIndicator"><arg type="s" direction="out"/></method>
  <method name="OpenIndicator"><arg type="b" direction="in"/></method>
  <method name="ActivateIndicatorItem"><arg type="s" direction="in"/><arg type="b" direction="out"/></method>
  <method name="PinIndicatorItem"><arg type="s" direction="in"/><arg type="b" direction="out"/></method>
  <method name="SetIndicatorSearch"><arg type="s" direction="in"/></method>
  <method name="ScrollIndicator"><arg type="d" direction="in"/></method>
  <method name="ReloadBridge"/>
</interface></node>`;

export default class Probe extends Extension {
    enable() {
        this._focusLog = [];
        this._focusId = global.display.connect('notify::focus-window', () => {
            const w = global.display.focus_window;
            this._focusLog.push({t_us: GLib.get_monotonic_time(), title: w ? w.get_title() : null});
        });
        this._obj = Gio.DBusExportedObject.wrapJSObject(XML, this);
        this._obj.export(Gio.DBus.session, '/io/github/memora/TestProbe');
        if (Main.layoutManager._startingUp)
            Main.layoutManager.connect('startup-complete', () => Main.overview.hide());
        else
            Main.overview.hide();
    }

    disable() {
        global.display.disconnect(this._focusId);
        this._obj.unexport();
    }

    _rect(r) {
        return {x: r.x, y: r.y, width: r.width, height: r.height};
    }

    GetState() {
        const focus = global.display.focus_window;
        const monitor = global.display.get_current_monitor();
        const windows = global.get_window_actors().map(a => a.meta_window).map(w => ({
            title: w.get_title(), wm_class: w.get_wm_class(), rect: this._rect(w.get_frame_rect()),
            above: w.is_above(), has_focus: w.has_focus(),
        }));
        return JSON.stringify({
            now_us: GLib.get_monotonic_time(),
            focus: focus ? {title: focus.get_title(), wm_class: focus.get_wm_class(),
                rect: this._rect(focus.get_frame_rect())} : null,
            work_area: this._rect(Main.layoutManager.getWorkAreaForMonitor(monitor)),
            overview_visible: Main.overview.visible,
            input_source: getInputSourceManager().currentSource?.id ?? null,
            clipboard_mimetypes: St.Clipboard.get_default().get_mimetypes(St.ClipboardType.CLIPBOARD),
            windows,
            focus_log: this._focusLog.slice(-20),
        });
    }

    ActivateWindow(title) {
        const win = global.get_window_actors().map(a => a.meta_window).find(w => w.get_title() === title);
        if (!win)
            return false;
        Main.activateWindow(win);
        return true;
    }

    ShowOverview() { Main.overview.show(); }
    HideOverview() { Main.overview.hide(); }

    ScreenshotAsync([path], invocation) {
        const file = Gio.File.new_for_path(path);
        const stream = file.replace(null, false, Gio.FileCreateFlags.NONE, null);
        new Shell.Screenshot().screenshot(false, stream, (shot, res) => {
            try {
                shot.screenshot_finish(res);
                stream.close(null);
                invocation.return_value(null);
            } catch (e) {
                invocation.return_dbus_error('io.github.memora.TestProbe.Error', e.message);
            }
        });
    }

    // The Memora top-bar icon (bridge v4): whether it is shown, and its menu.
    _indicator() {
        return Main.panel.statusArea['memora-indicator'] ?? null;
    }

    _menuItems() {
        return this._indicator()?.rows ?? [];
    }

    _adj(scroll) {
        return scroll ? scroll.vadjustment ?? scroll.vscroll?.adjustment ?? null : null;
    }

    GetIndicator() {
        const ind = this._indicator();
        const recent = this._adj(ind?.recentScroll);
        const pinned = this._adj(ind?.pinnedScroll);
        const pinnedRows = new Set(ind?._pinned?._getMenuItems() ?? []);
        return JSON.stringify({
            visible: !!ind && ind.visible && ind.get_parent() !== null,
            open: !!ind?.menu.isOpen,
            search: ind?.searchEntry?.get_text() ?? null,
            search_focused: !!ind?.searchEntry && global.stage.get_key_focus() === ind.searchEntry.clutter_text,
            pinned_section: !!ind?.pinnedScroll?.visible,
            pinned_scrolled: pinned ? pinned.value : null,
            // The recent list is taller than its box: it scrolls.
            recent_scrolls: !!recent && recent.upper > recent.page_size + 1,
            recent_scrolled: recent ? recent.value : null,
            scrollbar: !!ind?.recentScroll && !ind.recentScroll.overlay_scrollbars,
            items: this._menuItems().map(i => ({label: i.label.text,
                has_icon: !!i._icon?.gicon,
                icon: i._icon?.gicon?.to_string() ?? null,
                pinned: i.memoraPinned,
                section: pinnedRows.has(i) ? 'pinned' : 'recent',
                pin_button: !!i.memoraPin?.visible})),
        });
    }

    // Types into the panel's search field.
    SetIndicatorSearch(text) {
        this._indicator()?.searchEntry?.set_text(text);
    }

    // Scrolls the recent list to a fraction (0 top, 1 bottom) of its length.
    ScrollIndicator(fraction) {
        const adj = this._adj(this._indicator()?.recentScroll);
        if (adj)
            adj.value = fraction * Math.max(0, adj.upper - adj.page_size);
    }

    // What the app's Reload does, without being the app.
    ReloadBridge() {
        Main.extensionManager.lookup('memora-bridge@memora.github.io')?.stateObj?.reload();
    }

    // Stands in for a click on a row's pin button.
    PinIndicatorItem(label) {
        const item = this._menuItems().find(i => i.label.text === label);
        if (!item?.memoraPin)
            return false;
        item.memoraPin.emit('clicked', 1);
        return true;
    }



    OpenIndicator(open) {
        const ind = this._indicator();
        if (ind)
            open ? ind.menu.open() : ind.menu.close();
    }

    // Stands in for a mouse click (pointer injection does not reach the
    // headless Shell).
    ActivateIndicatorItem(label) {
        const item = this._menuItems().find(i => i.label.text === label);
        if (!item)
            return false;
        item.activate(null);
        return true;
    }

    GetClipboardTextAsync(_p, invocation) {
        St.Clipboard.get_default().get_text(St.ClipboardType.CLIPBOARD, (_c, text) =>
            invocation.return_value(new GLib.Variant('(s)', [text ?? ''])));
    }
}
