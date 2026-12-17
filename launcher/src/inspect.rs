// SPDX-License-Identifier: GPL-3.0-or-later
//
// Inspecting installed flatnix apps: the `flatnix` command (`flatnix list`,
// `flatnix info`, `flatnix report`; bin/flatnix.rs) and the flatpak shim's
// answers to `flatpak list` and `flatpak info` for flatnix apps
// (bin/flatpak-shim.rs) share this code. Apps are found through the app
// indexes (shim.rs `indexed_apps`, `lookup_in`), under the same rules as
// the shim's `flatpak run`; permissions come from run/info.rs, the code
// behind `flatnix-run --show-permissions` and `--file-access`.

use std::ffi::OsString;
use std::io::Write;

use serde::Deserialize;

use crate::context;
use crate::profile::Profile;
use crate::run;
use crate::shim::{self, Lookup};
use crate::util::{self, Error};

/// What the `installation` column and `Installation:` line say.
pub const INSTALLATION: &str = "flatnix";

/// Write `s` to stdout in one locked write. A closed pipe comes back as
/// `ErrorKind::BrokenPipe` (Rust ignores SIGPIPE): the callers end quietly
/// instead of panicking in `print!`.
pub fn write_stdout(s: &str) -> std::io::Result<()> {
    let mut out = std::io::stdout().lock();
    out.write_all(s.as_bytes())?;
    out.flush()
}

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
    #[serde(default = "default_store")]
    pub store_dir: String,
    /// Directories with a `report.txt` and `report.json` (links into the
    /// store), in order; every one that exists is shown.
    #[serde(default)]
    pub report_dirs: Vec<String>,
}

fn default_store() -> String {
    "/nix/store".into()
}

impl Default for CommandConfig {
    fn default() -> Self {
        CommandConfig {
            schema_version: 1,
            indexes: vec!["/etc/flatnix/apps.json".into()],
            store_dir: default_store(),
            report_dirs: vec!["/etc/flatnix".into()],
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
        Ok(c)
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

/// The rows of `list` with columns `cols`: every app `user` has in the
/// indexes whose profile passes the shim's checks; the others are named
/// through `warn`. With `header`, the column names first (as flatpak's on
/// a terminal).
pub fn list(
    indexes: &[String],
    store_dir: &str,
    user: Option<&str>,
    cols: &[String],
    header: bool,
    warn: &mut dyn FnMut(String),
) -> String {
    let mut out = String::new();
    if cols.is_empty() {
        return out;
    }
    if header {
        out.push_str(&cols.join("\t"));
        out.push('\n');
    }
    for (id, p) in shim::indexed_apps(indexes, store_dir, user, warn) {
        let Some(p) = p else {
            warn(format!(
                "{} is provided by more than one installed package; not listed",
                id
            ));
            continue;
        };
        match shim::check_profile(store_dir, &id, &p) {
            Lookup::Found(path, prof) => {
                let row: Vec<String> = cols.iter().map(|c| column(c, &id, &path, &prof)).collect();
                out.push_str(&row.join("\t"));
                out.push('\n');
            }
            Lookup::Refused(e) => warn(format!("{}; not listed", e)),
            Lookup::NotFlatnix => {}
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
            if !context::is_valid_app_id(id) {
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
                r.app_id, p.flatpak_info.arch, a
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
    let mut out = String::new();
    if !r.shows_parts() {
        let lines = [
            ("ID", r.app_id.clone()),
            ("Ref", app_ref(&r.app_id, p)),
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
        out.push_str(&app_ref(&r.app_id, p));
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
            warn(format!("{} is not a file in {}; skipped", p, store_dir));
            continue;
        };
        match std::fs::read_to_string(&real) {
            Ok(t) => v.push((p, t)),
            Err(e) => warn(format!("cannot read {}: {}", p, e)),
        }
    }
    v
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
