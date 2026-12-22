#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Changelog fragments (CONTRIBUTING.md, "Changelog"). A pull request adds one
# file to changelog.d/ instead of editing CHANGELOG.md, so that pull requests
# do not conflict on it:
#
#   changelog.d/<name>.<type>.md
#
# <name> is the branch or pull request in lower case, digits and single
# hyphens (`allow-userns`, `128`); <type> is a Keep a Changelog section:
# added, changed, deprecated, removed, fixed or security. The file holds
# Markdown list items, optionally after one `#### <subsection>` line that
# names the subsection of the type to put them under (`#### Steam`).
#
#   scripts/changelog.py check               validate changelog.d/ (`just hygiene`)
#   scripts/changelog.py assemble [--dry-run]
#       fold every fragment into the [Unreleased] section of CHANGELOG.md and
#       delete it (`just changelog`); --dry-run prints the result and changes
#       nothing
#   scripts/changelog.py notes <version>
#       print the section of <version> in CHANGELOG.md as the notes of its
#       GitHub release (`just release-notes <version>`, docs/releasing.md
#       2): the heading left out, and every link into the repository made
#       absolute, to the file at the tag v<version>, so that it resolves
#       on the release page; fails on a link it cannot rewrite (one with a
#       title, a <target> or parentheses in the target)
#
# Fragments go in file-name order: at the end of their subsection, or of the
# type's section, before its first subsection if it has any and none is
# named. A missing section or subsection is created, sections in Keep a
# Changelog's order.

import re
import sys
from pathlib import Path

TYPES = ["added", "changed", "deprecated", "removed", "fixed", "security"]
NAME = re.compile(r"[a-z0-9]+(?:-[a-z0-9]+)*\.({})\.md".format("|".join(TYPES)))
# files in changelog.d/ that are not fragments
OTHER = {"README.md"}
DIR = "changelog.d"
UNRELEASED = "## [Unreleased]"
REPO = "https://github.com/WitteShadovv/flatnix"
# an inline code span (left alone) or the target of an inline link or image
LINK = re.compile(r"(`+).*?\1|\]\(([^()\s]+)\)", re.S)
# a link reference definition: `[label]: target`
REFDEF = re.compile(r"(?m)^( {0,3}\[[^\]\n]+\]:[ \t]*)(\S+)")
# a code span within one line, and a link target that is still not absolute:
# a form LINK does not rewrite (a title, <target>, parentheses, or a span an
# unmatched backtick hid)
SPAN = re.compile(r"(`+)[^\n]*?\1")
RELATIVE = re.compile(r"\]\(\s*(?!<?(?:[A-Za-z][A-Za-z0-9+.-]*:|/))")


def fragments(root):
    d = Path(root) / DIR
    if not d.is_dir():
        return []
    return sorted(p for p in d.iterdir() if p.name not in OTHER)


def parse(text):
    """(subsection or None, list lines) of a fragment, or a reason it is
    not one."""
    lines = text.strip("\n").split("\n")
    sub = None
    if lines and lines[0].startswith("#### "):
        sub = lines[0][5:].strip()
        lines = lines[1:]
        while lines and not lines[0].strip():
            lines = lines[1:]
        if not sub:
            return "an empty subsection heading"
    if not lines or not lines[0].strip():
        return "no list items"
    if not lines[0].startswith("- "):
        return "does not start with a list item (`- `) or one `#### <subsection>` line"
    for line in lines:
        if line.startswith("#"):
            return f"a heading after the list starts: {line!r}"
    return sub, [line.rstrip() for line in lines]


def check(root):
    errors = []
    for p in fragments(root):
        rel = f"{DIR}/{p.name}"
        if not p.is_file() or p.is_symlink():
            errors.append(f"{rel}: not a regular file")
            continue
        if not NAME.fullmatch(p.name):
            errors.append(
                f"{rel}: not named <name>.<type>.md (<name>: a-z, 0-9 and single"
                f" hyphens; <type>: {', '.join(TYPES)})"
            )
            continue
        got = parse(p.read_text(encoding="utf-8"))
        if isinstance(got, str):
            errors.append(f"{rel}: {got}")
    return errors


def is_heading(line, level):
    """A heading of this level or a higher one (fewer #)."""
    m = re.match(r"(#+) ", line)
    return bool(m) and len(m.group(1)) <= level


def end_of(lines, start, level, stop):
    """The end of the part that starts with the heading at `start`."""
    i = start + 1
    while i < stop and not is_heading(lines[i], level):
        i += 1
    return i


def append(lines, start, end, block, tight):
    """Put block after the last non-blank line of lines[start:end]; in the
    same list if tight and that line is a list item."""
    k = end - 1
    while k > start and not lines[k].strip():
        k -= 1
    if not (tight and (lines[k].startswith("- ") or lines[k].startswith("  "))):
        block = [""] + block
    lines[k + 1 : k + 1] = block
    j = k + 1 + len(block)
    if j < len(lines) and lines[j].strip():
        lines.insert(j, "")


def fold(lines, kind, sub, items):
    try:
        top = lines.index(UNRELEASED)
    except ValueError:
        raise SystemExit(f"CHANGELOG.md: no {UNRELEASED!r} section") from None
    stop = end_of(lines, top, 2, len(lines))
    heading = "### " + kind.capitalize()
    sections = [i for i in range(top + 1, stop) if lines[i].startswith("### ")]
    own = next((i for i in sections if lines[i] == heading), None)
    if own is None:
        later = [
            i
            for i in sections
            if lines[i][4:].lower() in TYPES
            and TYPES.index(lines[i][4:].lower()) > TYPES.index(kind)
        ]
        at = later[0] if later else stop
        block = [heading, ""] + (["#### " + sub, ""] if sub else []) + items
        append(lines, top, at, block, tight=False)
        return
    end = end_of(lines, own, 3, stop)
    subs = [i for i in range(own + 1, end) if lines[i].startswith("#### ")]
    if sub is None:
        append(lines, own, subs[0] if subs else end, items, tight=True)
        return
    mine = next((i for i in subs if lines[i] == "#### " + sub), None)
    if mine is None:
        append(lines, own, end, ["#### " + sub, ""] + items, tight=False)
    else:
        append(lines, mine, end_of(lines, mine, 4, end), items, tight=True)


def assemble(root, dry_run=False):
    errors = check(root)
    if errors:
        raise SystemExit("\n".join(errors))
    path = Path(root) / "CHANGELOG.md"
    text = path.read_text(encoding="utf-8")
    frags = fragments(root)
    if not frags:
        return text
    lines = text.split("\n")
    for p in frags:
        sub, items = parse(p.read_text(encoding="utf-8"))
        fold(lines, NAME.fullmatch(p.name).group(1), sub, items)
    out = "\n".join(lines)
    if not dry_run:
        path.write_text(out, encoding="utf-8")
        for p in frags:
            p.unlink()
    return out


def absolute(target, version):
    """target as an absolute link to the repository at tag v<version>, if it
    is a link into the repository (as seen from CHANGELOG.md)."""
    if re.match(r"[A-Za-z][A-Za-z0-9+.-]*:", target) or target.startswith("/"):
        return target  # a URL (https:, mailto:) or a path of the site
    if target.startswith("#"):
        target = "CHANGELOG.md" + target
    while target.startswith("./"):
        target = target[2:]
    return f"{REPO}/blob/v{version}/{target}"


def notes(root, version):
    """The body of version's section of CHANGELOG.md, links made absolute."""
    lines = (Path(root) / "CHANGELOG.md").read_text(encoding="utf-8").split("\n")
    head = f"## [{version}]"
    start = next(
        (i for i, line in enumerate(lines) if line == head or line.startswith(head + " ")),
        None,
    )
    if start is None:
        raise SystemExit(f"CHANGELOG.md: no section {head}")
    end = end_of(lines, start, 2, len(lines))
    body = "\n".join(lines[start + 1 : end]).strip("\n")
    if not body:
        raise SystemExit(f"CHANGELOG.md: section {head} is empty")

    def link(m):
        if m.group(2) is None:
            return m.group(0)
        return "](" + absolute(m.group(2), version) + ")"

    body = LINK.sub(link, body)
    body = REFDEF.sub(lambda m: m.group(1) + absolute(m.group(2), version), body)
    for line in body.split("\n"):
        if RELATIVE.search(SPAN.sub("", line)):
            raise SystemExit(
                f"CHANGELOG.md, section {head}: a link left relative (write it as [text](path)"
                f" without a title or <>, or as an absolute URL): {line.strip()}"
            )
    return body + "\n"


def main(argv):
    root = Path(__file__).resolve().parent.parent
    if argv[1:] == ["check"]:
        errors = check(root)
        for e in errors:
            print(e)
        return 1 if errors else 0
    if argv[1:2] == ["assemble"] and argv[2:] in ([], ["--dry-run"]):
        out = assemble(root, dry_run=argv[2:] == ["--dry-run"])
        if argv[2:]:
            sys.stdout.write(out)
        return 0
    if argv[1:2] == ["notes"] and len(argv) == 3:
        sys.stdout.write(notes(root, argv[2]))
        return 0
    print(f"usage: {argv[0]} check | assemble [--dry-run] | notes <version>", file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv))
