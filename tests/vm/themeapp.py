# SPDX-License-Identifier: GPL-3.0-or-later
"""vm-theming test app.

themeapp.py gtk3            GTK 3 window with a header bar
themeapp.py adw             libadwaita window with a header bar
themeapp.py check [--write] JSON report of what host theming exposes
"""

import errno
import json
import os
import sys

GTK3_TITLE = "flatnix-theming-gtk3"
ADW_TITLE = "flatnix-theming-adw"


def gtk3() -> None:
    import gi

    gi.require_version("Gtk", "3.0")
    from gi.repository import Gtk

    win = Gtk.Window(title=GTK3_TITLE)
    hb = Gtk.HeaderBar(title=GTK3_TITLE, show_close_button=True)
    win.set_titlebar(hb)
    win.add(Gtk.Label(label="flatnix"))
    win.set_default_size(640, 400)
    win.connect("destroy", Gtk.main_quit)
    win.show_all()
    s = Gtk.Settings.get_default()
    print(json.dumps({"gtk-theme-name": s.props.gtk_theme_name}), flush=True)
    Gtk.main()


def adw() -> None:
    import gi

    gi.require_version("Gtk", "4.0")
    gi.require_version("Adw", "1")
    from gi.repository import Adw, Gio, Gtk

    app = Adw.Application(
        application_id="org.flatnix.VmTheming", flags=Gio.ApplicationFlags.NON_UNIQUE
    )

    def activate(a: Adw.Application) -> None:
        win = Adw.ApplicationWindow(
            application=a, title=ADW_TITLE, default_width=640, default_height=400
        )
        box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL)
        box.append(Adw.HeaderBar())
        box.append(Gtk.Label(label="flatnix", vexpand=True))
        win.set_content(box)
        win.present()
        print(json.dumps({"dark": Adw.StyleManager.get_default().get_dark()}), flush=True)

    app.connect("activate", activate)
    app.run([sys.argv[0]])


def read(path: str) -> str | None:
    try:
        with open(path, errors="replace") as f:
            return f.read(4096)
    except OSError:
        return None


def check(write: bool) -> None:
    env = os.environ
    out: dict = {
        "env": {
            k: env.get(k)
            for k in (
                "HOME",
                "XDG_DATA_HOME",
                "XDG_DATA_DIRS",
                "XDG_CONFIG_HOME",
                "XDG_CONFIG_DIRS",
                "XCURSOR_PATH",
            )
        }
    }
    # GTK's theme search order (gtkcssprovider.c _gtk_css_find_theme)
    dirs = [os.path.join(env["XDG_DATA_HOME"], "themes"), os.path.join(env["HOME"], ".themes")]
    dirs += [os.path.join(d, "themes") for d in env.get("XDG_DATA_DIRS", "").split(":") if d]
    themes: dict[str, str] = {}
    for d in dirs:
        try:
            names = sorted(os.listdir(d))
        except OSError:
            continue
        for n in names:
            themes.setdefault(n, os.path.join(d, n))
    out["themes"] = themes
    out["theme_css"] = {
        n: os.path.isfile(os.path.join(p, "gtk-3.0", "gtk.css")) for n, p in themes.items()
    }
    cursors: dict[str, str] = {}
    for d in (env.get("XCURSOR_PATH") or "").split(":"):
        try:
            names = sorted(os.listdir(d))
        except OSError:
            continue
        for n in names:
            p = os.path.join(d, n)
            if os.path.isfile(os.path.join(p, "cursors", "left_ptr")) or os.path.isfile(
                os.path.join(p, "index.theme")
            ):
                cursors.setdefault(n, p)
    out["cursors"] = cursors
    out["cursor_default"] = read(
        os.path.join(cursors.get("default", "/nonexistent"), "index.theme")
    )
    out["config"] = {}
    for sub in ("gtk-3.0", "gtk-4.0", "qt5ct"):
        p = os.path.join(env["XDG_CONFIG_HOME"], sub)
        entry: dict = {"exists": os.path.isdir(p)}
        if entry["exists"]:
            entry["entries"] = sorted(os.listdir(p))
            entry["files"] = {
                n: read(os.path.join(p, n))
                for n in entry["entries"]
                if os.path.isfile(os.path.join(p, n))
            }
            if write:
                try:
                    with open(os.path.join(p, "flatnix-write-test"), "w") as f:
                        f.write("x")
                    entry["write"] = "OK"
                except OSError as e:
                    entry["write"] = errno.errorcode.get(e.errno or 0, str(e.errno))
        out["config"][sub] = entry
    out["kdeglobals"] = next(
        (
            read(os.path.join(d, "kdeglobals"))
            for d in (env.get("XDG_CONFIG_DIRS") or "").split(":")
            if d and os.path.isfile(os.path.join(d, "kdeglobals"))
        ),
        None,
    )
    with open("/proc/self/mountinfo") as f:
        out["mountinfo"] = f.read()
    print(json.dumps(out))


if __name__ == "__main__":
    mode = sys.argv[1] if len(sys.argv) > 1 else ""
    if mode == "gtk3":
        gtk3()
    elif mode == "adw":
        adw()
    elif mode == "check":
        check("--write" in sys.argv[2:])
    else:
        sys.exit(__doc__)
