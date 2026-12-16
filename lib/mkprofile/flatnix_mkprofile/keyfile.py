# SPDX-License-Identifier: GPL-3.0-or-later
#
# Minimal GKeyFile-compatible reader/editor for .desktop and D-Bus .service
# files. It keeps comments, blank lines, key order and translations, so that
# rewriting a file changes only the keys we touch.

import re

# GKeyFile skips leading whitespace (g_ascii_isspace) before a group header
# and accepts only spaces and tabs after its "]".
_GROUP_RE = re.compile(r"^[ \t\r\n\x0b\x0c]*\[([^\[\]]+)\][ \t]*$")


def unescape(value):
    """g_key_file_get_string value unescaping (\\s \\n \\t \\r \\\\)."""
    out = []
    i = 0
    while i < len(value):
        c = value[i]
        if c == "\\" and i + 1 < len(value):
            n = value[i + 1]
            out.append({"s": " ", "n": "\n", "t": "\t", "r": "\r", "\\": "\\"}.get(n, "\\" + n))
            i += 2
        else:
            out.append(c)
            i += 1
    return "".join(out)


def escape(value):
    """g_key_file_set_string escaping."""
    out = []
    for i, c in enumerate(value):
        if c == " " and i == 0:
            out.append("\\s")
        elif c == "\n":
            out.append("\\n")
        elif c == "\t":
            out.append("\\t")
        elif c == "\r":
            out.append("\\r")
        elif c == "\\":
            out.append("\\\\")
        else:
            out.append(c)
    return "".join(out)


def split_list(value):
    """g_key_file_get_string_list on an already unescaped-per-element value."""
    items = []
    cur = []
    i = 0
    while i < len(value):
        c = value[i]
        if c == "\\" and i + 1 < len(value):
            n = value[i + 1]
            cur.append(
                {"s": " ", "n": "\n", "t": "\t", "r": "\r", "\\": "\\", ";": ";"}.get(n, "\\" + n)
            )
            i += 2
            continue
        if c == ";":
            items.append("".join(cur))
            cur = []
        else:
            cur.append(c)
        i += 1
    if cur:
        items.append("".join(cur))
    return items


class KeyFile:
    def __init__(self, text):
        # groups: list of [name, lines]; header lines (before first group) kept
        self.header = []
        self.groups = []
        cur = None
        # GKeyFile's line breaks: "\n" and "\r\n" only (str.splitlines
        # would also split on U+2028, U+0085, ... inside a value)
        lines = text.split("\n")
        if lines and lines[-1] == "":
            lines.pop()
        for line in lines:
            if line.endswith("\r"):
                line = line[:-1]
            m = _GROUP_RE.match(line)
            if m:
                # A repeated group header continues the first group of that
                # name, as in GKeyFile (g_key_file_add_group reuses it; the
                # last value of a key wins). Keeping it as a second group
                # would let every reader here see only the first group's
                # Exec while GLib launches the second one's.
                cur = self._group(m.group(1))
                if cur is None:
                    cur = [m.group(1), []]
                    self.groups.append(cur)
            elif cur is None:
                self.header.append(line)
            else:
                cur[1].append(line)

    @classmethod
    def load(cls, path):
        with open(path, encoding="utf-8", errors="surrogateescape") as f:
            return cls(f.read())

    def group_names(self):
        return [g[0] for g in self.groups]

    def has_group(self, group):
        return any(g[0] == group for g in self.groups)

    def _group(self, group):
        for g in self.groups:
            if g[0] == group:
                return g
        return None

    @staticmethod
    def _split(line):
        s = line.lstrip()
        if not s or s.startswith("#") or "=" not in s:
            return None, None
        k, v = s.split("=", 1)
        return k.rstrip(), v.lstrip()

    def keys(self, group):
        g = self._group(group)
        if g is None:
            return []
        out = []
        for line in g[1]:
            k, _v = self._split(line)
            if k is not None:
                out.append(k)
        return out

    def get_raw(self, group, key):
        g = self._group(group)
        if g is None:
            return None
        val = None
        for line in g[1]:
            k, v = self._split(line)
            if k == key:
                val = v  # last one wins, like GKeyFile
        return val

    def get(self, group, key):
        v = self.get_raw(group, key)
        return None if v is None else unescape(v)

    def get_bool(self, group, key):
        v = self.get(group, key)
        return v is not None and v.strip() in ("true", "1")

    def get_list(self, group, key):
        v = self.get_raw(group, key)
        return [] if v is None else split_list(v)

    def set(self, group, key, value):
        self.set_raw(group, key, escape(value))

    def set_raw(self, group, key, raw):
        g = self._group(group)
        if g is None:
            prev = self.groups[-1][1] if self.groups else self.header
            if prev and prev[-1].strip() != "":
                prev.append("")
            g = [group, []]
            self.groups.append(g)
        newline = f"{key}={raw}"
        idx = None
        for i, line in enumerate(g[1]):
            k, _v = self._split(line)
            if k == key:
                if idx is None:
                    g[1][i] = newline
                    idx = i
                else:
                    g[1][i] = None
        g[1] = [ln for ln in g[1] if ln is not None]
        if idx is None:
            # insert after the last non-blank line of the group
            pos = len(g[1])
            while pos > 0 and g[1][pos - 1].strip() == "":
                pos -= 1
            g[1].insert(pos, newline)

    def remove(self, group, key):
        """Remove key and its translations (key[...])."""
        g = self._group(group)
        if g is None:
            return
        keep = []
        for line in g[1]:
            k, _v = self._split(line)
            if k is not None and (k == key or (k.startswith(key + "[") and k.endswith("]"))):
                continue
            keep.append(line)
        g[1] = keep

    def remove_group(self, group):
        self.groups = [g for g in self.groups if g[0] != group]

    def to_text(self):
        out = list(self.header)
        for name, lines in self.groups:
            out.append(f"[{name}]")
            out.extend(lines)
        return "\n".join(out).rstrip("\n") + "\n"


# ---------------------------------------------------------------------------
# Exec= parsing and quoting


class ExecParseError(Exception):
    pass


def parse_exec(value):
    """Split an (already keyfile-unescaped) Exec value into argv with the
    g_shell_parse_argv rules the Desktop Entry spec relies on: single quotes
    are literal; inside double quotes a backslash only escapes $ ` " \\ and
    newline; outside quotes a backslash escapes any character."""
    argv = []
    cur = []
    in_word = False
    i = 0
    n = len(value)
    while i < n:
        c = value[i]
        if c in " \t\n":
            if in_word:
                argv.append("".join(cur))
                cur = []
                in_word = False
            i += 1
        elif c == "'":
            j = value.find("'", i + 1)
            if j < 0:
                raise ExecParseError(f"unterminated single quote in Exec {value!r}")
            cur.append(value[i + 1 : j])
            in_word = True
            i = j + 1
        elif c == '"':
            i += 1
            while True:
                if i >= n:
                    raise ExecParseError(f"unterminated double quote in Exec {value!r}")
                d = value[i]
                if d == '"':
                    i += 1
                    break
                if d == "\\" and i + 1 < n and value[i + 1] in '$`"\\\n':
                    if value[i + 1] != "\n":
                        cur.append(value[i + 1])
                    i += 2
                    continue
                cur.append(d)
                i += 1
            in_word = True
        elif c == "\\":
            if i + 1 < n:
                if value[i + 1] != "\n":
                    cur.append(value[i + 1])
                i += 2
            else:
                cur.append(c)
                i += 1
            in_word = True
        elif c == "#" and not in_word:
            break  # comment to end of line (g_shell_parse_argv)
        else:
            cur.append(c)
            in_word = True
            i += 1
    if in_word:
        argv.append("".join(cur))
    if not argv:
        raise ExecParseError("empty Exec")
    return argv


_RESERVED = set(" \t\n\"'\\><~|&;$*?#()`")


def quote_exec_arg(arg):
    """Desktop Entry spec quoting: arguments with reserved characters are
    double-quoted, escaping ", `, $ and \\ with a backslash."""
    if arg == "":
        return '""'
    if not any(c in _RESERVED for c in arg):
        return arg
    out = ['"']
    for c in arg:
        if c in '"`$\\':
            out.append("\\")
        out.append(c)
    out.append('"')
    return "".join(out)


def join_exec(argv):
    return " ".join(quote_exec_arg(a) for a in argv)


_SHELL_SAFE = re.compile(r"^[A-Za-z0-9_@%+=:,./-]+$")


def quote_shell(arg):
    """Single-quote style (D-Bus service Exec, systemd)."""
    if arg and _SHELL_SAFE.match(arg):
        return arg
    return "'" + arg.replace("'", "'\\''") + "'"
