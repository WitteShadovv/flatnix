// SPDX-License-Identifier: GPL-3.0-or-later
//
//! Inspecting installed flatnix apps: the `flatnix` command (`flatnix list`,
//! `flatnix info`, `flatnix report`, `flatnix check`; bin/flatnix.rs) and
//! the flatpak shim's answers to `flatpak list`, `flatpak info` and
//! `flatpak ps` for flatnix apps (bin/flatpak-shim.rs) share this code. Apps are found through the app
//! indexes (shim.rs `indexed_apps`, `lookup_in`), under the same rules as
//! the shim's `flatpak run`; permissions come from run/info.rs, the code
//! behind `flatnix-run --show-permissions` and `--file-access`.

use std::collections::BTreeSet;
use std::ffi::OsString;

use serde::Deserialize;
use serde_json::Value;

use crate::context;
use crate::deferred;
use crate::gshell;
use crate::keyfile::KeyFile;
use crate::profile::Profile;
use crate::run;
use crate::shim::{self, Lookup};
use crate::util::{self, Error};

/// What the `installation` column and `Installation:` line say.
pub const INSTALLATION: &str = "flatnix";

// ---------------------------------------------------------------------------
// the `flatnix` command's configuration

/// The `flatnix` command's configuration (a store file; the modules build
/// it with modules/app-index.nix `command`). Without one, the system's
/// paths below are used.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct CommandConfig {
    pub schema_version: u32,
    /// App indexes, in order (as the shim's `indexes`).
    pub indexes: Vec<String>,
    /// Lists of the apps that a launcher sandboxes at their first start, and
    /// nix-instantiate (as the shim's `deferred` and `nixInstantiate`).
    #[serde(default)]
    pub deferred: Vec<String>,
    #[serde(default)]
    pub nix_instantiate: String,
    #[serde(default = "default_store")]
    pub store_dir: String,
    /// Directories with a `report.txt` and `report.json` (links into the
    /// store), in order; every one that exists is shown.
    #[serde(default)]
    pub report_dirs: Vec<String>,
    /// vulnix for `flatnix cves` (cves.rs), an absolute path; `None` (the
    /// default): the command is not enabled
    /// (`security.flatnix.cves.enable`).
    #[serde(default)]
    pub vulnix: Option<String>,
    /// The file `flatnix run` evaluates (security.flatnix.imperativeRun,
    /// imperative.rs); absent: `flatnix run` is off.
    #[serde(default)]
    pub imperative_run: Option<String>,
}

fn default_store() -> String {
    "/nix/store".into()
}

impl Default for CommandConfig {
    fn default() -> Self {
        CommandConfig {
            schema_version: 1,
            indexes: vec!["/etc/flatnix/apps.json".into()],
            deferred: vec!["/etc/flatnix/deferred-apps.json".into()],
            nix_instantiate: "/run/current-system/sw/bin/nix-instantiate".into(),
            store_dir: default_store(),
            report_dirs: vec!["/etc/flatnix".into()],
            vulnix: None,
            imperative_run: None,
        }
    }
}

impl CommandConfig {
    pub fn load(path: &str) -> Result<CommandConfig, String> {
        let data = std::fs::read_to_string(path).map_err(|e| format!("cannot read {}: {}", path, e))?;
        let c: CommandConfig =
            serde_json::from_str(&data).map_err(|e| format!("{}: invalid configuration: {}", path, e))?;
        if c.schema_version != 1 {
            return Err(format!("{}: unsupported schemaVersion {}", path, c.schema_version));
        }
        if !c.store_dir.starts_with('/') || c.store_dir.len() < 2 {
            return Err(format!("{}: storeDir must be absolute", path));
        }
        if c.indexes.iter().chain(&c.report_dirs).any(|i| !i.starts_with('/')) {
            return Err(format!("{}: indexes and reportDirs must be absolute", path));
        }
        if c.vulnix.as_deref().is_some_and(|v| !v.starts_with('/')) {
            return Err(format!("{}: vulnix must be absolute", path));
        }
        if c.imperative_run.as_ref().is_some_and(|p| !p.starts_with('/')) {
            return Err(format!("{}: imperativeRun must be absolute", path));
        }
        c.deferred().check().map_err(|e| format!("{}: {}", path, e))?;
        Ok(c)
    }

    /// Where the apps that a launcher sandboxes at their first start are.
    pub fn deferred(&self) -> deferred::Source<'_> {
        deferred::Source {
            lists: &self.deferred,
            store_dir: &self.store_dir,
            nix_instantiate: &self.nix_instantiate,
        }
    }
}

// ---------------------------------------------------------------------------
// list

/// The columns of `flatpak list` that have a flatnix meaning, plus
/// `profile`.
pub const LIST_COLUMNS: &[&str] = &[
    "name",
    "application",
    "version",
    "branch",
    "arch",
    "runtime",
    "ref",
    "installation",
    "profile",
];

/// The default columns, as `flatpak list`'s.
const LIST_DEFAULT: &[&str] = &["name", "application", "version", "branch", "installation"];

/// Parse the options of `list` (`flatpak list`'s; `program` names the
/// command in messages). The columns to print; empty when nothing is
/// listed (`--runtime` alone: flatnix installs no runtimes).
pub fn parse_list(program: &str, args: &[OsString]) -> Result<Vec<String>, String> {
    let mut cols: Option<Vec<String>> = None;
    let mut apps = false;
    let mut runtimes = false;
    let mut i = 0;
    while i < args.len() {
        let a = args[i]
            .to_str()
            .ok_or_else(|| format!("{} list: argument {:?} is not valid UTF-8", program, args[i]))?;
        let spec = match a {
            "--app" => {
                apps = true;
                None
            }
            "--runtime" => {
                runtimes = true;
                None
            }
            "-a" | "--all" | "-d" | "--show-details" | "--user" | "-u" | "--system" | "--app-runtime" => None,
            "--columns" => {
                i += 1;
                Some(
                    args.get(i)
                        .and_then(|s| s.to_str())
                        .ok_or_else(|| format!("{} list: --columns needs a value", program))?,
                )
            }
            "--installation" | "--arch" => {
                return Err(format!("{} list: {} needs a value ({}=VALUE)", program, a, a));
            }
            _ if is_verbose(a) => None,
            _ if a.starts_with("--installation=") || a.starts_with("--app-runtime=") => None,
            _ if a.starts_with("--arch=") => None,
            _ => match a.strip_prefix("--columns=") {
                Some(s) => Some(s),
                None => return Err(format!("{} list: unsupported argument {}", program, a)),
            },
        };
        if let Some(s) = spec {
            let c: Vec<String> = s.split(',').filter(|c| !c.is_empty()).map(str::to_string).collect();
            if let Some(bad) = c.iter().find(|c| !LIST_COLUMNS.contains(&c.as_str())) {
                return Err(format!(
                    "{} list: unknown column {} (known: {})",
                    program,
                    bad,
                    LIST_COLUMNS.join(",")
                ));
            }
            cols = Some(c);
        }
        i += 1;
    }
    if runtimes && !apps {
        return Ok(vec![]);
    }
    Ok(cols.unwrap_or_else(|| LIST_DEFAULT.iter().map(|c| c.to_string()).collect()))
}

fn is_verbose(a: &str) -> bool {
    a == "--verbose"
        || a == "--ostree-verbose"
        || (a.len() >= 2 && a.starts_with('-') && a[1..].bytes().all(|c| c == b'v'))
}

/// The value of `col` for the app `app_id` with the (checked) profile at
/// `path`.
fn column(col: &str, app_id: &str, path: &str, p: &Profile) -> String {
    let fi = &p.flatpak_info;
    match col {
        "name" => p
            .match_
            .package
            .pname
            .clone()
            .unwrap_or_else(|| p.match_.package.name.clone()),
        "application" => app_id.to_string(),
        "version" => p.match_.package.version.clone().unwrap_or_default(),
        "branch" => fi.branch.clone(),
        "arch" => fi.arch.clone(),
        "runtime" => runtime_ref(p),
        "ref" => app_ref(app_id, p),
        "installation" => INSTALLATION.into(),
        _ => path.to_string(),
    }
}

/// `app/<id>/<arch>/<branch>`
fn app_ref(app_id: &str, p: &Profile) -> String {
    format!("app/{}/{}/{}", app_id, p.flatpak_info.arch, p.flatpak_info.branch)
}

/// The runtime as `flatpak info` shows it: `<id>/<arch>/<branch>`.
fn runtime_ref(p: &Profile) -> String {
    let r = &p.flatpak_info.runtime;
    r.strip_prefix("runtime/").unwrap_or(r).to_string()
}

/// The value of `col` for an app without a sandbox (yet). `-`: known only
/// from the sandbox.
fn waiting_column(col: &str, w: &deferred::Waiting) -> String {
    match col {
        "name" => &w.label,
        "application" => w.app_id.as_deref().unwrap_or("-"),
        "version" => w.version().unwrap_or("-"),
        "installation" => w.state(),
        _ => "-",
    }
    .to_string()
}

/// Every app that `user` has in the indexes, or in `deferred` with a
/// sandbox, in app ID order: the ID, its profile's path and the profile, as
/// the shim checks it. The others are named through `warn`, which adds what
/// they are left out of. An installed app comes before one of `deferred`.
pub fn sandboxed_apps(
    indexes: &[String],
    store_dir: &str,
    user: Option<&str>,
    deferred: &deferred::Apps,
    warn: &mut dyn FnMut(String),
    left_out: &dyn Fn(String) -> String,
) -> Vec<(String, String, Box<Profile>)> {
    let installed = shim::indexed_apps(indexes, store_dir, user, warn);
    let ids: BTreeSet<&String> = installed.keys().chain(deferred.ready.keys()).collect();
    let mut apps = vec![];
    for id in ids {
        let found = match installed.get(id) {
            Some(Some(p)) => shim::check_profile(store_dir, id, p),
            Some(None) => Lookup::Refused(format!(
                "{} has more than one sandbox in the app index (launcher entries whose sandboxes differ)",
                id
            )),
            None => deferred.lookup(store_dir, id),
        };
        match found {
            Lookup::Found(path, p) => apps.push((id.clone(), path, p)),
            Lookup::Refused(e) => warn(left_out(e)),
            Lookup::NotFlatnix => {}
        }
    }
    apps
}

/// The rows of `list` with columns `cols`: `sandboxed_apps`, then the apps
/// of `deferred` without a sandbox (`waiting_column`) that are not installed
/// as well. With `header`, the column names first (as flatpak's on a
/// terminal).
pub fn list(
    indexes: &[String],
    store_dir: &str,
    user: Option<&str>,
    deferred: &deferred::Apps,
    cols: &[String],
    header: bool,
    warn: &mut dyn FnMut(String),
) -> String {
    let mut out = String::new();
    if cols.is_empty() {
        return out;
    }
    let mut row = |value: &dyn Fn(&str) -> String| {
        let values: Vec<String> = cols.iter().map(|c| value(c)).collect();
        out.push_str(&values.join("\t"));
        out.push('\n');
    };
    if header {
        row(&|c| c.to_string());
    }
    let apps = sandboxed_apps(indexes, store_dir, user, deferred, warn, &|e| {
        format!("{}. Not listed", e)
    });
    for (id, path, p) in &apps {
        row(&|c| column(c, id, path, p));
    }
    for w in &deferred.waiting {
        let installed = apps.iter().any(|(id, _, p)| match &w.app_id {
            Some(expected) => expected == id,
            None => w.pname.is_some() && w.pname == p.match_.package.pname,
        });
        if !installed {
            row(&|c| waiting_column(c, w));
        }
    }
    out
}

// ---------------------------------------------------------------------------
// info

/// What `info` asks for.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct InfoRequest {
    pub app_id: String,
    pub show_ref: bool,
    pub show_location: bool,
    pub show_runtime: bool,
    pub show_permissions: bool,
    pub file_access: Option<String>,
    /// `--arch=` given: must be the app's.
    pub arch: Option<String>,
}

impl InfoRequest {
    fn shows_parts(&self) -> bool {
        self.show_ref || self.show_location || self.show_runtime || self.show_permissions || self.file_access.is_some()
    }
}

/// The options of `flatpak info` that take a value as the next argument.
fn info_value_option(a: &str) -> bool {
    matches!(a, "--arch" | "--installation" | "--file-access")
}

/// The app id an `info` argv names (the first argument that is not an
/// option or an option's value), if it is a valid app id.
pub fn info_app_id(args: &[OsString]) -> Option<String> {
    let mut i = 0;
    while i < args.len() {
        let a = args[i].to_str()?;
        if a == "--" {
            i += 1;
            break;
        }
        if !a.starts_with('-') {
            break;
        }
        if info_value_option(a) {
            i += 1;
        }
        i += 1;
    }
    let id = args.get(i)?.to_str()?;
    context::is_valid_app_id(id).then(|| id.to_string())
}

/// Parse the options of `flatpak info` for a flatnix app (`program` names
/// the command in messages). Options with no flatnix meaning are refused
/// rather than ignored.
pub fn parse_info(program: &str, args: &[OsString]) -> Result<InfoRequest, String> {
    parse_info_as(program, args, false)
}

/// `parse_info` for `flatnix info`, which also takes a package or program
/// name (`is_app_name`) where `flatpak info` takes only an app ID; the
/// caller resolves it (`resolve`).
pub fn parse_info_named(program: &str, args: &[OsString]) -> Result<InfoRequest, String> {
    parse_info_as(program, args, true)
}

fn parse_info_as(program: &str, args: &[OsString], names: bool) -> Result<InfoRequest, String> {
    let mut r = InfoRequest::default();
    let mut positional: Vec<String> = vec![];
    let mut i = 0;
    let mut options_done = false;
    while i < args.len() {
        let a = args[i]
            .to_str()
            .ok_or_else(|| format!("{} info: argument {:?} is not valid UTF-8", program, args[i]))?;
        i += 1;
        if options_done || !a.starts_with('-') || a == "-" {
            positional.push(a.to_string());
            continue;
        }
        if a == "--" {
            options_done = true;
            continue;
        }
        let (name, inline) = match a.split_once('=') {
            Some((n, v)) if a.starts_with("--") => (n, Some(v.to_string())),
            _ => (a, None),
        };
        let mut value = || -> Result<String, String> {
            if let Some(v) = &inline {
                return Ok(v.clone());
            }
            let v = args
                .get(i)
                .and_then(|s| s.to_str())
                .ok_or_else(|| format!("{} info: {} needs a value", program, name))?;
            i += 1;
            Ok(v.to_string())
        };
        match name {
            "--show-ref" => r.show_ref = true,
            "--show-location" => r.show_location = true,
            "--show-runtime" => r.show_runtime = true,
            "--show-permissions" => r.show_permissions = true,
            "--file-access" => r.file_access = Some(value()?),
            "--arch" => r.arch = Some(value()?),
            "--installation" => {
                value()?;
            }
            "--user" | "--system" | "--verbose" | "--ostree-verbose" => {}
            _ if !a.starts_with("--") && a.len() > 1 => {
                // short options, possibly grouped (`-rM`)
                for c in a[1..].chars() {
                    match c {
                        'r' => r.show_ref = true,
                        'l' => r.show_location = true,
                        'M' => r.show_permissions = true,
                        'u' | 'v' => {}
                        _ => {
                            return Err(format!(
                                "{} info: option -{} is not supported for flatnix apps (supported: \
                                 -r/--show-ref, -l/--show-location, --show-runtime, -M/--show-permissions, \
                                 --file-access=PATH)",
                                program, c
                            ))
                        }
                    }
                }
            }
            _ => {
                return Err(format!(
                    "{} info: option {} is not supported for flatnix apps (supported: -r/--show-ref, \
                     -l/--show-location, --show-runtime, -M/--show-permissions, --file-access=PATH)",
                    program, name
                ))
            }
        }
    }
    match positional.as_slice() {
        // `<app> [<branch>]`: flatnix has one build of an app, which the
        // branch cannot select
        [id] | [id, _] => {
            if names && !is_app_name(id) {
                return Err(format!(
                    "{} info: {:?} is not an app ID, package or program name",
                    program, id
                ));
            }
            if !names && !context::is_valid_app_id(id) {
                return Err(format!("{} info: {:?} is not an app ID", program, id));
            }
            r.app_id = id.clone();
        }
        _ => {
            return Err(format!(
                "{} info: expected one app ID (and optionally a branch)",
                program
            ))
        }
    }
    Ok(r)
}

// ---------------------------------------------------------------------------
// app names

/// Whether `s` can name an app on the `flatnix` command line: an app ID, or
/// a package or program name (letters, digits and `._+-`, not starting
/// with `-` or `.`).
pub fn is_app_name(s: &str) -> bool {
    context::is_valid_app_id(s)
        || (!s.is_empty()
            && s.len() <= 255
            && !s.starts_with(['-', '.'])
            && s.bytes().all(|c| c.is_ascii_alphanumeric() || b"._+-".contains(&c)))
}

/// The names an app can be given by besides its app ID: its package's
/// name and pname and the programs it runs (`bin/` names; the hidden
/// `.<name>-wrapped` programs left out), as flatnix-migrate takes them.
pub fn app_names(p: &Profile) -> Vec<String> {
    let pkg = &p.match_.package;
    let mut v: Vec<String> = [Some(pkg.name.clone()), pkg.pname.clone()]
        .into_iter()
        .flatten()
        .chain(p.command.binaries.keys().filter(|b| !b.starts_with('.')).cloned())
        .filter(|n| !n.is_empty())
        .collect();
    v.sort();
    v.dedup();
    v
}

/// Every installed app (as `list` finds them) with its names (`app_names`;
/// none when its profile cannot be checked).
pub fn installed_names(
    indexes: &[String],
    store_dir: &str,
    user: Option<&str>,
    warn: &mut dyn FnMut(String),
) -> Vec<(String, Vec<String>)> {
    shim::indexed_apps(indexes, store_dir, user, warn)
        .into_iter()
        .map(|(id, p)| {
            let names = match p.map(|p| shim::check_profile(store_dir, &id, &p)) {
                Some(Lookup::Found(_, prof)) => app_names(&prof),
                _ => vec![],
            };
            (id, names)
        })
        .collect()
}

/// An app that `flatnix` was asked for.
#[derive(Debug)]
pub enum Found {
    /// Its profile's path and the profile.
    App(String, Box<Profile>),
    /// An app of `deferred` without a sandbox (yet).
    Waiting(deferred::Waiting),
}

/// The app of `deferred` that `name` is the app ID or a name of (`None`: no
/// app). A launcher next to the sandbox of the same package is no second app.
pub fn find_deferred(name: &str, deferred: &deferred::Apps, store_dir: &str) -> Result<Option<Found>, Error> {
    let load = |id: &str| match deferred.lookup(store_dir, id) {
        Lookup::Found(path, p) => Ok(Some(Found::App(path, p))),
        Lookup::Refused(e) => Err(Error::usage(e)),
        Lookup::NotFlatnix => Ok(None),
    };
    if let Some(app) = load(name)? {
        return Ok(Some(app));
    }
    let mut ids = vec![];
    let mut pnames = vec![];
    for (id, r) in &deferred.ready {
        let Lookup::Found(_, p) = deferred.lookup(store_dir, id) else {
            continue;
        };
        if r.names.contains(name) || app_names(&p).iter().any(|n| n == name) {
            ids.push(id.as_str());
            pnames.extend(p.match_.package.pname.clone());
        }
    }
    let waiting: Vec<&deferred::Waiting> = deferred
        .waiting
        .iter()
        .filter(|w| {
            w.app_id.as_deref() == Some(name)
                || w.names.contains(name) && !w.pname.as_ref().is_some_and(|p| pnames.contains(p))
        })
        .collect();
    match (ids.as_slice(), waiting.as_slice()) {
        ([], []) => Ok(None),
        ([id], []) => load(id),
        ([], [w]) if matches!(w.missing, deferred::Missing::Conflict(_)) => Err(Error::usage(w.message())),
        ([], [w]) => Ok(Some(Found::Waiting((*w).clone()))),
        _ => Err(Error {
            code: 1,
            msg: format!(
                "{} is a name of more than one app ({}). Give the app ID or the package name",
                name,
                ids.into_iter()
                    .chain(waiting.iter().map(|w| w.app_id.as_deref().unwrap_or(&w.label)))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        }),
    }
}

/// What `info` prints for an app without a sandbox (yet): what evaluation
/// knows. The parts a request can ask for come from the sandbox.
pub fn info_waiting(r: &InfoRequest, w: &deferred::Waiting) -> Result<String, Error> {
    if r.shows_parts() || r.arch.is_some() {
        return Err(Error {
            code: 1,
            msg: w.message(),
        });
    }
    let expected = w.app_id.as_ref().map(|id| format!("{} (expected)", id));
    let lines = [
        ("ID", expected.as_deref()),
        ("Version", w.version()),
        ("Installation", Some(w.state())),
        ("Package", w.package.as_deref()),
        (
            "Permissions",
            (w.missing == deferred::Missing::NotStarted).then_some("known after the first start"),
        ),
    ];
    Ok(lines
        .iter()
        .filter_map(|(k, v)| Some(format!("{:>12}: {}\n", k, (*v)?)))
        .collect())
}

/// What a name on the command line stands for.
#[derive(Debug, PartialEq, Eq)]
pub enum Resolved {
    /// An installed app ID, or the one app the name is a name of.
    App(String),
    /// A name of more than one app: their IDs.
    Ambiguous(Vec<String>),
    /// No installed app has this ID or name; the closest app ID, if one is
    /// close.
    Unknown(Option<String>),
}

/// Resolve `name` among the installed `apps` (`installed_names`).
pub fn resolve(name: &str, apps: &[(String, Vec<String>)]) -> Resolved {
    if apps.iter().any(|(id, _)| id == name) {
        return Resolved::App(name.to_string());
    }
    let mut ids: Vec<String> = apps
        .iter()
        .filter(|(_, names)| names.iter().any(|n| n == name))
        .map(|(id, _)| id.clone())
        .collect();
    ids.dedup();
    match ids.len() {
        0 => Resolved::Unknown(suggest(name, apps)),
        1 => Resolved::App(ids.remove(0)),
        _ => Resolved::Ambiguous(ids),
    }
}

/// A name compared loosely: lower case, without `-` and `_`.
fn loose(s: &str) -> String {
    s.chars()
        .filter(|c| *c != '-' && *c != '_')
        .flat_map(char::to_lowercase)
        .collect()
}

fn edit_distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut cur = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            cur.push((prev[j] + usize::from(ca != cb)).min(prev[j + 1] + 1).min(cur[j] + 1));
        }
        prev = cur;
    }
    prev[b.len()]
}

/// The installed app ID closest to the unknown `name`: one whose ID, last
/// ID part or name equals it loosely (`loose`); else whose last ID part or
/// name contains it or is contained in it, the shorter at least half the
/// longer and three characters; else one a few edits away. None when
/// nothing is close, or when two apps are equally close.
pub fn suggest(name: &str, apps: &[(String, Vec<String>)]) -> Option<String> {
    let q = loose(name);
    if q.is_empty() {
        return None;
    }
    let mut best: Option<(usize, Vec<&str>)> = None;
    for (id, names) in apps {
        let last = id.rsplit('.').next().unwrap_or(id);
        let mut keys: Vec<(&str, bool)> = vec![(id.as_str(), false), (last, true)];
        keys.extend(names.iter().map(|n| (n.as_str(), true)));
        for (key, short) in keys {
            let k = loose(key);
            let (lo, hi) = if k.len() < q.len() { (&k, &q) } else { (&q, &k) };
            let score = if k == q {
                0
            } else if short && lo.len() >= 3 && lo.len() * 2 >= hi.len() && hi.contains(lo.as_str()) {
                1
            } else {
                let d = edit_distance(&q, &k);
                if d > (q.len() / 4).max(1) {
                    continue;
                }
                1 + d
            };
            match &mut best {
                Some((s, ids)) if score == *s => {
                    if !ids.contains(&id.as_str()) {
                        ids.push(id);
                    }
                }
                Some((s, _)) if score > *s => {}
                _ => best = Some((score, vec![id])),
            }
        }
    }
    match best {
        Some((_, ids)) if ids.len() == 1 => Some(ids[0].to_string()),
        _ => None,
    }
}

#[cfg(test)]
mod suggest_tests {
    use super::*;

    fn apps() -> Vec<(String, Vec<String>)> {
        vec![
            ("org.gnome.TextEditor".into(), vec!["gnome-text-editor".into()]),
            ("org.gnome.Calculator".into(), vec!["gnome-calculator".into()]),
            ("org.mozilla.firefox".into(), vec!["firefox".into()]),
        ]
    }

    #[test]
    fn close_names_get_their_app() {
        let s = |n: &str| suggest(n, &apps());
        assert_eq!(s("gnome-texteditor").as_deref(), Some("org.gnome.TextEditor"));
        assert_eq!(s("TextEditor").as_deref(), Some("org.gnome.TextEditor"));
        assert_eq!(s("org.gnome.TextEdit").as_deref(), Some("org.gnome.TextEditor"));
        assert_eq!(s("firefx").as_deref(), Some("org.mozilla.firefox"));
        assert_eq!(s("Firefox-bin").as_deref(), Some("org.mozilla.firefox"));
    }

    #[test]
    fn generic_input_gets_no_guess() {
        let s = |n: &str| suggest(n, &apps());
        for n in ["org", "com", "gnome", "zzzzqqq", "fi", "-"] {
            assert_eq!(s(n), None, "{}", n);
        }
    }
}

/// What `info` prints for the request `r` and the checked profile at
/// `path`: the requested parts in flatpak's order (ref, location, runtime,
/// permissions, file access), or without any, a summary. The
/// permissions and file access are run/info.rs's (what a launch would
/// apply).
pub fn info(r: &InfoRequest, path: &str, p: &Profile) -> Result<String, Error> {
    if let Some(a) = &r.arch {
        if *a != p.flatpak_info.arch {
            return Err(Error::usage(format!(
                "{} is built for {} only, not {}",
                p.app_id, p.flatpak_info.arch, a
            )));
        }
    }
    let location = p
        .match_
        .package
        .owner
        .clone()
        .or_else(|| p.match_.package.outputs.get("out").cloned())
        .unwrap_or_default();
    // [+] What a launch warns about, on stderr; run::info::info says it for
    // the permission parts
    if !(r.show_permissions || r.file_access.is_some()) {
        run::info::warn_as_launch_of(p);
    }
    let mut out = String::new();
    if !r.shows_parts() {
        let lines = [
            // not `r.app_id`: `flatnix info` takes a package name too
            ("ID", p.app_id.clone()),
            ("Ref", app_ref(&p.app_id, p)),
            ("Arch", p.flatpak_info.arch.clone()),
            ("Branch", p.flatpak_info.branch.clone()),
            ("Version", p.match_.package.version.clone().unwrap_or_default()),
            ("Installation", INSTALLATION.into()),
            ("Runtime", runtime_ref(p)),
            ("Package", p.match_.package.name.clone()),
            ("Location", location),
            ("Profile", path.to_string()),
            ("Permissions", format!("{} ({})", p.match_.source, p.match_.method)),
        ];
        for (k, v) in lines {
            if !v.is_empty() {
                out.push_str(&format!("{:>12}: {}\n", k, v));
            }
        }
        return Ok(out);
    }
    if r.show_ref {
        out.push_str(&app_ref(&p.app_id, p));
        out.push('\n');
    }
    if r.show_location {
        out.push_str(&location);
        out.push('\n');
    }
    if r.show_runtime {
        out.push_str(&runtime_ref(p));
        out.push('\n');
    }
    if r.show_permissions || r.file_access.is_some() {
        out.push_str(&run::info::info(path, r.show_permissions, r.file_access.as_deref())?);
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// report

/// How many installed packages `security.flatnix.onlyListedApps` leaves
/// alone, by the report.json files `reports` and the Home Manager users'
/// reports in them. `None`: the mode is off.
pub fn left_alone(reports: &[(String, String)]) -> Option<u64> {
    fn count(v: &Value) -> Option<u64> {
        let users = v["sections"].as_array().into_iter().flatten();
        v["onlyListedApps"]["leftAlone"]
            .as_u64()
            .into_iter()
            .chain(users.filter_map(|s| count(&s["report"])))
            .reduce(|a, b| a + b)
    }
    reports
        .iter()
        .filter_map(|(_, t)| count(&serde_json::from_str(t).ok()?))
        .reduce(|a, b| a + b)
}

/// The reports in `dirs` (`report.txt`, or `report.json` with `json`) that
/// exist and resolve into the store `store_dir`, as `(path, text)`. A file
/// that resolves elsewhere is skipped with a warning: the link is in a
/// directory the user (and apps with access to it) can write, and the
/// report is only ever a build output.
pub fn reports(dirs: &[String], store_dir: &str, json: bool, warn: &mut dyn FnMut(String)) -> Vec<(String, String)> {
    let name = if json { "report.json" } else { "report.txt" };
    let mut v = vec![];
    for d in dirs {
        let p = format!("{}/{}", d.trim_end_matches('/'), name);
        if util::lstat(&p).is_none() {
            continue;
        }
        let Some(real) = util::realpath(&p).filter(|r| shim::in_store_dir(store_dir, r) && util::is_regular(r)) else {
            warn(format!("{} is not a file in {}. Skipped", p, store_dir));
            continue;
        };
        match std::fs::read_to_string(&real) {
            Ok(t) => v.push((p, t)),
            Err(e) => warn(format!("cannot read {}: {}", p, e)),
        }
    }
    v
}

// ---------------------------------------------------------------------------
// check (docs/security-tradeoffs.md 5.5, 8.4)
//
// An unsandboxed copy of a sandboxed app or cli tool that comes first wins:
// a program earlier on PATH, a desktop entry or a session D-Bus service
// earlier in XDG_DATA_HOME and XDG_DATA_DIRS (~/.nix-profile and the
// per-user profiles come before the system profile on NixOS). Evaluation
// cannot see imperative installs, so `check` looks at what the user's
// session finds. A name counts as sandboxed when a copy of it starts
// through flatnix-run: a launch script `exec <flatnix-run> --profile P --
// ...` (lib/mkprofile wrap.py LAUNCH_SCRIPT_RE), or an `Exec` that runs
// flatnix-run or such a script. The copies come from the search paths and
// from the outputs of the profiles the app indexes and the `flatnix`
// profile directories name. Nothing is started.

/// What `check` looks up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Program,
    DesktopEntry,
    DbusService,
}

impl Kind {
    fn label(self) -> &'static str {
        match self {
            Kind::Program => "program",
            Kind::DesktopEntry => "desktop entry",
            Kind::DbusService => "D-Bus service",
        }
    }

    fn search(self) -> &'static str {
        match self {
            Kind::Program => "on PATH",
            Kind::DesktopEntry => "in XDG_DATA_HOME and XDG_DATA_DIRS",
            Kind::DbusService => "among the session D-Bus services",
        }
    }
}

/// The search order of `check`.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct SearchPath {
    /// The directories of PATH, in order.
    pub bin_dirs: Vec<String>,
    /// XDG_DATA_HOME, then XDG_DATA_DIRS (the XDG Base Directory
    /// defaults when unset), in order.
    pub data_dirs: Vec<String>,
}

impl SearchPath {
    /// From PATH, HOME, XDG_DATA_HOME and XDG_DATA_DIRS (`get`).
    pub fn from_env(get: &dyn Fn(&str) -> Option<String>) -> SearchPath {
        let abs = |s: &str| -> Option<String> {
            let t = s.trim_end_matches('/');
            s.starts_with('/')
                .then(|| if t.is_empty() { "/".into() } else { t.into() })
        };
        let mut sp = SearchPath::default();
        for d in get("PATH").unwrap_or_default().split(':').filter_map(abs) {
            if !sp.bin_dirs.contains(&d) {
                sp.bin_dirs.push(d);
            }
        }
        let home = get("XDG_DATA_HOME")
            .and_then(|h| abs(&h))
            .or_else(|| get("HOME").and_then(|h| abs(&h)).map(|h| format!("{}/.local/share", h)));
        let dirs = get("XDG_DATA_DIRS")
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
        for d in home.into_iter().chain(dirs.split(':').filter_map(abs)) {
            if !sp.data_dirs.contains(&d) {
                sp.data_dirs.push(d);
            }
        }
        sp
    }
}

/// An unsandboxed copy that comes first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shadow {
    pub kind: Kind,
    /// The program name, desktop file ID or D-Bus name (the service file
    /// name for a file without `Name=`).
    pub name: String,
    /// The copy that wins.
    pub first: String,
    /// A copy that starts through flatnix-run.
    pub sandboxed: String,
}

/// How a copy starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Starts {
    /// through flatnix-run
    Sandboxed,
    /// without it
    Unsandboxed,
    /// not at all: a hidden or non-application desktop entry, one without
    /// `Exec`, an unreadable file
    Nothing,
}

const MAX_SCRIPT: usize = 4096;
const MAX_KEY_FILE: u64 = 1024 * 1024;
/// How deep share/applications is walked (desktop file IDs with `-` for
/// each subdirectory).
const MAX_APP_DEPTH: usize = 4;

struct Checker<'a> {
    store_dir: &'a str,
    search: &'a SearchPath,
}

impl Checker<'_> {
    /// flatnix-run in the store.
    fn is_launcher(&self, p: &str) -> bool {
        shim::in_store_dir(self.store_dir, p) && p.ends_with("/bin/flatnix-run")
    }

    /// Whether `path` (followed) is a launch script of a flatnix wrapper.
    /// Only a regular file is read: opened without blocking, so a FIFO
    /// named by an `Exec` cannot stall the command.
    fn is_launch_script(&self, path: &str) -> bool {
        use std::os::unix::fs::OpenOptionsExt;
        let Some(real) = util::realpath(path) else {
            return false;
        };
        let Ok(f) = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&real)
        else {
            return false;
        };
        if !f.metadata().is_ok_and(|m| m.is_file()) {
            return false;
        }
        let mut buf = Vec::with_capacity(MAX_SCRIPT);
        if std::io::Read::read_to_end(&mut std::io::Read::take(f, MAX_SCRIPT as u64), &mut buf).is_err() {
            return false;
        }
        let text = String::from_utf8_lossy(&buf);
        let mut lines = text.lines();
        if !lines.next().is_some_and(|l| l.starts_with("#!")) {
            return false;
        }
        let words: Vec<&str> = lines.next().unwrap_or("").split(' ').collect();
        words.len() >= 5
            && words[0] == "exec"
            && self.is_launcher(words[1])
            && words[2] == "--profile"
            && words[4] == "--"
    }

    /// The first executable `name` on PATH.
    fn which(&self, name: &str) -> Option<String> {
        self.search
            .bin_dirs
            .iter()
            .map(|d| format!("{}/{}", d, name))
            .find(|p| util::is_executable(p))
    }

    /// coreutils' env, not any program with that name.
    fn is_env(&self, prog: &str) -> bool {
        matches!(prog, "env" | "/usr/bin/env" | "/run/current-system/sw/bin/env")
            || shim::in_store_dir(self.store_dir, prog) && prog.ends_with("/bin/env")
    }

    /// How an `Exec` line starts: flatnix-run itself, or a program that is
    /// a launch script (by path, or the first one on PATH). `env` and the
    /// variables it sets come before the program.
    fn exec_starts(&self, exec: &str) -> Starts {
        let Ok(argv) = gshell::parse_argv(exec) else {
            return Starts::Nothing;
        };
        let mut argv = argv.as_slice();
        let mut sets_path = false;
        if argv.first().is_some_and(|p| self.is_env(p)) {
            let vars = argv[1..].iter().take_while(|a| a.contains('=') && !a.starts_with('-'));
            let n = vars.clone().count();
            sets_path = vars.clone().any(|a| a.starts_with("PATH="));
            // variables that load code of their own into the program
            if vars
                .into_iter()
                .any(|a| a.starts_with("LD_") || a.starts_with("BASH_ENV="))
            {
                return Starts::Unsandboxed;
            }
            // `env` alone, or with options, is the program itself
            if argv.get(1 + n).is_some_and(|a| !a.starts_with('-')) {
                argv = &argv[1 + n..];
            }
        }
        let Some(prog) = argv.first() else {
            return Starts::Nothing;
        };
        if self.is_launcher(prog) && argv.get(1).map(String::as_str) == Some("--profile") {
            return Starts::Sandboxed;
        }
        let path = if prog.contains('/') {
            Some(prog.clone())
        } else if sets_path {
            None // looked up on a PATH of its own
        } else {
            self.which(prog)
        };
        match path {
            Some(p) if self.is_launch_script(&p) => Starts::Sandboxed,
            _ => Starts::Unsandboxed,
        }
    }

    fn key_file_starts(&self, kind: Kind, path: &str) -> Starts {
        let Some(kf) = read_key_file(path) else {
            return Starts::Nothing;
        };
        let group = if kind == Kind::DbusService {
            DBUS_GROUP
        } else {
            "Desktop Entry"
        };
        if kind == Kind::DesktopEntry {
            let yes = |k: &str| kf.get_string(group, k).as_deref() == Some("true");
            if yes("Hidden") || kf.get_string(group, "Type").as_deref() != Some("Application") {
                return Starts::Nothing;
            }
        }
        match kf.get_string(group, "Exec") {
            Some(e) => self.exec_starts(&e),
            None => Starts::Nothing,
        }
    }

    fn starts(&self, kind: Kind, path: &str) -> Starts {
        match kind {
            Kind::Program if self.is_launch_script(path) => Starts::Sandboxed,
            Kind::Program => Starts::Unsandboxed,
            _ => self.key_file_starts(kind, path),
        }
    }
}

const DBUS_GROUP: &str = "D-BUS Service";

/// A desktop entry or D-Bus service file: a regular file of at most
/// MAX_KEY_FILE bytes.
fn read_key_file(path: &str) -> Option<KeyFile> {
    let ok = std::fs::metadata(path).map(|m| m.is_file() && m.len() <= MAX_KEY_FILE);
    if !matches!(ok, Ok(true)) {
        return None;
    }
    std::fs::read_to_string(path).ok().map(|d| KeyFile::parse(&d))
}

fn sorted_names(dir: &str) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .map(|rd| rd.filter_map(|e| e.ok()?.file_name().into_string().ok()).collect())
        .unwrap_or_default();
    v.sort();
    v
}

/// The copies in the tree `root` (a data directory) of `kind`, as
/// (name, path). Programs: `bin_dir` instead.
fn copies_in(kind: Kind, dir: &str, out: &mut Vec<(String, String)>) {
    match kind {
        Kind::Program => {
            for n in sorted_names(dir) {
                let p = format!("{}/{}", dir, n);
                if util::is_executable(&p) {
                    out.push((n, p));
                }
            }
        }
        // The session bus finds a service by its Name= key; the file
        // name only when it has none.
        Kind::DbusService => {
            let d = format!("{}/dbus-1/services", dir);
            for n in sorted_names(&d) {
                if n.ends_with(".service") {
                    let p = format!("{}/{}", d, n);
                    let name = read_key_file(&p)
                        .and_then(|kf| kf.get_string(DBUS_GROUP, "Name"))
                        .filter(|v| !v.is_empty())
                        .unwrap_or(n);
                    out.push((name, p));
                }
            }
        }
        Kind::DesktopEntry => walk_apps(&format!("{}/applications", dir), "", 0, out),
    }
}

/// share/applications: desktop file IDs (subdirectories joined with `-`).
fn walk_apps(dir: &str, prefix: &str, depth: usize, out: &mut Vec<(String, String)>) {
    for n in sorted_names(dir) {
        let p = format!("{}/{}", dir, n);
        if n.ends_with(".desktop") && util::is_regular(&p) {
            out.push((format!("{}{}", prefix, n), p));
        } else if depth < MAX_APP_DEPTH && util::is_dir(&p) {
            walk_apps(&p, &format!("{}{}-", prefix, n), depth + 1, out);
        }
    }
}

/// The store outputs of the flatnix profiles that the app indexes name for
/// `user`, and that the `flatnix` directories of the data directories hold
/// (cli sandboxes too): `<out>/share/flatnix/<id>.profile.json` -> `<out>`.
fn wrapper_roots(
    search: &SearchPath,
    indexes: &[String],
    store_dir: &str,
    user: Option<&str>,
    warn: &mut dyn FnMut(String),
) -> Vec<String> {
    let mut profiles: Vec<String> = shim::indexed_apps(indexes, store_dir, user, warn)
        .into_values()
        .flatten()
        .collect();
    for d in &search.data_dirs {
        let fd = format!("{}/flatnix", d);
        for n in sorted_names(&fd) {
            if n.ends_with(".profile.json") {
                profiles.push(format!("{}/{}", fd, n));
            }
        }
    }
    let mut roots = vec![];
    for p in profiles {
        let Some(real) = util::realpath(&p).filter(|r| shim::in_store_dir(store_dir, r)) else {
            continue;
        };
        let Some((root, _)) = real.rsplit_once("/share/flatnix/") else {
            continue;
        };
        if !roots.iter().any(|r| r == root) {
            roots.push(root.to_string());
        }
    }
    roots
}

/// The unsandboxed copies that come first, for the user `user`: the first
/// copy of a name starts without flatnix-run while another copy of it (on
/// the search path or in a wrapper output) starts through it.
pub fn check(
    search: &SearchPath,
    indexes: &[String],
    store_dir: &str,
    user: Option<&str>,
    warn: &mut dyn FnMut(String),
) -> Vec<Shadow> {
    use std::collections::BTreeMap;
    let c = Checker { store_dir, search };
    let roots = wrapper_roots(search, indexes, store_dir, user, warn);
    let mut found = vec![];
    for kind in [Kind::Program, Kind::DesktopEntry, Kind::DbusService] {
        // every copy in search order, by name
        let mut order: Vec<(String, String)> = vec![];
        let dirs = if kind == Kind::Program {
            &search.bin_dirs
        } else {
            &search.data_dirs
        };
        for d in dirs {
            copies_in(kind, d, &mut order);
        }
        let mut by_name: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (n, p) in order {
            by_name.entry(n).or_default().push(p);
        }
        // the copies in the wrapper outputs
        let mut wrapped: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for r in &roots {
            let mut v = vec![];
            match kind {
                Kind::Program => copies_in(kind, &format!("{}/bin", r), &mut v),
                _ => copies_in(kind, &format!("{}/share", r), &mut v),
            }
            for (n, p) in v {
                wrapped.entry(n).or_default().push(p);
            }
        }
        for (name, copies) in &by_name {
            let others = wrapped.get(name);
            // a name found once and in no wrapper output has no rival
            if copies.len() < 2 && others.is_none() {
                continue;
            }
            let first = &copies[0];
            if c.starts(kind, first) != Starts::Unsandboxed {
                continue;
            }
            let sandboxed = copies[1..]
                .iter()
                .chain(others.into_iter().flatten())
                .find(|p| c.starts(kind, p) == Starts::Sandboxed);
            if let Some(s) = sandboxed {
                found.push(Shadow {
                    kind,
                    name: name.clone(),
                    first: first.clone(),
                    sandboxed: s.clone(),
                });
            }
        }
    }
    found
}

/// The text of `check`: one line per copy, or a line saying there is none.
pub fn format_check(found: &[Shadow]) -> String {
    if found.is_empty() {
        return "no unsandboxed copy of a flatnix app or cli tool comes first on PATH, in \
                XDG_DATA_DIRS or among the session D-Bus services\n"
            .into();
    }
    let mut out = String::new();
    for s in found {
        out.push_str(&format!(
            "{} {}: {} comes first {} and does not start through flatnix-run (sandboxed: {})\n",
            s.kind.label(),
            s.name,
            s.first,
            s.kind.search(),
            s.sandboxed
        ));
    }
    out
}

// ---------------------------------------------------------------------------
// the flatpak shim's answer to `flatpak ps` (no real flatpak installed)

/// The columns `flatpak ps` knows that the shim can answer.
const PS_COLUMNS: &[&str] = &[
    "instance",
    "pid",
    "child-pid",
    "application",
    "arch",
    "branch",
    "runtime",
];

/// `flatpak ps [--columns=FIELD,...]`: one tab-separated line per instance.
pub fn ps(args: &[OsString], runtime_dir: &str, header: bool) -> Result<String, String> {
    let mut cols: Vec<String> = ["instance", "pid", "application", "runtime"].map(String::from).to_vec();
    let mut i = 0;
    while i < args.len() {
        let a = args[i].to_str().ok_or("invalid argument")?;
        let spec = if let Some(s) = a.strip_prefix("--columns=") {
            Some(s.to_string())
        } else if a == "--columns" {
            i += 1;
            Some(
                args.get(i)
                    .and_then(|s| s.to_str())
                    .ok_or("--columns needs a value")?
                    .to_string(),
            )
        } else if shim::is_global_flag(&args[i]) {
            None
        } else {
            return Err(format!("ps: unsupported argument {} (no real flatpak installed)", a));
        };
        if let Some(s) = spec {
            cols = s.split(',').filter(|c| !c.is_empty()).map(str::to_string).collect();
            if let Some(bad) = cols.iter().find(|c| !PS_COLUMNS.contains(&c.as_str())) {
                return Err(format!("ps: unknown column {} (known: {})", bad, PS_COLUMNS.join(",")));
            }
        }
        i += 1;
    }
    let mut out = String::new();
    if header {
        out.push_str(&cols.join("\t"));
        out.push('\n');
    }
    for inst in shim::list_instances(runtime_dir) {
        let row: Vec<String> = cols
            .iter()
            .map(|c| match c.as_str() {
                "instance" => inst.id.clone(),
                "pid" => inst.pid.map(|p| p.to_string()).unwrap_or_default(),
                "child-pid" => inst.child_pid.to_string(),
                "application" => inst.app.clone(),
                "arch" => inst.arch.clone(),
                "branch" => inst.branch.clone(),
                _ => inst.runtime.clone(),
            })
            .collect();
        out.push_str(&row.join("\t"));
        out.push('\n');
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os(v: &[&str]) -> Vec<OsString> {
        v.iter().map(OsString::from).collect()
    }

    #[test]
    fn list_options() {
        let p = |a: &[&str]| parse_list("flatpak", &os(a));
        assert_eq!(p(&[]).unwrap(), LIST_DEFAULT);
        assert_eq!(p(&["--app", "--columns=application"]).unwrap(), ["application"]);
        assert_eq!(p(&["--columns", "ref,arch", "--user"]).unwrap(), ["ref", "arch"]);
        assert_eq!(p(&["--app", "--runtime", "--columns=ref"]).unwrap(), ["ref"]);
        // runtimes only: flatnix has none
        assert!(p(&["--runtime"]).unwrap().is_empty());
        assert!(p(&["--columns=size"]).unwrap_err().contains("unknown column size"));
        assert!(p(&["--frobnicate"]).unwrap_err().contains("unsupported argument"));
        assert!(p(&["--columns"]).is_err());
    }

    #[test]
    fn info_options() {
        let p = |a: &[&str]| parse_info("flatpak", &os(a));
        assert_eq!(
            p(&["org.example.App"]).unwrap(),
            InfoRequest {
                app_id: "org.example.App".into(),
                ..Default::default()
            }
        );
        let r = p(&["-rM", "--user", "--file-access", "/tmp", "org.example.App", "stable"]).unwrap();
        assert!(r.show_ref && r.show_permissions && !r.show_location);
        assert_eq!(r.file_access.as_deref(), Some("/tmp"));
        let r = p(&[
            "--show-permissions",
            "--file-access=x",
            "--arch=x86_64",
            "org.example.App",
        ])
        .unwrap();
        assert_eq!(
            (r.file_access.as_deref(), r.arch.as_deref()),
            (Some("x"), Some("x86_64"))
        );
        // options after the app ID, the order the README shows
        let r = p(&["org.example.App", "--show-permissions"]).unwrap();
        assert!(r.show_permissions && r.app_id == "org.example.App");
        let r = p(&["org.example.App", "--file-access", "/tmp"]).unwrap();
        assert_eq!(r.file_access.as_deref(), Some("/tmp"));
        assert!(p(&["--show-metadata", "org.example.App"])
            .unwrap_err()
            .contains("not supported"));
        assert!(p(&["-m", "org.example.App"]).unwrap_err().contains("not supported"));
        assert!(p(&[]).is_err());
        assert!(p(&["org.example.App", "stable", "extra"]).is_err());
        assert!(p(&["../etc"]).unwrap_err().contains("not an app ID"));
        assert!(p(&["--file-access"]).unwrap_err().contains("needs a value"));
    }

    #[test]
    fn info_app_id_skips_option_values() {
        let id = |a: &[&str]| info_app_id(&os(a));
        assert_eq!(
            id(&["--file-access", "/tmp", "org.example.App"]).as_deref(),
            Some("org.example.App")
        );
        assert_eq!(id(&["-M", "org.example.App"]).as_deref(), Some("org.example.App"));
        assert_eq!(id(&["--", "org.example.App"]).as_deref(), Some("org.example.App"));
        assert_eq!(id(&["--show-permissions"]), None);
        assert_eq!(id(&["../x"]), None);
    }

    #[test]
    fn rows_and_summary_of_the_example_profile() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../docs/examples/org.gnome.TextEditor.profile.json"
        );
        let p = Profile::load(path).unwrap();
        let cols: Vec<String> = LIST_COLUMNS.iter().map(|c| c.to_string()).collect();
        let row: Vec<String> = cols.iter().map(|c| column(c, &p.app_id, path, &p)).collect();
        assert_eq!(
            row,
            [
                "gnome-text-editor",
                "org.gnome.TextEditor",
                "51.0",
                "stable",
                "x86_64",
                "org.flatnix.Platform/x86_64/26.11",
                "app/org.gnome.TextEditor/x86_64/stable",
                "flatnix",
                path,
            ]
        );
        let r = InfoRequest {
            app_id: p.app_id.clone(),
            ..Default::default()
        };
        let s = info(&r, path, &p).unwrap();
        assert!(s.contains("          ID: org.gnome.TextEditor\n"), "{}", s);
        assert!(s.contains("Installation: flatnix\n"), "{}", s);
        assert!(s.contains("Permissions: flathub (metainfo)\n"), "{}", s);
        let r = InfoRequest {
            app_id: p.app_id.clone(),
            show_ref: true,
            show_runtime: true,
            ..Default::default()
        };
        assert_eq!(
            info(&r, path, &p).unwrap(),
            "app/org.gnome.TextEditor/x86_64/stable\norg.flatnix.Platform/x86_64/26.11\n"
        );
        let r = InfoRequest {
            app_id: p.app_id.clone(),
            arch: Some("aarch64".into()),
            ..Default::default()
        };
        assert!(info(&r, path, &p).unwrap_err().msg.contains("built for x86_64 only"));
    }

    #[test]
    fn check_search_path_from_env() {
        let env = |k: &str| match k {
            "HOME" => Some("/h/".to_string()),
            "PATH" => Some("/a:relative::/b/:/a".to_string()),
            _ => None,
        };
        let s = SearchPath::from_env(&env);
        assert_eq!(s.bin_dirs, ["/a", "/b"]);
        // the XDG Base Directory defaults
        assert_eq!(s.data_dirs, ["/h/.local/share", "/usr/local/share", "/usr/share"]);
        let env = |k: &str| match k {
            "XDG_DATA_HOME" => Some("/d".to_string()),
            "XDG_DATA_DIRS" => Some("/x:/d:rel".to_string()),
            _ => None,
        };
        assert_eq!(SearchPath::from_env(&env).data_dirs, ["/d", "/x"]);
    }

    #[test]
    fn reports_must_be_in_the_store() {
        let d = std::env::temp_dir().join(format!("flatnix-inspect-reports-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let store = d.join("store");
        let rep = store.join("0000000000000000000000000000000r-flatnix-report");
        std::fs::create_dir_all(&rep).unwrap();
        std::fs::write(rep.join("report.txt"), "the report\n").unwrap();
        let etc = d.join("etc");
        std::fs::create_dir_all(&etc).unwrap();
        std::os::unix::fs::symlink(rep.join("report.txt"), etc.join("report.txt")).unwrap();
        let home = d.join("home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("report.txt"), "planted\n").unwrap();
        let dirs = vec![
            d.join("missing").to_str().unwrap().to_string(),
            home.to_str().unwrap().to_string(),
            etc.to_str().unwrap().to_string(),
        ];
        let mut warns = vec![];
        let got = reports(&dirs, store.to_str().unwrap(), false, &mut |m| warns.push(m));
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].1, "the report\n");
        assert!(warns.len() == 1 && warns[0].contains("not a file in"), "{:?}", warns);
        assert!(reports(&dirs, store.to_str().unwrap(), true, &mut |_| {}).is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }
}
