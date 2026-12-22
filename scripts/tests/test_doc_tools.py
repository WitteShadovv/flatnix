#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Unit tests for scripts/check-md-links.py, scripts/changelog.py and the
split-document rule of scripts/check-doc-citations.py.

  python3 -I -B scripts/tests/test_doc_tools.py

Each test builds a small tree in a temporary directory; nothing reads the
repository's own files.
"""

import importlib.util
import os
import tempfile
import textwrap
import unittest
from pathlib import Path

HERE = os.path.dirname(os.path.abspath(__file__))


def load(name, filename):
    spec = importlib.util.spec_from_file_location(name, os.path.join(HERE, "..", filename))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


links = load("check_md_links", "check-md-links.py")
changelog = load("changelog", "changelog.py")
citations = load("check_doc_citations", "check-doc-citations.py")


class Tree(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.root = Path(self._tmp.name)

    def tearDown(self):
        self._tmp.cleanup()

    def put(self, rel, text):
        p = self.root / rel
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(textwrap.dedent(text))
        return p

    def files(self):
        return sorted(str(p.relative_to(self.root)) for p in self.root.rglob("*") if p.is_file())


class Slug(unittest.TestCase):
    def test_github_slugs(self):
        cases = {
            "1. Kernel surface": "1-kernel-surface",
            "1.1 `apps.<name>.allowUserNamespaces`": "11-appsnameallowusernamespaces",
            "4.2 Flathub's broad grants and `warnBroadGrants`": (
                "42-flathubs-broad-grants-and-warnbroadgrants"
            ),
            "1.5 io_uring: `hardening.ioUring`": "15-io_uring-hardeningiouring",
            "3.3 Spawn access: `none` by default, `all` for relaunches (Steam)": (
                "33-spawn-access-none-by-default-all-for-relaunches-steam"
            ),
            "See [the guide](x.md)": "see-the-guide",
        }
        for heading, want in cases.items():
            self.assertEqual(links.slug(heading), want, heading)

    def test_duplicate_headings_get_a_suffix(self):
        a = links.anchors_of("# A\n\n## Notes\n\n## Notes\n\n## Notes\n")
        self.assertEqual({"a", "notes", "notes-1", "notes-2"}, a)

    def test_html_ids_and_headings_in_fences(self):
        a = links.anchors_of('<a id="here"></a>\n\n```\n# not a heading\n```\n# Real\n')
        self.assertEqual({"here", "real"}, a)


class MarkdownLinks(Tree):
    def check(self):
        return links.check(self.root, self.files())

    def test_good_links_pass(self):
        self.put("README.md", "# Top\n\nSee [b](docs/b.md#part-two), [top](#top), [dir](docs/).\n")
        self.put("docs/b.md", "# B\n\n## Part two\n\nBack to [the readme](../README.md#top).\n")
        self.assertEqual([], self.check())

    def test_missing_file(self):
        self.put("README.md", "See [b](docs/gone.md).\n")
        errors = self.check()
        self.assertEqual(1, len(errors), errors)
        self.assertIn("README.md:1", errors[0])
        self.assertIn("docs/gone.md", errors[0])

    def test_missing_anchor_in_other_file(self):
        self.put("README.md", "See [b](docs/b.md#part-three).\n")
        self.put("docs/b.md", "# B\n\n## Part two\n")
        errors = self.check()
        self.assertEqual(1, len(errors), errors)
        self.assertIn("#part-three", errors[0])

    def test_missing_anchor_in_own_file(self):
        self.put("a.md", "# A\n\ntext\n\nsee [x](#b)\n")
        errors = self.check()
        self.assertEqual(1, len(errors), errors)
        self.assertIn("a.md:5", errors[0])

    def test_link_out_of_the_tree(self):
        self.put("a.md", "[x](../../etc/passwd)\n")
        self.assertEqual(1, len(self.check()))

    def test_code_and_urls_are_not_checked(self):
        self.put(
            "a.md",
            "`[x](nothing.md)` and [web](https://example.org/a.md#b),"
            " [mail](mailto:a@example.org)\n\n```\n[x](nothing.md)\n```\n",
        )
        self.assertEqual([], self.check())

    def test_reference_definitions_and_titles(self):
        self.put("a.md", '# A\n\n[x][r] [y](b.md "title")\n\n[r]: b.md#nope\n')
        self.put("b.md", "# B\n")
        errors = self.check()
        self.assertEqual(1, len(errors), errors)
        self.assertIn("#nope", errors[0])

    def test_changelog_fragments_link_from_the_top(self):
        self.put("docs/b.md", "# B\n")
        self.put("changelog.d/x.fixed.md", "- see [b](docs/b.md#b), [c](docs/c.md)\n")
        self.put("changelog.d/README.md", "[b](../docs/b.md#b)\n")
        errors = self.check()
        self.assertEqual(1, len(errors), errors)
        self.assertIn("changelog.d/x.fixed.md:1: docs/c.md", errors[0])

    def test_link_split_over_lines(self):
        self.put("a.md", "# A\n\nsee [the\nother](b.md#gone)\n")
        self.put("b.md", "# B\n")
        self.assertEqual(1, len(self.check()))


class RepoPaths(Tree):
    """docs/<file>.md#<anchor> in code, comments and messages."""

    def test_anchor_in_code(self):
        self.put("docs/t.md", "# T\n\n## 3.3 Spawn access\n")
        self.put("tests/x.py", 'A = "docs/t.md#33-spawn-access"\nB = "docs/t.md#44-gone"\n')
        errors = links.check(self.root, self.files())
        self.assertEqual(1, len(errors), errors)
        self.assertIn("tests/x.py:2", errors[0])

    def test_missing_file_in_code(self):
        self.put("lib/x.nix", "# see docs/gone.md#a\n")
        self.assertEqual(1, len(links.check(self.root, self.files())))


def put_split_document(tree):
    """docs/security-tradeoffs.md with its sections in files of their own."""
    tree.put("docs/security-tradeoffs.md", "# Security trade-offs\n\n## At a glance\n")
    tree.put("docs/security-tradeoffs/01-kernel.md", "# 1. Kernel\n\n## 1.5 io_uring\n")
    tree.put("docs/security-tradeoffs/02-display.md", "# 2. Display\n\n## 2.2 X11 over TCP\n")


class SectionNumbers(Tree):
    """`security-tradeoffs.md 1.5` names a section by its number."""

    def setUp(self):
        super().setUp()
        put_split_document(self)

    def check(self):
        return links.check(self.root, self.files())

    def test_existing_numbers(self):
        self.put(
            "launcher/src/a.rs",
            "// docs/security-tradeoffs.md 1.5\n"
            "/// (see docs/security-tradeoffs.md\n"
            "/// 2.2): wrapped\n"
            '"see `docs/security-tradeoffs.md` 1, 2.2 and 1.5."\n',
        )
        self.assertEqual([], self.check())

    def test_missing_number(self):
        self.put("modules/a.nix", "  # (security-tradeoffs.md 1.5, 4.8)\n")
        errors = self.check()
        self.assertEqual(1, len(errors), errors)
        self.assertIn("modules/a.nix:1", errors[0])
        self.assertIn("4.8", errors[0])

    def test_missing_number_after_a_line_break(self):
        self.put("tests/a.py", "    # docs/security-tradeoffs.md\n    # 9.1: gone\n")
        errors = self.check()
        self.assertEqual(1, len(errors), errors)
        self.assertIn("9.1", errors[0])


class SplitCitations(Tree):
    """scripts/check-doc-citations.py reads a split document's section files."""

    # The fixtures name the page through DOC, so that `just hygiene`, which
    # runs the citation check over this file too, does not take them for
    # citations of the repository's own page.
    DOC = "docs/security-tradeoffs" + ".md"

    def setUp(self):
        super().setUp()
        put_split_document(self)

    def cite(self, rel, *lines):
        self.put(rel, "".join(line.format(doc=self.DOC) + "\n" for line in lines))
        return citations.check([rel], self.root)

    def test_numbers_and_titles_in_section_files(self):
        errors = self.cite(
            "launcher/src/a.rs",
            "// {doc} 1.5, 2.2",
            '// "X11 over TCP" in {doc}',
            '// "At a glance" in {doc}',
        )
        self.assertEqual([], errors)

    def test_missing_number_and_title(self):
        errors = self.cite("modules/a.nix", "  # {doc} 4.8", '  # "Wayland" in {doc}')
        self.assertEqual(2, len(errors), errors)
        self.assertIn("4.8", errors[0])
        self.assertIn("Wayland", errors[1])


class Fragments(Tree):
    def test_good_names(self):
        for name in [
            "allow-userns.added.md",
            "123.fixed.md",
            "fix-tray-escape.security.md",
            "a.changed.md",
            "x2.deprecated.md",
            "y.removed.md",
        ]:
            self.put("changelog.d/" + name, "- An entry.\n")
        self.put("changelog.d/README.md", "# Fragments\n")
        self.assertEqual([], changelog.check(self.root))

    def test_bad_names(self):
        for name in [
            "allow-userns.add.md",
            "Fix_Tray.fixed.md",
            "no-type.md",
            "x.fixed.txt",
            ".hidden.fixed.md",
            "two..fixed.md",
        ]:
            self.put("changelog.d/" + name, "- An entry.\n")
        errors = changelog.check(self.root)
        self.assertEqual(6, len(errors), errors)

    def test_bad_contents(self):
        self.put("changelog.d/empty.added.md", "\n")
        self.put("changelog.d/prose.added.md", "Some prose.\n")
        self.put("changelog.d/heading.added.md", "### Added\n\n- x\n")
        self.put("changelog.d/sub-only.added.md", "#### Steam\n")
        errors = changelog.check(self.root)
        self.assertEqual(4, len(errors), errors)

    def test_subsection_then_list(self):
        self.put("changelog.d/steam.added.md", "#### Steam\n\n- An entry\n  that wraps.\n")
        self.assertEqual([], changelog.check(self.root))


CHANGELOG = """\
# Changelog

Intro.

## [Unreleased]

The first release.

### Added

#### Sandboxing

- sandboxing one.

#### Tooling

- tooling one.

### Security

Hardening:

- security one.

## [0.1.0] - 2026-01-01

### Added

- old.
"""


class Assemble(Tree):
    def setUp(self):
        super().setUp()
        self.put("CHANGELOG.md", CHANGELOG)

    def assemble(self, **kw):
        changelog.assemble(self.root, **kw)
        return (self.root / "CHANGELOG.md").read_text()

    def test_fragments_are_folded_in_and_removed(self):
        self.put("changelog.d/README.md", "# Fragments\n")
        self.put("changelog.d/b-fix.security.md", "- security two.\n")
        self.put("changelog.d/a-fix.security.md", "- security a.\n")
        self.put("changelog.d/steam.added.md", "#### Steam\n\n- steam one\n  wrapped.\n")
        self.put("changelog.d/tool.added.md", "#### Tooling\n\n- tooling two.\n")
        self.put("changelog.d/plain.added.md", "- plain added.\n")
        self.put("changelog.d/gone.removed.md", "- removed one.\n")
        self.put("changelog.d/fix.fixed.md", "- fixed one.\n")
        out = self.assemble()
        want = """\
# Changelog

Intro.

## [Unreleased]

The first release.

### Added

- plain added.

#### Sandboxing

- sandboxing one.

#### Tooling

- tooling one.
- tooling two.

#### Steam

- steam one
  wrapped.

### Removed

- removed one.

### Fixed

- fixed one.

### Security

Hardening:

- security one.
- security a.
- security two.

## [0.1.0] - 2026-01-01

### Added

- old.
"""
        self.assertEqual(want, out)
        self.assertEqual(["CHANGELOG.md", "changelog.d/README.md"], self.files())

    def test_dry_run_changes_nothing(self):
        self.put("changelog.d/x.fixed.md", "- fixed.\n")
        text = changelog.assemble(self.root, dry_run=True)
        self.assertIn("### Fixed\n\n- fixed.\n", text)
        self.assertEqual(CHANGELOG, (self.root / "CHANGELOG.md").read_text())
        self.assertIn("changelog.d/x.fixed.md", self.files())

    def test_bad_fragment_stops_everything(self):
        self.put("changelog.d/x.fixed.md", "- fixed.\n")
        self.put("changelog.d/y.bogus.md", "- bogus.\n")
        with self.assertRaises(SystemExit):
            changelog.assemble(self.root)
        self.assertEqual(CHANGELOG, (self.root / "CHANGELOG.md").read_text())
        self.assertIn("changelog.d/x.fixed.md", self.files())

    def test_no_unreleased_section(self):
        self.put("CHANGELOG.md", "# Changelog\n\n## [0.1.0]\n\n- old.\n")
        self.put("changelog.d/x.fixed.md", "- fixed.\n")
        with self.assertRaises(SystemExit):
            changelog.assemble(self.root)

    def test_no_fragments_is_a_no_op(self):
        self.assertEqual(CHANGELOG, self.assemble())


class Notes(Tree):
    def test_section_with_absolute_links(self):
        self.put(
            "CHANGELOG.md",
            """\
            # Changelog

            ## [Unreleased]

            - next.

            ## [0.2.0] - 2027-01-01

            ### Added

            - See [docs/a.md](docs/a.md#x), [the guide](./docs/b.md),
              [Steam](#steam), ![shot](docs/media/s.png),
              [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
              [mail](mailto:x@example.org) and `[code](docs/c.md)`.
            - [ref][r]

            [r]: CONTRIBUTING.md#changelog

            ## [0.1.0] - 2026-01-01

            - old [docs/a.md](docs/a.md).
            """,
        )
        base = "https://github.com/WitteShadovv/flatnix/blob/v0.2.0/"
        want = f"""\
### Added

- See [docs/a.md]({base}docs/a.md#x), [the guide]({base}docs/b.md),
  [Steam]({base}CHANGELOG.md#steam), ![shot]({base}docs/media/s.png),
  [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
  [mail](mailto:x@example.org) and `[code](docs/c.md)`.
- [ref][r]

[r]: {base}CONTRIBUTING.md#changelog
"""
        self.assertEqual(want, changelog.notes(self.root, "0.2.0"))
        self.assertEqual(
            "- old [docs/a.md](https://github.com/WitteShadovv/flatnix/blob/v0.1.0/docs/a.md).\n",
            changelog.notes(self.root, "0.1.0"),
        )

    def test_link_left_relative_fails(self):
        # link forms the rewrite does not handle must stop the notes, not
        # ship as dead relative links on the release page
        for item in [
            '[a](docs/a.md "title")',
            "[a](<docs/x y.md>)",
            "[a](docs/a_(b).md)",
            "a stray ` backtick, then\n  [a](docs/a.md) and `code`",
        ]:
            with self.subTest(item=item):
                self.put("CHANGELOG.md", f"# Changelog\n\n## [0.2.0]\n\n- {item}\n")
                with self.assertRaises(SystemExit):
                    changelog.notes(self.root, "0.2.0")

    def test_missing_or_empty_section(self):
        self.put("CHANGELOG.md", "# Changelog\n\n## [0.2.0] - 2027-01-01\n\n## [0.1.0]\n\n- old.\n")
        with self.assertRaises(SystemExit):
            changelog.notes(self.root, "0.3.0")
        with self.assertRaises(SystemExit):
            changelog.notes(self.root, "0.2.0")
        # a prefix of another version is not that version
        with self.assertRaises(SystemExit):
            changelog.notes(self.root, "0.1")


if __name__ == "__main__":
    unittest.main()
