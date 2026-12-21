// Memora Bridge — loader.
//
// The GNOME Shell reads an extension's extension.js once per login, so a
// change to it only takes effect after logging out. This file is therefore
// kept small and should rarely change: all of the bridge (clipboard, top-bar
// panel, shortcut, paste) is in core.js, which this file loads under a fresh
// URI each time. After an update, the app calls Reload on the bridge and the
// new core.js and core.css take over in place, without logging out.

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
        // A new query string makes GJS load the file again instead of reusing
        // the module it already has.
        const uri = `${GLib.filename_to_uri(GLib.build_filenamev([this.path, 'core.js']), null)}` +
            `?load=${GLib.get_monotonic_time()}`;
        let module = null;
        try {
            module = await import(uri);
        } catch (e) {
            console.error(`Memora Bridge: could not load core.js: ${e}`);
        }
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
