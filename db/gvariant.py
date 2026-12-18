# SPDX-License-Identifier: GPL-3.0-or-later
"""Minimal, read-only GVariant deserializer (python3 stdlib only).

Implements the GVariant serialization format as specified in
https://people.gnome.org/~desrt/gvariant-serialisation.pdf and implemented
by GLib's gvariant-serialiser.c.  Only what is needed to read OSTree
summary / summary.idx / subsummary files and OSTree commit / dirtree /
file headers is required, but the decoder is generic for all basic types,
arrays, maybes, tuples, dict entries and variants.

Decoding is lazy-free and returns plain Python values:
    b -> bool, y/n/q/i/u/x/t/h -> int, d -> float, s/o/g -> str,
    ay -> bytes, a{..} -> dict, a.. -> list, (..) -> tuple, m. -> value|None,
    v -> (typestring, value)

Byte order defaults to little-endian (Flathub's repo is little-endian);
pass big_endian=True for byteswapped data.
"""

import struct

__all__ = ["parse_type", "decode", "GVariantError"]


class GVariantError(ValueError):
    pass


_FIXED_BASIC = {
    "b": (1, 1, "?"),
    "y": (1, 1, "B"),
    "n": (2, 2, "h"),
    "q": (2, 2, "H"),
    "i": (4, 4, "i"),
    "u": (4, 4, "I"),
    "h": (4, 4, "i"),
    "x": (8, 8, "q"),
    "t": (8, 8, "Q"),
    "d": (8, 8, "d"),
}


class _T:
    """Parsed type node. kind is one of the basic chars, 's' (string-like),
    'v', 'a', 'm', '(' (tuple) or '{' (dict entry)."""

    __slots__ = ("kind", "children", "align", "fixed", "sig")

    def __init__(self, kind, children, align, fixed, sig):
        self.kind = kind
        self.children = children
        self.align = align
        self.fixed = fixed  # fixed size in bytes or None for variable size
        self.sig = sig

    def __repr__(self):
        return f"<GVariantType {self.sig}>"


def _round_up(n, a):
    return (n + a - 1) & ~(a - 1) if a > 1 else n


def _parse(sig, i):
    c = sig[i]
    if c in _FIXED_BASIC:
        size, align, _ = _FIXED_BASIC[c]
        return _T(c, (), align, size, c), i + 1
    if c in "sog":
        return _T("s", (), 1, None, c), i + 1
    if c == "v":
        return _T("v", (), 8, None, c), i + 1
    if c in "am":
        child, j = _parse(sig, i + 1)
        return _T(c, (child,), child.align, None, sig[i:j]), j
    if c in "({":
        close = ")" if c == "(" else "}"
        j = i + 1
        children = []
        while sig[j] != close:
            child, j = _parse(sig, j)
            children.append(child)
        j += 1
        align = max([ch.align for ch in children] or [1])
        fixed = None
        if all(ch.fixed is not None for ch in children):
            off = 0
            for ch in children:
                off = _round_up(off, ch.align) + ch.fixed
            fixed = _round_up(off, align) if children else 1
        return _T(c, tuple(children), align, fixed, sig[i:j]), j
    raise GVariantError(f"unsupported type char {c!r} in {sig!r}")


_type_cache = {}


def parse_type(sig):
    t = _type_cache.get(sig)
    if t is None:
        t, end = _parse(sig, 0)
        if end != len(sig):
            raise GVariantError(f"trailing characters in type {sig!r}")
        _type_cache[sig] = t
    return t


def _offset_size(n):
    if n == 0:
        return 0
    if n <= 0xFF:
        return 1
    if n <= 0xFFFF:
        return 2
    if n <= 0xFFFFFFFF:
        return 4
    return 8


def _read_off(buf, pos, osz, bo):
    return int.from_bytes(buf[pos : pos + osz], "big" if bo == ">" else "little")


def _bad(t, what):
    raise GVariantError(f"malformed {t.sig}: {what}")


def _decode(t, buf, start, end, bo):
    """Decode value of type t stored in buf[start:end].

    The decoder is *strict*: wherever GLib would silently substitute a default
    value for non-normal data (bad framing offsets, wrong-sized fixed data,
    offsets pointing outside the container) this raises GVariantError, so a
    corrupt file can never be mistaken for a valid one.  Callers only ever
    pass in-bounds (start, end); every child range is checked before descent.
    """
    k = t.kind
    n = end - start
    if n < 0:
        _bad(t, "negative size")
    if k in _FIXED_BASIC:
        if n != t.fixed:
            _bad(t, f"fixed-size value has {n:d} bytes, expected {t.fixed:d}")
        return struct.unpack_from(bo + _FIXED_BASIC[k][2], buf, start)[0]
    if k == "s":
        if n == 0 or buf[end - 1] != 0:
            _bad(t, "string not NUL-terminated")
        raw = bytes(buf[start : end - 1])
        if b"\0" in raw:
            _bad(t, "NUL inside the string")
        try:
            return raw.decode("utf-8")
        except UnicodeDecodeError:
            _bad(t, "string is not UTF-8")
    if k == "v":
        # value bytes, NUL, type string
        idx = bytes(buf[start:end]).rfind(b"\0")
        if idx < 0:
            _bad(t, "variant without type separator")
        sig = bytes(buf[start + idx + 1 : end]).decode("ascii", "replace")
        try:
            vt = parse_type(sig)
        except (GVariantError, IndexError):
            _bad(t, f"invalid variant type {sig!r}")
        return (sig, _decode(vt, buf, start, start + idx, bo))
    if k == "m":
        child = t.children[0]
        if n == 0:
            return None
        if child.fixed is not None:
            return _decode(child, buf, start, end, bo)
        if buf[end - 1] != 0:
            _bad(t, "maybe without trailing NUL")
        return _decode(child, buf, start, end - 1, bo)
    if k == "a":
        child = t.children[0]
        out = []
        if n == 0:
            pass
        elif child.fixed is not None:
            if n % child.fixed:
                _bad(t, f"array size {n:d} not a multiple of element size {child.fixed:d}")
            if child.kind == "y":
                return bytes(buf[start:end])
            sz = child.fixed
            for p in range(start, end, sz):
                out.append(_decode(child, buf, p, p + sz, bo))
        else:
            osz = _offset_size(n)
            last = _read_off(buf, end - osz, osz, bo)
            if last > n - osz or (n - last) % osz:
                _bad(t, "bad array framing")
            count = (n - last) // osz
            prev = 0
            for i in range(count):
                e = _read_off(buf, start + last + i * osz, osz, bo)
                s = _round_up(prev, child.align)
                if not (s <= e <= last):
                    _bad(t, f"array element {i:d} offset out of range")
                out.append(_decode(child, buf, start + s, start + e, bo))
                prev = e
        if child.kind == "{":
            return dict(out)
        if child.kind == "y":
            return bytes(out)
        return out
    if k in "({":
        children = t.children
        if not children:
            if n != 1:
                _bad(t, "unit must be 1 byte")
            return ()
        if t.fixed is not None and n != t.fixed:
            _bad(t, f"fixed-size container has {n:d} bytes, expected {t.fixed:d}")
        osz = _offset_size(n)
        limit = n  # end of the data region (framing offsets live after it)
        pos = 0
        vals = []
        last_i = len(children) - 1
        for i, ch in enumerate(children):
            pos = _round_up(pos, ch.align)
            if ch.fixed is not None:
                s, e = pos, pos + ch.fixed
            elif i == last_i:
                s, e = pos, limit
            else:
                limit -= osz
                if limit < pos:
                    _bad(t, "framing offsets overlap data")
                e = _read_off(buf, start + limit, osz, bo)
                s = pos
            if not (s <= e <= limit):
                _bad(t, f"member {i:d} out of range")
            vals.append(_decode(ch, buf, start + s, start + e, bo))
            pos = e
        return tuple(vals)
    raise GVariantError(f"cannot decode {t.sig!r}")


def decode(sig, data, big_endian=False):
    """Decode serialized GVariant `data` (bytes) of type signature `sig`."""
    mv = memoryview(data)
    try:
        return _decode(parse_type(sig), mv, 0, len(mv), ">" if big_endian else "<")
    except GVariantError:
        raise
    except (IndexError, struct.error, UnicodeDecodeError, ValueError, RecursionError) as e:
        raise GVariantError(f"malformed {sig} data: {type(e).__name__}: {e}") from e
