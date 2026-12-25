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
import sys
import tempfile
import unittest
from unittest import mock

BUILDCHECK, MKPROFILE, DATA, DB = (os.path.abspath(p) for p in sys.argv[1:5])
del sys.argv[1:5]
sys.path[:0] = [BUILDCHECK, MKPROFILE]

import flatnix_build_check as B  # noqa: E402
from flatnix_mkprofile import cli as builder  # noqa: E402
from flatnix_mkprofile import wrap as W  # noqa: E402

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
        self.patch(W, "STORE", self.store)
        for name, v in list(vars(W).items()):
            if isinstance(v, re.Pattern) and "/nix/store/" in str(v.pattern):
                text = v.pattern.replace("/nix/store/", re.escape(self.store) + "/")
                self.patch(W, name, re.compile(text))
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
        self.reports("bin/b", good + "\nevil\n", "outside the sandbox", 0o755)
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


if __name__ == "__main__":
    unittest.main()
