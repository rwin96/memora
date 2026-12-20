#!/usr/bin/env python3
"""A paste target for tests/x11/e2e.sh: one text field that records what it
holds and which keys reached it, in a JSON file.

    target.py STATE_FILE [--class NAME] [--title TITLE]

--class sets the X11 WM_CLASS (e.g. "kitty" to look like a terminal).
"""
import argparse
import json

import gi

gi.require_version("Gdk", "4.0")
gi.require_version("Gtk", "4.0")
from gi.repository import Gdk, GLib, Gtk  # noqa: E402

ap = argparse.ArgumentParser()
ap.add_argument("state")
ap.add_argument("--class", dest="cls", default="paste-target")
ap.add_argument("--title", default="Paste Target")
args = ap.parse_args()

GLib.set_prgname(args.cls)
Gtk.init()
keys = []
entry = Gtk.Entry()


def save(*_):
    with open(args.state, "w") as f:
        json.dump({"text": entry.get_text(), "keys": keys}, f)


def on_key(_ctl, keyval, _code, state):
    mods = [n for n, m in (("ctrl", Gdk.ModifierType.CONTROL_MASK),
                           ("shift", Gdk.ModifierType.SHIFT_MASK)) if state & m]
    keys.append("+".join(mods + [Gdk.keyval_name(Gdk.keyval_to_lower(keyval)) or "?"]))
    save()
    return False


ctl = Gtk.EventControllerKey()
ctl.set_propagation_phase(Gtk.PropagationPhase.CAPTURE)
ctl.connect("key-pressed", on_key)
win = Gtk.Window(title=args.title, default_width=500, default_height=120)
win.add_controller(ctl)
win.set_child(entry)
entry.connect("changed", save)
win.connect("close-request", lambda *_: loop.quit())
win.present()
save()
loop = GLib.MainLoop()
loop.run()
