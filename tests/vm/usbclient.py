# SPDX-License-Identifier: GPL-3.0-or-later
"""org.freedesktop.portal.Usb client for vm-host-services.

    usbclient.py [--writable] [DEVICE-ID ...]

Runs inside a flatnix sandbox. Calls EnumerateDevices, then (when device
ids are given) AcquireDevices for them, waits for the Response of its
Request and calls FinishAcquireDevices until it reports finished (at most
FINISH_CALLS times; a portal that never does is recorded in finish_error,
as is a call that fails). Each fd
the portal hands over is checked: its access mode, the major number of the
device it refers to, and the vendor and product in the USB device
descriptor read from it. Prints one JSON report:

    {"enumerated": {id: {"vendor": v, "product": p, "device_file": f}},
     "acquire_error": str | null, "handle": str | null,
     "response": int | null, "finish_error": str | null,
     "results": [{"id", "success", "error", "fd_mode", "fd_major",
                  "fd_vendor", "fd_product"}]}
"""

import fcntl
import json
import os
import stat
import sys

import gi

gi.require_version("Gio", "2.0")
from gi.repository import Gio, GLib  # noqa: E402

DEST = "org.freedesktop.portal.Desktop"
PATH = "/org/freedesktop/portal/desktop"
IFACE = "org.freedesktop.portal.Usb"
TOKEN = "flatnix_vmtest_usb"
TIMEOUT_MS = 60_000
# FinishAcquireDevices may hand over the devices in several batches; the
# tests acquire one device at a time
FINISH_CALLS = 4


def call(bus, method, args, reply_type, fds=False):
    if fds:
        res, fdlist = bus.call_with_unix_fd_list_sync(
            DEST,
            PATH,
            IFACE,
            method,
            args,
            GLib.VariantType(reply_type),
            Gio.DBusCallFlags.NONE,
            TIMEOUT_MS,
            None,
            None,
        )
        return res.unpack(), fdlist
    return bus.call_sync(
        DEST,
        PATH,
        IFACE,
        method,
        args,
        GLib.VariantType(reply_type),
        Gio.DBusCallFlags.NONE,
        TIMEOUT_MS,
        None,
    ).unpack()


def inspect(fd: int) -> dict:
    mode = {os.O_RDONLY: "r", os.O_WRONLY: "w", os.O_RDWR: "rw"}[
        fcntl.fcntl(fd, fcntl.F_GETFL) & os.O_ACCMODE
    ]
    st = os.fstat(fd)
    out = {"fd_mode": mode, "fd_major": os.major(st.st_rdev) if stat.S_ISCHR(st.st_mode) else None}
    # usbfs: reading the device node gives the device descriptor first
    desc = os.pread(fd, 18, 0)
    if len(desc) >= 12 and desc[1] == 1:
        out["fd_vendor"] = f"{int.from_bytes(desc[8:10], 'little'):04x}"
        out["fd_product"] = f"{int.from_bytes(desc[10:12], 'little'):04x}"
    return out


def main() -> None:
    args = sys.argv[1:]
    writable = "--writable" in args
    ids = [a for a in args if a != "--writable"]
    report = {
        "enumerated": {},
        "acquire_error": None,
        "handle": None,
        "response": None,
        "finish_error": None,
        "results": [],
    }
    bus = Gio.bus_get_sync(Gio.BusType.SESSION, None)

    (devices,) = call(bus, "EnumerateDevices", GLib.Variant("(a{sv})", ({},)), "(a(sa{sv}))")
    for dev_id, info in devices:
        props = info.get("properties", {})
        report["enumerated"][dev_id] = {
            "vendor": props.get("ID_VENDOR_ID"),
            "product": props.get("ID_MODEL_ID"),
            "device_file": info.get("device-file"),
        }

    if ids:
        loop = GLib.MainLoop()
        responses: dict[str, int] = {}

        def on_response(_conn, _sender, path, _iface, _signal, params):
            responses[path] = params.unpack()[0]
            if path == report["handle"]:
                loop.quit()

        unique = bus.get_unique_name()[1:].replace(".", "_")
        expected = f"/org/freedesktop/portal/desktop/request/{unique}/{TOKEN}"
        bus.signal_subscribe(
            DEST,
            "org.freedesktop.portal.Request",
            "Response",
            None,
            None,
            Gio.DBusSignalFlags.NONE,
            on_response,
        )
        access = {"writable": GLib.Variant("b", True)} if writable else {}
        try:
            (handle,) = call(
                bus,
                "AcquireDevices",
                GLib.Variant(
                    "(sa(sa{sv})a{sv})",
                    ("", [(i, access) for i in ids], {"handle_token": GLib.Variant("s", TOKEN)}),
                ),
                "(o)",
            )
        except GLib.Error as e:
            report["acquire_error"] = e.message
        else:
            report["handle"] = handle
            report["handle_expected"] = handle == expected
            if handle not in responses:
                GLib.timeout_add(TIMEOUT_MS, loop.quit)
                loop.run()
            report["response"] = responses.get(handle)
            finished = False
            calls = 0
            while not finished:
                if calls == FINISH_CALLS:
                    report["finish_error"] = (
                        f"not finished after {FINISH_CALLS} FinishAcquireDevices calls"
                    )
                    break
                calls += 1
                try:
                    (results, finished), fdlist = call(
                        bus,
                        "FinishAcquireDevices",
                        GLib.Variant("(oa{sv})", (handle, {})),
                        "(a(sa{sv})b)",
                        fds=True,
                    )
                except GLib.Error as e:
                    report["finish_error"] = e.message
                    break
                fds = fdlist.steal_fds() if fdlist is not None else []
                for dev_id, res in results:
                    entry = {"id": dev_id, "success": res.get("success"), "error": res.get("error")}
                    if res.get("success") and "fd" in res:
                        entry.update(inspect(fds[res["fd"]]))
                    report["results"].append(entry)
    print(json.dumps(report))


if __name__ == "__main__":
    main()
    # end without Python's own shutdown, which can abort ("gilstate_tss_set")
    # while threads of GLib still run
    sys.stdout.flush()
    sys.stderr.flush()
    os._exit(0)
