#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Check that every citation of the documentation in the code still resolves.

Comments in *.nix, *.rs and *.py files cite the documentation by section
number: `architecture.md 6.4`, `docs/spawn.md 2.2, 2.4`, `cli-sandbox.md
§5.4`, `roadmap-v2.md section 5`, `roadmap-v2.md 0-2`. A bare `§6.3` cites
the document named last before it in the same file. Every cited number must
be the number of a heading in that document (`### 6.4 Host closures`).

Messages and option descriptions, which users read, name the section by its
title instead: `"Mode A next to a system Flatpak" in docs/spawn.md` (the
quotes may be escaped). The title must be a heading of that document, its
number left out.

A document split into one file per section keeps its name: the headings of
`docs/security-tradeoffs.md` are its own and those of the Markdown files in
`docs/security-tradeoffs/`, so `security-tradeoffs.md 3.1` still resolves.

A renumbered, renamed or removed section then fails `just hygiene` instead
of leaving a stale pointer.

Usage:
  check-doc-citations.py FILE...    check these files (paths from the repo root)
  check-doc-citations.py --self-test

Exit status 1 if a citation does not resolve, 2 on bad usage.
"""

import re
import sys
from pathlib import Path

# A section number: 6, 6.4, 5.1.1, and a range 0-2 (both ends are checked).
_NUM = r"\d+(?:\.\d+)*(?:-\d+(?:\.\d+)*)?"
# After a number: not a letter, a hyphen or a further `.word`, so that
# `6.4 B` counts but `2.4a`, `1.x` or a version such as `2.90's` do not.
_END = r"(?![\w-]|\.\w)"
# Between the parts of a citation: blanks, or a line break and the next
# line's comment leader (a citation that wraps in a comment).
_GAP = r"(?:[ \t]|\n[ \t]*(?://[/!]?|#|\*)?)+"
# A document's file name, with or without directories.
_DOC = r"[A-Za-z0-9_./-]*[A-Za-z0-9_-]\.md"
# One more number of a list: `, 2.4`, ` / 6.3`, ` and 5.7`, `, §5.4`. A list
# stops at prose such as `, mode A` or `, interfaces.md 3`.
_MORE = rf"[ \t]*(?:,|/|&|and){_GAP}(?:§[ \t]?)?{_NUM}{_END}"
CITATION = re.compile(
    rf"(?P<doc>{_DOC}),?{_GAP}(?:sections?{_GAP}|§[ \t]?)?"
    rf"(?P<first>{_NUM}){_END}(?P<more>(?:{_MORE})*)"
)
# A document named without a section: the context of later bare §N.
DOC = re.compile(rf"(?P<doc>{_DOC})\b")
BARE = re.compile(rf"§[ \t]?(?P<first>{_NUM}){_END}(?P<more>(?:{_MORE})*)")
# A section named by its title: "Title" in docs/x.md (also \"Title\"). The
# title may wrap, in a comment or a string.
TOPIC = re.compile(rf'\\?"(?P<title>[^"\\]{{1,200}})\\?"{_GAP}in{_GAP}(?P<doc>{_DOC})\b')
WRAP = re.compile(r"[ \t]*\n[ \t]*(?:(?://[/!]?|#|\*)[ \t]*)?")
HEADING = re.compile(r"^#{1,6}[ \t]+(?:§[ \t]?)?(?:(\d+(?:\.\d+)*)\.?[ \t]+)?(.*?)[ \t#]*$", re.M)
FENCE = re.compile(r"^(?:```|~~~).*?^(?:```|~~~)[ \t]*$", re.M | re.S)


def sections(markdown):
    """The heading numbers and titles of a Markdown document (not in code blocks).

    >>> n, t = sections("# T\\n## 1. Goal\\n### 1.2 Sub `x`\\n```\\n# 9 no\\n```\\n")
    >>> sorted(n), sorted(t)
    (['1', '1.2'], ['Goal', 'Sub `x`', 'T'])
    """
    found = HEADING.findall(FENCE.sub("", markdown))
    return {n for n, _ in found if n}, {t for _, t in found if t}


def document_sections(target):
    """The heading numbers and titles of a document file, with those of the
    Markdown files in the directory of the same name next to it (its
    sections, when it is split into one file per section)."""
    nums, titles = sections(target.read_text(encoding="utf-8"))
    parts = target.with_suffix("")
    if parts.is_dir():
        for part in sorted(parts.glob("*.md")):
            n, t = sections(part.read_text(encoding="utf-8"))
            nums |= n
            titles |= t
    return nums, titles


def numbers(first, more):
    """The section numbers of a citation, ranges as their two ends.

    >>> numbers("2.2", ", 2.4 / §5")
    ['2.2', '2.4', '5']
    >>> numbers("0-2", "")
    ['0', '2']
    """
    out = []
    for n in [first, *re.findall(_NUM, more)]:
        out.extend(n.split("-"))
    return out


def citations(text):
    """(line, document, section number or title) for every citation in a text.

    A title is returned as a one-element tuple.

    >>> list(citations("// see architecture.md 6.4 and 6.5, not 7 apps\\n"))
    [(1, 'architecture.md', '6.4'), (1, 'architecture.md', '6.5')]
    >>> list(citations("# docs/spawn.md 2.2, mode A; §3 (x.md section 1)\\n"))
    [(1, 'docs/spawn.md', '2.2'), (1, 'docs/spawn.md', '3'), (1, 'x.md', '1')]
    >>> list(citations("// (architecture.md\\n// 6.3), README.md: notes\\n"))
    [(1, 'architecture.md', '6.3')]
    >>> list(citations("# §2 before any document\\n"))
    [(1, None, '2')]
    >>> list(citations("x = 'spawn.md 5.3.'; y = 'a.md 1.x'; GLib 2.90's\\n"))
    [(1, 'spawn.md', '5.3')]
    >>> list(citations('echo "see \\\\"Mode A\\\\" in docs/spawn.md."\\n'))
    [(1, 'docs/spawn.md', ('Mode A',))]
    >>> list(citations('# see "Mode A next\\n#   to Flatpak" in\\n# x.md\\n'))
    [(1, 'x.md', ('Mode A next to Flatpak',))]
    """
    events = []
    for m in CITATION.finditer(text):
        nums = numbers(m.group("first"), m.group("more"))
        events.append((m.start(), m.end(), m.group("doc"), nums))
    for m in TOPIC.finditer(text):
        title = WRAP.sub(" ", m.group("title"))
        events.append((m.start(), m.end(), m.group("doc"), [(title,)]))
    covered = [(s, e) for s, e, _, _ in events]

    def inside(pos):
        return any(s <= pos < e for s, e in covered)

    for m in DOC.finditer(text):
        if not inside(m.start()):
            events.append((m.start(), m.end(), m.group("doc"), []))
    for m in BARE.finditer(text):
        if not inside(m.start()):
            nums = numbers(m.group("first"), m.group("more"))
            events.append((m.start(), m.end(), None, nums))
    events.sort(key=lambda e: e[:2])
    last = None
    for start, _, doc, nums in events:
        if doc is not None:
            last = doc
        line = text.count("\n", 0, start) + 1
        for n in nums:
            yield line, doc if doc is not None else last, n


def resolve(doc, source, root):
    """The file a document name means, seen from the citing file, or None."""
    for c in (source.parent / doc, root / doc, root / "docs" / doc):
        if c.is_file():
            return c.resolve()
    return None


def check(paths, root):
    errors = []
    index = {}
    for p in paths:
        source = root / p
        try:
            text = source.read_text(encoding="utf-8")
        except (OSError, UnicodeDecodeError) as e:
            errors.append(f"{p}: cannot read: {e}")
            continue
        for line, doc, n in citations(text):
            if doc is None:
                errors.append(f"{p}:{line}: §{n} names no document (name it before)")
                continue
            target = resolve(doc, source, root)
            if target is None:
                errors.append(f"{p}:{line}: {doc}: no such document")
                continue
            if target not in index:
                index[target] = document_sections(target)
            nums, titles = index[target]
            rel = target.relative_to(root.resolve())
            if isinstance(n, tuple):
                if n[0] not in titles:
                    errors.append(f'{p}:{line}: "{n[0]}" in {doc}: {rel} has no such heading')
            elif n not in nums:
                errors.append(f"{p}:{line}: {doc} {n}: {rel} has no section {n}")
    return errors


def main(argv):
    if argv == ["--self-test"]:
        import doctest

        failed, _ = doctest.testmod()
        return 1 if failed else 0
    if not argv or any(a.startswith("-") for a in argv):
        print(__doc__, file=sys.stderr)
        return 2
    root = Path.cwd()
    errors = check(argv, root)
    for e in errors:
        print(e)
    if errors:
        print(
            f"{len(errors)} citation(s) of the documentation do not resolve: fix the"
            " section number or title (scripts/check-doc-citations.py)",
            file=sys.stderr,
        )
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
