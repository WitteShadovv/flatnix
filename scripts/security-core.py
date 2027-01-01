#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
#
# The security-critical core (docs/security-core.md): the files that decide
# what a sandboxed app can reach, and their size.
#
#   scripts/security-core.py DOC            print every core file with its
#                                           lines of code, per area and in all
#   scripts/security-core.py --check DOC    also fail (exit 1) when the list
#                                           and the tree disagree
#   scripts/security-core.py --self-test    the line counters on small cases
#
# DOC is the Markdown page that holds the list (`just security-core` and
# `just hygiene` pass it). Its tables are read between marker comments:
#
#   <!-- security-core: core AREA -->      rows `| `path` | ... |` of one area
#   <!-- security-core: uncounted -->      rows of core files left out of the
#                                          sizes: generated data and keys
#   <!-- security-core: outside -->        rows of files under a watched root
#                                          that are not in the core
#                                          These two tables also have a line
#                                          `This table lists N files.`
#   <!-- security-core: sizes -->          rows `| AREA | about N |`, N in lines.
#                                          No file counts: every branch that
#                                          adds a file would change the same rows
#   <!-- security-core: end -->            closes any of them
#
# --check fails when:
#
# - a file under a watched root (ROOTS, see watched()), tracked or new, is
#   in neither the core nor the outside list, so a new file cannot join the code that
#   decides what an app reaches without a decision on whether it is core;
# - a listed file does not exist, or is listed twice;
# - the outside or the uncounted table does not have as many files as it
#   says. A file that moves there from a core table changes that number, and
#   new files are so rare there that it seldom conflicts in a merge;
# - the page's size of an area, or of the whole core, is off from the
#   measured one by more than TOLERANCE (and SLACK lines), so the numbers it
#   gives stay roughly true.
#
# Lines of code: lines that are not blank and not only a comment. Not
# counted: test files (TEST_FILE), `#[cfg(test)]` items in Rust, Python
# docstrings. String literals, option descriptions and data count as code.
# JSON data files count their non-blank lines.

import ast
import io
import re
import subprocess
import sys
import tokenize
from pathlib import Path

# The directories whose files must each be listed, as core or as outside
# the core. db/ holds the Flathub database, its scraper and its pinned key,
# which decide the Flathub layer of every app's grants.
ROOTS = ("launcher/src/", "lib/", "modules/", "seccomp/", "db/")
# Files under ROOTS that need no listing: documentation, dotfiles such as
# .gitignore, and licence texts. Every other file does, whatever its
# extension, so that a new data table cannot escape the list.
NOT_LISTED = re.compile(r"\.md\Z|(\A|/)\.[^/]*\Z|(\A|/)(COPYING|LICENSE)[^/]*\Z")
# Tests and test data, never counted: a `tests` or `fuzz` directory, and the
# launcher's test modules kept next to the code (`*_tests.rs`, `tests.rs`,
# `tests_*.rs`).
TEST_FILE = re.compile(r"(\A|/)(tests|fuzz)/|(\A|/)(tests|tests_[^/]*|[^/]*_tests)\.rs\Z")
TOLERANCE = 0.25
SLACK = 150

MARKER = re.compile(
    r"<!--\s*security-core:\s*(core|outside|uncounted|sizes|end)\b\s*([^>]*?)\s*-->"
)
ROW_PATH = re.compile(r"^\|\s*`([^`]+)`\s*\|")
TABLE_COUNT = re.compile(r"^This table lists (\d+) files\.\Z")
ROW_SIZE = re.compile(r"^\|\s*([^|]+?)\s*\|\s*about\s+([\d,]+)\s*\|")


def parse_doc(text):
    """(core, outside, sizes, uncounted, counts): core maps area -> [paths],
    outside and uncounted are lists of paths, sizes maps area (or "Total")
    -> lines, counts maps "outside" and "uncounted" -> the number of files
    the table says it lists. Raises ValueError on a malformed page."""
    core, outside, sizes, uncounted, counts = {}, [], {}, [], {}
    mode, area = None, None
    for n, line in enumerate(text.splitlines(), 1):
        m = MARKER.search(line)
        if m:
            kind, arg = m.group(1), m.group(2)
            if kind == "end":
                mode, area = None, None
            elif kind == "core":
                if not arg:
                    raise ValueError(f"line {n}: core marker without an area")
                mode, area = "core", arg
                core.setdefault(area, [])
            else:
                mode, area = kind, None
            continue
        if mode in ("core", "outside", "uncounted"):
            m = ROW_PATH.match(line)
            if m:
                lists = {"outside": outside, "uncounted": uncounted}
                (core[area] if mode == "core" else lists[mode]).append(m.group(1))
            m = TABLE_COUNT.match(line)
            if m and mode != "core":
                if mode in counts:
                    raise ValueError(f"line {n}: a second number of files for `{mode}`")
                counts[mode] = int(m.group(1))
        elif mode == "sizes":
            m = ROW_SIZE.match(line)
            if m:
                sizes[m.group(1).strip("* ")] = int(m.group(2).replace(",", ""))
    if mode is not None:
        raise ValueError(f"security-core marker `{mode}` without an `end`")
    if not core:
        raise ValueError("no `security-core: core AREA` table")
    return core, outside, sizes, uncounted, counts


# --- line counters -----------------------------------------------------------


def _string_lines(src, start, end):
    """The placeholder of a string literal from `start` to `end`: one `""`
    on each line it spans, so that its continuation lines count as code."""
    return "\n".join(['""'] * (src.count("\n", start, end) + 1))


def _rust_strip(src):
    """`src` with comments removed (newlines kept) and every string and char
    literal replaced by a placeholder, so that braces can be counted."""
    out = []
    i, n = 0, len(src)
    while i < n:
        c = src[i]
        if src.startswith("//", i):
            j = src.find("\n", i)
            i = n if j < 0 else j
        elif src.startswith("/*", i):
            depth, i = 1, i + 2
            while i < n and depth:
                if src.startswith("/*", i):
                    depth, i = depth + 1, i + 2
                elif src.startswith("*/", i):
                    depth, i = depth - 1, i + 2
                else:
                    if src[i] == "\n":
                        out.append("\n")
                    i += 1
        elif (
            c in "rb"
            and re.match(r'(br|r)#*"', src[i:])
            and (i == 0 or not (src[i - 1].isalnum() or src[i - 1] == "_"))
        ):
            m = re.match(r"(br|r)(#*)\"", src[i:])
            start = i + len(m.group(0))
            end = src.find('"' + m.group(2), start)
            end = n if end < 0 else end + 1 + len(m.group(2))
            out.append(_string_lines(src, i, end))
            i = end
        elif c == '"':
            j = i + 1
            while j < n and src[j] != '"':
                j += 2 if src[j] == "\\" else 1
            out.append(_string_lines(src, i, j))
            i = j + 1
        elif c == "'":
            m = re.match(r"'(\\u\{[0-9a-fA-F]+\}|\\x[0-9a-fA-F]{2}|\\.|[^\\'\n])'", src[i:])
            if m:
                out.append("' '")
                i += len(m.group(0))
            else:  # a lifetime or a label
                out.append(c)
                i += 1
        else:
            out.append(c)
            i += 1
    return "".join(out)


def count_rust(src):
    lines = _rust_strip(src).split("\n")
    count, i = 0, 0
    while i < len(lines):
        s = lines[i].strip()
        if s.startswith("#[cfg(test)]"):
            # the item it marks: further attributes, then up to its `;` or
            # through its balanced braces
            line = s[len("#[cfg(test)]") :]
            if not line.strip():
                i += 1
                while i < len(lines) and (
                    not lines[i].strip() or lines[i].strip().startswith("#[")
                ):
                    i += 1
                line = lines[i] if i < len(lines) else ""
            # `nest` counts ( and [ before the body, so that the `;` of
            # `[u8; 4]` in a signature does not end the item
            depth, nest, opened, done = 0, 0, False, False
            while True:
                for ch in line:
                    if ch == "{":
                        depth, opened = depth + 1, True
                    elif ch == "}":
                        depth -= 1
                        if depth == 0:
                            done = True
                            break
                    elif ch in "([" and not opened:
                        nest += 1
                    elif ch in ")]" and not opened:
                        nest -= 1
                    elif ch == ";" and not opened and nest == 0:
                        done = True
                        break
                i += 1
                if done or i >= len(lines):
                    break
                line = lines[i]
            continue
        if s:
            count += 1
        i += 1
    return count


def count_python(src):
    docstrings = set()
    for node in ast.walk(ast.parse(src)):
        if isinstance(node, (ast.Module, ast.ClassDef, ast.FunctionDef, ast.AsyncFunctionDef)):
            body = node.body
            if body and isinstance(body[0], ast.Expr) and isinstance(body[0].value, ast.Constant):
                if isinstance(body[0].value.value, str):
                    docstrings.update(range(body[0].lineno, body[0].end_lineno + 1))
    code = set()
    skip = (
        tokenize.COMMENT,
        tokenize.NL,
        tokenize.NEWLINE,
        tokenize.INDENT,
        tokenize.DEDENT,
        tokenize.ENDMARKER,
    )
    for tok in tokenize.generate_tokens(io.StringIO(src).readline):
        if tok.type in skip:
            continue
        for ln in range(tok.start[0], tok.end[0] + 1):
            if ln not in docstrings:
                code.add(ln)
    return len(code)


def count_hash(src):
    """Nix and shell: `#` comments (and Nix's `/* */`)."""
    count, block = 0, False
    for line in src.splitlines():
        s = line.strip()
        if block:
            if "*/" in s:
                block, s = False, s.split("*/", 1)[1].strip()
            else:
                continue
        if s.startswith("/*"):
            if "*/" not in s:
                block = True
                continue
            s = s.split("*/", 1)[1].strip()
        if s and not s.startswith("#"):
            count += 1
    return count


def count_c(src):
    count, block = 0, False
    for line in src.splitlines():
        s = line.strip()
        code = ""
        while s:
            if block:
                j = s.find("*/")
                if j < 0:
                    s = ""
                else:
                    block, s = False, s[j + 2 :]
            elif s.startswith("//"):
                s = ""
            elif "/*" in s:
                j = s.find("/*")
                code += s[:j]
                block, s = True, s[j + 2 :]
            else:
                code, s = code + s, ""
        if code.strip():
            count += 1
    return count


def count_lines(path, src):
    if path.endswith(".rs"):
        return count_rust(src)
    if path.endswith(".py"):
        return count_python(src)
    if path.endswith((".c", ".h")):
        return count_c(src)
    if path.endswith((".nix", ".sh")):
        return count_hash(src)
    return sum(1 for line in src.splitlines() if line.strip())


# --- the tree ------------------------------------------------------------------


def watched(path):
    """Whether `path` (relative to the repository) must be listed."""
    return path.startswith(ROOTS) and not TEST_FILE.search(path) and not NOT_LISTED.search(path)


def tree_files(root):
    out = subprocess.run(
        ["git", "ls-files", "--cached", "--others", "--exclude-standard", "--", *ROOTS],
        cwd=root,
        check=True,
        capture_output=True,
        text=True,
    ).stdout
    return sorted(f for f in out.splitlines() if watched(f) and (root / f).is_file())


def check(core, outside, sizes, measured, tree, uncounted, counts):
    """The problems, as lines; empty when the page and the tree agree."""
    errors = []
    listed = [p for paths in core.values() for p in paths] + uncounted + outside
    seen = set()
    for p in listed:
        if p in seen:
            errors.append(f"{p}: listed twice")
        seen.add(p)
    for p in sorted(seen - set(tree)):
        errors.append(f"{p}: listed, but no such file under {', '.join(ROOTS)} (or a test file)")
    for p in sorted(set(tree) - seen):
        errors.append(f"{p}: not listed: add it to a core table or to the outside table")
    for table, paths in (("outside", outside), ("uncounted", uncounted)):
        said = counts.get(table, 0)
        if said != len(paths):
            errors.append(
                f"{table}: says {said} files, the table lists {len(paths)}: if a core file moved"
                " there, check the reason, then correct `This table lists N files.`"
            )
    totals = {area: sum(measured.get(p, 0) for p in paths) for area, paths in core.items()}
    totals["Total"] = sum(totals.values())
    for area in list(core) + ["Total"]:
        if area not in sizes:
            errors.append(f"sizes: no row for `{area}`")
            continue
        lines, got = sizes[area], totals[area]
        if abs(lines - got) > max(TOLERANCE * got, SLACK):
            errors.append(
                f"sizes: `{area}` says about {lines} lines, measured {got}: update the page"
            )
    for area in sorted(set(sizes) - set(core) - {"Total"}):
        errors.append(f"sizes: `{area}` is no core area")
    return errors


def report(core, measured):
    total_files = total_lines = 0
    for area, paths in core.items():
        lines = sum(measured.get(p, 0) for p in paths)
        print(f"{area}: {len(paths)} files, {lines} lines of code")
        for p in paths:
            print(f"  {measured.get(p, 0):6d}  {p}")
        total_files += len(paths)
        total_lines += lines
    print(
        f"Total: {total_files} files, {total_lines} lines of code"
        " (no tests, comments or blank lines)"
    )


def main(argv):
    if argv == ["--self-test"]:
        return self_test()
    do_check = bool(argv) and argv[0] == "--check"
    args = argv[1:] if do_check else argv
    if len(args) != 1:
        print(__doc__ or "usage: security-core.py [--check] DOC | --self-test", file=sys.stderr)
        return 2
    root = Path(__file__).resolve().parent.parent
    doc = Path(args[0])
    try:
        core, outside, sizes, uncounted, counts = parse_doc(doc.read_text())
    except ValueError as e:
        print(f"{doc}: {e}", file=sys.stderr)
        return 1
    listed = {p for paths in core.values() for p in paths}
    measured = {
        p: count_lines(p, (root / p).read_text(errors="replace"))
        for p in listed
        if (root / p).is_file()
    }
    report(core, measured)
    if not do_check:
        return 0
    errors = check(core, outside, sizes, measured, tree_files(root), uncounted, counts)
    for e in errors:
        print(f"{doc}: {e}", file=sys.stderr)
    return 1 if errors else 0


def self_test():
    cases = [
        (
            count_rust,
            '// c\nfn a() {\n    let s = "}";\n}\n\n#[cfg(test)]\nmod t;\n'
            "#[cfg(test)]\nmod tests {\n    fn x() { '{'; }\n}\nfn b() {}\n",
            4,
        ),
        (count_rust, "/* a\n b */ fn a<'x>(v: &'x str) {}\nlet r = r#\"{\n\"#;\n", 3),
        (count_rust, '#[cfg(test)]\n#[path = "x.rs"]\nmod x;\nfn a() {}\n', 1),
        (
            count_python,
            '"""doc"""\n# c\n\nx = 1\n\n\ndef f():\n    """d\n    e"""\n    return "s"\n',
            3,
        ),
        (count_hash, "# c\n{\n  /* a\n  b */\n  x = 1; # c\n}\n", 3),
        (count_c, "/* a\n * b */\nint x; // c\n// d\nint y; /* e */\n", 2),
    ]
    bad = 0
    for fn, src, want in cases:
        got = fn(src)
        if got != want:
            print(f"self-test: {fn.__name__}({src!r}) = {got}, want {want}", file=sys.stderr)
            bad += 1
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
