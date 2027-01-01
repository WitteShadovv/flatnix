// SPDX-License-Identifier: GPL-3.0-or-later
//
//! Apps that a launcher fetches and sandboxes at their first start
//! (docs/architecture.md 6.15). No app index has them: the modules list
//! their launchers (modules/app-index.nix `deferred`), and each entry names
//! a recipe in the store. Nix says which store paths a recipe leads to. That
//! only evaluates: nothing is built, fetched or written to the store.
//! flatnix-migrate reads the same lists by the same rules.
//!
//! A list counts only if it resolves into the store, like an app index, and
//! every path taken from it or from Nix must be a store path. A list or an
//! entry that is broken is left out with a warning.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::process::Stdio;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::context;
use crate::run::host::host_nix_command;
use crate::shim::{self, Lookup};
use crate::util;

/// For all evaluations of one call together.
const NIX_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_ANSWER: u64 = 16 * 1024 * 1024;
const MAX_APP_ID_FILE: u64 = 4096;
/// Characters of an error of Nix that are shown.
const MAX_ERROR: usize = 300;

/// Where the lists are and what evaluates the recipes.
#[derive(Debug, Clone, Copy)]
pub struct Source<'a> {
    /// The lists, in order. Missing files are skipped.
    pub lists: &'a [String],
    pub store_dir: &'a str,
    /// The absolute path of nix-instantiate.
    pub nix_instantiate: &'a str,
}

impl Source<'_> {
    /// Check the paths of a configuration.
    pub fn check(&self) -> Result<(), &'static str> {
        if self.lists.iter().any(|l| !l.starts_with('/')) {
            return Err("deferred must be absolute");
        }
        if !self.lists.is_empty() && !self.nix_instantiate.starts_with('/') {
            return Err("nixInstantiate must be absolute");
        }
        Ok(())
    }
}

/// Why an app has no sandbox to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Missing {
    /// Its launcher has not made it yet, or it was garbage collected.
    NotStarted,
    /// It could not be looked up.
    Unknown(String),
    /// Launchers of one list have the app with different sandboxes. None of
    /// them is chosen.
    Conflict(String),
}

/// An app of a list that has no sandbox (yet).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Waiting {
    /// What messages call it: a name the commands take.
    pub label: String,
    /// The name and pname of its package, if the list knows it.
    pub package: Option<String>,
    pub pname: Option<String>,
    /// The app ID that evaluation expects. Only the sandbox has the real one.
    pub app_id: Option<String>,
    pub names: BTreeSet<String>,
    pub missing: Missing,
}

impl Waiting {
    /// The version in the package's name.
    pub fn version(&self) -> Option<&str> {
        self.package
            .as_deref()?
            .strip_prefix(self.pname.as_deref()?)?
            .strip_prefix('-')
            .filter(|v| !v.is_empty())
    }

    /// One word for the state, in the place of `inspect::INSTALLATION`.
    pub fn state(&self) -> &'static str {
        match self.missing {
            Missing::NotStarted => "not-started",
            Missing::Unknown(_) | Missing::Conflict(_) => "unknown",
        }
    }

    /// Why there is nothing to show or run, and what to do.
    pub fn message(&self) -> String {
        match &self.missing {
            Missing::NotStarted => format!(
                "{} has no flatnix sandbox on this machine yet. Its launcher makes it when the app starts, \
                 also after an update or a garbage collection. Start the app once and try again",
                self.label
            ),
            Missing::Unknown(e) | Missing::Conflict(e) => {
                format!("the flatnix sandbox of {} cannot be looked up: {}", self.label, e)
            }
        }
    }
}

/// The sandbox of an app of a list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ready {
    pub profile: String,
    /// The names it has in the lists.
    pub names: BTreeSet<String>,
}

/// The apps of the lists.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Apps {
    pub ready: BTreeMap<String, Ready>,
    pub waiting: Vec<Waiting>,
}

/// An entry of a list, and what is known about its app.
struct Entry {
    recipe: String,
    /// Tells the sandboxes of the entries apart (modules/findings.nix
    /// deferredApps `sandbox`). `None`: like no other recipe's.
    sandbox: Option<String>,
    /// The index of its section.
    section: usize,
    /// `app.app_id` as the list has it.
    expected: Option<String>,
    /// The profile, once the app has started. `app.app_id` is the real one
    /// then.
    profile: Option<String>,
    app: Waiting,
}

impl Entry {
    /// Whether `o` is a launcher of the same app: one with its app ID, or
    /// with the expected one while the real one of either is not known. An
    /// entry that expects none goes by the name of its package.
    fn same_app(&self, o: &Entry) -> bool {
        if self.recipe == o.recipe {
            return true;
        }
        match (&self.app.app_id, &o.app.app_id) {
            (Some(a), Some(b)) => {
                let both_real = self.profile.is_some() && o.profile.is_some();
                a == b || !both_real && self.expected.is_some() && self.expected == o.expected
            }
            _ => self.app.label == o.app.label,
        }
    }

    /// Take in `o`, a later launcher of the same app. The first section that
    /// has an app decides, also while the app has not started there.
    fn join(&mut self, o: Entry) {
        if self.profile.is_none() && (o.profile.is_some() || self.app.app_id.is_none()) {
            self.app.app_id.clone_from(&o.app.app_id);
        }
        if self.section != o.section {
            return;
        }
        if self.recipe != o.recipe && (self.sandbox.is_none() || self.sandbox != o.sandbox) {
            // two packages with one app ID: never guessed, whichever started
            self.profile = None;
            let [a, b] = [&self.app, &o.app].map(|a| a.package.as_ref().unwrap_or(&a.label));
            self.app.missing = Missing::Conflict(match &self.app.app_id {
                Some(id) => format!("{} and {} have the app ID {} and different sandboxes", a, b, id),
                None => format!("{} and {} are one app with different sandboxes", a, b),
            });
        }
        self.app.names.extend(o.app.names);
    }
}

fn is_store_path(store_dir: &str, p: &str) -> bool {
    let Some(name) = p
        .strip_prefix(store_dir.trim_end_matches('/'))
        .and_then(|r| r.strip_prefix('/'))
    else {
        return false;
    };
    let b = name.as_bytes();
    b.len() > 33
        && b[..32].iter().all(|c| c.is_ascii_digit() || c.is_ascii_lowercase())
        && b[32] == b'-'
        && b[33..]
            .iter()
            .all(|c| c.is_ascii_alphanumeric() || b"+._?=-".contains(c))
}

fn entry(store_dir: &str, section: usize, v: &Value) -> Option<Entry> {
    // printed in a row of `list`
    let text = |v: Option<&Value>| {
        v.and_then(Value::as_str)
            .filter(|s| !s.is_empty() && !s.contains(util::hides_text))
            .map(str::to_string)
    };
    let recipe = text(v.get("recipe")).filter(|r| is_store_path(store_dir, r))?;
    let package = v.get("package");
    let name = text(v.get("name"));
    let pname = text(package.and_then(|p| p.get("pname")));
    let package = text(package.and_then(|p| p.get("name")));
    let label = pname
        .clone()
        .or_else(|| name.clone())
        .unwrap_or_else(|| recipe.rsplit('/').next().unwrap_or(&recipe).to_string());
    let names = [name, package.clone(), pname.clone(), text(v.get("program"))]
        .into_iter()
        .flatten()
        .collect();
    let app_id = text(v.get("appId")).filter(|i| context::is_valid_app_id(i));
    Some(Entry {
        recipe,
        sandbox: text(v.get("sandbox")),
        section,
        expected: app_id.clone(),
        profile: None,
        app: Waiting {
            label,
            package,
            pname,
            app_id,
            names,
            missing: Missing::NotStarted,
        },
    })
}

/// The entries of the sections that count for `user`, in order: each list's
/// section of the user, then its `apps`.
fn entries(src: &Source, user: Option<&str>, warn: &mut dyn FnMut(String)) -> Vec<Entry> {
    let mut found = vec![];
    let mut n = 0;
    for path in src.lists {
        let Some(data) = shim::read_store_file(src.store_dir, "list of deferred apps", path, warn) else {
            continue;
        };
        let list: Value = match serde_json::from_str(&data) {
            Ok(v) => v,
            Err(e) => {
                warn(format!("list of deferred apps {} is invalid: {}. Ignored", path, e));
                continue;
            }
        };
        if list.get("schemaVersion").and_then(Value::as_u64) != Some(1) {
            warn(format!(
                "list of deferred apps {}: unsupported schemaVersion. Ignored",
                path
            ));
            continue;
        }
        let own = user.and_then(|u| list.get("users")?.get(u));
        for section in [own, list.get("apps")].into_iter().flatten() {
            n += 1;
            let Some(section) = section.as_array() else {
                warn(format!(
                    "list of deferred apps {}: a section is not a list. Ignored",
                    path
                ));
                continue;
            };
            found.extend(section.iter().filter_map(|e| entry(src.store_dir, n, e)));
        }
    }
    found
}

/// What a recipe leads to: the store path that exists once the app has
/// started, and the outputs of the app's wrapper.
type Launch = (String, Vec<String>);

/// Recipes for one run of Nix. More could pass the limit for the arguments
/// of a program.
const MAX_RECIPES: usize = 200;

/// What Nix says about each recipe.
type Answers = Vec<Result<Launch, String>>;

/// Why Nix stopped.
enum NixError {
    /// It refused the next recipe. The ones after it may be fine.
    Refused(String),
    /// It does not work.
    Broken(String),
}

/// Evaluate `recipes` with nix-instantiate, which reads the system's
/// configuration only. It prints one answer after the other, so the
/// answers before a refused recipe are there too.
fn evaluate(src: &Source, recipes: &[&str], deadline: Instant) -> Result<Answers, (Answers, NixError)> {
    let nix = src.nix_instantiate;
    let broken = |e: String| (vec![], NixError::Broken(e));
    let mut cmd = host_nix_command(nix);
    cmd.args(["--eval", "--strict", "--json"]);
    for (option, value) in [
        ("substitute", "false"),
        ("allow-import-from-derivation", "false"),
        ("pure-eval", "false"),
        ("restrict-eval", "false"),
    ] {
        cmd.args(["--option", option, value]);
    }
    let mut child = cmd
        .arg("-E")
        // is_store_path: the paths hold nothing that a Nix string would expand
        .args(recipes.iter().map(|r| {
            format!(
                "let f = \"{}/launch.nix\"; l = import f; in if builtins.pathExists f then \
                 {{ launch = l.outPath or null; wrapper = l.wrapperOutputs or null; }} else null",
                r
            )
        }))
        .env_remove("NIX_PATH")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| broken(format!("{}: {}", nix, e)))?;
    fn reader(from: Option<impl Read + Send + 'static>) -> std::thread::JoinHandle<Vec<u8>> {
        std::thread::spawn(move || {
            let mut v = vec![];
            if let Some(f) = from {
                let _ = f.take(MAX_ANSWER).read_to_end(&mut v);
            }
            v
        })
    }
    let (out, err) = (reader(child.stdout.take()), reader(child.stderr.take()));
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
            r => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(broken(match r {
                    Err(e) => format!("{}: {}", nix, e),
                    _ => format!("{} did not answer", nix),
                }));
            }
        }
    };
    let (out, err) = (out.join().unwrap_or_default(), err.join().unwrap_or_default());
    let path = |v: &Value| {
        v.as_str()
            .filter(|p| is_store_path(src.store_dir, p))
            .map(str::to_string)
    };
    let launch = |v: Value| match (&v, &v["launch"], &v["wrapper"]) {
        (Value::Null, ..) => Err("its recipe has no launch.nix".to_string()),
        (_, Value::Null, _) | (.., Value::Null) => Err("its recipe names no wrapper".to_string()),
        (_, launch, wrapper) => path(launch)
            .zip(
                wrapper
                    .as_array()
                    .and_then(|w| w.iter().map(path).collect::<Option<_>>()),
            )
            .ok_or_else(|| format!("{} gave an unexpected answer", nix)),
    };
    let answers: Vec<Value> = serde_json::Deserializer::from_slice(&out)
        .into_iter()
        .map_while(Result::ok)
        .collect();
    let complete = answers.len() == recipes.len();
    if status.success() != complete || answers.len() > recipes.len() {
        return Err(broken(format!("{} gave an unexpected answer", nix)));
    }
    let answers = answers.into_iter().map(launch).collect();
    if complete {
        return Ok(answers);
    }
    let err = String::from_utf8_lossy(&err);
    let lines = || err.lines().map(str::trim).filter(|l| !l.is_empty());
    let last = lines()
        .rfind(|l| l.starts_with("error: "))
        .or_else(|| lines().next_back());
    let refused = last.map_or_else(
        || format!("{} failed", nix),
        // a recipe can put any text into it
        |l| util::one_line(&l.chars().take(MAX_ERROR).collect::<String>()),
    );
    Err((answers, NixError::Refused(refused)))
}

/// Evaluate all `recipes`. After one that Nix refuses, the ones behind it
/// are asked for again, so that a broken recipe hides no other app.
fn launches(src: &Source, recipes: &[&str], deadline: Instant) -> Answers {
    let mut found = vec![];
    while found.len() < recipes.len() {
        let rest = &recipes[found.len()..];
        match evaluate(src, &rest[..rest.len().min(MAX_RECIPES)], deadline) {
            Ok(answers) => found.extend(answers),
            Err((answers, NixError::Refused(e))) => {
                found.extend(answers);
                found.push(Err(e));
            }
            Err((_, NixError::Broken(e))) => found.resize(recipes.len(), Err(e)),
        }
    }
    found
}

/// The app ID and profile of the wrapper that a launcher made, `None` if it
/// is not there.
type Sandbox = Result<Option<(String, String)>, String>;

/// Look for the wrapper of a recipe. The caller checks the profile
/// (`shim::check_profile`).
fn sandbox(store_dir: &str, (launch, outputs): &Launch) -> Sandbox {
    if util::lstat(launch).is_none() {
        return Ok(None);
    }
    let id = util::realpath(&format!("{}/app-id", launch))
        .filter(|p| shim::in_store_dir(store_dir, p) && util::is_regular(p))
        .and_then(|p| {
            let mut s = String::new();
            let f = std::fs::File::open(p).ok()?;
            f.take(MAX_APP_ID_FILE).read_to_string(&mut s).ok()?;
            Some(s.trim().to_string())
        })
        .filter(|id| context::is_valid_app_id(id))
        .ok_or_else(|| format!("{} has no valid app ID", launch))?;
    let profile = outputs
        .iter()
        .map(|o| format!("{}/share/flatnix/{}.profile.json", o, id))
        .find(|p| util::lstat(p).is_some())
        .ok_or_else(|| format!("its wrapper has no profile of {}", id))?;
    Ok(Some((id, profile)))
}

impl Apps {
    /// The apps that the lists have for `user`. Nix runs only if there are
    /// any.
    pub fn load(src: &Source, user: Option<&str>, warn: &mut dyn FnMut(String)) -> Apps {
        let mut entries = entries(src, user, warn);
        let recipes: BTreeSet<String> = entries.iter().map(|e| e.recipe.clone()).collect();
        let recipes: Vec<&str> = recipes.iter().map(String::as_str).collect();
        let mut apps = Apps::default();
        if recipes.is_empty() {
            return apps;
        }
        let found: BTreeMap<&str, Sandbox> = recipes
            .iter()
            .copied()
            .zip(launches(src, &recipes, Instant::now() + NIX_TIMEOUT))
            .map(|(r, l)| (r, l.and_then(|l| sandbox(src.store_dir, &l))))
            .collect();
        for e in &mut entries {
            match &found[e.recipe.as_str()] {
                Ok(Some((id, profile))) => {
                    e.app.app_id = Some(id.clone());
                    e.profile = Some(profile.clone());
                }
                Ok(None) => {}
                Err(m) => e.app.missing = Missing::Unknown(m.clone()),
            }
        }
        // what is known best first: it speaks for the others of its section
        entries.sort_by_key(|e| (e.section, e.profile.is_none(), e.app.missing != Missing::NotStarted));
        let mut launchers: Vec<Entry> = vec![];
        for e in entries {
            match launchers.iter_mut().find(|l| l.same_app(&e)) {
                Some(l) => l.join(e),
                None => launchers.push(e),
            }
        }
        let mut problems: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for Entry { profile, app, .. } in launchers {
            match (profile, app) {
                (
                    Some(profile),
                    Waiting {
                        app_id: Some(id),
                        names,
                        ..
                    },
                ) => {
                    apps.ready.insert(id, Ready { profile, names });
                }
                (_, app) => {
                    if let Missing::Unknown(m) | Missing::Conflict(m) = &app.missing {
                        problems.entry(m.clone()).or_default().push(app.label.clone());
                    }
                    apps.waiting.push(app);
                }
            }
        }
        for (m, labels) in problems {
            warn(format!(
                "cannot look up the flatnix sandbox of {}: {}",
                labels.join(", "),
                m
            ));
        }
        apps.waiting
            .sort_by(|a, b| (&a.label, &a.app_id).cmp(&(&b.label, &b.app_id)));
        apps
    }

    /// The sandbox of `app_id`, by the rules of `shim::lookup_in`.
    pub fn lookup(&self, store_dir: &str, app_id: &str) -> Lookup {
        if let Some(r) = self.ready.get(app_id) {
            return shim::check_profile(store_dir, app_id, &r.profile);
        }
        match self.waiting.iter().find(|w| w.app_id.as_deref() == Some(app_id)) {
            Some(w) if matches!(w.missing, Missing::Conflict(_)) => Lookup::Refused(w.message()),
            _ => Lookup::NotFlatnix,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const S: &str = "/nix/store";
    const RECIPE: &str = "/nix/store/0000000000000000000000000000000r-recipe";

    #[test]
    fn store_paths() {
        assert!(is_store_path(S, RECIPE));
        assert!(is_store_path("/nix/store/", RECIPE));
        for p in [
            "/nix/store",
            "/nix/store/",
            "/nix/store/0000000000000000000000000000000r-",
            "/nix/store/0000000000000000000000000000000r-a/b",
            "/nix/store/0000000000000000000000000000000r-${x}",
            "/nix/store/0000000000000000000000000000000r-a\"",
            "/nix/store/../0000000000000000000000000000000r-a",
            "/nix/storex/0000000000000000000000000000000r-a",
            "/home/0000000000000000000000000000000r-a",
        ] {
            assert!(!is_store_path(S, p), "{}", p);
        }
    }

    #[test]
    fn nix_that_hangs_is_stopped() {
        use std::os::unix::fs::PermissionsExt;
        let nix = std::env::temp_dir().join(format!("flatnix-deferred-hangs-{}", std::process::id()));
        std::fs::write(&nix, "#!/bin/sh\nwhile :; do :; done\n").unwrap();
        std::fs::set_permissions(&nix, std::fs::Permissions::from_mode(0o755)).unwrap();
        let src = Source {
            lists: &[],
            store_dir: S,
            nix_instantiate: nix.to_str().unwrap(),
        };
        let start = Instant::now();
        let found = loop {
            let r = launches(&src, &[RECIPE, RECIPE], Instant::now() + Duration::from_millis(100));
            // ETXTBSY: another test's child still has the script open
            if !matches!(&r[0], Err(e) if e.contains("busy")) {
                break r;
            }
        };
        let _ = std::fs::remove_file(&nix);
        assert_eq!(found.len(), 2);
        for f in found {
            assert!(f.unwrap_err().ends_with("did not answer"));
        }
        assert!(start.elapsed() < Duration::from_secs(20));
    }

    #[test]
    fn entries_keep_what_is_valid() {
        let e = entry(
            S,
            0,
            &json!({
                "name": "player", "package": { "name": "vid-1.2-rc1", "pname": "vid" },
                "program": "vidplay", "appId": "org.example.Vid", "recipe": RECIPE, "later": 1,
            }),
        )
        .unwrap();
        assert_eq!(e.app.label, "vid");
        assert_eq!(e.app.version(), Some("1.2-rc1"));
        assert_eq!(e.app.app_id.as_deref(), Some("org.example.Vid"));
        assert_eq!(
            e.app.names.iter().map(String::as_str).collect::<Vec<_>>(),
            ["player", "vid", "vid-1.2-rc1", "vidplay"]
        );
        let e = entry(
            S,
            0,
            &json!({ "name": "a\tb", "package": null, "program": 3, "appId": "x", "recipe": RECIPE }),
        )
        .unwrap();
        assert_eq!(e.app.label, "0000000000000000000000000000000r-recipe");
        assert!(e.app.names.is_empty() && e.app.app_id.is_none() && e.app.version().is_none());
        for bad in [json!(null), json!("x"), json!({}), json!({ "recipe": "/etc/x" })] {
            assert!(entry(S, 0, &bad).is_none(), "{}", bad);
        }
    }
}
