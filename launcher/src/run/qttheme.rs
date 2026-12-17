// SPDX-License-Identifier: GPL-3.0-or-later
//
//! [+] Host theming for Qt (architecture.md 6.13): which platform-theme and
//! style plugins the host selects (`QT_QPA_PLATFORMTHEME`,
//! `QT_STYLE_OVERRIDE`, a style key in the configuration of the platform
//! theme), where the host's Nix profiles have them, and whether a plugin fits
//! the app's Qt. Nothing here knows a plugin by name: a plugin's
//! configuration and theme directories are those named like its keys.
//!
//! Plugins are code. Only plugin files whose realpath is in the store, found
//! in a plugin directory whose realpath is in the store (a Nix profile or a
//! store entry of the host's `QT_PLUGIN_PATH`), are considered; a plugin that
//! lies in a profile's own store path (a merged file, never seen in practice)
//! is not, so a profile is never bound. Qt reads a plugin's keys and Qt
//! version from its metadata (an ELF note `qt-project!` in Qt 6, the
//! `QTMETADATA !` blob in Qt 5); so does this module. A plugin is only used
//! when it was linked against the qtbase build the app runs: theme plugins use Qt's
//! private API, which has no binary compatibility promise, so a mismatch is
//! skipped (debug log) rather than risking a crash.

use std::collections::{BTreeMap, BTreeSet};

use super::theming::{valid_name, LinkPolicy};
use crate::util;

/// Largest plugin file that is read for its metadata.
const MAX_PLUGIN_SIZE: u64 = 64 << 20;
/// Largest toolkit configuration file that is read.
const MAX_CONF_SIZE: u64 = 1 << 20;

/// Plugin subdirectories of a Qt plugin directory that host theming uses.
pub const PLATFORMTHEMES: &str = "platformthemes";
pub const STYLES: &str = "styles";

/// In the sandbox: `<QT_PLUGINS>/<major>/{platformthemes,styles}/<file>`.
pub const QT_PLUGINS: &str = "/run/host/qt-plugins";

/// A Qt version `major.minor.patch`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct QtVer(pub u32, pub u32, pub u32);

impl std::fmt::Display for QtVer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

/// `6.12.0` / `5.15.19` at the start of `s`, followed by the end or `-`.
fn parse_version(s: &str) -> Option<QtVer> {
    let end = s.find('-').unwrap_or(s.len());
    let parts: Vec<&str> = s[..end].split('.').collect();
    if parts.len() < 2 || parts.len() > 3 {
        return None;
    }
    let n = |p: &str| -> Option<u32> {
        if p.is_empty() || p.len() > 4 || !p.bytes().all(|b| b.is_ascii_digit()) {
            None
        } else {
            p.parse().ok()
        }
    };
    Some(QtVer(
        n(parts[0])?,
        n(parts[1])?,
        parts.get(2).map(|p| n(p)).unwrap_or(Some(0))?,
    ))
}

/// Qt version of a store path named `<hash>-qtbase-<version>[-<output>]`.
pub fn qtbase_version(store_path: &str) -> Option<QtVer> {
    let base = util::basename(store_path);
    if !util::is_store_basename(&base) {
        return None;
    }
    parse_version(base[33..].strip_prefix("qtbase-")?)
}

/// The qtbase store paths of the app's store closure, by Qt major version.
pub fn app_qtbase<'a>(closure: impl IntoIterator<Item = &'a String>) -> BTreeMap<u32, BTreeSet<String>> {
    let mut m: BTreeMap<u32, BTreeSet<String>> = BTreeMap::new();
    for p in closure {
        if let Some(v) = qtbase_version(p) {
            m.entry(v.0).or_default().insert(p.clone());
        }
    }
    m
}

fn find_all(hay: &[u8], needle: &[u8]) -> Vec<usize> {
    let mut v = Vec::new();
    if needle.is_empty() || hay.len() < needle.len() {
        return v;
    }
    let first = needle[0];
    let mut i = 0;
    while i + needle.len() <= hay.len() {
        match hay[i..hay.len() + 1 - needle.len()].iter().position(|&b| b == first) {
            Some(off) => {
                let j = i + off;
                if &hay[j..j + needle.len()] == needle {
                    v.push(j);
                }
                i = j + 1;
            }
            None => break,
        }
    }
    v
}

/// The qtbase store paths a binary was linked against: the store paths
/// `<store>/<hash>-qtbase-<version>[-<output>]` in its strings (RUNPATH).
pub fn linked_qtbase(data: &[u8], store: &str) -> BTreeSet<String> {
    let mut s = BTreeSet::new();
    let prefix_len = store.len() + 1 + 32;
    for pos in find_all(data, b"-qtbase-") {
        if pos < prefix_len {
            continue;
        }
        let start = pos - prefix_len;
        let Ok(head) = std::str::from_utf8(&data[start..pos]) else {
            continue;
        };
        let Some(hash) = head.strip_prefix(store).and_then(|h| h.strip_prefix('/')) else {
            continue;
        };
        if !util::is_store_basename(&format!("{}-x", hash)) {
            continue;
        }
        let tail = &data[pos..data.len().min(pos + 8 + 48)];
        let n = tail
            .iter()
            .position(|b| !(b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b'+')))
            .unwrap_or(tail.len());
        if n < tail.len() && !matches!(tail[n], b'/' | b':' | 0) {
            continue;
        }
        let Ok(t) = std::str::from_utf8(&tail[..n]) else {
            continue;
        };
        let root = format!("{}/{}{}", store, hash, t);
        let base = format!("{}{}", hash, t);
        if util::is_store_basename(&base) && parse_version(&t[8..]).is_some() {
            s.insert(root);
        }
    }
    s
}

// ---- plugin metadata (CBOR, Qt >= 5.15) ----

#[derive(Debug, Clone, PartialEq)]
enum Cbor {
    Int(i128),
    Text(String),
    Array(Vec<Cbor>),
    Map(Vec<(Cbor, Cbor)>),
    Other,
}

struct Reader<'a> {
    d: &'a [u8],
    i: usize,
    budget: usize,
}

impl<'a> Reader<'a> {
    fn byte(&mut self) -> Option<u8> {
        let b = *self.d.get(self.i)?;
        self.i += 1;
        Some(b)
    }

    fn uint(&mut self, n: usize) -> Option<u64> {
        let bytes = self.d.get(self.i..self.i + n)?;
        self.i += n;
        Some(bytes.iter().fold(0u64, |a, &b| (a << 8) | b as u64))
    }

    /// The argument of an initial byte: `None` for indefinite length.
    fn arg(&mut self, ai: u8) -> Option<Option<u64>> {
        Some(match ai {
            0..=23 => Some(ai as u64),
            24 => Some(self.uint(1)?),
            25 => Some(self.uint(2)?),
            26 => Some(self.uint(4)?),
            27 => Some(self.uint(8)?),
            31 => None,
            _ => return None,
        })
    }

    fn at_break(&mut self) -> bool {
        if self.d.get(self.i) == Some(&0xff) {
            self.i += 1;
            true
        } else {
            false
        }
    }

    fn item(&mut self, depth: u32) -> Option<Cbor> {
        if depth > 16 || self.budget == 0 {
            return None;
        }
        self.budget -= 1;
        let b = self.byte()?;
        let (major, ai) = (b >> 5, b & 0x1f);
        if major == 7 {
            // simple values and floats: the argument bytes are the value
            return match ai {
                31 => None,
                _ => self.arg(ai).map(|_| Cbor::Other),
            };
        }
        let arg = self.arg(ai)?;
        match (major, arg) {
            (0, Some(n)) => Some(Cbor::Int(n as i128)),
            (1, Some(n)) => Some(Cbor::Int(-1 - n as i128)),
            (2 | 3, Some(n)) => {
                let n = usize::try_from(n).ok()?;
                let bytes = self.d.get(self.i..self.i.checked_add(n)?)?;
                self.i += n;
                Some(if major == 3 {
                    Cbor::Text(String::from_utf8(bytes.to_vec()).ok()?)
                } else {
                    Cbor::Other
                })
            }
            (2 | 3, None) => {
                let mut s = String::new();
                while !self.at_break() {
                    match self.item(depth + 1)? {
                        Cbor::Text(t) => s.push_str(&t),
                        _ if major == 2 => {}
                        _ => return None,
                    }
                }
                Some(if major == 3 { Cbor::Text(s) } else { Cbor::Other })
            }
            (4, n) => {
                let mut v = Vec::new();
                match n {
                    Some(n) => {
                        for _ in 0..n.min(4096) {
                            v.push(self.item(depth + 1)?);
                        }
                    }
                    None => {
                        while !self.at_break() {
                            v.push(self.item(depth + 1)?);
                        }
                    }
                }
                Some(Cbor::Array(v))
            }
            (5, n) => {
                let mut v = Vec::new();
                match n {
                    Some(n) => {
                        for _ in 0..n.min(4096) {
                            let k = self.item(depth + 1)?;
                            v.push((k, self.item(depth + 1)?));
                        }
                    }
                    None => {
                        while !self.at_break() {
                            let k = self.item(depth + 1)?;
                            v.push((k, self.item(depth + 1)?));
                        }
                    }
                }
                Some(Cbor::Map(v))
            }
            (6, Some(_)) => self.item(depth + 1),
            _ => None,
        }
    }
}

fn map_get<'a>(m: &'a Cbor, key: &Cbor) -> Option<&'a Cbor> {
    match m {
        Cbor::Map(v) => v.iter().find(|(k, _)| k == key).map(|(_, v)| v),
        _ => None,
    }
}

/// What kind of plugin, from its interface ID.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    PlatformTheme,
    Style,
}

impl Kind {
    pub fn subdir(self) -> &'static str {
        match self {
            Kind::PlatformTheme => PLATFORMTHEMES,
            Kind::Style => STYLES,
        }
    }
}

/// A Qt plugin's metadata.
#[derive(Debug, Clone, PartialEq)]
pub struct PluginMeta {
    pub major: u32,
    pub minor: u32,
    pub kind: Kind,
    /// Lower case, as Qt compares them.
    pub keys: Vec<String>,
}

/// The metadata of a Qt 5.15 / Qt 6 plugin binary (`QTMETADATA !` or the
/// `qt-project!` ELF note: a 4-byte header `version, major, minor, flags`
/// and a CBOR map with the IID at key 2 and the JSON metadata at key 4).
pub fn parse_plugin_meta(data: &[u8]) -> Option<PluginMeta> {
    let mut starts: Vec<usize> = find_all(data, b"QTMETADATA !")
        .into_iter()
        .chain(find_all(data, b"qt-project!\0"))
        .map(|p| p + 12)
        .collect();
    starts.sort();
    for h in starts {
        let Some(hdr) = data.get(h..h + 4) else { continue };
        let (major, minor) = (hdr[1] as u32, hdr[2] as u32);
        if !(5..=7).contains(&major) {
            continue;
        }
        let mut r = Reader {
            d: data,
            i: h + 4,
            budget: 4096,
        };
        let Some(m) = r.item(0) else { continue };
        let Some(Cbor::Text(iid)) = map_get(&m, &Cbor::Int(2)) else {
            continue;
        };
        let kind = if iid.contains(".QPA.QPlatformThemeFactoryInterface") {
            Kind::PlatformTheme
        } else if iid.contains(".QStyleFactoryInterface") {
            Kind::Style
        } else {
            return None;
        };
        let keys = match map_get(&m, &Cbor::Int(4)).and_then(|md| map_get(md, &Cbor::Text("Keys".into()))) {
            Some(Cbor::Array(a)) => a
                .iter()
                .filter_map(|k| match k {
                    Cbor::Text(t) => Some(t.to_lowercase()),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        };
        return Some(PluginMeta {
            major,
            minor,
            kind,
            keys,
        });
    }
    None
}

// ---- what the host selects ----

/// Plugin keys the host's environment and configuration select (lower
/// case).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Selection {
    pub platform: Vec<String>,
    pub styles: Vec<String>,
}

/// Keys in a variable's value: Qt accepts a list (`;`, `:`); a `:`
/// may also start parameters, which are never keys a plugin has.
pub fn keys_of(v: &str) -> Vec<String> {
    v.split([';', ':', ','])
        .map(|s| s.trim().to_lowercase())
        .filter(|s| {
            !s.is_empty()
                && s.len() <= 64
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'+'))
        })
        .collect()
}

impl Selection {
    pub fn from_env(platform_theme: Option<&str>, style: Option<&str>) -> Self {
        Selection {
            platform: platform_theme.map(keys_of).unwrap_or_default(),
            styles: style.map(keys_of).unwrap_or_default(),
        }
    }

    /// What the host selects (`host_*`: the host's values of
    /// `QT_QPA_PLATFORMTHEME` and `QT_STYLE_OVERRIDE`) as far as the app's
    /// own environment (`app_*`: its `[Environment]`, from its metadata or
    /// the user's options; `None` = left alone, `Some(None)` = unset) keeps
    /// it: all of the host's keys when the app leaves a variable alone,
    /// those the app names too when it sets its own value, none when it
    /// unsets it. The app's environment only narrows the host's selection:
    /// a key only the app names never selects a plugin, nor a directory.
    pub fn from_host(
        host_platform: Option<&str>,
        host_style: Option<&str>,
        app_platform: Option<Option<&str>>,
        app_style: Option<Option<&str>>,
    ) -> Self {
        let narrowed = |host: Option<&str>, app: Option<Option<&str>>| -> Vec<String> {
            let keys = host.map(keys_of).unwrap_or_default();
            match app {
                None => keys,
                Some(None) => Vec::new(),
                Some(Some(v)) => {
                    let own = keys_of(v);
                    keys.into_iter().filter(|k| own.contains(k)).collect()
                }
            }
        };
        Selection {
            platform: narrowed(host_platform, app_platform),
            styles: narrowed(host_style, app_style),
        }
    }

    pub fn add_style(&mut self, s: &str) {
        for k in keys_of(s) {
            if !self.styles.contains(&k) {
                self.styles.push(k);
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.platform.is_empty() && self.styles.is_empty()
    }

    /// Every selected key, platform themes and styles.
    pub fn keys(&self) -> impl Iterator<Item = &String> {
        self.platform.iter().chain(self.styles.iter())
    }
}

/// Names of the entries of `dir` that are named like one of `keys` (plugin
/// keys, lower case), ignoring case: the configuration and data
/// directories of a plugin are found by its keys (a platform theme or style
/// that keeps its settings in `$XDG_CONFIG_HOME/<key>` or its themes in
/// `<share>/<key>`), never by a list of known plugins. Sorted.
pub fn key_named_entries<'a>(dir: &str, keys: impl IntoIterator<Item = &'a String>) -> Vec<String> {
    let keys: BTreeSet<&String> = keys.into_iter().collect();
    if keys.is_empty() {
        return Vec::new();
    }
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = rd
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| valid_name(n) && keys.contains(&n.to_lowercase()))
        .collect();
    names.sort();
    names
}

/// Every key of the `chosen` plugins (lower case, from their metadata in
/// the store): the names of the configuration and data directories host
/// theming mounts for them. A selected key that no chosen plugin has names
/// nothing, so an environment variable alone never brings a directory in.
pub fn plugin_keys(chosen: &[Plugin]) -> BTreeSet<String> {
    chosen.iter().flat_map(|p| p.meta.keys.iter().cloned()).collect()
}

/// Every value of an INI file (QSettings), unquoted: a platform theme's
/// configuration names the style it applies by the style's key, so the
/// values that equal a style plugin's key select that plugin.
pub fn ini_values(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !(l.starts_with('[') || l.starts_with('#') || l.starts_with(';')))
        .filter_map(|l| l.split_once('=').map(|(_, v)| unquote(v.trim())))
        .filter(|v| !v.is_empty() && v.len() <= 256)
        .collect()
}

fn unquote(v: &str) -> String {
    v.strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(v)
        .to_string()
}

/// Read a configuration file (bounded). `path` is a realpath: it is opened
/// without following any symlink and without blocking, and must be a
/// regular file, so a file swapped for a link or a FIFO after it was
/// checked is not read (security review F5).
pub fn read_conf(path: &str) -> Option<String> {
    use std::io::Read;
    use std::os::fd::AsRawFd;
    let fd = util::open_no_symlinks(path, libc::O_RDONLY | libc::O_NONBLOCK | libc::O_NOCTTY).ok()?;
    let st = util::fstat(fd.as_raw_fd())?;
    if !util::is_type(&st, libc::S_IFREG) || st.st_size as u64 > MAX_CONF_SIZE {
        return None;
    }
    let mut buf = Vec::new();
    std::fs::File::from(fd)
        .take(MAX_CONF_SIZE + 1)
        .read_to_end(&mut buf)
        .ok()?;
    if buf.len() as u64 > MAX_CONF_SIZE {
        return None;
    }
    String::from_utf8(buf).ok()
}

/// Rewrite the file paths in a plugin's configuration file (INI) so they
/// resolve in the sandbox: in every value (a comma-separated list is taken
/// item by item), an absolute path below the host directory `host_dir`
/// points at the same file below `sandbox_dir`; any other absolute path is
/// resolved with `resolve` (store targets only; `None` leaves it as is).
/// Everything else is kept byte for byte. Returns the new text if something
/// changed.
pub fn rewrite_conf_paths(
    text: &str,
    host_dir: &str,
    sandbox_dir: &str,
    resolve: &mut dyn FnMut(&str) -> Option<String>,
) -> Option<String> {
    let mut changed = false;
    let mut out = String::with_capacity(text.len() + 64);
    for line in text.split_inclusive('\n') {
        let l = line.trim_start();
        let Some(eq) = line
            .find('=')
            .filter(|_| !(l.starts_with('[') || l.starts_with('#') || l.starts_with(';')))
        else {
            out.push_str(line);
            continue;
        };
        out.push_str(&line[..=eq]);
        let mut first = true;
        for item in line[eq + 1..].split(',') {
            if !first {
                out.push(',');
            }
            first = false;
            // the path without surrounding blanks, quotes and line end
            let lead = item.len() - item.trim_start_matches([' ', '\t', '"']).len();
            let core = item[lead..].trim_end_matches([' ', '\t', '"', '\n', '\r']);
            let tail = &item[lead + core.len()..];
            let new = if !core.starts_with('/') {
                None
            } else if let Some(rest) = core.strip_prefix(host_dir).filter(|r| r.starts_with('/')) {
                Some(format!("{}{}", sandbox_dir, rest))
            } else {
                resolve(core).filter(|n| n != core)
            };
            match new {
                Some(n) => {
                    changed = true;
                    out.push_str(&item[..lead]);
                    out.push_str(&n);
                    out.push_str(tail);
                }
                None => out.push_str(item),
            }
        }
    }
    changed.then_some(out)
}

// ---- plugins on the host ----

/// A plugin file found on the host.
#[derive(Debug, Clone, PartialEq)]
pub struct Plugin {
    /// Realpath (in the store).
    pub real: String,
    /// Its store root.
    pub root: String,
    /// File name in the sandbox's plugin directory.
    pub name: String,
    pub meta: PluginMeta,
    /// qtbase store paths it was linked against.
    pub linked: BTreeSet<String>,
}

/// `<profile>/lib/qt-*/plugins` of a Nix profile (real paths).
pub fn profile_plugin_dirs(profile: &str) -> Vec<String> {
    let lib = format!("{}/lib", profile);
    let Ok(rd) = std::fs::read_dir(&lib) else {
        return Vec::new();
    };
    let mut names: Vec<String> = rd
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| n.starts_with("qt-") && valid_name(n))
        .collect();
    names.sort();
    names
        .iter()
        .filter_map(|n| util::realpath(&format!("{}/{}/plugins", lib, n)))
        .filter(|r| util::is_dir(r))
        .collect()
}

/// Platform-theme and style plugins in a Qt plugin directory whose realpath
/// is in the store. A plugin must resolve to a regular file in a store path
/// other than one of `farms` (the host profiles' own store paths).
pub fn scan_plugin_dir(dir: &str, farms: &[String], policy: &LinkPolicy) -> Vec<Plugin> {
    let mut v = Vec::new();
    let Some(dir_real) = util::realpath(dir) else {
        return v;
    };
    if policy.store_root(&dir_real).is_none() {
        crate::debug(&format!(
            "host theming: Qt plugin directory {} is not in the store; not used",
            dir
        ));
        return v;
    }
    for sub in [PLATFORMTHEMES, STYLES] {
        let d = format!("{}/{}", dir_real, sub);
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        let mut names: Vec<String> = rd
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|n| valid_name(n) && n.ends_with(".so"))
            .collect();
        names.sort();
        for name in names {
            let p = format!("{}/{}", d, name);
            let Some(real) = util::realpath(&p) else { continue };
            let Some(root) = policy.store_root(&real) else {
                crate::debug(&format!("host theming: Qt plugin {} is not in the store; not used", p));
                continue;
            };
            if farms.contains(&root) || !util::is_regular(&real) {
                continue;
            }
            let Some(st) = util::stat(&real) else { continue };
            if st.st_size as u64 > MAX_PLUGIN_SIZE {
                continue;
            }
            let Ok(data) = std::fs::read(&real) else { continue };
            let Some(meta) = parse_plugin_meta(&data) else {
                continue;
            };
            if meta.kind.subdir() != sub {
                continue;
            }
            v.push(Plugin {
                linked: linked_qtbase(&data, &policy.store),
                real,
                root,
                name,
                meta,
            });
        }
    }
    v
}

/// Why a plugin cannot be used by the app, if it cannot: `None` = usable.
///
/// `app` holds the qtbase store paths of the app's closure. The plugin must
/// be linked against the very qtbase build the app runs, which is only
/// known when the closure has a single build of each of qtbase's outputs
/// for the plugin's major version: same version, same store path (a
/// rebuild with other patches has another one).
pub fn incompatibility(p: &Plugin, app: &BTreeMap<u32, BTreeSet<String>>) -> Option<String> {
    let major = p.meta.major;
    let Some(roots) = app.get(&major) else {
        return Some(format!("a Qt {} plugin; the app has no Qt {}", major, major));
    };
    let names = |set: &mut dyn Iterator<Item = &String>| set.map(|r| util::basename(r)).collect::<Vec<_>>().join(", ");
    let vers: BTreeSet<QtVer> = roots.iter().filter_map(|r| qtbase_version(r)).collect();
    let mut outputs = BTreeSet::new();
    let unique = roots
        .iter()
        .all(|r| outputs.insert(util::basename(r).get(33..).map(String::from)));
    if vers.len() != 1 || !unique {
        return Some(format!(
            "the app's closure has several Qt {} builds ({}); which one it runs is unknown",
            major,
            names(&mut roots.iter())
        ));
    }
    let v = *vers.iter().next()?;
    if v.1 != p.meta.minor {
        return Some(format!(
            "built for Qt {}.{}; the app uses Qt {}",
            major, p.meta.minor, v
        ));
    }
    let linked: Vec<&String> = p
        .linked
        .iter()
        .filter(|l| qtbase_version(l).map(|lv| lv.0) == Some(major))
        .collect();
    if let Some(bad) = linked.iter().find(|l| qtbase_version(l) != Some(v)) {
        return Some(format!("linked against {}; the app uses Qt {}", util::basename(bad), v));
    }
    if !linked.iter().any(|l| roots.contains(*l)) {
        return Some(format!(
            "linked against {}, not the app's Qt {} ({})",
            if linked.is_empty() {
                format!("no Qt {} build", major)
            } else {
                names(&mut linked.iter().copied())
            },
            v,
            names(&mut roots.iter())
        ));
    }
    None
}

/// The plugins to expose: for each selected key (per Qt major and kind) the
/// first plugin found that has it and fits the app's Qt, plus the other
/// fitting plugins of the same package (qt5ct's style plugin next to its
/// platform theme). One file name per directory.
pub fn choose(found: &[Plugin], sel: &Selection, app: &BTreeMap<u32, BTreeSet<String>>) -> Vec<Plugin> {
    let mut chosen: Vec<Plugin> = Vec::new();
    let mut served: BTreeSet<(u32, Kind, String)> = BTreeSet::new();
    let mut names: BTreeSet<(u32, Kind, String)> = BTreeSet::new();
    let mut take = |p: &Plugin, chosen: &mut Vec<Plugin>| -> bool {
        if !names.insert((p.meta.major, p.meta.kind, p.name.clone())) {
            return false;
        }
        chosen.push(p.clone());
        true
    };
    for p in found {
        let wanted = match p.meta.kind {
            Kind::PlatformTheme => &sel.platform,
            Kind::Style => &sel.styles,
        };
        let keys: Vec<&String> = p.meta.keys.iter().filter(|k| wanted.contains(k)).collect();
        if keys.is_empty() {
            continue;
        }
        // checked before the precedence, so that a mismatch is always
        // reported, wherever the plugin is found
        if let Some(why) = incompatibility(p, app) {
            if app.contains_key(&p.meta.major) {
                crate::debug(&format!("host theming: Qt plugin {} skipped: {}", p.real, why));
            }
            continue;
        }
        if keys
            .iter()
            .all(|k| served.contains(&(p.meta.major, p.meta.kind, (*k).clone())))
        {
            continue;
        }
        if take(p, &mut chosen) {
            for k in keys {
                served.insert((p.meta.major, p.meta.kind, k.clone()));
            }
        }
    }
    let roots: BTreeSet<(u32, String)> = chosen.iter().map(|p| (p.meta.major, p.root.clone())).collect();
    for p in found {
        if roots.contains(&(p.meta.major, p.root.clone()))
            && !chosen.iter().any(|c| c.real == p.real)
            && incompatibility(p, app).is_none()
        {
            take(p, &mut chosen);
        }
    }
    chosen
}

#[cfg(test)]
#[allow(clippy::cloned_ref_to_slice_refs)] // plugin fixtures take owned qtbase paths
mod tests {
    use super::*;

    const H: &str = "0123456789abcdfghijklmnpqrsvwxyz"; // pragma: allowlist secret (a store hash)

    /// A plugin binary as Qt lays it out (`qt-project!` note for Qt 6,
    /// `QTMETADATA !` for Qt 5), with a RUNPATH-like string.
    fn plugin_bytes(major: u8, minor: u8, iid: &str, keys: &[&str], qtbase: &str) -> Vec<u8> {
        let mut d = b"\x7fELF junk QTMETADATA in a string\0".to_vec();
        d.extend(format!("/nix/store/{}-{}/lib:/nix/store/{}-glibc-2.40/lib\0", H, qtbase, H).as_bytes());
        if major >= 6 {
            d.extend(b"\x0c\x00\x00\x00\x70\x00\x00\x00\x01\x00Qtqt-project!\0");
        } else {
            d.extend(b"QTMETADATA !");
        }
        d.extend([if major >= 6 { 1 } else { 0 }, major, minor, 1]);
        d.push(0xbf);
        d.push(0x02);
        d.push(0x78);
        d.push(iid.len() as u8);
        d.extend(iid.as_bytes());
        d.push(0x03);
        d.extend(b"\x6aClassName0");
        d.push(0x04);
        d.push(0xa1);
        d.extend(b"\x64Keys");
        d.push(0x80 | keys.len() as u8);
        for k in keys {
            d.push(0x60 | k.len() as u8);
            d.extend(k.as_bytes());
        }
        d.push(0xff);
        d.extend(b"\0\0trailing");
        d
    }

    const THEME_IID: &str = "org.qt-project.Qt.QPA.QPlatformThemeFactoryInterface.5.1";
    const STYLE_IID: &str = "org.qt-project.Qt.QStyleFactoryInterface";

    #[test]
    fn versions() {
        assert_eq!(
            qtbase_version(&format!("/nix/store/{}-qtbase-6.12.0", H)),
            Some(QtVer(6, 12, 0))
        );
        assert_eq!(
            qtbase_version(&format!("/nix/store/{}-qtbase-5.15.19-bin", H)),
            Some(QtVer(5, 15, 19))
        );
        assert_eq!(qtbase_version(&format!("/nix/store/{}-qtbase-everywhere-src", H)), None);
        assert_eq!(qtbase_version(&format!("/nix/store/{}-qtbase6-1.0", H)), None);
        assert_eq!(qtbase_version("/tmp/x-qtbase-6.1.0"), None);
        let closure: Vec<String> = [
            format!("/nix/store/{}-qtbase-6.12.0", H),
            format!("/nix/store/{}-qtwayland-6.12.0", H),
            format!("/nix/store/{}-glibc-2.40", H),
        ]
        .into();
        let m = app_qtbase(&closure);
        assert_eq!(m.len(), 1);
        assert_eq!(m[&6], [format!("/nix/store/{}-qtbase-6.12.0", H)].into());
    }

    #[test]
    fn metadata_qt6_and_qt5() {
        let d = plugin_bytes(6, 12, THEME_IID, &["qt6ct", "qt5ct"], "qtbase-6.12.0");
        let m = parse_plugin_meta(&d).unwrap();
        assert_eq!((m.major, m.minor, m.kind), (6, 12, Kind::PlatformTheme));
        assert_eq!(m.keys, vec!["qt6ct", "qt5ct"]);
        assert_eq!(linked_qtbase(&d, "/nix/store"), [qb(H, "qtbase-6.12.0")].into());

        let d = plugin_bytes(5, 15, STYLE_IID, &["kvantum", "Kvantum-Dark"], "qtbase-5.15.19");
        let m = parse_plugin_meta(&d).unwrap();
        assert_eq!((m.major, m.minor, m.kind), (5, 15, Kind::Style));
        assert_eq!(m.keys, vec!["kvantum", "kvantum-dark"]);
        assert_eq!(linked_qtbase(&d, "/nix/store"), [qb(H, "qtbase-5.15.19")].into());
        let d = plugin_bytes(5, 15, STYLE_IID, &["kvantum"], "qtbase-5.15.19-bin");
        assert_eq!(linked_qtbase(&d, "/nix/store"), [qb(H, "qtbase-5.15.19-bin")].into());

        // other plugin types, garbage, truncation
        assert!(parse_plugin_meta(&plugin_bytes(
            6,
            12,
            "org.qt-project.Qt.QIconEngineFactoryInterface",
            &["svg"],
            "qtbase-6.12.0"
        ))
        .is_none());
        assert!(parse_plugin_meta(b"QTMETADATA !\x00\x05\x0f\x00\xbf\x02\x78\xff").is_none());
        assert!(parse_plugin_meta(b"no metadata").is_none());
        let d = plugin_bytes(6, 12, THEME_IID, &["qt6ct"], "qtbase-6.12.0");
        let cut = find_all(&d, b"qt6ct")[0];
        assert!(parse_plugin_meta(&d[..cut + 2]).is_none());
        // deeply nested input is refused, not overflowing the stack
        let mut deep = b"QTMETADATA !\x00\x05\x0f\x00".to_vec();
        deep.extend(vec![0x81u8; 10000]);
        assert!(parse_plugin_meta(&deep).is_none());
    }

    #[test]
    fn selection_and_keys() {
        assert_eq!(keys_of("mytheme"), vec!["mytheme"]);
        assert_eq!(keys_of("Theme-A;gtk3"), vec!["theme-a", "gtk3"]);
        assert_eq!(keys_of("x/../y; ok"), vec!["ok"]);
        let mut s = Selection::from_env(Some("mytheme"), None);
        s.add_style("Fancy-Dark");
        s.add_style("fancy-dark");
        assert_eq!(s.keys().collect::<Vec<_>>(), vec!["mytheme", "fancy-dark"]);
        assert!(Selection::from_env(None, None).is_empty());

        let t = std::env::temp_dir().join(format!("flatnix-qtkeys-{}", std::process::id()));
        let t = t.to_str().unwrap();
        let _ = std::fs::remove_dir_all(t);
        for d in ["MyTheme", "fancy", "other", ".fancy"] {
            std::fs::create_dir_all(format!("{}/{}", t, d)).unwrap();
        }
        let keys: BTreeSet<String> = ["mytheme", "fancy", "fancy-dark"]
            .iter()
            .map(|k| k.to_string())
            .collect();
        let got = key_named_entries(t, &keys);
        let none = key_named_entries(t, &BTreeSet::new());
        let _ = std::fs::remove_dir_all(t);
        assert_eq!(got, vec!["MyTheme", "fancy"]);
        assert!(none.is_empty());
        assert!(key_named_entries("/nonexistent-flatnix", &keys).is_empty());
    }

    #[test]
    fn ini_values_and_conf_rewrite() {
        let conf = "[Appearance]\ncolor_scheme_path=/home/u/.config/mytheme/colors/mine.conf\ncustom_palette=true\nstyle=fancy\n# style=commented\n\n[Interface]\nstylesheets=/run/current-system/sw/share/mytheme/qss/a.qss, /home/u/elsewhere.qss\nfont=\"Sans Serif,10,-1,5,50,0,0,0,0,0\"\n";
        let v = ini_values(conf);
        assert!(v.contains(&"fancy".to_string()) && !v.contains(&"commented".to_string()));
        assert!(v.contains(&"Sans Serif,10,-1,5,50,0,0,0,0,0".to_string()));
        assert_eq!(ini_values("[KDE]\nwidgetStyle=\"Breeze\"\n"), vec!["Breeze"]);
        let mut seen = Vec::new();
        let out = rewrite_conf_paths(conf, "/home/u/.config/mytheme", "/s/config/mytheme", &mut |p| {
            seen.push(p.to_string());
            p.starts_with("/run/current-system")
                .then(|| format!("/nix/store/{}-mytheme-1.9/share/mytheme/qss/a.qss", H))
        })
        .unwrap();
        assert!(out.contains("color_scheme_path=/s/config/mytheme/colors/mine.conf\n"));
        assert!(out.contains(&format!(
            "stylesheets=/nix/store/{}-mytheme-1.9/share/mytheme/qss/a.qss, /home/u/elsewhere.qss\n",
            H
        )));
        assert!(out.contains("custom_palette=true\nstyle=fancy\n# style=commented\n"));
        assert!(out.contains("font=\"Sans Serif,10,-1,5,50,0,0,0,0,0\"\n"));
        assert_eq!(
            seen,
            vec![
                "/run/current-system/sw/share/mytheme/qss/a.qss",
                "/home/u/elsewhere.qss"
            ]
        );
        // quoted values keep their quotes, CRLF line ends are kept
        assert_eq!(
            rewrite_conf_paths("[A]\r\np=\"/h/x.conf\"\r\n", "/h", "/s", &mut |_| None).as_deref(),
            Some("[A]\r\np=\"/s/x.conf\"\r\n")
        );
        // a sibling directory with the same prefix is not "below" it
        let c2 = "[Appearance]\ncolor_scheme_path=/home/u/.config/mythemex/a.conf\n";
        assert_eq!(
            rewrite_conf_paths(c2, "/home/u/.config/mytheme", "/s", &mut |_| None),
            None
        );
        // nothing to change; a comment is never rewritten
        assert_eq!(
            rewrite_conf_paths("[Appearance]\nstyle=Fusion\n#p=/h/x\n", "/h", "/s", &mut |_| None),
            None
        );
    }

    /// A qtbase store path.
    fn qb(hash: &str, name: &str) -> String {
        format!("/nix/store/{}-{}", hash, name)
    }

    fn plugin(major: u32, minor: u32, kind: Kind, keys: &[&str], name: &str, root: &str, linked: &[String]) -> Plugin {
        Plugin {
            real: format!("/nix/store/{}-{}/lib/qt/plugins/{}/{}", H, root, kind.subdir(), name),
            root: format!("/nix/store/{}-{}", H, root),
            name: name.into(),
            meta: PluginMeta {
                major,
                minor,
                kind,
                keys: keys.iter().map(|s| s.to_string()).collect(),
            },
            linked: linked.iter().cloned().collect(),
        }
    }

    #[test]
    fn choose_matches_keys_and_versions() {
        let v6 = qb(H, "qtbase-6.12.0");
        let v5 = qb(H, "qtbase-5.15.19");
        let (v6, v5) = (&v6, &v5);
        let found = vec![
            // a qt6ct built against another Qt 6 minor (another nixpkgs)
            plugin(
                6,
                11,
                Kind::PlatformTheme,
                &["qt6ct", "qt5ct"],
                "libqt6ct.so",
                "qt6ct-old",
                &[qb(H, "qtbase-6.11.2")],
            ),
            // same minor, other patch release
            plugin(
                6,
                12,
                Kind::PlatformTheme,
                &["qt6ct", "qt5ct"],
                "libqt6ct.so",
                "qt6ct-patch",
                &[qb(H, "qtbase-6.12.1")],
            ),
            plugin(
                6,
                12,
                Kind::PlatformTheme,
                &["qt6ct", "qt5ct"],
                "libqt6ct.so",
                "qt6ct",
                &[v6.clone()],
            ),
            plugin(
                6,
                12,
                Kind::Style,
                &["qt6ct-style", "qt5ct-style"],
                "libqt6ct-style.so",
                "qt6ct",
                &[v6.clone()],
            ),
            plugin(
                5,
                15,
                Kind::PlatformTheme,
                &["qt5ct", "qt6ct"],
                "libqt5ct.so",
                "qt5ct",
                &[v5.clone()],
            ),
            plugin(
                5,
                15,
                Kind::Style,
                &["qt5ct-style"],
                "libqt5ct-style.so",
                "qt5ct",
                &[v5.clone()],
            ),
            plugin(
                6,
                12,
                Kind::Style,
                &["kvantum", "kvantum-dark"],
                "libkvantum.so",
                "kvantum",
                &[v6.clone()],
            ),
            plugin(6, 12, Kind::Style, &["breeze"], "breeze6.so", "breeze", &[v6.clone()]),
            // a second qt6ct of the right version: the first one wins
            plugin(
                6,
                12,
                Kind::PlatformTheme,
                &["qt6ct"],
                "libqt6ct.so",
                "qt6ct-2",
                &[v6.clone()],
            ),
        ];
        let app6: BTreeMap<u32, BTreeSet<String>> = [(6, [v6.clone()].into())].into();
        let mut sel = Selection::from_env(Some("qt5ct"), None);
        let c = choose(&found, &sel, &app6);
        let got: Vec<(&str, String)> = c
            .iter()
            .map(|p| (p.name.as_str(), util::basename(&p.root)[33..].to_string()))
            .collect();
        assert_eq!(
            got,
            vec![
                ("libqt6ct.so", "qt6ct".to_string()),
                ("libqt6ct-style.so", "qt6ct".to_string())
            ]
        );
        sel.add_style("kvantum");
        let c = choose(&found, &sel, &app6);
        assert!(c.iter().any(|p| p.name == "libkvantum.so"));
        assert!(!c.iter().any(|p| p.name == "breeze6.so"));
        // a Qt 5 app gets the Qt 5 variants
        let app5: BTreeMap<u32, BTreeSet<String>> = [(5, [v5.clone()].into())].into();
        let c = choose(&found, &Selection::from_env(Some("qt5ct"), None), &app5);
        assert_eq!(
            c.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
            vec!["libqt5ct.so", "libqt5ct-style.so"]
        );
        // Qt 6.11 app: only the 6.11 build fits
        let app611: BTreeMap<u32, BTreeSet<String>> = [(6, [qb(H, "qtbase-6.11.2")].into())].into();
        let c = choose(&found, &Selection::from_env(Some("qt6ct"), None), &app611);
        assert_eq!(c.len(), 1);
        assert!(c[0].root.ends_with("-qt6ct-old"));
        // nothing fits: nothing chosen
        let app610: BTreeMap<u32, BTreeSet<String>> = [(6, [qb(H, "qtbase-6.10.0")].into())].into();
        assert!(choose(&found, &Selection::from_env(Some("qt6ct"), None), &app610).is_empty());
        // not a Qt app
        assert!(choose(&found, &Selection::from_env(Some("qt6ct"), None), &BTreeMap::new()).is_empty());
        assert!(incompatibility(&found[1], &app6).unwrap().contains("6.12.1"));
        assert!(incompatibility(&found[0], &app6).unwrap().contains("6.11"));
    }

    /// Security review F4: the plugin must be linked against the qtbase
    /// build the app runs, not just one of the same version.
    #[test]
    fn plugin_needs_the_apps_qtbase_build() {
        const H2: &str = "1123456789abcdfghijklmnpqrsvwxyz"; // pragma: allowlist secret (a store hash)
        let ours = qb(H, "qtbase-6.12.0");
        let theirs = qb(H2, "qtbase-6.12.0");
        let p = plugin(
            6,
            12,
            Kind::Style,
            &["fancy"],
            "libfancy.so",
            "fancy",
            &[theirs.clone()],
        );
        let app: BTreeMap<u32, BTreeSet<String>> = [(6, [ours.clone()].into())].into();
        // same version, another build (other patches): refused
        assert!(incompatibility(&p, &app).unwrap().contains("not the app's"));
        // the very build: fine
        let p_ok = plugin(6, 12, Kind::Style, &["fancy"], "libfancy.so", "fancy", &[ours.clone()]);
        assert_eq!(incompatibility(&p_ok, &app), None);
        // no qtbase found in the plugin: cannot tell, refused
        let p_none = plugin(6, 12, Kind::Style, &["fancy"], "libfancy.so", "fancy", &[]);
        assert!(incompatibility(&p_none, &app).is_some());
        // two Qt 6 versions, or two builds of one output, in the app's
        // closure: which one runs is unknown, refused
        let two: BTreeMap<u32, BTreeSet<String>> = [(6, [ours.clone(), qb(H, "qtbase-6.11.2")].into())].into();
        assert!(incompatibility(&p_ok, &two).unwrap().contains("several"));
        let twice: BTreeMap<u32, BTreeSet<String>> = [(6, [ours.clone(), theirs.clone()].into())].into();
        assert!(incompatibility(&p_ok, &twice).unwrap().contains("several"));
        // the outputs of one build are one build
        let out5 = qb(H, "qtbase-5.15.19");
        let split: BTreeMap<u32, BTreeSet<String>> = [(
            5,
            [out5.clone(), qb(H2, "qtbase-5.15.19-bin"), qb(H2, "qtbase-5.15.19-dev")].into(),
        )]
        .into();
        let p5 = plugin(5, 15, Kind::Style, &["fancy"], "libfancy.so", "fancy", &[out5]);
        assert_eq!(incompatibility(&p5, &split), None);
    }

    /// Security review F2: only the host selects; the app's environment
    /// narrows that, never widens it, and a key no chosen plugin has names
    /// no directory.
    #[test]
    fn app_env_only_narrows_the_host_selection() {
        let s = Selection::from_host(Some("mytheme"), Some("fancy"), None, None);
        assert_eq!(
            (s.platform.clone(), s.styles.clone()),
            (vec!["mytheme".into()], vec!["fancy".into()])
        );
        // the app's metadata names other keys: they select nothing
        let s = Selection::from_host(None, None, Some(Some("gh;rclone")), Some(Some("signal")));
        assert!(s.is_empty());
        let s = Selection::from_host(
            Some("mytheme"),
            Some("fancy"),
            Some(Some("gh;mytheme")),
            Some(Some("other")),
        );
        assert_eq!(
            (s.platform, s.styles),
            (vec!["mytheme".to_string()], Vec::<String>::new())
        );
        // unset by the app: nothing
        assert!(Selection::from_host(Some("mytheme"), None, Some(None), None).is_empty());
        // directory keys are the chosen plugins' metadata keys only
        let p = plugin(
            6,
            12,
            Kind::Style,
            &["fancy", "fancy-dark"],
            "libfancy.so",
            "fancy",
            &[],
        );
        assert_eq!(
            plugin_keys(&[p]),
            ["fancy".to_string(), "fancy-dark".to_string()].into()
        );
        assert!(plugin_keys(&[]).is_empty());
    }

    /// Security review F5: a configuration file swapped for a FIFO or a
    /// symlink is not read (and never blocks the launcher).
    #[test]
    fn read_conf_refuses_fifos_and_links() {
        let t = std::env::temp_dir().join(format!("flatnix-qtconf-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&t);
        std::fs::create_dir_all(&t).unwrap();
        let t = t.canonicalize().unwrap().to_str().unwrap().to_string();
        std::fs::write(format!("{}/a.conf", t), "[A]\nx=1\n").unwrap();
        let fifo = std::ffi::CString::new(format!("{}/fifo.conf", t)).unwrap();
        // SAFETY: valid C string.
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        std::os::unix::fs::symlink(format!("{}/a.conf", t), format!("{}/link.conf", t)).unwrap();
        std::fs::create_dir_all(format!("{}/real", t)).unwrap();
        std::fs::write(format!("{}/real/b.conf", t), "[B]\n").unwrap();
        std::os::unix::fs::symlink(format!("{}/real", t), format!("{}/dirlink", t)).unwrap();
        assert_eq!(read_conf(&format!("{}/a.conf", t)).as_deref(), Some("[A]\nx=1\n"));
        assert_eq!(read_conf(&format!("{}/fifo.conf", t)), None);
        assert_eq!(read_conf(&format!("{}/link.conf", t)), None);
        assert_eq!(read_conf(&format!("{}/dirlink/b.conf", t)), None);
        let _ = std::fs::remove_dir_all(&t);
    }

    #[test]
    fn scan_refuses_non_store_plugins() {
        use std::os::unix::fs::symlink;
        let t = std::env::temp_dir().join(format!("flatnix-qttheme-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&t);
        std::fs::create_dir_all(&t).unwrap();
        let t = t.canonicalize().unwrap().to_str().unwrap().to_string();
        let store = format!("{}/store", t);
        let pkg = format!("{}/{}-qt6ct-0.11", store, H);
        let farm = format!("{}/{}-user-environment", store, "1123456789abcdfghijklmnpqrsvwxyz"); // pragma: allowlist secret
        let pd = format!("{}/lib/qt-6/plugins/platformthemes", pkg);
        std::fs::create_dir_all(&pd).unwrap();
        std::fs::write(
            format!("{}/libqt6ct.so", pd),
            plugin_bytes(6, 12, THEME_IID, &["qt6ct"], "qtbase-6.12.0"),
        )
        .unwrap();
        // the profile: a farm of links, plus a plugin linked to a writable dir
        let fd = format!("{}/lib/qt-6/plugins/platformthemes", farm);
        std::fs::create_dir_all(&fd).unwrap();
        symlink(format!("{}/libqt6ct.so", pd), format!("{}/libqt6ct.so", fd)).unwrap();
        std::fs::create_dir_all(format!("{}/home/plugins", t)).unwrap();
        std::fs::write(
            format!("{}/home/plugins/libevil.so", t),
            plugin_bytes(6, 12, THEME_IID, &["evil"], "qtbase-6.12.0"),
        )
        .unwrap();
        symlink(format!("{}/home/plugins/libevil.so", t), format!("{}/libevil.so", fd)).unwrap();
        // a plugin file inside the farm itself
        std::fs::write(
            format!("{}/libmerged.so", fd),
            plugin_bytes(6, 12, THEME_IID, &["merged"], "qtbase-6.12.0"),
        )
        .unwrap();
        let pol = LinkPolicy {
            store: store.clone(),
            roots: vec![],
        };
        assert_eq!(profile_plugin_dirs(&farm), vec![format!("{}/lib/qt-6/plugins", farm)]);
        let found = scan_plugin_dir(&format!("{}/lib/qt-6/plugins", farm), std::slice::from_ref(&farm), &pol);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].real, format!("{}/libqt6ct.so", pd));
        assert_eq!(found[0].root, pkg);
        assert_eq!(found[0].meta.keys, vec!["qt6ct"]);
        // a plugin directory outside the store is not read
        assert!(scan_plugin_dir(&format!("{}/home/plugins", t), &[], &pol).is_empty());
        let _ = std::fs::remove_dir_all(&t);
    }
}
