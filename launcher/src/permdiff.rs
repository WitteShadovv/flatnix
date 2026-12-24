// SPDX-License-Identifier: GPL-3.0-or-later
//
//! Permission-change visibility (docs/updates.md 2): the permissions
//! manifest of a generation and the difference between two of them.
//!
//! The manifest (`/etc/flatnix/permissions.json` in a NixOS system,
//! `flatnix-permissions.json` in a Home Manager generation) is written at
//! build time from the profiles of the generation's wrappers: per app the
//! merged permissions and options the launcher applies, plus (for apps whose
//! base layer is a Flathub entry) the raw Flathub permissions, which the
//! modules' `permissionChanges.baseline` check compares at evaluation time.
//! Store paths in it are replaced by a placeholder: they change on every
//! update and never widen a sandbox (the store is world-readable).
//!
//! The comparison needs neither network nor evaluation: two manifests, two
//! generations, or a generation and a `nixos-rebuild build` result.

use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};

pub const MANIFEST_KIND: &str = "flatnix-permissions";
pub const MANIFEST_SCHEMA: u64 = 1;
/// Where a manifest lives inside a NixOS system and a Home Manager generation.
pub const SYSTEM_MANIFEST: &str = "etc/flatnix/permissions.json";
pub const HOME_MANIFEST: &str = "flatnix-permissions.json";
/// The Flathub entry keys copied into `apps.<id>.flathub` (the modules'
/// baseline check reads the same keys, modules/wrap.nix).
pub const FLATHUB_KEYS: [&str; 5] = ["context", "sessionBus", "systemBus", "usb", "policy"];
const STORE: &str = "/nix/store/";
const STORE_PLACEHOLDER: &str = "/nix/store/<path>";

// ---------------------------------------------------------------------------
// manifest

/// Replace every `/nix/store/<hash>-<name>` in `s` by a placeholder.
pub fn normalize_store_paths(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find(STORE) {
        out.push_str(&rest[..i]);
        let after = &rest[i + STORE.len()..];
        let b = after.as_bytes();
        let hash_ok =
            b.len() > 33 && b[..32].iter().all(|c| c.is_ascii_digit() || c.is_ascii_lowercase()) && b[32] == b'-';
        if hash_ok {
            let end = after
                .find(|c: char| c == '/' || c == ':' || c == ';' || c.is_whitespace() || c == '"')
                .unwrap_or(after.len());
            out.push_str(STORE_PLACEHOLDER);
            rest = &after[end..];
        } else {
            out.push_str(STORE);
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

fn normalize(v: &Value) -> Value {
    match v {
        Value::String(s) => Value::String(normalize_store_paths(s)),
        Value::Array(a) => Value::Array(a.iter().map(normalize).collect()),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, v)| (normalize_store_paths(k), normalize(v)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// The Flathub permissions of `entry` (a `flathub-permissions.json` value)
/// on `arch`: `archOverrides.<arch>.<key>` replaces the whole key, `null`
/// drops it (lib/mkprofile context.py entry_for_arch).
pub fn flathub_permissions(entry: &Value, arch: &str) -> Value {
    let ov = entry
        .get("archOverrides")
        .and_then(|o| o.get(arch))
        .and_then(Value::as_object);
    let mut out = Map::new();
    for k in FLATHUB_KEYS {
        let v = match ov.and_then(|o| o.get(k)) {
            Some(v) => Some(v),
            None => entry.get(k),
        };
        if let Some(v) = v {
            if !v.is_null() {
                out.insert(k.to_string(), v.clone());
            }
        }
    }
    Value::Object(out)
}

/// The manifest entry of one profile (a parsed `*.profile.json`), or None
/// for something that is not a flatnix profile.
pub fn manifest_entry(profile: &Value, db: Option<(&Value, &str)>) -> Option<(String, Value)> {
    let app_id = profile.get("appId")?.as_str()?.to_string();
    let m = profile.get("match").cloned().unwrap_or(Value::Null);
    let pkg = m.get("package").cloned().unwrap_or(Value::Null);
    let source = m.get("source").and_then(Value::as_str).unwrap_or("").to_string();
    let mut e = Map::new();
    e.insert("appId".into(), json!(app_id));
    e.insert("package".into(), pkg.get("name").cloned().unwrap_or(Value::Null));
    if let Some(p) = pkg.get("pname").filter(|p| p.is_string()) {
        e.insert("pname".into(), p.clone());
    }
    e.insert("source".into(), json!(source));
    for k in ["method", "layers", "eolRebasedFrom", "dbGenerated"] {
        if let Some(v) = m.get(k) {
            e.insert(k.into(), normalize(v));
        }
    }
    if let Some(v) = m.get("sourceProvenance") {
        e.insert("sourceProvenance".into(), source_types(v));
    }
    e.insert(
        "permissions".into(),
        normalize(profile.get("permissions").unwrap_or(&Value::Null)),
    );
    e.insert(
        "options".into(),
        normalize(profile.get("options").unwrap_or(&Value::Null)),
    );
    if let Some(c) = profile.get("cli") {
        e.insert("cli".into(), normalize(c));
    }
    if source == "flathub" {
        if let Some((perms, arch)) = db {
            if let Some(entry) = perms.get(&app_id) {
                e.insert("flathub".into(), flathub_permissions(entry, arch));
            }
        }
    }
    Some((app_id, Value::Object(e)))
}

/// Build a manifest from the profiles found in `roots` (wrapper outputs;
/// their `share/flatnix/*.profile.json`). `db`: the Flathub permissions
/// (`flathub-permissions.json`) and the Flatpak arch, for `flathub`.
/// `installed`: a file with one line per installed package,
/// `<name>[\t<output path>...]` (`lib.getName`, and for a flatnix wrapper
/// its outputs); every package none of whose outputs holds a profile is
/// recorded in `unsandboxed`, so that an app whose sandbox disappears
/// (excluded, a build-time passthrough, flatnix switched off) is told apart
/// from an app that was uninstalled.
pub fn build_manifest(
    roots: &[String],
    db: Option<(&Value, &str)>,
    db_generated: Option<&str>,
    installed: Option<&str>,
) -> Result<Value, String> {
    // the apps' own profiles (`<id>.profile.json`) before the launcher
    // entries' (`<id>@<entry>.profile.json`), so that an app's own sandbox
    // takes the plain key whatever the paths are
    let mut files = BTreeSet::new();
    for r in roots {
        let dir = format!("{}/share/flatnix", r.trim_end_matches('/'));
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for ent in rd.flatten() {
            let name = ent.file_name().to_string_lossy().into_owned();
            if name.ends_with(".profile.json") {
                files.insert((name.contains('@'), format!("{}/{}", dir, name)));
            }
        }
    }
    // the same profile reached through several roots counts once
    let mut seen = BTreeSet::new();
    let mut apps = Map::new();
    for (_, f) in files {
        let real = std::fs::canonicalize(&f)
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or(f.clone());
        if !seen.insert(real) {
            continue;
        }
        let text = std::fs::read_to_string(&f).map_err(|e| format!("{}: {}", f, e))?;
        let v: Value = serde_json::from_str(&text).map_err(|e| format!("{}: {}", f, e))?;
        let Some((id, entry)) = manifest_entry(&v, db) else {
            continue;
        };
        if apps.get(&id) == Some(&entry) {
            continue;
        }
        let mut key = id.clone();
        if apps.contains_key(&key) {
            // two packages with the same app ID: keep both, apart
            let pkg = entry.get("package").and_then(Value::as_str).unwrap_or("?").to_string();
            key = format!("{} ({})", id, pkg);
            let mut n = 2;
            while apps.contains_key(&key) {
                key = format!("{} ({} #{})", id, pkg, n);
                n += 1;
            }
        }
        apps.insert(key, entry);
    }
    let mut m = json!({
        "kind": MANIFEST_KIND,
        "schemaVersion": MANIFEST_SCHEMA,
        "dbGenerated": db_generated,
        "apps": apps,
    });
    if let Some(f) = installed {
        let text = std::fs::read_to_string(f).map_err(|e| format!("{}: {}", f, e))?;
        let mut names = BTreeSet::new();
        for line in text.lines() {
            let mut parts = line.split('\t');
            let name = parts.next().unwrap_or("").trim();
            if name.is_empty() {
                continue;
            }
            if !parts.any(has_profile) {
                names.insert(name.to_string());
            }
        }
        m["unsandboxed"] = json!(names);
    }
    Ok(m)
}

/// Whether the output `root` holds a flatnix profile (a wrapper that
/// sandboxes at least one of its programs).
fn has_profile(root: &str) -> bool {
    let dir = format!("{}/share/flatnix", root.trim_end_matches('/'));
    std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .any(|e| e.file_name().to_string_lossy().ends_with(".profile.json"))
        })
        .unwrap_or(false)
}

/// The `pname` of a derivation name, as Nix's `builtins.parseDrvName`
/// splits it: up to the first `-` that is followed by a non-letter.
pub fn pname_of(name: &str) -> &str {
    let b = name.as_bytes();
    for i in 0..b.len() {
        if b[i] == b'-' && b.get(i + 1).is_some_and(|c| !c.is_ascii_alphabetic()) {
            return &name[..i];
        }
    }
    name
}

/// Read a manifest: a file, or a NixOS system / Home Manager generation
/// directory that contains one. `Ok(None)`: the directory has none (a
/// generation built before flatnix wrote manifests, or without flatnix).
pub fn load(path: &str) -> Result<Option<(String, Value)>, String> {
    let p = std::path::Path::new(path);
    let file = if p.is_dir() {
        match [SYSTEM_MANIFEST, HOME_MANIFEST]
            .iter()
            .map(|r| p.join(r))
            .find(|f| f.exists())
        {
            Some(f) => f,
            None => return Ok(None),
        }
    } else if p.exists() {
        p.to_path_buf()
    } else {
        return Err(format!("{}: no such file or directory", path));
    };
    let shown = file.to_string_lossy().into_owned();
    let text = std::fs::read_to_string(&file).map_err(|e| format!("{}: {}", shown, e))?;
    let v: Value = serde_json::from_str(&text).map_err(|e| format!("{}: {}", shown, e))?;
    if v.get("kind").and_then(Value::as_str) != Some(MANIFEST_KIND) {
        return Err(format!("{}: not a flatnix permissions manifest", shown));
    }
    if v.get("schemaVersion").and_then(Value::as_u64) != Some(MANIFEST_SCHEMA) {
        return Err(format!("{}: unsupported manifest schemaVersion", shown));
    }
    Ok(Some((shown, v)))
}

// ---------------------------------------------------------------------------
// diff

/// Which way a change moves the sandbox.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Dir {
    /// More access (a grant added, a bus name raised, a restriction removed).
    Widen,
    /// Less access.
    Narrow,
    /// Neither, or not decidable (environment, provenance, cli settings).
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub dir: Dir,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Added,
    Removed,
    /// Gone from the sandboxed apps while its package is still installed,
    /// unsandboxed: the widest change there is.
    Unsandboxed,
    Changed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppDiff {
    pub key: String,
    pub kind: Kind,
    pub old_package: Option<String>,
    pub new_package: Option<String>,
    /// The new entry is the old key under its eol-rebased ID, or (with
    /// `id_changed`) under the new ID of the same package.
    pub renamed_from: Option<String>,
    /// [`Self::renamed_from`] is an app ID change of one package, not a
    /// Flathub rename: the app's data stays in the old `~/.var/app/<id>`.
    pub id_changed: bool,
    pub changes: Vec<Change>,
}

impl AppDiff {
    pub fn widened(&self) -> bool {
        self.kind == Kind::Unsandboxed || self.changes.iter().any(|c| c.dir == Dir::Widen)
    }
    pub fn narrowed(&self) -> bool {
        self.changes.iter().any(|c| c.dir == Dir::Narrow)
    }
    pub fn label(&self) -> &'static str {
        match self.kind {
            Kind::Added => "new app",
            Kind::Removed => "removed",
            Kind::Unsandboxed => "SANDBOX REMOVED",
            Kind::Changed => match (self.widened(), self.narrowed()) {
                (true, true) => "widened and narrowed",
                (true, false) => "WIDENED",
                (false, true) => "narrowed",
                (false, false) => "changed",
            },
        }
    }
}

fn change(dir: Dir, text: String) -> Change {
    Change { dir, text }
}

/// The short names of nixpkgs' `lib.sourceTypes`
/// (`meta.sourceProvenance`, security-tradeoffs.md 4.13).
const SOURCE_TYPES: [&str; 4] = ["fromSource", "binaryNativeCode", "binaryBytecode", "binaryFirmware"];

/// `meta.sourceProvenance` as the manifest records it: each value that is
/// a `lib.sourceTypes` short name as it is, anything else (the package's
/// own text, control characters, a non-string) as an empty string.
fn source_types(v: &Value) -> Value {
    let one = |x: &Value| match x.as_str() {
        Some(s) if SOURCE_TYPES.contains(&s) => json!(s),
        _ => json!(""),
    };
    match v {
        Value::Array(a) => Value::Array(a.iter().map(one).collect()),
        Value::Null => Value::Null,
        other => Value::Array(vec![one(other)]),
    }
}

/// How the diff shows a recorded `meta.sourceProvenance`: its
/// `lib.sourceTypes` short names, and `(other)` for any other value, which
/// is never shown as text.
fn source_type_names(v: Option<&Value>) -> String {
    let Some(v) = v.filter(|v| !v.is_null()) else {
        return "(unset)".into();
    };
    let set = str_set(Some(&source_types(v)));
    let mut out: Vec<&str> = set.iter().map(String::as_str).filter(|s| !s.is_empty()).collect();
    if set.contains("") {
        out.push("(other)");
    }
    if out.is_empty() {
        "(none)".into()
    } else {
        out.join(" ")
    }
}

fn show(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => "(unset)".into(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
    }
}

fn str_set(v: Option<&Value>) -> BTreeSet<String> {
    match v {
        Some(Value::Array(a)) => a.iter().map(|x| show(Some(x))).collect(),
        Some(Value::Null) | None => BTreeSet::new(),
        Some(other) => [show(Some(other))].into_iter().collect(),
    }
}

/// A Flatpak filesystem entry that takes access away (`!path`, `host-reset`).
fn is_negation(key: &str, item: &str) -> bool {
    key == "filesystems" && (item.starts_with('!') || item == "host-reset")
}

fn diff_context(old: Option<&Value>, new: Option<&Value>, out: &mut Vec<Change>) {
    let keys: BTreeSet<String> = [old, new]
        .iter()
        .filter_map(|v| v.and_then(Value::as_object))
        .flat_map(|o| o.keys().cloned())
        .collect();
    for k in keys {
        let a = str_set(old.and_then(|o| o.get(&k)));
        let b = str_set(new.and_then(|o| o.get(&k)));
        for x in b.difference(&a) {
            let d = if is_negation(&k, x) { Dir::Narrow } else { Dir::Widen };
            out.push(change(d, format!("+ {}={}", k, x)));
        }
        for x in a.difference(&b) {
            let d = if is_negation(&k, x) { Dir::Widen } else { Dir::Narrow };
            out.push(change(d, format!("- {}={}", k, x)));
        }
    }
}

/// see < talk < own (Flatpak's FlatpakPolicy; "none" never appears after
/// the merge, an absent name is no access).
fn bus_level(v: Option<&Value>) -> i32 {
    match v.and_then(Value::as_str) {
        None | Some("none") => 0,
        Some("see") => 1,
        Some("talk") => 2,
        Some("own") => 3,
        Some(_) => 1,
    }
}

fn diff_bus(what: &str, old: Option<&Value>, new: Option<&Value>, out: &mut Vec<Change>) {
    let names: BTreeSet<String> = [old, new]
        .iter()
        .filter_map(|v| v.and_then(Value::as_object))
        .flat_map(|o| o.keys().cloned())
        .collect();
    for n in names {
        let (a, b) = (old.and_then(|o| o.get(&n)), new.and_then(|o| o.get(&n)));
        if a == b {
            continue;
        }
        let (la, lb) = (bus_level(a), bus_level(b));
        let d = match lb.cmp(&la) {
            std::cmp::Ordering::Greater => Dir::Widen,
            std::cmp::Ordering::Less => Dir::Narrow,
            std::cmp::Ordering::Equal => Dir::Other,
        };
        let sign = match (a, b) {
            (None, _) => "+",
            (_, None) => "-",
            _ => "~",
        };
        let text = match (a, b) {
            (None, Some(v)) => format!("+ {} {}={}", what, n, show(Some(v))),
            (Some(v), None) => format!("- {} {}={}", what, n, show(Some(v))),
            _ => format!("{} {} {}: {} -> {}", sign, what, n, show(a), show(b)),
        };
        out.push(change(d, text));
    }
}

/// Leaves of a JSON value as `path=value` strings.
fn flatten(prefix: &str, v: &Value, out: &mut BTreeSet<String>) {
    match v {
        Value::Object(o) => {
            for (k, x) in o {
                flatten(&format!("{}.{}", prefix, k), x, out);
            }
        }
        Value::Array(a) => {
            for x in a {
                match x {
                    Value::Object(_) | Value::Array(_) => out.insert(format!("{}[]={}", prefix, x)),
                    _ => out.insert(format!("{}[]={}", prefix, show(Some(x)))),
                };
            }
        }
        other => {
            out.insert(format!("{}={}", prefix, show(Some(other))));
        }
    }
}

/// Leaf-wise difference; `added` says which way an added leaf moves the
/// sandbox (a removed one moves it the other way), `None`: neither.
fn diff_leaves(prefix: &str, old: Option<&Value>, new: Option<&Value>, added: Option<Dir>, out: &mut Vec<Change>) {
    let (mut a, mut b) = (BTreeSet::new(), BTreeSet::new());
    if let Some(v) = old {
        flatten(prefix, v, &mut a);
    }
    if let Some(v) = new {
        flatten(prefix, v, &mut b);
    }
    let (plus, minus) = match added {
        Some(Dir::Widen) => (Dir::Widen, Dir::Narrow),
        Some(Dir::Narrow) => (Dir::Narrow, Dir::Widen),
        _ => (Dir::Other, Dir::Other),
    };
    for x in b.difference(&a) {
        out.push(change(plus, format!("+ {}", x)));
    }
    for x in a.difference(&b) {
        out.push(change(minus, format!("- {}", x)));
    }
}

fn diff_permissions(old: Option<&Value>, new: Option<&Value>, out: &mut Vec<Change>) {
    let get = |v: Option<&Value>, k: &str| v.and_then(|p| p.get(k)).filter(|x| !x.is_null()).cloned();
    let keys: BTreeSet<String> = [old, new]
        .iter()
        .filter_map(|v| v.and_then(Value::as_object))
        .flat_map(|o| o.keys().cloned())
        .collect();
    for k in keys {
        let (a, b) = (get(old, &k), get(new, &k));
        if a == b {
            continue;
        }
        let (a, b) = (a.as_ref(), b.as_ref());
        match k.as_str() {
            "context" => diff_context(a, b, out),
            "sessionBus" | "systemBus" | "a11yBus" => diff_bus(&k, a, b, out),
            "environment" => {
                let names: BTreeSet<String> = [a, b]
                    .iter()
                    .filter_map(|v| v.and_then(Value::as_object))
                    .flat_map(|o| o.keys().cloned())
                    .collect();
                for n in names {
                    let (x, y) = (a.and_then(|o| o.get(&n)), b.and_then(|o| o.get(&n)));
                    if x != y {
                        out.push(change(
                            Dir::Other,
                            format!("~ environment {}: {} -> {}", n, show(x), show(y)),
                        ));
                    }
                }
            }
            "usb" => {
                // hidden-devices is a block list
                let part = |v: Option<&Value>, key: &str| v.and_then(|u| u.get(key)).cloned();
                let enumerable = "enumerable-devices";
                let hidden = "hidden-devices";
                diff_leaves(
                    "usb.enumerable-devices",
                    part(a, enumerable).as_ref(),
                    part(b, enumerable).as_ref(),
                    Some(Dir::Widen),
                    out,
                );
                diff_leaves(
                    "usb.hidden-devices",
                    part(a, hidden).as_ref(),
                    part(b, hidden).as_ref(),
                    Some(Dir::Narrow),
                    out,
                );
                let rest = |v: Option<&Value>| {
                    v.and_then(Value::as_object).map(|o| {
                        Value::Object(
                            o.iter()
                                .filter(|(k, _)| *k != enumerable && *k != hidden)
                                .map(|(k, v)| (k.clone(), v.clone()))
                                .collect(),
                        )
                    })
                };
                diff_leaves("usb", rest(a).as_ref(), rest(b).as_ref(), None, out);
            }
            "policies" | "extraBinds" => diff_leaves(&k, a, b, Some(Dir::Widen), out),
            _ => diff_leaves(&k, a, b, None, out),
        }
    }
}

/// The order of the flatnix options whose values are strictly wider or
/// narrower than each other (the profile schema; absent = its default).
fn option_rank(key: &str, v: Option<&Value>) -> Option<i32> {
    let s = v.and_then(Value::as_str);
    let b = v.and_then(Value::as_bool);
    match key {
        "spawn" => match s.unwrap_or("none") {
            "none" => Some(0),
            "sandbox" => Some(1),
            "all" => Some(2),
            _ => None,
        },
        "x11" => match s.unwrap_or("flatpak") {
            "deny" => Some(0),
            "wayland-preferred" => Some(1),
            "flatpak" => Some(2),
            _ => None,
        },
        "landlock" | "waylandSecurityContext" => match s.unwrap_or("auto") {
            "require" => Some(0),
            "auto" => Some(1),
            "off" => Some(2),
            _ => None,
        },
        // a read-only root is narrower
        "readOnlyRoot" => Some(if b.unwrap_or(true) { 0 } else { 1 }),
        "runtimeOverrides" => Some(if b.unwrap_or(false) { 1 } else { 0 }),
        "hostTheming" => Some(if b.unwrap_or(true) { 1 } else { 0 }),
        "a11yBus" => Some(if b.unwrap_or(true) { 1 } else { 0 }),
        "documentPortal" => Some(if b.unwrap_or(true) { 1 } else { 0 }),
        // security.flatnix.dconf.enable (absent = false): host settings
        // copied in is wider
        "dconf" => Some(if b.unwrap_or(false) { 1 } else { 0 }),
        // apps.<name>.allowUserNamespaces (absent = false)
        "userNamespaces" => Some(if b.unwrap_or(false) { 1 } else { 0 }),
        // hardening.ioUring (absent = allow): denied is narrower
        "ioUring" => match s.unwrap_or("allow") {
            "deny" => Some(0),
            "allow" => Some(1),
            _ => None,
        },
        _ => None,
    }
}

/// The order of the `cli` settings whose values are strictly wider or
/// narrower than each other (docs/cli-sandbox.md 6.2).
fn cli_rank(key: &str, v: Option<&Value>) -> Option<i32> {
    match key {
        "sessionBus" | "nixDaemon" | "userNamespaces" | "inheritPath" => {
            Some(if v.and_then(Value::as_bool).unwrap_or(false) {
                1
            } else {
                0
            })
        }
        "nixStore" => match v.and_then(Value::as_str).unwrap_or("closure") {
            "closure" => Some(0),
            "all" => Some(1),
            _ => None,
        },
        // the daemon as an untrusted client is narrower than with the
        // user's own trust (absent: inherit)
        "nixDaemonTrust" => match v.and_then(Value::as_str).unwrap_or("inherit") {
            "untrusted" => Some(0),
            "inherit" => Some(1),
            _ => None,
        },
        // an untrusted proxy is narrower than the socket itself
        "nixDaemonProxy" => Some(if v.is_some_and(|x| !x.is_null()) { 0 } else { 1 }),
        _ => None,
    }
}

/// The difference of two `cli` sections: binds added widen, read-only
/// project paths added narrow, the switches of [`cli_rank`] by their order.
fn diff_cli(old: Option<&Value>, new: Option<&Value>, out: &mut Vec<Change>) {
    let keys: BTreeSet<String> = [old, new]
        .iter()
        .filter_map(|v| v.and_then(Value::as_object))
        .flat_map(|o| o.keys().cloned())
        .collect();
    for k in keys {
        let (a, b) = (old.and_then(|o| o.get(&k)), new.and_then(|o| o.get(&k)));
        if a == b {
            continue;
        }
        match k.as_str() {
            "binds" => diff_leaves("cli.binds", a, b, Some(Dir::Widen), out),
            "project" => {
                let part = |v: Option<&Value>, key: &str| v.and_then(|p| p.get(key)).cloned();
                let ro = ["readOnly", "readOnlyIfPresent"];
                for key in ro {
                    diff_leaves(
                        &format!("cli.project.{}", key),
                        part(a, key).as_ref(),
                        part(b, key).as_ref(),
                        Some(Dir::Narrow),
                        out,
                    );
                }
                let rest = |v: Option<&Value>| {
                    v.and_then(Value::as_object).map(|o| {
                        Value::Object(
                            o.iter()
                                .filter(|(k, _)| !ro.contains(&k.as_str()))
                                .map(|(k, v)| (k.clone(), v.clone()))
                                .collect(),
                        )
                    })
                };
                diff_leaves("cli.project", rest(a).as_ref(), rest(b).as_ref(), None, out);
            }
            _ => match (cli_rank(&k, a), cli_rank(&k, b)) {
                (Some(x), Some(y)) => {
                    // equal ranks: the same setting spelled two ways
                    let d = match y.cmp(&x) {
                        std::cmp::Ordering::Greater => Dir::Widen,
                        std::cmp::Ordering::Less => Dir::Narrow,
                        std::cmp::Ordering::Equal => Dir::Other,
                    };
                    out.push(change(d, format!("~ cli {}: {} -> {}", k, show(a), show(b))));
                }
                _ => diff_leaves(&format!("cli.{}", k), a, b, None, out),
            },
        }
    }
}

fn diff_options(old: Option<&Value>, new: Option<&Value>, out: &mut Vec<Change>) {
    let keys: BTreeSet<String> = [old, new]
        .iter()
        .filter_map(|v| v.and_then(Value::as_object))
        .flat_map(|o| o.keys().cloned())
        .collect();
    for k in keys {
        let (a, b) = (old.and_then(|o| o.get(&k)), new.and_then(|o| o.get(&k)));
        if a == b {
            continue;
        }
        if k == "extraEnvPassthrough" {
            diff_leaves("options.extraEnvPassthrough", a, b, Some(Dir::Widen), out);
            continue;
        }
        let d = match (option_rank(&k, a), option_rank(&k, b)) {
            (Some(x), Some(y)) if y > x => Dir::Widen,
            (Some(x), Some(y)) if y < x => Dir::Narrow,
            _ => Dir::Other,
        };
        out.push(change(d, format!("~ option {}: {} -> {}", k, show(a), show(b))));
    }
}

/// The changes between two manifest entries of one app.
pub fn diff_entry(old: &Value, new: &Value) -> Vec<Change> {
    let mut out = Vec::new();
    diff_permissions(old.get("permissions"), new.get("permissions"), &mut out);
    diff_options(old.get("options"), new.get("options"), &mut out);
    if old.get("cli") != new.get("cli") {
        diff_cli(old.get("cli"), new.get("cli"), &mut out);
    }
    if old.get("source") != new.get("source") {
        out.push(change(
            Dir::Other,
            format!(
                "~ base layer: {} -> {}",
                show(old.get("source")),
                show(new.get("source"))
            ),
        ));
    }
    // meta.sourceProvenance (security-tradeoffs.md 4.13): informational and
    // never a widening. Not shown when only the old manifest lacks it, so
    // that a baseline written before the field existed compares cleanly; a
    // package that drops it shows as `-> (unset)`.
    let (a, b) = (old.get("sourceProvenance"), new.get("sourceProvenance"));
    if a.is_some() {
        let (a, b) = (source_type_names(a), source_type_names(b));
        if a != b {
            out.push(change(Dir::Other, format!("~ sourceProvenance: {} -> {}", a, b)));
        }
    }
    // Widened first: they are what a reviewer looks for.
    out.sort_by_key(|c| c.dir);
    out
}

fn apps(m: &Value) -> BTreeMap<String, Value> {
    m.get("apps")
        .and_then(Value::as_object)
        .map(|o| o.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
        .unwrap_or_default()
}

fn package(v: &Value) -> Option<String> {
    v.get("package").and_then(Value::as_str).map(normalize_store_paths)
}

/// The package name of a manifest entry: its `pname`, else the name of
/// its package without the version.
fn entry_pname(v: &Value) -> Option<String> {
    v.get("pname").and_then(Value::as_str).map(str::to_string).or_else(|| {
        v.get("package")
            .and_then(Value::as_str)
            .map(|p| pname_of(p).to_string())
    })
}

/// The app ID of a manifest entry (`key` when it has none).
fn entry_app_id<'a>(key: &'a str, v: &'a Value) -> &'a str {
    v.get("appId").and_then(Value::as_str).unwrap_or(key)
}

/// The change line of an app ID change: where the data is, and the two
/// ways to keep it (docs/updates.md, "When an app's ID changes").
fn id_change_line(old_id: &str, new_id: &str) -> Change {
    change(
        Dir::Other,
        format!(
            "~ app ID: {o} -> {n}. Its data stays in ~/.var/app/{o}, and under the new ID it \
             starts from ~/.var/app/{n}. To keep the old ID, set apps.<name>.appId = \"{o}\". \
             To copy the data, run flatnix-migrate --from-app-id {o} {n} (portal permissions, \
             stored by app ID, are not copied)",
            o = old_id,
            n = new_id
        ),
    )
}

/// Every app whose permissions differ between the manifests `old` and
/// `new`, apps added and removed included. An app that Flathub renamed
/// (the new entry's `eolRebasedFrom` is an old key that is gone) is
/// compared with its old entry. So is an app whose ID changed while its
/// package stayed: the only entry of a package that is gone, and the only
/// new entry of the same package (`id_changed`; not when the package now
/// runs unsandboxed, which is reported as that).
pub fn diff(old: &Value, new: &Value) -> Vec<AppDiff> {
    let (a, b) = (apps(old), apps(new));
    let mut renamed: BTreeMap<String, String> = BTreeMap::new(); // old key -> new key
    for (k, v) in &b {
        if a.contains_key(k) {
            continue;
        }
        if let Some(from) = v.get("eolRebasedFrom").and_then(Value::as_str) {
            if a.contains_key(from) && !b.contains_key(from) {
                renamed.insert(from.to_string(), k.clone());
            }
        }
    }
    let unsandboxed = str_set(new.get("unsandboxed"));
    // app ID changes: pname -> (removed keys, added keys)
    let mut by_pname: BTreeMap<String, (Vec<String>, Vec<String>)> = BTreeMap::new();
    for (k, v) in &a {
        if !b.contains_key(k) && !renamed.contains_key(k) {
            if let Some(p) = entry_pname(v) {
                by_pname.entry(p).or_default().0.push(k.clone());
            }
        }
    }
    for (k, v) in &b {
        if !a.contains_key(k) && !renamed.values().any(|n| n == k) {
            if let Some(p) = entry_pname(v) {
                by_pname.entry(p).or_default().1.push(k.clone());
            }
        }
    }
    let mut id_changed: BTreeSet<String> = BTreeSet::new(); // new keys
    for (p, (gone, added)) in by_pname {
        if let ([o], [n]) = (gone.as_slice(), added.as_slice()) {
            if !unsandboxed.contains(&p) {
                renamed.insert(o.clone(), n.clone());
                id_changed.insert(n.clone());
            }
        }
    }
    let mut out = Vec::new();
    for (k, v) in &b {
        let from = renamed.iter().find(|(_, n)| *n == k).map(|(o, _)| o.clone());
        let old_entry = a.get(k).or_else(|| from.as_ref().and_then(|f| a.get(f)));
        match old_entry {
            None => out.push(AppDiff {
                key: k.clone(),
                kind: Kind::Added,
                old_package: None,
                new_package: package(v),
                renamed_from: None,
                id_changed: false,
                changes: Vec::new(),
            }),
            Some(o) => {
                let mut changes = diff_entry(o, v);
                let moved = id_changed.contains(k);
                if moved {
                    let old_key = from.as_deref().unwrap_or(k);
                    changes.push(id_change_line(entry_app_id(old_key, o), entry_app_id(k, v)));
                }
                if !changes.is_empty() || from.is_some() {
                    out.push(AppDiff {
                        key: k.clone(),
                        kind: Kind::Changed,
                        old_package: package(o),
                        new_package: package(v),
                        renamed_from: from,
                        id_changed: moved,
                        changes,
                    });
                }
            }
        }
    }
    for (k, v) in &a {
        if !b.contains_key(k) && !renamed.contains_key(k) {
            let pname = entry_pname(v);
            let lost = pname.filter(|p| unsandboxed.contains(p));
            out.push(AppDiff {
                key: k.clone(),
                kind: if lost.is_some() {
                    Kind::Unsandboxed
                } else {
                    Kind::Removed
                },
                old_package: package(v),
                new_package: None,
                renamed_from: None,
                id_changed: false,
                changes: lost
                    .map(|p| {
                        vec![change(
                            Dir::Widen,
                            format!(
                                "! sandbox removed: {} is still installed and now runs unsandboxed \
                                 (excluded, not wrapped, or flatnix switched off)",
                                p
                            ),
                        )]
                    })
                    .unwrap_or_default(),
            });
        }
    }
    // The highest severity first: a reviewer must not miss it.
    out.sort_by_key(|d| d.kind != Kind::Unsandboxed);
    out
}

/// The human-readable report of `diff`.
pub fn format(diffs: &[AppDiff]) -> String {
    let mut s = String::new();
    for d in diffs {
        let pkg = match (&d.old_package, &d.new_package) {
            (Some(a), Some(b)) if a != b => format!("{} -> {}", a, b),
            (_, Some(b)) => b.clone(),
            (Some(a), None) => a.clone(),
            (None, None) => "?".into(),
        };
        let renamed = d
            .renamed_from
            .as_ref()
            .map(|r| {
                if d.id_changed {
                    format!(", app ID changed from {}", r)
                } else {
                    format!(", renamed from {}", r)
                }
            })
            .unwrap_or_default();
        s.push_str(&format!("  {} ({}{}): {}\n", d.key, pkg, renamed, d.label()));
        for c in &d.changes {
            s.push_str(&format!("      {}\n", c.text));
        }
    }
    let count = |f: &dyn Fn(&AppDiff) -> bool| diffs.iter().filter(|d| f(d)).count();
    s.push_str(&format!(
        "  {}{} widened, {} narrowed, {} other changes, {} new, {} removed\n",
        match count(&|d| d.kind == Kind::Unsandboxed) {
            0 => String::new(),
            n => format!("{} sandbox removed, ", n),
        },
        count(&|d| d.kind == Kind::Changed && d.widened()),
        count(&|d| d.kind == Kind::Changed && !d.widened() && d.narrowed()),
        count(&|d| d.kind == Kind::Changed && !d.widened() && !d.narrowed()),
        count(&|d| d.kind == Kind::Added),
        count(&|d| d.kind == Kind::Removed),
    ));
    s
}

/// The machine-readable report of `diff` (`--json`).
pub fn to_json(diffs: &[AppDiff]) -> Value {
    Value::Array(
        diffs
            .iter()
            .map(|d| {
                json!({
                    "app": d.key,
                    "status": match d.kind {
                        Kind::Added => "added",
                        Kind::Removed => "removed",
                        Kind::Unsandboxed => "unsandboxed",
                        Kind::Changed => match (d.widened(), d.narrowed()) {
                            (true, true) => "widened-and-narrowed",
                            (true, false) => "widened",
                            (false, true) => "narrowed",
                            (false, false) => "changed",
                        },
                    },
                    "oldPackage": d.old_package,
                    "newPackage": d.new_package,
                    "renamedFrom": d.renamed_from,
                    "idChanged": d.id_changed,
                    "changes": d.changes.iter().map(|c| json!({
                        "direction": match c.dir { Dir::Widen => "widen", Dir::Narrow => "narrow", Dir::Other => "other" },
                        "change": c.text,
                    })).collect::<Vec<_>>(),
                })
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(apps: Value) -> Value {
        json!({"kind": MANIFEST_KIND, "schemaVersion": 1, "apps": apps})
    }
    fn entry(pkg: &str, perms: Value, options: Value) -> Value {
        json!({"appId": "x", "package": pkg, "source": "flathub", "permissions": perms, "options": options})
    }

    #[test]
    fn store_paths_are_normalized() {
        let h = "a".repeat(32);
        assert_eq!(
            normalize_store_paths(&format!("/nix/store/{}-gst-1.0/lib:/nix/store/{}-b", h, h)),
            "/nix/store/<path>/lib:/nix/store/<path>"
        );
        assert_eq!(normalize_store_paths("/nix/store/short"), "/nix/store/short");
        assert_eq!(normalize_store_paths("~/Music:ro"), "~/Music:ro");
    }

    #[test]
    fn widened_narrowed_and_other() {
        let old = manifest(json!({
            "org.a.A": entry("a-1", json!({"context": {"shared": ["ipc"], "filesystems": ["xdg-music:ro", "!~/.ssh"]},
                                         "sessionBus": {"org.x": "talk", "org.y": "own"}}), json!({"x11": "wayland-preferred"})),
            "org.b.B": entry("b-1", json!({"context": {"sockets": ["x11", "wayland"]}}), json!({})),
            "org.c.C": entry("c-1", json!({"environment": {"FOO": "1"}}), json!({})),
            "org.gone.G": entry("g-1", json!({}), json!({})),
        }));
        let new = manifest(json!({
            "org.a.A": entry("a-2", json!({"context": {"shared": ["ipc", "network"], "filesystems": ["xdg-music:ro"]},
                                         "sessionBus": {"org.x": "own", "org.y": "own"}}), json!({"x11": "flatpak"})),
            "org.b.B": entry("b-2", json!({"context": {"sockets": ["wayland"]}}), json!({})),
            "org.c.C": entry("c-1", json!({"environment": {"FOO": "2"}}), json!({})),
            "org.new.N": entry("n-1", json!({}), json!({})),
        }));
        let d = diff(&old, &new);
        let by = |k: &str| d.iter().find(|x| x.key == k).unwrap();
        let a = by("org.a.A");
        assert_eq!(a.label(), "WIDENED");
        let texts: Vec<&str> = a.changes.iter().map(|c| c.text.as_str()).collect();
        assert!(texts.contains(&"+ shared=network"), "{:?}", texts);
        assert!(texts.contains(&"- filesystems=!~/.ssh"), "{:?}", texts);
        assert!(texts.contains(&"~ sessionBus org.x: talk -> own"), "{:?}", texts);
        assert!(
            texts.contains(&"~ option x11: wayland-preferred -> flatpak"),
            "{:?}",
            texts
        );
        assert!(a.changes.iter().all(|c| c.dir == Dir::Widen), "{:?}", a.changes);
        assert_eq!(by("org.b.B").label(), "narrowed");
        assert_eq!(by("org.c.C").label(), "changed");
        assert_eq!(by("org.new.N").kind, Kind::Added);
        assert_eq!(by("org.gone.G").kind, Kind::Removed);
        assert_eq!(d.len(), 5);
        let text = format(&d);
        assert!(text.contains("org.a.A (a-1 -> a-2): WIDENED"), "{}", text);
        assert!(
            text.contains("1 widened, 1 narrowed, 1 other changes, 1 new, 1 removed"),
            "{}",
            text
        );
        assert_eq!(to_json(&d)[0]["status"], "widened");
    }

    #[test]
    fn a_sandbox_that_disappears_is_the_strongest_widening() {
        // org.a.A lost its sandbox (its package is still installed, now
        // unsandboxed: excluded, a build-time passthrough, flatnix disabled);
        // org.gone.G was uninstalled; org.c.C widened normally.
        let old = manifest(json!({
            "org.a.A": entry("firefox-133.0", json!({}), json!({})),
            "org.gone.G": entry("gone-1", json!({}), json!({})),
            "org.c.C": entry("c-1", json!({}), json!({})),
            "org.d.D": entry("gimp-with-plugins-2.10.38", json!({}), json!({})),
        }));
        let mut new = manifest(json!({
            "org.c.C": entry("c-1", json!({"context": {"shared": ["network"]}}), json!({})),
        }));
        new["unsandboxed"] = json!(["coreutils", "firefox", "gimp-with-plugins"]);
        let d = diff(&old, &new);
        let by = |k: &str| d.iter().find(|x| x.key == k).unwrap();
        assert_eq!(by("org.a.A").kind, Kind::Unsandboxed);
        assert!(by("org.a.A").widened());
        assert_eq!(by("org.a.A").label(), "SANDBOX REMOVED");
        assert_eq!(by("org.a.A").old_package.as_deref(), Some("firefox-133.0"));
        // the pname of an entry without one comes from its name
        assert_eq!(by("org.d.D").kind, Kind::Unsandboxed);
        assert_eq!(by("org.gone.G").kind, Kind::Removed);
        assert!(!by("org.gone.G").widened());
        // the highest severity: listed first
        assert_eq!(d[0].kind, Kind::Unsandboxed);
        assert_eq!(d[1].kind, Kind::Unsandboxed);
        let text = format(&d);
        assert!(text.contains("org.a.A (firefox-133.0): SANDBOX REMOVED"), "{}", text);
        assert!(text.contains("2 sandbox removed, 1 widened"), "{}", text);
        let j = to_json(&d);
        assert_eq!(j[0]["status"], "unsandboxed");
        assert_eq!(j[0]["changes"][0]["direction"], "widen");
        // an entry with an explicit pname is matched by it
        let mut e = entry("weird-name-1", json!({}), json!({}));
        e["pname"] = json!("firefox");
        let old = manifest(json!({"org.a.A": e}));
        assert_eq!(diff(&old, &new)[0].kind, Kind::Unsandboxed);
        // a new manifest without the list (none recorded): removed, as before
        let plain = manifest(json!({}));
        assert_eq!(diff(&old, &plain)[0].kind, Kind::Removed);
    }

    #[test]
    fn pname_of_a_name() {
        assert_eq!(pname_of("firefox-133.0"), "firefox");
        assert_eq!(pname_of("gimp-with-plugins-2.10.38"), "gimp-with-plugins");
        assert_eq!(pname_of("hello"), "hello");
        assert_eq!(pname_of("foo-bar"), "foo-bar");
        assert_eq!(pname_of("foo-1-bar"), "foo");
    }

    #[test]
    fn identical_manifests_have_no_diff() {
        let m = manifest(json!({"org.a.A": entry("a-1", json!({"context": {"shared": ["ipc"]}}), json!({}))}));
        assert!(diff(&m, &m).is_empty());
        // a version bump alone is not a permission change
        let n = manifest(json!({"org.a.A": entry("a-2", json!({"context": {"shared": ["ipc"]}}), json!({}))}));
        assert!(diff(&m, &n).is_empty());
    }

    #[test]
    fn eol_rebase_is_compared_with_the_old_id() {
        let old = manifest(json!({"org.old.O": entry("o-1", json!({"context": {"shared": ["ipc"]}}), json!({}))}));
        let mut e = entry("o-2", json!({"context": {"shared": ["ipc", "network"]}}), json!({}));
        e["eolRebasedFrom"] = json!("org.old.O");
        let new = manifest(json!({"org.new.N": e}));
        let d = diff(&old, &new);
        assert_eq!(d.len(), 1, "{:?}", d);
        assert_eq!(d[0].renamed_from.as_deref(), Some("org.old.O"));
        assert!(d[0].widened());
    }

    /// An app whose ID changed while its package stayed (flatnix 0.3's
    /// alias rule, a db update, an `appId` that was set or removed) is
    /// one "app ID changed" record, compared with its old entry and naming
    /// both data directories, not "removed" plus "new app": its data stays
    /// in the old `~/.var/app/<id>`, and nothing moves it.
    #[test]
    fn app_id_change_of_one_package_is_one_record() {
        let mut o = entry("foo-1.2", json!({"context": {"shared": ["ipc"]}}), json!({}));
        o["appId"] = json!("org.example.Foo");
        o["pname"] = json!("foo");
        let mut n = entry("foo-1.3", json!({"context": {"shared": ["ipc", "network"]}}), json!({}));
        n["appId"] = json!("org.flatnix.foo");
        n["pname"] = json!("foo");
        n["source"] = json!("nix");
        let old = manifest(json!({"org.example.Foo": o, "org.b.B": entry("b-1", json!({}), json!({}))}));
        let new = manifest(json!({"org.flatnix.foo": n, "org.b.B": entry("b-1", json!({}), json!({}))}));
        let d = diff(&old, &new);
        assert_eq!(d.len(), 1, "{:?}", d);
        assert_eq!(d[0].kind, Kind::Changed);
        assert_eq!(d[0].key, "org.flatnix.foo");
        assert_eq!(d[0].renamed_from.as_deref(), Some("org.example.Foo"));
        assert!(d[0].id_changed);
        assert!(d[0].widened(), "{:?}", d[0]);
        let text = format(&d);
        assert!(text.contains("app ID changed from org.example.Foo"), "{}", text);
        assert!(text.contains("~/.var/app/org.example.Foo"), "{}", text);
        assert!(text.contains("~/.var/app/org.flatnix.foo"), "{}", text);
        assert!(text.contains("appId = \"org.example.Foo\""), "{}", text);
        assert!(
            text.contains("flatnix-migrate --from-app-id org.example.Foo org.flatnix.foo"),
            "{}",
            text
        );
        assert!(text.contains("0 new, 0 removed"), "{}", text);
        let j = to_json(&d);
        assert_eq!(j[0]["renamedFrom"], "org.example.Foo");
        assert_eq!(j[0]["idChanged"], true);
        // an unchanged sandbox under the new ID is still listed
        let mut n2 = new.clone();
        n2["apps"]["org.flatnix.foo"]["permissions"] = json!({"context": {"shared": ["ipc"]}});
        let d = diff(&old, &n2);
        assert_eq!(d.len(), 1, "{:?}", d);
        assert!(d[0].id_changed && !d[0].widened(), "{:?}", d[0]);
        // the package name without a pname field (older manifests)
        let mut o2 = old.clone();
        o2["apps"]["org.example.Foo"].as_object_mut().unwrap().remove("pname");
        assert!(diff(&o2, &new)[0].id_changed);
    }

    /// Only a one-to-one match pairs: two removed or two new entries of one
    /// package (a launcher group, an ID shared by two packages) stay
    /// "removed" and "new app"; so do entries of different packages, and a
    /// Flathub rename is still that, not an ID change.
    #[test]
    fn app_id_change_needs_a_one_to_one_match() {
        let e = |id: &str, pkg: &str| {
            let mut v = entry(pkg, json!({}), json!({}));
            v["appId"] = json!(id);
            v
        };
        let kinds = |d: &[AppDiff]| {
            let mut k: Vec<(String, Kind, bool)> = d.iter().map(|x| (x.key.clone(), x.kind, x.id_changed)).collect();
            k.sort_by(|a, b| a.0.cmp(&b.0));
            k
        };
        // different packages
        let old = manifest(json!({"org.a.A": e("org.a.A", "a-1")}));
        let new = manifest(json!({"org.b.B": e("org.b.B", "b-1")}));
        assert_eq!(
            kinds(&diff(&old, &new)),
            vec![
                ("org.a.A".into(), Kind::Removed, false),
                ("org.b.B".into(), Kind::Added, false)
            ]
        );
        // two new entries of the package
        let new = manifest(json!({"org.x.One": e("org.x.One", "a-2"), "org.x.Two": e("org.x.Two", "a-2")}));
        assert!(diff(&old, &new)
            .iter()
            .all(|d| !d.id_changed && d.kind != Kind::Changed));
        // two removed entries of the package
        let old2 = manifest(json!({"org.a.A": e("org.a.A", "a-1"), "org.a.B": e("org.a.B", "a-1")}));
        let new2 = manifest(json!({"org.x.One": e("org.x.One", "a-2")}));
        assert!(diff(&old2, &new2)
            .iter()
            .all(|d| !d.id_changed && d.kind != Kind::Changed));
        // a Flathub rename stays one
        let mut r = e("org.new.N", "a-2");
        r["eolRebasedFrom"] = json!("org.a.A");
        let d = diff(&old, &manifest(json!({"org.new.N": r})));
        assert_eq!(d.len(), 1);
        assert!(!d[0].id_changed && d[0].renamed_from.as_deref() == Some("org.a.A"));
        assert!(!format(&d).contains("flatnix-migrate"), "{}", format(&d));
        // a package that now runs unsandboxed is not hidden behind a pairing
        let mut un = manifest(json!({"org.x.One": e("org.x.One", "a-2")}));
        un["unsandboxed"] = json!(["a"]);
        assert!(diff(&old, &un).iter().any(|d| d.kind == Kind::Unsandboxed));
    }

    #[test]
    fn option_order_and_defaults() {
        let mut out = Vec::new();
        diff_options(Some(&json!({})), Some(&json!({"spawn": "all"})), &mut out);
        diff_options(
            Some(&json!({"readOnlyRoot": true})),
            Some(&json!({"readOnlyRoot": false})),
            &mut out,
        );
        diff_options(
            Some(&json!({"landlock": "off"})),
            Some(&json!({"landlock": "require"})),
            &mut out,
        );
        diff_options(
            Some(&json!({"systemdScope": true})),
            Some(&json!({"systemdScope": false})),
            &mut out,
        );
        diff_options(Some(&json!({})), Some(&json!({"userNamespaces": true})), &mut out);
        diff_options(
            Some(&json!({"documentPortal": true})),
            Some(&json!({"documentPortal": false})),
            &mut out,
        );
        // hardening.ioUring: allow (absent) -> deny narrows, back widens
        diff_options(Some(&json!({})), Some(&json!({"ioUring": "deny"})), &mut out);
        diff_options(Some(&json!({"ioUring": "deny"})), Some(&json!({})), &mut out);
        let dirs: Vec<Dir> = out.iter().map(|c| c.dir).collect();
        assert_eq!(
            dirs,
            vec![
                Dir::Widen,
                Dir::Widen,
                Dir::Narrow,
                Dir::Other,
                Dir::Widen,
                Dir::Narrow,
                Dir::Narrow,
                Dir::Widen
            ]
        );
    }

    #[test]
    fn cli_settings_widen_and_narrow() {
        let base = json!({
            "name": "tool", "home": {"perProject": false},
            "project": {"mode": "cwd", "rootMarkers": [], "readOnly": [".git/hooks"]},
            "sessionBus": false, "nixStore": "closure", "nixDaemon": false,
            "userNamespaces": false, "inheritPath": false, "shell": "/bin/sh", "binds": []
        });
        let wide = |e: &mut Value| {
            e["nixStore"] = json!("all");
            e["nixDaemon"] = json!(true);
            e["binds"] = json!([{"src": "~/.ssh", "mode": "ro"}]);
        };
        let mut w = base.clone();
        wide(&mut w);
        let old = json!({"permissions": {}, "options": {}, "cli": base});
        let new = json!({"permissions": {}, "options": {}, "cli": w});
        let c = diff_entry(&old, &new);
        assert_eq!(c.len(), 3, "{:?}", c);
        assert!(c.iter().all(|x| x.dir == Dir::Widen), "{:?}", c);
        assert!(c.iter().any(|x| x.text == "~ cli nixDaemon: false -> true"), "{:?}", c);
        // the other way round narrows; a read-only project path added narrows
        let mut n = base.clone();
        n["project"]["readOnly"] = json!([".git/hooks", ".envrc"]);
        let c = diff_entry(&new, &json!({"permissions": {}, "options": {}, "cli": n}));
        assert!(c.iter().all(|x| x.dir == Dir::Narrow), "{:?}", c);
        // neither: the shell
        let mut s = base.clone();
        s["shell"] = json!("/bin/bash");
        let c = diff_entry(&old, &json!({"permissions": {}, "options": {}, "cli": s}));
        assert!(c.iter().all(|x| x.dir == Dir::Other) && !c.is_empty(), "{:?}", c);
        // the daemon's trust: the untrusted proxy is narrower than the
        // socket with the user's own trust
        let mut u = w.clone();
        u["nixDaemonTrust"] = json!("untrusted");
        u["nixDaemonProxy"] = json!("/nix/store/0123456789abcdfghijklmnpqrsvwxyz-nix/bin/nix"); // pragma: allowlist secret
        let un = json!({"permissions": {}, "options": {}, "cli": u});
        let c = diff_entry(&new, &un);
        assert_eq!(c.len(), 2, "{:?}", c);
        assert!(c.iter().all(|x| x.dir == Dir::Narrow), "{:?}", c);
        let mut i = w.clone();
        i["nixDaemonTrust"] = json!("inherit");
        let c = diff_entry(&un, &json!({"permissions": {}, "options": {}, "cli": i}));
        assert!(c.iter().all(|x| x.dir == Dir::Widen) && c.len() == 2, "{:?}", c);
    }

    /// A cli setting whose old and new values mean the same (an absent
    /// switch and its default, a `null` proxy and none) moves the sandbox
    /// neither way; it was reported as narrowed in both directions (found
    /// by fuzzing launcher/fuzz, target permdiff).
    #[test]
    fn cli_settings_of_equal_rank_are_other() {
        for (k, a, b) in [
            ("sessionBus", None, Some(json!(false))),
            ("nixStore", None, Some(json!("closure"))),
            ("nixDaemonTrust", Some(json!("inherit")), None),
            ("nixDaemonProxy", None, Some(Value::Null)),
        ] {
            let cli = |v: &Option<Value>| {
                let mut c = json!({"name": "tool"});
                if let Some(v) = v {
                    c[k] = v.clone();
                }
                json!({"permissions": {}, "options": {}, "cli": c})
            };
            for (old, new) in [(cli(&a), cli(&b)), (cli(&b), cli(&a))] {
                let c = diff_entry(&old, &new);
                assert_eq!(c.len(), 1, "{}: {:?}", k, c);
                assert_eq!(c[0].dir, Dir::Other, "{}: {:?}", k, c);
            }
        }
    }

    #[test]
    fn usb_hidden_devices_narrow() {
        let mut out = Vec::new();
        diff_permissions(
            Some(&json!({"usb": {"enumerable-devices": ["all"]}})),
            Some(&json!({"usb": {"enumerable-devices": ["all"], "hidden-devices": ["vnd:1234"]}})),
            &mut out,
        );
        assert_eq!(out.len(), 1, "{:?}", out);
        assert_eq!(out[0].dir, Dir::Narrow);
    }

    #[test]
    fn flathub_section_applies_arch_overrides() {
        let e = json!({
            "context": {"shared": ["network"]},
            "sessionBus": {"org.x": "talk"},
            "environment": {"A": "1"},
            "archOverrides": {"aarch64": {"context": {"shared": []}, "sessionBus": null}}
        });
        assert_eq!(
            flathub_permissions(&e, "x86_64"),
            json!({"context": {"shared": ["network"]}, "sessionBus": {"org.x": "talk"}})
        );
        assert_eq!(flathub_permissions(&e, "aarch64"), json!({"context": {"shared": []}}));
    }

    #[test]
    fn source_provenance_is_never_a_widening() {
        let perms = json!({"context": {"shared": ["network"]}});
        let plain = entry("a-1", perms.clone(), json!({}));
        let mut binary = plain.clone();
        binary["sourceProvenance"] = json!(["binaryNativeCode"]);
        // a baseline written before the field existed compares cleanly
        assert!(diff_entry(&plain, &binary).is_empty());
        assert!(diff(
            &manifest(json!({"x": plain.clone()})),
            &manifest(json!({"x": binary.clone()}))
        )
        .is_empty());
        // a recorded change is shown, as an other change, not a widening
        let mut source = plain.clone();
        source["sourceProvenance"] = json!(["fromSource"]);
        let c = diff_entry(&source, &binary);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].dir, Dir::Other);
        assert_eq!(c[0].text, "~ sourceProvenance: fromSource -> binaryNativeCode");
        let d = diff(&manifest(json!({"x": source})), &manifest(json!({"x": binary})));
        assert_eq!(d.len(), 1);
        assert!(!d[0].widened() && !d[0].narrowed());
    }

    #[test]
    fn source_provenance_never_shows_package_text() {
        // meta.sourceProvenance is the package's text: only the
        // lib.sourceTypes short names are ever shown, from a profile or an
        // older or hand-made manifest alike
        let evil = json!([
            "binaryNativeCode",
            "x\n    + filesystems: host",
            "\u{1b}[2J\rfromSource",
            3
        ]);
        let prof = json!({
            "appId": "org.a.A",
            "match": {"source": "flathub", "package": {"name": "a-1"}, "sourceProvenance": evil},
            "permissions": {}, "options": {}
        });
        let (_, e) = manifest_entry(&prof, None).unwrap();
        assert_eq!(e["sourceProvenance"], json!(["binaryNativeCode", "", "", ""]));
        let plain = entry("a-1", json!({}), json!({}));
        let mut old = plain.clone();
        old["sourceProvenance"] = json!(["fromSource"]);
        let mut new = plain.clone();
        new["sourceProvenance"] = evil;
        let c = diff_entry(&old, &new);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].dir, Dir::Other);
        assert_eq!(c[0].text, "~ sourceProvenance: fromSource -> binaryNativeCode (other)");
        assert!(!c[0].text.contains('\n') && !c[0].text.contains('\u{1b}') && !c[0].text.contains('\r'));
        // a package that drops the attribute: shown, as an other change
        let c = diff_entry(&old, &plain);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].text, "~ sourceProvenance: fromSource -> (unset)");
        assert_eq!(c[0].dir, Dir::Other);
    }

    #[test]
    fn manifest_from_profiles() {
        let d = std::env::temp_dir().join(format!("flatnix-permdiff-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let root = d.join("wrapper");
        std::fs::create_dir_all(root.join("share/flatnix")).unwrap();
        let h = "a".repeat(32);
        let prof = json!({
            "appId": "org.a.A",
            "match": {"source": "flathub", "method": "metainfo", "layers": ["flathub:org.a.A"],
                      "dbGenerated": "2026-12-14T07:41:51Z", "package": {"name": "a-1", "pname": "a"},
                      "sourceProvenance": ["binaryNativeCode"]},
            "permissions": {"context": {"shared": ["network"]},
                            "environment": {"GST": format!("/nix/store/{}-gst/lib", h)}},
            "options": {"x11": "wayland-preferred"},
            "storeClosure": "/nix/store/whatever"
        });
        std::fs::write(root.join("share/flatnix/org.a.A.profile.json"), prof.to_string()).unwrap();
        std::fs::write(root.join("share/flatnix/org.a.A.closure"), "").unwrap();
        let db = json!({"org.a.A": {"context": {"shared": ["network"]}, "sessionBus": {}}});
        let r = root.to_str().unwrap().to_string();
        // the same root twice: one entry
        let m = build_manifest(
            &[r.clone(), r],
            Some((&db, "x86_64")),
            Some("2026-12-14T07:41:51Z"),
            None,
        )
        .unwrap();
        let a = &m["apps"]["org.a.A"];
        assert_eq!(m["apps"].as_object().unwrap().len(), 1);
        assert_eq!(a["package"], "a-1");
        assert_eq!(a["sourceProvenance"], json!(["binaryNativeCode"]));
        assert_eq!(a["permissions"]["environment"]["GST"], "/nix/store/<path>/lib");
        assert_eq!(
            a["flathub"],
            json!({"context": {"shared": ["network"]}, "sessionBus": {}})
        );
        assert!(a.get("storeClosure").is_none());
        assert_eq!(a["pname"], "a");
        // installed packages without a profile: unsandboxed
        let pass = d.join("passthrough");
        std::fs::create_dir_all(pass.join("bin")).unwrap();
        let inst = d.join("installed");
        std::fs::write(
            &inst,
            format!("a\t{}\nfirefox\t{}\ncoreutils\n\n", root.display(), pass.display()),
        )
        .unwrap();
        let m2 = build_manifest(
            &[root.to_str().unwrap().to_string()],
            None,
            None,
            Some(&inst.to_string_lossy()),
        )
        .unwrap();
        assert_eq!(m2["unsandboxed"], json!(["coreutils", "firefox"]));
        assert!(m.get("unsandboxed").is_none());
        // load: file and generation directory forms
        let gen = d.join("gen");
        std::fs::create_dir_all(gen.join("etc/flatnix")).unwrap();
        std::fs::write(gen.join(SYSTEM_MANIFEST), m.to_string()).unwrap();
        let (_, l) = load(gen.to_str().unwrap()).unwrap().unwrap();
        assert_eq!(l, m);
        assert!(load(d.to_str().unwrap()).unwrap().is_none());
        assert!(load(root.join("share/flatnix/org.a.A.profile.json").to_str().unwrap()).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Launcher entries that take an app's identity ship their own profiles
    /// (`<appId>@<desktop ID>.profile.json`): the same sandbox counts once,
    /// a different one is kept apart, never merged into the app's.
    #[test]
    fn build_manifest_launcher_profiles() {
        let d = std::env::temp_dir().join(format!("flatnix-permdiff-launch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let prof = |shared: &str| {
            json!({
                "appId": "org.a.A",
                "match": {"source": "strict", "method": "metainfo", "package": {"name": "a-1"}},
                "permissions": {"context": {"shared": [shared]}},
                "options": {},
                "storeClosure": "/nix/store/whatever"
            })
        };
        let mut roots = vec![];
        for (dir, file, shared) in [
            ("0-l3", "org.a.A@three", "network"),
            ("app", "org.a.A", "ipc"),
            ("l1", "org.a.A@one", "ipc"),
            ("l2", "org.a.A@two", "ipc"),
        ] {
            let r = d.join(dir);
            std::fs::create_dir_all(r.join("share/flatnix")).unwrap();
            std::fs::write(
                r.join(format!("share/flatnix/{}.profile.json", file)),
                prof(shared).to_string(),
            )
            .unwrap();
            roots.push(r.to_str().unwrap().to_string());
        }
        let m = build_manifest(&roots, None, None, None).unwrap();
        let apps = m["apps"].as_object().unwrap();
        assert_eq!(apps.len(), 2, "{:?}", apps.keys());
        assert_eq!(apps["org.a.A"]["permissions"]["context"]["shared"], json!(["ipc"]));
        assert_eq!(
            apps["org.a.A (a-1)"]["permissions"]["context"]["shared"],
            json!(["network"])
        );
        assert!(has_profile(&roots[0]));
        let _ = std::fs::remove_dir_all(&d);
    }
}
