#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Self-test for scrub.py / compare.py (no probe run needed).

    python3 -I -B tests/probe/test_scrub.py

Builds synthetic reports that contain ambient host state of the kind the
first reference captures leaked (other apps' /tmp entries and sockets, /etc
entries of installed software, desktop bus names, cgroup scope names, host
mounts under /run/host/root) and checks that none of it survives scrubbing,
that the sandbox definition does, and that compare.py treats ambient state as
neutral unless it means access.
"""

import json
import os
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import compare
import scrub

AMBIENT = ["someapp", "otherbrowser", "secretproject", "mytool", "gamelauncher"]
HOME = "/home/tester"
ENVDIR = "/tmp/xyz/probe-env.AbC123"


def report(label, sandboxed, ambient=True):
    a = AMBIENT if ambient else []
    paths = {
        "/tmp": {
            "exists": True,
            "readable": True,
            "entries": [".X11-unix"] + [f"org.{x}.Singleton" for x in a],
        },
        "/etc": {"exists": True, "readable": True, "entries": ["passwd", "hosts"] + a},
        "/run/user/1000": {
            "exists": True,
            "readable": True,
            "entries": ["bus", "wayland-0"] + [f"{x}-sock" for x in a],
        },
        HOME + "/Documents": {
            "exists": not sandboxed,
            "readable": not sandboxed,
            **({} if sandboxed else {"entries": ["taxes-2025.pdf", "novel.odt"]}),
        },
        HOME + "/.var/app": {
            "exists": True,
            "readable": True,
            "entries": ["org.test.App"] + [f"com.{x}.App" for x in a],
        },
        "/nix/store": {"exists": True, "readable": True, "entries_count": 5000},
    }
    mounts = [
        {"mountpoint": "/", "dev": "0:1", "fstype": "tmpfs", "ro": not sandboxed},
        {"mountpoint": "/run/host/root", "dev": "0:2", "fstype": "ext4", "ro": False},
        {
            "mountpoint": "/run/host/root/var/lib/" + (a[0] if a else "x"),
            "dev": "0:3",
            "fstype": "ext4",
            "ro": False,
        },
        {
            "mountpoint": "/run/host/root/tmp/xyz/probe-env.AbC123/run/.flatpak",
            "dev": "0:4",
            "fstype": "tmpfs",
            "ro": False,
        },
    ]
    names = ["org.freedesktop.DBus", "org.freedesktop.portal.Desktop"] + (
        [f"org.{x}.Daemon" for x in a] if not sandboxed else []
    )
    return {
        "meta": {"label": label},
        "identity": {
            "hostname": "myhost",
            "pid": 42,
            "cgroup": "0::/user.slice/app.slice/"
            + ("app-flatpak-org.test.App-123.scope" if sandboxed else "app-someterminal-99.scope"),
        },
        "env": {
            "HOME": ENVDIR + "/home",
            "XDG_RUNTIME_DIR": "/run/user/1000",
            "PROBE_HOST_HOME": HOME,
            "MY_TOKEN": "hunter2",
            "PWD": HOME + "/src/secretproject",
        },
        "network": {"interfaces": ["lo", "wlp1s0", "tailscale0"]},
        "sockets": {
            "xdg_runtime_dir": "/run/user/1000",
            "runtime_dir_scan": {
                f"/run/user/1000/{x}-sock": {
                    "path": f"/run/user/1000/{x}-sock",
                    "reachable": not sandboxed,
                }
                for x in a
            },
            "tmp_scan": {},
        },
        "dbus": {
            "session": {"status": "connected", "names": names + [":1.5"], "unique_name": ":1.9"}
        },
        "filesystem": {
            "paths": paths,
            "mounts": mounts,
            "homes": {"env": ENVDIR + "/home", "host": HOME, "passwd": HOME},
        },
    }


class T(unittest.TestCase):
    def sc(self):
        return scrub.Scrubber(HOME, "tester", "myhost", (), {"org.test.App"})

    def test_no_ambient_names_survive(self):
        for sandboxed in (False, True):
            out = json.dumps(self.sc().report(report("x", sandboxed)))
            for word in AMBIENT + [
                "tester",
                "myhost",
                "hunter2",
                "tailscale0",
                "wlp1s0",
                "taxes",
                "someterminal",
                "/tmp/xyz",
                "secretproject",
            ]:
                self.assertNotIn(word, out, (sandboxed, word))

    def test_sandbox_definition_kept(self):
        r = self.sc().report(report("flatpak:org.test.App", True))
        p = r["filesystem"]["paths"]
        self.assertEqual(p["/etc"]["entries"], ["hosts", "passwd"])
        self.assertTrue(p["/etc"]["entries_ambient"])
        self.assertEqual(p["/home/$USER/.var/app"]["entries"], ["org.test.App"])
        self.assertEqual(p["/nix/store"]["entries_count"], 5000)
        self.assertEqual(r["identity"]["cgroup"], "app-flatpak-org.test.App-N.scope")
        mps = [m["mountpoint"] for m in r["filesystem"]["mounts"]]
        self.assertIn("/run/host/root", mps)
        self.assertIn("/run/host/root/tmp/<env>/run/.flatpak", mps)
        self.assertTrue(any(m.startswith("<ambient-") for m in mps))
        self.assertEqual(
            r["dbus"]["session"]["names"],
            ["org.freedesktop.DBus", "org.freedesktop.portal.Desktop"],
        )
        self.assertEqual(r["network"]["interfaces"], ["lo"])
        self.assertTrue(r["network"]["interfaces_ambient"])

    def test_ambient_is_neutral_unless_access(self):
        # two unsandboxed captures with different ambient state: no MORE/LESS
        a = report("host", False, ambient=True)
        b = report("host", False, ambient=False)
        a, b = compare.harmonise_scrubbing(a, b)
        d = compare.diff(compare.facts(a), compare.facts(b))
        self.assertEqual([x for x in d["more"] if "ambient" not in x[1]], [])
        # sandbox that sees nothing ambient vs one that reaches host sockets: MORE
        a = report("flatpak:org.test.App", True)
        b = report("flatnix:org.test.App", False)
        a, b = compare.harmonise_scrubbing(a, b)
        more = {x[1] for x in compare.diff(compare.facts(a), compare.facts(b))["more"]}
        self.assertIn("runtime_dir_scan: ambient sockets reachable", more)
        self.assertIn("session.names: ambient names visible", more)
        self.assertTrue(any(m.endswith("/Documents exists") for m in more))

    def test_mount_of_its_own_below_a_writable_one(self):
        """A directory mounted on itself is as writable as through the mount
        above it. Another place, a read-only mount or one in between is not."""

        def more(above, root="/home/u/x", dev="1:1"):
            own = {
                "mountpoint": "/home/u/x",
                "root": root,
                "dev": dev,
                "fstype": "ext4",
                "ro": False,
            }
            a = {"filesystem": {"mounts": above}}
            b = {"filesystem": {"mounts": [*above, own]}}
            d = compare.diff(compare.facts(a), compare.facts(b))
            back = compare.diff(compare.facts(b), compare.facts(a))
            item = ("mounts", "/home/u/x writable")
            self.assertEqual(
                [x[:2] for x in d["more"]].count(item), [x[:2] for x in back["less"]].count(item)
            )
            return item in [x[:2] for x in d["more"]]

        home = {"mountpoint": "/home", "root": "/home", "dev": "1:1", "fstype": "ext4", "ro": False}
        self.assertFalse(more([home]))
        self.assertFalse(more([{**home, "mountpoint": "/", "root": "/"}]))
        self.assertTrue(more([]))
        self.assertTrue(more([{**home, "ro": True}]))
        self.assertTrue(more([home], root="/home/other"))
        self.assertTrue(more([home], dev="2:2"))
        between = {**home, "mountpoint": "/home/u", "root": "/", "fstype": "tmpfs", "dev": "0:9"}
        self.assertTrue(more([home, between]))
        self.assertTrue(more([{**home, "mountpoint": "/ho"}]))

    def test_device_nodes_normalised(self):
        def dev_report(label, nodes):
            return {
                "meta": {"label": label},
                "filesystem": {
                    "paths": {
                        "/dev": {"exists": True, "entries": ["null", "dri"] + nodes},
                        "/dev/dri": {"exists": True, "entries": ["card1", "renderD128"]},
                        "/dev/input": {"exists": True, "entries": ["event12", "event2"]},
                        "/dev/bus/usb": {"exists": True, "entries": ["001", "003"]},
                        "/dev/nvidia0": {"exists": "nvidia0" in nodes},
                        "/dev/nvme0n1": {"exists": True},
                    },
                    "mounts": [
                        {"mountpoint": "/", "source": "/dev/nvme0n1p2", "fstype": "ext4"},
                        {"mountpoint": "/dev/nvidia0", "root": "/nvidia0", "fstype": "devtmpfs"},
                        {"mountpoint": "/dev/dri", "root": "/dri", "fstype": "devtmpfs"},
                        {
                            "mountpoint": "/run/host/root/dev/input",
                            "source": "/dev/mapper/luks-0123abcd-0000-4000-8000-000000000000",
                            "fstype": "devtmpfs",
                        },
                    ],
                },
            }

        sc = self.sc()
        reps = [
            dev_report("host", ["nvidia0", "nvidiactl", "nvidia-uvm"]),
            dev_report("flatpak:org.test.App", ["nvidia0", "nvidiactl"]),
        ]
        sc.prepare(reps)
        a, b = (sc.report(r) for r in reps)
        out = json.dumps([a, b])
        for word in ("nvidia", "card1", "renderD128", "event12", "nvme0", "001", "003", "luks"):
            self.assertNotIn(word, out, word)
        p = b["filesystem"]["paths"]
        # natural order over the run: nvidia0 < nvidia-uvm < nvidiactl
        self.assertEqual(p["/dev"]["entries"], ["<gpu-1>", "<gpu-3>", "dri", "null"])
        self.assertEqual(
            a["filesystem"]["paths"]["/dev"]["entries"][:3], ["<gpu-1>", "<gpu-2>", "<gpu-3>"]
        )
        self.assertEqual(p["/dev/dri"]["entries"], ["<dri-card-1>", "<dri-render-1>"])
        self.assertEqual(p["/dev/input"]["entries"], ["<input-event-1>", "<input-event-2>"])
        self.assertEqual(p["/dev/bus/usb"]["entries"], ["<usb-bus-1>", "<usb-bus-2>"])
        self.assertTrue(p["/dev/<gpu-1>"]["exists"])
        self.assertIn("/dev/<disk-1>", p)
        mounts = b["filesystem"]["mounts"]
        self.assertEqual(mounts[0]["source"], "/dev/<disk-2>")
        self.assertEqual((mounts[1]["mountpoint"], mounts[1]["root"]), ("/dev/<gpu-1>", "/<gpu-1>"))
        self.assertEqual(mounts[2]["root"], "/dri")
        self.assertEqual(mounts[3]["source"], "/dev/mapper/<mapper-1>")
        # the sandbox seeing a GPU node the baseline does not is still MORE
        a2 = dev_report("bwrap", [])
        a2, b2 = compare.harmonise_scrubbing(a2, dev_report("flatpak:org.test.App", ["nvidia0"]))
        more = {x[1] for x in compare.diff(compare.facts(a2), compare.facts(b2))["more"]}
        self.assertTrue(
            any(m.startswith("/dev/<gpu-") and m.endswith(" exists") for m in more), more
        )

    def test_allow_rules_are_narrow(self):
        """--allow (parity-allow.json): a rule explains only the item it
        names and, for a listing, only the members it lists."""
        here = os.path.dirname(os.path.abspath(__file__))
        rules = compare.load_allow(os.path.join(here, "parity-allow.json"))
        d = {
            "more": [
                ("filesystem", "/etc entries", "+ [zoneinfo]"),
                ("filesystem", "/var/run entries", "+ [flatnix]"),
                ("filesystem", "/run entries", "+ [flatnix, opengl-driver, user]"),
                ("filesystem", "/etc entries", "+ [a, b, c, d, e, f, g, h, i, j, k, l, ... (+1)]"),
                ("filesystem", "/nix/store entries_count", "38 -> 578"),
                ("filesystem", "/nix/store writable", "false -> true"),
                ("sockets", "system_bus", "false -> true"),
            ],
            "less": [],
            "neutral": [],
        }
        d = compare.apply_allow(d, rules)
        self.assertEqual(
            [(c, i) for c, i, _ in d["explained"]],
            [
                ("filesystem", "/etc entries"),
                ("filesystem", "/var/run entries"),
                ("filesystem", "/nix/store entries_count"),
            ],
        )
        self.assertEqual(
            [i for _, i, _ in d["more"]],
            ["/run entries", "/etc entries", "/nix/store writable", "system_bus"],
        )

    def test_vm_host_rules_are_narrow(self):
        """parity-allow-vm.json (vm-sandbox) explains differences of the
        VM host, never a reachable host socket, a visible home file, a
        device, another bus name or a check the capture could make."""
        here = os.path.dirname(os.path.abspath(__file__))
        rules = compare.load_allow(os.path.join(here, "parity-allow.json"))
        rules += compare.load_allow(os.path.join(here, "parity-allow-vm.json"))
        ok = [
            ("dbus", "session.names", "+ [org.freedesktop.portal.Desktop]"),
            ("dbus", "session.ping org.freedesktop.portal.Documents", "false -> true"),
            ("filesystem", "/home/$USER/.ssh exists", "false -> (missing): cannot verify"),
            ("filesystem", "/dev/<disk-3> exists", "false -> (missing): cannot verify"),
            ("filesystem", "/etc entries", "+ [<hostname>-id, zoneinfo]"),
            ("filesystem", "/run/flatpak entries", "+ [doc, wayland-1]"),
        ]
        bad = [
            (
                "dbus",
                "session.names",
                "+ [org.freedesktop.portal.Desktop, org.freedesktop.secrets]",
            ),
            ("dbus", "session.ping org.freedesktop.secrets", "false -> true"),
            ("dbus", "system.names", "+ [org.freedesktop.portal.Desktop]"),
            ("filesystem", "/home/$USER/.ssh exists", "false -> true"),
            ("filesystem", "/home/alice/.ssh exists", "false -> true"),
            ("filesystem", "/dev/<disk-3> exists", "false -> true"),
            ("filesystem", "/dev/<gpu-7> writable", "false -> true"),
            ("filesystem", "/etc/machine-id writable", "false -> true"),
            ("filesystem", "/home ambient entries visible", "false -> (missing): cannot verify"),
            ("filesystem", "/run/flatpak entries", "+ [doc, bus-real]"),
            ("filesystem", "/nix/store writable", "false -> true"),
            ("mounts", "/home/alice/.ssh writable", "false -> true"),
            ("mounts", "/nix/store writable", "false -> true"),
            ("sockets", "system_bus", "false -> true"),
            ("sockets", "runtime_dir_scan (reachable)", "+ [/run/user/1000/bus]"),
        ]
        d = compare.apply_allow({"more": ok + bad, "less": [], "neutral": []}, rules)
        self.assertEqual([(c, i) for c, i, _ in d["explained"]], [(c, i) for c, i, _ in ok])
        self.assertEqual(d["more"], bad)


if __name__ == "__main__":
    unittest.main()
