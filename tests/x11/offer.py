#!/usr/bin/env python3
"""Puts several formats on the X11 clipboard at once, like real apps do
(xclip offers only one). Keeps owning the clipboard for a few seconds.

    offer.py [--text TEXT] [--image FILE MIME] [--seconds N]

A browser's "Copy image" is --text <its URL> --image <the picture>; a
spreadsheet's copied cells are --text <the cells> --image <a bitmap>.
"""
import argparse

import gi

gi.require_version("Gdk", "4.0")
gi.require_version("Gtk", "4.0")
from gi.repository import Gdk, GLib, Gtk  # noqa: E402

ap = argparse.ArgumentParser()
ap.add_argument("--text")
ap.add_argument("--image", nargs=2, metavar=("FILE", "MIME"))
ap.add_argument("--seconds", type=float, default=4)
args = ap.parse_args()

Gtk.init()
providers = []
if args.image:
    with open(args.image[0], "rb") as f:
        providers.append(Gdk.ContentProvider.new_for_bytes(args.image[1], GLib.Bytes.new(f.read())))
if args.text is not None:
    providers.append(
        Gdk.ContentProvider.new_for_bytes("text/plain;charset=utf-8", GLib.Bytes.new(args.text.encode()))
    )
Gdk.Display.get_default().get_clipboard().set_content(Gdk.ContentProvider.new_union(providers))
loop = GLib.MainLoop()
GLib.timeout_add(int(args.seconds * 1000), loop.quit)
loop.run()
