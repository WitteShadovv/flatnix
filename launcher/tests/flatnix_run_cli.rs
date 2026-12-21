// SPDX-License-Identifier: GPL-3.0-or-later
//
// `flatnix run` (docs/security-tradeoffs/05-what-stays-unsandboxed.md 5.7)
// against a fake `nix` and a fake store in a test directory: the reference
// is locked first, the values go to nix as data in a pure evaluation, only
// the configured file in the store is evaluated, and only a program the
// wrapper sandboxes is run. Nothing of the machine running the tests is
// read and no real nix is started; the "programs" are shell scripts in the
// test directory.

use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_flatnix");

struct Dir(PathBuf);
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn write(p: &Path, text: &str, mode: u32) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap();
}

struct Env {
    dir: Dir,
    store: PathBuf,
    out: PathBuf,
}

impl Env {
    fn new(name: &str) -> Env {
        let d = std::env::temp_dir().join(format!("flatnix-run-cli-{}-{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let d = std::fs::canonicalize(&d).unwrap();
        let store = d.join("store");
        let out = store.join("wwww-x-1");
        // the file the modules install, linked from its fixed path
        write(&store.join("aaaa-flatnix-wrap.nix"), "# test\n", 0o444);
        std::fs::create_dir_all(d.join("etc")).unwrap();
        symlink(store.join("aaaa-flatnix-wrap.nix"), d.join("etc/wrap.nix")).unwrap();
        std::fs::create_dir_all(d.join("flake")).unwrap();
        // a fake nix: logs its arguments, answers eval and build
        write(
            &d.join("bin/nix"),
            &format!(
                "#!/bin/sh\nfor a in \"$@\"; do printf '%s\\n' \"$a\"; done >> {log}\nprintf -- '---\\n' >> {log}\n\
                 case \"$3\" in\n\
                 flake) printf '%s\\n' '{{\"hash\":\"sha256-h\",\"locked\":{{\"type\":\"path\",\"path\":\"/f\"}},\"storePath\":\"{store}/ffff-source\"}}' ;;\n\
                 path-info) printf '%s\\n' '{{\"{store}/aaaa-flatnix-wrap.nix\":{{\"narHash\":\"sha256-w\",\"references\":[]}}}}' ;;\n\
                 eval) printf '%s\\n' '{{\"drvPath\":\"{store}/dddd-x-1.drv\",\"program\":\"x\",\"attribute\":\"packages.x86_64-linux.default\"}}' ;;\n\
                 build) printf '%s\\n' {out} ;;\n\
                 *) exit 9 ;;\nesac\n",
                log = d.join("nix.log").display(),
                store = store.display(),
                out = out.display(),
            ),
            0o755,
        );
        Env {
            dir: Dir(d),
            store,
            out,
        }
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.dir.0.join(rel)
    }

    /// A wrapper output: bin/x reports its arguments and leaves a marker.
    fn wrapper(&self, manifest: Option<&str>) {
        let marker = self.path("ran");
        write(
            &self.out.join("bin/x"),
            &format!(
                "#!/bin/sh\n: > {}\nprintf 'ran:%s\\n' \"$*\"\nexit 7\n",
                marker.display()
            ),
            0o755,
        );
        if let Some(m) = manifest {
            write(&self.out.join("nix-support/flatnix-manifest.json"), m, 0o444);
        }
    }

    fn config(&self, imperative_run: Option<&Path>) -> PathBuf {
        let mut c = serde_json::json!({
            "schemaVersion": 1,
            "indexes": [],
            "reportDirs": [],
            "storeDir": self.store,
        });
        if let Some(p) = imperative_run {
            c["imperativeRun"] = serde_json::json!(p);
        }
        let p = self.path("config.json");
        write(&p, &c.to_string(), 0o644);
        p
    }

    fn run(&self, cfg: &Path, args: &[&str]) -> Output {
        Command::new(BIN)
            .arg(format!("--flatnix-config={}", cfg.display()))
            .arg("--")
            .arg("run")
            .args(args)
            .current_dir(&self.dir.0)
            .env_clear()
            .env("PATH", self.path("bin"))
            .env("HOME", self.path("home"))
            .output()
            .unwrap()
    }

    fn nix_log(&self) -> String {
        std::fs::read_to_string(self.path("nix.log")).unwrap_or_default()
    }
}

const WRAPPED: &str = r#"{"decision": "wrapped", "reason": null,
  "groups": [{"appId": "org.flatnix.run.x", "bins": ["x"]}]}"#;

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

#[test]
fn runs_the_sandboxed_program_with_its_arguments() {
    let e = Env::new("ok");
    e.wrapper(Some(WRAPPED));
    let cfg = e.config(Some(&e.path("etc/wrap.nix")));
    let o = e.run(&cfg, &["--app-id", "org.example.App", "./flake#x", "--", "a", "b c"]);
    assert_eq!(o.status.code(), Some(7), "{}", stderr(&o));
    assert_eq!(String::from_utf8_lossy(&o.stdout), "ran:a b c\n");
    assert!(stderr(&o).contains("sandboxed as org.flatnix.run.x"), "{}", stderr(&o));
    let log = e.nix_log();
    let calls: Vec<&str> = log.split("---\n").filter(|c| !c.is_empty()).collect();
    assert_eq!(calls.len(), 4, "{}", log);
    let flake = e.path("flake");
    let prefetch: Vec<&str> = calls[0].lines().collect();
    assert_eq!(prefetch[2..], ["flake", "prefetch", "--json", flake.to_str().unwrap()]);
    // the store file, not the link
    let file = e.store.join("aaaa-flatnix-wrap.nix");
    let info: Vec<&str> = calls[1].lines().collect();
    assert_eq!(
        info[2..],
        ["path-info", "--json", "--recursive", file.to_str().unwrap()]
    );
    // pure evaluation (no --impure, no --file), as `nix run`; the values
    // are JSON data in one string literal of a fixed expression
    let eval: Vec<&str> = calls[2].lines().collect();
    assert_eq!(
        eval[2..8],
        ["eval", "--json", "--option", "pure-eval", "true", "--expr"]
    );
    assert_eq!(eval.len(), 9, "{:?}", eval);
    let expr = eval[8];
    assert!(expr.starts_with("let r = builtins.fromJSON \"{"), "{}", expr);
    for part in [
        format!(r#"\"file\":\"{}\""#, file.display()),
        format!(r#"\"narHashes\":{{\"{}\":\"sha256-w\"}}"#, file.display()),
        format!(r#"\"flakeRef\":\"{}\""#, flake.display()),
        r#"\"attrPath\":\"x\""#.to_string(),
        r#"\"appId\":\"org.example.App\""#.to_string(),
        r#"\"locked\":{\"hash\":\"sha256-h\""#.to_string(),
    ] {
        assert!(expr.contains(&part), "{} not in {}", part, expr);
    }
    assert!(expr.ends_with("}).outPath r"), "{}", expr);
    let build: Vec<&str> = calls[3].lines().collect();
    let drv = format!("{}/dddd-x-1.drv^*", e.store.display());
    assert_eq!(build[2..], ["build", "--no-link", "--print-out-paths", drv.as_str()]);
}

#[test]
fn print_wrapper_does_not_run() {
    let e = Env::new("print");
    e.wrapper(Some(WRAPPED));
    let cfg = e.config(Some(&e.path("etc/wrap.nix")));
    let o = e.run(&cfg, &["--print-wrapper", "nixpkgs#x"]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert_eq!(
        String::from_utf8_lossy(&o.stdout),
        format!("{}/bin/x\n", e.out.display())
    );
    assert!(!e.path("ran").exists());
    assert!(e.nix_log().contains("prefetch\n--json\nnixpkgs\n"));
}

#[test]
fn refuses_a_program_the_wrapper_does_not_sandbox() {
    for (name, manifest) in [
        ("none", None),
        (
            "passthrough",
            Some(r#"{"decision": "passthrough", "reason": "fhs-disabled", "groups": []}"#),
        ),
        (
            "group",
            Some(
                r#"{"decision": "wrapped", "reason": null, "groups": [{"appId": null, "bins": ["x"],
                   "passthrough": "desktop-component"}]}"#,
            ),
        ),
        (
            "other",
            Some(
                r#"{"decision": "wrapped", "reason": null, "groups": [{"appId": "org.flatnix.run.y", "bins": ["y"]}]}"#,
            ),
        ),
    ] {
        let e = Env::new(name);
        e.wrapper(manifest);
        let cfg = e.config(Some(&e.path("etc/wrap.nix")));
        let o = e.run(&cfg, &["nixpkgs#x"]);
        assert_eq!(o.status.code(), Some(1), "{}: {}", name, stderr(&o));
        assert!(
            stderr(&o).contains("not running it unsandboxed"),
            "{}: {}",
            name,
            stderr(&o)
        );
        assert!(!e.path("ran").exists(), "{}: the program ran", name);
    }
}

#[test]
fn off_unless_configured_and_only_from_the_store() {
    let e = Env::new("off");
    e.wrapper(Some(WRAPPED));
    let o = e.run(&e.config(None), &["nixpkgs#x"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(stderr(&o).contains("imperativeRun.enable"), "{}", stderr(&o));
    // a file planted outside the store is never evaluated
    write(
        &e.path("home/.local/share/flatnix/wrap.nix"),
        "abort \"planted\"\n",
        0o644,
    );
    let o = e.run(
        &e.config(Some(&e.path("home/.local/share/flatnix/wrap.nix"))),
        &["nixpkgs#x"],
    );
    assert_eq!(o.status.code(), Some(1));
    assert!(stderr(&o).contains("outside"), "{}", stderr(&o));
    assert_eq!(e.nix_log(), "", "nix was started");
    assert!(!e.path("ran").exists());
}

#[test]
fn bad_command_lines() {
    let e = Env::new("usage");
    let cfg = e.config(Some(&e.path("etc/wrap.nix")));
    for args in [
        &[][..],
        &["--app-id", "x", "a#b"][..],
        &["a#b", "c"][..],
        &["a#b^out"][..],
    ] {
        let o = e.run(&cfg, args);
        assert_eq!(o.status.code(), Some(125), "{:?}: {}", args, stderr(&o));
    }
    assert_eq!(e.nix_log(), "");
}
