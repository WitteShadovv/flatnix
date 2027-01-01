// SPDX-License-Identifier: GPL-3.0-or-later
//
// flatnix-run --show-permissions / --file-access as a program, and the
// fail-closed handling of override files (docs/troubleshooting.md,
// "Inspecting the effective permissions"; docs/architecture.md 6.11, 6.16).
// Everything runs against a throwaway HOME, XDG_RUNTIME_DIR and Flatpak
// directories.

use std::os::fd::{FromRawFd, OwnedFd};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

mod common;

const BIN: &str = env!("CARGO_BIN_EXE_flatnix-run");
const EXAMPLE: &str = include_str!("../../docs/examples/org.gnome.TextEditor.profile.json");
const APP: &str = "org.gnome.TextEditor";
/// The user's runtime override directory, below the test's home (which
/// the user database names, common::passwd_home), relative to the root.
const USER_OV: &str = "home/.local/share/flatnix/overrides";

/// Tests run in parallel threads. A child forked by another thread while a
/// pipe's read end is still open would hold it until it execs, so the
/// launcher could write to a pipe that is not closed yet. Making a closed
/// pipe takes this lock exclusively; starting a launcher takes it shared.
static FORK: std::sync::RwLock<()> = std::sync::RwLock::new(());

fn forking<T>(f: impl FnOnce() -> T) -> T {
    let _g = FORK.read().unwrap_or_else(|e| e.into_inner());
    f()
}

/// The write end of a pipe whose read end is already closed: writing to it
/// fails with EPIPE (the launcher ignores SIGPIPE, as Rust programs do).
fn closed_pipe() -> OwnedFd {
    let _g = FORK.write().unwrap_or_else(|e| e.into_inner());
    let mut fds = [0; 2];
    // SAFETY: pipe2 fills fds.
    assert_eq!(unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) }, 0);
    // SAFETY: both fds are fresh and owned here.
    unsafe {
        libc::close(fds[0]);
        OwnedFd::from_raw_fd(fds[1])
    }
}

/// `/dev/full` for writing, where it exists (every write fails with ENOSPC).
fn dev_full() -> Option<std::fs::File> {
    std::fs::OpenOptions::new().write(true).open("/dev/full").ok()
}

/// The launcher exited normally (no signal, no core dump) and did not panic.
fn assert_no_abort(what: &str, o: &Output) {
    assert_eq!(
        o.status.signal(),
        None,
        "{}: killed by a signal; stderr:\n{}",
        what,
        stderr(o)
    );
    assert!(!stderr(o).contains("panicked"), "{}: {}", what, stderr(o));
}

struct Env {
    root: PathBuf,
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

impl Env {
    fn new(name: &str) -> Env {
        let root = std::env::temp_dir().join(format!("flatnix-info-cli-{}-{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for d in [
            "home",
            "rt",
            "fp-user/overrides",
            "fp-sys/overrides",
            "data/flatnix/overrides",
            "home/.local/share/flatnix/overrides",
        ] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        std::fs::set_permissions(root.join("rt"), std::fs::Permissions::from_mode(0o700)).unwrap();
        let root = root.canonicalize().unwrap();
        let e = Env { root };
        e.profile(|_| {});
        e
    }

    fn p(&self, rel: &str) -> PathBuf {
        self.root.join(rel)
    }

    fn home(&self) -> String {
        self.p("home").to_str().unwrap().to_string()
    }

    /// Write `profile.json`: the example profile, changed by `f`.
    fn profile(&self, f: impl FnOnce(&mut serde_json::Value)) {
        let mut v: serde_json::Value = serde_json::from_str(EXAMPLE).unwrap();
        f(&mut v);
        std::fs::write(self.p("profile.json"), v.to_string()).unwrap();
    }

    fn put(&self, rel: &str, body: &str) {
        let p = self.p(rel);
        std::fs::write(&p, body).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
    }

    fn run(&self, args: &[&str]) -> Output {
        let mut c = self.cmd(args);
        forking(|| c.output().unwrap())
    }

    /// The launcher with `args` in this environment, not yet started.
    fn cmd(&self, args: &[&str]) -> Command {
        let mut c = Command::new(BIN);
        c.args(args)
            .env_clear()
            .env("PATH", "/run/current-system/sw/bin:/usr/bin:/bin")
            .env("HOME", self.home())
            .env("XDG_RUNTIME_DIR", self.p("rt"))
            .env("XDG_DATA_HOME", self.p("data"))
            .env("XDG_CONFIG_HOME", self.p("home/.config"))
            .env("XDG_CACHE_HOME", self.p("home/.cache"))
            .env("XDG_DATA_DIRS", self.p("share"))
            .env("FLATPAK_USER_DIR", self.p("fp-user"))
            .env("FLATPAK_SYSTEM_DIR", self.p("fp-sys"));
        // the user database's home is the test's: the runtime override
        // directory is below it (`USER_OV`), not below $XDG_DATA_HOME
        common::passwd_home(&mut c, &self.root, &self.home());
        c
    }

    fn show(&self) -> Output {
        let prof = self.p("profile.json");
        self.run(&["--profile", prof.to_str().unwrap(), "--show-permissions"])
    }

    fn access(&self, target: &str) -> String {
        let prof = self.p("profile.json");
        let o = self.run(&["--profile", prof.to_str().unwrap(), "--file-access", target]);
        assert!(o.status.success(), "{}", stderr(&o));
        stdout(&o).trim_end().to_string()
    }
}

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

#[test]
fn shows_profile_permissions_in_flatpak_format() {
    let e = Env::new("plain");
    let o = e.show();
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(
        stdout(&o),
        "[Context]\nshared=ipc;\nsockets=fallback-x11;wayland;\ndevices=dri;\n\
         filesystems=xdg-run/gvfsd;host;xdg-run/gvfs;\n\n\
         [Session Bus Policy]\norg.freedesktop.FileManager1=talk\norg.gtk.vfs.*=talk\n"
    );
}

#[test]
fn flatpak_overrides_restrict_and_never_grant() {
    let e = Env::new("fprestrict");
    e.put("fp-sys/overrides/global", "[Context]\nsockets=!fallback-x11;\n");
    e.put(
        &format!("fp-user/overrides/{}", APP),
        "# a comment\n[Context]\nshared=!ipc;network;\nfilesystems=!host;xdg-download;\n\n\
         [Session Bus Policy]\norg.gtk.vfs.*=none\norg.example.New=talk\n",
    );
    let o = e.show();
    assert!(o.status.success(), "{}", stderr(&o));
    let out = stdout(&o);
    assert_eq!(
        out,
        format!(
            "[Context]\nsockets=wayland;\ndevices=dri;\nfilesystems=xdg-run/gvfsd;xdg-run/gvfs;\n\n\
             [Session Bus Policy]\norg.freedesktop.FileManager1=talk\n{}\
             #   share network\n#   filesystem xdg-download\n#   session bus org.example.New=talk\n",
            IGNORED_HEADING
        )
    );
    assert!(stderr(&o).contains("Flatpak overrides for org.gnome.TextEditor restrict"));
}

/// The heading `--show-permissions` writes after the keyfile when the
/// Flatpak override files ask for grants (security-tradeoffs.md 4.6).
const IGNORED_HEADING: &str =
    "\n# Not applied: grants in Flatpak override files (flatnix applies only their restrictions)\n";

/// Grants in Flatpak override files are not applied, and they are not
/// dropped silently either: one warning on stderr names them, and
/// `--show-permissions` lists them under a heading of keyfile comments
/// after the permissions, so that its stdout stays a keyfile. A file with
/// restrictions only gets neither.
#[test]
fn flatpak_override_grants_are_named_not_applied() {
    let e = Env::new("fpgrants");
    let plain = stdout(&e.show());
    for (body, want) in [
        (
            "[Context]\nfilesystems=xdg-download;/srv/data:ro;\n",
            vec!["filesystem xdg-download", "filesystem /srv/data:ro"],
        ),
        (
            "[Session Bus Policy]\norg.example.New=talk\norg.gtk.vfs.*=own\n",
            vec!["session bus org.example.New=talk", "session bus org.gtk.vfs.*=own"],
        ),
        (
            "[Context]\nshared=network;\nsockets=!wayland;pulseaudio;\n\n\
             [Environment]\nTOKEN=s3cret\n",
            vec!["share network", "socket pulseaudio", "env TOKEN"],
        ),
    ] {
        e.put(&format!("fp-user/overrides/{}", APP), body);
        let o = e.show();
        assert!(o.status.success(), "{}", stderr(&o));
        let (out, err) = (stdout(&o), stderr(&o));
        let warn: Vec<&str> = err.lines().filter(|l| l.contains(" grant ")).collect();
        assert_eq!(warn.len(), 1, "{}: {}", body, err);
        assert!(
            warn[0].contains(&format!("Flatpak overrides for {} grant ", APP)),
            "{}",
            warn[0]
        );
        assert!(warn[0].contains("use apps.<name>.permissions"), "{}", warn[0]);
        let (perms, ignored) = out
            .split_once(IGNORED_HEADING)
            .unwrap_or_else(|| panic!("{}: no heading in\n{}", body, out));
        for w in &want {
            assert!(warn[0].contains(w), "{}: {}", w, warn[0]);
            assert!(ignored.lines().any(|l| l == format!("#   {}", w)), "{}: {}", w, ignored);
            assert!(!perms.contains(w.rsplit(' ').next().unwrap()), "{}: {}", w, perms);
        }
        // every line after the permissions is a comment: still a keyfile
        assert!(ignored.lines().all(|l| l.starts_with("# ")), "{}", ignored);
        // the value of an environment variable is never printed
        assert!(!out.contains("s3cret") && !err.contains("s3cret"), "{}{}", out, err);
    }
    // restrictions only (and grants the profile already has): neither
    e.put(
        &format!("fp-user/overrides/{}", APP),
        "[Context]\nshared=!ipc;\nsockets=wayland;\nfilesystems=!host;\n\n\
         [Session Bus Policy]\norg.freedesktop.FileManager1=talk\norg.gtk.vfs.*=see\n",
    );
    let o = e.show();
    assert!(o.status.success(), "{}", stderr(&o));
    assert!(!stdout(&o).contains("# Not applied"), "{}", stdout(&o));
    assert!(!stderr(&o).contains(" grant "), "{}", stderr(&o));
    assert!(stderr(&o).contains("restrict"), "{}", stderr(&o));
    // no override files: the plain keyfile
    std::fs::remove_file(e.p(&format!("fp-user/overrides/{}", APP))).unwrap();
    let o = e.show();
    assert_eq!(stdout(&o), plain);
    assert!(!stderr(&o).contains(" grant "), "{}", stderr(&o));
    // a broken file that also grants still aborts, and lists nothing
    e.put(
        &format!("fp-user/overrides/{}", APP),
        "[Context]\nshared=network;\nthis is not a key\n",
    );
    let o = e.show();
    assert_eq!(o.status.code(), Some(125), "{}", stderr(&o));
    assert!(stdout(&o).is_empty(), "{}", stdout(&o));
    assert!(!stderr(&o).contains(" grant "), "{}", stderr(&o));
}

/// The warning names at most ten grants and the number of the others;
/// `--show-permissions` lists them all. A grant that a broader one of the
/// launch already gives (`~/` paths under `host`) is not named.
#[test]
fn flatpak_override_grants_warning_is_capped() {
    let e = Env::new("fpgrants-cap");
    let dirs: Vec<String> = (0..12).map(|i| format!("/srv/d{:02}", i)).collect();
    e.put(
        &format!("fp-user/overrides/{}", APP),
        &format!("[Context]\nfilesystems=~/Notes;{};\n", dirs.join(";")),
    );
    let o = e.show();
    assert!(o.status.success(), "{}", stderr(&o));
    let (out, err) = (stdout(&o), stderr(&o));
    let warn: Vec<&str> = err.lines().filter(|l| l.contains(" grant ")).collect();
    assert_eq!(warn.len(), 1, "{}", err);
    assert!(warn[0].contains("filesystem /srv/d09 and 2 more."), "{}", warn[0]);
    assert!(!warn[0].contains("/srv/d10"), "{}", warn[0]);
    let ignored = out
        .split_once(IGNORED_HEADING)
        .map(|x| x.1)
        .unwrap_or_else(|| panic!("{}", out));
    for d in &dirs {
        assert!(
            ignored.lines().any(|l| l == format!("#   filesystem {}", d)),
            "{}: {}",
            d,
            ignored
        );
    }
    assert!(!out.contains("~/Notes") && !err.contains("~/Notes"), "{}{}", out, err);
}

/// A grant the runtime overrides (`runtimeOverrides`) already made is not
/// one the Flatpak override files ask for.
#[test]
fn flatpak_override_grants_are_compared_after_runtime_overrides() {
    if common::nss_wrapper("runtime overrides below the test's home").is_none() {
        return; // skip-ok: common::nss_wrapper reported the skip
    }
    let e = Env::new("fpgrants-rt");
    e.profile(|v| v["options"]["runtimeOverrides"] = serde_json::json!(true));
    e.put(&format!("{}/{}", USER_OV, APP), "[Context]\nshared=network;\n");
    e.put("fp-user/overrides/global", "[Context]\nshared=network;\n");
    let o = e.show();
    assert!(o.status.success(), "{}", stderr(&o));
    assert!(!stdout(&o).contains("# Not applied"), "{}", stdout(&o));
    assert!(!stderr(&o).contains(" grant "), "{}", stderr(&o));
}

/// An override that swaps a conditional grant that is false here for one
/// that is true is not a restriction: `all` stays off (security-tradeoffs.md
/// 4.6; context tests restrict_to_never_grants_*), and so does X11 after
/// `!fallback-x11`.
#[test]
fn flatpak_override_cannot_grant_through_a_conditional() {
    let e = Env::new("fpcond");
    e.profile(|v| {
        v["permissions"]["context"]["devices"] = serde_json::json!(["dri", "all", "if:all:!has-input-device"]);
        v["permissions"]["context"]["sockets"] = serde_json::json!(["wayland", "fallback-x11"]);
    });
    let o = e.show();
    assert!(o.status.success(), "{}", stderr(&o));
    let plain = stdout(&o);
    assert!(plain.contains("if:all:!has-input-device"), "{}", plain);
    for (body, devices, sockets) in [
        (
            "[Context]\ndevices=!all;if:all:true;\n",
            "devices=dri;\n",
            "sockets=fallback-x11;wayland;\n",
        ),
        (
            "[Context]\ndevices=!all;if:all:has-input-device;\nsockets=!fallback-x11;x11;\n",
            "devices=dri;\n",
            "sockets=wayland;\n",
        ),
    ] {
        e.put(&format!("fp-user/overrides/{}", APP), body);
        let o = e.show();
        assert!(o.status.success(), "{}", stderr(&o));
        let all = stdout(&o);
        // the permissions; the grants named after them are not applied
        let out = all.split(IGNORED_HEADING).next().unwrap();
        assert!(
            !out.contains("if:all:true") && !out.contains("if:all:has-input-device"),
            "{}",
            out
        );
        assert!(out.contains(devices), "{}: {}", body, out);
        assert!(out.contains(sockets), "{}: {}", body, out);
        assert!(stderr(&o).contains("device all"), "{}", stderr(&o));
    }
}

/// The X11 policy is applied before the Flatpak overrides too, so that a
/// restriction narrows the context the policy made, not the X11 grant a
/// runtime override asked for: `!wayland` must not turn the `x11` that
/// `wayland-preferred` made a fallback back into an unconditional `x11`
/// (security-tradeoffs.md 4.6).
#[test]
fn flatpak_override_restriction_cannot_undo_the_x11_policy() {
    if common::nss_wrapper("runtime overrides below the test's home").is_none() {
        return; // skip-ok: common::nss_wrapper reported the skip
    }
    let e = Env::new("fpx11policy");
    e.profile(|v| v["options"]["runtimeOverrides"] = serde_json::json!(true));
    e.put(&format!("{}/{}", USER_OV, APP), "[Context]\nsockets=x11;\n");
    let o = e.show();
    assert!(o.status.success(), "{}", stderr(&o));
    assert!(stdout(&o).contains("sockets=fallback-x11;wayland;\n"), "{}", stdout(&o));
    e.put(&format!("fp-user/overrides/{}", APP), "[Context]\nsockets=!wayland;\n");
    let o = e.show();
    assert!(o.status.success(), "{}", stderr(&o));
    let out = stdout(&o);
    assert!(out.contains("sockets=fallback-x11;\n"), "{}", out);
    assert!(stderr(&o).contains("socket wayland"), "{}", stderr(&o));
}

/// An override that grants X11 takes nothing from an app that has it as a
/// fallback. One that takes X11 away still does.
#[test]
fn flatpak_override_that_grants_x11_keeps_the_fallback() {
    let e = Env::new("fpx11grant");
    let file = format!("fp-user/overrides/{}", APP);
    for (sockets, want) in [
        ("x11;", "sockets=fallback-x11;wayland;\n"),
        ("x11;!fallback-x11;", "sockets=wayland;\n"),
        ("!x11;", "sockets=wayland;\n"),
        ("!x11;!fallback-x11;", "sockets=wayland;\n"),
    ] {
        e.put(&file, &format!("[Context]\nsockets={}\n", sockets));
        let o = e.show();
        assert!(o.status.success(), "{}", stderr(&o));
        assert!(stdout(&o).contains(want), "{}: {}", sockets, stdout(&o));
        let narrowed = want.contains("fallback");
        assert_eq!(
            !stderr(&o).contains("restrict:"),
            narrowed,
            "{}: {}",
            sockets,
            stderr(&o)
        );
    }
    // of two files the one for the app wins over the global one, as in Flatpak
    e.put(&file, "[Context]\nsockets=x11;\n");
    e.put("fp-user/overrides/global", "[Context]\nsockets=!fallback-x11;\n");
    let o = e.show();
    assert!(stdout(&o).contains("sockets=fallback-x11;wayland;\n"), "{}", stdout(&o));
    e.put(&file, "[Context]\nsockets=!x11;\n");
    e.put("fp-user/overrides/global", "[Context]\nsockets=x11;\n");
    let o = e.show();
    assert!(stdout(&o).contains("sockets=wayland;\n"), "{}", stdout(&o));
}

/// The message for a broken override file has the command that removes it.
#[test]
fn malformed_flatpak_override_names_its_reset_command() {
    for (dir, name, reset) in [
        ("fp-user", APP, format!("flatpak override --user --reset {}", APP)),
        ("fp-user", "global", "flatpak override --user --reset".into()),
        ("fp-sys", APP, format!("flatpak override --system --reset {}", APP)),
        ("fp-sys", "global", "flatpak override --system --reset".into()),
    ] {
        let e = Env::new("reset");
        e.put(&format!("{}/overrides/{}", dir, name), "garbage\n");
        let o = e.show();
        assert_eq!(o.status.code(), Some(125));
        assert!(stderr(&o).contains(&format!("({})", reset)), "{}", stderr(&o));
    }
}

#[test]
fn malformed_flatpak_override_fails_closed() {
    let prof_arg = |e: &Env| e.p("profile.json").to_str().unwrap().to_string();
    for (name, body) in [
        ("syntax", "[Context]\nshared=!network;\nthis is not a key\n"),
        ("nogroup", "shared=!network;\n[Context]\n"),
        ("badgroup", "[Context] trailing\nshared=!network;\n"),
        ("badkey", "[Context]\nshared =!network;\n bad key[x y]=1\n"),
        (
            "dbus",
            "[Context]\nshared=!network;\n[Session Bus Policy]\nnot a name=talk\n",
        ),
        ("perm", "[Context]\nshared=!network;ipc:x;\n"),
        ("fs", "[Context]\nfilesystems=!~/a\x01;\n"),
    ] {
        let e = Env::new(&format!("bad-{}", name));
        e.put(&format!("fp-user/overrides/{}", APP), body);
        let o = e.show();
        assert_eq!(o.status.code(), Some(125), "{}: {}", name, stdout(&o));
        let err = stderr(&o);
        assert!(err.contains("Flatpak permission overrides"), "{}: {}", name, err);
        assert!(err.contains(&format!("overrides/{}", APP)), "{}: {}", name, err);
        assert!(stdout(&o).is_empty(), "{}", name);
        // a launch (dry run) refuses the same way, before anything else
        let o = e.run(&["--profile", &prof_arg(&e), "--print-bwrap-args"]);
        assert_eq!(o.status.code(), Some(125), "{}", name);
        assert!(stderr(&o).contains("Flatpak permission overrides"), "{}", name);
    }
    // a path that exists but cannot be read as a file
    let e = Env::new("bad-dir");
    std::fs::create_dir_all(e.p("fp-sys/overrides/global")).unwrap();
    let o = e.show();
    assert_eq!(o.status.code(), Some(125));
    assert!(stderr(&o).contains("cannot read"), "{}", stderr(&o));
    // not UTF-8
    let e = Env::new("bad-utf8");
    std::fs::write(e.p("fp-sys/overrides/global"), b"[Context]\nshared=!network;\xff\n").unwrap();
    let o = e.show();
    assert_eq!(o.status.code(), Some(125));
    assert!(stderr(&o).contains("not valid UTF-8"), "{}", stderr(&o));
    // CRLF, blank lines, leading spaces and a locale key are valid keyfile syntax
    let e = Env::new("ok-syntax");
    e.put(
        "fp-sys/overrides/global",
        "\r\n  # c\r\n[Context]  \r\n  shared = !ipc;\r\nName[de_DE.UTF-8@euro]=x\r\n",
    );
    let o = e.show();
    assert!(o.status.success(), "{}", stderr(&o));
    assert!(!stdout(&o).contains("shared="), "{}", stdout(&o));
}

#[test]
fn runtime_overrides_are_included_and_fail_closed() {
    if common::nss_wrapper("runtime overrides below the test's home").is_none() {
        return; // skip-ok: common::nss_wrapper reported the skip
    }
    let e = Env::new("runtime");
    e.profile(|v| v["options"]["runtimeOverrides"] = serde_json::json!(true));
    e.put(
        &format!("{}/{}", USER_OV, APP),
        "[Context]\nshared=network;\nfilesystems=!host;~/Notes:ro;\n",
    );
    let o = e.show();
    assert!(o.status.success(), "{}", stderr(&o));
    let out = stdout(&o);
    assert!(out.contains("shared=ipc;network;\n"), "{}", out);
    assert!(
        out.contains("filesystems=xdg-run/gvfsd;xdg-run/gvfs;~/Notes:ro;\n"),
        "{}",
        out
    );
    // a Flatpak override still restricts what the runtime override granted
    e.put("fp-user/overrides/global", "[Context]\nshared=!network;\n");
    let out = stdout(&e.show());
    assert!(out.contains("shared=ipc;\n"), "{}", out);
    // a broken runtime override aborts
    e.put(&format!("{}/global", USER_OV), "[Context\nshared=!ipc;\n");
    let o = e.show();
    assert_eq!(o.status.code(), Some(125));
    assert!(stderr(&o).contains("permission overrides:"), "{}", stderr(&o));
    // off: the files are not read at all
    e.profile(|_| {});
    let o = e.show();
    assert!(o.status.success(), "{}", stderr(&o));
}

/// The user's runtime override directory is below the home directory of
/// the user database, not below `$XDG_DATA_HOME`: a terminal launch whose
/// `$XDG_DATA_HOME` differs masks only its own, so an app could have
/// written a file there for the next launch to apply. Such a file is named,
/// with where the directory is, and not applied.
#[test]
fn runtime_overrides_below_xdg_data_home_are_not_applied() {
    if common::nss_wrapper("runtime overrides below the test's home").is_none() {
        return; // skip-ok: common::nss_wrapper reported the skip
    }
    let e = Env::new("runtime-xdg");
    e.profile(|v| v["options"]["runtimeOverrides"] = serde_json::json!(true));
    e.put(
        &format!("data/flatnix/overrides/{}", APP),
        "[Context]\nshared=network;\nfilesystems=~/Planted;\n",
    );
    let o = e.show();
    assert!(o.status.success(), "{}", stderr(&o));
    let (out, err) = (stdout(&o), stderr(&o));
    assert!(out.contains("shared=ipc;\n"), "{}", out);
    assert!(!out.contains("Planted"), "{}", out);
    let ignored = format!("{}/{}", e.p("data/flatnix/overrides").display(), APP);
    let ov = e.p(USER_OV);
    assert!(
        err.contains(&format!("not applying {}", ignored)) && err.contains(ov.to_str().unwrap()),
        "{}",
        err
    );
    // a file in the right place applies, and the old one is still named
    e.put(&format!("{}/{}", USER_OV, APP), "[Context]\nshared=network;\n");
    let o = e.show();
    assert!(stdout(&o).contains("shared=ipc;network;\n"), "{}", stdout(&o));
    assert!(!stdout(&o).contains("Planted"), "{}", stdout(&o));
    assert!(stderr(&o).contains("not applying"), "{}", stderr(&o));
}

#[test]
fn file_access_answers_like_flatpak() {
    let e = Env::new("access");
    let home = e.home();
    std::fs::create_dir_all(format!("{}/Documents", home)).unwrap();
    std::fs::create_dir_all(format!("{}/Media/a", home)).unwrap();
    std::fs::write(format!("{}/Documents/x.txt", home), "").unwrap();
    std::fs::create_dir_all(format!("{}/.var/app/{}/data", home, APP)).unwrap();
    std::fs::create_dir_all(format!("{}/.var/app/org.example.Other", home)).unwrap();
    // home (the test's home is below /tmp, which `host` never exports): it
    // is read-write, the app's own data dir too, ~/.var/app of others is
    // hidden
    e.profile(|v| v["permissions"]["context"]["filesystems"] = serde_json::json!(["home"]));
    assert_eq!(e.access(&format!("{}/Documents", home)), "read-write");
    assert_eq!(e.access(&format!("{}/.var/app/{}", home, APP)), "read-write");
    assert_eq!(e.access(&format!("{}/.var/app/org.example.Other", home)), "hidden");
    assert_eq!(e.access("/etc/passwd"), "hidden");
    // narrowed by a Flatpak override
    e.put(&format!("fp-user/overrides/{}", APP), "[Context]\nfilesystems=!home;\n");
    assert_eq!(e.access(&format!("{}/Documents", home)), "hidden");
    assert_eq!(e.access(&format!("{}/.var/app/{}/data", home, APP)), "read-write");
    // granted read-only through the profile, and through extraBinds
    e.profile(|v| {
        v["permissions"]["context"]["filesystems"] = serde_json::json!(["~/Documents:ro"]);
        v["permissions"]["extraBinds"] = serde_json::json!([{ "src": "~/Media", "mode": "rw" }]);
    });
    assert_eq!(e.access(&format!("{}/Documents/x.txt", home)), "read-only");
    assert_eq!(e.access(&format!("{}/Media/a/b", home)), "read-write");
    assert_eq!(e.access(&format!("{}/Other", home)), "hidden");
    // both at once: permissions first, then the answer
    let prof = e.p("profile.json");
    let docs = format!("{}/Documents", home);
    let o = e.run(&[
        "--show-permissions",
        "--file-access",
        &docs,
        "--profile",
        prof.to_str().unwrap(),
    ]);
    assert!(o.status.success(), "{}", stderr(&o));
    assert!(stdout(&o).ends_with("filesystems=~/Documents:ro;\n\n[Session Bus Policy]\norg.freedesktop.FileManager1=talk\norg.gtk.vfs.*=talk\nread-only\n"), "{}", stdout(&o));
}

/// An ephemeral profile never sees the real ~/.var/app/<id> (run/ephemeral.rs):
/// --file-access says hidden for it, like for any other unexported path.
#[test]
fn file_access_of_an_ephemeral_profile_hides_the_real_data_directory() {
    let e = Env::new("access-eph");
    let home = e.home();
    std::fs::create_dir_all(format!("{}/.var/app/{}/data", home, APP)).unwrap();
    e.profile(|v| v["options"]["ephemeral"] = serde_json::json!(true));
    assert_eq!(e.access(&format!("{}/.var/app/{}", home, APP)), "hidden");
    assert_eq!(e.access(&format!("{}/.var/app/{}/data", home, APP)), "hidden");
    e.profile(|_| {});
    assert_eq!(e.access(&format!("{}/.var/app/{}", home, APP)), "read-write");
}

#[test]
fn file_access_includes_the_previous_id_of_a_renamed_app() {
    let e = Env::new("renamed");
    let home = e.home();
    let old = format!("{}/.var/app/org.example.OldName", home);
    std::fs::create_dir_all(&old).unwrap();
    assert_eq!(e.access(&old), "hidden");
    // a launch exposes the directory of the ID Flathub renamed the app
    // from (run/appdata.rs); --file-access says so, and moves nothing
    e.profile(|v| v["match"]["eolRebasedFrom"] = serde_json::json!("org.example.OldName"));
    assert_eq!(e.access(&old), "read-write");
    assert!(std::fs::symlink_metadata(&old).unwrap().is_dir());
    assert!(!std::path::Path::new(&format!("{}/.var/app/{}", home, APP)).exists());
    // not when the old ID is an installed Flatpak
    std::fs::create_dir_all(e.p("fp-user/app/org.example.OldName/current")).unwrap();
    assert_eq!(e.access(&old), "hidden");
}

#[test]
fn app_id_lookup_and_usage_errors() {
    let e = Env::new("lookup");
    // found in XDG_DATA_DIRS, but not a store path
    std::fs::create_dir_all(e.p("share/flatnix")).unwrap();
    std::fs::copy(e.p("profile.json"), e.p(&format!("share/flatnix/{}.profile.json", APP))).unwrap();
    let o = e.run(&["--show-permissions", APP]);
    assert_eq!(o.status.code(), Some(125));
    assert!(stderr(&o).contains("not a file in the Nix store"), "{}", stderr(&o));
    let o = e.run(&["--show-permissions", "org.example.Missing"]);
    assert_eq!(o.status.code(), Some(125));
    assert!(
        stderr(&o).contains("no flatnix app org.example.Missing"),
        "{}",
        stderr(&o)
    );
    let prof = e.p("profile.json");
    let prof = prof.to_str().unwrap();
    for args in [
        vec!["--show-permissions"],
        vec!["--show-permissions", APP, "extra"],
        vec!["--show-permissions", "--profile", prof, APP],
        vec!["--show-permissions", "--profile", prof, "--print-bwrap-args"],
        vec!["--file-access"],
    ] {
        let o = e.run(&args);
        assert_eq!(o.status.code(), Some(125), "{:?}: {}", args, stdout(&o));
    }
    assert!(Path::new(BIN).exists());
}

#[test]
fn not_found_names_no_directories_unless_debugging() {
    let e = Env::new("notfound");
    let share = e.p("share");
    let share = share.to_str().unwrap();
    // the modules' command is named only where it is installed
    std::fs::create_dir(e.p("bin")).unwrap();
    for (installed, hint) in [
        (false, "Pass"),
        (true, "List the installed apps with `flatnix list`, or pass"),
    ] {
        if installed {
            std::os::unix::fs::symlink(BIN, e.p("bin/flatnix")).unwrap();
        }
        let mut c = e.cmd(&["--show-permissions", "org.example.Missing"]);
        let o = forking(|| c.env("PATH", e.p("bin")).output().unwrap());
        assert_eq!(o.status.code(), Some(125));
        assert_eq!(
            stderr(&o),
            format!(
                "flatnix-run: no flatnix app org.example.Missing is installed. {} --profile <profile.json>\n",
                hint
            )
        );
    }
    // any value but empty, 0, false, no or off turns debug output on; it lists
    // the search path
    for (v, on) in [
        ("1", true),
        ("true", true),
        ("yes", true),
        ("0", false),
        ("", false),
        ("false", false),
        ("off", false),
    ] {
        let mut c = e.cmd(&["--show-permissions", "org.example.Missing"]);
        c.env("FLATNIX_DEBUG", v);
        let o = forking(|| c.output().unwrap());
        assert_eq!(o.status.code(), Some(125), "{:?}", v);
        let err = stderr(&o);
        assert_eq!(
            err.contains("flatnix-run: debug:"),
            on,
            "FLATNIX_DEBUG={:?}: {}",
            v,
            err
        );
        assert_eq!(
            err.contains(&format!("no flatnix/org.example.Missing.profile.json in {}:", share)),
            on,
            "FLATNIX_DEBUG={:?}: {}",
            v,
            err
        );
    }
}

#[test]
fn help_version_and_usage() {
    let e = Env::new("help");
    let o = e.run(&["--help"]);
    assert!(o.status.success(), "{}", stderr(&o));
    let help = stdout(&o);
    for opt in [
        "--profile <profile.json>",
        "--file-forwarding ",
        "--project <dir> ",
        "--print-bwrap-args[=lines|json] ",
        "--with-proxy ",
        "--show-permissions ",
        "--file-access <path> ",
        "--check-profile <profile.json> ",
        "docs/interfaces.md",
        "FLATNIX_DEBUG=1",
        "any value but empty, 0, false, no or off",
    ] {
        assert!(help.contains(opt), "--help lacks {:?}:\n{}", opt, help);
    }
    assert_eq!(stdout(&e.run(&["-h"])), help);
    let o = e.run(&["--version"]);
    assert!(o.status.success());
    assert_eq!(stdout(&o), format!("flatnix-run {}\n", env!("CARGO_PKG_VERSION")));
    // --check-profile without a file is a usage error, not a silent 125
    let o = e.run(&["--check-profile"]);
    assert_eq!(o.status.code(), Some(125));
    assert!(
        stderr(&o).starts_with("flatnix-run: --check-profile needs at least one profile.json\nusage:"),
        "{}",
        stderr(&o)
    );
    assert!(stdout(&o).is_empty());
}

#[test]
fn messages_after_the_profile_name_the_app() {
    let e = Env::new("tag");
    e.put(
        &format!("fp-user/overrides/{}", APP),
        "[Context]\nshared=!network;ipc:x;\n",
    );
    let o = e.show();
    assert_eq!(o.status.code(), Some(125));
    assert!(
        stderr(&o).starts_with(&format!("flatnix-run[{}]: ", APP)),
        "{}",
        stderr(&o)
    );
    // before a profile is loaded there is no app to name
    let o = e.run(&["--bogus"]);
    assert!(
        stderr(&o).starts_with("flatnix-run: unknown option --bogus"),
        "{}",
        stderr(&o)
    );
}

#[test]
fn closed_or_full_stdout_never_aborts() {
    let e = Env::new("stdout");
    let prof = e.p("profile.json");
    let prof = prof.to_str().unwrap();
    // (arguments, whether stdout is written here: the dry run needs a real
    // profile, so here it fails before printing and only must not abort)
    let cases: [(&[&str], bool); 5] = [
        (&["--help"], true),
        (&["--version"], true),
        (&["--show-permissions", "--profile", prof], true),
        (&["--check-profile", prof], true),
        (&["--print-bwrap-args=lines", "--profile", prof], false),
    ];
    for (args, prints) in cases {
        let mut c = e.cmd(args);
        c.stdout(Stdio::from(closed_pipe())).stderr(Stdio::piped());
        let o = forking(|| c.output().unwrap());
        assert_no_abort(&format!("{:?} | (closed)", args), &o);
        if prints {
            // 128 + SIGPIPE, quietly
            assert_eq!(o.status.code(), Some(141), "{:?}: {}", args, stderr(&o));
            assert_eq!(stderr(&o), "", "{:?}", args);
        }
        let Some(full) = dev_full() else {
            continue;
        };
        let mut c = e.cmd(args);
        c.stdout(Stdio::from(full)).stderr(Stdio::piped());
        let o = forking(|| c.output().unwrap());
        assert_no_abort(&format!("{:?} > /dev/full", args), &o);
        if prints {
            assert_eq!(o.status.code(), Some(1), "{:?}: {}", args, stderr(&o));
            assert!(stderr(&o).contains(": stdout: "), "{:?}: {}", args, stderr(&o));
        }
    }
    // nor a full stderr
    if let Some(full) = dev_full() {
        let mut c = e.cmd(&["--bogus"]);
        c.stderr(Stdio::from(full));
        let o = forking(|| c.output().unwrap());
        assert_eq!(o.status.signal(), None);
        assert_eq!(o.status.code(), Some(125));
    }
}

/// A Flathub-matched app (or one with an explicit appId) whose ID is also
/// an installed Flatpak's shares that Flatpak's data and permissions
/// (security-tradeoffs.md 4.5): `--show-permissions` and `--file-access`
/// say so on stderr, and the keyfile on stdout stays the same.
#[test]
fn same_id_as_an_installed_flatpak_is_reported() {
    let e = Env::new("sameid");
    let plain = e.show();
    assert!(plain.status.success(), "{}", stderr(&plain));
    assert!(!stderr(&plain).contains("Flatpak installed in"), "{}", stderr(&plain));
    std::fs::create_dir_all(e.p("fp-user/app/org.gnome.TextEditor/current")).unwrap();
    for method in ["metainfo", "override"] {
        e.profile(|v| v["match"]["method"] = serde_json::json!(method));
        let o = e.show();
        assert!(o.status.success(), "{}", stderr(&o));
        assert_eq!(o.stdout, plain.stdout, "{}", method);
        let err = stderr(&o);
        let fp = e.p("fp-user");
        assert!(
            err.contains(&format!(
                "app ID org.gnome.TextEditor is also the ID of the Flatpak installed in {}",
                fp.display()
            )),
            "{}: {}",
            method,
            err
        );
        assert!(err.contains("~/.var/app/org.gnome.TextEditor"), "{}", err);
        assert!(err.contains("$XDG_RUNTIME_DIR/app/org.gnome.TextEditor"), "{}", err);
        assert!(err.contains("security.flatnix.apps.<name>.appId"), "{}", err);
        assert_eq!(err.matches("Flatpak installed in").count(), 1, "{}", err);
        let prof = e.p("profile.json");
        let o = e.run(&["--profile", prof.to_str().unwrap(), "--file-access", "/usr/share"]);
        assert!(o.status.success(), "{}", stderr(&o));
        assert!(stderr(&o).contains("Flatpak installed in"), "{}", stderr(&o));
    }
}

/// `--show-permissions` names an ephemeral data directory and resource
/// limits after the keyfile, as keyfile comments (the output stays a
/// keyfile); a profile without them prints nothing of the kind.
#[test]
fn show_permissions_names_ephemeral_and_limits() {
    let e = Env::new("show-eph");
    let o = e.show();
    assert!(o.status.success(), "{}", stderr(&o));
    assert!(
        !stdout(&o).contains("Ephemeral") && !stdout(&o).contains("limits"),
        "{}",
        stdout(&o)
    );
    e.profile(|v| {
        v["options"]["ephemeral"] = serde_json::json!(true);
        v["options"]["systemdScope"] = serde_json::json!(true);
        v["options"]["limits"] =
            serde_json::json!({ "memoryMax": 2u64 << 30, "cpuQuota": 150, "ioWeight": 20, "tasksMax": 512 });
    });
    let o = e.show();
    assert!(o.status.success(), "{}", stderr(&o));
    let out = stdout(&o);
    assert!(
        out.contains(&format!(
            "\n# Ephemeral: ~/.var/app/{} is a fresh, memory-backed directory for each launch, deleted when the app exits\n",
            APP
        )),
        "{}",
        out
    );
    assert!(
        out.contains("\n# Resource limits: memoryMax=2G cpuQuota=150% ioWeight=20 tasksMax=512\n"),
        "{}",
        out
    );
    for l in out
        .lines()
        .filter(|l| l.contains("Ephemeral") || l.contains("Resource limits"))
    {
        assert!(l.starts_with('#'), "not a comment: {}", l);
    }
}

/// The answer about one path comes without the warning about lost files. Both
/// together are `--show-permissions`, which has it.
#[test]
fn file_access_does_not_warn_about_lost_files() {
    let e = Env::new("access-lost");
    e.profile(|v| v["permissions"]["context"]["filesystems"] = serde_json::json!(["xdg-download"]));
    let prof = e.p("profile.json");
    let ask = |args: &[&str]| {
        let o = e.run(&[&["--profile", prof.to_str().unwrap()], args].concat());
        assert!(o.status.success(), "{}", stderr(&o));
        stderr(&o).matches("is lost when it closes").count()
    };
    let downloads = format!("{}/Downloads", e.home());
    assert_eq!(ask(&["--file-access", &downloads]), 0);
    assert_eq!(ask(&["--show-permissions"]), 1);
    assert_eq!(ask(&["--show-permissions", "--file-access", &downloads]), 1);
}

/// Looking for lost files reads the override files a second time and says
/// nothing about them.
#[test]
fn override_files_are_warned_about_once() {
    let e = Env::new("override-warnings");
    e.profile(|v| v["permissions"]["context"]["filesystems"] = serde_json::json!(["xdg-download"]));
    e.put("fp-user/overrides/global", "[Context]\nfilesystems=teleport;\n");
    let o = e.show();
    assert!(o.status.success(), "{}", stderr(&o));
    let err = stderr(&o);
    assert_eq!(err.matches("ignoring unknown entry").count(), 1, "{}", err);
    assert_eq!(err.matches("is lost when it closes").count(), 1, "{}", err);
}
