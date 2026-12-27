// SPDX-License-Identifier: GPL-3.0-or-later
//
//! `flatnix cves [appId...]`: known vulnerabilities (CVEs) in the package
//! closure of each installed flatnix app, matched locally by vulnix
//! against the NVD feed (docs/cves.md). Opt-in: the modules put vulnix
//! into the command's configuration only with
//! `security.flatnix.cves.enable = true`.
//!
//! Each app is scanned by its own vulnix run over the app's own package
//! outputs (the profile's `match.package.outputs`, not the wrapper), so
//! the findings are per app; apps of the same package share one run. Next
//! to the findings the command prints the app's broad grants (home or host
//! filesystems, network, all devices), so that a vulnerable app with wide
//! access stands out. It starts no app and changes no sandbox; vulnix
//! downloads the NVD feed into its own cache and matches by name and
//! version, which the output says.
//!
//! vulnix runs through [`Scanner`], so the unit tests use canned results.

use std::collections::BTreeMap;
use std::ffi::OsString;

use serde::Deserialize;
use serde_json::{json, Value};

use crate::profile::{Profile, ProfilePermissions};

/// Filesystem grants that count as broad. Mirrors
/// lib/mkprofile/flatnix_mkprofile/context.py `BROAD_FILESYSTEMS` (the
/// `cves-command` check compares the two).
pub const BROAD_FILESYSTEMS: &[&str] = &[
    "host",
    "host-os",
    "host-root",
    "home",
    "xdg-config",
    "xdg-data",
    "~/.config",
    "~/.local",
    "~/.local/share",
];

/// The line every text output ends with: what the matching can and
/// cannot tell.
pub const LIMITS: &str = "Matched by package name and version against the NVD feed (vulnix). Fixes that nixpkgs \
     applies without a version change show as false positives unless the patch is named after the \
     CVE. Code an app bundles (vendored libraries, binary apps) is not matched. See docs/cves.md.";

/// What `flatnix cves` was asked for.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Request {
    pub json: bool,
    /// `--mirror URL`: where vulnix downloads the NVD feed from.
    pub mirror: Option<String>,
    /// The apps to scan; empty: every installed app.
    pub app_ids: Vec<String>,
}

/// Parse the arguments after `cves`.
pub fn parse_args(args: &[OsString]) -> Result<Request, String> {
    let mut r = Request::default();
    let mut it = args.iter();
    let mut only_ids = false;
    while let Some(a) = it.next() {
        let Some(a) = a.to_str() else {
            return Err("flatnix cves: arguments must be UTF-8".into());
        };
        if only_ids || !a.starts_with('-') {
            if !crate::inspect::is_app_name(a) {
                return Err(format!("flatnix cves: {} is not an app ID, package or program name", a));
            }
            r.app_ids.push(a.to_string());
            continue;
        }
        match a {
            "--" => only_ids = true,
            "--json" => r.json = true,
            "--mirror" => {
                let Some(v) = it.next().and_then(|v| v.to_str()) else {
                    return Err("flatnix cves: --mirror needs a URL".into());
                };
                r.mirror = Some(check_mirror(v)?);
            }
            _ if a.starts_with("--mirror=") => r.mirror = Some(check_mirror(&a["--mirror=".len()..])?),
            _ => return Err(format!("flatnix cves: unknown option {}", a)),
        }
    }
    Ok(r)
}

fn check_mirror(v: &str) -> Result<String, String> {
    if (v.starts_with("https://") || v.starts_with("http://")) && !v.chars().any(|c| c.is_control()) {
        Ok(v.to_string())
    } else {
        Err(format!("flatnix cves: --mirror must be an http(s) URL, not {}", v))
    }
}

/// Whether `mirror` is plain http to a host other than the loopback: a
/// feed altered on the way cannot run code (vulnix parses it as JSON), but
/// it can hide findings, so the command warns.
pub fn insecure_mirror(mirror: &str) -> bool {
    let Some(rest) = mirror.strip_prefix("http://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host = if host.starts_with('[') {
        host.split(']').next().unwrap_or("").trim_start_matches('[')
    } else {
        host.split(':').next().unwrap_or("")
    };
    let loopback = host.parse::<std::net::IpAddr>().is_ok_and(|a| a.is_loopback());
    !(loopback || host.eq_ignore_ascii_case("localhost"))
}

/// One installed app as `flatnix cves` scans it.
#[derive(Debug, Clone, PartialEq)]
pub struct App {
    pub app_id: String,
    /// The package's name (`match.package.name`, e.g. `gimp-3.0.4`).
    pub package: String,
    /// The package's own output paths (not the wrapper's), sorted.
    pub outputs: Vec<String>,
    /// Broad grants, in finish-args spelling (`filesystem=home:ro`).
    pub grants: Vec<String>,
}

impl App {
    pub fn of(app_id: &str, p: &Profile) -> App {
        let mut outputs: Vec<String> = p.match_.package.outputs.values().cloned().collect();
        outputs.sort();
        outputs.dedup();
        App {
            app_id: app_id.to_string(),
            package: p.match_.package.name.clone(),
            outputs,
            grants: broad_grants(&p.permissions),
        }
    }
}

/// The grants of `perm` that give an exploited app wide reach: broad
/// filesystems, the network, all devices.
pub fn broad_grants(perm: &ProfilePermissions) -> Vec<String> {
    let c = &perm.context;
    let mut out: Vec<String> = c
        .filesystems
        .iter()
        .filter(|f| {
            let key = f.rsplit_once(':').map_or(f.as_str(), |(k, m)| {
                if matches!(m, "ro" | "rw" | "create") {
                    k
                } else {
                    f.as_str()
                }
            });
            !f.starts_with('!') && BROAD_FILESYSTEMS.contains(&key)
        })
        .map(|f| format!("filesystem={}", f))
        .collect();
    if c.shared.iter().any(|s| s == "network") {
        out.push("share=network".into());
    }
    if c.devices.iter().any(|d| d == "all") {
        out.push("device=all".into());
    }
    out
}

/// One vulnerable package of a closure.
#[derive(Debug, Clone, PartialEq)]
pub struct Finding {
    pub name: String,
    pub pname: String,
    pub version: String,
    /// CVE IDs with their CVSS v3 base score, highest first.
    pub cves: Vec<(String, Option<f64>)>,
}

impl Finding {
    fn max_score(&self) -> f64 {
        self.cves.iter().filter_map(|c| c.1).fold(0.0, f64::max)
    }
}

#[derive(Deserialize)]
struct VulnixItem {
    name: String,
    #[serde(default)]
    pname: Option<String>,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    affected_by: Vec<String>,
    #[serde(default)]
    cvssv3_basescore: BTreeMap<String, f64>,
}

/// Parse vulnix's `--json` output: a list of derivations with the CVEs
/// that affect them. Whitelisted-only entries (`affected_by` empty) are
/// dropped.
pub fn parse_vulnix(out: &str) -> Result<Vec<Finding>, String> {
    let items: Vec<VulnixItem> =
        serde_json::from_str(out.trim()).map_err(|e| format!("unexpected vulnix output: {}", e))?;
    let mut found: Vec<Finding> = items
        .into_iter()
        .filter(|i| !i.affected_by.is_empty())
        .map(|i| {
            let mut cves: Vec<(String, Option<f64>)> = i
                .affected_by
                .iter()
                .map(|c| (c.clone(), i.cvssv3_basescore.get(c).copied()))
                .collect();
            cves.sort_by(|a, b| {
                b.1.unwrap_or(0.0)
                    .partial_cmp(&a.1.unwrap_or(0.0))
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| a.0.cmp(&b.0))
            });
            Finding {
                pname: i.pname.unwrap_or_else(|| i.name.clone()),
                version: i.version.unwrap_or_default(),
                name: i.name,
                cves,
            }
        })
        .collect();
    found.sort_by(|a, b| {
        b.max_score()
            .partial_cmp(&a.max_score())
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.name.cmp(&b.name))
    });
    found.dedup();
    Ok(found)
}

/// The result of scanning one closure.
#[derive(Debug, Clone, PartialEq)]
pub enum Scan {
    Done(Vec<Finding>),
    Failed(String),
}

/// Runs the matcher over a set of store paths.
pub trait Scanner {
    fn scan(&mut self, outputs: &[String]) -> Scan;
}

/// vulnix's arguments for `outputs`: JSON output, the runtime closure of
/// the outputs (`--closure`), the cache directory, the feed mirror.
pub fn vulnix_args(mirror: Option<&str>, cache_dir: &str, outputs: &[String]) -> Vec<OsString> {
    let mut a: Vec<OsString> = vec![
        "--json".into(),
        "--closure".into(),
        "--cache-dir".into(),
        cache_dir.into(),
    ];
    if let Some(m) = mirror {
        a.push("--mirror".into());
        a.push(m.into());
    }
    a.push("--".into());
    a.extend(outputs.iter().map(OsString::from));
    a
}

// ---------------------------------------------------------------------------
// vulnix's cache
//
// vulnix keeps the parsed feed in a ZODB database, which stores Python
// pickles: loading a planted one runs its code. A sandboxed app that can
// write the cache directory, now or at any earlier time, could so run code
// outside its sandbox the next time the user runs `flatnix cves`. The cache
// is therefore `$XDG_RUNTIME_DIR/.flatnix/vulnix`, which no sandbox can
// reach whatever it is granted (refused `xdg-run/.flatnix` token, export
// guard, masked under a host-root grant), as the host-closure cache
// (run/host.rs). It is opened by its real path, each component the user's
// own, mode 0700 and no symbolic link; anything else is refused. The cost:
// the runtime directory is usually a tmpfs, so the cache takes memory and
// is gone at the end of the login session (docs/cves.md).

/// Components of the cache below the real runtime directory.
pub const CACHE_DIR: [&str; 2] = [".flatnix", "vulnix"];

/// Create (0700) and check vulnix's cache below `runtime_dir`
/// (`$XDG_RUNTIME_DIR`), and return its real path.
pub fn open_cache(runtime_dir: Option<&str>) -> Result<String, String> {
    let rt = runtime_dir
        .filter(|r| r.starts_with('/'))
        .ok_or("XDG_RUNTIME_DIR is not set: vulnix's cache is kept there, out of every sandbox's reach")?;
    let real = crate::util::realpath(rt).ok_or_else(|| format!("XDG_RUNTIME_DIR {} does not exist", rt))?;
    crate::spawn::record::open_private_dir(&real, &CACHE_DIR, true)
        .map_err(|e| format!("cannot use vulnix's cache: {}", e.msg))?;
    Ok(format!("{}/{}", real.trim_end_matches('/'), CACHE_DIR.join("/")))
}

/// `NIX_CONFIG` for vulnix: `--closure` runs `nix path-info` and `nix
/// derivation show`, which need the `nix-command` feature; vulnix only adds
/// it itself when `nix --help` mentions the flag, so it is turned on here,
/// after the user's own `NIX_CONFIG`.
pub fn nix_config(existing: Option<&str>) -> String {
    let add = "extra-experimental-features = nix-command";
    match existing {
        Some(e) if !e.trim().is_empty() => format!("{}\n{}", e.trim_end(), add),
        _ => add.to_string(),
    }
}

/// The last non-empty line of `stderr` (vulnix ends a failure with the
/// exception), cut to a readable length.
fn last_line(stderr: &str) -> Option<String> {
    let l = stderr.lines().rev().map(str::trim).find(|l| !l.is_empty())?;
    let mut s: String = l.chars().take(300).collect();
    if l.chars().count() > 300 {
        s.push_str("...");
    }
    Some(s)
}

/// Make a scan result of vulnix's exit status and output: JSON on stdout
/// is a result whatever the status (vulnix exits 2 when it finds
/// something); anything else is a failure, with vulnix's last stderr line.
pub fn scan_result(status: Option<i32>, stdout: &str, stderr: &str) -> Scan {
    if stdout.trim_start().starts_with('[') {
        if let Ok(f) = parse_vulnix(stdout) {
            return Scan::Done(f);
        }
    }
    let why = last_line(stderr).unwrap_or_else(|| match status {
        Some(c) => format!("vulnix exited with status {}", c),
        None => "vulnix was killed by a signal".into(),
    });
    Scan::Failed(why)
}

/// vulnix as a child process.
pub struct Vulnix<'a> {
    pub program: &'a str,
    pub mirror: Option<&'a str>,
    pub cache_dir: &'a str,
}

impl Scanner for Vulnix<'_> {
    fn scan(&mut self, outputs: &[String]) -> Scan {
        let r = std::process::Command::new(self.program)
            .args(vulnix_args(self.mirror, self.cache_dir, outputs))
            .env("NIX_CONFIG", nix_config(std::env::var("NIX_CONFIG").ok().as_deref()))
            .stdin(std::process::Stdio::null())
            .output();
        match r {
            Ok(o) => scan_result(
                o.status.code(),
                &String::from_utf8_lossy(&o.stdout),
                &String::from_utf8_lossy(&o.stderr),
            ),
            Err(e) => Scan::Failed(format!("cannot run {}: {}", self.program, e)),
        }
    }
}

/// Scan every app; apps with the same outputs (one package, several app
/// IDs) share one scan. `progress` is called before each scan.
pub fn scan_all(apps: Vec<App>, scanner: &mut dyn Scanner, progress: &mut dyn FnMut(&App)) -> Vec<(App, Scan)> {
    let mut done: BTreeMap<Vec<String>, Scan> = BTreeMap::new();
    let mut out = Vec::new();
    for app in apps {
        let scan = if app.outputs.is_empty() {
            Scan::Failed("the profile names no package outputs".into())
        } else if let Some(s) = done.get(&app.outputs) {
            s.clone()
        } else {
            progress(&app);
            let s = scanner.scan(&app.outputs);
            done.insert(app.outputs.clone(), s.clone());
            s
        };
        out.push((app, scan));
    }
    out
}

fn score(s: Option<f64>) -> String {
    s.map_or_else(|| "-".to_string(), |v| format!("{:.1}", v))
}

/// The text output: one block per app, apps with findings first (highest
/// score first), then failures, then clean apps; a summary; the limits.
pub fn format_text(rows: &[(App, Scan)]) -> String {
    let rank = |s: &Scan| match s {
        Scan::Done(f) if !f.is_empty() => 0,
        Scan::Failed(_) => 1,
        Scan::Done(_) => 2,
    };
    let top = |s: &Scan| match s {
        Scan::Done(f) => f.iter().map(Finding::max_score).fold(0.0, f64::max),
        Scan::Failed(_) => 0.0,
    };
    let mut sorted: Vec<&(App, Scan)> = rows.iter().collect();
    sorted.sort_by(|a, b| {
        rank(&a.1)
            .cmp(&rank(&b.1))
            .then_with(|| top(&b.1).partial_cmp(&top(&a.1)).unwrap_or(std::cmp::Ordering::Equal))
            .then_with(|| a.0.app_id.cmp(&b.0.app_id))
    });
    let mut out = String::new();
    let (mut vulnerable, mut broad, mut failed) = (0, 0, 0);
    for (app, scan) in sorted {
        out.push_str(&format!("{}  {}\n", app.app_id, app.package));
        out.push_str(&format!(
            "    grants: {}\n",
            if app.grants.is_empty() {
                "no broad grants".to_string()
            } else {
                app.grants.join(" ")
            }
        ));
        match scan {
            Scan::Failed(why) => {
                failed += 1;
                out.push_str(&format!("    scan failed: {}\n", why));
            }
            Scan::Done(f) if f.is_empty() => out.push_str("    no known CVEs\n"),
            Scan::Done(f) => {
                vulnerable += 1;
                let n: usize = f.iter().map(|x| x.cves.len()).sum();
                out.push_str(&format!(
                    "    {} known CVE{} in {} package{}:\n",
                    n,
                    if n == 1 { "" } else { "s" },
                    f.len(),
                    if f.len() == 1 { "" } else { "s" }
                ));
                for x in f {
                    let cves: Vec<String> = x.cves.iter().map(|(id, s)| format!("{} ({})", id, score(*s))).collect();
                    out.push_str(&format!("      {}  {}\n", x.name, cves.join(" ")));
                }
                if !app.grants.is_empty() {
                    broad += 1;
                    out.push_str("    NOTE: known CVEs and broad grants\n");
                }
            }
        }
    }
    out.push_str(&format!(
        "\n{} app{} scanned: {} with known CVEs ({} of them with broad grants), {} failed\n",
        rows.len(),
        if rows.len() == 1 { "" } else { "s" },
        vulnerable,
        broad,
        failed
    ));
    out.push_str(LIMITS);
    out.push('\n');
    out
}

/// The JSON output (`--json`): `{schemaVersion, apps: [...], limits}`, apps
/// in app ID order.
pub fn format_json(rows: &[(App, Scan)]) -> String {
    let mut sorted: Vec<&(App, Scan)> = rows.iter().collect();
    sorted.sort_by(|a, b| a.0.app_id.cmp(&b.0.app_id));
    let apps: Vec<Value> = sorted
        .iter()
        .map(|(app, scan)| {
            let (findings, error) = match scan {
                Scan::Done(f) => (
                    f.iter()
                        .map(|x| {
                            json!({
                                "name": x.name,
                                "pname": x.pname,
                                "version": x.version,
                                "cves": x.cves.iter().map(|(id, s)| json!({"id": id, "cvssv3": s})).collect::<Vec<_>>(),
                            })
                        })
                        .collect::<Vec<_>>(),
                    Value::Null,
                ),
                Scan::Failed(why) => (vec![], Value::String(why.clone())),
            };
            json!({
                "appId": app.app_id,
                "package": app.package,
                "outputs": app.outputs,
                "broadGrants": app.grants,
                "findings": findings,
                "error": error,
            })
        })
        .collect();
    let mut s = serde_json::to_string_pretty(&json!({
        "schemaVersion": 1,
        "apps": apps,
        "limits": LIMITS,
    }))
    .unwrap_or_default();
    s.push('\n');
    s
}

/// 0: nothing known; 2: an app has a known CVE (as vulnix); 1: a scan
/// failed (and nothing was found).
pub fn exit_code(rows: &[(App, Scan)]) -> i32 {
    if rows.iter().any(|(_, s)| matches!(s, Scan::Done(f) if !f.is_empty())) {
        2
    } else if rows.iter().any(|(_, s)| matches!(s, Scan::Failed(_))) {
        1
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os(v: &[&str]) -> Vec<OsString> {
        v.iter().map(OsString::from).collect()
    }

    fn app(id: &str, outs: &[&str], grants: &[&str]) -> App {
        App {
            app_id: id.into(),
            package: format!("{}-1.0", id.rsplit('.').next().unwrap()),
            outputs: outs.iter().map(|s| s.to_string()).collect(),
            grants: grants.iter().map(|s| s.to_string()).collect(),
        }
    }

    // vulnix 1.12 `--json` output for a closure with one vulnerable package
    const FIXTURE: &str = r#"[
     {
      "name": "libfoo-1.2.3",
      "pname": "libfoo",
      "version": "1.2.3",
      "derivation": "/nix/store/aaaa-libfoo-1.2.3.drv",
      "affected_by": ["CVE-2099-0003", "CVE-2099-0001"],
      "whitelisted": [],
      "cvssv3_basescore": {"CVE-2099-0001": 9.8, "CVE-2099-0003": 5.5},
      "description": {"CVE-2099-0001": "x"}
     },
     {
      "name": "libbar-2.0",
      "pname": "libbar",
      "version": "2.0",
      "derivation": "/nix/store/bbbb-libbar-2.0.drv",
      "affected_by": [],
      "whitelisted": ["CVE-2099-0009"],
      "cvssv3_basescore": {},
      "description": {}
     }
    ]"#;

    #[test]
    fn args() {
        assert_eq!(parse_args(&[]).unwrap(), Request::default());
        let r = parse_args(&os(&[
            "--json",
            "--mirror",
            "http://127.0.0.1:8000/",
            "org.example.App",
        ]))
        .unwrap();
        assert!(r.json);
        assert_eq!(r.mirror.as_deref(), Some("http://127.0.0.1:8000/"));
        assert_eq!(r.app_ids, vec!["org.example.App".to_string()]);
        assert_eq!(
            parse_args(&os(&["--mirror=https://example.org/nvd/"]))
                .unwrap()
                .mirror
                .as_deref(),
            Some("https://example.org/nvd/")
        );
        assert!(parse_args(&os(&["--mirror"])).is_err());
        assert!(parse_args(&os(&["--mirror", "file:///tmp"])).is_err());
        assert!(parse_args(&os(&["--whitelist", "x"])).is_err());
        assert!(parse_args(&os(&["not an id"])).is_err());
        assert!(parse_args(&os(&["../x"])).is_err());
        // after `--` only app IDs, and those must still be valid
        assert!(parse_args(&os(&["--", "--json"])).is_err());
        assert_eq!(
            parse_args(&os(&["--", "org.a.B"])).unwrap().app_ids,
            vec!["org.a.B".to_string()]
        );
    }

    #[test]
    fn vulnix_command_line() {
        let outs = vec!["/nix/store/x-a".to_string(), "/nix/store/y-a-lib".to_string()];
        assert_eq!(
            vulnix_args(None, "/c", &outs),
            os(&[
                "--json",
                "--closure",
                "--cache-dir",
                "/c",
                "--",
                "/nix/store/x-a",
                "/nix/store/y-a-lib"
            ])
        );
        assert_eq!(
            vulnix_args(Some("http://m/"), "/c", &outs[..1]),
            os(&[
                "--json",
                "--closure",
                "--cache-dir",
                "/c",
                "--mirror",
                "http://m/",
                "--",
                "/nix/store/x-a"
            ])
        );
        assert_eq!(nix_config(None), "extra-experimental-features = nix-command");
        assert_eq!(nix_config(Some("  ")), "extra-experimental-features = nix-command");
        assert_eq!(
            nix_config(Some("sandbox = true\n")),
            "sandbox = true\nextra-experimental-features = nix-command"
        );
    }

    #[test]
    fn parses_vulnix_json() {
        let f = parse_vulnix(FIXTURE).unwrap();
        assert_eq!(f.len(), 1, "whitelisted-only entries are dropped");
        assert_eq!(f[0].name, "libfoo-1.2.3");
        assert_eq!(f[0].pname, "libfoo");
        assert_eq!(f[0].version, "1.2.3");
        assert_eq!(
            f[0].cves,
            vec![
                ("CVE-2099-0001".to_string(), Some(9.8)),
                ("CVE-2099-0003".to_string(), Some(5.5))
            ]
        );
        assert_eq!(parse_vulnix("[]").unwrap(), vec![]);
        assert!(parse_vulnix("{}").is_err());
    }

    #[test]
    fn scan_results() {
        // vulnix exits 2 when it finds something: still a result
        assert!(matches!(scan_result(Some(2), FIXTURE, ""), Scan::Done(f) if f.len() == 1));
        assert_eq!(scan_result(Some(0), "[]\n", "warning: x\n"), Scan::Done(vec![]));
        // a crash: the last line of the traceback
        assert_eq!(
            scan_result(
                Some(1),
                "",
                "Traceback\n  File x\nrequests.exceptions.ConnectionError: refused\n\n"
            ),
            Scan::Failed("requests.exceptions.ConnectionError: refused".into())
        );
        assert_eq!(
            scan_result(Some(2), "", ""),
            Scan::Failed("vulnix exited with status 2".into())
        );
        assert_eq!(
            scan_result(None, "", ""),
            Scan::Failed("vulnix was killed by a signal".into())
        );
        let long = "e".repeat(500);
        match scan_result(Some(1), "", &long) {
            Scan::Failed(w) => assert_eq!(w.len(), 303),
            s => panic!("{:?}", s),
        }
    }

    #[test]
    fn grants() {
        let mut p = ProfilePermissions::default();
        p.context.filesystems = vec![
            "home:ro".into(),
            "xdg-download".into(),
            "host".into(),
            "~/.local/share".into(),
            "~/.local/share/foo".into(),
            "!home".into(),
        ];
        p.context.shared = vec!["ipc".into(), "network".into()];
        p.context.devices = vec!["dri".into(), "all".into()];
        assert_eq!(
            broad_grants(&p),
            vec![
                "filesystem=home:ro",
                "filesystem=host",
                "filesystem=~/.local/share",
                "share=network",
                "device=all"
            ]
        );
        assert!(broad_grants(&ProfilePermissions::default()).is_empty());
    }

    struct Canned {
        calls: Vec<Vec<String>>,
        results: BTreeMap<String, Scan>,
    }
    impl Scanner for Canned {
        fn scan(&mut self, outputs: &[String]) -> Scan {
            self.calls.push(outputs.to_vec());
            self.results.get(&outputs[0]).cloned().unwrap_or(Scan::Done(vec![]))
        }
    }

    #[test]
    fn per_app_grouping() {
        let vuln = parse_vulnix(FIXTURE).unwrap();
        let mut s = Canned {
            calls: vec![],
            results: BTreeMap::from([
                ("/nix/store/a".to_string(), Scan::Done(vuln.clone())),
                ("/nix/store/c".to_string(), Scan::Failed("boom".into())),
            ]),
        };
        let apps = vec![
            app("org.example.Clean", &["/nix/store/b"], &[]),
            app("org.example.Vuln", &["/nix/store/a"], &["filesystem=home"]),
            // another app ID of the same package: one scan, same findings
            app("org.example.VulnTool", &["/nix/store/a"], &[]),
            app("org.example.Broken", &["/nix/store/c"], &[]),
            app("org.example.Empty", &[], &[]),
        ];
        let mut seen = vec![];
        let rows = scan_all(apps, &mut s, &mut |a| seen.push(a.app_id.clone()));
        assert_eq!(
            s.calls,
            vec![
                vec!["/nix/store/b".to_string()],
                vec!["/nix/store/a".into()],
                vec!["/nix/store/c".into()]
            ]
        );
        assert_eq!(
            seen,
            vec!["org.example.Clean", "org.example.Vuln", "org.example.Broken"]
        );
        assert_eq!(rows[1].1, Scan::Done(vuln.clone()));
        assert_eq!(rows[2].1, Scan::Done(vuln));
        assert!(matches!(&rows[4].1, Scan::Failed(w) if w.contains("no package outputs")));
        assert_eq!(exit_code(&rows), 2);

        let text = format_text(&rows);
        let blocks: Vec<&str> = text.lines().filter(|l| l.starts_with("org.")).collect();
        // findings first (highest score), then failures, then clean apps
        assert_eq!(
            blocks,
            vec![
                "org.example.Vuln  Vuln-1.0",
                "org.example.VulnTool  VulnTool-1.0",
                "org.example.Broken  Broken-1.0",
                "org.example.Empty  Empty-1.0",
                "org.example.Clean  Clean-1.0",
            ]
        );
        assert!(text.contains(
            "org.example.Vuln  Vuln-1.0\n    grants: filesystem=home\n    2 known CVEs in 1 package:\n      \
             libfoo-1.2.3  CVE-2099-0001 (9.8) CVE-2099-0003 (5.5)\n    NOTE: known CVEs and broad grants\n"
        ));
        assert!(text.contains("org.example.VulnTool  VulnTool-1.0\n    grants: no broad grants\n    2 known CVEs"));
        assert!(text.contains("org.example.Broken  Broken-1.0\n    grants: no broad grants\n    scan failed: boom\n"));
        assert!(text.contains("org.example.Clean  Clean-1.0\n    grants: no broad grants\n    no known CVEs\n"));
        assert!(text.contains("\n5 apps scanned: 2 with known CVEs (1 of them with broad grants), 2 failed\n"));
        assert!(text.ends_with(&format!("{}\n", LIMITS)));

        let j: Value = serde_json::from_str(&format_json(&rows)).unwrap();
        assert_eq!(j["schemaVersion"], 1);
        let ids: Vec<&str> = j["apps"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a["appId"].as_str().unwrap())
            .collect();
        assert_eq!(
            ids,
            vec![
                "org.example.Broken",
                "org.example.Clean",
                "org.example.Empty",
                "org.example.Vuln",
                "org.example.VulnTool"
            ]
        );
        let v = &j["apps"][3];
        assert_eq!(v["broadGrants"], json!(["filesystem=home"]));
        assert_eq!(v["error"], Value::Null);
        assert_eq!(v["findings"][0]["name"], "libfoo-1.2.3");
        assert_eq!(
            v["findings"][0]["cves"][0],
            json!({"id": "CVE-2099-0001", "cvssv3": 9.8})
        );
        assert_eq!(j["apps"][0]["error"], "boom");
    }

    #[test]
    fn insecure_mirrors() {
        for m in [
            "http://mirror.example/nvd/",
            "http://127.evil.example/",
            "http://u@mirror.example:80/",
        ] {
            assert!(insecure_mirror(m), "{}", m);
        }
        for m in [
            "https://mirror.example/nvd/",
            "http://127.0.0.1:9/",
            "http://localhost/",
            "http://[::1]:8080/x",
        ] {
            assert!(!insecure_mirror(m), "{}", m);
        }
    }

    #[test]
    fn exit_codes() {
        let a = || app("org.a.B", &["/nix/store/a"], &[]);
        assert_eq!(exit_code(&[]), 0);
        assert_eq!(exit_code(&[(a(), Scan::Done(vec![]))]), 0);
        assert_eq!(
            exit_code(&[(a(), Scan::Done(vec![])), (a(), Scan::Failed("x".into()))]),
            1
        );
        let text = format_text(&[(a(), Scan::Done(vec![]))]);
        assert!(text.contains("\n1 app scanned: 0 with known CVEs (0 of them with broad grants), 0 failed\n"));
    }
}
