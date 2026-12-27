// SPDX-License-Identifier: GPL-3.0-or-later
//
// The apps that a launcher sandboxes at their first start (deferred.rs) in
// `flatnix list`, `flatnix info` and the `flatpak` shim, before and after
// that start, and with a broken list, recipe or Nix. A fake store, a
// throwaway HOME, and a script in the place of nix-instantiate that knows
// what the recipes lead to; no app is started.

mod common;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::{json, Value};

const FLATNIX: &str = env!("CARGO_BIN_EXE_flatnix");
const SHIM: &str = env!("CARGO_BIN_EXE_flatpak-shim");
const EXAMPLE: &str = include_str!("../../docs/examples/org.gnome.TextEditor.profile.json");

/// As in shim_cli.rs: no fork while a script is open for writing.
static FORK: std::sync::RwLock<()> = std::sync::RwLock::new(());

struct Dir(PathBuf);
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn script(p: &Path, body: &str) {
    let _g = FORK.write().unwrap_or_else(|e| e.into_inner());
    std::fs::write(p, format!("#!/bin/sh\n{}", body)).unwrap();
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// A store with the installed app org.example.App, and lists of apps that
/// a launcher sandboxes at their first start.
struct Fixture {
    dir: Dir,
    /// The entries of the list's `apps`.
    entries: Vec<Value>,
    /// The cases of the nix-instantiate script.
    cases: String,
}

impl Fixture {
    /// None where the scripts cannot run.
    fn new(name: &str) -> Option<Fixture> {
        if !Path::new("/bin/sh").exists() {
            common::skip("no /bin/sh");
            return None;
        }
        let d = std::env::temp_dir().join(format!("flatnix-deferred-cli-{}-{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        for s in ["home/.config/autostart", "rt"] {
            std::fs::create_dir_all(d.join(s)).unwrap();
        }
        let f = Fixture {
            dir: Dir(std::fs::canonicalize(&d).unwrap()),
            entries: vec![],
            cases: String::new(),
        };
        let profile = f.profile('a', "org.example.App", "example");
        f.store_file(
            "i-index",
            &json!({ "schemaVersion": 1, "apps": { "org.example.App": profile } }),
        );
        Some(f)
    }

    fn d(&self, rel: &str) -> PathBuf {
        self.dir.0.join(rel)
    }

    /// `<store>/<hash of c>-<name>`
    fn store(&self, c: char, name: &str) -> String {
        let hash = c.to_string().repeat(32);
        format!("{}/{}-{}", self.d("store").display(), hash, name)
    }

    fn store_file(&self, name: &str, v: &Value) -> String {
        let p = self.store('0', name);
        std::fs::create_dir_all(self.d("store")).unwrap();
        std::fs::write(&p, v.to_string()).unwrap();
        p
    }

    /// The wrapper of `id` with the package `<pname>-51.0`: its profile.
    fn profile(&self, c: char, id: &str, pname: &str) -> String {
        let dir = format!("{}/share/flatnix", self.store(c, "wrapper"));
        std::fs::create_dir_all(&dir).unwrap();
        let mut v: Value = serde_json::from_str(EXAMPLE).unwrap();
        v["appId"] = json!(id);
        v["match"]["package"]["pname"] = json!(pname);
        v["match"]["package"]["name"] = json!(format!("{}-51.0", pname));
        v["command"]["binaries"] = json!({ pname: format!("/nix/store/{}-x/bin/{}", "0".repeat(32), pname) });
        let p = format!("{}/{}.profile.json", dir, id);
        std::fs::write(&p, v.to_string()).unwrap();
        p
    }

    /// An app whose recipe leads to the wrapper of `c`. Not started yet.
    fn app(&mut self, c: char, pname: &str, expected: Option<&str>) {
        let recipe = self.store(c, "recipe");
        self.entries.push(json!({
            "name": format!("{}-launcher", pname),
            "package": { "name": format!("{}-1.2", pname), "pname": pname },
            "program": format!("{}-bin", pname), "appId": expected, "recipe": recipe,
        }));
        let answer = json!({ "launch": self.store(c, "launch"), "wrapper": [self.store(c, "wrapper-doc"), self.store(c, "wrapper")] });
        self.cases += &format!("*'{}'*) printf '%s' \"$sep\" '{}'; sep=, ;;\n", recipe, answer);
    }

    /// The first start of the app of `c`: its wrapper has the ID `id`.
    fn start(&self, c: char, id: &str, pname: &str) -> String {
        let launch = self.store(c, "launch");
        std::fs::create_dir_all(&launch).unwrap();
        std::fs::write(format!("{}/app-id", launch), format!("{}\n", id)).unwrap();
        self.profile(c, id, pname)
    }

    /// A recipe that Nix refuses.
    fn broken(&mut self, c: char, pname: &str) {
        self.app(c, pname, None);
        self.cases = format!(
            "*'{}'*) echo 'error: no such launch' >&2; exit 1 ;;\n{}",
            self.store(c, "recipe"),
            self.cases
        );
    }

    fn list(&self) -> String {
        self.store_file(
            "d-deferred",
            &json!({ "schemaVersion": 1, "apps": self.entries, "users": {} }),
        )
    }

    /// nix-instantiate: logs its arguments and environment and answers each
    /// recipe of the expression in order.
    fn nix(&self) -> String {
        let p = self.d("nix-instantiate");
        script(
            &p,
            &format!(
                "printf '%s\\n' \"$*\" \"config=$NIX_CONFIG|$NIX_PATH|$NIX_USER_CONF_FILES\" >> {log}\n\
                 for expr; do :; done\nset -f\nsep=\nprintf '['\n\
                 for word in $expr; do case \"$word\" in\n{cases}esac; done\nprintf ']'\n",
                log = self.d("nix.log").display(),
                cases = self.cases
            ),
        );
        p.to_str().unwrap().to_string()
    }

    /// Whether Nix ran since the last call.
    fn nix_ran(&self) -> Option<String> {
        let log = std::fs::read_to_string(self.d("nix.log")).ok();
        let _ = std::fs::remove_file(self.d("nix.log"));
        log
    }

    fn output(&self, bin: &str, cfg: Value, args: &[&str]) -> Output {
        let path = self.d(if bin == SHIM { "shim.json" } else { "flatnix.json" });
        std::fs::write(&path, cfg.to_string()).unwrap();
        let _g = FORK.read().unwrap_or_else(|e| e.into_inner());
        Command::new(bin)
            .arg(format!("--flatnix-config={}", path.display()))
            .arg("--")
            .args(args)
            .env_clear()
            .env("PATH", "")
            .env("HOME", self.d("home"))
            .env("XDG_RUNTIME_DIR", self.d("rt"))
            .env("XDG_DATA_HOME", self.d("home/.local/share"))
            .env("XDG_CONFIG_HOME", self.d("home/.config"))
            .env("XDG_CONFIG_DIRS", self.d("etc-xdg"))
            .env("XDG_DATA_DIRS", self.d("share"))
            .env("FLATPAK_USER_DIR", self.d("fp-user"))
            .env("FLATPAK_SYSTEM_DIR", self.d("fp-sys"))
            .env("NIX_CONFIG", "plugin-files = /x")
            .env("NIX_PATH", "nixpkgs=/x")
            .output()
            .unwrap()
    }

    fn config(&self, lists: &[&str]) -> Value {
        json!({
            "schemaVersion": 1, "indexes": [self.store('0', "i-index")], "storeDir": self.d("store"),
            "deferred": lists, "nixInstantiate": self.nix(),
        })
    }

    /// `flatnix <args>` with the list of the fixture's entries.
    fn flatnix(&self, args: &[&str]) -> Output {
        self.output(FLATNIX, self.config(&[&self.list()]), args)
    }

    /// `flatpak <args>`; `real` is a real flatpak.
    fn shim(&self, real: Option<&Path>, args: &[&str]) -> Output {
        let run = self.d("flatnix-run");
        script(&run, &format!("echo \"$@\" > {}\n", self.d("run.argv").display()));
        let mut cfg = self.config(&[&self.list()]);
        cfg["flatnixRun"] = json!(run);
        cfg["realFlatpak"] = json!(real);
        cfg["fallbackDirs"] = json!([]);
        self.output(SHIM, cfg, args)
    }

    /// What the shim ran since the last call (`run`: flatnix-run, `real`:
    /// the real flatpak).
    fn ran(&self, what: &str) -> Option<String> {
        let p = self.d(&format!("{}.argv", what));
        let s = std::fs::read_to_string(&p).ok();
        let _ = std::fs::remove_file(p);
        s.map(|s| s.trim().to_string())
    }
}

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

const INSTALLED: &str = "example\torg.example.App\t51.0\tstable\tflatnix\n";

#[test]
fn list_marks_an_app_until_its_first_start() {
    let Some(mut f) = Fixture::new("list") else { return };
    f.app('v', "vid", Some("org.example.Vid"));
    f.app('p', "plain", None);
    let o = f.flatnix(&["list"]);
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(
        stdout(&o),
        format!(
            "{}plain\t-\t1.2\t-\tnot-started\nvid\torg.example.Vid\t1.2\t-\tnot-started\n",
            INSTALLED
        )
    );
    assert_eq!(stderr(&o), "");
    let o = f.flatnix(&["list", "--columns=application,runtime,ref,arch,profile"]);
    assert!(
        stdout(&o).ends_with("\norg.example.Vid\t-\t-\t-\t-\n"),
        "{}",
        stdout(&o)
    );
    // Nix only evaluates, without the user's configuration
    let log = f.nix_ran().unwrap();
    assert!(
        log.contains("--eval --strict --json --option substitute false"),
        "{}",
        log
    );
    assert!(log.contains("--option allow-import-from-derivation false"), "{}", log);
    assert!(log.contains("\nconfig=||/dev/null\n"), "{}", log);
    // the ID is the one that the sandbox has, whatever was expected
    let prof = f.start('v', "org.example.Video", "vid");
    let o = f.flatnix(&["list"]);
    assert_eq!(
        stdout(&o),
        format!(
            "{}vid\torg.example.Video\t51.0\tstable\tflatnix\nplain\t-\t1.2\t-\tnot-started\n",
            INSTALLED
        )
    );
    let o = f.flatnix(&["list", "--columns=profile"]);
    assert!(stdout(&o).contains(&format!("\n{}\n", prof)), "{}", stdout(&o));
    // no runtimes, and no reason to ask Nix
    f.nix_ran();
    assert_eq!(stdout(&f.flatnix(&["list", "--runtime"])), "");
    assert_eq!(f.nix_ran(), None);
}

#[test]
fn info_says_what_is_known_before_the_first_start() {
    let Some(mut f) = Fixture::new("info") else { return };
    f.app('v', "vid", Some("org.example.Vid"));
    f.app('p', "plain", None);
    for name in ["org.example.Vid", "vid", "vid-1.2", "vid-bin", "vid-launcher"] {
        let o = f.flatnix(&["info", name]);
        assert_eq!(o.status.code(), Some(0), "{}: {}", name, stderr(&o));
        assert_eq!(
            stdout(&o),
            "          ID: org.example.Vid (expected)\n     Version: 1.2\nInstallation: not-started\n     \
             Package: vid-1.2\n Permissions: known after the first start\n"
        );
        assert!(
            stderr(&o).contains("vid has no flatnix sandbox on this machine yet"),
            "{}",
            stderr(&o)
        );
    }
    let o = f.flatnix(&["info", "plain"]);
    assert!(stdout(&o).starts_with("     Version: 1.2\n"), "{}", stdout(&o));
    // what only the sandbox knows
    for args in [
        &["info", "--show-permissions", "vid"][..],
        &["info", "-r", "vid"],
        &["info", "--arch=x86_64", "vid"],
        &["info", "--file-access", "/tmp", "org.example.Vid"],
        &["permissions", "vid"],
    ] {
        let o = f.flatnix(args);
        assert_eq!(o.status.code(), Some(1), "{:?}: {}", args, stderr(&o));
        assert_eq!(stdout(&o), "", "{:?}", args);
        assert!(stderr(&o).contains("Start the app once"), "{:?}: {}", args, stderr(&o));
    }
    let prof = f.start('v', "org.example.Video", "vid");
    for name in ["org.example.Video", "vid", "vid-1.2", "vid-bin", "vid-launcher"] {
        let o = f.flatnix(&["info", name]);
        assert_eq!(o.status.code(), Some(0), "{}: {}", name, stderr(&o));
        assert!(
            stdout(&o).contains("          ID: org.example.Video\n"),
            "{}",
            stdout(&o)
        );
        assert!(
            stdout(&o).contains(&format!("     Profile: {}\n", prof)),
            "{}",
            stdout(&o)
        );
    }
    for args in [&["info", "-M", "vid"][..], &["permissions", "org.example.Video"]] {
        let o = f.flatnix(args);
        assert!(o.status.success() && !o.stdout.is_empty(), "{:?}: {}", args, stderr(&o));
    }
}

#[test]
fn names_of_no_app_and_of_two_apps() {
    let Some(mut f) = Fixture::new("names") else { return };
    f.app('v', "vid", Some("org.example.Vid"));
    f.app('w', "vid", Some("org.example.Other"));
    let o = f.flatnix(&["info", "vid"]);
    assert_eq!(o.status.code(), Some(1), "{}", stdout(&o));
    assert!(
        stderr(&o).contains("more than one app (org.example.Other, org.example.Vid)"),
        "{}",
        stderr(&o)
    );
    // the launcher of another build of a package that has its sandbox
    f.start('v', "org.example.Video", "vid");
    let o = f.flatnix(&["info", "-r", "vid"]);
    assert_eq!(stdout(&o), "app/org.example.Video/x86_64/stable\n", "{}", stderr(&o));
    // an installed app is found as before, without Nix
    f.nix_ran();
    for name in ["org.example.App", "example"] {
        assert!(f.flatnix(&["info", name]).status.success());
    }
    assert_eq!(f.nix_ran(), None);
    for name in ["zzzzqqq", "org.example.Zzzzqqq"] {
        let o = f.flatnix(&["info", name]);
        assert_eq!(o.status.code(), Some(1));
        assert!(stderr(&o).contains("no flatnix app"), "{}", stderr(&o));
        assert!(stderr(&o).contains("marked not-started"), "{}", stderr(&o));
    }
    // two apps with one ID: not guessed
    f.start('w', "org.example.Video", "vid");
    let o = f.flatnix(&["info", "org.example.Video"]);
    assert_eq!(o.status.code(), Some(125), "{}", stdout(&o));
    assert!(stderr(&o).contains("Refusing to choose"), "{}", stderr(&o));
    let o = f.flatnix(&["list"]);
    assert_eq!(stdout(&o), INSTALLED);
    assert!(stderr(&o).contains("Not listed"), "{}", stderr(&o));
}

#[test]
fn the_shim_has_only_apps_that_can_run() {
    let Some(mut f) = Fixture::new("shim") else { return };
    let real = f.d("flatpak");
    script(&real, &format!("echo \"$@\" > {}\n", f.d("real.argv").display()));
    f.app('v', "vid", Some("org.example.Vid"));
    let id = "org.example.Vid";
    // before the first start: not installed, and nothing is started
    for args in [&["run", id][..], &["info", id], &["info", "-M", id]] {
        let o = f.shim(None, args);
        assert_eq!(o.status.code(), Some(127), "{:?}: {}", args, stderr(&o));
        assert_eq!(stdout(&o), "", "{:?}", args);
        assert!(stderr(&o).contains("Start the app once"), "{:?}: {}", args, stderr(&o));
        assert!(f.shim(Some(&real), args).status.success());
        assert_eq!(f.ran("real"), Some(args.join(" ")));
        assert_eq!(f.ran("run"), None);
    }
    assert_eq!(stdout(&f.shim(None, &["list"])), INSTALLED);
    // the autostart entry that the Background portal writes for the app
    std::fs::write(
        f.d("home/.config/autostart/org.example.Vid.desktop"),
        "[Desktop Entry]\nType=Application\nName=Vid\nExec=flatpak run --command=vid org.example.Vid a\n\
         X-XDP-Autostart=org.example.Vid\n",
    )
    .unwrap();
    let line = ["run", "--command=vid", id, "a"];
    assert_eq!(f.shim(None, &line).status.code(), Some(127));
    assert_eq!(f.ran("run"), None);
    // after it: as an installed app
    let prof = f.start('v', id, "vid");
    for real in [None, Some(real.as_path())] {
        let o = f.shim(real, &line);
        assert!(o.status.success(), "{}", stderr(&o));
        assert_eq!(f.ran("run"), Some(format!("--profile {} -- vid a", prof)));
        let o = f.shim(real, &["info", "-r", id]);
        assert_eq!(stdout(&o), "app/org.example.Vid/x86_64/stable\n", "{}", stderr(&o));
        assert_eq!(f.ran("real"), None);
    }
    let o = f.shim(None, &["list", "--columns=application"]);
    assert_eq!(stdout(&o), "org.example.App\norg.example.Vid\n");
    f.nix_ran();
    assert_eq!(stdout(&f.shim(None, &["list", "--runtime"])), "");
    assert_eq!(f.nix_ran(), None);
    // apps of the index and of the real flatpak do not wait for Nix
    f.nix_ran();
    assert!(f.shim(None, &["run", "org.example.App"]).status.success());
    std::fs::create_dir_all(f.d("fp-sys/app").join(id)).unwrap();
    for args in [&["run", id][..], &["info", id]] {
        assert!(f.shim(Some(&real), args).status.success());
        assert_eq!(f.ran("real"), Some(args.join(" ")));
    }
    assert_eq!(f.nix_ran(), None);
}

#[test]
fn a_broken_recipe_hides_no_other_app() {
    let Some(mut f) = Fixture::new("recipe") else { return };
    f.app('v', "vid", Some("org.example.Vid"));
    f.broken('b', "bad");
    f.app('p', "plain", None);
    f.start('v', "org.example.Vid", "vid");
    let o = f.flatnix(&["list", "--columns=name,installation"]);
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(
        stdout(&o),
        "example\tflatnix\nvid\tflatnix\nbad\tunknown\nplain\tnot-started\n"
    );
    assert!(
        stderr(&o).contains("sandbox of bad: error: no such launch"),
        "{}",
        stderr(&o)
    );
    let o = f.flatnix(&["info", "bad"]);
    assert!(stdout(&o).contains("Installation: unknown\n"), "{}", stdout(&o));
    assert!(!stdout(&o).contains("first start"), "{}", stdout(&o));
    // a wrapper without its profile, and a launch without an app ID
    std::fs::remove_dir_all(f.store('v', "wrapper")).unwrap();
    std::fs::create_dir_all(f.store('p', "launch")).unwrap();
    let o = f.flatnix(&["list", "--columns=name,installation"]);
    assert_eq!(
        stdout(&o),
        "example\tflatnix\nbad\tunknown\nplain\tunknown\nvid\tunknown\n"
    );
    assert!(stderr(&o).contains("no profile of org.example.Vid"), "{}", stderr(&o));
    assert!(stderr(&o).contains("no valid app ID"), "{}", stderr(&o));
}

#[test]
fn a_broken_list_or_nix_leaves_the_installed_apps() {
    let Some(mut f) = Fixture::new("broken") else { return };
    f.app('v', "vid", Some("org.example.Vid"));
    f.start('v', "org.example.Vid", "vid");
    let good = f.list();
    let planted = f.d("home/deferred.json");
    std::fs::copy(&good, &planted).unwrap();
    let link = f.d("deferred-apps.json");
    std::os::unix::fs::symlink(&good, &link).unwrap();
    let text = f.store_file("text", &json!("x"));
    std::fs::write(&text, "{").unwrap();
    let missing = f.d("missing.json");
    for (list, warning) in [
        (missing.to_str().unwrap(), ""),
        (planted.to_str().unwrap(), "is not in"),
        (&text, "is invalid"),
        (
            &f.store_file("later", &json!({ "schemaVersion": 2, "apps": f.entries })),
            "schemaVersion",
        ),
        (
            &f.store_file("form", &json!({ "schemaVersion": 1, "apps": { "a": 1 } })),
            "not a list",
        ),
        (
            &f.store_file(
                "odd",
                &json!({ "schemaVersion": 1, "apps": [1, {}, { "recipe": "/etc" }] }),
            ),
            "",
        ),
        (&f.store_file("array", &json!([])), "schemaVersion"),
    ] {
        f.nix_ran();
        let o = f.output(FLATNIX, f.config(&[list]), &["list"]);
        assert!(o.status.success(), "{}: {}", list, stderr(&o));
        assert_eq!(stdout(&o), INSTALLED, "{}", list);
        assert!(stderr(&o).contains(warning), "{}: {}", list, stderr(&o));
        assert_eq!(stderr(&o).is_empty(), warning.is_empty(), "{}: {}", list, stderr(&o));
        assert_eq!(f.nix_ran(), None, "{}", list);
        // the next list still counts, also through a link as in /etc
        let o = f.output(FLATNIX, f.config(&[list, link.to_str().unwrap()]), &["list"]);
        assert!(stdout(&o).contains("org.example.Vid"), "{}: {}", list, stderr(&o));
    }
    // Nix is missing, fails, or answers with something else
    let bad = f.d("bad-nix");
    for body in [
        None,
        Some("exit 1"),
        Some("echo '[{\"launch\":\"/nonexistent\",\"wrapper\":[]}]'"),
        Some("echo '[]'"),
    ] {
        if let Some(b) = body {
            script(&bad, b);
        }
        let mut cfg = f.config(&[&good]);
        cfg["nixInstantiate"] = json!(bad);
        let o = f.output(FLATNIX, cfg.clone(), &["list"]);
        assert!(o.status.success(), "{:?}: {}", body, stderr(&o));
        assert_eq!(
            stdout(&o),
            format!("{}vid\torg.example.Vid\t1.2\t-\tunknown\n", INSTALLED),
            "{:?}",
            body
        );
        assert!(
            stderr(&o).contains("cannot look up the flatnix sandbox of vid"),
            "{}",
            stderr(&o)
        );
        // a start would not help
        let o = f.output(FLATNIX, cfg, &["info", "zzzzqqq"]);
        assert_eq!(o.status.code(), Some(1));
        assert!(!stderr(&o).contains("not-started"), "{}", stderr(&o));
    }
    // a configuration without lists, as before
    let cfg = json!({ "schemaVersion": 1, "indexes": [f.store('0', "i-index")], "storeDir": f.d("store") });
    assert_eq!(stdout(&f.output(FLATNIX, cfg, &["list"])), INSTALLED);
}

/// Whether `s` has a character that hides or forges text on a terminal.
fn forges_text(s: &str) -> bool {
    s.chars()
        .any(|c| c != '\n' && c != '\t' && flatnix::util::hides_text(c))
}

#[test]
fn texts_of_a_list_and_of_nix_forge_no_line() {
    let Some(mut f) = Fixture::new("text") else { return };
    f.broken('b', "bad");
    f.cases = f.cases.replace(
        "echo 'error: no such launch'",
        &format!(
            "printf 'error: \\033[31mred \\342\\200\\256back {}\\n'",
            "x".repeat(4000)
        ),
    );
    f.app('v', "vid", None);
    f.entries[1]["name"] = json!("a\tb\u{1b}[2J");
    f.entries[1]["package"] = json!({ "name": "vid\u{202e}-1.2", "pname": "vid\u{202e}" });
    f.entries[1]["program"] = json!("vidplay");
    for (shim, args) in [
        (false, &["list"][..]),
        (false, &["info", "bad"]),
        (false, &["info", "vidplay"]),
        (true, &["list"]),
    ] {
        let o = if shim { f.shim(None, args) } else { f.flatnix(args) };
        assert!(o.status.success(), "{:?}: {}", args, stderr(&o));
        assert!(
            !forges_text(&stdout(&o)) && !forges_text(&stderr(&o)),
            "{:?}: {:?} {:?}",
            args,
            stdout(&o),
            stderr(&o)
        );
        assert!(o.stderr.len() < 2000, "{:?}: {}", args, o.stderr.len());
    }
    let o = f.flatnix(&["list"]);
    assert!(stderr(&o).contains("\\u{1b}[31mred \\u{202e}back"), "{}", stderr(&o));
    // a name that cannot be shown is left out, the app is not
    let row = format!("{}-recipe\t-\t-\t-\tnot-started\n", "v".repeat(32));
    assert!(stdout(&o).ends_with(&row), "{}", stdout(&o));
}

#[test]
fn a_huge_list_is_evaluated_in_parts() {
    let Some(mut f) = Fixture::new("huge") else { return };
    // more than fits into one argument of a program (128 KiB)
    let name = "long".repeat(40);
    for i in 0..3000 {
        let recipe = format!("{}/{:032}-{}", f.d("store").display(), i, name);
        f.entries.push(json!({ "name": format!("app{}", i), "recipe": recipe }));
    }
    let nix = f.d("nix-parts");
    script(
        &nix,
        "for expr; do :; done\nset -f\nsep=\nprintf '['\n\
         for word in $expr; do case \"$word\" in */store/*) r=${word#\\\"}; r=${r%\\\"}\n\
         printf '%s{\"launch\":\"%s-launch\",\"wrapper\":[]}' \"$sep\" \"$r\"; sep=, ;; esac; done\nprintf ']'\n",
    );
    let mut cfg = f.config(&[&f.list()]);
    cfg["nixInstantiate"] = json!(nix);
    let o = f.output(FLATNIX, cfg, &["list", "--columns=installation"]);
    assert_eq!(stderr(&o), "");
    let out = stdout(&o);
    assert_eq!(out.lines().filter(|l| *l == "not-started").count(), 3000);
    assert!(out.starts_with("flatnix\n"), "{}", &out[..100]);
}

#[test]
fn files_outside_the_store_name_no_app() {
    let Some(mut f) = Fixture::new("outside") else { return };
    let id = "org.example.Vid";
    f.app('v', "vid", Some(id));
    let prof = f.start('v', id, "vid");
    let own = f.d("home/planted");
    let row = |f: &Fixture| stdout(&f.flatnix(&["list", "--columns=application,installation"]));
    assert!(row(&f).contains("org.example.Vid\tflatnix\n"));
    // what an app could write: the profile and the app ID, linked from the
    // store, and a list of its own
    std::fs::rename(&prof, &own).unwrap();
    std::os::unix::fs::symlink(&own, &prof).unwrap();
    assert_eq!(row(&f), "org.example.App\tflatnix\n");
    let o = f.shim(None, &["run", id]);
    assert_eq!(o.status.code(), Some(125), "{}", stderr(&o));
    assert_eq!(f.ran("run"), None);
    std::fs::remove_file(&prof).unwrap();
    std::fs::rename(&own, &prof).unwrap();
    let app_id = format!("{}/app-id", f.store('v', "launch"));
    std::fs::rename(&app_id, &own).unwrap();
    std::os::unix::fs::symlink(&own, &app_id).unwrap();
    assert!(row(&f).contains("org.example.Vid\tunknown\n"));
    assert_eq!(f.shim(None, &["run", id]).status.code(), Some(127));
    assert_eq!(f.ran("run"), None);
    std::fs::remove_file(&app_id).unwrap();
    std::fs::rename(&own, &app_id).unwrap();
    std::fs::copy(f.list(), &own).unwrap();
    for (list, code) in [(own.to_str().unwrap(), 127), (&f.list(), 0)] {
        let run = f.d("flatnix-run");
        script(&run, &format!("echo \"$@\" > {}\n", f.d("run.argv").display()));
        let mut cfg = f.config(&[list]);
        cfg["flatnixRun"] = json!(run);
        cfg["fallbackDirs"] = json!([]);
        let o = f.output(SHIM, cfg, &["run", id]);
        assert_eq!(o.status.code(), Some(code), "{}: {}", list, stderr(&o));
        assert_eq!(f.ran("run").is_some(), code == 0, "{}", list);
    }
}
