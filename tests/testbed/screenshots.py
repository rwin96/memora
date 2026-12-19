"""Captures UI screenshots in the headless testbed for visual review.

    tests/testbed/run-e2e.sh tests/testbed/screenshots.py   (writes to $MEMORA_SHOTS)
"""
import os
import subprocess
import sys
import time

sys.path.insert(0, os.path.dirname(__file__))
import e2e  # noqa: E402
from gi.repository import GLib  # noqa: E402

OUT = os.environ.get("MEMORA_SHOTS", os.path.join(e2e.T, "shots"))


def shot(name):
    time.sleep(0.5)  # let animations settle
    path = os.path.join(OUT, name + ".png")
    e2e.call("org.gnome.Shell", "/io/github/memora/TestProbe", "io.github.memora.TestProbe",
             "Screenshot", GLib.Variant("(s)", (path,)))
    print("wrote", path, flush=True)


def main():
    os.makedirs(OUT, exist_ok=True)
    try:
        e2e.setup()
        kb = e2e.Keyboard()
        kb.combo("shift")
        for text in [
            "def greet(name):\n    return f\"Hello, {name}!\"\n\nprint(greet(\"Memora\"))",
            "https://github.com/memora/memora/blob/main/README.md#install",
            "سلام! جلسه فردا ساعت ۱۰ صبح برگزار می‌شود. لطفاً گزارش پروژه را همراه داشته باشید.",
            "kubectl get pods -n production --watch",
            "#A496FF",
            "~/Projects/memora/crates/memora-app/src/popup.rs",
        ]:
            e2e.copy_text(kb, text)
            time.sleep(0.4)
        e2e.app_action(e2e.SOURCE_ID, "copy-image")
        time.sleep(1.0)
        e2e.copy_text(kb, "docker compose up -d --build")
        time.sleep(0.4)

        e2e.open_popup(kb)
        for _ in range(5):
            kb.combo("down")
        kb.combo("ctrl", "p")  # pin the Persian item
        for _ in range(5):
            kb.combo("up")
        shot("01-popup-light")
        kb.type("pod")
        shot("02-popup-search")
        kb.combo("ctrl", "e")
        shot("03-editor")
        kb.combo("esc")
        time.sleep(0.3)
        kb.type("zzz")
        shot("04-no-results")
        kb.combo("ctrl", "comma")
        shot("05-preferences")
        kb.combo("esc")
        kb.combo("esc")
        time.sleep(0.5)
        subprocess.run(["gsettings", "set", "org.gnome.desktop.interface", "color-scheme", "prefer-dark"], check=True)
        e2e.open_popup(kb)
        shot("06-popup-dark")
        kb.combo("down")  # the image row
        kb.combo("ctrl", "space")
        time.sleep(1.0)
        shot("07-image-preview-dark")
        kb.combo("esc")
        time.sleep(0.4)
        kb.combo("Menu")
        shot("08-popup-item-menu-dark")
        kb.combo("esc")
        kb.combo("esc")
        time.sleep(0.5)
        e2e.open_popup(kb)
        # newest first: docker, image, path, colour, kubectl, Persian, link, code
        for name, downs in [("16-dark-image", 1), ("17-dark-path", 1), ("18-dark-color", 1),
                            ("19-dark-persian", 2), ("20-dark-link", 1), ("21-dark-code", 1)]:
            for _ in range(downs):
                kb.combo("down")
            time.sleep(0.5)
            shot(name)
        kb.combo("right")  # edit the code item inline
        time.sleep(0.6)
        kb.combo("shift", "ret")
        kb.type("# edited inline")
        time.sleep(0.4)
        shot("22-dark-editing")
        kb.combo("esc")  # leave the editor without saving
        time.sleep(0.4)
        kb.combo("up"); kb.combo("up")  # the Persian item
        time.sleep(0.4)
        kb.combo("right")
        time.sleep(0.6)
        shot("23-dark-editing-persian")
        kb.combo("esc")
        time.sleep(0.3)
        kb.combo("esc")
        time.sleep(0.5)

        subprocess.run(["gsettings", "set", "org.gnome.desktop.interface", "color-scheme", "default"], check=True)
        subprocess.run([os.environ["MEMORA_APP"]], env={**os.environ, **e2e.CLIENT_ENV}, timeout=10)
        e2e.wait(lambda: e2e.focus_title() == "Clipboard History", 5, "library")
        time.sleep(0.8)
        shot("09-library-text")
        kb.combo("down"); kb.combo("down"); kb.combo("down")  # Persian item
        shot("10-library-persian")
        kb.combo("up"); kb.combo("up")  # the image
        shot("11-library-image")
        kb.combo("alt", "4")
        shot("12-library-pinned-filter")
        kb.combo("alt", "1")
        kb.type("zzzz")
        shot("13-library-no-results")
        kb.combo("esc")
        e2e.app_set_state(e2e.MEMORA_ID, "capture-paused", GLib.Variant("b", True))
        shot("14-library-paused-banner")
        e2e.app_set_state(e2e.MEMORA_ID, "capture-paused", GLib.Variant("b", False))
        subprocess.run(["gsettings", "set", "org.gnome.desktop.interface", "color-scheme", "prefer-dark"], check=True)
        shot("15-library-dark")
    finally:
        e2e.teardown()


if __name__ == "__main__":
    main()
