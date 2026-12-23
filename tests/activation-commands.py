#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Fail on a command in flatnix's activation snippets that the activation
cannot find.

    activation-commands.py SPEC.json

Home Manager runs `home.activation.*` with its own PATH (with
`home.emptyActivationPath`, the default since stateVersion 22.11: bash,
coreutils, diffutils, findutils, gettext, gnugrep, gnused, jq, ncurses and
nix), NixOS runs `system.activationScripts.*` with another one (coreutils,
gnugrep, findutils, getent, glibc, shadow, util-linux). A bare command that
is not on that PATH fails, and behind `command -v` it fails silently: the
check it guards never runs.

SPEC is a JSON list of contexts:

    { "name": "...", "kind": "home-manager" | "nixos",
      "script": "<the context's whole activation script, a file>",
      "snippets": { "<label>": "<snippet text>", ... } }

The PATH is read from the context's own script (Home Manager's
`export PATH="..."` line, NixOS's `for i in ...; do PATH=$PATH:$i/bin:$i/sbin`
loop), so it is the PATH of the pinned Home Manager and nixpkgs, not a list
kept here. A command word is accepted when it is:

  * a bash builtin or keyword (`compgen -b -k` of the bash given in $BASH_BIN);
  * a function defined in the snippet, in the context's script or in a file
    the script sources (Home Manager's `run`, `warnEcho`, ...);
  * an absolute store path that exists and is executable;
  * an executable in a directory of the context's PATH.

`run`, `command`, `exec`, `builtin`, `nohup`, `time` and `env` are looked
through: their command is checked too, so `command -v systemctl` needs
`systemctl`. A command word that is not a literal (`$f`, `"${x[@]}"`) is
refused: nothing here could check it. Words are parsed with `shfmt --to-json`
($SHFMT_BIN).
"""

import json
import os
import re
import subprocess
import sys

WRAPPERS = {"run", "command", "exec", "builtin", "nohup", "time", "env"}


def parse(text, what):
    r = subprocess.run(
        [os.environ["SHFMT_BIN"], "--to-json", "-ln", "bash"],
        input=text,
        capture_output=True,
        text=True,
        check=False,
    )
    if r.returncode != 0:
        raise SystemExit(f"{what}: shfmt cannot parse it:\n{r.stderr}")
    return json.loads(r.stdout)


def walk(node):
    if isinstance(node, dict):
        yield node
        for v in node.values():
            yield from walk(v)
    elif isinstance(node, list):
        for v in node:
            yield from walk(v)


def literal(word):
    """The text of a word made of literal parts only, else None."""
    out = []
    for p in word.get("Parts", []):
        t = p.get("Type")
        if t in ("Lit", "SglQuoted"):
            out.append(p.get("Value", ""))
        elif t == "DblQuoted":
            inner = literal(p)
            if inner is None:
                return None
            out.append(inner)
        else:
            return None
    return "".join(out)


def functions(tree):
    return {n["Name"]["Value"] for n in walk(tree) if n.get("Type") == "FuncDecl"}


def sourced(tree):
    for n in walk(tree):
        if n.get("Type") != "CallExpr" or len(n.get("Args", [])) < 2:
            continue
        words = [literal(a) for a in n["Args"]]
        if words[0] in ("source", ".") and words[1] and words[1].startswith("/"):
            yield words[1]


def context_functions(script, seen=None):
    seen = seen if seen is not None else set()
    if script in seen or not os.path.isfile(script):
        return set()
    seen.add(script)
    with open(script, encoding="utf-8") as f:
        tree = parse(f.read(), script)
    names = functions(tree)
    for s in sourced(tree):
        names |= context_functions(s, seen)
    return names


def path_dirs(kind, script):
    with open(script, encoding="utf-8") as f:
        text = f.read()
    if kind == "home-manager":
        m = re.search(r'^\s*export PATH="([^"]*)"\s*$', text, re.M)
        if not m:
            raise SystemExit(f'{script}: no `export PATH="..."` line (Home Manager changed?)')
        # literal directories only: `$(... nix-env)` and an inherited `$PATH`
        # (emptyActivationPath = false) are nothing a snippet may rely on
        return [d for d in m.group(1).split(":") if d.startswith("/") and "$" not in d]
    if kind == "nixos":
        m = re.search(r"for i in ([^;\n]*); do\s*\n\s*PATH=\$PATH:\$i/bin:\$i/sbin", text)
        if not m:
            raise SystemExit(f"{script}: no `for i in ...; do PATH=...` loop (nixpkgs changed?)")
        return [f"{p}/{d}" for p in m.group(1).split() for d in ("bin", "sbin")]
    raise SystemExit(f"unknown kind {kind!r}")


def builtins_and_keywords():
    r = subprocess.run(
        [os.environ["BASH_BIN"], "-c", "compgen -b; compgen -k"],
        capture_output=True,
        text=True,
        check=True,
    )
    return set(r.stdout.split())


def commands(tree):
    """(line, word or None) for every command word, wrappers looked through."""
    for n in walk(tree):
        if n.get("Type") != "CallExpr" or not n.get("Args"):
            continue
        args = n["Args"]
        i = 0
        while i < len(args):
            line = args[i].get("Pos", {}).get("Line", 0)
            w = literal(args[i])
            yield line, w
            if w not in WRAPPERS:
                break
            i += 1
            # options of the wrapper (`run --quiet`, `command -v`, `env -i`)
            # and env's NAME=value words
            while i < len(args):
                o = literal(args[i])
                if o is None or not (o.startswith("-") or (w == "env" and "=" in o)):
                    break
                i += 1


def scan(ctx, shell_words):
    dirs = path_dirs(ctx["kind"], ctx["script"])
    on_path = set()
    for d in dirs:
        if os.path.isdir(d):
            for e in os.listdir(d):
                if os.access(os.path.join(d, e), os.X_OK):
                    on_path.add(e)
    print(f"{ctx['name']}: the activation PATH is {':'.join(dirs)}")
    lib_funcs = context_functions(ctx["script"])
    errors = []
    for label, text in sorted(ctx["snippets"].items()):
        tree = parse(text, f"{ctx['name']}: {label}")
        own = functions(tree)
        for line, w in commands(tree):
            where = f"{ctx['name']}: {label}, line {line}"
            if w is None:
                errors.append(f"{where}: a command word that is not a literal")
            elif "/" in w:
                if not w.startswith("/nix/store/"):
                    errors.append(f"{where}: `{w}` is not a store path")
                elif not os.access(w, os.X_OK):
                    errors.append(f"{where}: `{w}` does not exist or is not executable")
            elif w in WRAPPERS or w in shell_words or w in own or w in lib_funcs:
                continue
            elif w not in on_path:
                errors.append(
                    f"{where}: `{w}` is not on the activation PATH (printed above);"
                    f" use its store path, e.g. ${{pkgs.<package>}}/bin/{w}"
                )
    return errors


def main():
    with open(sys.argv[1], encoding="utf-8") as f:
        spec = json.load(f)
    words = builtins_and_keywords()
    errors = []
    for ctx in spec:
        if not ctx["snippets"]:
            errors.append(f"{ctx['name']}: no snippets to scan")
        errors += scan(ctx, words)
        print(
            f"{ctx['name']}: {len(ctx['snippets'])} snippets: {', '.join(sorted(ctx['snippets']))}"
        )
    for e in errors:
        print(e, file=sys.stderr)
    sys.exit(1 if errors else 0)


if __name__ == "__main__":
    main()
