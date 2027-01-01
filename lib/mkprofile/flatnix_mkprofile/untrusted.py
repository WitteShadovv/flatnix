# SPDX-License-Identifier: GPL-3.0-or-later
#
# File names and strings that come from a package. A name can hold every byte
# but "/" and NUL, a file every byte. Bytes that are not UTF-8 are lone
# surrogates in Python (surrogateescape), and JSON can spell more of them.

import io
import json
import os
import re

# Larger than any file that a desktop, systemd or a browser reads.
READ_MAX = 16 * 1024 * 1024


def printable(text):
    """`text` on one line: whatever is not printable is escaped."""
    return "".join(c if c.isprintable() else ascii(c)[1:-1] for c in text)


def shown(name):
    """A file name in a message, in quotes if it could pass for the text
    around it."""
    if not re.search(r'[\s()"\\]', name):
        return name
    return '"' + re.sub(r'(["\\])', r"\\\1", name) + '"'


def to_json(value):
    """`value` as a JSON text that every reader accepts: a lone surrogate is
    written as the six characters of its escape."""
    text = json.dumps(value, indent=2, ensure_ascii=False)
    return re.sub("[\ud800-\udfff]", lambda m: f"\\\\u{ord(m[0]):x}", text) + "\n"


def realpath(path):
    """os.path.realpath, or "" for a path that no file can have."""
    try:
        return os.path.realpath(path)
    except ValueError:  # a NUL or a lone surrogate
        return ""


def read_file(path, limit=READ_MAX):
    """The bytes of a file. OSError if it is not a regular file (a link can
    lead to /dev/zero) or larger than `limit`."""
    if os.path.getsize(path) > limit or not os.path.isfile(path):
        raise OSError(f"not a regular file of at most {limit} bytes")
    with open(path, "rb") as f:
        return f.read()


def read_text(path, newline=None):
    """The text of a file, as read_file. `newline`: as for open()."""
    data = io.BytesIO(read_file(path))
    return io.TextIOWrapper(
        data, encoding="utf-8", errors="surrogateescape", newline=newline
    ).read()


# a Nix attribute name that needs no quotes: an identifier that is not a
# keyword
NIX_IDENT_RE = re.compile(r"[A-Za-z_][A-Za-z0-9_'-]*")
NIX_KEYWORDS = frozenset(
    ("assert", "else", "if", "in", "inherit", "let", "or", "rec", "then", "with")
)


def nix_attr_name(key):
    """`key` as an attribute name in a Nix attribute path: bare when it is
    an identifier, else a string (`\\`, `"` and `${` escaped)."""
    if NIX_IDENT_RE.fullmatch(key) and key not in NIX_KEYWORDS:
        return key
    quoted = key.replace("\\", "\\\\").replace('"', '\\"').replace("${", "\\${")
    return f'"{quoted}"'
