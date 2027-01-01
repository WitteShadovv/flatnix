# SPDX-License-Identifier: GPL-3.0-or-later
#
# Tests of flatnix-build-check (lib/buildcheck), the check of a finished
# wrapper. The builder's own output must pass, and the same output with one
# thing changed must not.
#   python3 -I -B lib/tests/test_build_check.py <lib/buildcheck> <lib/mkprofile> <lib/data> \
#     <fixture db dir>

import contextlib
import io
import json
import os
import random
import re
import shutil
import subprocess
import sys
import tempfile
import tracemalloc
import unittest
from unittest import mock

BUILDCHECK, MKPROFILE, DATA, DB = (os.path.abspath(p) for p in sys.argv[1:5])
del sys.argv[1:5]
sys.path[:0] = [BUILDCHECK, MKPROFILE]

import flatnix_build_check as B  # noqa: E402
from flatnix_mkprofile import cli as builder  # noqa: E402
from flatnix_mkprofile import wrap as W  # noqa: E402

BUILDER = [m for n, m in sys.modules.items() if n.startswith("flatnix_mkprofile.")]

UNITS = ("lib/systemd/user", "share/systemd/user", "etc/xdg/systemd/user")
SYSTEM = "lib/systemd/system"
SEEDS = range(80)


class Build(unittest.TestCase):
    """Packages in a store of their own, wrapped by the real builder."""

    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.tmp = os.path.realpath(self._tmp.name)
        self.addCleanup(self._tmp.cleanup)
        self.store = self.tmp + "/nix/store"
        self.patch(B, "STORE", self.store + "/")
        for mod in [m for m in BUILDER if hasattr(m, "STORE")]:
            self.patch(mod, "STORE", self.store)
            for name, v in list(vars(mod).items()):
                if isinstance(v, re.Pattern) and "/nix/store/" in str(v.pattern):
                    text = v.pattern.replace("/nix/store/", re.escape(self.store) + "/")
                    self.patch(mod, name, re.compile(text))
        self.launcher = self.put(self.path("0", "flatnix-run-1") + "/bin/flatnix-run", "", 0o755)
        self.shell = self.put(self.path("1", "bash-5") + "/bin/bash", "", 0o755)
        self.fresh()

    def patch(self, *args):
        p = mock.patch.object(*args)
        p.start()
        self.addCleanup(p.stop)

    def fresh(self):
        """An app, a package it links to, and one the user excludes."""
        self.pkg, self.dep, self.tool = (
            self.path(c, n) for c, n in (("a", "app-1.0"), ("b", "appdata-1"), ("c", "tool-1"))
        )
        self.out = self.path("f", "app-1.0")
        for d in (self.pkg, self.dep, self.tool, self.out):
            os.unlink(d) if os.path.islink(d) else shutil.rmtree(d, ignore_errors=True)
        self.put(self.pkg + "/bin/app", "#!/bin/sh\n", 0o755)
        self.put(self.dep + "/bin/x", "#!/bin/sh\n", 0o755)
        self.put(self.tool + "/bin/tool", "#!/bin/sh\n", 0o755)
        self.put(
            self.pkg + "/share/applications/org.example.App.desktop",
            "[Desktop Entry]\nType=Application\nName=App\nExec=app %U\n",
        )

    def path(self, c, name):
        return f"{self.store}/{c * 32}-{name}"

    def put(self, path, text, mode=0o644):
        os.makedirs(os.path.dirname(path), exist_ok=True)
        if os.path.lexists(path):
            os.unlink(path)
        with open(path, "w", encoding="utf-8", newline="") as f:
            f.write(text)
        os.chmod(path, mode)
        return path

    def link(self, path, target):
        os.makedirs(os.path.dirname(path), exist_ok=True)
        if os.path.lexists(path):
            os.unlink(path)
        os.symlink(target, path)

    def build(self, **spec):
        """Wrap the package as a wrapper's build does. Returns the manifest."""
        packages = sorted({self.pkg, os.path.realpath(self.pkg), self.dep, self.tool})
        self.attrs = {
            "outputs": {"out": self.out},
            "closure": [{"path": p, "references": packages} for p in packages],
            "flatnix": {
                "package": {
                    "name": "app-1.0",
                    "outputs": {"out": self.pkg},
                    "outputsToInstall": ["out"],
                },
                "launcher": self.launcher,
                "shell": self.shell,
                "db": {
                    "permissions": DB + "/flathub-permissions.json",
                    "runtimes": DB + "/flathub-runtimes.json",
                    "desktopIndex": DB + "/desktop-id-index.json",
                    "meta": DB + "/flathub-permissions.meta.json",
                },
                "data": {
                    "aliases": DATA + "/aliases.json",
                    "excludes": DATA + "/excludes.json",
                    "nixOverrides": DATA + "/nix-overrides.json",
                },
                "exclude": ["tool"],
                "overrides": {},
                "fhs": {"binSh": self.shell, "usrBinEnv": self.shell},
                "profileDefaults": {
                    "hostClosures": {"index": [], "fallback": "nix-store"},
                    "seccomp": {"filtersDir": self.store},
                    "tools": {},
                    "flatpakInfo": {"arch": "x86_64"},
                    "options": {},
                },
                **spec,
            },
        }
        attrs = self.put(self.tmp + "/attrs.json", json.dumps(self.attrs))
        with (
            mock.patch.dict(os.environ, {"NIX_ATTRS_JSON_FILE": attrs}),
            contextlib.redirect_stderr(io.StringIO()) as log,
        ):
            status = builder.main(["wrap", "--manifest", self.tmp + "/manifest.json"])
        self.assertEqual(status, 0, log.getvalue())
        with open(self.tmp + "/manifest.json") as f:
            self.manifest = json.load(f)
        return self.manifest

    def check(self):
        c = B.Check(self.attrs, self.manifest)
        c.run()
        self.starts = c.starts
        return c.findings

    def launched(self, args=""):
        return f"{self.launcher} --profile {self.profile()} -- {self.pkg}/bin/app{args}"

    def profile(self):
        d = self.out + "/share/flatnix/"
        return d + next(n for n in sorted(os.listdir(d)) if n.endswith(".profile.json"))


class ChangedOutput(Build):
    """One finished wrapper, with one file more or one file changed."""

    def setUp(self):
        super().setUp()
        self.build()
        self.assertEqual(self.check(), [])

    def reports(self, rel, text, want, mode=0o644):
        """The wrapper with `text` at `rel` has a finding that says `want`, or
        none for None."""
        p = f"{self.out}/{rel}"
        if text.startswith("-> "):
            self.link(p, text[3:])
        else:
            self.put(p, text, mode)
        found = self.check()
        os.unlink(p)
        self.assertEqual(self.check(), [], "the change was not undone")
        if want is None:
            self.assertEqual(found, [], text)
        else:
            self.assertTrue(any(rel in f and want in f for f in found), f"{text!r}: {found}")

    def test_programs(self):
        good = f'#!{self.shell}\nexec {self.launched()} "$@"\n'
        self.reports("bin/b", good, None, 0o755)
        self.reports("bin/b", good + "\nevil\n", "cannot be checked", 0o755)
        self.reports("bin/b", good[:-1], "outside the sandbox", 0o755)
        self.reports("bin/b", good[:-1] + " " * (1 << 16) + "\n", "outside the sandbox", 0o755)
        self.reports("bin/b", "#!/bin/sh\nevil\n", None)  # cannot be started
        for d in ("bin", "sbin", "libexec", "bin/sub"):
            self.reports(d + "/b", f"-> {self.pkg}/bin/app", "outside the sandbox")
        other = f"{self.pkg}/share/flatnix/x.profile.json"
        self.put(other, "{}")
        for a, b in (
            (self.shell, self.pkg + "/bin/sh"),
            ("exec ", "evil; exec "),
            ("exec ", "exec env X=1 "),
            ("exec ", ""),
            ("\nexec", "\nevil\nexec"),
            (' "$@"', ' "$@"; evil'),
            (' "$@"', " $(evil)"),
            (' "$@"', ' "`evil`"'),
            (self.launcher, self.pkg + "/bin/flatnix-run"),
            (self.profile(), other),
            ("--profile", "--env=X=1 --profile"),
            (" -- ", " --share=network -- "),
        ):
            self.assertIn(a, good)
            want = "outside the sandbox" if b[-1:] not in ("l", ")", '"') else "cannot be checked"
            self.reports("bin/b", good.replace(a, b, 1), want, 0o755)

    def test_a_linked_profile(self):
        """A file of the package is no profile of this build, wherever it is
        linked."""
        self.put(self.pkg + "/evil.json", "{}")
        p = self.out + "/share/flatnix/evil.profile.json"
        self.link(p, self.pkg + "/evil.json")
        self.reports(
            "share/applications/b.desktop",
            f"[Desktop Entry]\nExec={self.launcher} --profile {p} -- x\n",
            "outside the sandbox",
        )

    def test_desktop_entries(self):
        run = self.launched()
        bad = "outside the sandbox"
        cannot = "cannot be checked"
        for text, want in (
            (f"Exec={run} %U", None),
            (f"Exec={run} --file-forwarding", None),
            (f'Exec={run} "a;b" "\\\\$HOME" \'c&d\' %F', None),
            (f"TryExec={self.out}/bin/app", None),
            ("TryExec=app", None),
            ("Exec=", None),
            ("Exec=app", bad),
            (f"Exec={self.pkg}/bin/app", bad),
            (f" Exec\t = {self.pkg}/bin/app", bad),
            (f"Exec[de]={self.pkg}/bin/app", bad),
            (f"Exec=\\s{self.pkg}/bin/app", bad),
            (f"Exec=env LD_PRELOAD=/x {run}", bad),
            (f"Exec={run}\nExec=evil", bad),
            (f"Exec={run}\n[Desktop Action x]\nExec=evil", bad),
            (f"Exec={run.replace(' -- ', ' ')}", bad),
            # KDE gives a line with one of these to a shell
            (f"Exec={run} ; evil", cannot),
            (f"Exec={run} & evil", cannot),
            (f"Exec={run} | evil", cannot),
            (f"Exec={run} > /x", cannot),
            (f"Exec={run} $(evil)", cannot),
            (f'Exec={run} "`evil`"', cannot),
            (f'Exec={run} "$(evil)"', cannot),
            (f"Exec={run} 'x", cannot),
            (f'Exec={run} "x', cannot),
            (f"Exec={run} \\\\", cannot),
            (f"Exec={run} \\q", cannot),
            (f"Exec={run} \\nevil", cannot),
            (f"Exec[$e]={run}", cannot),
            ("no key", cannot),
            (f"TryExec={self.pkg}/bin/app", "not a launch script"),
            ("TryExec=/usr/bin/other", "not a launch script"),
            ("TryExec=other", None),
        ):
            for rel in ("share/applications/b.desktop", "etc/xdg/autostart/b.desktop"):
                self.reports(rel, f"[Desktop Entry]\n{text}\n", want)
        # formats that this program does not know by name
        for rel in ("share/thumbnailers/b.thumbnailer", "share/kio/servicemenus/b.desktop"):
            self.reports(rel, f"[X]\nExec={run} %u\n", None)
            self.reports(rel, "[X]\nExec=app\n", bad)
            self.reports(rel, f"[X]\nExec={run}\nShowIfTrue=evil\n", bad)
            self.reports(rel, "# \0\n[X]\nExec=app\n", bad)
        self.reports("share/x/y.txt", "nothing to start\n", None)
        # an app's archive, and the same bytes where KDE would read them
        self.reports("share/x/app.asar", "\0{}\nExec=app\n", None)
        self.reports("share/x/app.desktop", "\0{}\nExec=app\n", cannot)
        # only libdbus reads a line without a shell
        rel = "share/applications/dbus-1/b.desktop"
        self.reports(rel, f"[Desktop Entry]\nExec={run} ; evil\n", cannot)
        self.reports("share/applications/b.desktop", f"-> {self.pkg}/none", "leads nowhere")

    def test_dbus_services(self):
        run = self.launched(" --x")
        head = "[D-BUS Service]\nName=org.example.App\n"
        for rel in ("share/dbus-1/services/b.service", "share/dbus-1/system-services/b.service"):
            self.reports(rel, f"{head}Exec={run}\n", None)
            # libdbus runs no shell
            self.reports(rel, f"{head}Exec={run} ; x\n", None)
            self.reports(rel, f"{head}Exec={self.pkg}/bin/app\n", "outside the sandbox")
            self.reports(rel, f"{head}Exec={run} 'x\n", "cannot be checked")
            self.reports(
                rel, f"{head}Exec={run}\nSystemdService=x.service\n", "not a unit of this build"
            )
            self.put(self.dep + "/s", f"{head}Exec={self.pkg}/bin/app\n")
            self.reports(rel, f"-> {self.dep}/s", "outside the sandbox")

    def test_units(self):
        run = self.launched()
        bad = "outside the sandbox"
        cannot = "cannot be checked"
        for text, want in (
            (f"ExecStart={run}", None),
            (f"ExecStart=-{run} ; -{run}", None),
            (f"ExecStart={run} \\; evil", None),
            (f'ExecStart={run} ";" evil', None),
            (f'ExecStart={run} "a ; b" c\\ ; {run}', None),
            (f"ExecStart={run} \\\n# comment \\\n; comment\n  --more", None),
            (f"ExecStart={run} a\\\\\nExecStop={run}", None),
            ("ExecReload=/bin/kill -HUP $MAINPID ; true", None),
            ("ExecStart=\n#ExecStart=evil", None),
            (f"ExecStart={run} ; evil", bad),
            (f"ExecStart={run} ;\tevil", bad),
            (f"ExecStart=true ; {self.pkg}/bin/app", bad),
            (f"ExecStart={run} \\\n; comment\n ; evil", None),
            (f"ExecStart={run} \\\n --x ; evil", bad),
            (f"ExecStart={run} a\\\\\nExecStop=evil", bad),
            (f"ExecStart={run} a\\\\ ; evil", bad),
            (f"ExecStart={run} 'a' ; evil", bad),
            ("ExecCondition=evil", bad),
            (f"ExecStart=|{run}", bad),
            # systemd takes "--profile" for argv[0]
            (f"ExecStart=@{run}", bad),
            (f"ExecStart={self.pkg}/bin/kill", bad),
            ("ExecStart=app", bad),
            (f"ExecStart={run} 'a", cannot),
            (f"ExecStart={run} 'a'\\", None),
            (f"ExecStart={run} 'a\\'", cannot),
            (f"ExecStart={run}\r\nExecStop=evil", cannot),
            ("ExecStart", cannot),
            (f"ExecStart={run}\nEnvironment=LD_PRELOAD=/x", "applies to the launcher"),
        ):
            for d in (*UNITS, SYSTEM):
                for rel in (f"{d}/b.service", f"{d}/b.service.d/x.conf"):
                    self.reports(rel, f"[Service]\n{text}\n", want)
        self.reports("lib/systemd/user/b.service", "ExecStart=evil\n", cannot)
        self.reports("lib/systemd/user-generators/b", "#!/bin/sh\n", "outside", 0o755)

    def test_links_to_units(self):
        """The unit that was linked into the original package (0.3.6)."""
        raw = self.put(
            self.pkg + "/lib/edge/raw.service", f"[Service]\nExecStart={self.pkg}/bin/app\n"
        )
        self.put(self.out + "/lib/edge/raw.service", "")
        for target in (raw, "../../../../" + os.path.relpath(raw, self.store)):
            self.reports("lib/systemd/user/raw.service", "-> " + target, "outside the sandbox")
            self.reports("etc/xdg/systemd/user", "-> " + os.path.dirname(raw), "outside")
            self.reports("share/systemd", "-> " + os.path.dirname(raw), None)

    def test_native_messaging_hosts(self):
        for d in ("lib/mozilla", "etc/chromium", "etc/opt/chrome", "share/mozilla"):
            rel = d + "/native-messaging-hosts/b.json"
            self.reports(rel, json.dumps({"path": self.out + "/bin/app"}), None)
            for p in (self.pkg + "/bin/app", "app", "../app", self.launcher, 3):
                self.reports(rel, json.dumps({"path": p}), "not a launch script")
            self.reports(rel, "{}", "cannot be checked")
            self.reports(rel, "{", "cannot be checked")

    def test_mime_handlers(self):
        for rel in ("share/applications/mimeapps.list", "etc/xdg/gnome-mimeapps.list"):
            text = "[Default Applications]\ntext/html=org.example.App.desktop;"
            self.reports(rel, text, None)
            self.reports(rel, text + "evil.desktop\n", "not a desktop entry of this build")

    def test_links(self):
        for target, want in (
            (self.pkg + "/bin/app", None),
            (self.path("9", "other") + "/x", "no profile of this build allows"),
            ("/etc", "out of the store"),
            ("/nowhere", "leads nowhere"),
            ("../../nowhere", "leads nowhere"),
        ):
            self.put(self.path("9", "other") + "/x", "")
            for rel in ("lib/app/b", "opt/b", "b"):
                self.reports(rel, "-> " + target, want)

    def test_propagated_packages(self):
        rel = "nix-support/propagated-user-env-packages"
        want = "is not the wrapped package"
        self.attrs["flatnix"]["propagated"] = [{"original": "/o", "wrapped": "/w"}]
        self.put(f"{self.out}/{rel}", "/w\n/o\n")
        self.assertEqual([want in f for f in self.check()], [True])
        self.manifest["decision"] = "passthrough"
        self.assertEqual([want in f for f in self.check()], [True])

    def test_nothing_is_skipped(self):
        """A file that cannot be read, and a mistake in the check itself."""
        self.put(self.out + "/share/applications/b.desktop", "")
        with open(self.out + "/share/applications/b.desktop", "wb") as f:
            f.write(b"[Desktop Entry]\nExec=\xff\n")
        self.assertIn("cannot be checked", self.check()[0])
        with mock.patch.object(B.Check, "run", side_effect=KeyError("x")):
            self.assertEqual(self.main("--findings", "warning")[0], 0)
            status, log = self.main("--findings", "error")
        self.assertEqual(status, 1)
        self.assertIn("the check itself failed", log)

    def main(self, *opts):
        with contextlib.redirect_stderr(io.StringIO()) as log:
            status = B.main([self.tmp + "/attrs.json", self.tmp + "/manifest.json", *opts])
        return status, log.getvalue()

    def test_a_finding_is_a_warning(self):
        self.assertEqual(self.main("--findings", "error")[0], 0)
        self.link(self.out + "/bin/b", self.pkg + "/bin/app")
        for how, want in (("warning", 0), ("error", 1)):
            status, log = self.main("--findings", how)
            self.assertEqual(status, want)
            self.assertIn("warning: app-1.0: bin/b: is a program outside the sandbox", log)


class BuilderOutput(Build):
    """What the builder makes of a package passes."""

    def test_linked_output(self):
        real = self.path("d", "app-1.0")
        os.rename(self.pkg, real)
        os.symlink(real, self.pkg)
        self.build()
        self.assertEqual(self.check(), [])
        self.assertIn(("bin/app", "program", "sandboxed"), self.starts)
        # the original in place of the wrapper, as before 0.3.6
        shutil.rmtree(self.out)
        os.symlink(self.pkg, self.out)
        self.assertTrue(any("bin/app: is a program outside" in f for f in self.check()))

    def test_programs_on_the_list(self):
        """An excluded package stays as it is. Without the list each of its
        files is a finding."""
        self.link(self.pkg + "/bin/tool", self.tool + "/bin/tool")
        unit = self.put(self.tool + "/share/systemd/user/t.service", "[Service]\nExecStart=/x/y\n")
        self.link(self.pkg + "/share/systemd/user/t.service", unit)
        self.build()
        self.assertEqual(self.check(), [])
        self.assertIn(("bin/tool", "program", "unsandboxed, on the list"), self.starts)
        self.assertEqual([b["bin"] for b in self.manifest["unwrappedBins"]], ["bin/tool"])
        self.assertEqual([m["package"] for m in self.manifest["unwrappedMembers"]], [self.tool])
        # one listed program does not stand for its whole package
        entry = self.out + "/share/applications/b.desktop"
        self.put(entry, f"[Desktop Entry]\nExec={self.tool}/bin/tool\n")
        self.assertEqual(self.check(), [])
        self.manifest["unwrappedMembers"] = []
        found = self.check()
        self.assertEqual([f.split(":")[0] for f in found], ["share/systemd/user/t.service"])
        os.unlink(entry)
        self.manifest["unwrappedBins"] = []
        found = self.check()
        for rel in ("bin/tool", "share/systemd/user/t.service"):
            self.assertTrue(any(f.startswith(rel) and "outside" in f for f in found), found)

    def test_system_units_on_the_list(self):
        """A system unit that does not start the app stays and is listed. Each
        of the others is a finding."""
        for name in ("u", "v"):
            self.put(f"{self.pkg}/{SYSTEM}/{name}.service", "[Service]\nExecStart=/bin/sh\n")
        self.build()
        self.assertEqual(self.check(), [])
        rel = SYSTEM + "/v.service"
        self.assertIn((rel, "system unit", "unsandboxed, on the list"), self.starts)
        self.manifest["systemUnits"].remove(rel)
        self.assertEqual([f.split(":")[0] for f in self.check()], [rel])

    def test_a_member_on_the_list(self):
        """The files of a package that stays as a whole are in the list of
        ways to start, by the reader that finds them."""
        files = {
            SYSTEM + "/t.service": f"[Service]\nExecStart={self.dep}/libexec/t\n",
            "lib/systemd/system-shutdown/t": "#!/bin/sh\n",
            "etc/xdg/autostart/t.desktop": "[Desktop Entry]\nType=Application\nExec=/x/t\n",
            "lib/mozilla/native-messaging-hosts/t.json": '{"path": "/x"}',
            "share/thumbnailers/t.thumbnailer": "[Thumbnailer Entry]\nExec=t\n",
        }
        data = {"share/t/data": "none\n", "share/doc/t.desktop": "[X]\nExec=t\n"}
        for rel, text in (files | data).items():
            self.link(f"{self.pkg}/{rel}", self.put(f"{self.dep}/{rel}", text, 0o755))
        self.link(self.dep + "/share/t2/gone", "none")
        self.link(self.pkg + "/share/t2", self.dep + "/share/t2")
        self.build()
        self.assertEqual([m["package"] for m in self.manifest["unwrappedMembers"]], [self.dep])
        self.assertEqual(self.check(), [])
        listed = [w for w, _what, v in self.starts if v == "unsandboxed, on the list"]
        self.assertEqual(sorted(listed), sorted(files))
        self.manifest["unwrappedMembers"] = []
        found = {f.split(":")[0] for f in self.check()}
        self.assertEqual(found, {*files, "share/t2/gone"})

    def test_a_package_whose_own_app_is_off(self):
        """apps.<name>.enable = false for the app of a joined package, while
        the app of another member stays sandboxed."""
        rel = "share/applications/org.example.Other.desktop"
        text = "[Desktop Entry]\nType=Application\nName=O\nExec=x\n"
        self.link(f"{self.pkg}/{rel}", self.put(f"{self.dep}/{rel}", text))
        self.link(self.pkg + "/bin/x", self.dep + "/bin/x")
        files = {
            SYSTEM + "/d.service": "[Service]\nExecStart=/bin/sh\n",
            "lib/systemd/user/d.service": "[Service]\nExecStart=/bin/sh\n",
            "lib/systemd/system-shutdown/h": "#!/bin/sh\n",
            "lib/mozilla/native-messaging-hosts/h.json": '{"path": "/bin/sh"}',
        }
        for f, text in files.items():
            self.put(f"{self.pkg}/{f}", text, 0o755)
        self.build(overrides={"app": {"enable": False}})
        self.assertEqual([m["package"] for m in self.manifest["unwrappedMembers"]], [self.pkg])
        self.assertEqual(self.check(), [])
        for f in files:
            self.assertIn((f, "unsandboxed, on the list"), {(w, v) for w, _k, v in self.starts})
        self.assertIn(("bin/x", "program", "sandboxed"), self.starts)
        # the package itself is on the list only along with an app of it
        for g in self.manifest["groups"]:
            g.pop("passthrough", None)
        self.assertTrue(set(files) <= {f.split(":")[0] for f in self.check()})

    def test_many_files(self):
        """The time for a file that nothing starts is short: no link is
        resolved for it."""
        for i in range(500):
            self.put(f"{self.pkg}/lib/app/{i % 5}/{i}.js", "x")
        self.build()
        for d in ("lib", "lib/app"):  # as real files, not one link
            self.assertTrue(os.path.isdir(f"{self.out}/{d}"))
        with mock.patch.object(os.path, "realpath", side_effect=os.path.realpath) as real:
            self.assertEqual(self.check(), [])
        self.assertLess(real.call_count, 100)

    def test_a_package_left_alone(self):
        os.unlink(self.pkg + "/share/applications/org.example.App.desktop")
        self.assertEqual(self.build()["decision"], "passthrough")
        self.assertEqual(self.check(), [])
        self.manifest["decision"] = "wrapped"
        self.assertTrue(self.check())
        self.manifest["decision"] = "other"
        with self.assertRaises(ValueError):
            self.check()

    # -- random packages ---------------------------------------------------

    def words(self, r):
        """A command line of the package, plain or not."""
        prog = r.choice(["app", self.pkg + "/bin/app", self.dep + "/bin/x", "/bin/sh", "nothing"])
        pre = r.choice(["", "", "", "env X=1 ", "env -u Y "])
        args = ["--x", '"a b"', "'c d'", '"e;f"', ";", "\\;", "%U", "%%", "$HOME", '"\\$H"', "a&b"]
        args += ["-c", '"exec app"', "\\\\", "|", "'", "\\x20", "#", "`id`", "$(id)", "%f"]
        return pre + " ".join([prog, *r.sample(args, r.randrange(4))])

    def unit(self, r):
        lines = [r.choice(["[Service]", "[Service]", "[Unit]\nDescription=a\n[Service]"])]
        for _ in range(r.randrange(1, 5)):
            key = r.choice(["ExecStart", "ExecStartPre", "ExecStop", "ExecReload", "ExecCondition"])
            cmds = [
                r.choice(["", "", "-", "@", "+", "!!", "|", ":"])
                + r.choice([self.words(r), "/bin/kill -HUP $MAINPID", "true"])
                for _ in range(r.randrange(1, 4))
            ]
            value = r.choice([" ; ", ";", " \\\n; ", " ;\t"]).join(cmds)
            lines.append(key + r.choice(["=", " = "]) + value + r.choice(["", " ", " \\", "\\\\"]))
            lines.append(
                r.choice(
                    ["", "; comment", "# c \\", "Environment=LD_PRELOAD=/x", "junk", "ExecStart="]
                )
            )
        return r.choice(["\n", "\n", "\n", "\r\n"]).join(lines) + "\n"

    def entry(self, r):
        text = "[Desktop Entry]\nType=Application\nName=App\n"
        text += f"Exec{r.choice(['', '', '[de]'])}={self.words(r)}\n"
        text += r.choice(["", "TryExec=app\n", f"TryExec={self.pkg}/bin/app\n", "TryExec=vi\n"])
        text += r.choice(["", "DBusActivatable=true\n", "junk\n", "MimeType=text/html;\n"])
        if r.random() < 0.4:
            text += f"Actions=a;\n[Desktop Action a]\nName=A\nExec={self.words(r)}\n"
        return text

    def service(self, r):
        name = r.choice(["org.example.App", "org.example.App.Sub", "org.other.Name"])
        text = f"[D-BUS Service]\nName={name}\nExec={self.words(r)}\n"
        return text + r.choice(["", "SystemdService=u0.service\n", "SystemdService=no.service\n"])

    def host(self, r):
        """A native messaging host's manifest."""
        own = self.pkg + "/bin/app"
        path = r.choice([own, own, self.pkg + "/lib/x", self.dep + "/bin/x", "/bin/sh", "app"])
        text = json.dumps({"name": "h", "path": path})
        return r.choice([text, text, text.replace("/", "\\/"), text + "\0", "{", "{}"])

    def random_package(self, r):
        """Launch files of every kind, some as links, in one package."""
        self.fresh()
        files = [("bin/helper", "#!/bin/sh\n")]
        for i in range(r.randrange(4)):
            d = r.choice([*UNITS, UNITS[0], SYSTEM, SYSTEM])
            files.append((f"{d}/u{i}.service", self.unit(r)))
            files.append((f"{d}/{r.choice(['u0', 'u1', 'dbus'])}.service.d/x.conf", self.unit(r)))
            if r.random() < 0.3:
                files.append((f"{d}/dbus.service.{r.choice(['wants', 'requires'])}/u.service", ""))
        for i in range(r.randrange(3)):
            files.append(
                (f"share/applications/{r.choice(['', 'kde/'])}e{i}.desktop", self.entry(r))
            )
            files.append((f"etc/xdg/autostart/a{i}.desktop", self.entry(r)))
            files.append((f"share/dbus-1/services/s{i}.service", self.service(r)))
        extra = [
            (f"{d}/native-messaging-hosts/h.json", self.host(r))
            for d in ("lib/mozilla", "lib/a/b", "etc/chromium")
        ]
        extra += [
            (f"lib/systemd/{d}/g", "#!/bin/sh\n")
            for d in ("system-generators", "system-sleep", "system-shutdown", "user-generators")
        ]
        extra += [
            ("share/thumbnailers/t.thumbnailer", f"[Thumbnailer Entry]\nExec={self.words(r)}\n"),
            ("share/kio/servicemenus/m.desktop", self.entry(r)),
            ("share/applications/mimeapps.list", "[Default Applications]\na/b=x.desktop\n"),
            ("libexec/helper", "#!/bin/sh\n"),
        ]
        files += r.sample(extra, r.randrange(len(extra)))
        for rel, text in files:
            how = r.choice(["file", "file", "file", "pkg", "relative", "dep", "tool"])
            mode = 0o755 if text.startswith("#!") else 0o644
            if how == "file":
                self.put(f"{self.pkg}/{rel}", text, mode)
                continue
            root = {"dep": self.dep, "tool": self.tool}.get(how, self.pkg)
            if how == "tool" and r.random() < 0.5:
                self.link(self.pkg + "/bin/tool", self.tool + "/bin/tool")
            real = self.put(f"{root}/lib/edge/{rel}", text, mode)
            if how == "relative":
                real = os.path.relpath(real, os.path.dirname(f"{self.pkg}/{rel}"))
            self.link(f"{self.pkg}/{rel}", real)
        for d, target in (("share/systemd", "lib/systemd"), ("etc/xdg/systemd", "lib/systemd")):
            if r.random() < 0.3 and not os.path.lexists(f"{self.pkg}/{d}"):
                self.link(f"{self.pkg}/{d}", f"{self.pkg}/{target}")
                os.makedirs(f"{self.pkg}/{target}", exist_ok=True)
        if r.random() < 0.3:
            self.link(
                self.pkg + "/lib/systemd/user/default.target.wants/u0.service", "../u0.service"
            )

    def test_random_packages(self):
        kinds = set()
        for seed in SEEDS:
            r = random.Random(seed)
            self.random_package(r)
            # without `force` a system unit that starts the app leaves the
            # whole package alone
            if self.build(force=r.random() < 0.7)["decision"] == "passthrough":
                self.assertTrue(self.manifest["reason"].startswith("system-component"))
                self.assertEqual(self.check(), [], f"seed {seed}")
                continue
            found = self.check()
            self.assertEqual(found, [], f"seed {seed}")
            kinds.update((w.split("/")[0], v) for w, _what, v in self.starts)
            kinds.update((what, v) for _w, what, v in self.starts)
            kinds.update(("left out", x["file"]) for x in self.manifest["leftOut"])
            self.mutate(r, seed)
        # the packages had something to check in every place
        for top in ("bin", "etc", "lib", "share"):
            self.assertIn((top, "sandboxed"), kinds)
        self.assertIn(("system unit", "unsandboxed, on the list"), kinds)
        for rel in ("mozilla/native-messaging-hosts/h.json", "systemd/system-sleep/g"):
            self.assertIn(("left out", "lib/" + rel), kinds)

    def mutate(self, r, seed):
        """Undo one step of the builder in each launch file, one at a time:
        put the original's text or program back."""
        for d, _dirs, names in os.walk(self.out):
            for path in (os.path.join(d, n) for n in names):
                if os.path.islink(path) or "/share/flatnix/" in path or "/nix-support/" in path:
                    continue
                if os.path.relpath(path, self.out) in self.manifest["systemUnits"]:
                    continue  # on the list, whatever it starts
                with open(path, encoding="utf-8") as f:
                    text = f.read()
                changes = [
                    text.replace(f"{self.launcher} --profile ", self.pkg + "/bin/app ", 1),
                    text.replace(self.profile(), self.pkg + "/x.profile.json", 1),
                    re.sub(r"(?m)^(Exec\w*=).*", rf"\1{self.pkg}/bin/app", text, count=1),
                    text.replace(self.out + "/bin/", self.pkg + "/bin/", 1),
                ]
                if "systemd" in path:
                    changes.append(re.sub(r"(?m)^(Exec\w*=.+)", r"\1 ; evil", text, count=1))
                mode = os.stat(path).st_mode & 0o777
                for new in {c for c in changes if c != text}:
                    self.put(path, new, mode)
                    self.assertTrue(self.check(), f"seed {seed}: {path}:\n{new}")
                self.put(path, text, mode)
        self.assertEqual(self.check(), [], "the changes were not undone")


class AnyBytes(Build):
    """A file name can hold every byte but "/" and NUL, and a file can hold
    every byte. No package stops its own build, the report or the check."""

    NAMES = (
        b"caf\xe9",
        b"x\ny",
        b"\x1b[2J",
        "\u2028".encode(),
        b"x) (NOTE: y",
        b'"',
        b"\\",
        b"a,b",
    )
    PLACES = (
        "share/applications/{}.desktop",
        "etc/xdg/autostart/{}.desktop",
        "share/dbus-1/services/{}.service",
        "lib/systemd/user/{}.service",
        "lib/systemd/user/{}.service.d/{}.conf",
        SYSTEM + "/{}.service",
        SYSTEM + "/{}.wants/x.service",
        "lib/systemd/system-shutdown/{}",
        "lib/mozilla/native-messaging-hosts/{}.json",
        "bin/{}",
        "sbin/{}",
        "libexec/{}",
        "share/kio/servicemenus/{}.desktop",
        "share/metainfo/{}.xml",
        "share/mime/packages/{}.xml",
        "share/{}/x",
        "lib/{}/x",
    )

    def entry(self, exe):
        """One text that is a desktop entry, a D-Bus service and a unit."""
        head = b"Type=Application\nName=org.example.App\n"
        groups = (b"Desktop Entry", b"D-BUS Service", b"Service")
        return b"".join(b"[%s]\n%sExec=%s\nExecStart=%s\n" % (g, head, exe, exe) for g in groups)

    def put_bytes(self, rel, data, root=None):
        path = os.path.join(root or self.pkg, os.fsdecode(rel))
        self.put(path, "", 0o755)
        with open(path, "wb") as f:
            f.write(data)
        return path

    def report(self):
        """(report.txt, report.json) of the package, both valid UTF-8."""
        out = tempfile.mkdtemp(dir=self.tmp) + "/report"
        entry = {"name": "app-1.0", "pname": "app", "spec": self.attrs["flatnix"]}
        attrs = {**self.attrs, "outputs": {"out": out}, "flatnix": {"report": [entry]}}
        path = self.put(self.tmp + "/report.json", json.dumps(attrs))
        with (
            mock.patch.dict(os.environ, {"NIX_ATTRS_JSON_FILE": path}),
            contextlib.redirect_stderr(io.StringIO()),
        ):
            self.assertEqual(builder.main(["report"]), 0)
        with open(out + "/report.txt", encoding="utf-8") as f:
            text = f.read()
        self.assertEqual([c for c in text if c != "\n" and not c.isprintable()], [])
        return text, self.valid_json(out + "/report.json")

    def valid_json(self, path):
        with open(path, encoding="utf-8") as f:
            value = json.load(f)
        json.dumps(value, ensure_ascii=False).encode()  # no half of a surrogate pair
        return value

    def everything(self, **spec):
        """Build, check, list and report. Returns report.txt."""
        self.build(**spec)
        found = self.check()
        for top in ("share/flatnix", "nix-support"):
            for d, _dirs, names in os.walk(f"{self.out}/{top}"):
                for n in names:
                    if n.endswith(".json"):
                        self.valid_json(f"{d}/{n}")
        stdout = io.TextIOWrapper(io.BytesIO(), encoding="utf-8")
        with contextlib.redirect_stdout(stdout), contextlib.redirect_stderr(io.StringIO()) as log:
            B.main([self.tmp + "/attrs.json", self.tmp + "/manifest.json", "--list"])
            stdout.flush()
        self.assertEqual(len(log.getvalue().splitlines()), len(found) + 1, log.getvalue())
        lines = stdout.buffer.getvalue().decode().split("\n")[:-1]
        self.assertEqual(len(lines), len(self.starts))
        return found, self.report()[0]

    def test_names(self):
        for name in self.NAMES:
            for own in (True, False):
                self.fresh()
                for place in self.PLACES:
                    rel = place.replace("{}", os.fsdecode(name))
                    text = b"#!/bin/sh\n" if "bin/" in place else self.entry(b"/bin/sh")
                    real = self.put_bytes(rel, text, None if own else self.tool)
                    if not own:
                        self.link(f"{self.pkg}/{rel}", real)
                with self.subTest(name=name, own=own):
                    # a unit of the app would make it a system component
                    self.assertEqual(self.everything(force=True)[0], [])

    def test_a_name_cannot_pose_as_the_report(self):
        for name, shown in (
            ("x) (NOTE: y", '"lib/systemd/system-shutdown/x) (NOTE: y"'),
            ("x)\n    (NOTE: y", '"lib/systemd/system-shutdown/x)\\n (NOTE: y"'),
            ("\udce9", "lib/systemd/system-shutdown/\\udce9"),
        ):
            self.fresh()
            self.put(f"{self.pkg}/lib/systemd/system-shutdown/{name}", "", 0o755)
            text = " ".join(self.everything()[1].split())
            self.assertIn(f"(CHECK: left out of the wrapper: {shown}. systemd", text)

    def test_a_backslash_does_not_end_a_name_early(self):
        name = 'lib/systemd/system-shutdown/x\\" (NOTE: y'
        self.put(f"{self.pkg}/{name}", "", 0o755)
        text = " ".join(self.everything()[1].split())
        shown = '"lib/systemd/system-shutdown/x\\\\\\" (NOTE: y"'
        self.assertIn(f"(CHECK: left out of the wrapper: {shown}. systemd", text)

    def test_a_name_stays_on_one_line_of_the_report(self):
        name = "x " * 60 + "(NOTE: y"
        self.put(f"{self.pkg}/lib/systemd/system-shutdown/{name}", "", 0o755)
        lines = self.everything()[1].splitlines()
        self.assertTrue(any(f'"lib/systemd/system-shutdown/{name}"' in x for x in lines), lines)

    def test_udev_rules(self):
        """udev runs the programs a rule names, as root."""
        run = {
            "run": f'ACTION=="add", RUN+="{self.pkg}/bin/app"\n',
            "run-program": 'RUN{program}+="/bin/sh"\n',
            "program": 'PROGRAM=="/bin/sh -c x", MODE="0666"\n',
            "import": 'IMPORT{program}="x"\n',
            "continued": 'KERNEL=="x", \\\n  RU\\\nN="x"\n',
            "indented": 'KERNEL=="x", RU\\\n   N="x"\n',
            "no-comma": 'KERNEL=="x"RUN+="x"\n',
        }
        data = {
            "data": '# RUN+="x"\nSUBSYSTEM=="usb", ENV{RUN}="1", MODE="0666", TAG+="uaccess"\n',
            "builtin": 'RUN{builtin}+="kmod load x", IMPORT{builtin}="usb_id"\n',
        }
        rules = "lib/udev/rules.d/"
        want = sorted(f"{rules}{n}.rules" for n in run)
        for n, text in (run | data).items():
            self.put(f"{self.pkg}/{rules}{n}.rules", text)
            self.put(f"{self.pkg}/etc/udev/rules.d/{n}.rules", text)  # not exported
        found, text = self.everything()
        self.assertEqual(found, [])
        self.assertEqual(self.manifest["udevRules"], want)
        self.assertIn(f"(CHECK: udev rules {', '.join(want)} start", " ".join(text.split()))
        self.assertIn((want[0], "udev rule", "unsandboxed, on the list"), self.starts)
        self.assertEqual(self.report()[1]["packages"][0]["udevRules"], want)
        for n in run | data:
            self.assertTrue(os.path.exists(f"{self.out}/{rules}{n}.rules"), n)
        self.manifest["udevRules"] = []
        self.assertEqual(sorted(f.split(":")[0] for f in self.check()), want)

    def test_udev_rules_of_a_member(self):
        for d in ("lib", "etc"):
            rel = f"{d}/udev/rules.d/t.rules"
            self.link(f"{self.pkg}/{rel}", self.put(f"{self.tool}/{rel}", 'RUN+="/bin/sh"\n'))
        found, text = self.everything()
        self.assertEqual(found, [])
        self.assertEqual(self.manifest["udevRules"], [])
        files = ["etc/udev/rules.d/t.rules", "lib/udev/rules.d/t.rules"]
        self.assertEqual(self.manifest["unwrappedMembers"][0]["files"], files)
        self.assertIn("NOTE: tool-1 stays UNSANDBOXED (excluded)", text)

    def test_programs_that_belong_to_no_app(self):
        """They are in the manifest, so the check is silent. The report has
        to name them."""
        self.link(self.pkg + "/bin/helper", self.dep + "/bin/x")
        self.link(self.pkg + "/bin/tool", self.tool + "/bin/tool")
        found, text = self.everything()
        self.assertEqual(found, [])
        line = (
            "(NOTE: programs of appdata-1, which has no app, run outside the sandbox: bin/helper)"
        )
        self.assertIn(line, " ".join(text.split()))
        self.assertNotIn("bin/tool", text)  # its package has a line

    def test_the_builtin_exclude_list(self):
        """A member on flatnix's own list is not the user's choice."""
        dep = self.dep
        self.dep = self.path("b", "ibus-1.5")
        os.rename(dep, self.dep)
        self.link(self.pkg + "/bin/x", self.dep + "/bin/x")
        self.link(self.pkg + "/bin/tool", self.tool + "/bin/tool")
        text = " ".join(self.everything()[1].split())
        self.assertIn("(NOTE: tool-1 stays UNSANDBOXED (excluded))", text)
        line = "(NOTE: ibus-1.5 stays UNSANDBOXED (builtin-exclude). It is on flatnix's own"
        self.assertIn(line + " exclude list)", text)

    def test_directories_named_like_launch_files(self):
        places = (
            "etc/xdg/autostart/x.desktop",
            "share/dbus-1/services/a.service",
            "lib/systemd/user/a.target.wants/b.service",
            "share/applications/x.desktop",
            "bin/x",
        )
        for place in places:
            self.fresh()
            self.put(f"{self.pkg}/{place}/file", "x\n")
            with self.subTest(place=place):
                self.assertEqual(self.everything()[0], [])

    def test_a_path_that_is_too_long(self):
        """The builder says which package it is, without a traceback."""
        self.build()
        shutil.rmtree(self.out)
        with (
            mock.patch.object(
                W.Mirror, "build", side_effect=OSError(36, "File name too long", "/x")
            ),
            mock.patch.dict(os.environ, {"NIX_ATTRS_JSON_FILE": self.tmp + "/attrs.json"}),
            contextlib.redirect_stderr(io.StringIO()) as log,
        ):
            self.assertEqual(builder.main(["wrap"]), 1)
        self.assertIn("error: app-1.0: cannot write the wrapper: ", log.getvalue())
        self.assertIn("File name too long", log.getvalue())

    def test_markers_with_a_number_for_a_list(self):
        marker = {"decision": "wrapped", "groups": [{}]}
        for m in (
            marker | {"unwrappedBins": 5},
            marker | {"groups": [{}, {"passthrough": "x", "bins": 5}]},
        ):
            self.fresh()
            self.put(self.pkg + "/nix-support/flatnix-manifest.json", json.dumps(m))
            with self.subTest(marker=m):
                self.assertEqual(self.everything()[0], [])

    def test_time_and_devices(self):
        """No small file keeps the builder busy for long."""
        with open(self.put(self.pkg + "/lib/systemd/user/a.service", ""), "w") as f:
            f.write("[Service]\nExecStart=/bin/sh" + "\\\n" * 100_000)
        self.link(f"{self.pkg}/{SYSTEM}/tty.service", "/dev/ptmx")
        code = (
            "import sys\n"
            "from flatnix_mkprofile import wrap as W\n"
            "for m in list(sys.modules.values()):\n"
            "    if hasattr(m, 'STORE'):\n"
            "        m.STORE = sys.argv[1]\n"
            "root = sys.argv[2]\n"
            "spec = {'package': {'name': 'app-1.0', 'outputs': {'out': root}}, 'launcher': '/x'}\n"
            "W.Plan(spec, mode='classify').classify()\n"
        )
        subprocess.run(
            [sys.executable, "-B", "-c", code, self.store, self.pkg],
            env={"PYTHONPATH": MKPROFILE},
            check=True,
            capture_output=True,
            timeout=20,
        )

    def test_contents(self):
        app = (self.pkg + "/bin/app").encode()
        values = [app + b"\0", app + b"\0/x", b"app\0", app + b"/\0", b"\0", app + b" \xff"]
        values += [app[:-4] + b"\xff", app + b" \xed\xa0\x80", b"env \0=x app", app + b"\\"]
        # not a store path, and one that does not exist
        values += [self.pkg.encode() + end + b"/bin/app" for end in (b"\x1b", b"0")]
        texts = [self.entry(v) for v in values]
        for v in ("\\u0000", "\\ud800", "/\\u0000", "x\\udce9", "\0", "/x" * 5000):
            texts.append(b'{"path": "%s%s"}' % (app, v.encode()))
            texts.append(b'{"path": "%s", "x": "%s"}' % (app, v.encode()))
        texts += [b"[" * 100_000, b'{"path":' * 50_000, b'{"path": %s}' % (b"9" * 5000)]
        places = [p.replace("{}", "n") for p in self.PLACES if "bin/" not in p]
        places.append("nix-support/flatnix-manifest.json")
        places.append("nix-support/propagated-user-env-packages")
        for text in texts:
            self.fresh()
            for rel in places:
                self.put_bytes(rel, text)
            self.put_bytes("bin/script", b"#!/bin/sh\nexec " + text)
            with self.subTest(text=text[:200]):
                for f in self.everything(force=True)[0]:
                    self.assertIn("cannot be checked", f)

    def test_large_files(self):
        """No file is read as a whole if it is larger than what a launch file
        can be. A launch file that is larger does not stay."""
        size = 48 << 20
        big = {
            "share/applications/b.desktop": self.entry(b"app"),
            "share/dbus-1/services/b.service": self.entry(b"app"),
            "lib/systemd/user/b.service": self.entry(b"app"),
            SYSTEM + "/b.service": self.entry(b"/bin/sh"),
            "lib/mozilla/native-messaging-hosts/b.json": b"{",
            "nix-support/flatnix-manifest.json": b"{",
        }
        for rel, text in big.items():
            path = self.put_bytes(rel, text)
            os.truncate(path, size)
            os.chmod(path, 0o644)
        self.put_bytes("share/game/text", b"some text\n" * (size // 10), self.tool)
        self.link(f"{self.pkg}/share/game", f"{self.tool}/share/game")
        self.link(self.pkg + "/share/thumbnailers/b.thumbnailer", "/dev/zero")
        tracemalloc.start()
        self.addCleanup(tracemalloc.stop)
        self.build()
        self.assertLess(tracemalloc.get_traced_memory()[1], size)
        tracemalloc.reset_peak()
        self.assertEqual(self.check(), [])
        self.assertLess(tracemalloc.get_traced_memory()[1], size)
        for rel in big:
            self.assertFalse(os.path.islink(f"{self.out}/{rel}"), rel)
        self.put_bytes("share/x/b.desktop", b"[X]\nExec=x\n", self.out)
        os.truncate(self.out + "/share/x/b.desktop", size)
        found = self.check()
        self.assertEqual(len(found), 1)
        self.assertIn("share/x/b.desktop: cannot be checked: ", found[0])


class NeverStopsABuild(Build):
    """The check with --findings warning, whatever happens to it."""

    def test_one_file_that_cannot_be_checked(self):
        """The others still are."""
        self.build()
        self.link(self.out + "/bin/b", self.pkg + "/bin/app")
        self.put(self.out + "/share/applications/b.desktop", "[Desktop Entry]\nExec=x\n")
        for error in (MemoryError(), RuntimeError("x")):
            with mock.patch.object(B, "key_file", side_effect=error):
                found = self.check()
            self.assertTrue(any(f.startswith("bin/b: ") for f in found), found)
            self.assertTrue(any("b.desktop: cannot be checked" in f for f in found), found)

    def test_long_lines(self):
        """The time grows with the size of a file, not with its square."""
        n = 200_000
        self.build()
        for text in (
            "a" + " " * n + "!=x",
            "Exec=" + "'a'" * n,
            "[Service]\nExecStart=a" + "\\\n" * n,
        ):
            code = (
                "import sys, flatnix_build_check as B\n"
                "text = sys.stdin.read()\n"
                "for f in (B.key_file, B.unit_file, lambda t: B.shell_words(t[5:])):\n"
                "    try: list(f(text))\n"
                "    except ValueError: pass\n"
            )
            subprocess.run(
                [sys.executable, "-B", "-c", code],
                input=text,
                text=True,
                env={"PYTHONPATH": BUILDCHECK},
                check=True,
                timeout=10,
            )

    def test_the_script(self):
        """The builder of every wrapper: the builder's own failure stops the
        build, the check's only with "error"."""
        wrap = self.put(self.tmp + "/wrap", "#!/bin/sh\nexit $WRAP\n", 0o755)
        check = self.put(self.tmp + "/check", "#!/bin/sh\necho said >&2\neval $CHECK\n", 0o755)
        for wraps, checks, warning, error, says in (
            (0, "exit 0", 0, 0, ""),
            (3, "exit 0", 3, 3, None),
            (0, "exit 1", 0, 1, "status 1"),
            (0, "exit 2", 0, 1, "status 2"),
            (0, "kill -9 $$", 0, 1, "status 137"),
        ):
            for how, want in (("warning", warning), ("error", error)):
                r = subprocess.run(
                    ["bash", "-e", BUILDCHECK + "/checked-wrap.sh", wrap, how],
                    env={**os.environ, "check": check, "WRAP": str(wraps), "CHECK": checks},
                    cwd=self.tmp,
                    capture_output=True,
                    text=True,
                )
                self.assertEqual(r.returncode, want, (checks, how, r.stderr))
                lines = r.stderr.splitlines()
                if says is None:
                    self.assertEqual(lines, [])
                    continue
                self.assertEqual(lines.pop(0), "said")
                if not says or (how, checks) == ("error", "exit 1"):  # it printed its findings
                    self.assertEqual(lines, [])
                    continue
                self.assertEqual(len(lines), 1, lines)
                self.assertIn(says, lines[0])


if __name__ == "__main__":
    unittest.main()
