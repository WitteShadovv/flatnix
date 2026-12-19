// SPDX-License-Identifier: GPL-3.0-or-later
//
//! [+] The session bus's service directories, in the order the bus searches
//! them: what dbus-daemon and dbus-broker-launch read from the session bus
//! configuration (`<servicedir>`, `<standard_session_servicedirs/>`,
//! `<include>`, `<includedir>`). The launcher uses them to tell which
//! program the bus would start for a name below an app's own ID
//! (portal.rs foreign_activatable_in_subtree). A small tag scanner, not an
//! XML parser: the configuration is trusted host data, and only these four
//! elements matter.

use std::collections::HashSet;

/// The main session configuration files, in the order they are tried: the
/// one in the data directory (dbus 1.10 and later, which includes the
/// /etc file itself), then the one in /etc (NixOS, older dbus).
pub const SESSION_CONFS: &[&str] = &["/usr/share/dbus-1/session.conf", "/etc/dbus-1/session.conf"];

/// What `<standard_session_servicedirs/>` stands for: dbus's
/// `_dbus_set_up_transient_session_servicedirs` and
/// `_dbus_get_standard_session_servicedirs`.
#[derive(Debug, Clone, Default)]
pub struct StandardDirs {
    /// `$XDG_RUNTIME_DIR`, if set.
    pub runtime_dir: Option<String>,
    /// `$XDG_DATA_HOME` (default `~/.local/share`).
    pub data_home: String,
    /// `$XDG_DATA_DIRS` (default `/usr/local/share:/usr/share`).
    pub data_dirs: Vec<String>,
}

impl StandardDirs {
    /// The standard session service directories, searched in this order:
    /// the transient directory in `$XDG_RUNTIME_DIR`, `$XDG_DATA_HOME`,
    /// each of `$XDG_DATA_DIRS`, and the bus's own data directory (on most
    /// systems /usr/share; on NixOS a store path the configuration also
    /// lists as a `<servicedir>`).
    pub fn service_dirs(&self) -> Vec<String> {
        let mut v = Vec::new();
        if let Some(rt) = &self.runtime_dir {
            v.push(format!("{}/dbus-1/services", rt.trim_end_matches('/')));
        }
        for d in std::iter::once(&self.data_home)
            .chain(self.data_dirs.iter())
            .map(String::as_str)
            .chain(std::iter::once("/usr/share"))
        {
            v.push(format!("{}/dbus-1/services", d.trim_end_matches('/')));
        }
        v.retain(|d| d.starts_with('/'));
        v
    }

    /// From the environment, as the bus started by this session would see
    /// it; `data_home` is the launcher's `$XDG_DATA_HOME`.
    pub fn from_env(runtime_dir: &str, data_home: &str) -> StandardDirs {
        let xdd = std::env::var("XDG_DATA_DIRS")
            .ok()
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
        StandardDirs {
            runtime_dir: Some(runtime_dir.to_string()),
            data_home: data_home.to_string(),
            data_dirs: xdd.split(':').filter(|d| !d.is_empty()).map(str::to_string).collect(),
        }
    }
}

/// The session bus's service directories in its search order: those of
/// the first file of `confs` that exists, or the standard ones when none
/// does. A directory listed twice keeps its first place, as in the bus.
pub fn session_service_dirs(confs: &[&str], std_dirs: &StandardDirs) -> Vec<String> {
    let mut out = Vec::new();
    match confs.iter().find(|c| std::path::Path::new(c).is_file()) {
        Some(c) => {
            let mut seen = HashSet::new();
            read_config(c, std_dirs, &mut out, &mut seen, 0);
        }
        None => out = std_dirs.service_dirs(),
    }
    let mut seen = HashSet::new();
    out.retain(|d| seen.insert(d.clone()));
    out
}

/// One element of a configuration file that names directories.
#[derive(Debug, PartialEq, Eq)]
enum Item {
    ServiceDir(String),
    StandardSessionDirs,
    Include(String),
    IncludeDir(String),
}

const MAX_DEPTH: usize = 16;

fn read_config(path: &str, std_dirs: &StandardDirs, out: &mut Vec<String>, seen: &mut HashSet<String>, depth: usize) {
    if depth > MAX_DEPTH {
        return;
    }
    let real = crate::util::realpath(path).unwrap_or_else(|| path.to_string());
    if !seen.insert(real) {
        return;
    }
    let Ok(data) = std::fs::read(path) else { return };
    let base = crate::util::dirname(path);
    let abs = |p: &str| {
        if p.starts_with('/') {
            p.to_string()
        } else {
            format!("{}/{}", base, p)
        }
    };
    for item in scan(&String::from_utf8_lossy(&data)) {
        match item {
            Item::ServiceDir(d) => out.push(abs(&d)),
            Item::StandardSessionDirs => out.extend(std_dirs.service_dirs()),
            // a missing file is skipped (`ignore_missing`; without it the
            // bus would not have started)
            Item::Include(p) => read_config(&abs(&p), std_dirs, out, seen, depth + 1),
            Item::IncludeDir(d) => {
                let Ok(rd) = std::fs::read_dir(abs(&d)) else { continue };
                let mut files: Vec<String> = rd
                    .flatten()
                    .map(|e| e.path().to_string_lossy().into_owned())
                    .filter(|p| p.ends_with(".conf"))
                    .collect();
                files.sort();
                for f in files {
                    read_config(&f, std_dirs, out, seen, depth + 1);
                }
            }
        }
    }
}

/// The directory elements of a configuration file's text, in order.
/// Comments, processing instructions and the doctype are skipped; an
/// `<include if_selinux_enabled="yes">` is skipped too (an SELinux policy
/// file never names service directories).
fn scan(text: &str) -> Vec<Item> {
    let mut items = Vec::new();
    let mut rest = text;
    while let Some(i) = rest.find('<') {
        rest = &rest[i..];
        if let Some(r) = rest.strip_prefix("<!--") {
            rest = r.find("-->").map_or("", |j| &r[j + 3..]);
            continue;
        }
        let Some(end) = rest.find('>') else { break };
        let tag = &rest[1..end];
        rest = &rest[end + 1..];
        if tag.starts_with('?') || tag.starts_with('!') || tag.starts_with('/') {
            continue;
        }
        let self_closing = tag.ends_with('/');
        let tag = tag.trim_end_matches('/');
        let (name, attrs) = tag.split_once(char::is_whitespace).unwrap_or((tag, ""));
        let text_until_close = |rest: &mut &str| -> Option<String> {
            if self_closing {
                return None;
            }
            let close = format!("</{}>", name);
            let j = rest.find(&close)?;
            let t = unescape(rest[..j].trim());
            *rest = &rest[j + close.len()..];
            (!t.is_empty()).then_some(t)
        };
        match name {
            "standard_session_servicedirs" => {
                items.push(Item::StandardSessionDirs);
                if !self_closing {
                    if let Some(j) = rest.find("</standard_session_servicedirs>") {
                        rest = &rest[j..];
                    }
                }
            }
            "servicedir" => {
                if let Some(t) = text_until_close(&mut rest) {
                    items.push(Item::ServiceDir(t));
                }
            }
            "includedir" => {
                if let Some(t) = text_until_close(&mut rest) {
                    items.push(Item::IncludeDir(t));
                }
            }
            "include" => {
                let selinux = attr(attrs, "if_selinux_enabled").as_deref() == Some("yes");
                if let Some(t) = text_until_close(&mut rest) {
                    if !selinux {
                        items.push(Item::Include(t));
                    }
                }
            }
            _ => {}
        }
    }
    items
}

/// The value of attribute `name` in a tag's attribute text.
fn attr(attrs: &str, name: &str) -> Option<String> {
    let mut rest = attrs;
    while let Some(i) = rest.find(name) {
        let before_ok = i == 0 || rest[..i].ends_with(char::is_whitespace);
        let after = rest[i + name.len()..].trim_start();
        if before_ok {
            if let Some(v) = after.strip_prefix('=') {
                let v = v.trim_start();
                let q = v.chars().next()?;
                if q == '"' || q == '\'' {
                    let v = &v[1..];
                    return v.find(q).map(|j| unescape(&v[..j]));
                }
            }
        }
        rest = &rest[i + name.len()..];
    }
    None
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn std_dirs() -> StandardDirs {
        StandardDirs {
            runtime_dir: Some("/run/user/1000".into()),
            data_home: "/home/u/.local/share".into(),
            data_dirs: vec!["/a/share".into(), "/b/share/".into()],
        }
    }

    const STD: [&str; 5] = [
        "/run/user/1000/dbus-1/services",
        "/home/u/.local/share/dbus-1/services",
        "/a/share/dbus-1/services",
        "/b/share/dbus-1/services",
        "/usr/share/dbus-1/services",
    ];

    struct Tmp(String);
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    fn tmp(tag: &str) -> Tmp {
        let d = std::env::temp_dir().join(format!("flatnix-busconf-{}-{}", tag, std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Tmp(crate::util::realpath(d.to_str().unwrap()).unwrap())
    }

    #[test]
    fn standard_dirs_in_bus_order() {
        assert_eq!(std_dirs().service_dirs(), STD);
        let none = StandardDirs {
            runtime_dir: None,
            data_home: "/h".into(),
            data_dirs: vec!["relative".into()],
        };
        assert_eq!(
            none.service_dirs(),
            ["/h/dbus-1/services", "/usr/share/dbus-1/services"]
        );
    }

    /// The elements that name directories, in document order; comments,
    /// the doctype and other elements are skipped.
    #[test]
    fn scanner() {
        let text = r#"<?xml version="1.0"?>
<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-BUS Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <!-- <servicedir>/commented/out</servicedir> <include>x.conf</include> -->
  <standard_session_servicedirs />
  <policy context="default"><allow own="*"/></policy>
  <servicedir> /s/one </servicedir><servicedir>/s/a&amp;b</servicedir>
  <servicedir></servicedir>
  <include ignore_missing="yes">local.conf</include>
  <include if_selinux_enabled="yes" selinux_root_relative="yes">contexts/dbus_contexts</include>
  <includedir>session.d</includedir>
  <standard_session_servicedirs></standard_session_servicedirs>
</busconfig>"#;
        assert_eq!(
            scan(text),
            [
                Item::StandardSessionDirs,
                Item::ServiceDir("/s/one".into()),
                Item::ServiceDir("/s/a&b".into()),
                Item::Include("local.conf".into()),
                Item::IncludeDir("session.d".into()),
                Item::StandardSessionDirs,
            ]
        );
        assert_eq!(scan("<servicedir>/x"), []);
        assert_eq!(scan("<!-- unterminated <servicedir>/x</servicedir>"), []);
        assert_eq!(
            attr(r#"a="1" ignore_missing='yes'"#, "ignore_missing").as_deref(),
            Some("yes")
        );
        assert_eq!(attr(r#"xignore_missing="yes""#, "ignore_missing"), None);
    }

    /// The bus's order: `<servicedir>`s and the standard directories where
    /// the configuration names them, included files (relative to the file
    /// that includes them) and every `*.conf` of an `<includedir>` at
    /// their place; a directory listed twice keeps its first place.
    #[test]
    fn config_files_in_order() {
        let t = tmp("order");
        let d = &t.0;
        std::fs::create_dir_all(format!("{}/session.d", d)).unwrap();
        std::fs::write(
            format!("{}/session.conf", d),
            format!(
                "<busconfig><servicedir>/first</servicedir><standard_session_servicedirs/>\
                 <include ignore_missing=\"yes\">local.conf</include>\
                 <include ignore_missing=\"yes\">missing.conf</include>\
                 <includedir>session.d</includedir><includedir>/nonexistent.d</includedir>\
                 <servicedir>/a/share/dbus-1/services</servicedir>\
                 <servicedir>rel/services</servicedir>\
                 <include>{}/session.conf</include></busconfig>",
                d
            ),
        )
        .unwrap();
        std::fs::write(
            format!("{}/local.conf", d),
            "<busconfig><servicedir>/local</servicedir></busconfig>",
        )
        .unwrap();
        std::fs::write(
            format!("{}/session.d/b.conf", d),
            "<busconfig><servicedir>/from-b</servicedir></busconfig>",
        )
        .unwrap();
        std::fs::write(
            format!("{}/session.d/a.conf", d),
            "<busconfig><servicedir>/from-a</servicedir></busconfig>",
        )
        .unwrap();
        std::fs::write(
            format!("{}/session.d/c.conf.disabled", d),
            "<busconfig><servicedir>/disabled</servicedir></busconfig>",
        )
        .unwrap();
        let conf = format!("{}/session.conf", d);
        let got = session_service_dirs(&["/nonexistent/session.conf", &conf], &std_dirs());
        let mut want = vec!["/first".to_string()];
        want.extend(STD.iter().map(|s| s.to_string()));
        want.extend(["/local", "/from-a", "/from-b"].map(String::from));
        want.push(format!("{}/rel/services", d));
        assert_eq!(got, want);
    }

    /// Without a configuration file the bus would use its built-in one:
    /// the standard directories.
    #[test]
    fn missing_config_means_standard_dirs() {
        assert_eq!(session_service_dirs(&["/nonexistent/session.conf"], &std_dirs()), STD);
        assert_eq!(session_service_dirs(&[], &std_dirs()), STD);
    }

    /// NixOS writes `<servicedir>`s of services.dbus.packages after the
    /// standard directories; a file that includes itself ends.
    #[test]
    fn nixos_layout_and_loops() {
        let t = tmp("nixos");
        let d = &t.0;
        let conf = format!("{}/session.conf", d);
        std::fs::write(
            &conf,
            "<busconfig>\n  <standard_session_servicedirs/>\n<!-- Include legacy configuration location -->\n  \n\
             <servicedir>/nix/store/x-gcr/share/dbus-1/services</servicedir>\
             <includedir>/nix/store/x-gcr/etc/dbus-1/session.d</includedir>\
             <include>session.conf</include></busconfig>",
        )
        .unwrap();
        let got = session_service_dirs(&[&conf], &std_dirs());
        let mut want: Vec<String> = STD.iter().map(|s| s.to_string()).collect();
        want.push("/nix/store/x-gcr/share/dbus-1/services".into());
        assert_eq!(got, want);
    }
}
