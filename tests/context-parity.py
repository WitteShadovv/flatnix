#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
#
# The context-parity check (tests/flake-checks.nix): flatnix has two ports
# of Flatpak's permission parser, the builder's (Python,
# context.parse_finish_args) and the launcher's (Rust, `flatnix-profile-tool
# parse-finish-args`). Both must take the same decision on every input
# and, when they accept it, produce the same permissions; and both must
# agree with `flatpak override` itself (the third oracle, run with its
# home, user and system installations in a temporary directory), except
# for the refusals flatnix documents (ALLOWED below).
#
# Corpus: the finish-args of every app in the Flathub database, the shared
# vectors (tests/fixtures/flatpak-vectors.json: Flatpak's own tables and
# flatnix's), and a seeded mutated corpus.
#
#   context-parity.py <lib/mkprofile> <flatnix-profile-tool> <flatpak or ->
#       <flathub-permissions.json> <flatpak-vectors.json>

import json
import os
import random
import subprocess
import sys
import tempfile

sys.path.insert(0, sys.argv[1])
TOOL, FLATPAK, DB, VECTORS = sys.argv[2:6]

from flatnix_mkprofile import context as C  # noqa: E402
from flatnix_mkprofile import keyfile as K  # noqa: E402

PERM_KINDS = (
    ("shared", "shares", C.SHARES, "share", "unshare"),
    ("sockets", "sockets", C.SOCKETS, "socket", "nosocket"),
    ("devices", "devices", C.DEVICES, "device", "nodevice"),
    ("features", "features", C.FEATURES, "allow", "disallow"),
)

# Inputs flatnix refuses on purpose, with the reason (docs/interfaces.md
# 5.3, docs/architecture.md 5.3); `flatpak override` accepts them.
ALLOWED = {
    "persist-outside-home": "the builder refuses --persist with an absolute path or `..`"
    " (context.parse_finish_args); the launcher's parser, like Flatpak, takes it",
    "env-keyfile-name": "an environment variable name /.flatpak-info cannot hold as written"
    " (context.is_valid_env_name, both ports)",
    "policy-keyfile-name": "a SUBSYSTEM.KEY /.flatpak-info cannot hold"
    " (context.is_valid_policy_key, both ports)",
    "usb-list-invalid": "an invalid query in --usb-list is an error (Flatpak skips it)",
    "unknown-condition": "an unknown condition in --*-if is an error (Flatpak takes it and"
    " never grants it)",
}


def classify_refusal(args):
    """The ALLOWED key that explains why flatnix refuses `args`, or None."""
    for a in args:
        name, _, value = a[2:].partition("=")
        if name == "persist":
            p = value.rstrip("/")
            if p.startswith("/") or ".." in p.split("/"):
                return "persist-outside-home"
        if name in ("env", "unset-env"):
            k = value.partition("=")[0] if name == "env" else value
            if "=" not in k and not C.is_valid_env_name(k):
                return "env-keyfile-name"
        if name.endswith("-if") and ":" in value:
            cond = value.split(":", 1)[1]
            if cond.removeprefix("!") not in C.CONDITIONS:
                return "unknown-condition"
        if name in ("add-policy", "remove-policy"):
            key = value.partition("=")[0]
            if "." in key and not value.partition("=")[2].startswith("!"):
                if not C.is_valid_policy_key(key):
                    return "policy-keyfile-name"
        if name == "usb-list":
            for line in value.split("\n"):
                if line.startswith("#"):
                    continue
                for item in filter(None, line.removesuffix("\r").split(";")):
                    try:
                        C.parse_usb_query(item.removeprefix("!"))
                    except C.ContextError:
                        return "usb-list-invalid"
    return None


# ------------------------------------------------------------------ corpus


def entry_args(e):
    """A Flathub database entry (db/README.md) as finish-args."""
    out = []
    c = e.get("context") or {}
    for key, _attr, _names, yes, no in PERM_KINDS:
        for v in c.get(key) or []:
            if v.startswith("if:"):
                out.append(f"--{yes}-if={v[3:]}")
            elif v.startswith("!"):
                out.append(f"--{no}={v[1:]}")
            else:
                out.append(f"--{yes}={v}")
    for v in c.get("filesystems") or []:
        out.append(f"--nofilesystem={v[1:]}" if v.startswith("!") else f"--filesystem={v}")
    out += [f"--persist={v}" for v in c.get("persistent") or []]
    out += [f"--unset-env={v}" for v in c.get("unset-environment") or []]
    out += [f"--env={k}={v}" for k, v in sorted((e.get("environment") or {}).items())]
    for bus, pre in (("sessionBus", ""), ("systemBus", "system-")):
        for name, pol in sorted((e.get(bus) or {}).items()):
            opt = {"own": "own-name", "talk": "talk-name", "none": "no-talk-name"}.get(pol)
            if opt:
                out.append(f"--{pre}{opt}={name}")
    for sub, keys in sorted((e.get("policy") or {}).items()):
        for k, vals in sorted((keys or {}).items()):
            for v in vals:
                if v.startswith("!"):
                    out.append(f"--remove-policy={sub}.{k}={v[1:]}")
                else:
                    out.append(f"--add-policy={sub}.{k}={v}")
    usb = e.get("usb") or {}
    out += [f"--usb={q}" for q in usb.get("enumerable-devices") or []]
    out += [f"--nousb={q}" for q in usb.get("hidden-devices") or []]
    return out


def vector_cases(v):
    fp = v["flatpak"]
    for inp, *_ in fp["filesystems"] + fp["notFilesystems"]:
        yield [f"--nofilesystem={inp[1:]}" if inp.startswith("!") else f"--filesystem={inp}"]
    for q, *_ in fp["usbQueries"]:
        yield [f"--usb={q}"]
    for rule, *_ in fp["usbRules"]:
        yield [f"--nousb={'vnd:0000+' + rule if rule.startswith('dev') else rule}"]
    for a in fp["invalidPathArgs"]:
        yield [a]
    yield list(fp["busPolicyArgs"])
    for row in v["flatnix"]["finishArgs"]:
        yield list(row["args"])


MUT = {
    "filesystem": [
        "~/x",
        "home",
        "host",
        "host-os",
        "host-etc",
        "host-root",
        "host-reset",
        "xdg-config/foo",
        "xdg-run/pipewire-0",
        "xdg-run/.flatpak",
        "/srv/a\\:b",
        "/run/user/1000/.flatnix",
        "~/a/../b",
        "/",
        "~",
        "home/x",
        "xdg-download",
        "/var/run/x",
        "~//x/./y/",
        "bogus",
        "/x\x1b[J",
        "xdg-documents/é",
    ],
    "suffix": ["", ":ro", ":rw", ":create", ":reset", ":rwx", ":RO", ":", "\\:ro"],
    "perm": {
        "share": ["network", "ipc", "bogus", ""],
        "socket": [
            "x11",
            "wayland",
            "fallback-x11",
            "pulseaudio",
            "session-bus",
            "gpg-agent",
            "nope",
        ],
        "device": ["dri", "all", "input", "kvm", "shm", "usb", "bogus"],
        "allow": ["bluetooth", "devel", "multiarch", "canbus", "per-app-dev-shm", "x"],
    },
    "cond": ["has-wayland", "!has-wayland", "true", "false", "has-input-device", "bogus", ""],
    "usb": [
        "all",
        "cls:09:*",
        "cls:*:*",
        "cls:0e",
        "cls:zz:00",
        "cls:0E:0a",
        "vnd:0fd9",
        "vnd:0FD9",
        "vnd:12345",
        "dev:0063",
        "a:b:c:d",
        "all:x",
        "vnd:1234",
        "dev:ffff",
        "",
    ],
    "env": [
        "A=1",
        "A=B=C",
        "=x",
        "A",
        "1A=2",
        "A B=1",
        "#A=1",
        "A[x]=1",
        "A\x01=1",
        "a.b=",
        "A=\n",
    ],
    "name": [
        "org.a.b",
        "org.a.*",
        "org",
        "org.a.b.",
        "1org.a",
        "org.a-b.c",
        ":1.2",
        "org..a",
        "a.b\n",
    ],
    "persist": [".foo", "/abs", "../x", "a/../b", ".", "x/", "a\x1b"],
    "policy": ["a.b=c", "a.b=!c", "ab=c", "a.b.c=d", "a b.c=d", "a.b[x]=c", "=x", "a.=x"],
}


def mutated(n, seed=20261217):
    rnd = random.Random(seed)

    def one():
        kind = rnd.choice(
            [
                "fs",
                "nofs",
                "perm",
                "noperm",
                "if",
                "usb",
                "nousb",
                "env",
                "unset",
                "bus",
                "persist",
                "policy",
                "usblist",
            ]
        )
        if kind in ("fs", "nofs"):
            v = rnd.choice(MUT["filesystem"]) + rnd.choice(MUT["suffix"])
            return f"--{'no' if kind == 'nofs' else ''}filesystem={v}"
        if kind in ("perm", "noperm", "if"):
            opt = rnd.choice(sorted(MUT["perm"]))
            name = rnd.choice(MUT["perm"][opt])
            if kind == "if":
                return f"--{opt}-if={name}:{rnd.choice(MUT['cond'])}"
            if kind == "noperm":
                no = {
                    "share": "unshare",
                    "socket": "nosocket",
                    "device": "nodevice",
                    "allow": "disallow",
                }
                return f"--{no[opt]}={name}"
            return f"--{opt}={name}"
        if kind in ("usb", "nousb"):
            q = "+".join(rnd.choice(MUT["usb"]) for _ in range(rnd.randint(1, 3)))
            return f"--{kind}={q}"
        if kind == "usblist":
            items = [("!" if rnd.random() < 0.3 else "") + rnd.choice(MUT["usb"]) for _ in range(2)]
            return "--usb-list=" + ";".join(items)
        if kind == "env":
            return "--env=" + rnd.choice(MUT["env"])
        if kind == "unset":
            return "--unset-env=" + rnd.choice(MUT["env"]).partition("=")[0]
        if kind == "bus":
            pre = rnd.choice(["", "system-", "a11y-"])
            pol = "own" if pre == "a11y-" else rnd.choice(["own", "talk", "no-talk"])
            return f"--{pre}{pol}-name={rnd.choice(MUT['name'])}"
        if kind == "persist":
            return "--persist=" + rnd.choice(MUT["persist"])
        return f"--{rnd.choice(['add', 'remove'])}-policy={rnd.choice(MUT['policy'])}"

    for _ in range(n):
        yield [one() for _ in range(rnd.randint(1, 3))]


# --------------------------------------------------------------- the ports


def perms_norm(names, strv):
    p = C.Permissions(names)
    p.from_strv(list(strv))
    return p.profile_list()


def norm_profile(perms):
    """Profile permissions with the order-free parts as sets and the
    permission lists by their meaning (flatpak_permissions_from_strv)."""
    ctx = perms["context"]
    out = {k: perms_norm(names, ctx.get(k) or []) for k, _a, names, _y, _n in PERM_KINDS}
    out["filesystems"] = sorted(ctx.get("filesystems") or [])
    out["persistent"] = sorted(ctx.get("persistent") or [])
    for k in ("sessionBus", "systemBus", "a11yBus", "environment", "policies"):
        out[k] = perms.get(k) or {}
    usb = perms.get("usb") or {}
    out["usb"] = {k: sorted(v) for k, v in usb.items() if v}
    return out


def python_port(args):
    try:
        return "ok", norm_profile(C.parse_finish_args(args, refuse=False).profile_permissions())
    except C.ContextError as e:
        return "error", str(e)


def rust_port(args):
    r = subprocess.run([TOOL, "parse-finish-args", "--", *args], capture_output=True, check=False)
    if r.returncode == 0:
        return "ok", norm_profile(json.loads(r.stdout))
    if r.returncode == 2:
        return "error", r.stderr.decode(errors="replace").strip()
    raise SystemExit(f"flatnix-profile-tool exited {r.returncode} on {args!r}: {r.stderr!r}")


# ----------------------------------------------------------------- Flatpak


class Flatpak:
    """`flatpak override --user` with every installation and the home in a
    temporary directory (never the real ones)."""

    def __init__(self, tmp):
        self.tmp = tmp
        self.env = {
            "HOME": f"{tmp}/home",
            "XDG_DATA_HOME": f"{tmp}/home/.local/share",
            "XDG_CONFIG_HOME": f"{tmp}/home/.config",
            "XDG_CACHE_HOME": f"{tmp}/home/.cache",
            "XDG_RUNTIME_DIR": f"{tmp}/run",
            "FLATPAK_USER_DIR": f"{tmp}/user",
            "FLATPAK_SYSTEM_DIR": f"{tmp}/system",
            "FLATPAK_CONFIG_DIR": f"{tmp}/etc",
            "LC_ALL": "C.UTF-8",
        }
        for d in ("home", "run", "user", "system", "etc"):
            os.makedirs(f"{tmp}/{d}", mode=0o700)
        self.n = 0

    def override(self, args):
        self.n += 1
        app = f"org.flatnix.Parity.N{self.n}"
        r = subprocess.run(
            [FLATPAK, "override", "--user", *args, app],
            capture_output=True,
            env=self.env,
            check=False,
        )
        path = f"{self.tmp}/user/overrides/{app}"
        if r.returncode != 0:
            return "error", r.stderr.decode(errors="replace").strip()
        if not os.path.exists(path):
            return "ok", norm_keyfile("")
        with open(path, encoding="utf-8") as f:
            text = f.read()
        os.unlink(path)
        return "ok", norm_keyfile(text)


def norm_keyfile(text):
    """A Flatpak override file (flatpak_context_save_metadata) in the form
    of norm_context."""
    kf = K.KeyFile(text)
    lst = lambda g, k: kf.get_list(g, k)  # noqa: E731
    out = {}
    for key, _a, names, _y, _n in PERM_KINDS:
        p = C.Permissions(names)
        p.from_strv(lst("Context", key))
        out[key] = p.to_strv(False)
    out["filesystems"] = sorted(lst("Context", "filesystems"))
    # flatnix stores --persist without trailing slashes and drops an empty
    # one (both ports); Flatpak keeps the string as given
    out["persistent"] = sorted({p.rstrip("/") for p in lst("Context", "persistent")} - {""})
    env = {k: kf.get("Environment", k) for k in kf.keys("Environment")}
    for k in lst("Context", "unset-environment"):
        env[k] = None
    out["environment"] = env
    for grp, key in (
        ("Session Bus Policy", "session"),
        ("System Bus Policy", "system"),
        ("Accessibility Bus Policy", "a11y"),
    ):
        out[key] = {k: kf.get(grp, k) for k in kf.keys(grp)}
    pol = {}
    for g in kf.group_names():
        if g.startswith("Policy "):
            for k in kf.keys(g):
                pol[f"{g[7:]}.{k}"] = lst(g, k)
    out["policy"] = pol
    out["usb"] = {
        k: sorted(lst("USB Devices", k))
        for k in ("enumerable-devices", "hidden-devices")
        if lst("USB Devices", k)
    }
    return out


def norm_context(ctx):
    """The Python port's context in the form of norm_keyfile."""
    out = {}
    for key, attr, names, _y, _n in PERM_KINDS:
        p = C.Permissions(names)
        p.from_strv(getattr(ctx, attr).to_strv(False))
        out[key] = p.to_strv(False)
    fs = []
    for k, mode in ctx.filesystems.items():
        fs.append(C.unparse_filesystem_flags(k, mode))
    out["filesystems"] = sorted(fs)
    out["persistent"] = sorted(ctx.persistent)
    out["environment"] = dict(ctx.env)
    out["session"] = dict(ctx.session_bus)
    out["system"] = dict(ctx.system_bus)
    out["a11y"] = dict(ctx.a11y_bus)
    out["policy"] = {k: list(v) for k, v in ctx.generic_policy.items()}
    out["usb"] = {
        k: sorted(v)
        for k, v in (("enumerable-devices", ctx.usb_enumerable), ("hidden-devices", ctx.usb_hidden))
        if v
    }
    return out


def python_context(args):
    try:
        return "ok", norm_context(C.parse_finish_args(args, refuse=False))
    except C.ContextError as e:
        return "error", str(e)


# -------------------------------------------------------------------- main


def main():
    with open(DB, encoding="utf-8") as f:
        db = json.load(f)
    with open(VECTORS, encoding="utf-8") as f:
        vectors = json.load(f)
    cases = {}
    for app, e in sorted(db.items()):
        cases.setdefault(tuple(entry_args(e)), f"db:{app}")
    for i, a in enumerate(vector_cases(vectors)):
        cases.setdefault(tuple(a), f"vector:{i}")
    for i, a in enumerate(mutated(int(os.environ.get("FLATNIX_PARITY_MUTATIONS", "2500")))):
        cases.setdefault(tuple(a), f"mutated:{i}")
    bad = []
    seen = {"ok": 0, "error": 0}
    allowed = {k: 0 for k in ALLOWED}
    fp = None
    tmp = tempfile.TemporaryDirectory()
    if FLATPAK != "-":
        fp = Flatpak(tmp.name)
    for args, origin in cases.items():
        args = list(args)
        py, py_out = python_port(args)
        rs, rs_out = rust_port(args)
        seen[py] += 1
        if py != rs or (py == "ok" and py_out != rs_out):
            why = classify_refusal(args) if (py, rs) == ("error", "ok") else None
            if why == "persist-outside-home":
                allowed[why] += 1
            else:
                bad.append(f"{origin} {args!r}: python {py} {py_out!r} / launcher {rs} {rs_out!r}")
        if fp is None:
            continue
        pyc, pyc_out = python_context(args)
        fpo, fp_out = fp.override(args)
        if pyc == fpo and (pyc == "error" or pyc_out == fp_out):
            continue
        why = classify_refusal(args) if (pyc, fpo) == ("error", "ok") else None
        if why:
            allowed[why] += 1
            continue
        bad.append(f"{origin} {args!r}: python {pyc} {pyc_out!r} / flatpak {fpo} {fp_out!r}")
    tmp.cleanup()
    for b in bad[:60]:
        print("FAIL", b)
    print(
        f"# {len(cases)} inputs ({seen['ok']} accepted, {seen['error']} refused);"
        f" flatpak oracle: {'yes' if fp else 'no'}; documented refusals:"
        f" {json.dumps(allowed)}; {len(bad)} disagreements"
    )
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
