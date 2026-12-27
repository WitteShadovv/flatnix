// SPDX-License-Identifier: GPL-3.0-or-later
//
//! GVariant for the dconf reader (dconf.rs): type strings, the serialised
//! form of a value in normal form, and the text `g_variant_print` writes.
//! A port of GLib's `gvarianttype.c`, `gvariant-serialiser.c` and
//! `g_variant_print_string` (`gvariant.c`).
//!
//! The reader accepts data in normal form only, the one form GLib's
//! serialiser writes for a value and the form dconf stores. Data in any
//! other form (padding that is not zero, a boolean byte other than 0 and 1,
//! framing offsets that are not minimal, ...) is refused instead of being
//! read with GLib's substitutions: the caller then skips the value. The
//! check decodes the data and serialises the value again; the two must be
//! the same bytes.

use std::fmt::Write as _;

/// `G_VARIANT_MAX_RECURSION_DEPTH`: the deepest nesting of containers a
/// value may have, counted through variants too.
pub const MAX_DEPTH: usize = 128;

/// A definite GVariant type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Type {
    /// `b y n q i u x t h d s o g`
    Basic(u8),
    /// `v`
    Variant,
    /// `m<T>`
    Maybe(Box<Type>),
    /// `a<T>`
    Array(Box<Type>),
    /// `(...)`
    Tuple(Vec<Type>),
    /// `{KV}`
    DictEntry(Box<Type>, Box<Type>),
}

/// A value of a [`Type`]. Doubles keep their bits (a NaN's payload
/// survives the round trip).
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Bool(bool),
    Byte(u8),
    Int16(i16),
    Uint16(u16),
    Int32(i32),
    Uint32(u32),
    Handle(i32),
    Int64(i64),
    Uint64(u64),
    Double(u64),
    Str(String),
    ObjectPath(String),
    Signature(String),
    Variant(Type, Box<Value>),
    Maybe(Option<Box<Value>>),
    Array(Vec<Value>),
    Tuple(Vec<Value>),
    DictEntry(Box<Value>, Box<Value>),
}

impl Type {
    /// One complete definite type at the start of `s`, and the bytes it
    /// takes (`g_variant_type_string_scan`, which also limits the nesting
    /// to [`MAX_DEPTH`]). Indefinite types (`r`, `*`, `?`) are refused.
    pub fn scan(s: &[u8]) -> Option<(Type, usize)> {
        let mut pos = 0;
        let t = scan_internal(s, &mut pos, MAX_DEPTH)?;
        Some((t, pos))
    }

    /// A string that is exactly one complete definite type.
    pub fn parse(s: &str) -> Option<Type> {
        match Type::scan(s.as_bytes()) {
            Some((t, n)) if n == s.len() => Some(t),
            _ => None,
        }
    }

    /// The type string.
    pub fn type_string(&self) -> String {
        let mut s = String::new();
        self.write_string(&mut s);
        s
    }

    fn write_string(&self, s: &mut String) {
        match self {
            Type::Basic(c) => s.push(*c as char),
            Type::Variant => s.push('v'),
            Type::Maybe(t) => {
                s.push('m');
                t.write_string(s);
            }
            Type::Array(t) => {
                s.push('a');
                t.write_string(s);
            }
            Type::Tuple(m) => {
                s.push('(');
                for t in m {
                    t.write_string(s);
                }
                s.push(')');
            }
            Type::DictEntry(k, v) => {
                s.push('{');
                k.write_string(s);
                v.write_string(s);
                s.push('}');
            }
        }
    }

    /// `g_variant_type_string_get_depth_`: 1 for a basic type, one more
    /// than the deepest member for a container; the key of a dictionary
    /// entry and an empty tuple count 0.
    pub fn depth(&self) -> usize {
        match self {
            Type::Basic(_) | Type::Variant => 1,
            Type::Maybe(t) | Type::Array(t) => t.depth() + 1,
            Type::Tuple(m) => m.iter().map(|t| t.depth() + 1).max().unwrap_or(0),
            Type::DictEntry(_, v) => v.depth() + 1,
        }
    }
}

/// A type with its alignment and fixed size, as in GLib's
/// `GVariantTypeInfo`: worked out once, since that walks the whole type and
/// a value can have many elements of a long type.
struct Info<'a> {
    ty: &'a Type,
    /// The alignment, as a mask (alignment - 1).
    align: usize,
    /// The fixed size, or 0 for a type whose values differ in size.
    fixed: usize,
    /// The types inside: a maybe's or an array's one, a tuple's members, a
    /// dictionary entry's key and value.
    inner: Vec<Info<'a>>,
}

impl<'a> Info<'a> {
    fn new(ty: &'a Type) -> Info<'a> {
        let inner: Vec<Info> = match ty {
            Type::Basic(_) | Type::Variant => Vec::new(),
            Type::Maybe(t) | Type::Array(t) => vec![Info::new(t)],
            Type::Tuple(m) => m.iter().map(Info::new).collect(),
            Type::DictEntry(k, v) => vec![Info::new(k), Info::new(v)],
        };
        let align = match ty {
            Type::Basic(b'b' | b'y' | b's' | b'o' | b'g') => 0,
            Type::Basic(b'n' | b'q') => 1,
            Type::Basic(b'i' | b'u' | b'h') => 3,
            Type::Basic(_) | Type::Variant => 7,
            _ => inner.iter().fold(0, |a, t| a | t.align),
        };
        let fixed = match ty {
            Type::Basic(b'b' | b'y') => 1,
            Type::Basic(b'n' | b'q') => 2,
            Type::Basic(b'i' | b'u' | b'h') => 4,
            Type::Basic(b'x' | b't' | b'd') => 8,
            Type::Basic(_) | Type::Variant | Type::Maybe(_) | Type::Array(_) => 0,
            Type::Tuple(_) | Type::DictEntry(..) => tuple_fixed_size(&inner, align),
        };
        Info {
            ty,
            align,
            fixed,
            inner,
        }
    }
}

fn scan_internal(s: &[u8], pos: &mut usize, depth_limit: usize) -> Option<Type> {
    let c = *s.get(*pos)?;
    *pos += 1;
    match c {
        b'(' => {
            let mut m = Vec::new();
            while *s.get(*pos)? != b')' {
                if depth_limit == 0 {
                    return None;
                }
                m.push(scan_internal(s, pos, depth_limit - 1)?);
            }
            *pos += 1;
            Some(Type::Tuple(m))
        }
        b'{' => {
            if depth_limit == 0 {
                return None;
            }
            let k = *s.get(*pos)?;
            // `?` (any basic type) is indefinite
            if !b"bynqihuxtdsog".contains(&k) {
                return None;
            }
            *pos += 1;
            let v = scan_internal(s, pos, depth_limit - 1)?;
            if *s.get(*pos)? != b'}' {
                return None;
            }
            *pos += 1;
            Some(Type::DictEntry(Box::new(Type::Basic(k)), Box::new(v)))
        }
        b'm' | b'a' => {
            if depth_limit == 0 {
                return None;
            }
            let t = Box::new(scan_internal(s, pos, depth_limit - 1)?);
            Some(if c == b'm' { Type::Maybe(t) } else { Type::Array(t) })
        }
        b'b' | b'y' | b'n' | b'q' | b'i' | b'u' | b'x' | b't' | b'd' | b's' | b'o' | b'g' | b'h' => {
            Some(Type::Basic(c))
        }
        b'v' => Some(Type::Variant),
        _ => None,
    }
}

fn align_up(off: usize, mask: usize) -> usize {
    off.checked_add(mask).map(|x| x & !mask).unwrap_or(usize::MAX)
}

fn tuple_fixed_size(m: &[Info], align: usize) -> usize {
    if m.is_empty() {
        return 1;
    }
    let mut off = 0usize;
    for t in m {
        if t.fixed == 0 {
            return 0;
        }
        off = align_up(off, t.align) + t.fixed;
    }
    align_up(off, align)
}

/// `gvs_get_offset_size`
fn offset_size(size: usize) -> usize {
    if size as u64 > u32::MAX as u64 {
        8
    } else if size > u16::MAX as usize {
        4
    } else if size > u8::MAX as usize {
        2
    } else if size > 0 {
        1
    } else {
        0
    }
}

/// `gvs_calculate_total_size`
fn total_size(body: usize, offsets: usize) -> usize {
    if body + offsets <= u8::MAX as usize {
        body + offsets
    } else if body + 2 * offsets <= u16::MAX as usize {
        body + 2 * offsets
    } else if (body + 4 * offsets) as u64 <= u32::MAX as u64 {
        body + 4 * offsets
    } else {
        body + 8 * offsets
    }
}

fn read_le(d: &[u8]) -> usize {
    d.iter().rev().fold(0u64, |a, &b| (a << 8) | b as u64) as usize
}

fn push_le(out: &mut Vec<u8>, v: usize, n: usize) {
    out.extend_from_slice(&(v as u64).to_le_bytes()[..n]);
}

/// `g_variant_serialiser_is_string` and its text.
fn string_of(d: &[u8]) -> Option<String> {
    let (last, body) = d.split_last()?;
    if *last != 0 || body.contains(&0) {
        return None;
    }
    String::from_utf8(body.to_vec()).ok()
}

/// `g_variant_serialiser_is_object_path`
pub fn is_object_path(s: &str) -> bool {
    let b = s.as_bytes();
    if b.first() != Some(&b'/') {
        return false;
    }
    for i in 1..b.len() {
        let c = b[i];
        if c == b'/' {
            if b[i - 1] == b'/' {
                return false;
            }
        } else if !(c.is_ascii_alphanumeric() || c == b'_') {
            return false;
        }
    }
    !(b.len() > 1 && b[b.len() - 1] == b'/')
}

/// `g_variant_serialiser_is_signature`: complete definite types without
/// maybes, one after the other.
pub fn is_signature(s: &str) -> bool {
    if !s.bytes().all(|c| b"ybnqiuxthdvasog(){}".contains(&c)) {
        return false;
    }
    let b = s.as_bytes();
    let mut pos = 0;
    while pos < b.len() {
        match Type::scan(&b[pos..]) {
            Some((_, n)) => pos += n,
            None => return false,
        }
    }
    true
}

/// Decode `data` as a value of `ty` in normal form; `be`: the numbers are
/// big-endian (a GVDB file written on a big-endian machine; framing
/// offsets are little-endian anyway). `None` for data that is not in
/// normal form.
pub fn from_data(ty: &Type, data: &[u8], be: bool) -> Option<Value> {
    from_data_within(ty, data, be, &mut { u64::MAX })
}

/// [`from_data`] with a limit: each value inside the value, and each byte
/// of a type string in it, takes one from `left`. `None` too once nothing
/// is left. Tuples need no bytes of their own, so a value can hold a
/// hundred times more values than it has bytes.
pub fn from_data_within(ty: &Type, data: &[u8], be: bool, left: &mut u64) -> Option<Value> {
    let ty = Info::new(ty);
    let v = decode(&ty, data, 0, be, left)?;
    let mut again = Vec::new();
    ser(&ty, &v, be, &mut again);
    (again == data).then_some(v)
}

fn take(left: &mut u64, n: usize) -> Option<()> {
    let enough = *left >= n as u64;
    *left = left.saturating_sub(n as u64);
    enough.then_some(())
}

fn num<const N: usize>(d: &[u8], be: bool) -> Option<[u8; N]> {
    let mut a: [u8; N] = d.try_into().ok()?;
    if be {
        a.reverse();
    }
    Some(a)
}

fn decode(ty: &Info, d: &[u8], depth: usize, be: bool, left: &mut u64) -> Option<Value> {
    if depth >= MAX_DEPTH {
        return None;
    }
    take(left, 1)?;
    Some(match (ty.ty, &ty.inner[..]) {
        (Type::Basic(c), _) => match c {
            b'b' => match d {
                [0] => Value::Bool(false),
                [1] => Value::Bool(true),
                _ => return None,
            },
            b'y' => Value::Byte(u8::from_le_bytes(num(d, be)?)),
            b'n' => Value::Int16(i16::from_le_bytes(num(d, be)?)),
            b'q' => Value::Uint16(u16::from_le_bytes(num(d, be)?)),
            b'i' => Value::Int32(i32::from_le_bytes(num(d, be)?)),
            b'u' => Value::Uint32(u32::from_le_bytes(num(d, be)?)),
            b'h' => Value::Handle(i32::from_le_bytes(num(d, be)?)),
            b'x' => Value::Int64(i64::from_le_bytes(num(d, be)?)),
            b't' => Value::Uint64(u64::from_le_bytes(num(d, be)?)),
            b'd' => Value::Double(u64::from_le_bytes(num(d, be)?)),
            b's' => Value::Str(string_of(d)?),
            b'o' => Value::ObjectPath(string_of(d).filter(|s| is_object_path(s))?),
            b'g' => {
                take(left, d.len())?;
                Value::Signature(string_of(d).filter(|s| is_signature(s))?)
            }
            _ => return None,
        },
        (Type::Variant, _) => {
            // the last NUL separates the child's data from its type
            let sep = d.iter().rposition(|&b| b == 0)?;
            take(left, d.len() - sep)?;
            let (child_ty, n) = Type::scan(&d[sep + 1..])?;
            if sep + 1 + n != d.len() {
                return None;
            }
            let info = Info::new(&child_ty);
            let f = info.fixed;
            // GLib's test, unsigned as there: a type 129 levels deep (the
            // scanner's limit) wraps around and passes; the value's own
            // nodes still stop at MAX_DEPTH below
            if (f != 0 && f != sep) || depth >= MAX_DEPTH.wrapping_sub(child_ty.depth()) {
                return None;
            }
            let child = decode(&info, &d[..sep], depth + 1, be, left)?;
            Value::Variant(child_ty, Box::new(child))
        }
        (Type::Maybe(_), [t]) => {
            if d.is_empty() {
                return Some(Value::Maybe(None));
            }
            let body = if t.fixed != 0 {
                if d.len() != t.fixed {
                    return None;
                }
                d
            } else {
                match d.split_last() {
                    Some((0, body)) => body,
                    _ => return None,
                }
            };
            Value::Maybe(Some(Box::new(decode(t, body, depth + 1, be, left)?)))
        }
        (Type::Array(_), [t]) => {
            let mut out = Vec::new();
            if t.fixed != 0 {
                if d.len() % t.fixed != 0 {
                    return None;
                }
                for c in d.chunks(t.fixed) {
                    out.push(decode(t, c, depth + 1, be, left)?);
                }
            } else if !d.is_empty() {
                let osz = offset_size(d.len());
                let last_end = read_le(&d[d.len() - osz..]);
                if last_end > d.len() || (d.len() - last_end) % osz != 0 {
                    return None;
                }
                let n = (d.len() - last_end) / osz;
                let mut prev = 0;
                for i in 0..n {
                    let start = align_up(prev, t.align);
                    let o = last_end + i * osz;
                    let end = read_le(&d[o..o + osz]);
                    if start > end || end > last_end {
                        return None;
                    }
                    out.push(decode(t, &d[start..end], depth + 1, be, left)?);
                    prev = end;
                }
            }
            Value::Array(out)
        }
        (Type::Tuple(_) | Type::DictEntry(..), members) => {
            if ty.fixed != 0 && d.len() != ty.fixed {
                return None;
            }
            let osz = offset_size(d.len());
            let mut offset_ptr = d.len();
            let mut offset = 0usize;
            let mut out = Vec::new();
            for (i, t) in members.iter().enumerate() {
                offset = align_up(offset, t.align);
                if offset > d.len() {
                    return None;
                }
                let end = if t.fixed != 0 {
                    offset.checked_add(t.fixed)?
                } else if i + 1 == members.len() {
                    offset_ptr
                } else {
                    if offset_ptr < osz || offset_ptr - osz < offset {
                        return None;
                    }
                    offset_ptr -= osz;
                    read_le(&d[offset_ptr..offset_ptr + osz])
                };
                if end < offset || end > offset_ptr {
                    return None;
                }
                out.push(decode(t, &d[offset..end], depth + 1, be, left)?);
                offset = end;
            }
            match ty.ty {
                Type::DictEntry(..) => {
                    let v = out.pop()?;
                    let k = out.pop()?;
                    Value::DictEntry(Box::new(k), Box::new(v))
                }
                _ => Value::Tuple(out),
            }
        }
        _ => return None,
    })
}

fn put_num<const N: usize>(out: &mut Vec<u8>, mut a: [u8; N], be: bool) {
    if be {
        a.reverse();
    }
    out.extend_from_slice(&a);
}

/// The serialised form of `v` (a value of `ty`) in normal form. A value
/// that does not fit the type serialises to nothing.
pub fn serialise(ty: &Type, v: &Value, be: bool) -> Vec<u8> {
    let mut out = Vec::new();
    ser(&Info::new(ty), v, be, &mut out);
    out
}

fn pad(out: &mut Vec<u8>, base: usize, mask: usize) {
    while (out.len() - base) & mask != 0 {
        out.push(0);
    }
}

fn ser(ty: &Info, v: &Value, be: bool, out: &mut Vec<u8>) {
    match (ty.ty, v) {
        (Type::Basic(b'b'), Value::Bool(b)) => out.push(*b as u8),
        (Type::Basic(b'y'), Value::Byte(x)) => out.push(*x),
        (Type::Basic(b'n'), Value::Int16(x)) => put_num(out, x.to_le_bytes(), be),
        (Type::Basic(b'q'), Value::Uint16(x)) => put_num(out, x.to_le_bytes(), be),
        (Type::Basic(b'i'), Value::Int32(x)) => put_num(out, x.to_le_bytes(), be),
        (Type::Basic(b'u'), Value::Uint32(x)) => put_num(out, x.to_le_bytes(), be),
        (Type::Basic(b'h'), Value::Handle(x)) => put_num(out, x.to_le_bytes(), be),
        (Type::Basic(b'x'), Value::Int64(x)) => put_num(out, x.to_le_bytes(), be),
        (Type::Basic(b't'), Value::Uint64(x)) => put_num(out, x.to_le_bytes(), be),
        (Type::Basic(b'd'), Value::Double(x)) => put_num(out, x.to_le_bytes(), be),
        (Type::Basic(b's'), Value::Str(s))
        | (Type::Basic(b'o'), Value::ObjectPath(s))
        | (Type::Basic(b'g'), Value::Signature(s)) => {
            out.extend_from_slice(s.as_bytes());
            out.push(0);
        }
        (Type::Variant, Value::Variant(t, c)) => {
            ser(&Info::new(t), c, be, out);
            out.push(0);
            out.extend_from_slice(t.type_string().as_bytes());
        }
        (Type::Maybe(_), Value::Maybe(None)) => {}
        (Type::Maybe(_), Value::Maybe(Some(c))) => {
            let t = &ty.inner[0];
            ser(t, c, be, out);
            if t.fixed == 0 {
                out.push(0);
            }
        }
        (Type::Array(_), Value::Array(items)) => {
            let t = &ty.inner[0];
            let base = out.len();
            let mut ends = Vec::new();
            for c in items {
                pad(out, base, t.align);
                ser(t, c, be, out);
                ends.push(out.len() - base);
            }
            if t.fixed == 0 && !ends.is_empty() {
                let osz = offset_size(total_size(out.len() - base, ends.len()));
                for e in ends {
                    push_le(out, e, osz);
                }
            }
        }
        (Type::Tuple(_) | Type::DictEntry(..), Value::Tuple(_) | Value::DictEntry(..)) => {
            let members = &ty.inner;
            let vals: Vec<&Value> = match v {
                Value::Tuple(m) => m.iter().collect(),
                Value::DictEntry(k, x) => vec![k, x],
                _ => Vec::new(),
            };
            if members.len() != vals.len() || matches!(ty.ty, Type::Tuple(_)) != matches!(v, Value::Tuple(_)) {
                return;
            }
            let base = out.len();
            let mut ends = Vec::new();
            for (i, (t, c)) in members.iter().zip(vals).enumerate() {
                pad(out, base, t.align);
                ser(t, c, be, out);
                if t.fixed == 0 && i + 1 < members.len() {
                    ends.push(out.len() - base);
                }
            }
            if ty.fixed != 0 {
                while out.len() - base < ty.fixed {
                    out.push(0);
                }
            } else {
                let osz = offset_size(total_size(out.len() - base, ends.len()));
                for e in ends.into_iter().rev() {
                    push_le(out, e, osz);
                }
            }
        }
        _ => {}
    }
}

/// `g_unichar_isprint`: graphic characters and space separators.
fn is_print(c: char) -> bool {
    crate::unichar::is_graph(c)
        || matches!(
            c,
            ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{202f}' | '\u{205f}' | '\u{3000}'
        )
}

/// `g_ascii_dtostr` (`%.17g`) of the bits of a double.
fn dtostr(bits: u64) -> String {
    let d = f64::from_bits(bits);
    let neg = bits >> 63 == 1;
    if d.is_nan() {
        return if neg { "-nan" } else { "nan" }.into();
    }
    if d.is_infinite() {
        return if neg { "-inf" } else { "inf" }.into();
    }
    let e = format!("{:.16e}", d.abs());
    let (mant, exp) = e.split_once('e').unwrap_or((&e, "0"));
    let digits: String = mant.chars().filter(|c| c.is_ascii_digit()).collect();
    let x: i32 = exp.parse().unwrap_or(0);
    let strip = |int: &str, frac: &str| {
        let frac = frac.trim_end_matches('0');
        if frac.is_empty() {
            int.to_string()
        } else {
            format!("{}.{}", int, frac)
        }
    };
    let body = if !(-4..17).contains(&x) {
        format!(
            "{}e{}{:02}",
            strip(&digits[..1], &digits[1..]),
            if x < 0 { '-' } else { '+' },
            x.unsigned_abs()
        )
    } else if x >= 0 {
        let k = x as usize + 1;
        strip(&digits[..k], &digits[k..])
    } else {
        let frac = format!("{}{}", "0".repeat((-x - 1) as usize), digits);
        strip("0", &frac)
    };
    if neg {
        format!("-{}", body)
    } else {
        body
    }
}

/// `g_strescape(s, NULL)`
fn strescape(s: &[u8]) -> String {
    let mut out = String::new();
    for &b in s {
        match b {
            0x08 => out.push_str("\\b"),
            0x0c => out.push_str("\\f"),
            b'\n' => out.push_str("\\n"),
            b'\r' => out.push_str("\\r"),
            b'\t' => out.push_str("\\t"),
            0x0b => out.push_str("\\v"),
            b'\\' => out.push_str("\\\\"),
            b'"' => out.push_str("\\\""),
            b if !(b' '..0o177).contains(&b) => {
                let _ = write!(out, "\\{}{}{}", (b >> 6) & 7, (b >> 3) & 7, b & 7);
            }
            b => out.push(b as char),
        }
    }
    out
}

/// `g_variant_print(value, type_annotate)`
pub fn print(ty: &Type, v: &Value, annotate: bool) -> String {
    let mut s = String::new();
    print_into(ty, v, annotate, &mut s);
    s
}

fn print_string(s: &str, out: &mut String) {
    let quote = if s.contains('\'') { '"' } else { '\'' };
    out.push(quote);
    for c in s.chars() {
        if c == quote || c == '\\' {
            out.push('\\');
        }
        if is_print(c) {
            out.push(c);
            continue;
        }
        out.push('\\');
        match c {
            '\u{7}' => out.push('a'),
            '\u{8}' => out.push('b'),
            '\u{c}' => out.push('f'),
            '\n' => out.push('n'),
            '\r' => out.push('r'),
            '\t' => out.push('t'),
            '\u{b}' => out.push('v'),
            c if (c as u32) < 0x10000 => {
                let _ = write!(out, "u{:04x}", c as u32);
            }
            c => {
                let _ = write!(out, "U{:08x}", c as u32);
            }
        }
    }
    out.push(quote);
}

fn print_into(ty: &Type, v: &Value, mut annotate: bool, out: &mut String) {
    match (ty, v) {
        (Type::Maybe(_), Value::Maybe(m)) => {
            if annotate {
                let _ = write!(out, "@{} ", ty.type_string());
            }
            let Some(_) = m else {
                out.push_str("nothing");
                return;
            };
            // drop the `just`s unless a nested maybe is Nothing
            let mut depth = 0;
            let mut base = ty;
            while let Type::Maybe(t) = base {
                depth += 1;
                base = t;
            }
            let mut elem = Some(v);
            let mut i = 0;
            while i < depth {
                let Some(e) = elem else { break };
                elem = match e {
                    Value::Maybe(Some(c)) => Some(&**c),
                    _ => None,
                };
                i += 1;
            }
            match elem {
                None => {
                    while i > 1 {
                        out.push_str("just ");
                        i -= 1;
                    }
                    out.push_str("nothing");
                }
                Some(e) => print_into(base, e, false, out),
            }
        }
        (Type::Array(t), Value::Array(items)) => {
            if **t == Type::Basic(b'y') {
                let bytes: Vec<u8> = items
                    .iter()
                    .map(|x| match x {
                        Value::Byte(b) => *b,
                        _ => 0,
                    })
                    .collect();
                // a byte string: one NUL, at the end
                if !bytes.is_empty() && bytes.iter().position(|&b| b == 0) == Some(bytes.len() - 1) {
                    let s = &bytes[..bytes.len() - 1];
                    let e = strescape(s);
                    if s.contains(&b'\'') {
                        let _ = write!(out, "b\"{}\"", e);
                    } else {
                        let _ = write!(out, "b'{}'", e);
                    }
                    return;
                }
            }
            if items.is_empty() {
                if annotate {
                    let _ = write!(out, "@{} ", ty.type_string());
                }
                out.push_str(if matches!(**t, Type::DictEntry(..)) { "{}" } else { "[]" });
                return;
            }
            if let Type::DictEntry(kt, vt) = &**t {
                out.push('{');
                for (i, e) in items.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    if let Value::DictEntry(k, x) = e {
                        print_into(kt, k, annotate, out);
                        out.push_str(": ");
                        print_into(vt, x, annotate, out);
                    }
                    annotate = false;
                }
                out.push('}');
            } else {
                out.push('[');
                for (i, e) in items.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    print_into(t, e, annotate, out);
                    annotate = false;
                }
                out.push(']');
            }
        }
        (Type::Tuple(m), Value::Tuple(items)) => {
            out.push('(');
            for (t, e) in m.iter().zip(items) {
                print_into(t, e, annotate, out);
                out.push_str(", ");
            }
            let n = items.len();
            out.truncate(out.len() - (n > 0) as usize - (n > 1) as usize);
            out.push(')');
        }
        (Type::DictEntry(kt, vt), Value::DictEntry(k, x)) => {
            out.push('{');
            print_into(kt, k, annotate, out);
            out.push_str(", ");
            print_into(vt, x, annotate, out);
            out.push('}');
        }
        (Type::Variant, Value::Variant(t, c)) => {
            out.push('<');
            print_into(t, c, true, out);
            out.push('>');
        }
        (_, Value::Bool(b)) => out.push_str(if *b { "true" } else { "false" }),
        (_, Value::Str(s)) => print_string(s, out),
        (_, Value::Byte(b)) => {
            let _ = write!(out, "{}0x{:02x}", if annotate { "byte " } else { "" }, b);
        }
        (_, Value::Int16(x)) => {
            let _ = write!(out, "{}{}", if annotate { "int16 " } else { "" }, x);
        }
        (_, Value::Uint16(x)) => {
            let _ = write!(out, "{}{}", if annotate { "uint16 " } else { "" }, x);
        }
        (_, Value::Int32(x)) => {
            let _ = write!(out, "{}", x);
        }
        (_, Value::Handle(x)) => {
            let _ = write!(out, "{}{}", if annotate { "handle " } else { "" }, x);
        }
        (_, Value::Uint32(x)) => {
            let _ = write!(out, "{}{}", if annotate { "uint32 " } else { "" }, x);
        }
        (_, Value::Int64(x)) => {
            let _ = write!(out, "{}{}", if annotate { "int64 " } else { "" }, x);
        }
        (_, Value::Uint64(x)) => {
            let _ = write!(out, "{}{}", if annotate { "uint64 " } else { "" }, x);
        }
        (_, Value::Double(bits)) => {
            let mut s = dtostr(*bits);
            if !s.contains(['.', 'e', 'n', 'N']) {
                s.push_str(".0");
            }
            out.push_str(&s);
        }
        (_, Value::ObjectPath(s)) => {
            let _ = write!(out, "{}'{}'", if annotate { "objectpath " } else { "" }, s);
        }
        (_, Value::Signature(s)) => {
            let _ = write!(out, "{}'{}'", if annotate { "signature " } else { "" }, s);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(s: &str) -> Type {
        Type::parse(s).unwrap_or_else(|| panic!("type {}", s))
    }

    /// Serialise, read back, print.
    fn rt(ty: &str, v: Value) -> String {
        let ty = t(ty);
        let data = serialise(&ty, &v, false);
        assert_eq!(from_data(&ty, &data, false).as_ref(), Some(&v), "{:?}", data);
        let be = serialise(&ty, &v, true);
        assert_eq!(from_data(&ty, &be, true).as_ref(), Some(&v), "{:?}", be);
        print(&ty, &v, true)
    }

    #[test]
    fn type_strings() {
        for s in ["b", "as", "a{sv}", "(ii)", "()", "maai", "(s(ay)v)", "a{s(ii)}"] {
            assert_eq!(t(s).type_string(), s);
        }
        for s in ["", "a", "(", "{sv", "{vs}", "a{}", "r", "*", "?", "(i", "ii", "m"] {
            assert!(Type::parse(s).is_none(), "{:?}", s);
        }
        assert_eq!(t("()").depth(), 0);
        assert_eq!(t("i").depth(), 1);
        assert_eq!(t("a{sv}").depth(), 3);
        // the nesting limit of g_variant_type_string_scan
        let deep = format!("{}i", "a".repeat(MAX_DEPTH));
        assert!(Type::parse(&deep).is_some());
        assert!(Type::parse(&format!("a{}", deep)).is_none());
    }

    #[test]
    fn layouts_match_glib() {
        // fixed-size tuples are padded to their alignment, `()` is one byte
        assert_eq!(
            serialise(&t("(yi)"), &Value::Tuple(vec![Value::Byte(1), Value::Int32(2)]), false),
            [1, 0, 0, 0, 2, 0, 0, 0]
        );
        assert_eq!(serialise(&t("()"), &Value::Tuple(vec![]), false), [0]);
        // a variable array: elements, then 1-byte end offsets
        let v = Value::Array(vec![Value::Str("a".into()), Value::Str("bc".into())]);
        assert_eq!(serialise(&t("as"), &v, false), b"a\0bc\0\x02\x05");
        // (si): the string's end is the only framing offset, at the end
        let v = Value::Tuple(vec![Value::Str("ab".into()), Value::Int32(7)]);
        assert_eq!(serialise(&t("(si)"), &v, false), [b'a', b'b', 0, 0, 7, 0, 0, 0, 3]);
        // a variant: child, NUL, type string
        let v = Value::Variant(t("u"), Box::new(Value::Uint32(5)));
        assert_eq!(serialise(&Type::Variant, &v, false), [5, 0, 0, 0, 0, b'u']);
        // big-endian numbers, little-endian framing
        let v = Value::Tuple(vec![Value::Str("x".into()), Value::Uint16(0x0102)]);
        assert_eq!(serialise(&t("(sq)"), &v, true), [b'x', 0, 1, 2, 2]);
    }

    #[test]
    fn print_matches_glib() {
        // expected strings are g_variant_print(v, TRUE) of GLib 2.88
        assert_eq!(rt("i", Value::Int32(-3)), "-3");
        assert_eq!(rt("u", Value::Uint32(3)), "uint32 3");
        assert_eq!(rt("y", Value::Byte(10)), "byte 0x0a");
        assert_eq!(rt("b", Value::Bool(true)), "true");
        assert_eq!(rt("x", Value::Int64(-1)), "int64 -1");
        assert_eq!(rt("t", Value::Uint64(u64::MAX)), "uint64 18446744073709551615");
        assert_eq!(rt("n", Value::Int16(-2)), "int16 -2");
        assert_eq!(rt("q", Value::Uint16(2)), "uint16 2");
        assert_eq!(rt("h", Value::Handle(1)), "handle 1");
        assert_eq!(rt("s", Value::Str("it's".into())), "\"it's\"");
        assert_eq!(
            rt("s", Value::Str("a\\b\n\u{1}\u{200b} \u{1F600}".into())),
            "'a\\\\b\\n\\u0001\\u200b \u{1F600}'"
        );
        assert_eq!(rt("o", Value::ObjectPath("/a/b".into())), "objectpath '/a/b'");
        assert_eq!(rt("g", Value::Signature("a{sv}".into())), "signature 'a{sv}'");
        assert_eq!(rt("as", Value::Array(vec![])), "@as []");
        assert_eq!(rt("a{sv}", Value::Array(vec![])), "@a{sv} {}");
        assert_eq!(
            rt("as", Value::Array(vec![Value::Str("a".into()), Value::Str("b".into())])),
            "['a', 'b']"
        );
        assert_eq!(
            rt("au", Value::Array(vec![Value::Uint32(1), Value::Uint32(2)])),
            "[uint32 1, 2]"
        );
        let dict = Value::Array(vec![
            Value::DictEntry(Box::new(Value::Str("k".into())), Box::new(Value::Uint32(1))),
            Value::DictEntry(Box::new(Value::Str("l".into())), Box::new(Value::Uint32(2))),
        ]);
        assert_eq!(rt("a{su}", dict), "{'k': uint32 1, 'l': 2}");
        assert_eq!(rt("()", Value::Tuple(vec![])), "()");
        assert_eq!(rt("(u)", Value::Tuple(vec![Value::Uint32(1)])), "(uint32 1,)");
        assert_eq!(
            rt("(uu)", Value::Tuple(vec![Value::Uint32(1), Value::Uint32(2)])),
            "(uint32 1, uint32 2)"
        );
        assert_eq!(
            rt("v", Value::Variant(t("u"), Box::new(Value::Uint32(1)))),
            "<uint32 1>"
        );
        assert_eq!(rt("mi", Value::Maybe(None)), "@mi nothing");
        assert_eq!(rt("mi", Value::Maybe(Some(Box::new(Value::Int32(4))))), "@mi 4");
        let just_nothing = Value::Maybe(Some(Box::new(Value::Maybe(None))));
        assert_eq!(rt("mmi", just_nothing), "@mmi just nothing");
        let bytes = |b: &[u8]| Value::Array(b.iter().map(|&x| Value::Byte(x)).collect());
        assert_eq!(rt("ay", bytes(b"ab\n\x7f'\0")), "b\"ab\\n\\177'\"");
        assert_eq!(rt("ay", bytes(b"ab\0")), "b'ab'");
        assert_eq!(rt("ay", bytes(b"a\0b")), "[byte 0x61, 0x00, 0x62]");
    }

    #[test]
    fn doubles_print_as_printf_17g() {
        let d = |x: f64| rt("d", Value::Double(x.to_bits()));
        assert_eq!(d(0.0), "0.0");
        assert_eq!(d(-0.0), "-0.0");
        assert_eq!(d(1.0), "1.0");
        assert_eq!(d(0.1), "0.10000000000000001");
        assert_eq!(d(1.5e300), "1.5000000000000001e+300");
        assert_eq!(d(1e16), "10000000000000000.0");
        assert_eq!(d(1e17), "1e+17");
        assert_eq!(d(1e-4), "0.0001");
        assert_eq!(d(1e-5), "1.0000000000000001e-05");
        assert_eq!(d(f64::INFINITY), "inf");
        assert_eq!(d(f64::NEG_INFINITY), "-inf");
        assert_eq!(d(f64::NAN), "nan");
    }

    #[test]
    fn refuses_what_is_not_normal_form() {
        let no = |ty: &str, d: &[u8]| assert!(from_data(&t(ty), d, false).is_none(), "{} {:?}", ty, d);
        no("b", &[2]);
        no("i", &[1, 2, 3]);
        no("s", b"ab");
        no("s", b"a\0b\0");
        no("s", b"\xff\0");
        no("o", b"a/b\0");
        no("o", b"/a/\0");
        no("o", b"//\0");
        no("g", b"m\0");
        no("g", b"a\0");
        // padding that is not zero
        no("(yi)", &[1, 9, 0, 0, 2, 0, 0, 0]);
        // framing offset out of bounds, wrong count, not minimal
        no("as", b"a\0\x09");
        no("as", b"a\0\x02\x02");
        let mut wide = b"a\0".to_vec();
        wide.extend_from_slice(&[2, 0]);
        no("as", &wide);
        // a variant without type, of an indefinite type, of the wrong size
        no("v", b"");
        no("v", b"\x01\0r");
        no("v", b"\x01\x02\0u");
        no("mi", &[1, 0]);
        no("ms", b"a");
        no("()", &[1]);
    }

    #[test]
    fn nested_variants_stop_at_the_depth_limit() {
        // v of v of ... of y: the limit is GLib's (depth of the variant plus
        // that of its child below MAX_DEPTH)
        let nest = |n: usize| {
            let mut ty = t("y");
            let mut v = Value::Byte(1);
            for _ in 0..n {
                v = Value::Variant(ty, Box::new(v));
                ty = Type::Variant;
            }
            (ty, v)
        };
        let (ty, v) = nest(MAX_DEPTH - 1);
        assert!(from_data(&ty, &serialise(&ty, &v, false), false).is_some());
        let (ty, v) = nest(MAX_DEPTH);
        assert!(from_data(&ty, &serialise(&ty, &v, false), false).is_none());
    }
}
