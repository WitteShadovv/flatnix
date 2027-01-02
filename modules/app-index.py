# SPDX-License-Identifier: GPL-3.0-or-later
#
# Build the flatnix app index (/etc/flatnix/apps.json, Home Manager's own):
# app id -> profile, from the share/flatnix/<appId>.profile.json files of
# the installed packages, for every user ("apps") and per user ("users").
# flatnix-migrate and the `flatpak` shim read it (docs/configuration.md,
# "Moving existing app data"; docs/architecture.md 6.15).
#
#   python3 -I app-index.py <attrs.json> <out>
#
# <attrs.json> (structured attrs): {"flatnix": {"storeDir": "/nix/store",
#   "apps": [<package output>...], "users": {"<name>": [<package output>...]},
#   "appsLabel": "<what the apps section is, for messages>",
#   "packages": {"<package output>": {"name": ..., "pname": ...}}}}
#
# Only profiles whose realpath is in the store, that parse, carry the app id
# of their file name and are not command-line sandboxes are indexed. One app
# id belongs to one installed package per section, as in a Flatpak
# installation (docs/architecture.md 6.15): two packages whose own profiles
# (<appId>.profile.json) claim it fail the build, naming the packages and
# the `appId` line that separates them. The profiles of launcher
# entries that take an app's identity (<appId>@<desktop ID>.profile.json,
# docs/architecture.md 5.1.2) count only for an app id that no profile of
# its own (<appId>.profile.json) has in the section, and only if they all
# hold the same sandbox (sandbox_key; launcher/src/run/info.rs does the
# same): the first by realpath is indexed, else the app id is null, and
# readers refuse it rather than choosing.

import json
import os
import re
import sys

# A Nix attribute name that needs no quotes.
NIX_IDENT_RE = re.compile(r"^[A-Za-z_][A-Za-z0-9_'-]*\Z")

APP_ID_RE = re.compile(
    r"^[A-Za-z_][A-Za-z0-9_]*(\.[A-Za-z_][A-Za-z0-9_]*)+\.[A-Za-z_-][A-Za-z0-9_-]*\Z"
)
SUFFIX = ".profile.json"


def is_valid_app_id(s):
    return len(s) <= 255 and APP_ID_RE.match(s) is not None


def in_store(store, path):
    return path.startswith(store.rstrip("/") + "/")


def sandbox_key(profile):
    """A launcher entry's profile without what is the entry's own (its
    default command, desktop files and closure path), plus its closure's
    contents, or None if the closure cannot be read."""
    p = json.loads(json.dumps(profile))
    closure = p.pop("storeClosure", None)
    p.get("command", {}).pop("default", None)
    p.get("match", {}).pop("desktopFiles", None)
    text = ""
    if isinstance(closure, str):
        try:
            with open(closure, encoding="utf-8") as f:
                text = f.read()
        except OSError:
            return None
    return json.dumps([p, text], sort_keys=True)


def store_root(store, path):
    """The top-level store path of `path` (/nix/store/<hash>-<name>)."""
    rest = path[len(store.rstrip("/")) + 1 :]
    return store.rstrip("/") + "/" + rest.split("/", 1)[0]


def package_of(store, packages, real, outs):
    """(name, pname, path) of the package that brought the profile `real`:
    the listed output that is its store path if there is one (an aggregate
    such as home-manager-path links it too), else the first listed output
    it was found in, named from the configuration's package list, else from
    its store path name; pname is None when unknown. path is the store path
    of the package a wrapper was made from (the list's `path`), else the
    output's."""
    root = store_root(store, real)
    root = root if root in outs else sorted(outs)[0]
    p = packages.get(root)
    if isinstance(p, dict) and isinstance(p.get("name"), str):
        pname = p.get("pname")
        path = p.get("path")
        return (
            p["name"],
            pname if isinstance(pname, str) and pname else None,
            path if isinstance(path, str) and path else root,
        )
    base = os.path.basename(root)
    return (base.split("-", 1)[1] if "-" in base else base), None, root


def suggested_app_id(app_id, pname):
    """An app ID for package `pname` next to `app_id`, derived from both:
    the package name with the ID's last component taken off its front
    (firefox-esr next to org.mozilla.firefox: org.mozilla.firefox.esr), as
    an ID component. modules/diagnostics.nix appIdClashMessage does the same."""
    last = app_id.rsplit(".", 1)[-1].lower()
    n = pname.lower()
    if n.startswith(last) and len(n) > len(last) + 1 and n[len(last)] in "-_.":
        n = n[len(last) + 1 :]
    n = re.sub(r"[^a-z0-9_]", "_", n)
    if not n or n[0].isdigit():
        n = "_" + n
    s = app_id + "." + n
    return s if is_valid_app_id(s) else None


NIX_KEYWORDS = {"assert", "else", "if", "in", "inherit", "let", "or", "rec", "then", "with"}


def nix_attr(name):
    return name if NIX_IDENT_RE.match(name) and name not in NIX_KEYWORDS else json.dumps(name)


def keeper(app_id, holders):
    """The holder that keeps the app ID in the message's example: the one
    whose package name is the ID's last component, else the first."""
    last = app_id.rsplit(".", 1)[-1].lower()
    for h in holders:
        if (h[1] or "").lower() == last:
            return h
    return holders[0]


def conflict_message(app_id, holders, where):
    """`holders`: sorted [(name, pname, path)], at least two. The store
    paths are shown when two names are the same (two builds of one app),
    so that each line says which package it is."""
    names = [h[0] for h in holders]
    twice = len(set(names)) < len(names)
    lines = [
        f"the app ID {app_id} belongs to more than one installed package in {where}:",
    ]
    lines += [
        f"  {n}"
        + (f" (security.flatnix.apps.{nix_attr(p)})" if p else "")
        + (f", {path}" if twice else "")
        for n, p, path in holders
    ]
    holders = [(n, p) for n, p, _path in holders]
    lines.append(
        "Like Flatpak, flatnix installs one package per app ID. The app ID names"
        f" the data directory (~/.var/app/{app_id}), the portal permissions,"
        " the desktop file and the sandbox profile, so these packages would share"
        " them and one profile would silently win."
    )
    keep = keeper(app_id, holders)
    pnames = [p for _n, p in holders]
    fixes, shared = [], []
    for _n, p in holders:
        if p is None or (_n, p) == keep:
            continue
        if pnames.count(p) > 1:
            if p not in shared:
                shared.append(p)
            continue
        new = suggested_app_id(app_id, p)
        if new is not None:
            fixes.append(f'  security.flatnix.apps.{nix_attr(p)}.appId = "{new}";')
    if fixes:
        lines.append("Keep one of them, or give the others an app ID of their own:")
        lines += fixes
        lines.append(
            "An app ID that is not in the Flathub database starts from the strict"
            " profile: add what the app needs with security.flatnix.apps.<name>.permissions."
        )
    elif None in [p for n, p in holders if (n, p) != keep]:
        lines.append(
            "Keep one of them, or give the others an app ID of their own"
            " (security.flatnix.apps.<name>.appId)."
        )
    else:
        lines.append("Keep one of them.")
    if twice:
        lines.append(
            "Packages with one name are usually one app listed twice, for example"
            " by a programs.<name>.enable option and in a package list, or in"
            " users.users.<name>.packages and in home.packages: remove one of them."
            " A programs.<name>.enable option installs a build of its own (with its"
            " policies, plugins or scripts): keep that one, and to install another"
            " build, set programs.<name>.package to it instead of listing it."
        )
    for p in shared:
        lines.append(
            f"Packages with one package name ({p}) share security.flatnix.apps.{nix_attr(p)}."
            " To keep more than one, install the others under a package name of"
            f' their own, e.g. (<package> // {{ pname = "{p}-<variant>"; }}), and set'
            f' security.flatnix.apps."{p}-<variant>".appId = "{app_id}.<variant>";'
        )
    lines.append('See docs/troubleshooting.md, "Two packages with one app ID".')
    return "\n".join(lines)


def scan(store, outputs, warn, packages=None, where="the installed packages", conflicts=None):
    """The section's index; the messages of its app ids that two packages'
    own profiles claim are appended to `conflicts`."""
    packages = packages or {}
    conflicts = [] if conflicts is None else conflicts
    own, launch = {}, {}  # app id -> set of profile realpaths
    found_in = {}  # profile realpath -> the listed outputs it was found in
    keys = {}  # launcher profile realpath -> sandbox_key
    for out in outputs:
        d = os.path.join(out, "share/flatnix")
        if not os.path.isdir(d):
            continue
        for name in sorted(os.listdir(d)):
            if not name.endswith(SUFFIX):
                continue
            app_id, at, entry = name[: -len(SUFFIX)].partition("@")
            if not is_valid_app_id(app_id) or (at and not entry):
                continue
            real = os.path.realpath(os.path.join(d, name))
            if not in_store(store, real) or not os.path.isfile(real):
                warn(f"{d}/{name}: {real} is not a file in {store}. Not indexed")
                continue
            try:
                with open(real, encoding="utf-8") as f:
                    profile = json.load(f)
            except (OSError, ValueError) as e:
                warn(f"{real}: {e}. Not indexed")
                continue
            if not isinstance(profile, dict) or profile.get("appId") != app_id:
                warn(f"{real}: appId is not {app_id}. Not indexed")
                continue
            if "cli" in profile:
                continue
            (launch if at else own).setdefault(app_id, set()).add(real)
            found_in.setdefault(real, set()).add(out)
            if at:
                keys[real] = sandbox_key(profile)
    conflicts += [
        conflict_message(
            app_id,
            sorted(package_of(store, packages, r, found_in[r]) for r in reals),
            where,
        )
        for app_id, reals in sorted(own.items())
        if len(reals) > 1
    ]
    found = {}
    for app_id, reals in sorted({**launch, **own}.items()):
        if len(reals) == 1:
            found[app_id] = next(iter(reals))
        elif (
            app_id not in own
            and None not in {keys[r] for r in reals}
            and len({keys[r] for r in reals}) == 1
        ):
            found[app_id] = sorted(reals)[0]
        elif app_id in own:
            found[app_id] = None  # a conflict above: the build fails
        else:
            warn(
                f"{app_id} is installed only through launcher entries whose sandboxes"
                " differ. Recorded as ambiguous"
            )
            found[app_id] = None
    return found


def main(argv):
    with open(argv[1], encoding="utf-8") as f:
        attrs = json.load(f)["flatnix"]
    store = attrs["storeDir"]

    def warn(msg):
        print(f"flatnix app index: {msg}", file=sys.stderr)

    packages = attrs.get("packages") or {}
    conflicts = []
    index = {
        "schemaVersion": 1,
        "apps": scan(
            store,
            attrs.get("apps", []),
            warn,
            packages,
            attrs.get("appsLabel") or "the installed packages",
            conflicts,
        ),
        "users": {
            user: scan(store, outputs, warn, packages, f"the packages of user {user}", conflicts)
            for user, outputs in sorted(attrs.get("users", {}).items())
        },
    }
    if conflicts:
        sys.stderr.write("".join(f"error: flatnix: {c}\n" for c in conflicts))
        sys.exit(1)
    index["users"] = {u: a for u, a in index["users"].items() if a}
    with open(argv[2], "w", encoding="utf-8") as f:
        json.dump(index, f, indent=1, sort_keys=True)
        f.write("\n")


if __name__ == "__main__":
    main(sys.argv)
