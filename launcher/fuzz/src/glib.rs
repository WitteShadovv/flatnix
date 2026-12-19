// SPDX-License-Identifier: GPL-3.0-or-later
//
//! Reference ports of GLib 2.90's gkeyfile.c value escaping, unescaping and
//! name checks, the differential oracle of the keyfile targets. Kept as
//! close to the C as Rust allows; libglib itself is the oracle of the
//! targets of feature `glib` (src/glib_ffi.rs, README.md).

/// `g_ascii_isspace` (not `\v`).
pub fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\x0c' | '\r')
}

/// `g_key_file_parse_string_as_value`.
pub fn escape(s: &str, escape_separator: bool) -> String {
    let mut out = String::new();
    let mut leading = true;
    for c in s.chars() {
        match c {
            ' ' if leading => out.push_str("\\s"),
            '\t' if leading => out.push_str("\\t"),
            ' ' | '\t' => out.push(c),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\\' => {
                out.push_str("\\\\");
                leading = false;
            }
            ';' if escape_separator => {
                out.push_str("\\;");
                leading = true;
            }
            c => {
                out.push(c);
                leading = false;
            }
        }
    }
    out
}

/// `g_key_file_parse_value_as_string`: the string, and with `pieces` the
/// list elements. `None` where GLib sets an error.
pub fn unescape(v: &str, pieces: bool) -> Option<(String, Vec<String>)> {
    let mut s = String::new();
    let mut list = Vec::new();
    let mut piece = String::new();
    let mut it = v.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            let e = match it.next()? {
                's' => ' ',
                'n' => '\n',
                't' => '\t',
                'r' => '\r',
                '\\' => '\\',
                ';' if pieces => ';',
                _ => return None,
            };
            s.push(e);
            piece.push(e);
        } else {
            s.push(c);
            if pieces && c == ';' {
                list.push(std::mem::take(&mut piece));
            } else {
                piece.push(c);
            }
        }
    }
    if pieces && !piece.is_empty() {
        list.push(piece);
    }
    Some((s, list))
}

/// What a string written with `g_key_file_set_string` reads back as: the
/// reader drops leading `g_ascii_isspace` characters, and a leading form
/// feed has no escape.
pub fn reads_back(s: &str) -> String {
    let raw = escape(s, false);
    unescape(raw.trim_start_matches(is_space), false).unwrap().0
}

/// `g_key_file_is_group_name`.
pub fn is_group_name(g: &str) -> bool {
    !g.is_empty() && !g.chars().any(|c| c == '[' || c == ']' || c.is_ascii_control())
}

/// `g_key_file_is_key_name`, narrowed to the names that survive
/// `g_key_file_to_data` and a reload: no ASCII control characters (GLib
/// lets a newline through) and no leading `#` (the line would be a
/// comment).
pub fn is_key_name(k: &str) -> bool {
    if k.chars().any(|c| c.is_ascii_control()) || k.starts_with('#') {
        return false;
    }
    let end = k.find(['=', '[', ']']).unwrap_or(k.len());
    let name = &k[..end];
    if name.is_empty() || name.starts_with(' ') || name.ends_with(' ') {
        return false;
    }
    let rest = &k[end..];
    if rest.is_empty() {
        return true;
    }
    match rest.strip_prefix('[').and_then(|r| r.strip_suffix(']')) {
        Some(loc) => loc
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '@')),
        None => false,
    }
}
