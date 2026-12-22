# SPDX-License-Identifier: GPL-3.0-or-later
"""Fixture apps of the app matrix's self-test (checks.vm-app-matrix): each
mode behaves in one way the matrix must recognise (tests/apps/vm.nix lists
the verdict each must get).

  good      a GTK 4 window with content                 -> PASS
  bigdata   the same, after writing 1.25 GiB to its cache
            (as a large browser or Electron app does)   -> PASS
  x11       the same; its profile grants X11 only, so it
            draws through Xwayland                      -> PASS, shell xwayland
  noisy     the same, plus a Gtk-CRITICAL line and a
            Python traceback on stderr                  -> WARN stderr
  dbus      the same, plus a call to a session bus name
            the proxy hides, as Flatpak's would, and a
            call to the DynamicLauncher portal, which
            Flatpak's proxy allows and flatnix's refuses
            by default                                  -> WARN dbus-denials
  dbusparity the same, with only the call that Flatpak's
            proxy refuses as well                       -> PASS, the denial
                                                           listed
  crash     a window, then SIGSEGV after 3 s            -> FAIL crashed
  exit      exits 1 before any window                   -> FAIL launch
  nowindow  runs and never maps a window                -> FAIL window
  blank     a window of one colour                      -> FAIL blank
  dialog    only an error message box, with the app_id
            of a generic dialog program (zenity)        -> FAIL window
  x11only   insists on X11, which its profile does not
            grant on a Wayland session                  -> FAIL launch, cause flatnix
"""

import os
import signal
import sys
import time

MODE = sys.argv[1] if len(sys.argv) > 1 else "good"
# software rendering in the VM: cairo is the GSK renderer that needs no GL
os.environ.setdefault("GSK_RENDERER", "cairo")
if MODE == "x11only":
    os.environ["GDK_BACKEND"] = "x11"

if MODE == "exit":
    print("amfixture: cannot start: fake configuration error", file=sys.stderr)
    sys.exit(1)
if MODE == "bigdata":
    # more than the default disk of a NixOS test VM (1 GiB)
    cache = os.environ.get("XDG_CACHE_HOME") or os.path.expanduser("~/.cache")
    os.makedirs(cache, exist_ok=True)
    chunk = b"\xa5" * (1 << 20)
    try:
        with open(os.path.join(cache, "bigdata"), "wb") as f:
            for _ in range(1280):
                f.write(chunk)
            f.flush()
            os.fsync(f.fileno())
    except OSError as e:
        print(f"amfixture: cannot write its cache: {e}", file=sys.stderr)
        sys.exit(1)
if MODE == "nowindow":
    print("amfixture: running without a window", flush=True)
    while True:
        time.sleep(60)

import gi  # noqa: E402

gi.require_version("Gtk", "4.0")
gi.require_version("Gdk", "4.0")
from gi.repository import Gdk, Gio, GLib, Gtk  # noqa: E402

if MODE == "dialog":
    # GTK takes the Wayland app_id from the program name
    GLib.set_prgname("zenity")
if not Gtk.init_check() or Gdk.Display.get_default() is None:
    print("amfixture: cannot open display", file=sys.stderr)
    sys.exit(1)

CSS_BLANK = b"window, window * { background: #336699; }"


def draw(_area: Gtk.DrawingArea, cr: object, w: int, h: int) -> None:
    # a gradient: many colours, never blank
    for i in range(0, w, 4):
        cr.set_source_rgb(i / max(w, 1), 0.4, 1 - i / max(w, 1))  # type: ignore[attr-defined]
        cr.rectangle(i, 0, 4, h)  # type: ignore[attr-defined]
        cr.fill()  # type: ignore[attr-defined]


def content() -> Gtk.Widget:
    box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=8)
    box.append(Gtk.Label(label=f"flatnix app matrix fixture: {MODE}"))
    area = Gtk.DrawingArea(vexpand=True, hexpand=True)
    area.set_draw_func(draw)
    box.append(area)
    box.append(Gtk.Button(label="A button"))
    return box


def noisy() -> None:
    print("(amfixture:1): Gtk-CRITICAL **: 12:00:00.000: fake critical", file=sys.stderr)
    print("Traceback (most recent call last):", file=sys.stderr)
    print('  File "amfixture.py", line 1, in <module>', file=sys.stderr)
    print("ValueError: fake, handled", file=sys.stderr, flush=True)


def hidden_call() -> None:
    # a name on the host's session bus that no profile may talk to
    try:
        bus = Gio.bus_get_sync(Gio.BusType.SESSION, None)
        bus.call_sync(
            "org.flatnix.HostSecret",
            "/",
            "org.freedesktop.DBus.Peer",
            "Ping",
            None,
            None,
            Gio.DBusCallFlags.NONE,
            3000,
            None,
        )
        print("amfixture: HostSecret answered", file=sys.stderr)
    except GLib.Error as e:
        print(f"amfixture: HostSecret refused: {e.message}", file=sys.stderr)


def launcher_call() -> None:
    # the DynamicLauncher portal: Flatpak lets every app call every portal
    # interface; flatnix refuses this one unless options.dynamicLauncher
    try:
        bus = Gio.bus_get_sync(Gio.BusType.SESSION, None)
        bus.call_sync(
            "org.freedesktop.portal.Desktop",
            "/org/freedesktop/portal/desktop",
            "org.freedesktop.portal.DynamicLauncher",
            "GetIcon",
            GLib.Variant("(s)", ("amfixture.desktop",)),
            None,
            Gio.DBusCallFlags.NONE,
            3000,
            None,
        )
        print("amfixture: DynamicLauncher answered", file=sys.stderr)
    except GLib.Error as e:
        print(f"amfixture: DynamicLauncher refused: {e.message}", file=sys.stderr)


def main() -> None:
    win = Gtk.Window(title=f"amfixture {MODE}", default_width=640, default_height=400)
    if MODE == "dialog":
        win.set_title("Error")
        win.set_child(
            Gtk.Label(label="Error: this program could not find its installation directory.")
        )
    elif MODE == "blank":
        win.set_decorated(False)
        css = Gtk.CssProvider()
        if hasattr(css, "load_from_string"):  # GTK >= 4.12
            css.load_from_string(CSS_BLANK.decode())
        else:
            css.load_from_data(CSS_BLANK, -1)
        Gtk.StyleContext.add_provider_for_display(
            Gdk.Display.get_default(), css, Gtk.STYLE_PROVIDER_PRIORITY_USER
        )
    else:
        win.set_child(content())
    win.present()
    if MODE == "noisy":
        GLib.idle_add(lambda: noisy() or False)
    if MODE in ("dbus", "dbusparity"):
        GLib.idle_add(lambda: hidden_call() or False)
    if MODE == "dbus":
        GLib.idle_add(lambda: launcher_call() or False)
    if MODE == "crash":
        GLib.timeout_add_seconds(3, lambda: os.kill(os.getpid(), signal.SIGSEGV) or False)
    loop = GLib.MainLoop()
    win.connect("close-request", lambda *_: loop.quit() or False)
    loop.run()


main()
