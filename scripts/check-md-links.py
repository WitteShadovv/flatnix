#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Checks the links between the repository's files (`just hygiene`):
#
# - every relative link in a Markdown file (`[text](path#anchor)`, also
#   `[text](#anchor)` and reference definitions `[name]: path`) names a
#   file or directory in the tree, and its anchor, if any, is a heading (or
#   an HTML id) of the Markdown file it names;
# - every repository path with an anchor in any other file (code comments,
#   option descriptions, error messages, tests: `docs/<page>.md#<anchor>`)
#   does the same;
# - every section number cited after `security-tradeoffs.md` (`see
#   docs/security-tradeoffs.md 2.3`) is a section of that page, whose
#   sections are the files under docs/security-tradeoffs/.
#
# Links in the changelog fragments (changelog.d/) are read as seen from the
# top of the repository, where CHANGELOG.md is.
#
# Anchors are made as GitHub makes them. Links to other sites are not
# followed. Code spans and fenced code blocks are skipped in Markdown.
#
#   scripts/check-md-links.py           the files git knows (tracked or new)
#   scripts/check-md-links.py FILE...   only links from these files

import re
import subprocess
import sys
from pathlib import Path

# The pages whose sections are cited by number in code and messages, and the
# directory of each that holds its sections, one file per top-level section.
NUMBERED = {"docs/security-tradeoffs.md": "docs/security-tradeoffs"}
# Markdown files whose links are written as seen from another directory:
# the changelog fragments, which end up in CHANGELOG.md (scripts/changelog.py).
LINK_BASE = {"changelog.d": "."}
LINK_BASE_EXCEPT = {"changelog.d/README.md"}
# The tests of this script, whose fixtures are broken links on purpose.
SKIP = {"scripts/tests/test_doc_tools.py"}

FENCE = re.compile(r"(```|~~~)")
CODE_SPAN = re.compile(r"(`+)(?:(?!\1).)+?\1", re.S)
HEADING = re.compile(r"(#{1,6})[ \t]+(.*?)[ \t#]*", re.S)
HTML_ID = re.compile(r"""<a\s[^>]*\b(?:id|name)\s*=\s*["']([^"']+)["']""")
# [text](target) or [text](target "title"), the text possibly over lines
INLINE = re.compile(r"\]\(\s*<?([^)\s>]*)>?(?:\s+(?:\"[^\"]*\"|'[^']*'))?\s*\)")
REFDEF = re.compile(r"[ ]{0,3}\[[^\]]+\]:\s*<?([^\s>]+)>?")
SCHEME = re.compile(r"[A-Za-z][A-Za-z0-9+.-]*:")
# a repository path with an anchor, in a file that is not Markdown
REPO_PATH = re.compile(r"(?<![\w./-])((?:[\w.-]+/)*[\w.-]+\.md)#([\w-]+)")
# `security-tradeoffs.md 1.5`, `... 5.5, 8.4`, `... 4.2 and 4.8`, also when
# a comment wraps between the name and the number
SEP = r"`?(?:[ \t]|\n[ \t]*(?:///?|#|\*|--)?[ \t]*)+"
NUM = r"\d+(?:\.\d+)*"
SECTION_REF = re.compile(
    r"(?<![\w.-])((?:[\w.-]+/)*[\w.-]+\.md)"
    + SEP
    + "("
    + NUM
    + r"(?:(?:,[ \t]*|[ \t]+and[ \t]+)"
    + NUM
    + ")*)"
)
SECTION_NUMBER = re.compile(r"(\d+(?:\.\d+)*)\.?\s")


def slug(text):
    """The anchor GitHub gives a heading."""
    text = re.sub(r"!?\[([^\]]*)\]\([^)]*\)", r"\1", text)
    text = text.strip().lower()
    text = re.sub(r"[^\w\- ]", "", text)
    return text.replace(" ", "-")


def without_code(text):
    """The text with fenced code blocks and code spans blanked out (same
    length and line breaks, so that offsets still give line numbers)."""
    out = []
    fence = None
    for line in text.split("\n"):
        m = FENCE.match(line.lstrip())
        if fence is None and m:
            fence = m.group(1)
            out.append(" " * len(line))
        elif fence is not None:
            if line.lstrip().startswith(fence):
                fence = None
            out.append(" " * len(line))
        else:
            out.append(line)
    text = "\n".join(out)
    return CODE_SPAN.sub(lambda m: re.sub(r"[^\n]", " ", m.group(0)), text)


def headings(text):
    """The ATX headings outside code blocks, in order."""
    out = []
    fence = None
    for line in text.split("\n"):
        m = FENCE.match(line.lstrip())
        if fence is None and m:
            fence = m.group(1)
            continue
        if fence is not None:
            if line.lstrip().startswith(fence):
                fence = None
            continue
        h = HEADING.fullmatch(line)
        if h:
            out.append(h.group(2))
    return out


def anchors_of(text):
    seen = {}
    out = set()
    for h in headings(text):
        a = slug(h)
        n = seen.get(a, 0)
        seen[a] = n + 1
        out.add(a if n == 0 else f"{a}-{n}")
    out.update(HTML_ID.findall(text))
    return out


def line_of(text, offset):
    return text.count("\n", 0, offset) + 1


class Tree:
    def __init__(self, root):
        self.root = Path(root).resolve()
        self._anchors = {}
        self._numbers = {}

    def text(self, rel):
        try:
            return (self.root / rel).read_text(encoding="utf-8")
        except (UnicodeDecodeError, OSError):
            return None

    def anchors(self, rel):
        if rel not in self._anchors:
            self._anchors[rel] = anchors_of(self.text(rel) or "")
        return self._anchors[rel]

    def numbers(self, rel):
        """The section numbers of a page in NUMBERED."""
        if rel not in self._numbers:
            files = [self.root / rel]
            d = self.root / NUMBERED[rel]
            if d.is_dir():
                files += sorted(d.glob("*.md"))
            nums = set()
            for f in files:
                for h in headings(f.read_text(encoding="utf-8")):
                    m = SECTION_NUMBER.match(h + " ")
                    if m:
                        nums.add(m.group(1))
            self._numbers[rel] = nums
        return self._numbers[rel]

    def resolve(self, base_dir, path):
        """The target as a path relative to the root, or None outside it."""
        p = (self.root / base_dir / path).resolve()
        try:
            return p.relative_to(self.root).as_posix()
        except ValueError:
            return None

    def target_error(self, rel_target, anchor):
        """What is wrong with a link to rel_target#anchor, or None."""
        if rel_target is None:
            return "points outside the repository"
        p = self.root / rel_target
        if not p.exists():
            return "no such file"
        if anchor and p.is_file() and p.suffix == ".md":
            if anchor not in self.anchors(rel_target):
                return "no heading with this anchor in " + rel_target
        return None


def check_markdown(tree, rel, text):
    errors = []
    base = str(Path(rel).parent)
    if rel not in LINK_BASE_EXCEPT:
        base = LINK_BASE.get(base, base)
    plain = without_code(text)
    targets = [(m.start(), m.group(1)) for m in INLINE.finditer(plain)]
    for line_start in re.finditer(r"(?m)^", plain):
        m = REFDEF.match(plain, line_start.start())
        if m:
            targets.append((m.start(), m.group(1)))
    for offset, url in sorted(targets):
        if not url or SCHEME.match(url):
            continue
        path, _, anchor = url.partition("#")
        target = rel if not path else tree.resolve(base, path)
        why = tree.target_error(target, anchor)
        if why:
            errors.append(f"{rel}:{line_of(text, offset)}: {url}: {why}")
    return errors


def check_repo_paths(tree, rel, text):
    """Repository paths with an anchor in a file that is not Markdown."""
    errors = []
    for m in REPO_PATH.finditer(text):
        path, anchor = m.group(1), m.group(2)
        if "/" not in path and not (tree.root / path).exists():
            continue  # a file name only, such as `spawn.md#5`: no path to check
        why = tree.target_error(tree.resolve(".", path), anchor)
        if why:
            errors.append(f"{rel}:{line_of(text, m.start())}: {path}#{anchor}: {why}")
    return errors


def check_section_numbers(tree, rel, text):
    errors = []
    for m in SECTION_REF.finditer(text):
        page = next((p for p in NUMBERED if p == m.group(1) or p.endswith("/" + m.group(1))), None)
        if page is None or not (tree.root / page).is_file():
            continue
        for n in re.findall(NUM, m.group(2)):
            if n not in tree.numbers(page):
                errors.append(
                    f"{rel}:{line_of(text, m.start())}: {m.group(1)} {n}: no section {n} in {page}"
                )
    return errors


def check(root, files):
    """Every broken link in the files (paths relative to root)."""
    tree = Tree(root)
    errors = []
    for rel in files:
        if rel in SKIP or not (tree.root / rel).is_file() or (tree.root / rel).is_symlink():
            continue
        text = tree.text(rel)
        if text is None:
            continue
        if rel.endswith(".md"):
            errors += check_markdown(tree, rel, text)
        else:
            errors += check_repo_paths(tree, rel, text)
        errors += check_section_numbers(tree, rel, text)
    return errors


def main(argv):
    root = Path(__file__).resolve().parent.parent
    files = (
        argv[1:]
        or subprocess.run(
            ["git", "-C", str(root), "ls-files", "--cached", "--others", "--exclude-standard"],
            capture_output=True,
            text=True,
            check=True,
        ).stdout.splitlines()
    )
    errors = check(root, files)
    for e in errors:
        print(e)
    if errors:
        print(f"{len(errors)} broken links")
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
