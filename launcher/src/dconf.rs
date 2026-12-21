// SPDX-License-Identifier: GPL-3.0-or-later
//
//! The dconf defaults, locks and settings an app gets in its sandbox,
//! as Flatpak's `flatpak_run_add_dconf_args` (`common/flatpak-run.c`)
//! computes them, with a reader for dconf's databases in place of
//! libdconf: the profile (`dconf-engine-profile.c`), its sources
//! (`dconf-engine-source-*.c`) and the engine's read, list and lock rules
//! (`dconf-engine.c`). Off unless the profile's `options.dconf` is set
//! (security-tradeoffs.md 4.14).
//!
//! What it makes, for an app ID and its `[X-DConf]` keys:
//!
//! - `defaults`: a key file of the system's default values (the values
//!   a user would see after a reset, so not the user's own) under the
//!   app's own dconf path (its ID with `.` as `/`) and the `paths` of the
//!   entry, which the launcher binds at `/etc/glib-2.0/settings/defaults`;
//! - `locks`: the system's locks under the same paths, one key per line,
//!   bound at `/etc/glib-2.0/settings/locks`;
//! - `values`: the user's own values under `migrate-path`, only when that
//!   path is the app's own (Flatpak's `flatpak_dconf_path_is_similar`),
//!   and of the single keys `paths` names below it (Flatpak takes any key
//!   `paths` names). The launcher writes them to
//!   the app's `config/glib-2.0/settings/keyfile` when that does not exist
//!   yet (the first start), and never again.
//!
//! GLib's keyfile settings backend reads the three files in a sandbox
//! that has no access to dconf itself.

use crate::gvariant::{self, Type, Value};
use crate::gvdb::{self, Gvdb, Table};
use crate::keyfile::{self, KeyFile};
use std::collections::BTreeSet;

/// Largest database file read; a bigger one is skipped.
pub const DB_MAX_BYTES: u64 = 32 << 20;
/// Most keys and directories one launch visits.
pub const MAX_ENTRIES: usize = 100_000;
/// Most bytes of the three files together.
pub const MAX_OUTPUT_BYTES: usize = 8 << 20;
/// Most directory levels the walk descends below the path it starts at
/// (the walk recurses; real settings are a few levels deep).
pub const MAX_DEPTH: usize = 256;

/// Where dconf looks, from the launcher's environment.
#[derive(Clone, Debug)]
pub struct Env {
    pub uid: u32,
    /// `g_get_user_config_dir()`
    pub config_home: String,
    /// `g_get_user_runtime_dir()`
    pub runtime_dir: String,
    /// `g_get_system_data_dirs()`
    pub data_dirs: Vec<String>,
    /// `DCONF_PROFILE`
    pub profile: Option<String>,
    /// dconf's `SYSCONFDIR`
    pub sysconfdir: String,
}

impl Env {
    /// The launcher's environment, with the directories it already
    /// resolved.
    pub fn from_env(uid: u32, config_home: &str, runtime_dir: &str) -> Env {
        let data_dirs = std::env::var("XDG_DATA_DIRS")
            .ok()
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "/usr/local/share/:/usr/share/".into())
            .split(':')
            .filter(|d| !d.is_empty())
            .map(str::to_string)
            .collect();
        Env {
            uid,
            config_home: config_home.to_string(),
            runtime_dir: runtime_dir.to_string(),
            data_dirs,
            profile: std::env::var("DCONF_PROFILE").ok().filter(|p| !p.is_empty()),
            sysconfdir: "/etc".into(),
        }
    }
}

/// `DConfReadFlags`
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Read {
    /// `DCONF_READ_DEFAULT_VALUE`: the value after a reset.
    Default,
    /// `DCONF_READ_USER_VALUE`: the user's own value, locks ignored.
    User,
}

/// One database of a profile.
pub struct Source {
    pub writable: bool,
    values: Option<Gvdb>,
    locks: Option<Table>,
}

impl Source {
    /// A source from the bytes of its database (`None`: the file is
    /// missing or not a GVDB file).
    pub fn new(writable: bool, data: Option<Vec<u8>>) -> Source {
        let values = data.and_then(Gvdb::new);
        let locks = values.as_ref().and_then(|v| v.get_table(&v.root(), b".locks"));
        Source {
            writable,
            values,
            locks,
        }
    }

    fn get(&self, key: &str) -> Option<(Type, Value)> {
        let v = self.values.as_ref()?;
        v.get_value(&v.root(), key.as_bytes())
    }

    fn locked(&self, key: &str) -> bool {
        match (&self.values, &self.locks) {
            (Some(v), Some(l)) => v.has_value(l, key.as_bytes()),
            _ => false,
        }
    }
}

/// Read a regular file of at most `max` bytes: `None` when it is missing,
/// not a regular file or larger. The path is first opened with `O_PATH`,
/// which opens nothing for reading: a FIFO or a device node named in a
/// profile cannot stall the launch or see an `open`. Only a regular file
/// is then opened for reading, through `/proc/self/fd`, so it is the same
/// file that was checked.
fn read_file(path: &str, max: u64) -> Result<Vec<u8>, String> {
    use std::io::Read as _;
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::unix::io::AsRawFd;
    let p = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_PATH | libc::O_CLOEXEC)
        .open(path)
        .map_err(|e| e.to_string())?;
    let md = p.metadata().map_err(|e| e.to_string())?;
    if !md.is_file() {
        return Err("not a regular file".into());
    }
    if md.len() > max {
        return Err(format!("larger than {} bytes", max));
    }
    let f = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY | libc::O_CLOEXEC)
        .open(format!("/proc/self/fd/{}", p.as_raw_fd()))
        .map_err(|e| e.to_string())?;
    let md = f.metadata().map_err(|e| e.to_string())?;
    if !md.is_file() {
        return Err("not a regular file".into());
    }
    if md.len() > max {
        return Err(format!("larger than {} bytes", max));
    }
    let mut data = Vec::new();
    f.take(max + 1).read_to_end(&mut data).map_err(|e| e.to_string())?;
    if data.len() as u64 > max {
        return Err(format!("larger than {} bytes", max));
    }
    Ok(data)
}

/// A database file, or `None` (a missing file is normal: no settings).
fn read_db(path: &str, warnings: &mut Vec<String>) -> Option<Vec<u8>> {
    match read_file(path, DB_MAX_BYTES) {
        Ok(d) => Some(d),
        Err(e) => {
            if std::path::Path::new(path).exists() {
                warnings.push(format!("dconf: {}: {}; skipped", path, e));
            }
            None
        }
    }
}

/// A profile file (a few lines; at most 1 MiB).
fn read_profile(path: &str) -> Option<String> {
    read_file(path, 1 << 20).ok().and_then(|d| String::from_utf8(d).ok())
}

/// `dconf_engine_source_new` and the source's file.
fn open_source(desc: &str, env: &Env, warnings: &mut Vec<String>) -> Option<Source> {
    let (kind, name) = desc.split_once(':').filter(|(_, n)| !n.is_empty()).or_else(|| {
        warnings.push(format!("dconf: unknown database description: {}", desc));
        None
    })?;
    let (writable, path) = match kind {
        "user-db" => (true, format!("{}/dconf/{}", env.config_home, name)),
        // dconf starts the service when its file is missing; flatnix only
        // reads what is there
        "service-db" => (true, format!("{}/dconf-service/{}", env.runtime_dir, name)),
        "system-db" => (false, format!("{}/dconf/db/{}", env.sysconfdir, name)),
        "file-db" => (false, name.to_string()),
        _ => {
            warnings.push(format!("dconf: unknown database description: {}", desc));
            return None;
        }
    };
    Some(Source::new(writable, read_db(&path, warnings)))
}

/// `dconf_engine_read_profile_file`: one source per line, `#` comments.
pub fn parse_profile(text: &str) -> Vec<String> {
    text.split('\n')
        .filter_map(|l| {
            let l = l.trim_start_matches(|c: char| c.is_ascii_whitespace());
            let l = &l[..l.find('#').unwrap_or(l.len())];
            let l = l.trim_end_matches(|c: char| c.is_ascii_whitespace());
            (!l.is_empty()).then(|| l.to_string())
        })
        .collect()
}

/// `dconf_engine_open_profile_file`: `SYSCONFDIR/dconf/profile/<name>`,
/// then each data directory's.
fn find_profile(name: &str, env: &Env) -> Option<String> {
    std::iter::once(&env.sysconfdir)
        .chain(env.data_dirs.iter())
        .map(|d| format!("{}/dconf/profile/{}", d.trim_end_matches('/'), name))
        .find_map(|p| read_profile(&p))
}

/// The sources of the profile dconf would use (`dconf_engine_profile_open`
/// without a profile name): the mandatory profile, `DCONF_PROFILE`, the
/// runtime profile, the `user` profile, else just `user-db:user`.
pub fn profile_sources(env: &Env, warnings: &mut Vec<String>) -> Vec<String> {
    let text = if let Some(t) = read_profile(&format!("/run/dconf/user/{}", env.uid)) {
        Some(t)
    } else if let Some(p) = &env.profile {
        let t = if p.starts_with('/') {
            read_profile(p)
        } else {
            find_profile(p, env)
        };
        if t.is_none() {
            warnings.push(format!(
                "dconf: unable to open named profile ({}): using the null configuration",
                p
            ));
            return Vec::new();
        }
        t
    } else if let Some(t) = read_profile(&format!("{}/dconf/profile", env.runtime_dir)) {
        Some(t)
    } else {
        find_profile("user", env)
    };
    match text {
        Some(t) => parse_profile(&t),
        None => vec!["user-db:user".into()],
    }
}

/// The databases of a profile, in its order.
pub struct Engine {
    pub sources: Vec<Source>,
}

/// `dconf_is_path` and its key/dir variants: absolute, no `//`.
fn is_path(p: &str) -> bool {
    p.starts_with('/') && !p.contains("//")
}

/// `dconf_is_key`
pub fn is_key(p: &str) -> bool {
    is_path(p) && !p.ends_with('/')
}

/// `dconf_is_dir`
pub fn is_dir(p: &str) -> bool {
    is_path(p) && p.ends_with('/')
}

impl Engine {
    /// The work the sources' lookups have done (gvdb.rs).
    pub fn work(&self) -> u64 {
        self.sources
            .iter()
            .filter_map(|s| s.values.as_ref())
            .fold(0u64, |a, v| a.saturating_add(v.work()))
    }

    /// The engine of the user's profile.
    pub fn open(env: &Env, warnings: &mut Vec<String>) -> Engine {
        let sources = profile_sources(env, warnings)
            .iter()
            .filter_map(|d| open_source(d, env, warnings))
            .collect();
        Engine { sources }
    }

    /// `dconf_engine_read` (no pending changes).
    pub fn read(&self, key: &str, flags: Read) -> Option<(Type, Value)> {
        let s = &self.sources;
        let n = s.len();
        let mut lock_level = 0;
        if flags != Read::User {
            if let Some(i) = (1..n).rev().find(|&i| s[i].locked(key)) {
                lock_level = i;
            }
        }
        let mut value = None;
        if lock_level == 0 && n != 0 && s[0].writable {
            // the default value is the one after a reset of the user's
            if flags != Read::Default {
                value = s[0].get(key);
            }
            lock_level = 1;
        }
        if flags != Read::User && value.is_none() {
            value = (lock_level..n).find_map(|i| s[i].get(key));
        }
        value
    }

    /// `dconf_engine_list`: the names below `dir` in any source.
    pub fn list(&self, dir: &str) -> BTreeSet<Vec<u8>> {
        let mut out = BTreeSet::new();
        for v in self.sources.iter().filter_map(|s| s.values.as_ref()) {
            out.extend(v.list(&v.root(), dir.as_bytes()).unwrap_or_default());
        }
        out
    }

    /// `dconf_engine_is_writable`
    pub fn is_writable(&self, key: &str) -> bool {
        let s = &self.sources;
        !s.is_empty() && s[0].writable && !s[1..].iter().any(|x| x.locked(key))
    }

    /// `dconf_engine_list_locks`. Errs when a lock table is too large to
    /// name (gvdb.rs, `names`).
    pub fn list_locks(&self, path: &str) -> Result<BTreeSet<String>, String> {
        let mut out = BTreeSet::new();
        if is_dir(path) {
            if !self.sources.is_empty() && self.sources[0].writable {
                for s in &self.sources[1..] {
                    let (Some(v), Some(l)) = (&s.values, &s.locks) else {
                        continue;
                    };
                    let names = v.names(l).ok_or("a lock table is too large")?;
                    for n in names {
                        if n.starts_with(path.as_bytes()) {
                            if let Ok(n) = String::from_utf8(n) {
                                out.insert(n);
                            }
                        }
                    }
                }
            } else {
                out.insert(path.to_string());
            }
        } else if !self.is_writable(path) {
            out.insert(path.to_string());
        }
        Ok(out)
    }
}

/// `flatpak_dconf_path_for_app_id`: `/` and the ID with `.` as `/`.
pub fn path_for_app_id(app_id: &str) -> String {
    format!("/{}/", app_id.replace('.', "/"))
}

/// `flatpak_dconf_path_is_similar`: equal but for case, `-` and `_` (and
/// a `-` or `_` dropped before a capital), trailing digits after two
/// components and a trailing slash.
pub fn path_is_similar(path1: &str, path2: &str) -> bool {
    let (p1, p2) = (path1.as_bytes(), path2.as_bytes());
    let at = |s: &[u8], i: usize| s.get(i).copied().unwrap_or(0);
    let dash = |c: u8| c == b'-' || c == b'_';
    let (mut i1, mut i2) = (0usize, 0usize);
    let mut components: i32 = -1;
    while at(p1, i1) != 0 {
        if at(p2, i2) == 0 {
            break;
        }
        if at(p2, i2).is_ascii_uppercase() && dash(at(p1, i1)) {
            i1 += 1;
            if at(p1, i1) == 0 {
                break;
            }
        }
        if at(p1, i1).is_ascii_uppercase() && dash(at(p2, i2)) {
            i2 += 1;
            if at(p2, i2) == 0 {
                break;
            }
        }
        if at(p1, i1).eq_ignore_ascii_case(&at(p2, i2)) {
            if at(p1, i1) == b'/' {
                components += 1;
            }
            i1 += 1;
            i2 += 1;
            continue;
        }
        if dash(at(p1, i1)) && dash(at(p2, i2)) {
            i1 += 1;
            i2 += 1;
            continue;
        }
        break;
    }
    if components >= 2 {
        while at(p1, i1).is_ascii_digit() {
            i1 += 1;
        }
        while at(p2, i2).is_ascii_digit() {
            i2 += 1;
        }
    }
    if at(p1, i1) != at(p2, i2) {
        return false;
    }
    if at(p1, i1) == 0 {
        return true;
    }
    if at(p1, i1) == b'/' {
        i1 += 1;
        i2 += 1;
    }
    at(p1, i1) == at(p2, i2) && at(p1, i1) == 0
}

/// What an app gets (module documentation).
#[derive(Debug, Default, PartialEq)]
pub struct Data {
    /// Key file for `/etc/glib-2.0/settings/defaults`; empty: none.
    pub defaults: String,
    /// Key file for the app's `config/glib-2.0/settings/keyfile`; empty:
    /// nothing to migrate.
    pub values: String,
    /// `/etc/glib-2.0/settings/locks`; empty: none.
    pub locks: String,
    /// What of the entry was skipped (for the launcher's debug output).
    pub warnings: Vec<String>,
}

struct Walk<'a> {
    engine: &'a Engine,
    entries: usize,
    /// Bytes of the paths the walk built.
    path_bytes: u64,
    /// Bytes of the key files' lines so far: values may share their bytes
    /// in the database (gvdb.rs), so the output cap counts each value as
    /// it is printed, not only at the end.
    out_bytes: usize,
}

impl Walk<'_> {
    fn count(&mut self) -> Result<(), String> {
        self.entries += 1;
        if self.entries > MAX_ENTRIES {
            return Err(format!("more than {} dconf keys and directories", MAX_ENTRIES));
        }
        // the lookups' work (gvdb.rs) and the paths built: a database can
        // be slow to read long before it reaches the caps above
        if self.engine.work().saturating_add(self.path_bytes / 64) > gvdb::WORK_MAX {
            return Err("the dconf databases take too much work to read".into());
        }
        Ok(())
    }

    /// `add_dconf_key_to_keyfile`: group = the directory without its
    /// leading slash, key = the last component, value = `g_variant_print`.
    fn key(&mut self, kf: &mut KeyFile, key: &str, flags: Read) -> Result<(), String> {
        self.count()?;
        let cut = key.rfind('/').unwrap_or(0);
        let group = &key[1.min(cut)..cut];
        let name = &key[cut + 1..];
        // `g_key_file_set_value` refuses these (a key directly below `/`);
        // checked first, so their values are not read for nothing
        if !keyfile::is_group_name(group) || !keyfile::is_key_name(name) {
            return Ok(());
        }
        let Some((ty, v)) = self.engine.read(key, flags) else {
            return Ok(());
        };
        let printed = gvariant::print(&ty, &v, true);
        self.out_bytes = self
            .out_bytes
            .saturating_add(group.len() + name.len() + printed.len() + 2);
        if self.out_bytes > MAX_OUTPUT_BYTES {
            return Err(too_much_output());
        }
        kf.set_raw(group, name, printed);
        Ok(())
    }

    /// `add_dconf_dir_to_keyfile`
    fn dir(&mut self, kf: &mut KeyFile, dir: &str, flags: Read) -> Result<(), String> {
        self.dir_at(kf, dir, flags, 0)
    }

    fn dir_at(&mut self, kf: &mut KeyFile, dir: &str, flags: Read, depth: usize) -> Result<(), String> {
        self.count()?;
        if depth > MAX_DEPTH {
            return Err(format!("dconf directories nested deeper than {} levels", MAX_DEPTH));
        }
        for name in self.engine.list(dir) {
            // an invalid list entry reads as empty: the directory itself
            // again (Flatpak would loop)
            let Ok(name) = String::from_utf8(name) else { continue };
            if name.is_empty() {
                continue;
            }
            let k = format!("{}{}", dir, name);
            self.path_bytes = self.path_bytes.saturating_add(k.len() as u64);
            if is_dir(&k) {
                self.dir_at(kf, &k, flags, depth + 1)?;
            } else if is_key(&k) {
                self.key(kf, &k, flags)?;
            }
        }
        Ok(())
    }
}

/// `get_dconf_data` for an app: its ID and the `paths` (a list) and
/// `migrate-path` of its `[X-DConf]`.
pub fn data_for_app(
    engine: &Engine,
    app_id: &str,
    paths: &[String],
    migrate_path: Option<&str>,
) -> Result<Data, String> {
    let mut defaults = KeyFile::new();
    let mut values = KeyFile::new();
    let mut locks = BTreeSet::new();
    let mut warnings = Vec::new();
    let mut w = Walk {
        engine,
        entries: 0,
        path_bytes: 0,
        out_bytes: 0,
    };
    let prefix = path_for_app_id(app_id);
    let mut own = None;
    if let Some(mp) = migrate_path {
        if path_is_similar(mp, &prefix) {
            w.dir(&mut values, mp, Read::User)?;
            own = Some(mp);
        } else {
            warnings.push(format!(
                "dconf: ignoring migrate-path {} (not the app's own path {})",
                mp, prefix
            ));
        }
    }
    w.dir(&mut defaults, &prefix, Read::Default)?;
    locks.extend(engine.list_locks(&prefix)?);
    // Extra paths give defaults and locks. Flatpak also copies the user's
    // value of a single key there; flatnix only when the key is below the
    // migrate-path that passed the check above, so an entry cannot name
    // another program's key and get the user's value of it.
    for p in paths {
        if is_dir(p) {
            w.dir(&mut defaults, p, Read::Default)?;
            locks.extend(engine.list_locks(p)?);
        } else if is_key(p) {
            w.key(&mut defaults, p, Read::Default)?;
            if own.is_some_and(|m| p.starts_with(m)) {
                w.key(&mut values, p, Read::User)?;
            }
        } else {
            warnings.push(format!("dconf: ignoring settings path {:?}: neither dir nor key", p));
        }
    }
    let locks: String = locks.into_iter().map(|l| format!("{}\n", l)).collect();
    let d = Data {
        defaults: defaults.to_data(),
        values: values.to_data(),
        locks,
        warnings,
    };
    if d.defaults.len() + d.values.len() + d.locks.len() > MAX_OUTPUT_BYTES {
        return Err(too_much_output());
    }
    Ok(d)
}

fn too_much_output() -> String {
    format!("more than {} bytes of dconf settings", MAX_OUTPUT_BYTES)
}

/// The `paths` list of an `[X-DConf]` value as `g_key_file_get_string_list`
/// reads it (the context keeps the value as `get_string` read it, and
/// writes it back with `set_string`).
pub fn paths_list(value: &str) -> Vec<String> {
    let mut kf = KeyFile::new();
    kf.set_string("X-DConf", "paths", value);
    kf.get_string_list("X-DConf", "paths").unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gvdb::writer::dconf_db;

    fn s(x: &str) -> Value {
        Value::Str(x.into())
    }
    fn st() -> Type {
        Type::Basic(b's')
    }

    /// user db (writable) over a system db with defaults and locks.
    fn engine() -> Engine {
        let user = dconf_db(
            &[
                ("/org/example/App/name", st(), s("user-name")),
                ("/org/example/App/locked", Type::Basic(b'i'), Value::Int32(9)),
                ("/org/example/App/sub/deep", Type::Basic(b'b'), Value::Bool(true)),
                ("/org/example/Other/secret", st(), s("not-yours")),
            ],
            &[],
        );
        let system = dconf_db(
            &[
                ("/org/example/App/name", st(), s("system-name")),
                ("/org/example/App/locked", Type::Basic(b'i'), Value::Int32(7)),
                ("/org/example/Other/secret", st(), s("system-other")),
            ],
            &["/org/example/App/locked", "/org/example/Other/secret"],
        );
        Engine {
            sources: vec![Source::new(true, Some(user)), Source::new(false, Some(system))],
        }
    }

    #[test]
    fn reads_follow_dconf_engine_rules() {
        let e = engine();
        let get = |k: &str, f| e.read(k, f).map(|(_, v)| v);
        // the user's value, unless locked; the default skips the user db
        assert_eq!(get("/org/example/App/name", Read::User), Some(s("user-name")));
        assert_eq!(get("/org/example/App/name", Read::Default), Some(s("system-name")));
        assert_eq!(get("/org/example/App/locked", Read::Default), Some(Value::Int32(7)));
        // a user value hidden by a lock is still the user's value
        assert_eq!(get("/org/example/App/locked", Read::User), Some(Value::Int32(9)));
        assert_eq!(get("/org/example/App/sub/deep", Read::Default), None);
        assert!(!e.is_writable("/org/example/App/locked"));
        assert!(e.is_writable("/org/example/App/name"));
        let l: Vec<_> = e.list_locks("/org/example/App/").unwrap().into_iter().collect();
        assert_eq!(l, vec!["/org/example/App/locked".to_string()]);
        assert_eq!(e.list_locks("/org/example/App/name").unwrap().len(), 0);
        // a profile without a writable first database locks everything
        let ro = Engine {
            sources: vec![Source::new(false, None)],
        };
        assert_eq!(
            ro.list_locks("/a/").unwrap().into_iter().collect::<Vec<_>>(),
            vec!["/a/".to_string()]
        );
    }

    #[test]
    fn app_gets_its_defaults_locks_and_migrated_values() {
        let d = data_for_app(&engine(), "org.example.App", &[], Some("/org/example/App/")).unwrap();
        assert_eq!(d.defaults, "[org/example/App]\nlocked=7\nname='system-name'\n");
        assert_eq!(d.locks, "/org/example/App/locked\n");
        assert_eq!(
            d.values,
            "[org/example/App]\nlocked=9\nname='user-name'\n\n[org/example/App/sub]\ndeep=true\n"
        );
        assert!(d.warnings.is_empty());
    }

    #[test]
    fn migrate_path_of_another_app_is_ignored() {
        // the Flatpak check: only the app's own path is copied
        let d = data_for_app(&engine(), "org.example.App", &[], Some("/org/example/Other/")).unwrap();
        assert_eq!(d.values, "");
        assert!(d.warnings[0].contains("ignoring migrate-path"), "{:?}", d.warnings);
        let d = data_for_app(&engine(), "org.example.App", &[], Some("/")).unwrap();
        assert_eq!(d.values, "");
    }

    #[test]
    fn extra_paths_give_defaults_and_locks_but_keys_also_user_values() {
        let paths = vec!["/org/example/Other/".to_string(), "bad".to_string()];
        let d = data_for_app(&engine(), "org.none.App", &paths, None).unwrap();
        assert_eq!(d.defaults, "[org/example/Other]\nsecret='system-other'\n");
        assert_eq!(d.locks, "/org/example/Other/secret\n");
        assert_eq!(d.values, "");
        assert_eq!(d.warnings.len(), 1);
        // a single key: its default, and the user's value only below the
        // app's own accepted migrate-path (Flatpak copies any key's)
        let paths = vec!["/org/example/App/name".to_string()];
        let d = data_for_app(&engine(), "org.none.App", &paths, None).unwrap();
        assert_eq!(d.defaults, "[org/example/App]\nname='system-name'\n");
        assert_eq!(d.values, "");
        let paths = vec![
            "/org/example/Other/secret".to_string(),
            "/org/example/App/name".to_string(),
        ];
        let d = data_for_app(&engine(), "org.example.App", &paths, Some("/org/example/App/")).unwrap();
        assert!(!d.values.contains("not-yours"), "{}", d.values);
        assert!(d.values.contains("name='user-name'"), "{}", d.values);
    }

    #[test]
    fn nothing_without_databases() {
        let e = Engine {
            sources: vec![Source::new(true, None)],
        };
        let d = data_for_app(&e, "org.example.App", &[], Some("/org/example/App/")).unwrap();
        assert_eq!(d, Data::default());
        // the null profile (dconf: every path locked); GLib's keyfile
        // backend matches locks to keys only, so a directory locks nothing
        let e = Engine { sources: Vec::new() };
        let d = data_for_app(&e, "org.example.App", &[], None).unwrap();
        assert_eq!(d.locks, "/org/example/App/\n");
    }

    #[test]
    fn path_similarity_is_flatpaks() {
        let yes = [
            ("/org/gnome/calculator/", "/org/gnome/Calculator/"),
            ("/com/frac_tion/teleport/", "/com/frac_tion/teleport/"),
            ("/org/example/foo-bar/", "/org/example/FooBar/"),
            ("/org/example/foo_bar/", "/org/example/foo-bar/"),
            ("/org/example/app2/", "/org/example/app/"),
        ];
        for (a, b) in yes {
            assert!(path_is_similar(a, b), "{} {}", a, b);
        }
        let no = [
            ("/org/gnome/", "/org/gnome/Calculator/"),
            // a trailing slash must be in both
            ("/org/gnome/calculator", "/org/gnome/Calculator/"),
            ("/", "/org/gnome/Calculator/"),
            ("/org/gnome/calculator/extra/", "/org/gnome/Calculator/"),
            ("/org/gnome/Other/", "/org/gnome/Calculator/"),
            ("/org2/", "/org/"),
            ("", "/org/gnome/Calculator/"),
        ];
        for (a, b) in no {
            assert!(!path_is_similar(a, b), "{} {}", a, b);
        }
    }

    #[test]
    fn profiles_and_paths() {
        assert_eq!(
            parse_profile("  user-db:user \n# c\nsystem-db:local # x\n\nfile-db:/nix/store/x-db\n"),
            vec!["user-db:user", "system-db:local", "file-db:/nix/store/x-db"]
        );
        assert_eq!(path_for_app_id("org.gnome.Calculator"), "/org/gnome/Calculator/");
        assert!(is_dir("/a/") && !is_dir("/a") && !is_dir("a/") && !is_dir("/a//"));
        assert!(is_key("/a/b") && !is_key("/a/") && !is_key("//a"));
        assert_eq!(paths_list("/a/;/b/c;"), vec!["/a/", "/b/c"]);
    }

    #[test]
    fn profile_lookup_and_sources() {
        let t = std::env::temp_dir().join(format!("flatnix-dconf-test-{}", std::process::id()));
        let root = t.to_str().unwrap().to_string();
        let _ = std::fs::remove_dir_all(&t);
        for d in [
            "etc/dconf/profile",
            "etc/dconf/db",
            "cfg/dconf",
            "rt",
            "share/dconf/profile",
        ] {
            std::fs::create_dir_all(t.join(d)).unwrap();
        }
        std::fs::write(
            t.join("etc/dconf/profile/user"),
            "user-db:user\nsystem-db:site\nbogus\n",
        )
        .unwrap();
        std::fs::write(t.join("share/dconf/profile/other"), "file-db:/nonexistent\n").unwrap();
        std::fs::write(t.join("cfg/dconf/user"), dconf_db(&[("/a/k", st(), s("u"))], &[])).unwrap();
        std::fs::write(
            t.join("etc/dconf/db/site"),
            dconf_db(&[("/a/k", st(), s("sys"))], &["/a/k"]),
        )
        .unwrap();
        let mut env = Env {
            uid: u32::MAX,
            config_home: format!("{}/cfg", root),
            runtime_dir: format!("{}/rt", root),
            data_dirs: vec![format!("{}/share/", root)],
            profile: None,
            sysconfdir: format!("{}/etc", root),
        };
        let mut w = Vec::new();
        let e = Engine::open(&env, &mut w);
        assert_eq!(e.sources.len(), 2);
        assert!(w.iter().any(|m| m.contains("bogus")), "{:?}", w);
        assert_eq!(e.read("/a/k", Read::Default).map(|x| x.1), Some(s("sys")));
        assert_eq!(e.read("/a/k", Read::User).map(|x| x.1), Some(s("u")));
        // DCONF_PROFILE names a profile in the data directories
        env.profile = Some("other".into());
        assert_eq!(profile_sources(&env, &mut w), vec!["file-db:/nonexistent"]);
        env.profile = Some("missing".into());
        assert!(profile_sources(&env, &mut w).is_empty());
        // the runtime profile comes before the user profile
        env.profile = None;
        std::fs::create_dir_all(t.join("rt/dconf")).unwrap();
        std::fs::write(t.join("rt/dconf/profile"), "user-db:other\n").unwrap();
        assert_eq!(profile_sources(&env, &mut w), vec!["user-db:other"]);
        // without any profile: the user database alone
        std::fs::remove_file(t.join("rt/dconf/profile")).unwrap();
        std::fs::remove_file(t.join("etc/dconf/profile/user")).unwrap();
        assert_eq!(profile_sources(&env, &mut w), vec!["user-db:user"]);
        let _ = std::fs::remove_dir_all(&t);
    }

    #[test]
    fn a_fifo_in_place_of_a_database_does_not_block() {
        let t = std::env::temp_dir().join(format!("flatnix-dconf-fifo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&t);
        std::fs::create_dir_all(t.join("dconf")).unwrap();
        let fifo = std::ffi::CString::new(t.join("dconf/user").to_str().unwrap()).unwrap();
        // SAFETY: a valid C string.
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        let mut w = Vec::new();
        let p = format!("{}/dconf/user", t.to_str().unwrap());
        assert!(read_db(&p, &mut w).is_none());
        assert!(w[0].contains("not a regular file"), "{:?}", w);
        assert!(read_profile(&p).is_none());
        // a device node is refused before it is opened for reading
        let mut w = Vec::new();
        assert!(read_db("/dev/null", &mut w).is_none());
        assert!(w[0].contains("not a regular file"), "{:?}", w);
        let _ = std::fs::remove_dir_all(&t);
    }

    #[test]
    fn bounded_on_hostile_databases() {
        // A list entry that is not an item reads as an empty name, which
        // names the directory itself again: skipped (Flatpak would loop).
        let mut d = dconf_db(&[("/a/k", st(), s("v"))], &[]);
        // the root table's items follow its 8-byte header and one bucket;
        // item 1 is the list of /a/, whose value pointer is at +16
        let table = u32::from_le_bytes(d[16..20].try_into().unwrap()) as usize;
        let list_at = u32::from_le_bytes(d[table + 12 + 24 + 16..table + 12 + 24 + 20].try_into().unwrap()) as usize;
        assert_eq!(d[list_at..list_at + 4], 2u32.to_le_bytes());
        d[list_at..list_at + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        let e = Engine {
            sources: vec![Source::new(true, Some(d))],
        };
        assert_eq!(e.list("/a/").into_iter().collect::<Vec<_>>(), vec![Vec::<u8>::new()]);
        let r = data_for_app(&e, "a", &[], Some("/a/")).unwrap();
        assert_eq!(r.values, "");
    }

    /// A database that makes each lookup slow (every item in one bucket,
    /// or directories nested thousands deep) stays below the entry and
    /// output caps but would take the launcher seconds to minutes: the
    /// work budget stops the walk, and the app starts without the files.
    #[test]
    fn slow_databases_run_out_of_work_budget() {
        let one_bucket: Vec<(String, Type, Value)> = (0..10_000)
            .map(|i| (format!("/org/example/App/k{}", i), st(), s("v")))
            .collect();
        let refs: Vec<_> = one_bucket
            .iter()
            .map(|(k, t, v)| (k.as_str(), t.clone(), v.clone()))
            .collect();
        let e = Engine {
            sources: vec![Source::new(true, Some(dconf_db(&refs, &[])))],
        };
        let t = std::time::Instant::now();
        let r = data_for_app(&e, "org.example.App", &[], Some("/org/example/App/"));
        assert!(
            r.as_ref().is_err_and(|m| m.contains("work")),
            "{:?}",
            r.map(|d| d.values.len())
        );
        assert!(t.elapsed() < std::time::Duration::from_secs(60), "{:?}", t.elapsed());

        // nesting: past MAX_DEPTH levels the walk stops (it recurses), and
        // below that each lookup's parent chain counts as work
        let deep = format!("/org/example/App/{}k", "d/".repeat(MAX_DEPTH + 1));
        let e = Engine {
            sources: vec![Source::new(true, Some(dconf_db(&[(deep.as_str(), st(), s("v"))], &[])))],
        };
        let r = data_for_app(&e, "org.example.App", &[], Some("/org/example/App/"));
        assert!(
            r.as_ref().is_err_and(|m| m.contains("deeper")),
            "{:?}",
            r.map(|d| d.values.len())
        );
        let deep = format!("/org/example/App/{}k", "d/".repeat(MAX_DEPTH - 1));
        let e = Engine {
            sources: vec![Source::new(true, Some(dconf_db(&[(deep.as_str(), st(), s("v"))], &[])))],
        };
        let d = data_for_app(&e, "org.example.App", &[], Some("/org/example/App/")).unwrap();
        assert!(d.values.ends_with("k='v'\n"), "{}", d.values);
        // a long chain of parents with many keys at the bottom
        let base = format!("/org/example/App/{}", "d/".repeat(200));
        let many: Vec<(String, Type, Value)> = (0..6000).map(|i| (format!("{}k{}", base, i), st(), s("v"))).collect();
        let refs: Vec<_> = many
            .iter()
            .map(|(k, t, v)| (k.as_str(), t.clone(), v.clone()))
            .collect();
        let e = Engine {
            sources: vec![Source::new(true, Some(dconf_db(&refs, &[])))],
        };
        let r = data_for_app(&e, "org.example.App", &[], Some("/org/example/App/"));
        assert!(
            r.as_ref().is_err_and(|m| m.contains("work")),
            "{:?}",
            r.map(|d| d.values.len())
        );

        // an ordinary database stays well inside the budget
        let e = engine();
        data_for_app(&e, "org.example.App", &[], Some("/org/example/App/")).unwrap();
    }

    /// The root table's items of a database `dconf_db` wrote: (offset of
    /// each item record).
    fn root_items(d: &[u8]) -> Vec<usize> {
        let u = |o: usize| u32::from_le_bytes(d[o..o + 4].try_into().unwrap()) as usize;
        let (start, end) = (u(16), u(20));
        let items = start + 8 + 4 * u(start) + 4 * u(start + 4);
        (items..end).step_by(24).collect()
    }

    /// GVDB items may share their value bytes: a small database can name
    /// one large value from many keys. The output cap counts each value
    /// as the walk prints it, so the walk stops after a few of them
    /// (here before it reaches the too-deep directory that sorts last),
    /// instead of printing every one into memory first.
    #[test]
    fn shared_values_count_against_the_output_cap() {
        let big = "x".repeat(1 << 20);
        let mut keys: Vec<String> = (0..64).map(|i| format!("/org/example/App/a{:03}", i)).collect();
        keys.push(format!("/org/example/App/z/{}k", "d/".repeat(MAX_DEPTH + 1)));
        let mut vals: Vec<(&str, Type, Value)> = keys.iter().map(|k| (k.as_str(), st(), s("v"))).collect();
        vals.push(("/org/example/App/big", st(), s(&big)));
        let mut d = dconf_db(&vals, &[]);
        let items = root_items(&d);
        let u = |d: &[u8], o: usize| u32::from_le_bytes(d[o..o + 4].try_into().unwrap());
        let big_at = *items
            .iter()
            .filter(|&&o| d[o + 14] == b'v')
            .max_by_key(|&&o| u(&d, o + 20) - u(&d, o + 16))
            .unwrap();
        let (vs, ve) = (u(&d, big_at + 16), u(&d, big_at + 20));
        assert!(ve - vs > 1 << 20);
        let values: Vec<usize> = items.into_iter().filter(|&o| d[o + 14] == b'v').collect();
        for o in values {
            d[o + 16..o + 20].copy_from_slice(&vs.to_le_bytes());
            d[o + 20..o + 24].copy_from_slice(&ve.to_le_bytes());
        }
        let e = Engine {
            sources: vec![Source::new(true, Some(d))],
        };
        let r = data_for_app(&e, "org.example.App", &[], Some("/org/example/App/"));
        assert!(
            r.as_ref().is_err_and(|m| m.contains("bytes of dconf settings")),
            "{:?}",
            r.map(|d| d.values.len())
        );
    }

    /// A directory's list may name one item with a long key many times:
    /// the names a list makes are capped (gvdb.rs, `NAMES_MAX_BYTES`), so
    /// such a list reads as missing instead of growing to gigabytes.
    #[test]
    fn lists_repeating_a_long_name_read_as_missing() {
        let long = format!("/org/example/App/{}", "x".repeat(60_000));
        let mut d = dconf_db(&[(long.as_str(), st(), s("v"))], &[]);
        let items = root_items(&d);
        let u = |d: &[u8], o: usize| u32::from_le_bytes(d[o..o + 4].try_into().unwrap());
        let key_of = |d: &[u8], o: usize| {
            let ks = u(d, o + 8) as usize;
            let kl = u16::from_le_bytes([d[o + 12], d[o + 13]]) as usize;
            d[ks..ks + kl].to_vec()
        };
        let idx = |name: &[u8]| items.iter().position(|&o| key_of(&d, o) == name).unwrap();
        let long_no = idx("x".repeat(60_000).as_bytes()) as u32;
        let app_at = items[idx(b"App/")];
        // a new list for /org/example/App/ at the end of the file: the long
        // key 1000 times (60 MB of names)
        while d.len() % 4 != 0 {
            d.push(0);
        }
        let start = d.len() as u32;
        for _ in 0..1000 {
            d.extend_from_slice(&long_no.to_le_bytes());
        }
        let end = d.len() as u32;
        d[app_at + 16..app_at + 20].copy_from_slice(&start.to_le_bytes());
        d[app_at + 20..app_at + 24].copy_from_slice(&end.to_le_bytes());
        let e = Engine {
            sources: vec![Source::new(true, Some(d))],
        };
        assert!(e.list("/org/example/App/").is_empty());
        let r = data_for_app(&e, "org.example.App", &[], Some("/org/example/App/")).unwrap();
        assert_eq!(r.values, "");
    }
}
