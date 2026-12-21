// Memora Bridge — loader.
//
// The GNOME Shell reads an extension's extension.js once per login, so a
// change to it only takes effect after logging out. This file is therefore
// kept small and should rarely change: all of the bridge (clipboard, top-bar
// panel, shortcut, paste) is in core.js, which this file loads from a fresh
// copy each time (a module is loaded once per file name). After an update,
// the app calls Reload on the bridge and the new core.js and core.css take
// over in place, without logging out.

import Gio from 'gi://Gio';
import GLib from 'gi://GLib';

import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';

export default class MemoraBridgeExtension extends Extension {
    enable() {
        this._generation = (this._generation ?? 0) + 1;
        this._load(this._generation);
    }

    disable() {
        this._generation++;
        this._stopCore();
    }

    // Called by core.js (the Reload D-Bus method).
    reload() {
        this._stopCore();
        this._generation++;
        this._load(this._generation);
    }

    _stopCore() {
        try {
            this._core?.disable();
        } catch (e) {
            console.error(`Memora Bridge: disabling core failed: ${e}`);
        }
        this._core = null;
    }

    async _load(generation) {
        // GJS keeps a module once loaded from a file (GNOME 46 even ignores a
        // query string in the URI), so load a copy under a new name, in the
        // user's private runtime folder. The copy is removed once loaded.
        let module = null;
        let copy = null;
        try {
            const dir = GLib.build_filenamev([GLib.get_user_runtime_dir(), 'memora']);
            GLib.mkdir_with_parents(dir, 0o700);
            copy = Gio.File.new_for_path(
                GLib.build_filenamev([dir, `core-${GLib.get_monotonic_time()}.js`]));
            Gio.File.new_for_path(GLib.build_filenamev([this.path, 'core.js']))
                .copy(copy, Gio.FileCopyFlags.OVERWRITE, null, null);
            module = await import(copy.get_uri());
        } catch (e) {
            console.error(`Memora Bridge: could not load core.js: ${e}`);
        }
        try {
            copy?.delete(null);
        } catch (e) {}
        if (generation !== this._generation)
            return; // disabled meanwhile
        // A broken update must not leave GNOME without the bridge: keep
        // running the code that was loaded before.
        for (const m of [module, this._module]) {
            if (!m)
                continue;
            try {
                const core = new m.Bridge(this);
                core.enable();
                this._core = core;
                this._module = m;
                return;
            } catch (e) {
                console.error(`Memora Bridge: could not start core.js: ${e}`);
            }
        }
    }
}
