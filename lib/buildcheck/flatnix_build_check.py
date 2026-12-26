# SPDX-License-Identifier: GPL-3.0-or-later
#
# Checks one finished wrapper (docs/security-core.md, section 3.10). It shares
# no code with the builder, so a mistake there is not repeated here.
#
#   flatnix-build-check ATTRS MANIFEST [--findings warning|error] [--list]
#
# ATTRS: the derivation's attributes ($NIX_ATTRS_JSON_FILE). MANIFEST: the
# builder's manifest, which the report is made from. Only its lists of
# unsandboxed programs are read.
#
# Every way to start something must start the launcher with a profile of this
# build, or a program on those lists. Everything else is a finding, and so is
# a file that this program cannot parse.

import json
import mmap
import os
import re
import signal
import stat
import sys

STORE = "/nix/store/"
# Trees of share/ in which no desktop looks for something to start.
DATA = ("doc", "fonts", "gtk-doc", "help", "icons", "info", "locale", "man")
SYSTEMD = re.compile(r"(?:lib|share|etc|etc/xdg)/systemd/([^/]+)/")
# Where browsers look for programs that extensions may start.
NATIVE_HOST = re.compile(r"(?:lib|share|etc)/(?:[^/]+/){1,2}native-messaging-hosts/")
UDEV_RULES = re.compile(r"(?:lib|etc)/udev/rules\.d/.*\.rules", re.S)
# The keys of a udev rule that start a program.
UDEV_RUN = re.compile(r"(?<![^\s,\"])(RUN|RUN\{program\}|PROGRAM|IMPORT\{program\})\s*[-+:!=]?=")
MIME_LISTS = ("mimeapps.list", "defaults.list", "mimeinfo.cache")
# Unit settings that change what the launcher itself loads or sees, before
# there is a sandbox.
UNIT_HOST_KEY = re.compile(
    r"Environment|EnvironmentFile|ExecSearchPath|PAMName|Root.*|Bind.*Paths|.*Images"
    r"|ExtensionDirectories"
)
# The host's own kill, true and false, which cannot run a package's code.
UNIT_HARMLESS = re.compile(r"(/run/current-system/sw/bin/|/usr/bin/|/bin/)?(kill|true|false)")
# A word of a systemd command line as written, quotes and escapes included.
UNIT_WORD = re.compile(r"""(?:[^ \t"'\\]|\\.|"(?:[^"\\]|\\.)*"|'(?:[^'\\]|\\.)*')+""")
MAX_FILES = 500_000
# No launch file is larger, and none is read further.
MAX_READ = 16 * 1024 * 1024
MAX_CPU_SECONDS = 600


def printable(text):
    """`text` on one line. A file name can hold every byte but "/" and NUL."""
    return "".join(c if c.isprintable() else ascii(c)[1:-1] for c in text)


def shell_words(line, by_shell=True):
    """The words of a command line as sh, GLib and libdbus split it.
    `by_shell`: a shell may read the line (KDE hands an Exec line to one when
    it has shell characters), so whatever starts a second command or writes a
    file is an error."""
    words, word, i = [], None, 0
    while i < len(line):
        c = line[i]
        i += 1
        if c in " \t":
            if word is not None:
                words.append(word)
            word = None
            continue
        if by_shell and (c in "\n;&|<>()`" or (c == "#" and word is None)):
            raise ValueError(f"unquoted {c!r} in a command line")
        word = word or ""
        if c == "'":
            end = line.find("'", i)
            if end < 0:
                raise ValueError("unfinished quote")
            word += line[i:end]
            i = end + 1
        elif c == '"':
            while line[i : i + 1] != '"':
                if i >= len(line):
                    raise ValueError("unfinished quote")
                if by_shell and (line[i] == "`" or line[i : i + 2] == "$("):
                    raise ValueError("command substitution in a command line")
                if line[i] == "\\" and line[i + 1 : i + 2] in ("$", "`", '"', "\\"):
                    i += 1
                word += line[i]
                i += 1
            i += 1
        elif c == "\\":
            if i >= len(line):
                raise ValueError("unfinished escape")
            word += line[i]
            i += 1
        else:
            word += c
    return words if word is None else [*words, word]


def key_file(text):
    """(key, value) of every entry of a desktop entry or D-Bus service file,
    in every group and also when a later one would win. The language of
    `Exec[de]` is taken off: KDE reads such a key."""
    for line in text.split("\n"):
        s = line.strip(" \t\r\f\v")
        if not s or s.startswith("#") or re.fullmatch(r"\[[^\[\]]+\]", s):
            continue
        key, eq, value = s.partition("=")
        m = re.fullmatch(r"([A-Za-z0-9 _.:/-]+?)(\[[A-Za-z0-9_.@-]+\])?", key.rstrip(" \t"))
        if not eq or not m:
            raise ValueError(f"cannot parse the line {s[:80]!r}")
        yield m[1], value.lstrip(" \t")


def unescape(value):
    """The string value of a desktop entry or D-Bus service file."""
    known = {"s": " ", "n": "\n", "t": "\t", "r": "\r", "\\": "\\"}
    out = re.sub(r"\\(.?)", lambda m: known.get(m[1], "\0"), value)
    if re.search(r"[\0-\x08\n-\x1f]", out):
        raise ValueError("unknown escape or control character")
    return out


def unit_file(text):
    """(key, value) of every setting of a unit file, as systemd joins lines.
    Settings of X- sections are left out, as systemd does."""
    if re.search(r"[\r\0\ufeff]", text):
        raise ValueError("unusual line end or byte order mark")
    section, joined = "", []
    for line in [*text.split("\n"), ""]:
        if line.lstrip(" \t")[:1] in ("#", ";"):
            continue  # also in the middle of a continued line
        if (len(line) - len(line.rstrip("\\"))) % 2:
            joined.append(line[:-1] + " ")
            continue
        s, joined = "".join([*joined, line]).strip(" \t"), []
        if s.startswith("[") and s.endswith("]"):
            section = s[1:-1]
        elif s:
            key, eq, value = s.partition("=")
            if not eq or not section:
                raise ValueError(f"cannot parse the line {s[:80]!r}")
            if not section.startswith("X-"):
                yield key.rstrip(" \t"), value.lstrip(" \t")


def unit_commands(value):
    """The commands of an Exec line of a unit: words as written. A bare ";"
    starts another command."""
    commands, i = [[]], 0
    while i < len(value):
        if value[i] in " \t":
            i += 1
            continue
        m = UNIT_WORD.match(value, i)
        if not m or value[m.end() : m.end() + 1] not in ("", " ", "\t"):
            raise ValueError("cannot split the command line")
        i = m.end()
        if m[0] == ";":
            commands.append([])
        else:
            commands[-1].append(m[0])
    return [c for c in commands if c]


def store_root(path):
    return STORE + path[len(STORE) :].split("/", 1)[0] if path.startswith(STORE) else None


def files_below(top):
    """(path below `top`, path) of every file. Links to directories are
    followed, but not out of the store (check_link reports those) and not into
    a directory that holds the link."""
    if not os.path.isdir(top):
        yield "", top
        return
    # (path below `top` and "/", path, real path, the real paths above it)
    stack, n = [("", top, os.path.realpath(top), ())], 0
    while stack:
        rel, path, real, above = stack.pop()
        if real in above or not store_root(real):
            continue
        above = (*above, real)
        with os.scandir(path) as it:
            entries = list(it)
        n += len(entries)
        if n > MAX_FILES:
            raise ValueError("too many files")
        for e in entries:
            # only a link needs a look at where it leads: a package can have
            # a hundred thousand files
            if e.is_symlink() and os.path.isdir(e.path):
                stack.append((f"{rel}{e.name}/", e.path, os.path.realpath(e.path), above))
            elif e.is_dir(follow_symlinks=False):
                stack.append((f"{rel}{e.name}/", e.path, f"{real}/{e.name}", above))
            else:
                yield rel + e.name, e.path


class Check:
    def __init__(self, attrs, manifest):
        spec = attrs["flatnix"]
        self.launcher, self.shell = spec["launcher"], spec["shell"]
        self.outs = list(attrs["outputs"].values())
        self.propagated = spec.get("propagated") or []
        self.starts, self.findings = [], []
        self.real_dirs = {}  # real_target()
        self.where = ""
        # Only files that this build wrote (`written`). A link may lead to a
        # file of that name in the package.
        self.profiles = {p for o in self.outs for p in self.written(o, ".profile.json")}
        self.roots = set(self.outs)
        # What the report lists as unsandboxed: single programs, entries and
        # system units, and packages that are left alone as a whole (excluded,
        # for example).
        if manifest["decision"] not in ("wrapped", "passthrough"):
            raise ValueError(f"unknown decision {manifest['decision']!r}")
        self.whole = manifest["decision"] == "passthrough"
        self.listed, self.listed_entries = set(), set()
        self.listed_units = {*manifest["systemUnits"], *manifest["udevRules"]}
        self.listed_packages = {m["package"] for m in manifest["unwrappedMembers"]}
        for b in manifest["unwrappedBins"]:
            self.add_listed(b["bin"])
        for g in manifest["groups"]:
            if g.get("passthrough"):
                for b in g["bins"]:
                    self.add_listed("bin/" + b)
                    self.add_listed("sbin/" + b)
                self.listed_entries.update(("applications", i) for i in g["desktopFiles"])
                self.listed_entries.update(("autostart", i) for i in g["autostart"])
        originals = [os.path.realpath(o) for o in spec["package"]["outputs"].values()]
        if not any(g.get("passthrough") for g in manifest["groups"]):
            # the package itself is on the list only along with an app of it
            self.listed_packages -= {store_root(o) for o in originals}
        for o in (*self.outs, *self.listed_packages):
            for p in self.written(o, ".closure"):
                self.roots.update(self.read(p).split())
        self.wrapped = set()  # the launch scripts found
        self.desktop_ids, self.units = set(), set()

    @staticmethod
    def written(out, suffix):
        d = out + "/share/flatnix"
        paths = [f"{d}/{n}" for n in (os.listdir(d) if os.path.isdir(d) else ())]
        return [p for p in paths if p.endswith(suffix) and os.path.realpath(p) == p]

    def add_listed(self, rel):
        for o in self.outs:
            if os.path.exists(f"{o}/{rel}"):
                real = os.path.realpath(f"{o}/{rel}")
                self.listed.add(real)
                self.roots.add(store_root(real))

    @staticmethod
    def read(path):
        if os.path.getsize(path) > MAX_READ or not os.path.isfile(path):
            raise ValueError(f"not a regular file of at most {MAX_READ} bytes")
        with open(path, encoding="utf-8", newline="") as f:
            return f.read()

    def finding(self, why):
        self.findings.append(f"{self.where}: {why}")

    def start(self, words, what):
        """Judge one command: its words, the program first."""
        rest = words[3:]
        if rest[:1] == ["--file-forwarding"]:
            rest = rest[1:]
        if (
            words[:2] == [self.launcher, "--profile"]
            and words[2:3]
            and words[2] in self.profiles
            and rest[:1] == ["--"]
            and rest[1:]
        ):
            verdict = "sandboxed"
        elif self.is_listed(words[0]):
            verdict = "unsandboxed, on the list"
        else:
            verdict = "NOT SANDBOXED"
            self.finding(f"{what} starts {words[0]!r} outside the sandbox, and no list names it")
        self.starts.append((self.where, what, verdict))

    def program(self, word):
        """The real path of a program an entry names."""
        for p in [word] if "/" in word else [f"{o}/bin/{word}" for o in self.outs]:
            if p.startswith("/") and os.path.isfile(p):
                return os.path.realpath(p)
        return None

    def is_listed(self, word):
        return self.program(word) in self.listed

    def names_program(self, word, what):
        """`word` must name a launch script of this build or a listed program."""
        p = self.program(word)
        if p not in self.wrapped and p not in self.listed:
            self.finding(f"{what} names {word!r}, which is not a launch script of this build")

    # -- one method per format --------------------------------------------

    def check_program(self, path):
        st = os.stat(path)
        if not stat.S_ISREG(st.st_mode) or not st.st_mode & 0o111:
            return
        real = os.path.realpath(path)
        if real in self.listed or store_root(real) in self.listed_packages:
            self.starts.append((self.where, "program", "unsandboxed, on the list"))
            return
        with open(path, encoding="utf-8", errors="surrogateescape", newline="") as f:
            text = f.read(1 << 16)
        head = f"#!{self.shell}\nexec "
        if not text.startswith(head) or text[-1] != "\n" or len(text) == 1 << 16:
            self.starts.append((self.where, "program", "NOT SANDBOXED"))
            self.finding("is a program outside the sandbox, and no list names it")
            return
        self.start(shell_words(text[len(head) : -1]), "program")
        self.wrapped.add(real)

    def check_key_file(self, path, by_shell=True):
        for key, value in key_file(self.read(path)):
            if key.lower() in ("exec", "showiftrue"):  # a file manager runs both
                words = shell_words(unescape(value), by_shell)
                if words:
                    self.start(words, key)
            elif key == "TryExec":
                # only looked for, never run: a bare name may be a host program
                word = unescape(value)
                if "/" in word or self.program(word):
                    self.names_program(word, key)
            elif key == "SystemdService" and value not in self.units:
                self.finding(f"SystemdService names {value!r}, which is not a unit of this build")

    def check_unit(self, path):
        listed = False
        host_keys = []
        for key, value in unit_file(self.read(path)):
            if re.match("Exec[A-Z]", key) and key != "ExecSearchPath":
                for words in unit_commands(value):
                    # "@" stays: it takes the next word away from the program
                    words = [words[0].lstrip("-:+!"), *words[1:]]
                    host = words[0].lstrip("-:+!@")
                    if UNIT_HARMLESS.fullmatch(host) and ("/" in host or not self.program(host)):
                        self.starts.append((self.where, key, "harmless host command"))
                        continue
                    listed = listed or self.is_listed(words[0])
                    self.start(words, key)
            elif UNIT_HOST_KEY.fullmatch(key) and value:
                host_keys.append(key)
        if host_keys and not listed:
            self.finding(f"{', '.join(host_keys)} applies to the launcher outside the sandbox")

    def check_udev_rules(self, path):
        with open(path, encoding="utf-8", errors="replace", newline="") as f:
            text = f.read(MAX_READ)
        text = re.sub(r"(?m)^[ \t]*#.*\n?", "", text)
        text = re.sub(r"\\\n[ \t]*", "", text)
        if m := UDEV_RUN.search(text):
            self.starts.append((self.where, "udev rule", "NOT SANDBOXED"))
            self.finding(f"{m[1]} starts a program outside the sandbox, and no list names it")

    def check_native_host(self, path):
        found = []
        json.loads(self.read(path), object_pairs_hook=lambda kv: found.extend(kv))
        paths = [v for k, v in found if k == "path"]
        if not paths:
            raise ValueError("no path")
        for p in paths:
            self.names_program(p if isinstance(p, str) and p.startswith("/") else "/", "path")
            self.starts.append((self.where, "native messaging host", str(p)))

    def check_mime_list(self, path):
        for key, value in key_file(self.read(path)):
            for name in filter(None, value.split(";")):
                if name not in self.desktop_ids:
                    self.finding(
                        f"{key} names {name!r}, which is not a desktop entry of this build"
                    )

    # -- the whole build ---------------------------------------------------

    def check_file(self, rel, path):
        """Find the reader of file `rel`, and check it as that reader sees it."""
        try:
            what, check = self.reader(rel, path)
        except OSError:
            if store_root(os.path.realpath(path)) not in self.listed_packages:
                raise
            return
        if not what:
            return
        root = store_root(os.path.realpath(path))
        if root in self.listed_packages or not check:
            self.starts.append((self.where, what, "unsandboxed, on the list"))
            self.roots.add(root)
        else:
            check(path)

    def reader(self, rel, path):
        """(what file `rel` is, the method that checks it). (None, None) if
        nothing is started from it. No method: it is on the list."""
        top, *dirs = rel.split("/")
        name = dirs.pop() if dirs else top
        listed_id = None
        if rel.startswith("share/applications/"):
            listed_id = ("applications", rel.split("/", 2)[2].replace("/", "-"))
        elif dirs[-1:] == ["autostart"]:
            listed_id = ("autostart", name)
        if NATIVE_HOST.match(rel):
            return "native messaging host", self.check_native_host
        if m := SYSTEMD.match(rel):
            if rel in self.listed_units:
                return "system unit", None
            if m[1] in ("user", "system"):
                return m[1] + " unit", self.check_unit
            if m[1].endswith("-generators") or m[1] in ("system-sleep", "system-shutdown"):
                return "program", self.check_program
            return None, None
        if UDEV_RULES.fullmatch(rel):
            return "udev rule", None if rel in self.listed_units else self.check_udev_rules
        if top not in ("etc", "share") or (top == "share" and dirs[:1] and dirs[0] in DATA):
            return None, None
        if listed_id in self.listed_entries:
            return "entry", None
        if name.endswith(MIME_LISTS):
            return "list of default applications", self.check_mime_list
        if top == "share" and dirs[:1] == ["dbus-1"] and name.endswith(".service"):
            return "D-Bus service", lambda p: self.check_key_file(p, by_shell=False)
        if listed_id and name.endswith(".desktop") or self.has_exec(name, path):
            return "entry", self.check_key_file
        return None, None

    @staticmethod
    def has_exec(name, path):
        """Whether a file has an Exec line: thumbnailers, service menus,
        sessions and formats still to come."""
        if not os.path.getsize(path):  # a device has none either
            return False
        # mapped, so that a package's large data takes no memory
        with open(path, "rb") as f, mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ) as data:
            # An app's archive. GLib reads no file that does not start with a
            # group. KDE does, but only *.desktop. The search takes seconds in
            # a large file, so this comes first.
            if (
                data.find(b"\0") >= 0
                and not name.endswith(".desktop")
                and not re.match(rb"(?:[ \t\r]*(?:#[^\n]*)?\n)*[ \t\r]*\[", data)
            ):
                return False
            return bool(re.search(rb"(?mi)^[ \t]*(Try)?Exec(\[.*\])?[ \t]*=", data))

    def real_target(self, target):
        """os.path.realpath of an absolute path, which resolves the directory
        only once for all its files."""
        d, name = os.path.split(target)
        if d not in self.real_dirs:
            self.real_dirs[d] = os.path.realpath(d)
        real = f"{self.real_dirs[d]}/{name}"
        return os.path.realpath(target) if name in ("", ".", "..") or os.path.islink(real) else real

    def check_link(self, path):
        target = os.readlink(path)
        if store_root(target) in self.listed_packages:
            return
        real = self.real_target(target) if target.startswith(STORE) else os.path.realpath(path)
        if not os.path.exists(path):
            self.finding(f"is a link that leads nowhere ({target})")
        elif store_root(real) is None:
            self.finding(f"is a link out of the store ({real})")
        elif store_root(real) not in self.roots:
            self.finding(f"is a link to {real}, which no profile of this build allows")

    def guarded(self, check, *args):
        try:
            check(*args)
        except Exception as e:  # the other files still have to be checked
            self.finding(f"cannot be checked: {e or type(e).__name__}")

    def run(self):
        for o in self.outs:
            self.where = "propagated-user-env-packages"
            if os.path.exists(f"{o}/nix-support/{self.where}"):
                self.guarded(self.check_propagated, f"{o}/nix-support/{self.where}")
        if self.whole:
            self.starts.append((self.where, "whole package", "unsandboxed, on the list"))
            return
        files = []
        for o in self.outs:
            self.where = os.path.basename(o)
            self.guarded(lambda o=o: files.extend(files_below(o)))
        self.units = {os.path.basename(r) for r, _p in files if SYSTEMD.match(r)}
        apps = "share/applications/"
        ids = [r[len(apps) :] for r, _p in files if r.startswith(apps)]
        self.desktop_ids = {i.replace("/", "-") for i in ids}
        programs = [f for f in files if f[0].split("/")[0] in ("bin", "sbin", "libexec")]
        for rel, path in programs:
            self.where = path if len(self.outs) > 1 else rel
            self.guarded(self.check_program, path)
        for rel, path in files:
            self.where = path if len(self.outs) > 1 else rel
            self.guarded(self.check_file, rel, path)
        # An output without changes is a link itself. Its files are checked
        # above, and its links are the package's.
        for o in (o for o in self.outs if not os.path.islink(o)):
            for d, names, others in os.walk(o):
                for path in (os.path.join(d, n) for n in names + others):
                    if os.path.islink(path):
                        self.where = path if len(self.outs) > 1 else os.path.relpath(path, o)
                        self.guarded(self.check_link, path)

    def check_propagated(self, path):
        """Packages that a profile installs along with this one."""
        for p in self.read(path).split():
            if p not in {x["wrapped"] for x in self.propagated}:
                self.finding(f"installs {p}, which is not the wrapped package")


def main(argv):
    opts = argv[2:]
    if len(argv) < 2 or [o for o in opts if o not in ("--findings", "warning", "error", "--list")]:
        sys.exit("usage: flatnix-build-check ATTRS MANIFEST [--findings warning|error] [--list]")
    name = "?"
    try:
        with open(argv[0], encoding="utf-8") as f:
            attrs = json.load(f)
        with open(argv[1], encoding="utf-8") as f:
            check = Check(attrs, json.load(f))
        name = attrs["flatnix"]["package"]["name"]
        check.run()
        starts, findings = check.starts, check.findings
    except Exception as e:  # a mistake in this program is a finding too
        starts, findings = [], [f"the check itself failed: {type(e).__name__}: {e}"]
    if "--list" in opts:
        for where, what, verdict in starts:
            print(printable(f"{where}: {what}: {verdict}"))
    for f in findings:
        print(printable(f"flatnix-build-check: warning: {name}: {f}"), file=sys.stderr)
    print(
        f"flatnix-build-check: {name}: {len(starts)} ways to start, {len(findings)} findings",
        file=sys.stderr,
    )
    return 1 if findings and "error" in opts else 0


if __name__ == "__main__":
    # ends this program, and checked-wrap.sh says so
    signal.setitimer(signal.ITIMER_PROF, MAX_CPU_SECONDS)
    sys.exit(main(sys.argv[1:]))
