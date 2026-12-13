// SPDX-License-Identifier: LGPL-2.1-or-later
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

    /// Lenient parser (comments and blank lines ignored).
    pub fn parse(data: &str) -> Self {
        let mut kf = KeyFile::new();
        let mut cur: Option<String> = None;
        for line in data.lines() {
            let l = line.trim_start();
            if l.is_empty() || l.starts_with('#') {
                continue;
            }
            if l.starts_with('[') {
                if let Some(end) = l.find(']') {
                    let g = l[1..end].to_string();
                    kf.group_mut(&g);
                    cur = Some(g);
                }
                continue;
            }
            if let (Some(g), Some(eq)) = (&cur, l.find('=')) {
                let k = l[..eq].trim_end().to_string();
                let v = l[eq + 1..].trim_start().to_string();
                let g = g.clone();
                kf.set_raw(&g, &k, v);
            }
        }
        kf
    }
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
}
