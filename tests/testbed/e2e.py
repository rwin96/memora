"""Memora end-to-end test (run via run-e2e.sh, never directly).

Drives a real headless GNOME Shell 50 with the Memora Bridge extension, the
Memora PoC app and a stand-in "Source" app. All keyboard input is injected as
real key events through Mutter's RemoteDesktop API, so the global shortcut,
focus handling, copy (Ctrl+C) and paste (Ctrl+V) go through the same paths
as for a user.
"""
import json
import re
import sqlite3
import os
import shutil
import signal
import statistics
import subprocess
import sys
import time

from gi.repository import Gio, GLib

T = os.environ["MEMORA_TESTBED"]
ROOT = os.environ["MEMORA_ROOT"]
WL = f"memora-e2e-{os.getpid()}"
BRIDGE_UUID = "memora-bridge@memora.github.io"
PROBE_UUID = "memora-testprobe@memora.github.io"
MEMORA_STATE = os.path.join(T, "memora-state.json")
SOURCE_STATE = os.path.join(T, "source-state.json")
SOURCE_ID = "io.github.memora.TestSource"
MEMORA_ID = "io.github.memora.Memora"

KS = dict(Page_Down=0xFF56, Menu=0xFF67, F10=0xFFC7, comma=0x2C, space=0x20, super=0xFFEB, shift=0xFFE1, ctrl=0xFFE3, alt=0xFFE9, Delete=0xFFFF, ret=0xFF0D, esc=0xFF1B, down=0xFF54, up=0xFF52, right=0xFF53)

bus = Gio.bus_get_sync(Gio.BusType.SESSION)
procs = []
results = []


# ---- helpers ----------------------------------------------------------------

def call(name, path, iface, method, params=None, reply=None, timeout=5000):
    out = bus.call_sync(name, path, iface, method, params,
                        GLib.VariantType(reply) if reply else None,
                        Gio.DBusCallFlags.NONE, timeout, None)
    return out.unpack() if out else None


def wait(pred, timeout=10.0, what="condition"):
    end = time.monotonic() + timeout
    last = None
    while time.monotonic() < end:
        try:
            last = pred()
            if last:
                return last
        except (GLib.Error, FileNotFoundError, json.JSONDecodeError, KeyError, TypeError):
            pass
        time.sleep(0.02)
    try:  # what the screen looked like, to tell a slow machine from a bug
        st = probe()
        seen = f" (focus: {st['focus'] and st['focus']['title']!r}, windows: " \
            f"{[w['title'] for w in st['windows']]})"
    except Exception:  # noqa: BLE001 - diagnostics only
        seen = ""
    raise TimeoutError(f"timed out waiting for {what}{seen}")


def check(name, ok, detail=""):
    results.append((name, bool(ok), detail))
    print(f"  [{'PASS' if ok else 'FAIL'}] {name}{(' — ' + detail) if detail else ''}", flush=True)


def probe():
    return json.loads(call("org.gnome.Shell", "/io/github/memora/TestProbe",
                           "io.github.memora.TestProbe", "GetState", reply="(s)")[0])


def probe_clipboard_text():
    return call("org.gnome.Shell", "/io/github/memora/TestProbe",
                "io.github.memora.TestProbe", "GetClipboardText", reply="(s)")[0]


def focus_title():
    f = probe()["focus"]
    return f and f["title"]


def memora():
    with open(MEMORA_STATE) as fh:
        return json.load(fh)


def source_entry():
    with open(SOURCE_STATE) as fh:
        return json.load(fh)["entry"]


def app_action(app_id, action, param=None):
    params = [param] if param is not None else []
    call(app_id, "/" + app_id.replace(".", "/"), "org.freedesktop.Application", "ActivateAction",
         GLib.Variant("(sava{sv})", (action, params, {})))


def app_set_state(app_id, action, value):
    call(app_id, "/" + app_id.replace(".", "/"), "org.gtk.Actions", "SetState",
         GLib.Variant("(sva{sv})", (action, value, {})))


class Keyboard:
    def __init__(self):
        path = call("org.gnome.Mutter.RemoteDesktop", "/org/gnome/Mutter/RemoteDesktop",
                    "org.gnome.Mutter.RemoteDesktop", "CreateSession", reply="(o)")[0]
        self.path = path
        call("org.gnome.Mutter.RemoteDesktop", path, "org.gnome.Mutter.RemoteDesktop.Session", "Start")

    def _key(self, keysym, pressed):
        call("org.gnome.Mutter.RemoteDesktop", self.path, "org.gnome.Mutter.RemoteDesktop.Session",
             "NotifyKeyboardKeysym", GLib.Variant("(ub)", (keysym, pressed)))

    def switch_layout(self):
        """Super+Space held long enough for GNOME's layout switcher to show."""
        self._key(KS["super"], True)
        self._key(KS["space"], True)
        self._key(KS["space"], False)
        time.sleep(0.8)
        self._key(KS["super"], False)
        time.sleep(0.4)

    def _rd(self, method, params):
        call("org.gnome.Mutter.RemoteDesktop", self.path, "org.gnome.Mutter.RemoteDesktop.Session",
             method, params)

    def click_at(self, x, y):
        """Left click at (x, y): the pointer goes to the top-left corner (a
        big move clamps there; hot corners are off), then over in small steps,
        which pointer acceleration leaves as they are."""
        self._rd("NotifyPointerMotionRelative", GLib.Variant("(dd)", (-10000.0, -10000.0)))
        time.sleep(0.1)
        dx, dy = float(x), float(y)
        steps = int(max(dx, dy) // 10) + 1
        for _ in range(steps):
            self._rd("NotifyPointerMotionRelative", GLib.Variant("(dd)", (dx / steps, dy / steps)))
        time.sleep(0.4)
        self._rd("NotifyPointerButton", GLib.Variant("(ib)", (0x110, True)))  # BTN_LEFT
        self._rd("NotifyPointerButton", GLib.Variant("(ib)", (0x110, False)))
        time.sleep(0.05)

    def combo(self, *names):
        syms = [KS[n] if n in KS else ord(n) for n in names]
        for s in syms:
            self._key(s, True)
        for s in reversed(syms):
            self._key(s, False)
        time.sleep(0.05)

    def type(self, text):
        for ch in text:
            self.combo(ch)


def spawn(args, env_extra, log_name):
    env = dict(os.environ, **env_extra)
    log = open(os.path.join(T, log_name), "w")
    p = subprocess.Popen(args, env=env, stdout=log, stderr=subprocess.STDOUT, start_new_session=True)
    procs.append(p)
    return p


def teardown():
    for p in reversed(procs):
        if p.poll() is None:
            os.killpg(p.pid, signal.SIGTERM)
    for p in procs:
        try:
            p.wait(5)
        except subprocess.TimeoutExpired:
            os.killpg(p.pid, signal.SIGKILL)


# ---- setup ------------------------------------------------------------------

def setup():
    ext_dir = os.path.join(os.environ["XDG_DATA_HOME"], "gnome-shell", "extensions")
    os.makedirs(ext_dir)
    shutil.copytree(os.path.join(ROOT, "extension", BRIDGE_UUID), os.path.join(ext_dir, BRIDGE_UUID))
    shutil.copytree(os.path.join(ROOT, "tests", "testbed", PROBE_UUID), os.path.join(ext_dir, PROBE_UUID))
    subprocess.run(["glib-compile-schemas", os.path.join(ext_dir, BRIDGE_UUID, "schemas")], check=True)
    for k, v in (("disable-user-extensions", "false"),
                 ("enabled-extensions", f"['{BRIDGE_UUID}', '{PROBE_UUID}']"),
                 ("welcome-dialog-last-shown-version", "'999'")):
        subprocess.run(["gsettings", "set", "org.gnome.shell", k, v], check=True)
    subprocess.run(["gsettings", "set", "org.gnome.desktop.input-sources", "sources",
                    "[('xkb', 'us'), ('xkb', 'ir')]"], check=True)
    # The tests' virtual pointer must not open the overview at the top-left.
    subprocess.run(["gsettings", "set", "org.gnome.desktop.interface", "enable-hot-corners",
                    "false"], check=True)
    # Stock GNOME default (Ubuntu ships true): placement must come from the bridge.
    subprocess.run(["gsettings", "set", "org.gnome.mutter", "center-new-windows", "false"], check=True)

    # A fake default browser that records what it is asked to open.
    apps = os.path.join(os.environ["XDG_DATA_HOME"], "applications")
    os.makedirs(apps, exist_ok=True)
    browser = os.path.join(T, "browser.sh")
    with open(browser, "w") as f:
        f.write(f'#!/bin/sh\nprintf "%s\\n" "$@" >>"{OPENED}"\n')
    os.chmod(browser, 0o755)
    with open(os.path.join(apps, "test-browser.desktop"), "w") as f:
        f.write("[Desktop Entry]\nType=Application\nName=Test Browser\nNoDisplay=true\n"
                f"Exec={browser} %u\nMimeType=x-scheme-handler/http;x-scheme-handler/https;\n")
    os.makedirs(os.environ["XDG_CONFIG_HOME"], exist_ok=True)
    with open(os.path.join(os.environ["XDG_CONFIG_HOME"], "mimeapps.list"), "w") as f:
        f.write("[Default Applications]\nx-scheme-handler/http=test-browser.desktop\n"
                "x-scheme-handler/https=test-browser.desktop\n")

    spawn(["gnome-shell", "--headless", "--wayland", "--no-x11", "--wayland-display", WL,
           "--virtual-monitor", "1600x900"], {}, "gnome-shell.log")
    wait(lambda: probe(), 30, "headless GNOME Shell + probe extension")
    wait(lambda: not probe()["overview_visible"], 10, "startup overview to close")

    start_memora()
    spawn([sys.executable, "-I", os.path.join(ROOT, "tests", "testbed", "source_app.py")],
          CLIENT_ENV, "source.log")
    wait(lambda: focus_title() == "Source", 15, "Source window to get focus")


OPENED = os.path.join(T, "opened.txt")


def opened():
    try:
        with open(OPENED) as f:
            return f.read().split()
    except FileNotFoundError:
        return []


CLIENT_ENV = {"WAYLAND_DISPLAY": WL, "GDK_BACKEND": "wayland", "GSK_RENDERER": "cairo",
              "MEMORA_TEST_STATE": MEMORA_STATE, "SOURCE_STATE": SOURCE_STATE}
memora_proc = None


def start_memora():
    global memora_proc
    if os.path.exists(MEMORA_STATE):
        os.remove(MEMORA_STATE)
    # Like "Start at login": no window on launch.
    memora_proc = spawn([os.environ["MEMORA_APP"], "--background"], CLIENT_ENV, "memora.log")
    wait(lambda: memora()["bridge_available"] or None, 15, "Memora app to subscribe to the bridge")


def stop_memora():
    os.killpg(memora_proc.pid, signal.SIGTERM)
    memora_proc.wait(10)
    procs.remove(memora_proc)


def indicator():
    return json.loads(call("org.gnome.Shell", "/io/github/memora/TestProbe",
                           "io.github.memora.TestProbe", "GetIndicator", reply="(s)")[0])


def bridge(method, params=None, reply=None):
    return call("org.gnome.Shell", "/io/github/memora/Bridge", "io.github.memora.Bridge1",
                method, params, reply)


def entry_texts():
    return [e["text"] for e in memora()["entries"]]


def copy_text(kb, text):
    app_action(SOURCE_ID, "set-text", GLib.Variant("s", text))
    wait(lambda: source_entry() == text, 5, "source text")
    kb.combo("ctrl", "c")  # text is pre-selected by the source app


def open_popup(kb):
    t0 = time.monotonic_ns() // 1000
    kb.combo("super", "shift", "v")
    wait(lambda: focus_title() == "Memora", 5, "popup focus")
    st = probe()
    t1 = next(e["t_us"] for e in reversed(st["focus_log"]) if e["title"] == "Memora")
    return (t1 - t0) / 1000.0, st


# ---- scenarios -------------------------------------------------------------

def run():
    setup()
    kb = Keyboard()
    # A freshly mapped window that has never received input cannot set the
    # selection (Mutter validates the input serial). Real users always have
    # interacted with the window first; emulate that once.
    kb.combo("shift")
    caps = call("org.gnome.Shell", "/io/github/memora/Bridge", "io.github.memora.Bridge1",
                "GetCapabilities", reply="(a{sv})")[0]
    check("bridge exposes capabilities, shortcut registered",
          caps["shortcut_registered"] and caps["bridge_version"] == 5, f"shortcut={caps['shortcut']}")

    print("\n== capture ==")
    hello = "hello world from memora"
    copy_text(kb, hello)
    st = wait(lambda: (m := memora())["entries"] and m["entries"][0]["text"] == hello and m, 5, "text capture")
    check("text captured after real Ctrl+C in another app", True)
    check("source app recorded", st["entries"][0]["source_app"] == SOURCE_ID, st["entries"][0]["source_app"])

    persian = "سلام دنیا — یادداشت ۱۲۳ with English"
    copy_text(kb, persian)
    wait(lambda: memora()["entries"][0]["text"] == persian, 5, "persian capture")
    check("Persian/mixed-direction text captured byte-exact", True)

    copy_text(kb, hello)
    wait(lambda: memora()["entries"][0]["text"] == hello, 5, "dup move-to-top")
    check("duplicate copy moves existing entry to top (no new record)", len(memora()["entries"]) == 2)

    app_action(SOURCE_ID, "copy-image")
    try:
        wait(lambda: any(t.startswith("image/") for t in probe()["clipboard_mimetypes"]), 5, "image offer")
    except TimeoutError:
        raise TimeoutError(f"image never offered; clipboard has {probe()['clipboard_mimetypes']}")
    m = wait(lambda: (m := memora())["entries"][0]["kind"] == "image" and m, 5, "image capture")
    img = m["entries"][0]
    mode = os.stat(img["path"]).st_mode & 0o777
    leftovers = [f for f in os.listdir(os.path.join(GLib.get_user_runtime_dir(), "memora"))
                 if f.startswith("capture-")] if os.path.isdir(
        os.path.join(GLib.get_user_runtime_dir(), "memora")) else []
    check("image captured as " + img["mime"], img["mime"] == "image/png")
    check("image dimensions and thumbnail stored", img["width"] == 32 and img["thumbnail"]
          and os.path.exists(img["thumbnail"]), f"width={img['width']}")
    check("image asset is private (0600) and hand-over file removed", mode == 0o600 and not leftovers,
          f"mode={oct(mode)} leftovers={len(leftovers)}")

    n = len(memora()["entries"])
    app_action(SOURCE_ID, "copy-secret")
    wait(lambda: "x-kde-passwordManagerHint" in probe()["clipboard_mimetypes"], 5, "secret on clipboard")
    time.sleep(0.8)
    raw = open(MEMORA_STATE).read()
    check("password-manager hint: content not captured", len(memora()["entries"]) == n and "hunter2" not in raw)

    print("\n== top-bar icon ==")
    ind = wait(lambda: (i := indicator())["visible"] and len(i["items"]) >= 3 and i, 5, "top-bar icon")
    labels = [x["label"] for x in ind["items"]]
    check("top-bar icon shows the recent copies, newest first", labels[0].startswith("Image ") and labels[1] == hello,
          f"{labels}")
    check("…each row with a pin button", all(x["pin_button"] for x in ind["items"]))
    check("Persian text listed intact", persian in labels)
    check("image item shows its thumbnail", "thumbnails" in (ind["items"][0]["icon"] or ""),
          ind["items"][0]["icon"] or "no icon")
    call("org.gnome.Shell", "/io/github/memora/TestProbe", "io.github.memora.TestProbe",
         "OpenIndicator", GLib.Variant("(b)", (True,)))
    time.sleep(0.6)
    call("org.gnome.Shell", "/io/github/memora/TestProbe", "io.github.memora.TestProbe",
         "Screenshot", GLib.Variant("(s)", (os.path.join(os.environ["MEMORA_TESTBED"], "indicator.png"),)))
    ok = call("org.gnome.Shell", "/io/github/memora/TestProbe", "io.github.memora.TestProbe",
              "ActivateIndicatorItem", GLib.Variant("(s)", (persian,)), "(b)")[0]
    wait(lambda: probe_clipboard_text() == persian, 5, "copy from the top-bar menu")
    check("choosing an item in the menu copies it", ok and probe_clipboard_text() == persian)
    wait(lambda: memora()["entries"][0]["text"] == persian, 5, "copied item to the top")
    wait(lambda: indicator()["items"][0]["label"] == persian, 5, "menu follows history")
    check("menu follows the history (copied item moves to the top)", True)
    app_set_state(MEMORA_ID, "show-indicator", GLib.Variant("b", False))
    wait(lambda: not indicator()["visible"], 5, "icon hidden")
    check("Preferences switch hides the icon", True)
    app_set_state(MEMORA_ID, "show-indicator", GLib.Variant("b", True))
    wait(lambda: indicator()["visible"], 5, "icon shown")
    check("…and shows it again", True)
    stop_memora()
    wait(lambda: not indicator()["visible"], 5, "icon gone with the app")
    check("icon disappears when Memora quits", True)
    start_memora()
    wait(lambda: indicator()["visible"] and len(indicator()["items"]) >= 3, 10, "icon back")
    check("icon comes back when Memora starts", True)
    # Put the history back in the order the popup tests below expect.
    for label in (hello, labels[0]):
        call("org.gnome.Shell", "/io/github/memora/TestProbe", "io.github.memora.TestProbe",
             "ActivateIndicatorItem", GLib.Variant("(s)", (label,)), "(b)")
        wait(lambda: indicator()["items"][0]["label"] == label, 5, "order restored")

    print("\n== popup, shortcut, focus ==")
    app_action(SOURCE_ID, "set-text", GLib.Variant("s", ""))
    wait(lambda: source_entry() == "", 5, "cleared entry")
    cold_ms, st = open_popup(kb)
    pop = next(w for w in st["windows"] if w["title"] == "Memora")
    wa, r = st["work_area"], pop["rect"]
    dx = abs((r["x"] + r["width"] / 2) - (wa["x"] + wa["width"] / 2))
    dy = abs((r["y"] + r["height"] / 2) - (wa["y"] + wa["height"] / 2))
    check("global shortcut opens popup with keyboard focus", True, f"first open {cold_ms:.0f} ms")
    check("popup centered on monitor work area", dx <= 2 and dy <= 2, f"rect={r} work_area={wa}")
    check("popup kept above other windows", pop["above"])

    kb.type("hello")
    kb.combo("ret")
    wait(lambda: focus_title() == "Source", 5, "focus back to Source")
    check("Enter closes popup and focus returns to previous app", True)
    wait(lambda: probe_clipboard_text() == hello, 5, "clipboard updated")
    check("selected item is on the system clipboard", True)
    time.sleep(0.5)
    check("no automatic paste into the previous app", source_entry() == "", repr(source_entry()))
    check("own clipboard write not re-captured (no recursion)", len(memora()["entries"]) == n)
    kb.combo("ctrl", "v")
    wait(lambda: source_entry() == hello, 5, "user paste")
    check("user's own Ctrl+V pastes the selected item", True)

    print("\n== paste after choosing ==")
    app_set_state(MEMORA_ID, "paste-on-copy", GLib.Variant("b", True))
    app_action(SOURCE_ID, "set-text", GLib.Variant("s", ""))
    wait(lambda: source_entry() == "", 5, "cleared entry")
    open_popup(kb)
    kb.combo("ret")  # hello is the newest item
    wait(lambda: focus_title() == "Source", 5, "focus back to Source")
    wait(lambda: source_entry() == hello, 5, "Memora pastes")
    check("on: choosing in the popup pastes into the previous app", source_entry() == hello)
    app_action(SOURCE_ID, "set-text", GLib.Variant("s", ""))
    wait(lambda: source_entry() == "", 5, "cleared entry")
    kb.switch_layout()  # Persian
    app_action(MEMORA_ID, "toggle-popup")  # the shortcut's "v" can't be injected in Persian
    wait(lambda: focus_title() == "Memora", 5, "popup focus")
    kb.combo("ret")
    wait(lambda: source_entry() == hello, 5, "Memora pastes under Persian")
    check("…also while the Persian layout is active", source_entry() == hello)
    kb.switch_layout()  # back to English
    app_action(SOURCE_ID, "set-text", GLib.Variant("s", ""))
    wait(lambda: source_entry() == "", 5, "cleared entry")
    call("org.gnome.Shell", "/io/github/memora/TestProbe", "io.github.memora.TestProbe",
         "ActivateIndicatorItem", GLib.Variant("(s)", (hello,)), "(b)")
    wait(lambda: source_entry() == hello, 5, "paste from the top-bar menu")
    check("…and when choosing in the top-bar menu", source_entry() == hello)
    app_set_state(MEMORA_ID, "paste-on-copy", GLib.Variant("b", False))
    app_action(SOURCE_ID, "set-text", GLib.Variant("s", ""))
    wait(lambda: source_entry() == "", 5, "cleared entry")

    # Order is now [hello, image, persian]: Down once selects the image.
    open_popup(kb)
    kb.combo("down")
    kb.combo("ret")
    wait(lambda: focus_title() == "Source", 5, "focus back after image select")
    wait(lambda: "image/png" in probe()["clipboard_mimetypes"], 5, "image on clipboard")
    check("keyboard navigation + image copied back to clipboard", True)

    before = probe()["clipboard_mimetypes"]
    open_popup(kb)
    kb.combo("esc")
    wait(lambda: focus_title() == "Source", 5, "escape closes")
    check("Escape closes popup without touching the clipboard", probe()["clipboard_mimetypes"] == before)

    call("org.gnome.Shell", "/io/github/memora/TestProbe", "io.github.memora.TestProbe", "ShowOverview")
    wait(lambda: probe()["overview_visible"], 5, "overview shown")
    open_popup(kb)
    check("shortcut works from the Activities overview", not probe()["overview_visible"])
    kb.combo("esc")
    wait(lambda: focus_title() == "Source", 5, "escape from overview case")

    samples = []
    for _ in range(10):
        ms, _st = open_popup(kb)
        samples.append(ms)
        kb.combo("esc")
        wait(lambda: focus_title() == "Source", 5, "close")
        time.sleep(0.15)
    med, worst = statistics.median(samples), max(samples)
    check("warm popup open < 150 ms (keypress → focused, headless/software)", med < 150,
          f"median {med:.0f} ms, max {worst:.0f} ms")

    print("\n== open links ==")
    link = "https://example.org/memora?lang=fa"
    copy_text(kb, link)
    wait(lambda: entry_texts()[0] == link, 5, "link captured")
    _ms, st = open_popup(kb)
    r = next(w for w in st["windows"] if w["title"] == "Memora")["rect"]
    time.sleep(0.4)
    kb.click_at(r["x"] + 420, r["y"] + 288)  # the blue link in the preview
    wait(lambda: link in opened(), 5, "browser asked to open the link")
    check("clicking the blue link in the preview opens it in the browser",
          opened() == [link], repr(opened()))
    wait(lambda: focus_title() != "Memora", 5, "popup closed")
    check("…and closes the popup", focus_title() != "Memora", focus_title())
    open_popup(kb)
    kb.combo("shift", "Delete")  # put the history back as the next tests expect
    wait(lambda: entry_texts()[0] != link, 5, "link deleted")
    kb.combo("esc")
    wait(lambda: focus_title() == "Source", 5, "close")

    print("\n== privacy & robustness ==")
    app_set_state(MEMORA_ID, "capture-paused", GLib.Variant("b", True))
    time.sleep(0.2)
    n = len(memora()["entries"])
    copy_text(kb, "copied while paused")
    time.sleep(0.8)
    check("pause: nothing captured while paused", len(memora()["entries"]) == n)
    app_set_state(MEMORA_ID, "capture-paused", GLib.Variant("b", False))
    time.sleep(0.2)

    subprocess.run(["gnome-extensions", "disable", BRIDGE_UUID], check=True)
    time.sleep(0.5)
    subprocess.run(["gnome-extensions", "enable", BRIDGE_UUID], check=True)
    time.sleep(0.5)
    after = "captured after bridge restart"
    copy_text(kb, after)
    wait(lambda: memora()["entries"][0]["text"] == after, 5, "capture after re-enable")
    check("app re-subscribes after bridge disable/enable (lock/unlock)", True)

    big = "x" * 200_000
    copy_text(kb, big)
    wait(lambda: memora()["entries"][0]["text"] == big, 10, "large text")
    check("200 KB text captured intact", True)

    open_popup(kb)  # the 200 KB single-line item is the newest
    kb.combo("ctrl", "e")
    time.sleep(1.0)  # the editor is up by now
    t0 = time.monotonic()
    kb.combo("esc")  # closes the editor; queued behind any UI freeze
    kb.combo("esc")  # closes the popup
    wait(lambda: focus_title() == "Source", 15, "editor on 200 KB single line to close")
    check("editor on a 200 KB single-line item stays responsive", time.monotonic() - t0 < 2,
          f"Esc handled after {time.monotonic() - t0:.1f} s")

    print("\n== Persistence, edit, pin, delete ==")
    before = memora()["entries"]
    stop_memora()
    start_memora()
    after_restart = memora()["entries"]
    check("history survives an app restart (same items, same order)",
          [(e["id"], e["text"], e["kind"]) for e in after_restart]
          == [(e["id"], e["text"], e["kind"]) for e in before], f"{len(after_restart)} items")
    copy_text(kb, "captured after app restart")
    wait(lambda: memora()["entries"][0]["text"] == "captured after app restart", 5, "capture after restart")
    check("capture works after restart", True)

    n = len(memora()["entries"])
    open_popup(kb)
    kb.type("hello")
    time.sleep(0.4)
    kb.combo("ctrl", "e")
    time.sleep(0.6)
    kb.type(" edited")
    kb.combo("ctrl", "s")
    edited = hello + " edited"
    wait(lambda: edited in entry_texts(), 5, "edited text stored")
    check("Ctrl+E edits in place: text updated, no duplicate record",
          hello not in entry_texts() and len(memora()["entries"]) == n)
    check("popup stays open after saving an edit", focus_title() == "Memora")
    # Ctrl+S went back to the search field: typing searches (in the editor it
    # would change the text, and Enter would save that).
    kb.combo("ctrl", "a")
    kb.type("edited")
    kb.combo("ret")
    wait(lambda: focus_title() == "Source", 5, "close after copying edited")
    wait(lambda: probe_clipboard_text() == edited, 5, "edited text on clipboard")
    check("Ctrl+S returns to search: typing searches, Enter copies the edited text",
          edited in entry_texts() and edited + "edited" not in entry_texts())

    n = len(memora()["entries"])
    texts = entry_texts()
    open_popup(kb)
    kb.combo("right")
    time.sleep(0.5)
    kb.type("discard me")
    kb.combo("esc")  # back to search, nothing saved
    time.sleep(0.5)
    still_open = focus_title() == "Memora"
    kb.combo("esc")  # now closes the popup
    wait(lambda: focus_title() == "Source", 5, "close after Esc from editor")
    check("Esc in the editor goes back without saving; a second Esc closes",
          still_open and entry_texts() == texts and len(memora()["entries"]) == n)

    open_popup(kb)
    kb.combo("right")  # → edits in place, in the preview pane
    time.sleep(0.6)
    kb.combo("shift", "ret")
    kb.type("second line")
    kb.combo("ret")
    two_lines = edited + "\nsecond line"
    wait(lambda: focus_title() == "Source", 5, "Enter in editor to close the popup")
    wait(lambda: probe_clipboard_text() == two_lines, 5, "two-line edit on clipboard")
    check("→ edits inline: Shift+Enter adds a line, Enter saves and copies",
          memora()["entries"][0]["text"] == two_lines and edited not in entry_texts())
    edited = two_lines

    open_popup(kb)
    kb.combo("ctrl", "p")
    wait(lambda: memora()["entries"][0]["pinned"], 5, "pinned")
    check("Ctrl+P pins the selected item", memora()["entries"][0]["text"] == edited)
    kb.combo("ctrl", "p")
    wait(lambda: not memora()["entries"][0]["pinned"], 5, "unpinned")
    check("Ctrl+P again unpins it", True)
    kb.combo("esc")
    wait(lambda: focus_title() == "Source", 5, "close after pin")

    n = len(memora()["entries"])
    open_popup(kb)
    kb.type("english")
    time.sleep(0.4)
    kb.combo("shift", "Delete")
    wait(lambda: persian not in entry_texts(), 5, "deleted")
    check("Shift+Delete deletes the selected item", len(memora()["entries"]) == n - 1)
    kb.combo("ctrl", "z")
    wait(lambda: persian in entry_texts(), 5, "restored")
    check("Ctrl+Z undoes the deletion", len(memora()["entries"]) == n)
    kb.combo("esc")
    wait(lambda: focus_title() == "Source", 5, "close after delete")

    n = len(memora()["entries"])
    open_popup(kb)
    for _ in range(3):
        kb.combo("shift", "Delete")
        time.sleep(0.4)
    wait(lambda: len(memora()["entries"]) == n - 3, 5, "three deleted")
    for _ in range(3):
        kb.combo("ctrl", "z")
        time.sleep(0.4)
    wait(lambda: len(memora()["entries"]) == n, 5, "three restored")
    check("Ctrl+Z undoes several deletions, one per press", True)
    kb.combo("esc")
    wait(lambda: focus_title() == "Source", 5, "close after multi-delete")

    open_popup(kb)
    call("org.gnome.Shell", "/io/github/memora/TestProbe", "io.github.memora.TestProbe",
         "ActivateWindow", GLib.Variant("(s)", ("Source",)), "(b)")
    wait(lambda: not any(w["title"] == "Memora" for w in probe()["windows"]), 5, "popup to close on focus loss")
    check("clicking another window closes the popup", focus_title() == "Source")

    def layout():  # the active keyboard layout, as GNOME Shell sees it
        return probe()["input_source"]

    def popup_shown():
        return any(w["title"] == "Memora" for w in probe()["windows"])

    open_popup(kb)
    before = layout()
    kb.combo("ctrl", "e")
    time.sleep(0.6)
    kb.switch_layout()
    for _ in range(20):  # GNOME 46 records the new layout a moment later
        if layout() != before:
            break
        time.sleep(0.1)
    check("switching keyboard layout while editing keeps the editor and popup open",
          popup_shown() and layout() != before and focus_title() == "Memora",
          f"layout {before} -> {layout()}")
    kb.combo("esc")  # closes the (unchanged) editor
    time.sleep(0.4)
    kb.switch_layout()
    check("switching keyboard layout while searching keeps the popup open",
          popup_shown() and focus_title() == "Memora")
    kb.combo("esc")
    wait(lambda: focus_title() == "Source", 5, "close after layout switches")
    # Back to English: GNOME 47/48 report a switch late, so wait for it
    # before deciding whether another switch is needed.
    for _ in range(3):
        try:
            wait(lambda: layout() == "us", 2, "layout settles")
            break
        except TimeoutError:
            kb.switch_layout()
    check("keyboard is back on the English layout", layout() == "us", layout())

    print("\n== Privacy and shortcut control ==")
    n = len(memora()["entries"])
    copy_text(kb, "token ghp_abcdefghijklmnopqrstuvwxyzABCDEFGHIJ")
    time.sleep(0.8)
    check("likely secret (GitHub token) is not stored",
          len(memora()["entries"]) == n and "ghp_" not in open(MEMORA_STATE).read())

    bridge("SetExcludedApps", GLib.Variant("(as)", ([SOURCE_ID],)))
    copy_text(kb, "copied in an excluded app")
    time.sleep(0.8)
    log = open(os.path.join(T, "memora.log")).read()
    check("excluded app: the Shell does not even read the content",
          len(memora()["entries"]) == n and "skipped copy from excluded app" in log)
    bridge("SetExcludedApps", GLib.Variant("(as)", ([],)))

    applied, conflicts = bridge("SetShortcut", GLib.Variant("(asb)", (["<Super>a"], False)), "(bas)")
    check("conflicting shortcut is refused", not applied and conflicts, f"conflicts={conflicts}")
    applied, _ = bridge("SetShortcut", GLib.Variant("(asb)", (["<Super><Alt>m"], False)), "(bas)")
    kb.combo("super", "alt", "m")
    wait(lambda: focus_title() == "Memora", 5, "popup via new shortcut")
    check("new shortcut applies immediately", applied)
    kb.combo("esc")
    wait(lambda: focus_title() == "Source", 5, "close")
    bridge("SetShortcut", GLib.Variant("(asb)", (["<Super><Shift>v"], False)), "(bas)")

    bridge("SuspendShortcut", GLib.Variant("(b)", (True,)))
    kb.combo("super", "shift", "v")
    time.sleep(0.6)
    suspended_ok = focus_title() == "Source"
    bridge("SuspendShortcut", GLib.Variant("(b)", (False,)))
    open_popup(kb)
    check("shortcut can be suspended while recording a new one", suspended_ok)
    kb.combo("esc")
    wait(lambda: focus_title() == "Source", 5, "close")

    print("\n== History library ==")
    LIB = "Clipboard History"

    def shown(title):
        return any(w["title"] == title for w in probe()["windows"])

    copy_text(kb, "library pinned item")
    wait(lambda: memora()["entries"][0]["text"] == "library pinned item", 5, "capture")
    open_popup(kb)
    kb.combo("Menu")  # item menu: Copy, Edit…, Pin, Delete
    time.sleep(0.5)
    kb.combo("p")     # mnemonic for "Pin"
    wait(lambda: memora()["entries"][0]["pinned"], 5, "pinned via the item menu")
    check("Menu key opens the item menu; its Pin entry pins the item", True)
    kb.combo("esc")
    wait(lambda: focus_title() == "Source", 5, "close")
    copy_text(kb, "library other item")
    wait(lambda: memora()["entries"][0]["text"] == "library other item", 5, "capture")

    subprocess.run([os.environ["MEMORA_APP"]], env={**os.environ, **CLIENT_ENV}, timeout=10)
    wait(lambda: focus_title() == LIB, 5, "library window focus")
    check("launching Memora again opens the history library", not shown("Memora"))

    # The clipboard holds "library other item" (copied last); focus is on the list.
    time.sleep(0.4)  # a person can't press a key the instant the window appears
    kb.combo("alt", "4")  # Pinned filter
    wait(lambda: memora().get("library_filter") == "Pinned", 5, "Alt+4 to show the Pinned filter")
    time.sleep(0.3)
    kb.combo("ret")
    try:
        wait(lambda: probe_clipboard_text() == "library pinned item", 5, "copy from Pinned filter")
    except TimeoutError:
        call("org.gnome.Shell", "/io/github/memora/TestProbe", "io.github.memora.TestProbe",
             "Screenshot", GLib.Variant("(s)", (os.path.join(T, "library-pinned.png"),)))
        print(f"  clipboard: {probe_clipboard_text()!r}; first entries: "
              f"{[(e['text'], e['pinned']) for e in memora()['entries'][:4]]}")
        raise
    time.sleep(0.3)
    check("library: Alt+4 shows pinned items only; Enter copies and the library stays open",
          focus_title() == LIB)
    kb.combo("alt", "1")
    time.sleep(0.7)

    # Typed while the list has focus: Space must go to the search (not
    # activate the row), and Enter straight after typing must wait for the
    # debounced results instead of copying from the stale list.
    kb.type("other item")
    kb.combo("ret")
    wait(lambda: probe_clipboard_text() == "library other item", 5, "type + Enter copy")
    check("library: typing with spaces searches; Enter right away copies the match", True)
    kb.combo("esc")  # clears the search
    time.sleep(0.7)

    n = len(memora()["entries"])
    kb.combo("shift", "Delete")  # focus is in the search
    wait(lambda: len(memora()["entries"]) == n - 1, 5, "library delete")
    kb.combo("ctrl", "z")
    wait(lambda: len(memora()["entries"]) == n, 5, "library undo")
    check("library: Delete removes the selected item, Ctrl+Z restores it", True)

    kb.combo("ctrl", "e")  # inline edit in the details pane, no dialog
    time.sleep(0.6)
    kb.type(" lib")
    kb.combo("ctrl", "s")
    wait(lambda: any(t.endswith(" lib") for t in entry_texts()), 5, "library inline edit saved")
    time.sleep(0.3)
    check("library: Ctrl+E edits inline in the details pane; Ctrl+S saves, window stays open",
          focus_title() == LIB)

    kb.combo("esc")  # search is empty: closes the library
    wait(lambda: focus_title() == "Source", 5, "library to close")
    check("library: Escape closes it", not shown(LIB))

    open_popup(kb)
    kb.combo("ctrl", "h")
    wait(lambda: focus_title() == LIB, 5, "library from popup")
    check("Ctrl+H in the popup opens the library and closes the popup", not shown("Memora"))
    time.sleep(0.4)  # a person can't press Esc the instant the window appears
    kb.combo("esc")
    wait(lambda: focus_title() == "Source", 5, "library to close")

    print("\n== top-bar panel ==")

    def tp(method, params=None, reply=None):
        return call("org.gnome.Shell", "/io/github/memora/TestProbe", "io.github.memora.TestProbe",
                    method, params, reply)

    def row(label):
        return next((x for x in indicator()["items"] if x["label"] == label), None)

    def labels(section=None):
        return [x["label"] for x in indicator()["items"] if section in (None, x["section"])]

    for i in range(1, 16):
        copy_text(kb, f"panel item {i}")
        wait(lambda i=i: f"panel item {i}" in labels("recent")[:1], 5, "panel follows copies")
    check("the panel lists more than 10 copies", len(labels("recent")) > 15, f"{len(labels('recent'))} rows")
    tp("OpenIndicator", GLib.Variant("(b)", (True,)))
    wait(lambda: indicator()["open"], 5, "panel open")
    time.sleep(0.6)
    ind = indicator()
    check("…in a list that scrolls, with a visible scrollbar", ind["recent_scrolls"] and ind["scrollbar"])
    check("the search field has the keyboard focus when the panel opens", ind["search_focused"])

    target = "panel item 3"
    ok = tp("PinIndicatorItem", GLib.Variant("(s)", (target,)), "(b)")[0]
    wait(lambda: any(e["text"] == target and e["pinned"] for e in memora()["entries"]), 5, "pinned from the panel")
    wait(lambda: (row(target) or {}).get("section") == "pinned", 5, "row moves to the pinned section")
    check("a row's pin button pins it: it moves to the Pinned section; the panel stays open",
          ok and indicator()["open"] and indicator()["pinned_section"])
    check("…pinned items are listed once, above the recent ones",
          labels().count(target) == 1 and labels()[0] in labels("pinned"), f"{labels()[:4]}")
    tp("ScrollIndicator", GLib.Variant("(d)", (1.0,)))
    time.sleep(0.4)
    ind = indicator()
    check("scrolling the recent list to the end leaves the pinned items in view",
          ind["recent_scrolled"] > 0 and ind["pinned_section"] and ind["pinned_scrolled"] == 0
          and target in labels("pinned"), f"recent at {ind['recent_scrolled']}")
    tp("Screenshot", GLib.Variant("(s)", (os.path.join(T, "panel.png"),)))

    tp("SetIndicatorSearch", GLib.Variant("(s)", ("item 1",)))
    wait(lambda: labels() and all("item 1" in x for x in labels()), 5, "search results")
    found = labels()
    check("searching lists only matching items", "panel item 1" in found and "panel item 15" in found
          and target not in found, f"{found}")
    tp("Screenshot", GLib.Variant("(s)", (os.path.join(T, "panel-search.png"),)))
    tp("SetIndicatorSearch", GLib.Variant("(s)", ("item 3",)))
    wait(lambda: labels("pinned") == [target], 5, "pinned match")
    check("…pinned matches stay in the Pinned section", indicator()["pinned_section"])
    tp("SetIndicatorSearch", GLib.Variant("(s)", ("no such thing zq",)))
    wait(lambda: labels() == [], 5, "no matches")
    check("…and nothing when nothing matches", not indicator()["pinned_section"])
    tp("SetIndicatorSearch", GLib.Variant("(s)", ("",)))
    wait(lambda: len(labels("recent")) > 15, 5, "full list back")
    check("clearing the search shows everything again", target in labels("pinned"))
    tp("SetIndicatorSearch", GLib.Variant("(s)", ("item 7",)))
    wait(lambda: labels() == ["panel item 7"], 5, "search before closing")
    tp("OpenIndicator", GLib.Variant("(b)", (False,)))
    wait(lambda: indicator()["search"] == "" and len(labels("recent")) > 15, 5, "search cleared on close")
    check("closing the panel clears the search", True)
    tp("OpenIndicator", GLib.Variant("(b)", (True,)))
    wait(lambda: indicator()["open"], 5, "panel open again")

    tp("PinIndicatorItem", GLib.Variant("(s)", (target,)), "(b)")
    wait(lambda: (row(target) or {}).get("section") == "recent", 5, "unpinned row back in recent")
    check("unpinning moves it back to the recent list (and unpins it)",
          not any(e["text"] == target and e["pinned"] for e in memora()["entries"]) and indicator()["open"])
    ok = tp("ActivateIndicatorItem", GLib.Variant("(s)", ("panel item 7",)), "(b)")[0]
    wait(lambda: probe_clipboard_text() == "panel item 7", 5, "copy from the panel")
    wait(lambda: not indicator()["open"], 5, "panel closes")
    check("choosing a row copies it and closes the panel", ok)

    print("\n== updating without logging out ==")
    app_version = re.search(r'^version = "(.+)"', open(os.path.join(ROOT, "Cargo.toml")).read(), re.M)[1]
    installed = os.path.join(os.environ["XDG_DATA_HOME"], "gnome-shell", "extensions", BRIDGE_UUID)

    def caps():
        return bridge("GetCapabilities", reply="(a{sv})")[0]

    def set_disk_version(v):
        path = os.path.join(installed, "metadata.json")
        meta = json.load(open(path))
        meta["version-name"] = v
        json.dump(meta, open(path, "w"))

    c = caps()
    check("the bridge reports its code version and that it can reload",
          c["bridge_version"] == 5 and c["code_version"] == app_version and c["reload"], f"{c['code_version']}")
    first_load = c["code_load"]
    stop_memora()
    # The Shell runs old bridge code (as after a package update, before this
    # feature it needed a logout)…
    set_disk_version("0.0.1")
    tp("ReloadBridge")
    wait(lambda: caps()["code_version"] == "0.0.1", 5, "old bridge code running")
    old_load = caps()["code_load"]
    check("a reload runs the code now on disk (not the code loaded before)", old_load != first_load,
          f"{first_load} -> {old_load}")
    # …and the update put new code on disk.
    set_disk_version(app_version)
    start_memora()
    wait(lambda: caps()["code_version"] == app_version, 10, "bridge reloaded by the app")
    check("Memora loads the updated extension code, without logging out",
          caps()["code_load"] not in (first_load, old_load))
    wait(lambda: indicator()["visible"] and len(labels()) > 15, 10, "panel back after reload")
    check("…the top-bar panel works after the reload", True)
    open_popup(kb)
    check("…and so does the shortcut", focus_title() == "Memora")
    kb.combo("esc")
    wait(lambda: focus_title() == "Source", 5, "close")
    log = open(os.path.join(T, "memora.log")).read()
    check("…asked once, not in a loop", log.count("reloading it") == 1, f"{log.count('reloading it')}")

    core = os.path.join(installed, "core.js")
    good = open(core).read()
    open(core, "w").write(good + "\n this is not javascript (\n")
    running = caps()["code_load"]
    tp("ReloadBridge")
    time.sleep(1.5)
    try:
        alive = caps()["code_load"] == running
    except GLib.Error:
        alive = False
    check("a broken update keeps the previous code running", alive)
    open(core, "w").write(good)
    tp("ReloadBridge")
    wait(lambda: indicator()["visible"], 10, "bridge back")
    wait(lambda: memora()["bridge_available"], 10, "app subscribed again")
    check("…and the fixed update loads again", caps()["code_load"] != running)
    shell_log = open(os.path.join(T, "gnome-shell.log")).read()
    check("no errors from the bridge in the Shell's log (apart from the broken update)",
          "already registered" not in shell_log and "too much recursion" not in shell_log
          and shell_log.count("Memora Bridge: could not") == 1,
          f"{shell_log.count('Memora Bridge: could not')} load errors")

    print("\n== Storage failure ==")
    # Make every insert fail (as a full disk would) from outside the app.
    db = sqlite3.connect(os.path.join(os.environ["XDG_DATA_HOME"], "memora", "memora.db"))
    db.execute("CREATE TRIGGER e2e_fail BEFORE INSERT ON clips "
               "BEGIN SELECT RAISE(ABORT, 'simulated storage failure'); END")
    db.commit()
    n = len(memora()["entries"])
    copy_text(kb, "not saved one")
    wait(lambda: "can't be saved" in (memora().get("notice") or ""), 5, "save-failure notice")
    copy_text(kb, "not saved two")
    time.sleep(0.8)
    check("storage failure: copies aren't saved and a banner says so",
          len(memora()["entries"]) == n and "can't be saved" in (memora().get("notice") or ""))
    db.execute("DROP TRIGGER e2e_fail")
    db.commit()
    db.close()
    copy_text(kb, "saved again")
    wait(lambda: memora()["entries"][0]["text"] == "saved again", 5, "save after recovery")
    wait(lambda: memora().get("notice") is None, 5, "notice cleared")
    check("storage failure: the banner clears once a copy is saved again", True)


def main():
    try:
        run()
    except Exception as e:  # report, keep logs
        check(f"unexpected error: {type(e).__name__}: {e}", False)
    finally:
        teardown()
    failed = [r for r in results if not r[1]]
    print(f"\n{len(results) - len(failed)}/{len(results)} checks passed. Logs: {T}")
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
