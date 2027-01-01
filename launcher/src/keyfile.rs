// SPDX-License-Identifier: GPL-3.0-or-later
//
//! Minimal GKeyFile-compatible writer and reader. Output is byte-compatible
//! with g_key_file_to_data() for the subset used by Flatpak's metadata
//! (string, string list and boolean values; no comments, no locales).

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct KeyFile {
    groups: Vec<(String, Vec<(String, String)>)>,
}

/// `g_key_file_parse_string_as_value`: escape a value, byte for byte as
/// GLib does. Spaces and tabs become `\s` and `\t` while no other
/// character has been written yet (after an escaped `;`: again), newline,
/// carriage return and backslash `\n \r \\` everywhere; with `list` the
/// separator `;` is escaped too.
pub fn escape_value(v: &str, list: bool) -> String {
    let mut out = String::with_capacity(v.len());
    let mut leading = true;
    for c in v.chars() {
        match c {
            ' ' if leading => out.push_str("\\s"),
            '\t' if leading => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\\' => {
                out.push_str("\\\\");
                leading = false;
            }
            ';' if list => {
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

/// `g_key_file_parse_value_as_string`: the unescaped string and, with
/// `list`, its elements (split at unescaped `;`, `\;` is a literal `;`, an
/// empty last element is dropped). `None` where GLib fails: an unknown
/// escape (`\;` outside a list included) or a `\` at the end.
fn unescape_value(v: &str, list: bool) -> Option<(String, Vec<String>)> {
    let mut out = String::with_capacity(v.len());
    let mut items = Vec::new();
    let mut cur = String::new();
    let mut it = v.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            let e = match it.next()? {
                's' => ' ',
                'n' => '\n',
                't' => '\t',
                'r' => '\r',
                '\\' => '\\',
                ';' if list => ';',
                _ => return None,
            };
            out.push(e);
            cur.push(e);
        } else {
            out.push(c);
            if list && c == ';' {
                items.push(std::mem::take(&mut cur));
            } else {
                cur.push(c);
            }
        }
    }
    if list && !cur.is_empty() {
        items.push(cur);
    }
    Some((out, items))
}

/// `g_ascii_isspace`: space, `\t`, `\n`, `\f`, `\r` (not `\v`, unlike C's
/// isspace); never a Unicode space (U+00A0 and the like are part of a key
/// or value in GLib).
pub fn is_glib_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\x0c' | '\r')
}

/// `g_key_file_is_group_name`: not empty, no `[`, `]` or ASCII control
/// character.
pub fn is_group_name(g: &str) -> bool {
    !g.is_empty() && !g.chars().any(|c| c == '[' || c == ']' || c.is_ascii_control())
}

/// `g_key_file_is_key_name`, as `g_key_file_load_from_data` applies it to
/// every key: not empty, no `=`, `[` or `]` before an optional `[locale]`
/// suffix, no space at either end of the name. The locale takes ASCII
/// letters and digits and `-_.@` only: GLib also takes other Unicode
/// letters and digits (`g_unichar_isalnum`), which Rust's std cannot tell
/// from the combining marks GLib refuses, so a file with such a locale is
/// refused here (real locale names are ASCII).
pub fn is_glib_key_name(k: &str) -> bool {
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

/// `is_glib_key_name`, narrowed to the names that survive `to_data` and a
/// reload (GLib's check lets a newline or a leading `#` through, which
/// would end the line or make it a comment): no ASCII control character,
/// no leading `#`. The writer's check.
pub fn is_key_name(k: &str) -> bool {
    !k.chars().any(|c| c.is_ascii_control()) && !k.starts_with('#') && is_glib_key_name(k)
}

impl KeyFile {
    pub fn new() -> Self {
        Self::default()
    }

    fn group_mut(&mut self, group: &str) -> &mut Vec<(String, String)> {
        if let Some(i) = self.groups.iter().position(|(g, _)| g == group) {
            &mut self.groups[i].1
        } else {
            self.groups.push((group.to_string(), Vec::new()));
            &mut self.groups.last_mut().unwrap().1
        }
    }

    /// Set the raw (already escaped) value. Like `g_key_file_set_value`,
    /// a group or key name that would not read back as itself (see
    /// `is_group_name`, `is_key_name`) is not written.
    pub fn set_raw(&mut self, group: &str, key: &str, raw: String) {
        if !is_group_name(group) || !is_key_name(key) {
            crate::warn(&format!("key file: not writing invalid name [{:?}] {:?}", group, key));
            return;
        }
        self.insert_raw(group, key, raw);
    }

    fn insert_raw(&mut self, group: &str, key: &str, raw: String) {
        let g = self.group_mut(group);
        if let Some(e) = g.iter_mut().find(|(k, _)| k == key) {
            e.1 = raw;
        } else {
            g.push((key.to_string(), raw));
        }
    }

    pub fn set_string(&mut self, group: &str, key: &str, value: &str) {
        self.set_raw(group, key, escape_value(value, false));
    }

    pub fn set_string_list<S: AsRef<str>>(&mut self, group: &str, key: &str, values: &[S]) {
        let mut raw = String::new();
        for v in values {
            raw.push_str(&escape_value(v.as_ref(), true));
            raw.push(';');
        }
        self.set_raw(group, key, raw);
    }

    pub fn set_boolean(&mut self, group: &str, key: &str, value: bool) {
        self.set_raw(group, key, if value { "true" } else { "false" }.to_string());
    }

    pub fn remove_group(&mut self, group: &str) {
        self.groups.retain(|(g, _)| g != group);
    }

    pub fn has_group(&self, group: &str) -> bool {
        self.groups.iter().any(|(g, _)| g == group)
    }

    pub fn groups(&self) -> impl Iterator<Item = &str> {
        self.groups.iter().map(|(g, _)| g.as_str())
    }

    pub fn keys(&self, group: &str) -> Vec<&str> {
        self.groups
            .iter()
            .find(|(g, _)| g == group)
            .map(|(_, kv)| kv.iter().map(|(k, _)| k.as_str()).collect())
            .unwrap_or_default()
    }

    /// The value as it is in the file, with its escapes.
    pub fn raw(&self, group: &str, key: &str) -> Option<&str> {
        self.groups
            .iter()
            .find(|(g, _)| g == group)
            .and_then(|(_, kv)| kv.iter().find(|(k, _)| k == key))
            .map(|(_, v)| v.as_str())
    }

    pub fn has_key(&self, group: &str, key: &str) -> bool {
        self.raw(group, key).is_some()
    }

    /// `g_key_file_get_string`: `None` when the key is missing or its value
    /// has an escape GLib rejects.
    pub fn get_string(&self, group: &str, key: &str) -> Option<String> {
        unescape_value(self.raw(group, key)?, false).map(|(s, _)| s)
    }

    /// `g_key_file_get_string_list`: `None` when the key is missing or its
    /// value has an escape GLib rejects.
    pub fn get_string_list(&self, group: &str, key: &str) -> Option<Vec<String>> {
        unescape_value(self.raw(group, key)?, true).map(|(_, l)| l)
    }

    /// `g_key_file_to_data`.
    pub fn to_data(&self) -> String {
        let mut s = String::new();
        for (i, (g, kv)) in self.groups.iter().enumerate() {
            if i > 0 {
                s.push('\n');
            }
            s.push('[');
            s.push_str(g);
            s.push_str("]\n");
            for (k, v) in kv {
                s.push_str(k);
                s.push('=');
                s.push_str(v);
                s.push('\n');
            }
        }
        s
    }

    /// Parse like `g_key_file_load_from_data`, skipping the lines GLib
    /// would reject (a reader of files flatnix or Flatpak wrote).
    pub fn parse(data: &str) -> Self {
        Self::parse_glib(data, false).unwrap_or_default()
    }

    /// Parse like `g_key_file_load_from_data`, and fail where GLib fails:
    /// for a file another program reads with GLib (a desktop entry), so
    /// both see the same groups, keys and values.
    pub fn parse_strict(data: &str) -> Result<Self, String> {
        Self::parse_glib(data, true)
    }

    /// GLib's rules (gkeyfile.c): lines end at `\n` (a `\r` before it is
    /// dropped); leading whitespace is `is_glib_space` only; a line is a
    /// comment (`#`, empty), a group (`[name]`, then only spaces or tabs;
    /// the name without `[`, `]` or control characters) or a key (`=` not
    /// first; the key without trailing ASCII whitespace must be a valid key
    /// name, the value starts after leading ASCII whitespace). A key before
    /// the first group is an error. Later keys and groups of the same name
    /// replace and merge into earlier ones, as in GLib.
    fn parse_glib(data: &str, strict: bool) -> Result<Self, String> {
        let mut kf = KeyFile::new();
        let mut cur: Option<String> = None;
        let mut lines: Vec<&str> = data.split('\n').collect();
        if data.ends_with('\n') {
            lines.pop();
        }
        let last = lines.len().saturating_sub(1);
        for (n, line) in lines.iter().enumerate() {
            let line = if n < last || data.ends_with('\n') {
                line.strip_suffix('\r').unwrap_or(line)
            } else {
                line
            };
            let l = line.trim_start_matches(is_glib_space);
            if l.is_empty() || l.starts_with('#') {
                continue;
            }
            let bad = |what: &str| format!("line {}: {} ({:?})", n + 1, what, line);
            if let Some(g) = group_line(l) {
                if !is_group_name(g) {
                    if strict {
                        return Err(bad("invalid group name"));
                    }
                    cur = None;
                    continue;
                }
                kf.group_mut(g);
                cur = Some(g.to_string());
                continue;
            }
            let Some(eq) = l.find('=').filter(|e| *e > 0) else {
                if strict {
                    return Err(bad("neither a key, a group nor a comment"));
                }
                continue;
            };
            let k = l[..eq].trim_end_matches(is_glib_space);
            let v = l[eq + 1..].trim_start_matches(is_glib_space);
            let Some(g) = cur.clone() else {
                if strict {
                    return Err(bad("a key before the first group"));
                }
                continue;
            };
            if !is_glib_key_name(k) {
                if strict {
                    return Err(bad("invalid key name"));
                }
                continue;
            }
            kf.insert_raw(&g, k, v.to_string());
        }
        Ok(kf)
    }
}

/// `g_key_file_line_is_group`: `[`, up to the first `]`, then only spaces
/// or tabs. Returns the name.
fn group_line(l: &str) -> Option<&str> {
    let rest = l.strip_prefix('[')?;
    let end = rest.find(']')?;
    rest[end + 1..]
        .chars()
        .all(|c| c == ' ' || c == '\t')
        .then(|| &rest[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let mut k = KeyFile::new();
        k.set_string("Application", "name", "org.example.App");
        k.set_string_list("Context", "filesystems", &["~/a;b", "host:ro"]);
        k.set_boolean("Instance", "session-bus-proxy", true);
        k.set_string("Environment", "X", " lead\\");
        let d = k.to_data();
        assert_eq!(
            d,
            "[Application]\nname=org.example.App\n\n[Context]\nfilesystems=~/a\\;b;host:ro;\n\n[Instance]\nsession-bus-proxy=true\n\n[Environment]\nX=\\slead\\\\\n"
        );
        let p = KeyFile::parse(&d);
        assert_eq!(p.get_string("Application", "name").unwrap(), "org.example.App");
        assert_eq!(
            p.get_string_list("Context", "filesystems").unwrap(),
            vec!["~/a;b", "host:ro"]
        );
        assert_eq!(p.get_string("Environment", "X").unwrap(), " lead\\");
    }

    /// Cases checked against GLib 2.90's `g_key_file_load_from_data` (also
    /// differentially, with random files).
    #[test]
    fn parses_like_glib() {
        type Groups = Vec<(String, Vec<(String, String)>)>;
        let kv = |d: &str| -> Option<Groups> { KeyFile::parse_strict(d).ok().map(|k| k.groups) };
        let g = |name: &str, kv: &[(&str, &str)]| {
            (
                name.to_string(),
                kv.iter()
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect::<Vec<_>>(),
            )
        };
        // only ASCII blanks (not \v) are stripped; U+00A0 belongs to the key
        assert_eq!(
            kv("[E]\n \t\x0c\rk \t= \t v \n\u{a0}[x]=1\nX-F\u{a0}=b\n"),
            Some(vec![g("E", &[("k", "v "), ("\u{a0}[x]", "1"), ("X-F\u{a0}", "b")])])
        );
        assert_eq!(kv("[E]\n\x0b=1\n"), Some(vec![g("E", &[("\x0b", "1")])]));
        assert_eq!(
            kv("[E]\n k =1\n[E]\n k\u{a0} =1\n"),
            Some(vec![g("E", &[("k", "1"), ("k\u{a0}", "1")])])
        );
        assert_eq!(kv("[E]\n\x0b[x]\n"), None);
        // a header is `[name]` and then only spaces or tabs
        assert_eq!(kv("[E] \t\nk=1\n"), Some(vec![g("E", &[("k", "1")])]));
        for bad in [
            "[E]x\n",
            "[E]\n[x]y=1\n",
            "[E]\n[a[b]]\n",
            "[]\n",
            "k=1\n[E]\n",
            "[E]\njunk\n",
            "[E]\n=v\n",
            "[E]\na[b c]=1\n",
            "[E]\n\x0b\r\n",
        ] {
            assert_eq!(kv(bad), None, "{:?}", bad);
        }
        // \r only before \n; later keys and groups replace and merge
        assert_eq!(
            kv("[E]\r\na=1\r\n[F]\nb=2\n[E]\na=3\nc=4\r"),
            Some(vec![g("E", &[("a", "3"), ("c", "4\r")]), g("F", &[("b", "2")])])
        );
        // comments and locales
        assert_eq!(
            kv("# c\n[E]\n  # c\nName[de_DE@euro]=x\n"),
            Some(vec![g("E", &[("Name[de_DE@euro]", "x")])])
        );
        // the lenient parser skips what GLib rejects
        assert_eq!(
            KeyFile::parse("k=0\n[E]\njunk\nk=1\n").get_string("E", "k").as_deref(),
            Some("1")
        );
    }

    // Regression tests for the bugs found with launcher/fuzz (target in
    // brackets; README.md there).

    /// [keyfile_roundtrip] A list element ending in a backslash swallowed
    /// the separator after it, and `\;` was read as `;` outside lists.
    #[test]
    fn unescape_like_glib() {
        let mut k = KeyFile::new();
        k.set_string_list("G", "l", &["a\\", "b", "c;d", ""]);
        k.set_string("G", "s", r"x\;y");
        let p = KeyFile::parse(&k.to_data());
        assert_eq!(p.get_string_list("G", "l").unwrap(), vec!["a\\", "b", "c;d", ""]);
        assert_eq!(p.get_string("G", "s").unwrap(), r"x\;y");
        // what GLib refuses: unknown escapes, `\;` in a string, `\` at the end
        let p = KeyFile::parse("[G]\na=x\\q\nb=x\\;\nc=x\\\nd=a\\;b;\n");
        assert_eq!(p.get_string("G", "a"), None);
        assert_eq!(p.get_string_list("G", "a"), None);
        assert_eq!(p.get_string("G", "b"), None);
        assert_eq!(p.get_string_list("G", "b").unwrap(), vec!["x;"]);
        assert_eq!(p.get_string("G", "c"), None);
        assert_eq!(p.get_string_list("G", "d").unwrap(), vec!["a;b"]);
    }

    /// Every escape GLib reads, in a string and in a list.
    #[test]
    fn unescape_each_escape() {
        let p = KeyFile::parse("[G]\ns=a\\tb\\rc\\nd\\se\\\\f\nl=a\\tb;c\\rd;\n");
        assert_eq!(p.get_string("G", "s").as_deref(), Some("a\tb\rc\nd e\\f"));
        assert_eq!(p.get_string_list("G", "l").unwrap(), vec!["a\tb", "c\rd"]);
        assert_eq!(
            unescape_value("a\\tb\\rc", false).map(|v| v.0).as_deref(),
            Some("a\tb\rc")
        );
    }

    /// [keyfile_roundtrip] Escaping is GLib's byte for byte: tabs are
    /// escaped only while leading, and an escaped `;` starts over.
    #[test]
    fn escape_like_glib() {
        assert_eq!(escape_value(" \ta\tb \n c", false), "\\s\\ta\tb \\n c");
        assert_eq!(escape_value("\n x", false), "\\n\\sx");
        assert_eq!(escape_value("a; b", true), r"a\;\sb");
        assert_eq!(escape_value("a; b", false), "a; b");
        assert_eq!(escape_value("\\ x", false), "\\\\ x");
    }

    /// [keyfile_roundtrip] Names GLib's writer refuses are not written; a
    /// newline in a key would have added lines (`[Environment]` keys come
    /// from environment variable names).
    #[test]
    fn invalid_names_not_written() {
        let mut k = KeyFile::new();
        k.set_string("Environment", "A\n[Application]\nname", "x");
        k.set_string("Environment", "", "x");
        k.set_string("Environment", "#A", "x");
        k.set_string("Environment", " A", "x");
        k.set_string("G]", "A", "x");
        k.set_string("", "A", "x");
        k.set_string("Environment", "A[de_DE@euro]", "x");
        k.set_string("Environment", "A B", "x");
        assert_eq!(k.to_data(), "[Environment]\nA[de_DE@euro]=x\nA B=x\n");
    }

    /// [keyfile] Only GLib's ASCII blanks are stripped around keys and
    /// values; a leading U+00A0 belongs to the value.
    #[test]
    fn only_ascii_blanks_are_stripped() {
        let mut k = KeyFile::new();
        k.set_string("G", "a", "\u{a0}x");
        let p = KeyFile::parse(&k.to_data());
        assert_eq!(p.get_string("G", "a").unwrap(), "\u{a0}x");
        let p = KeyFile::parse("[G]\n \t\x0ck \x0c= \t v \n");
        assert_eq!(p.get_string("G", "k").unwrap(), "v ");
    }
}
