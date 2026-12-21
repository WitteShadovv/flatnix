// SPDX-License-Identifier: GPL-3.0-or-later
//
//! `flatnix run [--app-id ID] [--print-wrapper] <installable> [-- args]`
//! (docs/configuration.md, "Running a package imperatively";
//! docs/security-tradeoffs/05-what-stays-unsandboxed.md 5.7).
//!
//! The modules install, with `security.flatnix.imperativeRun.enable`, a Nix
//! file that holds the configuration's builder and global settings
//! (lib/imperative-run.nix); the command's configuration names its store
//! path (`imperativeRun`). The command
//!
//! 1. resolves that path and uses it only if it lies in the store (a file
//!    planted in the home directory is never evaluated);
//! 2. locks the flake reference with `nix flake prefetch --json`, which
//!    fetches the source and evaluates no Nix code, and looks up the NAR
//!    hashes of the file and its references with `nix path-info`;
//! 3. evaluates the file in pure mode, as `nix run` evaluates a flake:
//!    `nix eval --json --option pure-eval true --expr <fixed expression>`.
//!    The request (flake reference, prefetch result, attribute path, app
//!    ID, the file and the hashes) is JSON data in one escaped Nix string
//!    literal ([`nix_string`]), never Nix code. (`--file` would turn pure
//!    evaluation off.) Pure evaluation keeps the flake's Nix code from
//!    reading files outside the store and environment variables, and the
//!    user's nixpkgs overlays and config.nix out of the builder. It
//!    returns the wrapper's derivation and the program `nix run` would
//!    start;
//! 4. builds the derivation with `nix build --no-link --print-out-paths`;
//! 5. runs the program only if the wrapper sandboxes it: the manifest says
//!    the package was wrapped and a sandboxed group holds the program, and
//!    `bin/<program>` resolves into the wrapper itself (not into the
//!    original package). Otherwise it refuses: it never runs a program
//!    unsandboxed.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::Value;

use crate::context::is_valid_app_id;
use crate::shim::in_store_dir;
use crate::util::Error;
#[cfg(test)]
use crate::util::EXIT_USAGE;

pub const USAGE: &str = "flatnix run [--app-id ID] [--print-wrapper] <installable> [-- ARGS...]";

/// What `flatnix run` was asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    /// `--app-id`: the app ID (an override, as `apps.<name>.appId`).
    pub app_id: Option<String>,
    /// `--print-wrapper`: build, check and print the program's path; do
    /// not run it.
    pub print_only: bool,
    pub installable: String,
    /// The program's arguments (after `--`).
    pub args: Vec<OsString>,
}

fn usage(msg: impl Into<String>) -> Error {
    Error::usage(format!("{}\nusage: {}", msg.into(), USAGE))
}

/// Parse the arguments after `run`.
pub fn parse(args: &[OsString]) -> Result<Request, Error> {
    let mut app_id = None;
    let mut print_only = false;
    let mut installable = None;
    let mut i = 0;
    while i < args.len() {
        let Some(a) = args[i].to_str() else {
            return Err(usage(format!("flatnix run: argument {:?} is not valid UTF-8", args[i])));
        };
        if installable.is_some() {
            if a == "--" {
                i += 1;
                break;
            }
            return Err(usage(format!(
                "flatnix run: unexpected argument {:?}; the program's arguments follow `--`",
                a
            )));
        }
        let value = |name: &str| -> Result<Option<String>, Error> {
            if a == name {
                return match args.get(i + 1).and_then(|v| v.to_str()) {
                    Some(v) => Ok(Some(v.to_string())),
                    None => Err(usage(format!("flatnix run: {} needs a value", name))),
                };
            }
            Ok(a.strip_prefix(&format!("{}=", name)).map(str::to_string))
        };
        if let Some(v) = value("--app-id")? {
            if a == "--app-id" {
                i += 1;
            }
            if !is_valid_app_id(&v) {
                return Err(usage(format!("flatnix run: --app-id {:?} is not a valid app ID", v)));
            }
            app_id = Some(v);
        } else if a == "--print-wrapper" {
            print_only = true;
        } else if a == "--" {
            return Err(usage("flatnix run: no installable before `--`"));
        } else if a.starts_with('-') {
            return Err(usage(format!("flatnix run: unknown option {}", a)));
        } else {
            installable = Some(a.to_string());
        }
        i += 1;
    }
    let Some(installable) = installable else {
        return Err(usage(
            "flatnix run: no installable given (for example nixpkgs#hello or .#app)",
        ));
    };
    Ok(Request {
        app_id,
        print_only,
        installable,
        args: args[i.min(args.len())..].to_vec(),
    })
}

/// A flake reference and the attribute path below it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub flake_ref: String,
    pub attr_path: String,
}

/// Split `installable` at its first `#`. A flake reference that is a local
/// path (it starts with `/`, `.` or `~`) becomes absolute, so that the
/// notice names it; URL-style references (`path:./x`, `git+file:.`) are
/// resolved by `nix flake prefetch`. Raw store paths, `^outputs` and other installable
/// forms of `nix run` are refused.
pub fn split_installable(installable: &str, cwd: &Path, home: Option<&Path>) -> Result<Target, Error> {
    let (r, attr) = match installable.split_once('#') {
        Some((r, a)) => (r, a),
        None => (installable, ""),
    };
    if attr.contains('^') {
        return Err(usage(format!(
            "flatnix run: {}: output selection (^) is not supported",
            installable
        )));
    }
    if attr.starts_with('.') || attr.ends_with('.') || attr.contains("..") || attr.contains('"') {
        return Err(usage(format!(
            "flatnix run: {}: attribute path {:?} is not supported (dot-separated names only)",
            installable, attr
        )));
    }
    if r.is_empty() {
        return Err(usage(format!(
            "flatnix run: {}: no flake reference before `#` (the current directory is `.`)",
            installable
        )));
    }
    let local = r.starts_with('/') || r.starts_with('.') || r.starts_with('~');
    if !local {
        return Ok(Target {
            flake_ref: r.to_string(),
            attr_path: attr.to_string(),
        });
    }
    let p: PathBuf = if let Some(rest) = r.strip_prefix("~/") {
        match home {
            Some(h) => h.join(rest),
            None => return Err(usage(format!("flatnix run: {}: HOME is not set", installable))),
        }
    } else if r == "~" {
        match home {
            Some(h) => h.to_path_buf(),
            None => return Err(usage(format!("flatnix run: {}: HOME is not set", installable))),
        }
    } else {
        cwd.join(r)
    };
    let abs = std::fs::canonicalize(&p).map_err(|e| Error {
        code: 1,
        msg: format!("flatnix run: {}: {}", p.display(), e),
    })?;
    if abs.is_file() {
        return Err(usage(format!(
            "flatnix run: {} is a file; give the flake's directory (raw store paths and \
             Nix files are not supported)",
            abs.display()
        )));
    }
    let Some(s) = abs.to_str() else {
        return Err(usage(format!("flatnix run: {:?} is not valid UTF-8", abs)));
    };
    Ok(Target {
        flake_ref: s.to_string(),
        attr_path: attr.to_string(),
    })
}

/// The file `flatnix run` evaluates: `configured` (the command
/// configuration's `imperativeRun`) resolved by `realpath`, which must lie
/// in `store_dir`.
pub fn wrap_file(
    configured: Option<&str>,
    store_dir: &str,
    realpath: &dyn Fn(&str) -> Option<String>,
) -> Result<String, Error> {
    let Some(path) = configured else {
        return Err(Error {
            code: 1,
            msg: "flatnix run is off in this configuration; enable it with \
                  security.flatnix.imperativeRun.enable = true (docs/configuration.md, \
                  \"Running a package imperatively\")"
                .into(),
        });
    };
    let Some(real) = realpath(path) else {
        return Err(Error {
            code: 1,
            msg: format!(
                "flatnix run: {} does not exist; rebuild the configuration that enabled \
                 security.flatnix.imperativeRun.enable",
                path
            ),
        });
    };
    if !in_store_dir(store_dir, &real) {
        return Err(Error {
            code: 1,
            msg: format!(
                "flatnix run: {} resolves to {}, outside {}: not evaluated (only the file the \
                 configuration installs is)",
                path, real, store_dir
            ),
        });
    }
    Ok(real)
}

/// Options every `nix` call gets: `nix-command` and `flakes` without
/// relying on the user's nix.conf.
const NIX_FEATURES: [&str; 2] = ["--extra-experimental-features", "nix-command flakes"];

/// The `nix flake prefetch` command line that locks `flake_ref`.
pub fn prefetch_argv(flake_ref: &str) -> Vec<String> {
    let mut v: Vec<String> = NIX_FEATURES.iter().map(|s| s.to_string()).collect();
    v.extend(["flake", "prefetch", "--json", flake_ref].iter().map(|s| s.to_string()));
    v
}

/// Check what `nix flake prefetch --json` printed (an object with the
/// source's `hash`, its `storePath` and the `locked` reference) and return
/// it as compact JSON for lib/imperative-run.nix.
pub fn parse_prefetched(json: &str, store_dir: &str) -> Result<String, Error> {
    let bad = |why: &str| Error {
        code: 1,
        msg: format!("flatnix run: unexpected output of nix flake prefetch: {}", why),
    };
    let v: Value = serde_json::from_str(json.trim()).map_err(|e| bad(&e.to_string()))?;
    if !v["hash"].as_str().is_some_and(|h| !h.is_empty()) {
        return Err(bad("no hash"));
    }
    if !v["locked"].is_object() || !v["locked"]["type"].is_string() {
        return Err(bad("no locked reference"));
    }
    if !v["storePath"].as_str().is_some_and(|p| in_store_dir(store_dir, p)) {
        return Err(bad("no store path"));
    }
    Ok(v.to_string())
}

/// The `nix path-info` command line that gives the NAR hashes of `file`
/// and its closure.
pub fn path_info_argv(file: &str) -> Vec<String> {
    let mut v: Vec<String> = NIX_FEATURES.iter().map(|s| s.to_string()).collect();
    v.extend(
        ["path-info", "--json", "--recursive", file]
            .iter()
            .map(|s| s.to_string()),
    );
    v
}

/// The NAR hashes of `file` and of its direct references, from
/// `nix path-info --json --recursive` (an object keyed by path, a list
/// with `path`, or `{"info": ...}` keyed by base name, as Nix versions
/// print it). The evaluation reads these paths only by their hash.
pub fn nar_hashes(json: &str, file: &str, store_dir: &str) -> Result<serde_json::Map<String, Value>, Error> {
    let bad = |why: String| Error {
        code: 1,
        msg: format!("flatnix run: unexpected output of nix path-info: {}", why),
    };
    let v: Value = serde_json::from_str(json.trim()).map_err(|e| bad(e.to_string()))?;
    let store = store_dir.trim_end_matches('/');
    let full = |p: &str| {
        if p.starts_with('/') {
            p.to_string()
        } else {
            format!("{}/{}", store, p)
        }
    };
    let mut infos: Vec<(String, Value)> = Vec::new();
    match &v {
        Value::Object(m) if m.contains_key("info") => {
            for (k, i) in m["info"].as_object().into_iter().flatten() {
                infos.push((full(k), i.clone()));
            }
        }
        Value::Object(m) => {
            for (k, i) in m {
                infos.push((full(k), i.clone()));
            }
        }
        Value::Array(a) => {
            for i in a {
                if let Some(p) = i["path"].as_str() {
                    infos.push((full(p), i.clone()));
                }
            }
        }
        _ => return Err(bad("not an object or list".into())),
    }
    let find = |p: &str| infos.iter().find(|(k, _)| k == p).map(|(_, i)| i);
    let hash_of = |p: &str| -> Result<String, Error> {
        match find(p).and_then(|i| i["narHash"].as_str()) {
            Some(h) if !h.is_empty() => Ok(h.to_string()),
            _ => Err(bad(format!("no NAR hash of {}", p))),
        }
    };
    let mut out = serde_json::Map::new();
    out.insert(file.to_string(), Value::String(hash_of(file)?));
    let refs = find(file)
        .and_then(|i| i["references"].as_array())
        .ok_or_else(|| bad(format!("no references of {}", file)))?;
    for r in refs {
        let Some(r) = r.as_str() else {
            return Err(bad("a reference is not a string".into()));
        };
        let r = full(r);
        if !in_store_dir(store_dir, &r) {
            return Err(bad(format!("reference {} outside {}", r, store_dir)));
        }
        let h = hash_of(&r)?;
        out.insert(r, Value::String(h));
    }
    Ok(out)
}

/// `s` as a Nix string literal: `"`, `\` and `$` escaped (so neither the
/// end of the string nor an interpolation can appear), everything else
/// as is (compact JSON holds no raw control characters, and Nix takes
/// them literally anyway).
pub fn nix_string(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for c in s.chars() {
        match c {
            '"' | '\\' | '$' => {
                o.push('\\');
                o.push(c);
            }
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            _ => o.push(c),
        }
    }
    o.push('"');
    o
}

/// The request lib/imperative-run.nix (through the generated file) gets.
pub fn request_json(
    file: &str,
    hashes: serde_json::Map<String, Value>,
    t: &Target,
    prefetched: &str,
    app_id: Option<&str>,
) -> Result<String, Error> {
    let locked: Value = serde_json::from_str(prefetched).map_err(|e| Error {
        code: 1,
        msg: format!("flatnix run: {}", e),
    })?;
    Ok(serde_json::json!({
        "file": file,
        "narHashes": hashes,
        "flakeRef": t.flake_ref,
        "locked": locked,
        "attrPath": t.attr_path,
        "appId": app_id.unwrap_or(""),
    })
    .to_string())
}

/// The fixed expression around the request: fetch the generated file by
/// its NAR hash (pure evaluation reads a store path no other way) and
/// apply it to the request.
const EVAL_EXPR: &str = "let r = builtins.fromJSON REQUEST; in import (builtins.fetchTree { type = \"path\"; \
                         path = r.file; narHash = r.narHashes.${r.file}; }).outPath r";

/// The `nix eval` command line (after the program name). Pure evaluation,
/// also against a `pure-eval = false` in nix.conf.
pub fn eval_argv(request: &str) -> Vec<String> {
    let mut v: Vec<String> = NIX_FEATURES.iter().map(|s| s.to_string()).collect();
    v.extend(
        ["eval", "--json", "--option", "pure-eval", "true", "--expr"]
            .iter()
            .map(|s| s.to_string()),
    );
    v.push(EVAL_EXPR.replacen("REQUEST", &nix_string(request), 1));
    v
}

/// The `nix build` command line of the wrapper's derivation.
pub fn build_argv(drv_path: &str) -> Vec<String> {
    let mut v: Vec<String> = NIX_FEATURES.iter().map(|s| s.to_string()).collect();
    v.extend(
        ["build", "--no-link", "--print-out-paths", &format!("{}^*", drv_path)]
            .iter()
            .map(|s| s.to_string()),
    );
    v
}

/// What the evaluation returns (lib/imperative-run.nix `flatnixRun`).
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Evaluated {
    pub drv_path: String,
    pub program: String,
    pub attribute: String,
}

/// Parse and check the evaluation's output: a derivation in the store and
/// a program name that is one path component (the package sets
/// `meta.mainProgram`; `../x` must not leave `bin`).
pub fn parse_evaluated(json: &str, store_dir: &str) -> Result<Evaluated, Error> {
    let e: Evaluated = serde_json::from_str(json.trim()).map_err(|err| Error {
        code: 1,
        msg: format!("flatnix run: unexpected output of nix eval: {}", err),
    })?;
    if !in_store_dir(store_dir, &e.drv_path) || !e.drv_path.ends_with(".drv") || e.drv_path.contains('\n') {
        return Err(Error {
            code: 1,
            msg: format!("flatnix run: nix eval returned no derivation: {:?}", e.drv_path),
        });
    }
    if !is_program_name(&e.program) {
        return Err(Error {
            code: 1,
            msg: format!(
                "flatnix run: {}: the program name {:?} (meta.mainProgram) is not a file name",
                e.attribute, e.program
            ),
        });
    }
    Ok(e)
}

fn is_program_name(s: &str) -> bool {
    !s.is_empty() && s != "." && s != ".." && !s.contains('/') && !s.contains('\0') && !s.contains('\n')
}

/// The store paths `nix build --print-out-paths` printed.
pub fn parse_out_paths(stdout: &str, store_dir: &str) -> Result<Vec<String>, Error> {
    let outs: Vec<String> = stdout
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect();
    if outs.is_empty()
        || outs
            .iter()
            .any(|o| !in_store_dir(store_dir, o) || o[store_dir.len() + 1..].contains('/'))
    {
        return Err(Error {
            code: 1,
            msg: format!("flatnix run: unexpected output of nix build: {:?}", stdout),
        });
    }
    Ok(outs)
}

/// The app ID of the sandboxed group that holds `program`, from a
/// wrapper's manifest (nix-support/flatnix-manifest.json), or why the
/// wrapper does not sandbox it.
pub fn sandboxed_app_id(manifest: &str, program: &str) -> Result<String, String> {
    let m: Value = serde_json::from_str(manifest).map_err(|e| format!("unreadable manifest: {}", e))?;
    if m["decision"] != "wrapped" {
        return Err(format!(
            "the package is not wrapped ({})",
            m["reason"].as_str().unwrap_or("no reason given")
        ));
    }
    let groups = m["groups"].as_array().cloned().unwrap_or_default();
    for g in &groups {
        let has = g["bins"].as_array().is_some_and(|b| b.iter().any(|n| n == program));
        if !has {
            continue;
        }
        if let Some(r) = g.get("passthrough").filter(|r| !r.is_null()) {
            return Err(format!("{} is in a group left unsandboxed ({})", program, r));
        }
        return match g["appId"].as_str() {
            Some(id) if is_valid_app_id(id) => Ok(id.to_string()),
            _ => Err(format!("the group of {} has no app ID", program)),
        };
    }
    Err(format!("no sandboxed group holds bin/{}", program))
}

/// The program to run: `bin/<program>` of the wrapper output that carries
/// the manifest. It must resolve inside one of the wrapper's own outputs
/// (`realpath`), so a link back into the original package is refused.
/// Returns (the program's path, the app ID).
pub fn find_program(
    outs: &[String],
    program: &str,
    read: &dyn Fn(&str) -> Option<String>,
    realpath: &dyn Fn(&str) -> Option<String>,
) -> Result<(String, String), Error> {
    let fail = |msg: String| Error {
        code: 1,
        msg: format!(
            "flatnix run: {}; not running it unsandboxed (see \"Running a package imperatively\" in \
             docs/configuration.md)",
            msg
        ),
    };
    let Some((out, manifest)) = outs
        .iter()
        .find_map(|o| read(&format!("{}/nix-support/flatnix-manifest.json", o)).map(|m| (o, m)))
    else {
        return Err(fail(
            "the build has no flatnix manifest (the package was passed through)".into(),
        ));
    };
    let app_id = sandboxed_app_id(&manifest, program).map_err(fail)?;
    let bin = format!("{}/bin/{}", out, program);
    let Some(real) = realpath(&bin) else {
        return Err(fail(format!("{} does not exist", bin)));
    };
    if !outs.iter().any(|o| real.starts_with(&format!("{}/", o))) {
        return Err(fail(format!("{} resolves to {}, outside the wrapper", bin, real)));
    }
    Ok((bin, app_id))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os(v: &[&str]) -> Vec<OsString> {
        v.iter().map(OsString::from).collect()
    }

    #[test]
    fn parse_command_line() {
        let r = parse(&os(&["nixpkgs#hello"])).unwrap();
        assert_eq!(
            r,
            Request {
                app_id: None,
                print_only: false,
                installable: "nixpkgs#hello".into(),
                args: vec![]
            }
        );
        let r = parse(&os(&[
            "--app-id",
            "org.example.App",
            "--print-wrapper",
            ".#a",
            "--",
            "-x",
            "--",
            "y",
        ]))
        .unwrap();
        assert_eq!(r.app_id.as_deref(), Some("org.example.App"));
        assert!(r.print_only);
        assert_eq!(r.installable, ".#a");
        assert_eq!(r.args, os(&["-x", "--", "y"]));
        let r = parse(&os(&["--app-id=org.example.App", "x"])).unwrap();
        assert_eq!(r.app_id.as_deref(), Some("org.example.App"));
        for bad in [
            &[][..],
            &["--app-id"][..],
            &["--app-id", "not-an-id", "x"][..],
            &["--app-id=a.b", "x"][..],
            &["--bogus", "x"][..],
            &["x", "y"][..],
            &["--", "x"][..],
        ] {
            let e = parse(&os(bad)).unwrap_err();
            assert_eq!(e.code, EXIT_USAGE, "{:?}", bad);
        }
    }

    #[test]
    fn installables() {
        let dir = std::env::temp_dir().join(format!("flatnix-imperative-{}", std::process::id()));
        let flake = dir.join("flake");
        std::fs::create_dir_all(&flake).unwrap();
        std::fs::write(dir.join("file.nix"), "{}").unwrap();
        let dir = std::fs::canonicalize(&dir).unwrap();
        let abs = dir.join("flake").to_str().unwrap().to_string();
        let t = |s: &str| split_installable(s, &dir, Some(&dir));
        assert_eq!(
            t("nixpkgs#hello").unwrap(),
            Target {
                flake_ref: "nixpkgs".into(),
                attr_path: "hello".into()
            }
        );
        assert_eq!(t("github:o/r").unwrap().attr_path, "");
        assert_eq!(
            t("./flake#a.b").unwrap(),
            Target {
                flake_ref: abs.clone(),
                attr_path: "a.b".into()
            }
        );
        assert_eq!(
            t("flake#x").unwrap().flake_ref,
            "flake",
            "a bare name is a registry entry"
        );
        assert_eq!(t("~/flake").unwrap().flake_ref, abs);
        assert_eq!(t(&format!("{}#x", abs)).unwrap().flake_ref, abs);
        // `.` is the current directory, resolved
        assert_eq!(t(".#x").unwrap().flake_ref, dir.to_str().unwrap());
        for bad in [
            "#x",
            "nixpkgs#hello^out",
            "nixpkgs#.x",
            "nixpkgs#a..b",
            "./file.nix",
            "./missing",
        ] {
            assert!(t(bad).is_err(), "{}", bad);
        }
        assert!(split_installable("~/x", &dir, None).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn wrap_file_only_from_the_store() {
        let real = |m: &'static str| move |_: &str| Some(m.to_string());
        let none = |_: &str| None;
        assert!(wrap_file(None, "/nix/store", &none)
            .unwrap_err()
            .msg
            .contains("imperativeRun.enable"));
        assert!(wrap_file(Some("/etc/flatnix/wrap.nix"), "/nix/store", &none).is_err());
        let ok = wrap_file(
            Some("/etc/flatnix/wrap.nix"),
            "/nix/store",
            &real("/nix/store/abc-flatnix-wrap.nix"),
        );
        assert_eq!(ok.unwrap(), "/nix/store/abc-flatnix-wrap.nix");
        // a file planted in the home directory is never evaluated
        let planted = wrap_file(
            Some("/home/u/.local/share/flatnix/wrap.nix"),
            "/nix/store",
            &real("/home/u/x.nix"),
        );
        assert!(planted.unwrap_err().msg.contains("outside /nix/store"));
        assert!(wrap_file(Some("/x"), "/nix/store", &real("/nix/store/../etc/x")).is_err());
    }

    #[test]
    fn values_are_data_not_code() {
        let t = Target {
            flake_ref: "path:/tmp/a\"; builtins.abort \"x".into(),
            attr_path: "${x}".into(),
        };
        let mut h = serde_json::Map::new();
        h.insert("/nix/store/w-wrap.nix".into(), Value::String("sha256-a".into()));
        let req = request_json(
            "/nix/store/w-wrap.nix",
            h,
            &t,
            r#"{"hash":"sha256-x","locked":{"type":"path"}}"#,
            Some("org.example.App"),
        )
        .unwrap();
        let r: Value = serde_json::from_str(&req).unwrap();
        assert_eq!(r["flakeRef"], t.flake_ref.as_str());
        assert_eq!(r["attrPath"], "${x}");
        assert_eq!(r["appId"], "org.example.App");
        assert_eq!(r["locked"]["hash"], "sha256-x");
        let v = eval_argv(&req);
        // pure evaluation, as `nix run`: the flake's code cannot read the
        // home directory or the environment
        assert!(!v.iter().any(|s| s == "--impure" || s == "--file"));
        let i = v.iter().position(|s| s == "pure-eval").unwrap();
        assert_eq!((v[i - 1].as_str(), v[i + 1].as_str()), ("--option", "true"));
        let expr = v.last().unwrap();
        assert_eq!(v[v.len() - 2], "--expr");
        // the request is one string literal in the fixed text
        let lit = nix_string(&req);
        assert_eq!(expr.matches(&lit).count(), 1);
        assert_eq!(expr.replacen(&lit, "REQUEST", 1), EVAL_EXPR);
        assert_eq!(unnix(&lit).as_deref(), Some(req.as_str()));
        assert_eq!(
            prefetch_argv(&t.flake_ref)[2..],
            ["flake", "prefetch", "--json", t.flake_ref.as_str()]
        );
        assert_eq!(build_argv("/nix/store/a.drv").last().unwrap(), "/nix/store/a.drv^*");
    }

    /// Read a Nix string literal back as Nix does (the escapes
    /// `nix_string` writes); None if it ends early or interpolates.
    fn unnix(lit: &str) -> Option<String> {
        let inner = lit.strip_prefix('"')?.strip_suffix('"')?;
        let mut out = String::new();
        let mut it = inner.chars().peekable();
        while let Some(c) = it.next() {
            match c {
                '\\' => match it.next()? {
                    'n' => out.push('\n'),
                    'r' => out.push('\r'),
                    't' => out.push('\t'),
                    o => out.push(o),
                },
                '"' => return None,
                '$' if it.peek() == Some(&'{') => return None,
                _ => out.push(c),
            }
        }
        Some(out)
    }

    #[test]
    fn nix_string_literals() {
        for s in [
            "",
            "plain",
            "\"",
            "\\",
            "\\\"",
            "${builtins.abort \"x\"}",
            "$${x}",
            "\\${x}",
            "a\nb\tc\rd",
            "''${x}''",
            "\u{1F600} é",
            r#"{"a":"\"; abort \"\\${x}"}"#,
        ] {
            assert_eq!(
                unnix(&nix_string(s)).as_deref(),
                Some(s),
                "{:?} -> {}",
                s,
                nix_string(s)
            );
        }
        assert_eq!(nix_string("a\"$\\"), r#""a\"\$\\""#);
    }

    #[test]
    fn nar_hashes_of_the_file_and_its_references() {
        let f = "/nix/store/w-wrap.nix";
        let by_path = serde_json::json!({
            f: {"narHash": "sha256-w", "references": ["/nix/store/n-source", "/nix/store/s-settings.json"]},
            "/nix/store/n-source": {"narHash": "sha256-n", "references": []},
            "/nix/store/s-settings.json": {"narHash": "sha256-s", "references": ["/nix/store/t-tool"]},
            "/nix/store/t-tool": {"narHash": "sha256-t", "references": []},
        });
        let h = nar_hashes(&by_path.to_string(), f, "/nix/store").unwrap();
        assert_eq!(h.len(), 3);
        assert_eq!(h["/nix/store/n-source"], "sha256-n");
        assert!(!h.contains_key("/nix/store/t-tool"));
        // older Nix: a list with `path`
        let list = serde_json::json!([
            {"path": f, "narHash": "sha256-w", "references": ["/nix/store/n-source"]},
            {"path": "/nix/store/n-source", "narHash": "sha256-n", "references": []},
        ]);
        assert_eq!(nar_hashes(&list.to_string(), f, "/nix/store").unwrap().len(), 2);
        // --json-format 2: base names under `info`
        let v2 = serde_json::json!({"info": {
            "w-wrap.nix": {"narHash": "sha256-w", "references": ["n-source"]},
            "n-source": {"narHash": "sha256-n", "references": []},
        }, "storeDir": "/nix/store", "version": 2});
        assert_eq!(
            nar_hashes(&v2.to_string(), f, "/nix/store").unwrap()["/nix/store/n-source"],
            "sha256-n"
        );
        for bad in [
            "not json".to_string(),
            serde_json::json!({f: {"references": []}}).to_string(),
            serde_json::json!({f: {"narHash": "sha256-w", "references": ["/nix/store/missing"]}}).to_string(),
            serde_json::json!({f: {"narHash": "sha256-w", "references": ["/tmp/x"]}}).to_string(),
            serde_json::json!({f: {"narHash": "sha256-w"}}).to_string(),
        ] {
            assert!(nar_hashes(&bad, f, "/nix/store").is_err(), "{}", bad);
        }
    }

    #[test]
    fn prefetch_output() {
        let ok = r#"{"hash":"sha256-x","locked":{"type":"path","path":"/p"},"storePath":"/nix/store/abc-source"}"#;
        let v: Value = serde_json::from_str(&parse_prefetched(ok, "/nix/store").unwrap()).unwrap();
        assert_eq!(v["locked"]["path"], "/p");
        for bad in [
            "not json",
            r#"{"locked":{"type":"path"},"storePath":"/nix/store/abc-source"}"#,
            r#"{"hash":"sha256-x","storePath":"/nix/store/abc-source"}"#,
            r#"{"hash":"sha256-x","locked":{"type":"path"},"storePath":"/tmp/abc"}"#,
        ] {
            assert!(parse_prefetched(bad, "/nix/store").is_err(), "{}", bad);
        }
    }

    #[test]
    fn evaluation_output() {
        let ok = r#"{"drvPath":"/nix/store/abc-x.drv","program":"x","attribute":"packages.x86_64-linux.default"}"#;
        assert_eq!(parse_evaluated(ok, "/nix/store").unwrap().program, "x");
        for (drv, prog) in [
            ("/nix/store/abc-x.drv", "../x"),
            ("/nix/store/abc-x.drv", ""),
            ("/nix/store/abc-x.drv", "a/b"),
            ("/tmp/abc-x.drv", "x"),
            ("/nix/store/abc-x", "x"),
        ] {
            let j = serde_json::json!({"drvPath": drv, "program": prog, "attribute": "a"}).to_string();
            assert!(parse_evaluated(&j, "/nix/store").is_err(), "{} {}", drv, prog);
        }
        assert!(parse_evaluated("not json", "/nix/store").is_err());
        assert_eq!(
            parse_out_paths("/nix/store/a-x\n/nix/store/b-x-man\n", "/nix/store").unwrap(),
            vec!["/nix/store/a-x", "/nix/store/b-x-man"]
        );
        for bad in ["", "/tmp/a\n", "/nix/store/a/b\n"] {
            assert!(parse_out_paths(bad, "/nix/store").is_err(), "{:?}", bad);
        }
    }

    #[test]
    fn only_a_sandboxed_program_runs() {
        let m = |decision: &str, groups: Value| {
            serde_json::json!({"decision": decision, "reason": null, "groups": groups}).to_string()
        };
        let wrapped = m(
            "wrapped",
            serde_json::json!([{"appId": "org.flatnix.run.x", "bins": ["x", "y"]}]),
        );
        assert_eq!(sandboxed_app_id(&wrapped, "x").unwrap(), "org.flatnix.run.x");
        assert!(sandboxed_app_id(&wrapped, "z").is_err());
        let passed = serde_json::json!({"decision": "passthrough", "reason": "fhs-disabled", "groups": []}).to_string();
        assert!(sandboxed_app_id(&passed, "x").unwrap_err().contains("fhs-disabled"));
        let group_passed = m(
            "wrapped",
            serde_json::json!([{"appId": null, "bins": ["x"], "passthrough": "desktop-component"}]),
        );
        assert!(sandboxed_app_id(&group_passed, "x")
            .unwrap_err()
            .contains("unsandboxed"));

        let outs = vec!["/nix/store/w-x".to_string(), "/nix/store/w-x-man".to_string()];
        let read = |p: &str| (p == "/nix/store/w-x/nix-support/flatnix-manifest.json").then(|| wrapped.clone());
        let inside = |p: &str| Some(p.to_string());
        let (bin, id) = find_program(&outs, "x", &read, &inside).unwrap();
        assert_eq!(
            (bin.as_str(), id.as_str()),
            ("/nix/store/w-x/bin/x", "org.flatnix.run.x")
        );
        // bin/x links back into the original package
        let original = |_: &str| Some("/nix/store/orig-x/bin/x".to_string());
        assert!(find_program(&outs, "x", &read, &original)
            .unwrap_err()
            .msg
            .contains("outside the wrapper"));
        // no manifest: a passthrough output links to the original
        assert!(find_program(&outs, "x", &|_| None, &inside)
            .unwrap_err()
            .msg
            .contains("no flatnix manifest"));
        assert!(find_program(&outs, "x", &read, &|_| None).is_err());
    }
}
