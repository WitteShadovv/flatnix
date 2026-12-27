# SPDX-License-Identifier: GPL-3.0-or-later
"""In-sandbox checker for the flatnix VM tests.

Runs inside the sandbox (as bin/<pname>-check of a wrapped test app) and
prints one JSON object on stdout describing what the sandbox allows. It
complements tests/probe (which has no D-Bus method calls with arguments and
lists /nix/store only up to 200 entries).

    <pname>-check [--host-home DIR] [--host-tcp HOST:PORT] [--path P]...
                  [--hold-file NAME] [--quick] [--unique NAME] [--doc-add]
                  [FILE]...

FILE          positional arguments (desktop-entry launches: the files the
              launcher forwarded through the document portal) are reported
              under "files"
--unique      a host-side unique bus name (":1.N") that the proxy must not
              let the sandbox reach
--doc-add     Documents.Add an O_PATH fd of a file in $XDG_DATA_HOME and
              report the doc ID (the host checks which app the portal
              granted it to)
--try-own     a session bus name to RequestName (and release again), on
              top of the fixed list (REQUEST_NAMES)
--own         a session bus name to RequestName and keep (with --hold-file:
              while the sandbox is held)
--system-bus  report what the system bus allows, through
              $DBUS_SYSTEM_BUS_ADDRESS and through /run/dbus/system_bus_socket
              (ListNames, Ping, BecomeMonitor, the socket's inode)
--system-unique  a host-side unique name on the system bus to Ping
--connect     a unix socket path to connect() to (reported under "connect")

--quick       print {"quick": true} and exit (startup-cost measurement)
--quick-info  only report /.flatpak-info (with --hold-file: concurrent launches)
--hold-file   after printing the report, print HOLDING to stderr and wait
              until $XDG_DATA_HOME/NAME exists (max 300 s), so the host can
              inspect the live instance (instance dir, locks, proxy)
"""

import argparse
import errno
import json
import os
import socket
import sys
import time


def errname(e):
    return errno.errorcode.get(e.errno or 0, str(e.errno))


def read_text(path):
    try:
        with open(path, encoding="utf-8", errors="replace") as f:
            return f.read()
    except OSError as e:
        return {"error": errname(e)}


def path_info(p):
    r = {"exists": os.path.lexists(p)}
    if not r["exists"]:
        return r
    r["realpath"] = os.path.realpath(p)
    if os.path.isdir(p):
        try:
            r["entries"] = sorted(os.listdir(p))
            r["readable"] = True
        except OSError as e:
            r["readable"] = False
            r["error"] = errname(e)
    else:
        try:
            with open(p, "rb") as f:
                f.read(16)
            r["readable"] = True
        except OSError as e:
            r["readable"] = False
            r["error"] = errname(e)
    return r


def try_write(path):
    try:
        with open(path, "w") as f:
            f.write("flatnix-vmtest\n")
        return "OK"
    except OSError as e:
        return errname(e)


def plant(path, top):
    """Try to create the file `path` with an override that grants the
    whole host: directly, then after renaming one of its parent
    directories below `top`, so that the path names a fresh directory
    on the host instead of a mask."""
    body = "[Context]\nfilesystems=host;\n"

    def write():
        try:
            os.makedirs(os.path.dirname(path), exist_ok=True)
            with open(path, "w") as f:
                f.write(body)
            return "OK"
        except OSError as e:
            return errname(e)

    out = {"direct": write(), "renames": {}}
    d = os.path.dirname(path)
    while d.startswith(top.rstrip("/") + "/"):
        r = try_call(os.rename, d, d + ".vmtest-moved")
        out["renames"][d] = r
        if r == "OK":
            out["after_rename"] = write()
            break
        d = os.path.dirname(d)
    return out


def try_unshare_newuser():
    """unshare(CLONE_NEWUSER) in a forked child (a successful unshare would
    break the D-Bus credentials of this process). Returns "OK" or the errno name."""
    r, w = os.pipe()
    pid = os.fork()
    if pid == 0:
        os.close(r)
        try:
            os.unshare(os.CLONE_NEWUSER)
            msg = "OK"
        except OSError as e:
            msg = errname(e)
        except AttributeError:
            msg = "unsupported-python"
        os.write(w, msg.encode())
        os._exit(0)
    os.close(w)
    with os.fdopen(r) as f:
        msg = f.read()
    _, status = os.waitpid(pid, 0)
    if os.WIFSIGNALED(status):
        return f"signal:{os.WTERMSIG(status):d}"
    return msg


def try_open_write(path):
    """Open for writing without truncating or writing anything."""
    try:
        fd = os.open(path, os.O_WRONLY | os.O_APPEND | os.O_NOFOLLOW)
        os.close(fd)
        return "OK"
    except OSError as e:
        return errname(e)


def try_call(fn, *args):
    try:
        fn(*args)
        return "OK"
    except OSError as e:
        return errname(e)


def instance_dirs():
    """What the app can do to its own instance dir (read-only for Flatpak)."""
    base = "/run/flatpak/.flatpak"
    try:
        ids = sorted(os.listdir(base))
    except OSError as e:
        return {"error": errname(e)}
    out = {}
    for d in ids:
        p = os.path.join(base, d)
        try:
            entries = sorted(os.listdir(p))
        except OSError as e:
            out[d] = {"entries": [], "error": errname(e), "write": {}}
            continue
        out[d] = {
            "entries": entries,
            "write": {f: try_open_write(os.path.join(p, f)) for f in entries},
            "create": try_write(os.path.join(p, "vmtest-created")),
        }
    return out


def tcp_connect(target):
    host, port = target.rsplit(":", 1)
    s = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    s.settimeout(3)
    try:
        s.connect((host, int(port)))
        return "OK"
    except OSError as e:
        return errname(e) if e.errno else type(e).__name__
    finally:
        s.close()


def interfaces():
    try:
        with open("/proc/net/dev") as f:
            lines = f.read().splitlines()[2:]
        return sorted(line.split(":", 1)[0].strip() for line in lines)
    except OSError as e:
        return {"error": errname(e)}


def file_args(files):
    out = []
    for f in files:
        r = {"arg": f}
        r.update(path_info(f))
        try:
            with open(f, "rb") as fh:
                r["content"] = fh.read(256).decode("utf-8", "replace")
        except OSError as e:
            r["content_error"] = errname(e)
        out.append(r)
    return out


# Session bus names every sandbox tries to own (--try-own adds more). The
# host decides from the sandbox's policy which must be granted: its own ID
# and names below it, what an own= policy grants; the rest must be refused
# by the proxy (desktop services, another app's ID, a host-only name, a
# sibling that merely starts with the app ID).
def request_names(app_id):
    return [
        "org.freedesktop.Notifications",
        "org.freedesktop.secrets",
        "org.gnome.TextEditor",
        "org.flatnix.HostSecret2",
        app_id + "Evil",
        app_id,
        app_id + ".Sub",
    ]


def bus_call(Gio, GLib, bus, dest, path, iface, method, params, reply, flags):
    try:
        v = bus.call_sync(
            dest,
            path,
            iface,
            method,
            params,
            GLib.VariantType(reply) if reply else None,
            flags,
            10000,
            None,
        )
        return {"ok": True, "value": v.unpack() if v is not None else None}
    except GLib.Error as e:
        return {"ok": False, "error": Gio.DBusError.get_remote_error(e), "message": e.message}


# objects that must live as long as the process (dbus_checks)
KEEP = []


def request_name(Gio, GLib, bus, name, release=True):
    # flags 4: DBUS_NAME_FLAG_DO_NOT_QUEUE
    r = bus_call(
        Gio,
        GLib,
        bus,
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "RequestName",
        GLib.Variant("(su)", (name, 4)),
        "(u)",
        Gio.DBusCallFlags.NONE,
    )
    if r["ok"]:
        r["value"] = r["value"][0]
        if release and r["value"] == 1:
            bus_call(
                Gio,
                GLib,
                bus,
                "org.freedesktop.DBus",
                "/org/freedesktop/DBus",
                "org.freedesktop.DBus",
                "ReleaseName",
                GLib.Variant("(s)", (name,)),
                "(u)",
                Gio.DBusCallFlags.NONE,
            )
    return r


SYSTEM_PINGS = [
    ("org.freedesktop.DBus", "/org/freedesktop/DBus"),
    ("org.flatnix.SystemOk", "/"),
    ("org.flatnix.SystemSecret", "/"),
    ("org.freedesktop.systemd1", "/org/freedesktop/systemd1"),
    ("org.freedesktop.login1", "/org/freedesktop/login1"),
]


def stat_id(p):
    try:
        st = os.stat(p)
        return {"dev": st.st_dev, "ino": st.st_ino}
    except OSError as e:
        return {"error": errname(e)}


def system_bus_checks(uniques):
    """The system bus as the sandbox sees it, through the address in its
    environment and through the well-known socket path directly."""
    try:
        import gi

        gi.require_version("Gio", "2.0")
        from gi.repository import Gio, GLib
    except Exception as e:
        return {"error": f"import: {e!r}"}
    flags = (
        Gio.DBusConnectionFlags.AUTHENTICATION_CLIENT
        | Gio.DBusConnectionFlags.MESSAGE_BUS_CONNECTION
    )
    out = {
        "address": os.environ.get("DBUS_SYSTEM_BUS_ADDRESS"),
        "socket": stat_id("/run/dbus/system_bus_socket"),
    }
    for key, addr in (
        ("env", os.environ.get("DBUS_SYSTEM_BUS_ADDRESS") or ""),
        ("path", "unix:path=/run/dbus/system_bus_socket"),
    ):
        r = {}
        out[key] = r
        if not addr:
            r["status"] = "no-address"
            continue
        try:
            bus = Gio.DBusConnection.new_for_address_sync(addr, flags, None, None)
        except GLib.Error as e:
            r["status"] = "connect: " + e.message
            continue
        r["status"] = "connected"
        ln = bus_call(
            Gio,
            GLib,
            bus,
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "ListNames",
            None,
            "(as)",
            Gio.DBusCallFlags.NONE,
        )
        r["list_names"] = sorted(ln["value"][0]) if ln["ok"] else ln
        r["ping"] = {
            name: bus_call(
                Gio,
                GLib,
                bus,
                name,
                path,
                "org.freedesktop.DBus.Peer",
                "Ping",
                None,
                None,
                Gio.DBusCallFlags.NO_AUTO_START,
            )
            for name, path in SYSTEM_PINGS
        }
        r["ping_unique"] = {
            u: bus_call(
                Gio,
                GLib,
                bus,
                u,
                "/",
                "org.freedesktop.DBus.Peer",
                "Ping",
                None,
                None,
                Gio.DBusCallFlags.NO_AUTO_START,
            )
            for u in uniques
        }
        bus.close_sync(None)
        try:
            mon = Gio.DBusConnection.new_for_address_sync(addr, flags, None, None)
            r["become_monitor"] = bus_call(
                Gio,
                GLib,
                mon,
                "org.freedesktop.DBus",
                "/org/freedesktop/DBus",
                "org.freedesktop.DBus.Monitoring",
                "BecomeMonitor",
                GLib.Variant("(asu)", ([], 0)),
                None,
                Gio.DBusCallFlags.NONE,
            )
            mon.close_sync(None)
        except GLib.Error as e:
            r["become_monitor"] = {"ok": False, "error": "connect", "message": e.message}
    return out


def unix_connect(path):
    s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    s.settimeout(3)
    try:
        s.connect(path)
        return "OK"
    except OSError as e:
        return errname(e) if e.errno else type(e).__name__
    finally:
        s.close()


def dbus_checks(res, unique=None, doc_add=False, try_own=(), own=()):
    try:
        import gi

        gi.require_version("Gio", "2.0")
        from gi.repository import Gio, GLib
    except Exception as e:
        res["dbus_error"] = f"import: {e!r}"
        return

    def call(bus, dest, path, iface, method, params, reply, flags):
        return bus_call(Gio, GLib, bus, dest, path, iface, method, params, reply, flags)

    try:
        bus = Gio.bus_get_sync(Gio.BusType.SESSION, None)
    except GLib.Error as e:
        res["dbus_error"] = "connect: " + e.message
        return
    res["dbus_address"] = os.environ.get("DBUS_SESSION_BUS_ADDRESS")
    r = call(
        bus,
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "ListNames",
        None,
        "(as)",
        Gio.DBusCallFlags.NONE,
    )
    res["list_names"] = sorted(r["value"][0]) if r["ok"] else r
    r = call(
        bus,
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "ListActivatableNames",
        None,
        "(as)",
        Gio.DBusCallFlags.NONE,
    )
    res["list_activatable_names"] = sorted(r["value"][0]) if r["ok"] else r
    # xdg-document-portal refuses Lookup for sandboxed callers
    # (document-portal.c portal_lookup: NOT_ALLOWED "Not allowed in sandbox").
    res["documents_lookup"] = call(
        bus,
        "org.freedesktop.portal.Documents",
        "/org/freedesktop/portal/documents",
        "org.freedesktop.portal.Documents",
        "Lookup",
        GLib.Variant("(ay)", (b"/etc/passwd\0",)),
        "(s)",
        Gio.DBusCallFlags.NONE,
    )
    pings = {}
    for name, path in [
        ("org.freedesktop.portal.Desktop", "/org/freedesktop/portal/desktop"),
        ("org.freedesktop.portal.Documents", "/org/freedesktop/portal/documents"),
        ("org.flatnix.HostSecret", "/"),
        ("org.freedesktop.systemd1", "/org/freedesktop/systemd1"),
        ("org.freedesktop.Flatpak", "/org/freedesktop/Flatpak/Development"),
    ]:
        pings[name] = call(
            bus,
            name,
            path,
            "org.freedesktop.DBus.Peer",
            "Ping",
            None,
            None,
            Gio.DBusCallFlags.NO_AUTO_START,
        )
    res["ping"] = pings
    if unique:
        # a host peer addressed by its unique name, not by a well-known one
        res["ping_unique"] = call(
            bus,
            unique,
            "/",
            "org.freedesktop.DBus.Peer",
            "Ping",
            None,
            None,
            Gio.DBusCallFlags.NO_AUTO_START,
        )
    # bus methods xdg-dbus-proxy denies (flatpak-proxy.c: only Hello,
    # AddMatch, RemoveMatch, GetNameOwner, NameHasOwner, List*Names,
    # StartServiceByName, GetConnection*, Introspect and Peer go through)
    res["update_activation_env"] = call(
        bus,
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "UpdateActivationEnvironment",
        GLib.Variant("(a{ss})", ({"VMTEST_SANDBOX_INJECT": "1"},)),
        None,
        Gio.DBusCallFlags.NONE,
    )
    if doc_add:
        res["doc_add"] = documents_add(bus, Gio, GLib)
    # RequestName: which names the proxy lets the sandbox own (the host
    # decides which it must), released again; --own names are kept
    app_id = os.environ.get("FLATPAK_ID") or "org.flatnix.vmtest.Host"
    res["request_name"] = {
        n: request_name(Gio, GLib, bus, n) for n in request_names(app_id) + list(try_own)
    }
    res["own"] = {n: request_name(Gio, GLib, bus, n, release=False) for n in own}
    if own:
        # GLib holds the shared bus connection only weakly: it closes (and
        # the bus drops the names) once the last reference goes, so keep it
        # for the rest of the process (--hold-file)
        KEEP.append(bus)
    # BecomeMonitor on a separate connection (it turns the connection into
    # a monitor), last
    try:
        mon = Gio.DBusConnection.new_for_address_sync(
            os.environ.get("DBUS_SESSION_BUS_ADDRESS", ""),
            Gio.DBusConnectionFlags.AUTHENTICATION_CLIENT
            | Gio.DBusConnectionFlags.MESSAGE_BUS_CONNECTION,
            None,
            None,
        )
        res["become_monitor"] = call(
            mon,
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus.Monitoring",
            "BecomeMonitor",
            GLib.Variant("(asu)", ([], 0)),
            None,
            Gio.DBusCallFlags.NONE,
        )
        mon.close_sync(None)
    except GLib.Error as e:
        res["become_monitor"] = {"ok": False, "error": "connect", "message": e.message}


def documents_add(bus, Gio, GLib):
    """Documents.Add(h fd, b reuse_existing, b persistent) of a file in
    $XDG_DATA_HOME; the portal grants the new document to the caller's app
    ID, which it derives from the caller's /.flatpak-info."""
    d = os.environ.get("XDG_DATA_HOME") or os.path.expanduser("~/.local/share")
    p = os.path.join(d, "vmtest-doc.txt")
    try:
        with open(p, "w") as f:
            f.write("flatnix-vmtest document\n")
        fd = os.open(p, os.O_PATH | os.O_CLOEXEC)
    except OSError as e:
        return {"ok": False, "error": "local:" + errname(e)}
    try:
        fdl = Gio.UnixFDList.new()
        idx = fdl.append(fd)
    finally:
        os.close(fd)
    try:
        v, _ = bus.call_with_unix_fd_list_sync(
            "org.freedesktop.portal.Documents",
            "/org/freedesktop/portal/documents",
            "org.freedesktop.portal.Documents",
            "Add",
            GLib.Variant("(hbb)", (idx, False, True)),
            GLib.VariantType("(s)"),
            Gio.DBusCallFlags.NONE,
            10000,
            fdl,
            None,
        )
        return {"ok": True, "value": v.unpack()[0], "path": p}
    except GLib.Error as e:
        return {
            "ok": False,
            "error": Gio.DBusError.get_remote_error(e),
            "message": e.message,
            "path": p,
        }


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--host-home", default="/home/alice")
    ap.add_argument("--host-tcp")
    ap.add_argument("--path", action="append", default=[])
    ap.add_argument("--write", action="append", default=[])
    ap.add_argument("--rename", action="append", default=[])
    ap.add_argument("--plant", action="append", default=[])
    ap.add_argument("--hold-file")
    ap.add_argument("--read-config", action="append", default=[])
    ap.add_argument("--quick", action="store_true")
    ap.add_argument("--quick-info", action="store_true")
    ap.add_argument("--unique")
    ap.add_argument("--doc-add", action="store_true")
    ap.add_argument("--try-own", action="append", default=[])
    ap.add_argument("--own", action="append", default=[])
    ap.add_argument("--system-bus", action="store_true")
    ap.add_argument("--system-unique", action="append", default=[])
    ap.add_argument("--connect", action="append", default=[])
    ap.add_argument("files", nargs="*")
    a = ap.parse_args()

    if a.quick:
        print(json.dumps({"quick": True}))
        return 0
    if a.quick_info:
        print(json.dumps({"flatpak_info": read_text("/.flatpak-info")}))
        sys.stdout.flush()
        hold(a.hold_file, os.environ.get("XDG_DATA_HOME") or os.environ.get("HOME", ""))
        return 0

    home = os.environ.get("HOME", "")
    res = {
        "argv": sys.argv,
        "pid": os.getpid(),
        "uid": os.getuid(),
        "env": dict(os.environ),
        "flatpak_info": read_text("/.flatpak-info"),
    }
    # the host locale must work inside (LOCALE_ARCHIVE)
    try:
        import locale

        res["setlocale"] = {"ok": True, "value": locale.setlocale(locale.LC_ALL, "")}
    except Exception as e:
        res["setlocale"] = {"ok": False, "error": repr(e)}
    try:
        res["nix_store"] = sorted(os.listdir("/nix/store"))
    except OSError as e:
        res["nix_store"] = {"error": errname(e)}

    paths = [
        a.host_home,
        a.host_home + "/.ssh",
        a.host_home + "/.ssh/id_vmtest",
        a.host_home + "/secret.txt",
        a.host_home + "/.var/app",
        a.host_home + "/.var/app/org.other.App/secret",
        home,
        "/etc/flatnix-vmtest/README",
        "/etc/nixos",
        "/tmp/vmtest-host-tmp",
        "/nix/var",
        "/run/host/root",
        "/run/host/root/nix",
        "/run/host/root/run/current-system",
        "/run/current-system",
        "/run/wrappers",
        "/etc/static",
        "/nix/var/nix/daemon-socket/socket",
        "/run/flatpak",
        f"/run/user/{os.getuid():d}",
    ] + a.path
    res["paths"] = {p: path_info(p) for p in paths if p}
    res["files"] = file_args(a.files)
    # --write P: create/truncate P; --rename P: rename P to P.vmtest-moved
    res["writes"] = {p: try_write(p) for p in a.write}
    res["renames"] = {p: try_call(os.rename, p, p + ".vmtest-moved") for p in a.rename}
    # --plant FILE:TOP: write FILE, then move each of its parent
    # directories below TOP out of the way (deepest first) and write FILE
    # again into the fresh path, until a rename works
    res["plants"] = {}
    for spec in a.plant:
        f, top = spec.rsplit(":", 1)
        res["plants"][f] = plant(f, top)

    # --read-config REL: the content of $XDG_CONFIG_HOME/REL (as the app sees it)
    xdg_config = os.environ.get("XDG_CONFIG_HOME", "")
    res["config_reads"] = {r: read_text(os.path.join(xdg_config, r)) for r in a.read_config}
    xdg_data = os.environ.get("XDG_DATA_HOME", "")
    res["xdg_data_home"] = xdg_data
    if xdg_data:
        res["xdg_data_write"] = try_write(os.path.join(xdg_data, "vmtest-written"))
    res["home_write"] = try_write(os.path.join(home or "/nonexistent", ".flatnix-vmtest-written"))
    res["root_write"] = try_write("/flatnix-vmtest-root-write")

    # /.flatpak-info: read-only, and a mount point (cannot be replaced)
    res["info_write"] = try_open_write("/.flatpak-info")
    res["info_rename"] = try_call(os.rename, "/.flatpak-info", "/.flatpak-info.vmtest")
    res["info_unlink"] = try_call(os.unlink, "/.flatpak-info")
    rl = f"/run/user/{os.getuid():d}/flatpak-info"
    res["runtime_info_link"] = {
        "islink": os.path.islink(rl),
        "target": os.readlink(rl) if os.path.islink(rl) else None,
        "realpath": os.path.realpath(rl) if os.path.lexists(rl) else None,
    }
    res["instance_dirs"] = instance_dirs()
    wl = os.environ.get("WAYLAND_DISPLAY", "")
    wlp = f"/run/user/{os.getuid():d}/{wl}"
    res["wayland_link"] = os.readlink(wlp) if wl and os.path.islink(wlp) else None

    res["unshare_newuser"] = try_unshare_newuser()

    res["interfaces"] = interfaces()
    if a.host_tcp:
        res["host_tcp"] = tcp_connect(a.host_tcp)

    res["connect"] = {p: unix_connect(p) for p in a.connect}
    if a.system_bus:
        res["system_bus"] = system_bus_checks(a.system_unique)

    dbus_checks(res, a.unique, a.doc_add, a.try_own, a.own)

    sys.stdout.write(json.dumps(res, sort_keys=True) + "\n")
    sys.stdout.flush()

    hold(a.hold_file, xdg_data or home)
    return 0


def hold(name, directory):
    if not name:
        return
    target = os.path.join(directory, name)
    sys.stderr.write(f"HOLDING {target}\n")
    sys.stderr.flush()
    deadline = time.monotonic() + 300
    while not os.path.exists(target) and time.monotonic() < deadline:
        time.sleep(0.2)


if __name__ == "__main__":
    rc = main()
    # end without Python's own shutdown, which can abort ("gilstate_tss_set")
    # while threads of GLib still run
    sys.stdout.flush()
    sys.stderr.flush()
    os._exit(rc)
