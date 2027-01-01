# SPDX-License-Identifier: GPL-3.0-or-later
#
# Minimal GKeyFile-compatible reader/editor for .desktop and D-Bus .service
# files. It keeps comments, blank lines, key order and translations, so that
# rewriting a file changes only the keys we touch. Below it, the words of an
# Exec line: quoting, field codes and what an `env` in front does.

import os
import re

from .untrusted import read_text

# GKeyFile skips leading whitespace (g_ascii_isspace) before a group header
# and accepts only spaces and tabs after its "]".
_GROUP_RE = re.compile(r"^[ \t\r\n\x0c]*\[([^\[\]]+)\][ \t]*\Z")
# g_ascii_isspace (space, \t, \n, \f, \r; not \v): what GKeyFile strips
# around keys and before values. str.strip() would also strip \v, U+001C,
# U+00A0, U+2028 and others, which GLib keeps in the key or the value.
_WS = " \t\n\f\r"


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
        return cls(read_text(path))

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
        s = line.lstrip(_WS)
        if not s or s.startswith("#") or "=" not in s:
            return None, None
        k, v = s.split("=", 1)
        return k.rstrip(_WS), v.lstrip(_WS)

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
# Exec values: parsing and quoting


class ExecParseError(Exception):
    pass


def parse_exec(value):
    """Split an (already keyfile-unescaped) Exec value into argv exactly as
    g_shell_parse_argv does (GLib glib/gshell.c; the launcher's
    gshell::parse_argv is the same port): first into tokens (unquoted
    blanks and newlines separate them; quotes and backslashes are kept for
    the second step; a `#` at the start of the line or after a space or a
    newline starts a comment up to the end of the line, not after a tab),
    then each token unquoted like g_shell_unquote: single quotes are
    literal; inside double quotes a backslash only escapes $ ` " \\ and
    newline; outside quotes a backslash escapes any character and a
    backslash-newline is removed. ExecParseError where GLib fails: an
    unterminated quote, a trailing backslash, no words."""
    return [_unquote(t, value) for t in _tokenize(value)]


def _tokenize(line):
    """tokenize_command_line."""
    out = []
    cur = None  # None: no token yet (a quote or escape starts one)
    quote = ""
    quoted = False  # consecutive backslashes mod 2 (an escaped `"` inside `"..."`)
    i = 0
    n = len(line)
    while i < n:
        c = line[i]
        if quote == "\\":
            if c != "\n":
                cur = (cur or "") + "\\" + c
            quote = ""
        elif quote == "#":
            while i < n and line[i] != "\n":
                i += 1
            quote = ""
            if i >= n:
                break
        elif quote:
            if c == quote and not (quote == '"' and quoted):
                quote = ""
            cur = (cur or "") + c
        elif c == "\n":
            if cur is not None:
                out.append(cur)
            cur = None
        elif c in " \t":
            if cur:
                out.append(cur)
                cur = None
        elif c in "'\"":
            cur = (cur or "") + c
            quote = c
        elif c == "\\":
            quote = c
        elif c == "#":
            if i == 0 or line[i - 1] in " \n\0":
                quote = c
            else:
                cur = (cur or "") + c
        else:
            cur = (cur or "") + c
        quoted = (not quoted) if c == "\\" else False
        i += 1
    if cur is not None:
        out.append(cur)
    if quote == "\\":
        raise ExecParseError(f"Exec {line!r} ends just after a \\ character")
    if quote:
        # also a `#` as the very last character (GLib's comment state)
        raise ExecParseError(f"Exec {line!r} ends before the matching {quote}")
    if not out:
        raise ExecParseError("empty Exec")
    return out


def _unquote(t, line):
    """g_shell_unquote of one token."""
    out = []
    i = 0
    n = len(t)
    while i < n:
        c = t[i]
        if c == "\\":
            i += 1
            if i < n:
                if t[i] != "\n":
                    out.append(t[i])
                i += 1
        elif c == "'":
            j = t.find("'", i + 1)
            if j < 0:
                raise ExecParseError(f"unterminated ' quote in Exec {line!r}")
            out.append(t[i + 1 : j])
            i = j + 1
        elif c == '"':
            i += 1
            while True:
                if i >= n:
                    raise ExecParseError(f'unterminated " quote in Exec {line!r}')
                d = t[i]
                i += 1
                if d == '"':
                    break
                if d == "\\" and i < n and t[i] in '"\\`$\n':
                    out.append(t[i])
                    i += 1
                else:
                    out.append(d)
        else:
            out.append(c)
            i += 1
    return "".join(out)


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


def env_prog_index(argv):
    """Index of the program in an `env [OPTION]... [NAME=VALUE]... PROG ...`
    argv (0 if argv[0] is not env), or None if there is none or it cannot be
    determined statically (env -S)."""
    if not argv:
        return None
    if os.path.basename(argv[0]) != "env":
        return 0
    i = 1
    while i < len(argv):
        a = argv[i]
        if a == "--":
            i += 1
            break
        if a in ("-u", "--unset", "-C", "--chdir"):
            i += 2
            continue
        if (
            a in ("-S", "--split-string")
            or a.startswith("--split-string=")
            or (a.startswith("-S") and not a.startswith("--"))
        ):
            return None
        if a.startswith("-"):
            i += 1
            continue
        if "=" in a:
            i += 1
            continue
        break
    while i < len(argv) and "=" in argv[i] and not argv[i].startswith("/"):
        i += 1
    return i if i < len(argv) else None


def env_assignments(argv):
    """What an `env [OPTION]... [NAME=VALUE]... PROG` argv does for PROG:
    (it starts from an empty environment (`-i`), {name: value, or None for
    `-u NAME`}); (False, {}) when argv[0] is not env or the program cannot
    be determined (env_prog_index)."""
    end = env_prog_index(argv)
    if not end:
        return False, {}
    out = {}
    clear = False
    i = 1
    while i < end:
        a = argv[i]
        if a in ("-i", "--ignore-environment", "-"):
            clear = True
        if a in ("-u", "--unset") and i + 1 < end:
            out[argv[i + 1]] = None
            i += 2
            continue
        if a.startswith("--unset="):
            out[a[len("--unset=") :]] = None
        elif a in ("-C", "--chdir"):
            i += 2
            continue
        elif not a.startswith("-") and "=" in a:
            k, _sep, v = a.partition("=")
            out[k] = v
        i += 1
    return clear, out


def field_codes(arg):
    """The field code letters in one Exec argument ("%" for "%%"). Desktops
    expand a code anywhere in an argument, not only as a whole one."""
    out = []
    i = 0
    while i < len(arg) - 1:
        if arg[i] == "%":
            out.append(arg[i + 1])
            i += 2
        else:
            i += 1
    return out
