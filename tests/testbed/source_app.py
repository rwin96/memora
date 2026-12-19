#!/usr/bin/env python3
"""Stand-in for an ordinary application in the e2e testbed.

Window titled "Source" with a text view. Copy/paste happen through real
keystrokes injected by the harness; the GActions below only prepare state or
place clipboard content that cannot be produced by typing (image, secret).
The entry text is mirrored to $SOURCE_STATE so the harness can verify pastes.
"""
import json, os, sys
import gi
gi.require_version("Gtk", "4.0")
gi.require_version("Gdk", "4.0")
from gi.repository import Gdk, Gio, GLib, Gtk

STATE = os.environ["SOURCE_STATE"]


class Source(Gtk.Application):
    def __init__(self):
        super().__init__(application_id="io.github.memora.TestSource")
        for name, ptype, cb in (("set-text", "s", self._set_text), ("copy-image", None, self._copy_image),
                                ("copy-secret", None, self._copy_secret)):
            act = Gio.SimpleAction.new(name, GLib.VariantType(ptype) if ptype else None)
            act.connect("activate", cb)
            self.add_action(act)

    def do_activate(self):
        self.win = Gtk.ApplicationWindow(application=self, title="Source", default_width=500, default_height=200)
        # TextView, not Entry: GtkEntryBuffer caps text at 65535 chars.
        self.view = Gtk.TextView(margin_top=20, margin_start=20, margin_end=20)
        self.buf = self.view.get_buffer()
        self.buf.connect("changed", lambda *_: self._dump())
        self.win.set_child(self.view)
        self.win.present()
        self._dump()

    def _dump(self):
        with open(STATE + ".tmp", "w") as fh:
            json.dump({"entry": self.buf.get_text(self.buf.get_start_iter(), self.buf.get_end_iter(), False)}, fh, ensure_ascii=False)
        os.replace(STATE + ".tmp", STATE)

    def _set_text(self, _a, v):
        self.buf.set_text(v.get_string())
        # Pre-select so the harness's real Ctrl+C copies everything.
        self.buf.select_range(self.buf.get_start_iter(), self.buf.get_end_iter())
        self.view.grab_focus()

    def _copy_image(self, *_):
        w, h = 32, 16
        data = GLib.Bytes.new(bytes([220, 40, 40, 255]) * (w * h))
        tex = Gdk.MemoryTexture.new(w, h, Gdk.MemoryFormat.R8G8B8A8, data, w * 4)
        # Offer PNG bytes like browsers/screenshot tools do.
        png = tex.save_to_png_bytes()
        self.win.get_clipboard().set_content(Gdk.ContentProvider.new_for_bytes("image/png", png))

    def _copy_secret(self, *_):
        prov = Gdk.ContentProvider.new_union([
            Gdk.ContentProvider.new_for_bytes("x-kde-passwordManagerHint", GLib.Bytes.new(b"secret")),
            Gdk.ContentProvider.new_for_bytes("text/plain;charset=utf-8", GLib.Bytes.new(b"hunter2-secret")),
        ])
        self.win.get_clipboard().set_content(prov)


sys.exit(Source().run([]))
