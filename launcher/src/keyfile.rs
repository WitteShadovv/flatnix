// SPDX-License-Identifier: GPL-3.0-or-later
//
// Minimal GKeyFile-compatible writer and reader. Output is byte-compatible
// with g_key_file_to_data() for the subset used by Flatpak's metadata
// (string, string list and boolean values; no comments, no locales).

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct KeyFile {
    groups: Vec<(String, Vec<(String, String)>)>,
}

/// `g_key_file_parse_string_as_value`: escape a value. Leading spaces become
/// `\s`, control characters `\n \t \r`, backslash `\\`; with `list` the
/// separator `;` is escaped too.
pub fn escape_value(v: &str, list: bool) -> String {
    let mut out = String::with_capacity(v.len());
    let mut leading = true;
    for c in v.chars() {
        if c == ' ' && leading {
            out.push_str("\\s");
            continue;
        }
        leading = false;
        match c {
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\\' => out.push_str("\\\\"),
            ';' if list => out.push_str("\\;"),
            c => out.push(c),
        }
    }
    out
}

fn unescape_value(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    let mut it = v.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            match it.next() {
                Some('s') => out.push(' '),
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('r') => out.push('\r'),
                Some('\\') => out.push('\\'),
                Some(';') => out.push_str("\\;"), // kept for list splitting
                Some(o) => {
                    out.push('\\');
                    out.push(o)
                }
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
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

    /// Set the raw (already escaped) value.
    pub fn set_raw(&mut self, group: &str, key: &str, raw: String) {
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

    fn raw(&self, group: &str, key: &str) -> Option<&str> {
        self.groups
            .iter()
            .find(|(g, _)| g == group)
            .and_then(|(_, kv)| kv.iter().find(|(k, _)| k == key))
            .map(|(_, v)| v.as_str())
    }

    pub fn get_string(&self, group: &str, key: &str) -> Option<String> {
        self.raw(group, key).map(|r| unescape_value(r).replace("\\;", ";"))
    }

    pub fn get_string_list(&self, group: &str, key: &str) -> Option<Vec<String>> {
        let raw = self.raw(group, key)?;
        let un = unescape_value(raw);
        let mut out = Vec::new();
        let mut cur = String::new();
        let mut it = un.chars().peekable();
        while let Some(c) = it.next() {
            if c == '\\' && it.peek() == Some(&';') {
                it.next();
                cur.push(';');
            } else if c == ';' {
                out.push(std::mem::take(&mut cur));
            } else {
                cur.push(c);
            }
        }
        if !cur.is_empty() {
            out.push(cur);
        }
        Some(out)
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
            if !is_key_name(k) {
                if strict {
                    return Err(bad("invalid key name"));
                }
                continue;
            }
            kf.set_raw(&g, k, v.to_string());
        }
        Ok(kf)
    }
}

/// `g_ascii_isspace`: space, `\t`, `\n`, `\f`, `\r` (not `\v`, unlike C's
/// isspace); never a Unicode space (U+00A0 and the like are part of a key
/// or value in GLib).
pub fn is_glib_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\x0c' | '\r')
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

/// `g_key_file_is_group_name`.
fn is_group_name(g: &str) -> bool {
    !g.is_empty() && !g.chars().any(|c| c == '[' || c == ']' || c.is_ascii_control())
}

/// `g_key_file_is_key_name`: no `=`, `[`, `]` in the name, no space at
/// either end, then an optional `[locale]` of alphanumerics and `-_.@`.
fn is_key_name(k: &str) -> bool {
    let name_end = k.find(['=', '[', ']']).unwrap_or(k.len());
    let name = &k[..name_end];
    if name.is_empty() || name.starts_with(' ') || name.ends_with(' ') {
        return false;
    }
    let rest = &k[name_end..];
    if rest.is_empty() {
        return true;
    }
    let Some(loc) = rest.strip_prefix('[').and_then(|r| r.strip_suffix(']')) else {
        return false;
    };
    loc.chars()
        .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | '@'))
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
}
