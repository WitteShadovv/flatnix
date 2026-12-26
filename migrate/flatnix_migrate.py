#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
#
# flatnix-migrate: copy existing host data of an app into its flatnix per-app
# directory, ~/.var/app/<appId> (docs/configuration.md, "Moving existing app
# data"). A sandboxed app starts empty: its XDG directories are below
# ~/.var/app/<appId>, as under Flatpak. This copies chosen host paths there.
#
#   flatnix-migrate [-n | -y] [-f] [--to DEST] APP PATH...
#   flatnix-migrate [-n | -y] [-f] --from-app-id OLD_ID APP
#   flatnix-migrate --list
#   flatnix-migrate --help | --version
#
# Exit status: 0 when it copied, the user declined, or it was a dry run
# that found nothing in the way; 1 when it refused or failed (a dry run
# with files in the way, no app index, an unknown app); 125 for a bad
# command line (as flatnix-run and flatnix-shell); 130 when interrupted; 141
# when the reader of its output closed the pipe (as flatnix).
#
# APP is an app ID or a package or program name of an installed flatnix app,
# looked up in the store-backed app index (/etc/flatnix/apps.json, the Home
# Manager index). PATH is mapped by the XDG base directory it is in:
#
#   $XDG_CONFIG_HOME/<x>  (~/.config)       -> ~/.var/app/<id>/config/<x>
#   $XDG_DATA_HOME/<x>    (~/.local/share)  -> ~/.var/app/<id>/data/<x>
#   $XDG_CACHE_HOME/<x>   (~/.cache)        -> ~/.var/app/<id>/cache/<x>
#   $XDG_STATE_HOME/<x>   (~/.local/state)  -> ~/.var/app/<id>/.local/state/<x>
#   ~/<x>, if the app's profile persists it (--persist=<x>) -> ~/.var/app/<id>/<x>
#
# --from-app-id OLD_ID copies the app's directory under an earlier app ID,
# ~/.var/app/OLD_ID, into ~/.var/app/<id>, entry by entry: for an app whose
# ID changed between flatnix versions (docs/updates.md, "When an app's ID
# changes"; flatnix-permissions-diff names such changes).
#
# It copies, never moves and never binds: the host copy stays as it is. It
# prints the plan first and copies only after a "y" on a terminal (or with
# --yes); without a terminal it is a dry run. Existing files in the app's
# directory are never replaced without --force. Symbolic links are copied as
# links and never followed; nothing is opened through a symbolic link on
# either side (the app's directory is writable by the sandboxed app, which
# could have planted links there). The tool knows nothing about particular
# apps: only the XDG base directories, Flatpak's per-app layout and what the
# app's profile says.
#
# Python, stdlib only.

import argparse
import errno
import json
import os
import pwd
import re
import stat
import sys

APP_ID_RE = re.compile(
    r"^[A-Za-z_][A-Za-z0-9_]*(\.[A-Za-z_][A-Za-z0-9_]*)+\.[A-Za-z_-][A-Za-z0-9_-]*\Z"
)
DEFAULT_CONFIG = {"indexes": ["/etc/flatnix/apps.json"], "storeDir": "/nix/store"}
VERSION = "0.3.0"
# exit status of a bad command line (as flatnix-run and flatnix-shell)
EXIT_USAGE = 125
# 128 + SIGINT and 128 + SIGPIPE, as a shell reports them
EXIT_INTERRUPTED = 130
EXIT_PIPE = 141

# (environment variable, default below $HOME, directory below ~/.var/app/<id>,
# the Flatpak filesystem prefix that binds a host subdirectory over it)
XDG_BASES = (
    ("XDG_CONFIG_HOME", ".config", "config", "xdg-config"),
    ("XDG_DATA_HOME", ".local/share", "data", "xdg-data"),
    ("XDG_CACHE_HOME", ".cache", "cache", "xdg-cache"),
    ("XDG_STATE_HOME", ".local/state", ".local/state", None),
)
# the directories flatnix-run creates in ~/.var/app/<id> (and their mode)
APP_DIR_MODE = 0o755
COPY_CHUNK = 1 << 20

O_DIR = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC
O_FILE = os.O_RDONLY | os.O_NOFOLLOW | os.O_CLOEXEC | os.O_NONBLOCK


class MigrateError(Exception):
    pass


def shown(text):
    """`text` as one printable line: control characters and bytes that are
    not text, which a file name can hold, become \\x1b, \\n, \\xe9, ..."""
    out = []
    for c in text:
        if "\udc80" <= c <= "\udcff":  # os.fsdecode's form of an undecodable byte
            out.append(f"\\x{ord(c) - 0xDC00:02x}")
        else:
            out.append(c if c.isprintable() else ascii(c)[1:-1])
    return "".join(out)


def say(line):
    print(shown(line))


def flush():
    if sys.stdout is not None:  # started with it closed
        sys.stdout.flush()


def warn(msg):
    print(shown(f"flatnix-migrate: {msg}"), file=sys.stderr)


# ---------------------------------------------------------------------------
# app index


def in_store(store, path):
    return path.startswith(store.rstrip("/") + "/")


def load_store_json(path, store, what):
    """JSON of `path` if it resolves into the store, else None (with a
    warning). A missing file is None without a warning."""
    real = os.path.realpath(path)
    if not os.path.exists(real):
        return None
    if not in_store(store, real) or not os.path.isfile(real):
        warn(f"{what} {path} is not a file in {store}. Ignored")
        return None
    try:
        with open(real, encoding="utf-8") as f:
            return json.load(f)
    except (OSError, ValueError) as e:
        warn(f"{what} {path}: {e}. Ignored")
        return None


def current_user():
    try:
        return pwd.getpwuid(os.getuid()).pw_name
    except KeyError:
        return None


def load_apps(config, user):
    """{appId: profile path} from the indexes, in order: each index's
    section of `user` before its "apps" section, the first index first. An
    app ID an index marks as ambiguous (null) stays unresolvable."""
    store = config.get("storeDir", "/nix/store")
    apps = {}
    for path in config.get("indexes", []):
        idx = load_store_json(path, store, "app index")
        if not isinstance(idx, dict):
            continue
        users = idx.get("users") if isinstance(idx.get("users"), dict) else {}
        for section in (users.get(user) if user else None, idx.get("apps")):
            if not isinstance(section, dict):
                continue
            for app_id, prof in section.items():
                if APP_ID_RE.match(app_id) and (prof is None or isinstance(prof, str)):
                    apps.setdefault(app_id, prof)
    return apps


def load_profile(path, app_id, store):
    prof = load_store_json(path, store, "profile")
    if not isinstance(prof, dict) or prof.get("appId") != app_id:
        return None
    return prof


def profile_names(prof):
    """The names an app can be given by: its package's name and pname and
    the programs it runs (bin/ names, hidden wrappers left out)."""
    pkg = (prof.get("match") or {}).get("package") or {}
    names = {pkg.get("pname"), pkg.get("name")}
    names |= {b for b in ((prof.get("command") or {}).get("binaries") or {}) if b[:1] != "."}
    return sorted(n for n in names if isinstance(n, str) and n)


class App:
    def __init__(self, app_id, profile=None):
        self.app_id = app_id
        self.profile = profile

    @property
    def context(self):
        return ((self.profile or {}).get("permissions") or {}).get("context") or {}

    def filesystems(self):
        """{filesystem: mode} of the profile ("ro", "rw", "create", "none")."""
        out = {}
        for f in self.context.get("filesystems") or []:
            if not isinstance(f, str):
                continue
            mode = "rw"
            if f.startswith("!"):
                f, mode = f[1:], "none"
            for suffix in ("ro", "rw", "create"):
                if f.endswith(":" + suffix) and not f.endswith("\\:" + suffix):
                    f, mode = f[: -len(suffix) - 1], (suffix if mode != "none" else "none")
                    break
            out[f] = mode
        return out

    def home_access(self):
        fs = self.filesystems()
        return any(fs.get(k, "none") != "none" for k in ("home", "host"))

    def persistent(self):
        """The persisted paths relative to the home directory, as the
        launcher reads them: "" is all of it (--persist=.)."""
        out = []
        for p in self.context.get("persistent") or []:
            if not isinstance(p, str):
                continue
            parts = [c for c in p.split("/") if c not in ("", ".")]
            if ".." not in parts:
                out.append("/".join(parts))
        return out


def resolve_app(name, config, home):
    """App for an app ID or a package/program name (docs/configuration.md,
    "Choosing the app and the paths")."""
    store = config.get("storeDir", "/nix/store")
    apps = load_apps(config, current_user())
    if name in apps:
        if apps[name] is None:
            raise MigrateError(f"{name} is provided by more than one package. Refused")
        prof = load_profile(apps[name], name, store)
        if prof is None:
            raise MigrateError(f"the profile of {name} ({apps[name]}) cannot be read")
        return App(name, prof)
    found = {}
    for app_id, path in sorted(apps.items()):
        if path is None:
            continue
        prof = load_profile(path, app_id, store)
        if prof is not None and name in profile_names(prof):
            found[app_id] = prof
    if len(found) == 1:
        app_id, prof = next(iter(found.items()))
        return App(app_id, prof)
    if found:
        raise MigrateError(
            "{} names more than one app: {}. Give the app ID".format(name, ", ".join(sorted(found)))
        )
    if APP_ID_RE.match(name) and os.path.isdir(os.path.join(home, ".var", "app", name)):
        # not (or no longer) installed through flatnix, but its directory
        # exists: copy by app ID only (no profile checks)
        warn(f"{name} is not in the flatnix app index, using ~/.var/app/{name} without its profile")
        return App(name)
    err = no_index_error(config)
    if err:
        raise err
    raise MigrateError(
        f"no installed flatnix app is called {name} (by app ID, package or program name)."
        " `flatnix-migrate --list` lists them"
    )


def no_index_error(config):
    """The error when none of the app indexes exists (flatnix not enabled,
    or the configuration not activated yet), else None. An index that exists
    but lists no app is not an error."""
    indexes = config.get("indexes", [])
    if any(os.path.exists(os.path.realpath(p)) for p in indexes):
        return None
    return MigrateError(
        "no app index at {}: is security.flatnix enabled and the configuration activated?".format(
            ", ".join(indexes) or "(none configured)"
        )
    )


def list_apps(config):
    store = config.get("storeDir", "/nix/store")
    err = no_index_error(config)
    if err:
        raise err
    apps = load_apps(config, current_user())
    if not apps:
        print("no flatnix apps found in " + ", ".join(config.get("indexes", [])))
        return
    for app_id, path in sorted(apps.items()):
        prof = load_profile(path, app_id, store) if path else None
        names = profile_names(prof) if prof else ["(ambiguous)" if path is None else "(unreadable)"]
        say(f"{app_id:<40} {' '.join(names)}")


# ---------------------------------------------------------------------------
# paths


def xdg_base(env, var, home, default):
    v = env.get(var, "")
    # the XDG Base Directory spec: relative values are invalid and ignored
    return v if v.startswith("/") else os.path.join(home, default)


def is_below(path, base):
    return path == base or path.startswith(base.rstrip("/") + "/")


def check_rel(rel, what):
    parts = rel.split("/")
    if rel.startswith("/") or not rel or any(p in ("", ".", "..") for p in parts):
        raise MigrateError(f"{what} must be a relative path without '.', '..' or '//': {rel!r}")
    return parts


def source_path(arg):
    """The absolute path of a PATH argument with its last component not
    resolved (a symbolic link there is copied as a link)."""
    if not arg or any(p == ".." for p in arg.split("/")):
        raise MigrateError(f"{arg!r}: give the path without '..'")
    a = os.path.abspath(arg)
    if a.strip("/") == "":  # also "//", which POSIX abspath keeps
        raise MigrateError("refusing to copy /")
    parent = os.path.realpath(os.path.dirname(a))
    return os.path.join(parent, os.path.basename(a))


def destination(src, app, home, env, to):
    """The destination of a source, relative to ~/.var/app/<id>."""
    if to is not None:
        check_rel(to, "--to")
        return to
    home_real = os.path.realpath(home)
    best = None
    for var, default, sub, prefix in XDG_BASES:
        base = os.path.realpath(xdg_base(env, var, home, default))
        if base == home_real:
            continue
        if is_below(src, base) and (best is None or len(base) > len(best[0])):
            best = (base, sub, prefix)
    if best is not None:
        base, sub, prefix = best
        if src == base:
            raise MigrateError(f"name a file or directory inside {base}, not the directory itself")
        rel = src[len(base) + 1 :]
        if prefix and app.profile is not None:
            for fs, mode in app.filesystems().items():
                if mode == "none" or not fs.startswith(prefix + "/"):
                    continue
                granted = fs[len(prefix) + 1 :]
                if is_below(rel, granted):
                    raise MigrateError(
                        f"{app.app_id} is granted {fs}: it uses the host's {base}/{granted}"
                        f" directly (bound over its own {sub}/{granted}). Nothing to copy"
                    )
        return f"{sub}/{rel}"
    if is_below(src, home_real) and src != home_real:
        rel = src[len(home_real) + 1 :]
        if is_below(rel, ".var"):
            raise MigrateError(f"{src} is in ~/.var. Choose the destination with --to")
        if app.profile is None:
            raise MigrateError(
                f"{src} is not in an XDG base directory and {app.app_id} has no profile"
                " to tell whether it persists it. Choose the destination with --to"
            )
        if app.home_access():
            raise MigrateError(
                f"{app.app_id} has access to your home directory: it uses ~/{rel} itself."
                " Nothing to copy"
            )
        for fs, mode in app.filesystems().items():
            if mode != "none" and fs.startswith("~/") and is_below(rel, fs[2:].rstrip("/")):
                raise MigrateError(
                    f"{app.app_id} is granted {fs}: it uses the host's directory itself;"
                    " nothing to copy"
                )
        if not any(p == "" or is_below(rel, p) for p in app.persistent()):
            raise MigrateError(
                f"{app.app_id} does not see ~/{rel}: it is not in an XDG base directory and"
                " the app's profile does not persist it (--persist). Choose the destination"
                " with --to if you know where the app looks"
            )
        return rel
    raise MigrateError(f"{src} is not in your home directory. Choose the destination with --to")


def tilde(path, home):
    home = home.rstrip("/")
    return "~" + path[len(home) :] if is_below(path, home) else path


# ---------------------------------------------------------------------------
# copying


def open_resolved_dir(path):
    """fd of the directory `path`, already resolved by source_path, opened
    one component at a time with O_NOFOLLOW: a component that is a symbolic
    link now was swapped in after the check (a writable source location),
    and is refused instead of followed."""
    names = [n for n in path.split("/") if n]
    # O_PATH: a directory on the way needs no read permission
    fd = os.open("/", O_DIR | (os.O_PATH if names else 0))
    try:
        for i, name in enumerate(names):
            try:
                nfd = os.open(name, O_DIR | (os.O_PATH if i + 1 < len(names) else 0), dir_fd=fd)
            except OSError as e:
                if e.errno in (errno.ELOOP, errno.ENOTDIR):
                    raise MigrateError(f"{path} changed while copying. Stopped") from e
                raise MigrateError(f"{path}: {e.strerror}") from e
            os.close(fd)
            fd = nfd
    except BaseException:
        os.close(fd)
        raise
    return fd


def data_root(home):
    """~/.var/app as (directory, names): the deepest of ~/.var/app, ~/.var
    and ~ that exists, and the names missing below it. Links are resolved
    here, once, as flatnix-run follows them; below it none is followed."""
    names = (".var", "app")
    for n in (2, 1, 0):
        d = os.path.realpath(os.path.join(home, *names[:n]))
        if os.path.isdir(d):
            return d, names[n:]
    raise MigrateError(f"{home} is not a directory")


def lstat_at(dir_fd, name):
    if dir_fd is None:
        return None
    try:
        return os.stat(name, dir_fd=dir_fd, follow_symlinks=False)
    except FileNotFoundError:
        return None


def link_leaves_tree(target, dir_rel):
    """True if a symbolic link in the directory `dir_rel` (relative to the
    top of the copied tree, "" for the top) with `target` points outside
    the tree."""
    if target.startswith("/"):
        return True
    depth = len([p for p in dir_rel.split("/") if p])
    for p in target.split("/"):
        if p == "..":
            depth -= 1
            if depth < 0:
                return True
        elif p not in ("", "."):
            depth += 1
    return False


class Copier:
    """One pass over a source tree. dry: only look (plan); otherwise copy.
    Every directory on both sides is opened relative to its parent with
    O_NOFOLLOW, so no symbolic link is ever followed."""

    def __init__(self, force, dry):
        self.force = force
        self.dry = dry
        self.files = self.dirs = self.links = self.size = 0
        self.replaced = []
        self.conflicts = []
        self.blocked = []
        self.skipped = []
        self.unreadable = []
        self.outside_links = []
        self.tmp_n = 0

    # -- destination side ---------------------------------------------------

    def tmp_name(self):
        self.tmp_n += 1
        return f".flatnix-migrate-{os.getpid()}-{self.tmp_n}"

    def problem(self, kind, disp):
        """A conflict (an existing entry) or a blocked one (a directory in
        the way): listed in the plan; while copying it means that something
        changed after the plan, and copying stops."""
        if not self.dry:
            raise MigrateError(f"{disp} appeared while copying. Stopped")
        getattr(self, kind).append(disp)

    def cannot_read(self, disp, e):
        """A source entry that cannot be read: listed in the plan. While
        copying, it stops the copy."""
        if not self.dry:
            raise MigrateError(f"{disp}: {e.strerror}") from e
        self.unreadable.append((disp, e.strerror))

    def open_dir(self, parent_fd, name, mode, disp, infra=False):
        """(fd, created) of the directory `name` in parent_fd, created if
        missing. fd is None in a dry run if it does not exist yet."""
        try:
            return self.open_dir_at(parent_fd, name, mode, disp, infra)
        except OSError as e:
            raise MigrateError(f"{disp}: {e.strerror}") from e

    def open_dir_at(self, parent_fd, name, mode, disp, infra):
        ex = lstat_at(parent_fd, name)
        if ex is not None and not stat.S_ISDIR(ex.st_mode):
            if infra:
                raise MigrateError(f"{disp} exists and is not a directory. Refused")
            if not self.force:
                self.problem("conflicts", disp)
                return None, False
            if self.dry:
                self.replaced.append(disp)
                return None, False
            os.unlink(name, dir_fd=parent_fd)
            ex = None
        if ex is None:
            if self.dry or parent_fd is None:
                return None, False
            os.mkdir(name, mode, dir_fd=parent_fd)
        try:
            return os.open(name, O_DIR, dir_fd=parent_fd), ex is None
        except OSError as e:
            if e.errno in (errno.ELOOP, errno.ENOTDIR):
                raise MigrateError(f"{disp} changed into a non-directory. Stopped") from e
            raise

    def place(self, parent_fd, name, disp, create):
        """Create the entry `name` with create(dir_fd, name), replacing an
        existing non-directory only with --force (through a temporary name
        and rename(2), which replaces a link itself, never its target)."""
        ex = lstat_at(parent_fd, name)
        if ex is not None:
            if stat.S_ISDIR(ex.st_mode):
                self.problem("blocked", disp)
                return
            if not self.force:
                self.problem("conflicts", disp)
                return
            if self.dry:
                self.replaced.append(disp)
        if self.dry or parent_fd is None:
            return
        try:
            if ex is None:
                create(parent_fd, name)
                return
            tmp = self.tmp_name()
            create(parent_fd, tmp)
            try:
                os.replace(tmp, name, src_dir_fd=parent_fd, dst_dir_fd=parent_fd)
            except BaseException:
                os.unlink(tmp, dir_fd=parent_fd)
                raise
        except OSError as e:
            raise MigrateError(f"{disp}: {e.strerror}") from e

    # -- the tree ---------------------------------------------------------

    def copy(self, src_fd, name, dst_fd, dst_name, disp_src, disp_dst, dir_rel=None):
        """Copy the entry `name`. dir_rel: its directory relative to the top
        of the copied tree (None: it is the top)."""
        sfd = None
        try:
            st = os.stat(name, dir_fd=src_fd, follow_symlinks=False)
            if stat.S_ISDIR(st.st_mode):
                sfd = os.open(name, O_DIR, dir_fd=src_fd)
                children = sorted(os.listdir(sfd))
            elif stat.S_ISREG(st.st_mode) and self.dry:
                os.close(os.open(name, O_FILE, dir_fd=src_fd))
        except OSError as e:
            if sfd is not None:
                os.close(sfd)
            self.cannot_read(disp_src, e)
            return
        if stat.S_ISLNK(st.st_mode):
            target = os.readlink(name, dir_fd=src_fd)
            if dir_rel is None or link_leaves_tree(target, dir_rel):
                self.outside_links.append((disp_src, target))
            self.links += 1

            def mklink(fd, n):
                os.symlink(target, n, dir_fd=fd)

            self.place(dst_fd, dst_name, disp_dst, mklink)
        elif stat.S_ISDIR(st.st_mode):
            self.dirs += 1
            own = "" if dir_rel is None else (f"{dir_rel}/{name}" if dir_rel else name)
            try:
                dfd, created = self.open_dir(dst_fd, dst_name, 0o700, disp_dst)
                try:
                    for child in children:
                        self.copy(
                            sfd,
                            child,
                            dfd,
                            child,
                            f"{disp_src}/{child}",
                            f"{disp_dst}/{child}",
                            own,
                        )
                    if created:
                        os.fchmod(dfd, (st.st_mode & 0o777) | 0o700)
                        os.utime(dfd, ns=(st.st_atime_ns, st.st_mtime_ns))
                finally:
                    if dfd is not None:
                        os.close(dfd)
            finally:
                os.close(sfd)
        elif stat.S_ISREG(st.st_mode):
            self.files += 1
            self.size += st.st_size

            def mkfile(fd, n):
                self.copy_file(src_fd, name, fd, n, st, disp_src)

            self.place(dst_fd, dst_name, disp_dst, mkfile)
        else:
            self.skipped.append(f"{disp_src} (not a file, directory or symbolic link)")

    def copy_file(self, src_fd, name, dst_fd, dst_name, st, disp_src):
        try:
            sfd = os.open(name, O_FILE, dir_fd=src_fd)
        except OSError as e:
            # a symbolic link (O_NOFOLLOW) or nothing where the file was
            if e.errno in (errno.ELOOP, errno.ENOENT):
                raise MigrateError(f"{disp_src} changed while copying. Stopped") from e
            raise MigrateError(f"{disp_src}: {e.strerror}") from e
        try:
            now = os.fstat(sfd)
            if not stat.S_ISREG(now.st_mode) or (now.st_dev, now.st_ino) != (st.st_dev, st.st_ino):
                raise MigrateError(f"{disp_src} changed while copying. Stopped")
            dfd = os.open(
                dst_name,
                os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW | os.O_CLOEXEC,
                0o600,
                dir_fd=dst_fd,
            )
            try:
                try:
                    while True:
                        buf = os.read(sfd, COPY_CHUNK)
                        if not buf:
                            break
                        view = memoryview(buf)
                        while view:
                            view = view[os.write(dfd, view) :]
                    os.fchmod(dfd, now.st_mode & 0o777)
                    os.utime(dfd, ns=(now.st_atime_ns, now.st_mtime_ns))
                finally:
                    os.close(dfd)
            except BaseException:
                # a full disk, an interrupt: no unfinished file stays
                os.unlink(dst_name, dir_fd=dst_fd)
                raise
        finally:
            os.close(sfd)


class Job:
    """One PATH: its source and its destination below ~/.var/app/<id>."""

    def __init__(self, src, dest_rel):
        self.src = src
        self.dest_rel = dest_rel

    def run(self, home, app_id, force, dry, root=None):
        """root: data_root(home), if the caller has it already."""
        c = Copier(force, dry)
        base, missing = root or data_root(home)
        parts = check_rel(self.dest_rel, "the destination")
        disp_app = f"~/.var/app/{app_id}"
        src_parent = open_resolved_dir(os.path.dirname(self.src))
        fds = []
        try:
            if lstat_at(src_parent, os.path.basename(self.src)) is None:
                raise MigrateError(f"{self.src} does not exist")
            fd = open_resolved_dir(base)
            fds.append(fd)
            disp = "/".join(("~", ".var", "app")[: 3 - len(missing)])
            # ~/.var/app/<id>, then the directories of the destination
            # (config, data, ...: created as flatnix-run does)
            chain = [(n, APP_DIR_MODE) for n in (*missing, app_id)]
            sub_infra = {"config", "data", "cache", ".local", ".local/state"}
            for i, n in enumerate(parts[:-1]):
                chain.append((n, APP_DIR_MODE if "/".join(parts[: i + 1]) in sub_infra else 0o700))
            for n, mode in chain:
                disp = f"{disp}/{n}"
                fd, _created = c.open_dir(fds[-1], n, mode, disp, infra=True)
                if fd is None:
                    break
                fds.append(fd)
            if fd is None and not dry:
                raise MigrateError(f"{disp} cannot be used")
            c.copy(
                src_parent,
                os.path.basename(self.src),
                fd,
                parts[-1],
                tilde(self.src, home),
                f"{disp_app}/{self.dest_rel}",
            )
        finally:
            for f in fds:
                os.close(f)
            os.close(src_parent)
        return c


def human(n):
    for unit in ("B", "KiB", "MiB", "GiB"):
        if n < 1024 or unit == "GiB":
            return f"{n:.0f} {unit}" if unit == "B" else f"{n:.1f} {unit}"
        n /= 1024
    return str(n)


def from_app_id_jobs(old_id, app, data_dir):
    """The jobs of --from-app-id: each entry of ~/.var/app/OLD_ID to the
    same name in the app's directory."""
    if old_id == app.app_id:
        raise MigrateError(f"{old_id} is the app's current ID: nothing to copy")
    old_dir = os.path.join(data_dir, old_id)
    try:
        st = os.lstat(old_dir)
    except FileNotFoundError:
        raise MigrateError(f"~/.var/app/{old_id} does not exist") from None
    if not stat.S_ISDIR(st.st_mode):
        raise MigrateError(f"~/.var/app/{old_id} is not a directory (a link is not followed)")
    names = sorted(os.listdir(old_dir))
    if not names:
        raise MigrateError(f"~/.var/app/{old_id} is empty: nothing to copy")
    return [Job(os.path.join(old_dir, n), n) for n in names]


def print_plan(app, jobs, plans, home):
    say(f"flatnix-migrate: {app.app_id}")
    for job, c in zip(jobs, plans, strict=True):
        say(f"  copy {tilde(job.src, home)}")
        say(f"    -> ~/.var/app/{app.app_id}/{job.dest_rel}")
        say(
            f"       ({c.files} files, {c.dirs} directories, {c.links} symbolic links,"
            f" {human(c.size)})"
        )
        for p in c.conflicts:
            say(f"  EXISTS: {p} (--force replaces it)")
        for p in c.replaced:
            say(f"  replace: {p} (--force)")
        for p in c.blocked:
            say(f"  BLOCKED: {p} is a directory where the source has a file or link")
        for p, why in c.unreadable:
            say(f"  UNREADABLE: {p} ({why})")
        for p, t in c.outside_links:
            say(
                f"  note: {p} -> {t} points outside what is copied."
                " Copied as a link, not followed (the app may not see its target)"
            )
        for p in c.skipped:
            say(f"  skipped: {p}")


class ArgParser(argparse.ArgumentParser):
    """argparse with exit status EXIT_USAGE (not 2) for a bad command line."""

    def error(self, message):
        self.print_usage(sys.stderr)
        self.exit(EXIT_USAGE, f"{self.prog}: error: {message}\n")


def main(argv=None):
    """migrate(), and what remains of its output. A full or closed stdout
    is an error of its own, not Python's message and status on exit."""
    try:
        try:
            return migrate(argv)
        finally:  # also when argparse exits (--help)
            flush()
    except KeyboardInterrupt:
        warn("interrupted. What was copied until then stays")
        return EXIT_INTERRUPTED
    except OSError as e:
        if e.filename is not None:
            raise
        # what is still buffered would fail again on exit
        os.dup2(os.open(os.devnull, os.O_WRONLY), sys.stdout.fileno())
        if isinstance(e, BrokenPipeError):
            return EXIT_PIPE
        warn(f"cannot write the output: {e.strerror}")
        return 1


def migrate(argv):
    ap = ArgParser(
        prog="flatnix-migrate",
        description="Copy existing data of an app into its flatnix directory ~/.var/app/<appId>"
        " (copies and never moves, never replaces existing files without --force).",
        epilog="Exit status: 0 copied, declined or dry run. 1 refused or failed."
        " 125 bad command line. 130 interrupted. 141 the output's reader closed it.",
    )
    ap.add_argument("--version", action="version", version=f"%(prog)s {VERSION}")
    ap.add_argument("--list", action="store_true", help="list the installed flatnix apps")
    ap.add_argument("-n", "--dry-run", action="store_true", help="print the plan only")
    ap.add_argument("-y", "--yes", action="store_true", help="copy without asking")
    ap.add_argument(
        "-f", "--force", action="store_true", help="replace existing files in the app's directory"
    )
    ap.add_argument(
        "--to",
        metavar="DEST",
        help="destination below ~/.var/app/<appId> (e.g. config/foo), for one PATH",
    )
    ap.add_argument(
        "--from-app-id",
        metavar="OLD_ID",
        help="copy the app's directory under an earlier app ID, ~/.var/app/OLD_ID, into"
        " ~/.var/app/<appId> (no PATH)",
    )
    ap.add_argument("--config", help=argparse.SUPPRESS)
    ap.add_argument("app", nargs="?", help="app ID, or package or program name")
    ap.add_argument("paths", nargs="*", metavar="PATH", help="host files or directories to copy")
    a = ap.parse_args(argv)

    config = dict(DEFAULT_CONFIG)
    if a.config:
        with open(a.config, encoding="utf-8") as f:
            config.update(json.load(f))
    try:
        if a.list:
            list_apps(config)
            return 0
        if a.from_app_id is not None:
            if a.paths or a.to is not None:
                ap.error("--from-app-id takes no PATH and no --to")
            if not APP_ID_RE.match(a.from_app_id):
                ap.error(f"--from-app-id: not an app ID: {a.from_app_id!r}")
            if not a.app:
                ap.error("give the app (its current ID, package or program name)")
        elif not a.app or not a.paths:
            ap.error("give an app and at least one PATH (or --list)")
        if a.to is not None and len(a.paths) != 1:
            ap.error("--to needs exactly one PATH")
        if a.dry_run and a.yes:
            ap.error("--dry-run and --yes exclude each other")
        home = os.environ.get("HOME") or pwd.getpwuid(os.getuid()).pw_dir
        if not home.startswith("/"):
            raise MigrateError(f"HOME is not absolute: {home!r}")
        app = resolve_app(a.app, config, home)
        root = data_root(home)
        data_dir = os.path.join(root[0], *root[1])
        app_dir = os.path.join(data_dir, app.app_id)
        jobs = [] if a.from_app_id is None else from_app_id_jobs(a.from_app_id, app, data_dir)
        for p in a.paths:
            src = source_path(p)
            if is_below(app_dir, src) or is_below(src, app_dir):
                raise MigrateError(f"{p} contains or is inside ~/.var/app/{app.app_id}")
            rel = destination(src, app, home, os.environ, a.to)
            jobs.append(Job(src, rel))
        for i, j in enumerate(jobs):
            for k in jobs[i + 1 :]:
                if is_below(j.dest_rel, k.dest_rel) or is_below(k.dest_rel, j.dest_rel):
                    raise MigrateError(f"{j.src} and {k.src} overlap in the app's directory")
        plans = [j.run(home, app.app_id, a.force, True, root) for j in jobs]
        print_plan(app, jobs, plans, home)
        if any(c.blocked for c in plans):
            raise MigrateError("a directory is in the way. Nothing copied")
        if any(c.unreadable for c in plans):
            raise MigrateError("not every file can be read. Nothing copied")
        if any(c.conflicts for c in plans):
            if a.dry_run:
                print("dry run: nothing copied (refused without --force: files exist)")
                return 1
            raise MigrateError(
                "files exist in the app's directory. Nothing copied (--force replaces them)"
            )
        if a.dry_run:
            print("dry run: nothing copied")
            return 0
        if not a.yes:
            if not (sys.stdin.isatty() and sys.stdout.isatty()):
                print("dry run (no terminal to ask): nothing copied. --yes copies it")
                return 0
            try:
                print(f"Close {app.app_id} before copying. Copy? [y/N] ", end="", flush=True)
                answer = input().strip().lower()
            except EOFError:
                answer = ""
            except KeyboardInterrupt:
                print("\nnothing copied")
                return EXIT_INTERRUPTED
            if answer not in ("y", "yes"):
                print("nothing copied")
                return 0
        # a plan that nobody could read is an error before anything is copied
        flush()
        try:
            for j in jobs:
                j.run(home, app.app_id, a.force, False, root)
        except MigrateError as e:
            raise MigrateError(f"{e}. What was copied until then stays") from e
        print("copied")
        return 0
    except MigrateError as e:
        warn(str(e))
        return 1
    except OSError as e:
        if e.filename is None:
            raise  # the output (main)
        warn(f"{e.filename}: {e.strerror}")
        return 1


if __name__ == "__main__":
    sys.exit(main())
