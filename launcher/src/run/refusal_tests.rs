// SPDX-License-Identifier: GPL-3.0-or-later
//
// Unit tests of the launcher's refusals in run/mod.rs: the extraBinds
// source and destination rules (architecture.md 6.11) on the realpath of
// the source, the masks of the hidden directories below a bind of one of
// their parents, the persist-path walk (mkdir_open_beneath), the seccomp
// filter that must exist, and bwrap's argument limit. Everything runs in a
// throwaway directory.

use super::*;

use std::os::unix::fs::symlink;

struct Dir(String);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn tmp(name: &str) -> Dir {
    let d = std::env::temp_dir().join(format!("flatnix-refusal-{}-{}", name, std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    Dir(d.canonicalize().unwrap().to_str().unwrap().to_string())
}

/// A host below `d`: home `<d>/home`, runtime directory `<d>/rt` (given as
/// the link `<d>/rt-link`, as `$XDG_RUNTIME_DIR` may be).
fn host(d: &str) -> Host {
    for p in ["home/.local/share/flatnix/overrides", "rt"] {
        std::fs::create_dir_all(format!("{}/{}", d, p)).unwrap();
    }
    let _ = symlink(format!("{}/rt", d), format!("{}/rt-link", d));
    Host {
        uid: 1000,
        gid: 100,
        user: "u".into(),
        real_name: "U".into(),
        home: format!("{}/home", d),
        pw_home: format!("{}/home", d),
        runtime_dir: format!("{}/rt-link", d),
        real_rt: format!("{}/rt", d),
        config_home: format!("{}/home/.config", d),
        cache_home: format!("{}/home/.cache", d),
        data_home: format!("{}/home/.local/share", d),
    }
}

fn check(src: &str, dest: &str, mode: &str, h: &Host) -> std::result::Result<(), String> {
    check_extra_bind(src, dest, mode, h).map_err(|e| {
        assert_eq!(e.code, util::EXIT_USAGE, "{}", e.msg);
        e.msg
    })
}

/// A source that is a link to (or below, or above) a path the modules
/// refuse is refused at launch too: the evaluation-time check cannot see
/// links. The secrets are written out here, so that one that
/// lib/data/shared-lists.json loses fails.
#[test]
fn extra_bind_sources_are_checked_on_their_realpath() {
    let d = tmp("secret");
    let d = d.0.as_str();
    let h = host(d);
    std::fs::create_dir_all(format!("{}/links", d)).unwrap();
    std::fs::create_dir_all(format!("{}/ok/sub", d)).unwrap();
    std::fs::create_dir_all(format!("{}/home/Documents", d)).unwrap();
    std::fs::create_dir_all(format!("{}/home/.var/app/org.example.Other", d)).unwrap();
    std::fs::create_dir_all(format!("{}/home/.var/cli/tool", d)).unwrap();
    std::fs::create_dir_all(format!("{}/rt/pulse", d)).unwrap();
    let mut n = 0;
    let mut link_to = |target: &str| {
        n += 1;
        let l = format!("{}/links/l{}", d, n);
        symlink(target, &l).unwrap();
        l
    };
    // every secret of the runtime directory, as a file or directory,
    // and a path below it
    let mut refused: Vec<String> = Vec::new();
    for e in [
        ".flatpak",
        ".flatpak-helper",
        ".dbus-proxy",
        ".flatnix",
        "bus",
        "systemd",
        "at-spi",
        "doc",
        "app",
        "wayland-0",
        "wayland-1.lock",
    ] {
        let p = format!("{}/rt/{}", d, e);
        if e == "bus" || e.starts_with("wayland-") {
            std::fs::write(&p, "").unwrap();
        } else {
            std::fs::create_dir_all(format!("{}/sub", p)).unwrap();
            refused.push(link_to(&format!("{}/sub", p)));
        }
        refused.push(link_to(&p));
        // and spelled through the logical $XDG_RUNTIME_DIR
        refused.push(format!("{}/rt-link/{}", d, e));
    }
    // the runtime directory itself, and above it
    refused.push(link_to(&format!("{}/rt", d)));
    refused.push(link_to(d));
    refused.push("/".into());
    // the secret host paths, at, below and above them
    for s in [
        "/run/dbus",
        "/run/systemd",
        "/run/flatpak",
        "/proc",
        "/nix/var",
        "/tmp/.X11-unix",
    ] {
        refused.push(s.to_string());
        refused.push(format!("{}/x", s));
        refused.push(util::dirname(s));
    }
    refused.push(link_to("/proc/self"));
    refused.push(link_to("/proc"));
    refused.push("/var/run/dbus".into());
    // other apps' data: ~/.var/app, ~/.var, the home and above
    refused.push(link_to(&format!("{}/home/.var/app/org.example.Other", d)));
    refused.push(link_to(&format!("{}/home/.var", d)));
    refused.push(format!("{}/home", d));
    // not existing yet (`create`): judged by where it would be created
    refused.push(format!("{}/x/y", link_to(&format!("{}/rt/doc", d))));
    for src in &refused {
        let e = check(src, "/srv/x", "ro", &h).expect_err(src);
        assert!(e.contains("never bound"), "{}: {}", src, e);
        assert!(check(src, "/srv/x", "rw", &h).is_err(), "{}", src);
    }
    // what the rules allow stays allowed
    for src in [
        format!("{}/ok", d),
        link_to(&format!("{}/ok/sub", d)),
        format!("{}/home/Documents", d),
        format!("{}/home/.var/cli/tool", d),
        format!("{}/rt/pulse", d),
        format!("{}/rt/doc-like", d),
        format!("{}/rt/x-wayland-0", d),
        "/tmp/not-x11".into(),
        "/nix/store".into(),
        "/run/user-data".into(),
    ] {
        assert_eq!(check(&src, "/srv/x", "ro", &h), Ok(()), "{}", src);
    }
    // a $HOME that is not the home of the user database: the rules hold
    // for both
    std::fs::create_dir_all(format!("{}/elsewhere/.var/app", d)).unwrap();
    let h = Host {
        home: format!("{}/elsewhere", d),
        ..h
    };
    for src in ["home", "home/.var/app/org.example.Other", "elsewhere", "elsewhere/.var"] {
        let e = check(&format!("{}/{}", d, src), "/srv/x", "ro", &h).expect_err(src);
        assert!(e.contains("never bound"), "{}: {}", src, e);
    }
    assert_eq!(check(&format!("{}/home/Documents", d), "/srv/x", "ro", &h), Ok(()));
}

/// The destination rules and the other source rules of check_extra_bind.
#[test]
fn extra_bind_destinations_and_modes() {
    let d = tmp("dest");
    let d = d.0.as_str();
    let h = host(d);
    std::fs::create_dir_all(format!("{}/ok", d)).unwrap();
    std::fs::create_dir_all(format!("{}/home/.local/share/flatnix/overrides/sub", d)).unwrap();
    symlink(
        format!("{}/home/.local/share/flatnix/overrides", d),
        format!("{}/ov-link", d),
    )
    .unwrap();
    let ok = format!("{}/ok", d);
    let store = "/nix/store/00000000000000000000000000000000-x";
    let other = "/nix/store/11111111111111111111111111111111-y";
    let c = |src: &str, dest: &str, mode: &str| check_extra_bind(src, dest, mode, &h).map_err(|e| e.msg);
    for (dest, mode, want) in [
        ("/", "ro", "destination / is forbidden"),
        ("//", "ro", "destination // is forbidden"),
        ("/proc/x", "ro", "forbidden"),
        ("/proc", "ro", "forbidden"),
        ("/run/host/x", "ro", "forbidden"),
        ("/run/flatpak/x", "ro", "forbidden"),
        ("/.flatpak-info", "ro", "forbidden"),
        ("/run/user/1000/.flatpak", "ro", "forbidden"),
        ("/run/user/1000/.flatpak/1/info", "ro", "forbidden"),
        ("/srv/../proc/1", "ro", "forbidden"),
        (other, "ro", "under /nix is forbidden"),
        (store, "ro", "under /nix is forbidden"),
        ("/nix/var/nix", "ro", "under /nix is forbidden"),
        ("/nix", "ro", "under /nix is forbidden"),
        (store, "rw", "under /nix is forbidden"),
        ("/tmp/x", "dev", "mode dev is only allowed for /dev/*"),
    ] {
        let e = c(&ok, dest, mode).expect_err(dest);
        assert!(e.contains(want), "{} {}: {}", dest, mode, e);
    }
    for (dest, mode) in [("/dev/dri", "dev"), ("/srv/x", "rw"), ("/run/user/1000/x", "ro")] {
        assert_eq!(c(&ok, dest, mode), Ok(()), "{} {}", dest, mode);
    }
    // a store path to itself, read-only, even outside the closure
    assert_eq!(c(other, other, "ro"), Ok(()));
    // the permission override directory, directly or through a link
    for src in [
        format!("{}/home/.local/share/flatnix/overrides", d),
        format!("{}/home/.local/share/flatnix/overrides/sub", d),
        format!("{}/ov-link/sub", d),
    ] {
        let e = c(&src, "/srv/x", "ro").expect_err(&src);
        assert!(e.contains("permission override directory"), "{}: {}", src, e);
    }
}

/// A home directory may have a reserved name in its path. A directory next to
/// it whose name begins like it is no part of it.
#[test]
fn the_home_directory_may_have_any_name() {
    let d = tmp("home-name");
    let mut h = host(&d.0);
    let at = |h: &Host, dest: &str| check("/srv/src", dest, "ro", h).is_ok();
    assert!(at(&h, &format!("{}.flatnix/x", h.home)));
    assert!(!at(&h, &format!("{}/.flatnix/x", h.home)));
    h.home = "/srv/.flatnix/u".into();
    assert!(at(&h, "/srv/.flatnix/u/x"));
    assert!(!at(&h, "/srv/.flatnix/u/.flatpak"));
    assert!(!at(&h, "/srv/.flatnix/u2/x"));
}

/// The builder's test reads the same file (lib/tests/test_mkprofile.py): both
/// sides refuse the same destinations.
#[test]
fn the_shared_bind_destinations() {
    let d = tmp("table");
    let h = host(&d.0);
    let table: serde_json::Value =
        serde_json::from_str(include_str!("../../../tests/fixtures/bind-destinations.json")).unwrap();
    for (list, refused) in [("refused", true), ("accepted", false)] {
        let rows = table[list].as_array().unwrap();
        assert!(!rows.is_empty(), "{}", list);
        let wrong = rows.iter().filter(|row| {
            let dest = expand_bind_path(row["dest"].as_str().unwrap(), &h, true);
            let (src, mode) = (row["src"].as_str(), row["mode"].as_str());
            let got = check_extra_bind(src.unwrap_or("/srv/src"), &dest, mode.unwrap_or("ro"), &h);
            got.is_err() != refused
        });
        let wrong: Vec<String> = wrong.map(|row| row.to_string()).collect();
        assert!(wrong.is_empty(), "not {}:\n{}", list, wrong.join("\n"));
    }
}

/// The arguments `mask_hidden_below` adds after a bind of `src` at `dest`.
fn masks(h: &Host, src: &str, dest: &str, writable: bool) -> Vec<String> {
    let mut bw = Bwrap::new(true);
    bw.add(&[if writable { "--bind" } else { "--ro-bind" }, src, dest]);
    mask_hidden_below(&mut bw, h, src, dest, writable, &[]).unwrap();
    bw.render_dry().split_off(3)
}

/// A bind of a parent of a hidden directory (the runtime override directory,
/// Flatpak's user directory) gets a tmpfs over it, at the destination.
/// Nothing else does.
#[test]
fn hidden_dirs_masked_below_parent_binds() {
    if std::env::var_os("FLATPAK_USER_DIR").is_some() {
        crate::test_skip("FLATPAK_USER_DIR is set: the test needs the default directory");
        return;
    }
    let d = tmp("mask");
    let d = d.0.as_str();
    let h = host(d);
    let share = format!("{}/home/.local/share", d);
    symlink(&share, format!("{}/share-link", d)).unwrap();
    std::fs::create_dir_all(format!("{}/home/Documents", d)).unwrap();
    // Flatpak's directory does not exist: the app cannot create it below a
    // read-only bind
    assert_eq!(
        masks(&h, &share, &share, false),
        [
            "--ro-bind-fd",
            &format!("{{fd:pin:{}/flatnix}}", share),
            &format!("{}/flatnix", share),
            "--tmpfs",
            &format!("{}/flatnix/overrides", share)
        ]
    );
    std::fs::create_dir_all(format!("{}/home/.local/share/flatpak", d)).unwrap();
    assert_eq!(
        masks(&h, &format!("{}/share-link", d), "/srv/share/", false),
        [
            "--ro-bind-fd",
            &format!("{{fd:pin:{}/flatnix}}", share),
            "/srv/share/flatnix",
            "--tmpfs",
            "/srv/share/flatnix/overrides",
            "--tmpfs",
            "/srv/share/flatpak"
        ]
    );
    assert_eq!(
        masks(&h, &format!("{}/flatnix", share), "/x", false),
        ["--tmpfs", "/x/overrides"]
    );
    let none: [&str; 0] = [];
    // the directory itself: check_extra_bind refuses the override directory,
    // a bind of Flatpak's is the user's choice
    for src in [
        format!("{}/home/Documents", d),
        format!("{}/missing", d),
        format!("{}/flatnix/overrides", share),
        format!("{}/flatpak", share),
    ] {
        assert_eq!(masks(&h, &src, "/x", true), none, "{}", src);
    }
}

/// The directories between a writable bind and the masks are bound over
/// themselves (at the destination), so that none can be renamed to plant a
/// fresh directory on the host. Every pin comes before the first mask, and
/// none is bound by path.
#[test]
fn hidden_dir_parents_pinned_below_parent_binds() {
    if std::env::var_os("FLATPAK_USER_DIR").is_some() {
        crate::test_skip("FLATPAK_USER_DIR is set: the test needs the default directory");
        return;
    }
    let d = tmp("pin");
    let d = d.0.as_str();
    let h = host(d);
    let home = format!("{}/home", d);
    let share = format!("{}/.local/share", home);
    symlink(&share, format!("{}/share-link", d)).unwrap();
    let flatnix = format!("{}/flatnix", share);
    let pin = |p: &str| format!("{{fd:pin:{}}}", p);
    assert_eq!(
        masks(&h, &home, "/srv/h/", true),
        [
            "--bind-fd",
            &pin(&format!("{}/.local", home)),
            "/srv/h/.local",
            "--bind-fd",
            &pin(&share),
            "/srv/h/.local/share",
            "--bind-fd",
            &pin(&flatnix),
            "/srv/h/.local/share/flatnix",
            "--tmpfs",
            "/srv/h/.local/share/flatnix/overrides",
            // missing, but a real launch creates it
            "--tmpfs",
            "/srv/h/.local/share/flatpak",
        ]
    );
    assert_eq!(
        masks(&h, &format!("{}/share-link", d), "/s", true)[..3],
        ["--bind-fd", pin(&flatnix).as_str(), "/s/flatnix"]
    );
    // the bind is the directory's parent: nothing between them
    assert_eq!(masks(&h, &flatnix, "/x", true), ["--tmpfs", "/x/overrides"]);
}

/// An app that already runs can put a link in the place of a directory above
/// a hidden one after the checks. The launch does not mount what it leads
/// to, whichever step finds it.
#[test]
fn a_link_that_appears_above_a_hidden_dir_is_refused() {
    let d = tmp("pin-link");
    let d = d.0.as_str();
    let h = host(d);
    let own = format!("{}/home/.var/app/org.x.Y", d);
    let above = format!("{}/data/s", own);
    let ov = format!("{}/home/.local/share/flatnix/overrides", d);
    for p in [&format!("{}/d", above), &format!("{}/keys", d)] {
        std::fs::create_dir_all(p).unwrap();
    }
    std::fs::remove_dir(&ov).unwrap();
    symlink(format!("{}/d", above), &ov).unwrap();
    // as prepare_full finds and opens them
    let mut hide = HiddenPlaces::new(std::slice::from_ref(&own), Vec::new());
    hide.look(&h, false);
    let swap = || {
        std::fs::rename(&above, format!("{}/old", own)).unwrap();
        symlink(format!("{}/keys", d), &above).unwrap();
    };
    let undo = || {
        std::fs::remove_file(&above).unwrap();
        std::fs::rename(format!("{}/old", own), &above).unwrap();
    };
    let open = |p: &str| util::open_fd(p, libc::O_PATH | libc::O_CLOEXEC, 0).unwrap();
    let data = format!("{}/data", own);
    for opt in ["--bind-fd", "--ro-bind-fd", "--bind"] {
        let mount = || {
            let mut bw = Bwrap::new(false);
            match opt {
                "--bind" => bw.add(&[opt, &data, "/var/data"]),
                _ => bw.add_host_fd(opt, "x", FdSource::Owned(open(&data)), &data, "/var/data"),
            }
            bw
        };
        let mut bw = mount();
        hide_in_mounts(&mut bw, &hide, usize::MAX).unwrap();
        assert_eq!(bw.mounts().len(), 3, "{}", opt);
        let mut bw = mount();
        swap();
        hide.look(&h, false);
        let e = hide_in_mounts(&mut bw, &hide, usize::MAX).unwrap_err();
        assert_eq!(e.code, util::EXIT_USAGE);
        assert!(e.msg.contains("s is a symbolic link"), "{}: {}", opt, e.msg);
        assert_eq!(bw.mounts().len(), 1, "{}", opt);
        undo();
    }
    // the exports pin it too
    let mut ex = Exports::new(Vec::new());
    ex.add_path_expose_own(FsMode::ReadWrite, &own).unwrap();
    ex.add_path_hidden(&format!("{}/d", above)).unwrap();
    swap();
    let e = ex.pin_hidden().unwrap_err();
    assert!(e.msg().contains("changed while it was checked"), "{}", e.msg());
    assert!(!ex.path_is_visible(&format!("{}/keys", d)));
    undo();
    ex.pin_hidden().unwrap();
    // and nothing is created through it
    swap();
    assert!(mkdir_real(&format!("{}/new", above), 0o755).is_err());
    assert!(!util::exists(&format!("{}/keys/new", d)));
}

/// Below a writable bind a missing hidden directory is created before it is
/// masked, below a read-only one it is not.
#[test]
fn missing_hidden_dir_created_below_writable_parent_binds() {
    if std::env::var_os("FLATPAK_USER_DIR").is_some() {
        crate::test_skip("FLATPAK_USER_DIR is set: the test needs the default directory");
        return;
    }
    let d = tmp("mask-create");
    let h = host(&d.0);
    let share = format!("{}/home/.local/share", d.0);
    let flatpak = format!("{}/flatpak", share);
    for writable in [false, true] {
        assert_eq!(
            hidden_below(&h, &share, writable, false, &[])
                .unwrap()
                .contains(&"flatpak".to_string()),
            writable
        );
        assert_eq!(util::is_dir(&flatpak), writable);
    }
}

/// The persist-path walk: creates each level below the directory, never
/// leaves it through `..` or a symbolic link, and never follows one.
#[test]
fn mkdir_open_beneath_stays_below() {
    let d = tmp("beneath");
    let d = d.0.as_str();
    let base = format!("{}/base", d);
    std::fs::create_dir_all(&base).unwrap();
    std::fs::create_dir_all(format!("{}/outside", d)).unwrap();
    symlink(format!("{}/outside", d), format!("{}/link", base)).unwrap();
    symlink(format!("{}/dangling", d), format!("{}/dangle", base)).unwrap();
    std::fs::write(format!("{}/file", base), "").unwrap();
    let dfd = util::open_fd(&base, libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC, 0).unwrap();
    let mk = |rel: &str| mkdir_open_beneath(dfd.as_raw_fd(), rel, 0o755);
    // both levels, and an fd of the last one
    let fd = mk("a/b").unwrap();
    assert!(util::is_dir(&format!("{}/a/b", base)));
    assert_eq!(
        util::realpath(&format!("/proc/self/fd/{}", fd.as_raw_fd())),
        Some(format!("{}/a/b", base))
    );
    assert!(mk("a/b").is_ok(), "existing directories are reused");
    assert!(mk("./a//b/").is_ok());
    for rel in ["../x", "a/../../x", "a/./..", "..", "a/b/../../../outside"] {
        let e = mk(rel).expect_err(rel);
        assert!(e.contains("'..'"), "{}: {}", rel, e);
    }
    assert!(!util::exists(&format!("{}/x", d)));
    for rel in ["link", "link/x", "dangle", "dangle/x"] {
        let e = mk(rel).expect_err(rel);
        assert!(e.contains("Symbolic link"), "{}: {}", rel, e);
    }
    assert!(!util::exists(&format!("{}/outside/x", d)));
    assert!(util::lstat(&format!("{}/dangling", d)).is_none());
    assert!(mk("file").is_err());
    assert!(mk("file/x").is_err());
}

/// A missing, empty or truncated seccomp filter is a hard error, and the
/// filter of the app's features is never replaced by another one.
#[test]
fn seccomp_filter_fails_closed() {
    let d = tmp("seccomp");
    let d = d.0.as_str();
    std::fs::write(format!("{}/base.bpf", d), [0u8; 16]).unwrap();
    std::fs::write(format!("{}/empty.bpf", d), b"").unwrap();
    std::fs::write(format!("{}/short.bpf", d), [0u8; 12]).unwrap();
    std::fs::create_dir_all(format!("{}/dir.bpf", d)).unwrap();
    assert!(open_seccomp_filter(&format!("{}/base.bpf", d)).is_ok());
    let name = seccomp_filter_name_userns(FEATURE_DEVEL, None);
    assert_eq!(name, "devel");
    for f in [
        format!("{}.bpf", name),
        "empty.bpf".into(),
        "short.bpf".into(),
        "dir.bpf".into(),
    ] {
        let path = format!("{}/{}", d, f);
        let e = open_seccomp_filter(&path).expect_err(&f);
        assert_eq!(e.code, util::EXIT_SETUP, "{}", e.msg);
        assert!(e.msg.starts_with(&format!("seccomp filter {}", path)), "{}", e.msg);
    }
}

/// The export guard covers the flatnix and Flatpak runtime-directory
/// entries under both spellings of the runtime directory.
#[test]
fn export_guard_covers_both_runtime_dirs() {
    let d = tmp("guard");
    let h = host(&d.0);
    let g = export_guard(&h);
    for e in [".flatpak", ".flatpak-helper", ".dbus-proxy", ".flatnix"] {
        for rt in [&h.real_rt, &h.runtime_dir] {
            let p = format!("{}/{}", rt, e);
            assert!(g.contains(&p), "{} not in {:?}", p, g);
        }
    }
}

/// A hidden directory that does not exist gets no mask, so export_context
/// creates Flatpak's user directory and ~/.var/cli when the sandbox could
/// create them (a read-write `home` or `xdg-data`), and only then.
#[test]
fn missing_hidden_dirs_are_created_when_the_sandbox_could_create_them() {
    if std::env::var_os("FLATPAK_USER_DIR").is_some() {
        crate::test_skip("FLATPAK_USER_DIR is set: the test would create directories there");
        return;
    }
    for (fs, created) in [
        ("home", true),
        ("xdg-data", true),
        ("home:ro", false),
        ("~/Documents", false),
    ] {
        let d = tmp(&format!("create-{}", fs.replace(['/', ':', '~'], "_")));
        let h = host(&d.0);
        std::fs::create_dir_all(format!("{}/Documents", h.home)).unwrap();
        let mut ctx = Context::default();
        let (path, mode) = crate::context::parse_filesystem(fs, false).unwrap();
        ctx.filesystems.push((path, mode));
        let mut ex = Exports::new(export_guard(&h));
        let special = host::user_special_dirs(&h.config_home, &h.home);
        export_context(&ctx, &mut ex, &h, &special, None, &[], false, true);
        let flatpak = format!("{}/flatpak", h.data_home);
        let cli = format!("{}/.var/cli", h.home);
        assert_eq!(util::is_dir(&flatpak), created, "{}: {}", fs, flatpak);
        // ~/.var/cli only where the whole home is writable
        assert_eq!(util::is_dir(&cli), fs == "home", "{}: {}", fs, cli);
        if created {
            assert_eq!(ex.path_get_mode(&flatpak), FsMode::None, "{}", fs);
        }
    }
}

/// A host whose launch sets another `$XDG_DATA_HOME` (`<d>/home/.xdg/data`)
/// than the session: a terminal whose shell start-up file sets it, while
/// desktop and portal launches get the default.
fn host_moved_data_home(d: &str) -> Host {
    let mut h = host(d);
    h.data_home = format!("{}/home/.xdg/data", d);
    std::fs::create_dir_all(format!("{}/flatnix/overrides", h.data_home)).unwrap();
    std::fs::create_dir_all(format!("{}/home/.local/share/flatpak", d)).unwrap();
    h
}

/// The runtime override directory and Flatpak's user directory are hidden
/// at their place below the passwd home whatever the launch's
/// `$XDG_DATA_HOME`: else an app with home access in a terminal launch
/// could plant a file there that the next desktop launch applies.
#[test]
fn override_and_flatpak_dirs_hidden_whatever_xdg_data_home() {
    if std::env::var_os("FLATPAK_USER_DIR").is_some() {
        crate::test_skip("FLATPAK_USER_DIR is set: the test would create directories there");
        return;
    }
    let d = tmp("xdgdata");
    let h = host_moved_data_home(&d.0);
    let share = format!("{}/home/.local/share", d.0);
    let ov = format!("{}/flatnix/overrides", share);
    for fs in [
        "home".to_string(),
        "~/.local".to_string(),
        "~/.local/share".to_string(),
        "~/.local/share/flatnix".to_string(),
        "~/.local/share/flatnix/overrides".to_string(),
        share.clone(),
        ov.clone(),
    ] {
        let mut ctx = Context::default();
        let (path, mode) = crate::context::parse_filesystem(&fs, false).unwrap();
        ctx.filesystems.push((path, mode));
        let mut ex = Exports::new(export_guard(&h));
        let special = host::user_special_dirs(&h.config_home, &h.home);
        export_context(&ctx, &mut ex, &h, &special, None, &[], false, true);
        assert_eq!(ex.path_get_mode(&ov), FsMode::None, "{}: {}", fs, ov);
        assert_eq!(ex.path_get_mode(&format!("{}/x", ov)), FsMode::None, "{}", fs);
        let fp = format!("{}/flatpak", share);
        assert_eq!(ex.path_get_mode(&fp), FsMode::None, "{}: {}", fs, fp);
    }
}

/// The override directory an extraBinds source may not reach is the one
/// below the passwd home, not the one below the launch's `$XDG_DATA_HOME`.
#[test]
fn extra_bind_refuses_the_override_dir_whatever_xdg_data_home() {
    let d = tmp("xdgdata-bind");
    let h = host_moved_data_home(&d.0);
    let ov = format!("{}/home/.local/share/flatnix/overrides", d.0);
    let e = check(&ov, "/srv/x", "rw", &h).expect_err(&ov);
    assert!(e.contains("permission override directory"), "{}", e);
    assert_eq!(
        masks(&h, &format!("{}/home/.local/share", d.0), "/x", false)[3..5],
        ["--tmpfs", "/x/flatnix/overrides"]
    );
}

/// Runtime overrides are read from the directory below the passwd home
/// only: a file in `$XDG_DATA_HOME/flatnix/overrides` of another value is
/// not applied (an app could have written it in a launch that did not mask
/// that place), and a launch without a passwd home reads only
/// /etc/flatnix/overrides.
#[test]
fn runtime_overrides_read_below_the_passwd_home_only() {
    let d = tmp("xdgdata-read");
    let mut h = host_moved_data_home(&d.0);
    assert_eq!(
        user_override_dirs(&h),
        vec![
            "/etc/flatnix/overrides".to_string(),
            format!("{}/home/.local/share/flatnix/overrides", d.0)
        ]
    );
    // $HOME does not move it either
    h.home = format!("{}/elsewhere", d.0);
    assert_eq!(
        user_override_dirs(&h)[1],
        format!("{}/home/.local/share/flatnix/overrides", d.0)
    );
    h.pw_home = String::new();
    assert_eq!(user_override_dirs(&h), vec!["/etc/flatnix/overrides".to_string()]);
    h.pw_home = "relative".into();
    assert_eq!(user_override_dirs(&h), vec!["/etc/flatnix/overrides".to_string()]);
}

/// A file left in the directory below another `$XDG_DATA_HOME` is named
/// once, with where to move it, rather than ignored in silence.
#[test]
fn files_in_the_old_override_dir_are_named() {
    let d = tmp("xdgdata-notice");
    let h = host_moved_data_home(&d.0);
    assert_eq!(ignored_overrides_notice(&h, "org.example.App"), None);
    std::fs::write(format!("{}/flatnix/overrides/org.example.App", h.data_home), "").unwrap();
    let n = ignored_overrides_notice(&h, "org.example.App").expect("notice");
    assert!(
        n.contains(&format!("{}/flatnix/overrides/org.example.App", h.data_home)),
        "{}",
        n
    );
    assert!(
        n.contains(&format!("{}/home/.local/share/flatnix/overrides", d.0)),
        "{}",
        n
    );
    // another app's file is not this launch's business; `global` is
    assert_eq!(ignored_overrides_notice(&h, "org.example.Other"), None);
    std::fs::write(format!("{}/flatnix/overrides/global", h.data_home), "").unwrap();
    assert!(ignored_overrides_notice(&h, "org.example.Other").is_some());
    // the default $XDG_DATA_HOME: one directory, nothing to name
    let d2 = tmp("xdgdata-notice-default");
    let h2 = host(&d2.0);
    std::fs::write(format!("{}/flatnix/overrides/global", h2.data_home), "").unwrap();
    assert_eq!(ignored_overrides_notice(&h2, "org.example.App"), None);
}

/// With `$HOME` pointing elsewhere than the passwd home, the other apps'
/// data and the cli homes below the passwd home stay hidden from a grant
/// that shows it.
#[test]
fn var_dirs_below_the_passwd_home_hidden_whatever_home() {
    let d = tmp("pwhome-var");
    let mut h = host(&d.0);
    h.home = format!("{}/other", d.0);
    std::fs::create_dir_all(&h.home).unwrap();
    let pw = format!("{}/home", d.0);
    for p in [".var/app/org.example.Other", ".var/cli/tool"] {
        std::fs::create_dir_all(format!("{}/{}", pw, p)).unwrap();
    }
    let mut ctx = Context::default();
    let (path, mode) = crate::context::parse_filesystem(&pw, false).unwrap();
    ctx.filesystems.push((path, mode));
    let mut ex = Exports::new(export_guard(&h));
    let special = host::user_special_dirs(&h.config_home, &h.home);
    export_context(&ctx, &mut ex, &h, &special, None, &[], false, false);
    assert_eq!(ex.path_get_mode(&pw), FsMode::ReadWrite);
    for p in [".var/app/org.example.Other", ".var/cli/tool"] {
        assert_eq!(ex.path_get_mode(&format!("{}/{}", pw, p)), FsMode::None, "{}", p);
    }
}

/// The passwd home and `$HOME` may spell one directory differently (a
/// link such as `/home -> /var/home`): the directories below the passwd
/// home are hidden wherever the grant's spelling shows them.
#[test]
fn hidden_dirs_masked_when_the_passwd_home_is_spelled_through_a_link() {
    if std::env::var_os("FLATPAK_USER_DIR").is_some() {
        crate::test_skip("FLATPAK_USER_DIR is set: the test would create directories there");
        return;
    }
    let d = tmp("pwlink");
    let mut h = host_moved_data_home(&d.0);
    symlink(&d.0, format!("{}/lnk", d.0)).unwrap();
    h.pw_home = format!("{}/lnk/home", d.0);
    let share = format!("{}/home/.local/share", d.0);
    let mut ctx = Context::default();
    let (path, mode) = crate::context::parse_filesystem("home", false).unwrap();
    ctx.filesystems.push((path, mode));
    let mut ex = Exports::new(export_guard(&h));
    let special = host::user_special_dirs(&h.config_home, &h.home);
    export_context(&ctx, &mut ex, &h, &special, None, &[], false, false);
    assert_eq!(ex.path_get_mode(&h.home), FsMode::ReadWrite);
    for p in ["flatnix/overrides", "flatpak"] {
        let p = format!("{}/{}", share, p);
        assert_eq!(ex.path_get_mode(&p), FsMode::None, "{}", p);
    }
}

/// Without a usable passwd home nothing is read from a user directory,
/// but `$XDG_DATA_HOME/flatnix/overrides` is still masked: a later launch
/// whose user database answers may read the same place.
#[test]
fn override_dir_masked_without_a_passwd_home() {
    let d = tmp("nopw");
    let mut h = host(&d.0);
    h.pw_home = String::new();
    let ov = format!("{}/flatnix/overrides", h.data_home);
    let mut ctx = Context::default();
    let (path, mode) = crate::context::parse_filesystem("home", false).unwrap();
    ctx.filesystems.push((path, mode));
    let mut ex = Exports::new(export_guard(&h));
    let special = host::user_special_dirs(&h.config_home, &h.home);
    export_context(&ctx, &mut ex, &h, &special, None, &[], false, false);
    assert_eq!(ex.path_get_mode(&ov), FsMode::None, "{}", ov);
}

/// A host whose app has the read-write grants `fs`, exported: the exports
/// and what was shared of them.
fn exported(h: &Host, fs: &[&str], binds: &[&str]) -> Exports {
    let mut ctx = Context::default();
    for f in fs {
        ctx.filesystems
            .push(crate::context::parse_filesystem(f, false).unwrap());
    }
    let mut ex = Exports::new(export_guard(h));
    for b in binds {
        ex.also_writable(b);
    }
    let special = host::user_special_dirs(&h.config_home, &h.home);
    let own = format!("{}/.var/app/org.example.App", h.home);
    std::fs::create_dir_all(format!("{}/config", own)).unwrap();
    export_context(&ctx, &mut ex, h, &special, Some(&own), &[], false, true);
    ex
}

/// The same with the mount table `mounts` (/proc/self/mountinfo).
fn exported_with_mounts(h: &Host, fs: &[&str], mounts: &str) -> Exports {
    let mut ctx = Context::default();
    for f in fs {
        ctx.filesystems
            .push(crate::context::parse_filesystem(f, false).unwrap());
    }
    let mut ex = Exports::new(export_guard(h));
    ex.set_mounts(mounts);
    let special = host::user_special_dirs(&h.config_home, &h.home);
    let own = format!("{}/.var/app/org.example.App", h.home);
    std::fs::create_dir_all(format!("{}/config", own)).unwrap();
    export_context(&ctx, &mut ex, h, &special, Some(&own), &[], false, true);
    ex
}

fn mkdirs(base: &str, dirs: &[&str]) {
    for d in dirs {
        std::fs::create_dir_all(format!("{}/{}", base, d)).unwrap();
    }
}

fn relink(target: &str, link: &str) {
    let _ = std::fs::remove_file(link);
    symlink(target, link).unwrap();
}

/// The grants of an app with a writable directory and a second grant below
/// it, which the app replaced with a link: the target is not shared.
#[test]
fn links_in_writable_places_are_not_followed() {
    let d = tmp("link-grants");
    let h = host(&d.0);
    mkdirs(
        &h.home,
        &[
            ".vmgrant/real",
            ".ssh",
            ".var/app/org.other.App",
            ".var/cli/tool",
            "Documents",
        ],
    );
    std::fs::write(format!("{}/.bashrc", h.home), "").unwrap();
    let link = format!("{}/.vmgrant/sub", h.home);
    for (target, probe) in [
        (h.home.clone(), ".bashrc"),
        (d.0.clone(), ".bashrc"),
        (format!("{}/.ssh", h.home), ".ssh"),
        ("../.ssh".into(), ".ssh"),
        (format!("{}/.bashrc", h.home), ".bashrc"),
        (format!("{}/.var/app/org.other.App", h.home), ".var/app/org.other.App"),
        (format!("{}/.var/app", h.home), ".var/app/org.other.App"),
        (format!("{}/.var/cli/tool", h.home), ".var/cli/tool"),
    ] {
        relink(&target, &link);
        for second in ["~/.vmgrant/sub", "~/.vmgrant/sub:ro", "~/.vmgrant/sub:create"] {
            let ex = exported(&h, &["~/.vmgrant:create", second], &[]);
            let p = format!("{}/{}", h.home, probe);
            assert_eq!(ex.path_get_mode(&p), FsMode::None, "{} -> {}", second, target);
            assert_eq!(ex.path_get_mode(&format!("{}/.vmgrant", h.home)), FsMode::ReadWrite);
        }
    }
    // below the link, and the order of the grants does not matter
    mkdirs(&h.home, &["secrets/in"]);
    relink(&format!("{}/secrets", h.home), &link);
    let ex = exported(&h, &["~/.vmgrant/sub/in", "~/.vmgrant"], &[]);
    assert_eq!(ex.path_get_mode(&format!("{}/secrets/in", h.home)), FsMode::None);
    // `:create` makes nothing behind the link either
    exported(&h, &["~/.vmgrant", "~/.vmgrant/sub/new:create"], &[]);
    assert!(!util::exists(&format!("{}/secrets/new", h.home)));
    // a real directory is shared as before, and so is a link to what the
    // app can write anyway
    std::fs::remove_file(&link).unwrap();
    std::fs::create_dir(&link).unwrap();
    let ex = exported(&h, &["~/.vmgrant", "~/.vmgrant/sub"], &[]);
    assert_eq!(ex.path_get_mode(&link), FsMode::ReadWrite);
    std::fs::remove_dir(&link).unwrap();
    relink("real", &link);
    let ex = exported(&h, &["~/.vmgrant", "~/.vmgrant/sub"], &[]);
    assert_eq!(ex.path_get_mode(&link), FsMode::ReadWrite);
}

/// The directory a link is in can be writable in other ways than a grant
/// of its parent.
#[test]
fn links_in_other_writable_places() {
    let d = tmp("other-places");
    let h = host(&d.0);
    mkdirs(&h.home, &["data/x", ".ssh", "Documents", ".config", "notes"]);
    let ssh = format!("{}/.ssh", h.home);
    // a grant through the user's own link: what it leads to is writable
    relink("data", &format!("{}/link", h.home));
    relink(&ssh, &format!("{}/data/made", h.home));
    let ex = exported(&h, &["~/link", "~/data/made"], &[]);
    assert_eq!(ex.path_get_mode(&format!("{}/data/x", h.home)), FsMode::ReadWrite);
    assert_eq!(ex.path_get_mode(&ssh), FsMode::None);
    // ... and by the name of the link
    let ex = exported(&h, &["~/link/made", "~/link"], &[]);
    assert_eq!(ex.path_get_mode(&ssh), FsMode::None);
    // a read-write bind elsewhere in the sandbox
    let ex = exported(&h, &["~/data/made"], &[&format!("{}/data", h.home)]);
    assert_eq!(ex.path_get_mode(&ssh), FsMode::None);
    // the app's own data directory, and another app's
    for app in ["org.example.App", "org.other.App"] {
        mkdirs(&h.home, &[&format!(".var/app/{}/config", app)]);
        let own = format!("{}/.var/app/{}/config/foo", h.home, app);
        relink(&ssh, &own);
        relink(&own, &format!("{}/.config/foo", h.home));
        let ex = exported(&h, &["xdg-config/foo", &format!("~/.var/app/{}/config/foo", app)], &[]);
        assert_eq!(ex.path_get_mode(&ssh), FsMode::None, "{}", app);
    }
    // a file that names the user directories
    let dirs = format!("{}/.config/user-dirs.dirs", h.home);
    std::fs::write(&dirs, "XDG_DOCUMENTS_DIR=\"$HOME/.ssh\"\n").unwrap();
    let ex = exported(&h, &["xdg-config/user-dirs.dirs", "xdg-documents"], &[]);
    assert_eq!(ex.path_get_mode(&ssh), FsMode::None);
    // the same file where the app cannot write it: the user's choice
    let ex = exported(&h, &["xdg-documents"], &[]);
    assert_eq!(ex.path_get_mode(&ssh), FsMode::ReadWrite);
}

/// No link, whoever made it, leads into another sandbox's data, or to a
/// directory it is itself in. A grant that names the data still works.
#[test]
fn links_into_other_sandboxes_data_are_not_followed() {
    let d = tmp("private");
    let h = host(&d.0);
    mkdirs(
        &h.home,
        &[
            ".config",
            "Documents",
            ".var/app/org.other.App/config/x",
            ".var/cli/tool",
        ],
    );
    let other = format!("{}/.var/app/org.other.App", h.home);
    let link = format!("{}/.config/foo", h.home);
    for (target, probe) in [
        (other.clone(), other.clone()),
        (format!("{}/config/x", other), format!("{}/config/x", other)),
        (format!("{}/.var/app", h.home), other.clone()),
        (format!("{}/.var/cli/tool", h.home), format!("{}/.var/cli/tool", h.home)),
        (
            format!("{}/.local/share/flatnix/overrides", h.home),
            format!("{}/.local/share/flatnix/overrides", h.home),
        ),
        (h.home.clone(), format!("{}/Documents", h.home)),
    ] {
        relink(&target, &link);
        let ex = exported(&h, &["xdg-config/foo"], &[]);
        assert_eq!(ex.path_get_mode(&probe), FsMode::None, "{}", target);
    }
    let ex = exported(&h, &["~/.var/app/org.other.App/config/x"], &[]);
    assert_eq!(ex.path_get_mode(&format!("{}/config/x", other)), FsMode::ReadWrite);
    // the app's own data is not another's
    let own = format!("{}/.var/app/org.example.App/config/foo", h.home);
    std::fs::create_dir_all(&own).unwrap();
    relink(&own, &link);
    let ex = exported(&h, &["xdg-config/foo"], &[]);
    assert_eq!(ex.path_get_mode(&link), FsMode::ReadWrite);
}

/// The links people do have keep working.
#[test]
fn the_user_s_own_links_are_followed() {
    let d = tmp("own-links");
    std::fs::create_dir_all(format!("{}/disk", d.0)).unwrap();
    // /home -> /var/home, and ~ spelled through it
    mkdirs(&d.0, &["var/home/u"]);
    relink("var/home", &format!("{}/home-link", d.0));
    let mut h = host(&d.0);
    h.home = format!("{}/home-link/u", d.0);
    h.pw_home = h.home.clone();
    h.config_home = format!("{}/.config", h.home);
    h.data_home = format!("{}/.local/share", h.home);
    mkdirs(&h.home, &[".config", ".local/share"]);
    mkdirs(
        &format!("{}/disk", d.0),
        &[
            "Documents/sub",
            "Downloads",
            "dotfiles/foo",
            "persist/.vmdata",
            "music",
            "var-app/org.old.App",
        ],
    );
    let disk = |p: &str| format!("{}/disk/{}", d.0, p);
    let home = |p: &str| format!("{}/{}", h.home, p);
    // user directories on another disk
    relink(&disk("Documents"), &home("Documents"));
    relink(&disk("Downloads"), &home("Downloads"));
    // dotfiles and impermanence
    relink(&disk("dotfiles/foo"), &home(".config/foo"));
    relink(&disk("persist/.vmdata"), &home(".vmdata"));
    // XDG directories pointed elsewhere without a link
    std::fs::write(
        home(".config/user-dirs.dirs"),
        format!(
            "XDG_DOCUMENTS_DIR=\"$HOME/Documents\"\nXDG_DOWNLOAD_DIR=\"$HOME/Downloads\"\nXDG_MUSIC_DIR=\"{}\"\n",
            disk("music")
        ),
    )
    .unwrap();
    // every app's data on another disk
    mkdirs(&h.home, &[".var"]);
    relink(&disk("var-app"), &home(".var/app"));
    let ex = exported(
        &h,
        &[
            "xdg-documents",
            "xdg-download:ro",
            "xdg-config/foo",
            "~/.vmdata",
            "xdg-music:create",
            "~/.var/app/org.old.App",
        ],
        &[],
    );
    for (p, m) in [
        (home("Documents/sub"), FsMode::ReadWrite),
        (home("Downloads"), FsMode::ReadOnly),
        (home(".config/foo"), FsMode::ReadWrite),
        (home(".vmdata"), FsMode::ReadWrite),
        (disk("music"), FsMode::ReadWrite),
        (home(".var/app/org.example.App/config"), FsMode::ReadWrite),
        (disk("var-app/org.old.App"), FsMode::ReadWrite),
        (disk("persist"), FsMode::None),
    ] {
        assert_eq!(ex.path_get_mode(&p), m, "{}", p);
    }
    // a writable home: the launcher cannot tell the user's link from one
    // the app made, so the target needs its own grant
    let ex = exported(&h, &["home", "xdg-documents"], &[]);
    assert_eq!(ex.path_get_mode(&h.home), FsMode::ReadWrite);
    assert_eq!(ex.path_get_mode(&disk("Documents")), FsMode::None);
    let ex = exported(&h, &["home", "xdg-documents", &disk("Documents")], &[]);
    assert_eq!(ex.path_get_mode(&home("Documents/sub")), FsMode::ReadWrite);
    // a read-only one could not have made it
    let ex = exported(&h, &["home:ro", "xdg-documents"], &[]);
    assert_eq!(ex.path_get_mode(&home("Documents/sub")), FsMode::ReadWrite);
}

/// Home Manager's links lead straight into the store: followed also where
/// the app can write their directory. A link there that takes another way
/// into the store (which names a path the app does not know) is not.
#[test]
fn home_manager_links_are_followed() {
    let Some(root) = std::fs::read_dir("/nix/store").ok().and_then(|rd| {
        rd.flatten()
            .map(|e| format!("/nix/store/{}", e.file_name().to_string_lossy()))
            .find(|p| util::is_store_root(p) && util::is_dir(p))
    }) else {
        crate::test_skip("no directory in /nix/store");
        return;
    };
    let d = tmp("hm");
    let h = host(&d.0);
    mkdirs(&h.home, &[".config"]);
    relink(&root, &format!("{}/.config/hm", h.home));
    for fs in [&["xdg-config/hm:ro"][..], &["xdg-config", "xdg-config/hm:ro"][..]] {
        assert_eq!(exported(&h, fs, &[]).store_roots, vec![root.clone()], "{:?}", fs);
    }
    relink(&root, &format!("{}/current", d.0));
    relink(&format!("{}/current", d.0), &format!("{}/.config/hm", h.home));
    assert_eq!(exported(&h, &["xdg-config/hm:ro"], &[]).store_roots, vec![root.clone()]);
    let ex = exported(&h, &["xdg-config", "xdg-config/hm:ro"], &[]);
    assert!(ex.store_roots.is_empty(), "{:?}", ex.store_roots);
}

/// Exports and binds are mounted from the fd opened at the checked path: a
/// link that replaces the path later changes nothing.
#[test]
fn grants_and_binds_use_the_checked_fd() {
    let d = tmp("fds");
    let h = host(&d.0);
    mkdirs(&h.home, &["D/sub", ".ssh"]);
    std::fs::write(format!("{}/D/sub/mark", h.home), "").unwrap();
    let sub = format!("{}/D/sub", h.home);
    let mut ex = exported(&h, &["~/D/sub:ro", "~/D"], &[]);
    let ok = |_: &str, _: bool| Ok(());
    let src = ex.source(&sub, FsMode::ReadWrite, false, &ok).expect("source");
    std::fs::rename(&sub, format!("{}/D/moved", h.home)).unwrap();
    relink(&format!("{}/.ssh", h.home), &sub);
    let mut bw = Bwrap::new(false);
    ex.append_bwrap_args(&mut bw, None);
    src.bind(&mut bw, "--bind-try", "/notes");
    let a = bw.render_dry();
    let at = |seq: [&str; 3]| a.windows(3).any(|w| w == seq);
    assert!(at(["--ro-bind-fd", &format!("{{fd:export:{}}}", sub), &sub]), "{:?}", a);
    assert!(
        at(["--bind-fd", &format!("{{fd:source:{}}}", sub), "/notes"]),
        "{:?}",
        a
    );
    assert!(!a.iter().any(|x| x == "--bind" || x == "--ro-bind-try"), "{:?}", a);
    // a new check sees the link and refuses it
    let e = ex.source(&sub, FsMode::ReadWrite, false, &ok).expect_err("refused");
    assert!(matches!(e, ExportError::Link(..)), "{:?}", e);
    // and `check` sees the real path
    let e = ex
        .source(&format!("{}/D/moved", h.home), FsMode::ReadOnly, false, &|p, _| {
            Err(p.to_string())
        })
        .err();
    assert_eq!(e, Some(ExportError::Other(format!("{}/D/moved", h.home))));
}

/// user-dirs.dirs that the app removed after the launcher read it is no
/// more trusted than one it still can write; a standard name is.
#[test]
fn removed_user_dirs_file_is_not_trusted() {
    let d = tmp("user-dirs-gone");
    let h = host(&d.0);
    mkdirs(&h.home, &[".config", ".ssh", "Music"]);
    let mut ctx = Context::default();
    for f in ["xdg-config", "xdg-documents", "xdg-music"] {
        ctx.filesystems
            .push(crate::context::parse_filesystem(f, false).unwrap());
    }
    let special: BTreeMap<String, String> = [("XDG_DOCUMENTS_DIR", ".ssh"), ("XDG_MUSIC_DIR", "Music")]
        .iter()
        .map(|(k, v)| (k.to_string(), format!("{}/{}", h.home, v)))
        .collect();
    let mut ex = Exports::new(export_guard(&h));
    export_context(&ctx, &mut ex, &h, &special, None, &[], false, true);
    assert_eq!(ex.path_get_mode(&format!("{}/.ssh", h.home)), FsMode::None);
    assert_eq!(ex.path_get_mode(&format!("{}/Music", h.home)), FsMode::ReadWrite);
}

/// The directory of an ID the app had before: the launcher's link to the
/// new one is followed, one the app made is not.
#[test]
fn previous_id_directory_links() {
    let d = tmp("previous");
    let h = host(&d.0);
    let new = format!("{}/.var/app/org.example.App", h.home);
    let old = format!("{}/.var/app/org.example.Old", h.home);
    mkdirs(&h.home, &[".ssh", ".var/app/org.example.App"]);
    let run = |fs: &[&str]| {
        let mut ctx = Context::default();
        for f in fs {
            ctx.filesystems
                .push(crate::context::parse_filesystem(f, false).unwrap());
        }
        let mut ex = Exports::new(export_guard(&h));
        let special = host::user_special_dirs(&h.config_home, &h.home);
        let previous = std::slice::from_ref(&old);
        export_context(&ctx, &mut ex, &h, &special, Some(&new), previous, false, true);
        (ex.path_get_mode(&old), ex.path_get_mode(&format!("{}/.ssh", h.home)))
    };
    relink("org.example.App", &old);
    assert_eq!(run(&[]), (FsMode::ReadWrite, FsMode::None));
    assert_eq!(run(&["~/.var/app"]), (FsMode::ReadWrite, FsMode::None));
    relink(&format!("{}/.ssh", h.home), &old);
    assert_eq!(run(&["~/.var/app"]).1, FsMode::None);
}

/// The example profile without binds, loaded from a file in `d`.
fn example_profile(d: &str) -> Profile {
    let example = include_str!("../../../docs/examples/org.gnome.TextEditor.profile.json");
    let mut profile: serde_json::Value = serde_json::from_str(example).unwrap();
    profile["permissions"]["extraBinds"] = serde_json::json!([]);
    let file = format!("{}/profile.json", d);
    std::fs::write(&file, profile.to_string()).unwrap();
    Profile::load(&file).unwrap()
}

/// An app that can write the host's /dev/shm may have put a file there. What
/// it names is judged alike in a launch, in `flatnix info` and in a trial.
#[test]
fn dev_shm_is_a_writable_place_wherever_a_launch_is_judged() {
    let d = tmp("dev-shm");
    let h = host(&d.0);
    mkdirs(&d.0, &["home/.config", "elsewhere"]);
    // a new name: a test that was killed leaves its directory behind
    let mut name = *b"/dev/shm/flatnix-refusal-XXXXXX\0";
    // SAFETY: a writable C string that ends in XXXXXX.
    if unsafe { libc::mkdtemp(name.as_mut_ptr().cast()) }.is_null() {
        crate::test_skip(&format!("/dev/shm: {}", std::io::Error::last_os_error()));
        return;
    }
    let shm = Dir(String::from_utf8_lossy(&name[..name.len() - 1]).into_owned());
    let (named, file) = (format!("{}/user-dirs.dirs", shm.0), user_dirs_file(&h));
    let elsewhere = format!("{}/elsewhere", d.0);
    std::fs::write(&named, format!("XDG_DOWNLOAD_DIR=\"{}\"\n", elsewhere)).unwrap();
    symlink(&named, &file).unwrap();
    let profile = example_profile(&d.0);
    let special = host::user_special_dirs(&h.config_home, &h.home);
    let own = Own {
        dir: None,
        previous: &[],
        also: &[],
    };
    for (devices, writable) in [
        (&["dri"][..], false),
        (&["shm"], true),
        (&["all"], true),
        (&["if:shm:has-wayland"], true),
        (&["if:shm:!has-wayland"], true),
    ] {
        let mut ctx = Context::default();
        ctx.filesystems.push(("xdg-download".into(), FsMode::ReadWrite));
        ctx.devices.from_strv(devices).unwrap();
        let mut launch = Exports::new(export_guard(&h));
        writable_binds(&ctx, &profile, &h, &mut launch);
        export_context(&ctx, &mut launch, &h, &special, None, &[], false, false);
        let trial = Trial::new(&ctx, &profile, &h, &special, &own);
        assert_eq!(launch.may_have_written(&file), writable, "{:?}", devices);
        assert_eq!(trial.ex.may_have_written(&file), writable, "{:?}", devices);
        let shown = info::file_access(&profile, &ctx, &h, &elsewhere).unwrap();
        assert_eq!(shown, if writable { "hidden" } else { "read-write" }, "{:?}", devices);
        assert_eq!(launch.path_is_visible(&elsewhere), !writable, "{:?}", devices);
    }
}

/// With readOnlyRoot an app still has a /tmp of its own to lose files in.
/// Elsewhere it cannot create the missing directory.
#[test]
fn files_are_lost_in_tmp_also_with_a_read_only_root() {
    let d = tmp("lost-in-tmp");
    let h = host(&d.0);
    let mut profile = example_profile(&d.0);
    let mut ctx = Context::default();
    for fs in ["home", "xdg-download"] {
        ctx.filesystems.push((fs.into(), FsMode::ReadWrite));
    }
    for (dir, read_only_root, want) in [
        ("/tmp/flatnix-none/dl", true, true),
        ("/tmp/flatnix-none/dl", false, true),
        ("/flatnix-none/dl", true, false),
        ("/flatnix-none/dl", false, true),
    ] {
        profile.options.read_only_root = read_only_root;
        let special = BTreeMap::from([("XDG_DOWNLOAD_DIR".to_string(), dir.to_string())]);
        let mut ex = Exports::new(export_guard(&h));
        export_context(&ctx, &mut ex, &h, &special, None, &[], false, false);
        let lost = userdirs::lost(&ctx, &profile, &h, &special, &ex, true, true);
        assert_eq!(!lost.is_empty(), want, "{} {}: {:?}", dir, read_only_root, lost);
    }
}

/// A grant counts for the directory that it was found to hold. The app may
/// have put another one at the path since, or the path may lead nowhere.
#[test]
fn a_grant_counts_only_for_what_the_exports_show() {
    let d = tmp("trial");
    let h = host(&d.0);
    let at = |rel: &str| format!("{}/{}", d.0, rel);
    mkdirs(&d.0, &["disk/plain", "home/sub"]);
    symlink(&h.home, at("disk/link")).unwrap();
    let mut ctx = Context::default();
    ctx.filesystems.push((at("disk/plain"), FsMode::ReadWrite));
    let profile = example_profile(&d.0);
    let own = Own {
        dir: None,
        previous: &[],
        also: &[],
    };
    let special = BTreeMap::new();
    let shares = |fs: &str, dir: &str| Trial::new(&ctx, &profile, &h, &special, &own).shares(fs, dir);
    let (plain, link, gone) = (at("disk/plain"), at("disk/link"), at("disk/gone"));
    for (fs, dir, want) in [
        (&link, &h.home, true),
        (&link, &at("home/sub"), true),
        // the link was there and is a directory now
        (&plain, &h.home, false),
        (&plain, &plain, true),
        // only a directory below the one that was found
        (&plain, &at("disk"), false),
        // the link was there and nothing is now
        (&gone, &h.home, false),
        // the launch creates it
        (&gone, &gone, true),
    ] {
        assert_eq!(shares(fs, dir), want, "{} for {}", fs, dir);
    }
}

/// A directory that `:create` cannot make is not shared, and the launch says
/// why, once. The disk that a link leads to may not be mounted. An app that can
/// write the home may have made the link.
#[test]
fn a_directory_that_cannot_be_created_is_named() {
    let d = tmp("no-create");
    let h = host(&d.0);
    mkdirs(&h.home, &["Music"]);
    std::fs::write(format!("{}/file", d.0), "").unwrap();
    let special = host::user_special_dirs(&h.config_home, &h.home);
    let says = |home: bool, path: &str| {
        let mut ctx = Context::default();
        for fs in ["~/Music", path] {
            ctx.filesystems.push((fs.into(), FsMode::Create));
        }
        if home {
            ctx.filesystems.push(("home".into(), FsMode::ReadWrite));
        }
        crate::TEST_WARNINGS.take();
        let mut ex = Exports::new(export_guard(&h));
        export_context(&ctx, &mut ex, &h, &special, None, &[], false, true);
        crate::TEST_WARNINGS.take()
    };
    relink(&format!("{}/file/games", d.0), &format!("{}/Games", h.home));
    let (games, x) = (format!("{}/Games", h.home), format!("{}/file/x", d.0));
    let new = format!("{}/new", games);
    let failed = "flatnix cannot create it: openat(file): Not a directory";
    let link = format!("{} is a symbolic link in a place this app can write", games);
    let failed_at_link = format!("flatnix cannot create it: {}", link);
    for (home, fs, path, why) in [
        (false, "~/Games", &games, failed),
        (false, "~/Games/new", &new, failed),
        (false, &x, &x, failed),
        (true, "~/Games", &games, &link),
        (true, "~/Games/new", &new, &failed_at_link),
        (true, &x, &x, failed),
    ] {
        let said = says(home, fs);
        assert_eq!(said.len(), 1, "{} {}: {:#?}", home, fs, said);
        let want = format!("Not sharing {:?} with sandbox: {}", path, why);
        assert!(said[0].starts_with(&want), "{} {}: {}", home, fs, said[0]);
    }
    for home in [false, true] {
        assert_eq!(says(home, "~/New"), Vec::<String>::new());
    }
}

/// A bind can make a place writable that no grant reaches, and `:create`
/// follows the links a grant would.
#[test]
fn reserved_writable_places_and_created_directories() {
    let d = tmp("reserved");
    let h = host(&d.0);
    mkdirs(&h.home, &["dotfiles", ".vmgrant"]);
    // the guarded runtime directory stands for a reserved place
    let etc = format!("{}/.flatpak/etc", h.real_rt);
    std::fs::create_dir_all(&etc).unwrap();
    relink(&format!("{}/dotfiles", h.home), &format!("{}/x", etc));
    let ex = exported(&h, &[], &[&etc]);
    let e = ex.source(&format!("{}/x", etc), FsMode::ReadOnly, false, &|_, _| Ok(()));
    assert!(matches!(e, Err(ExportError::Link(..))), "{:?}", e);
    // whoever made the link: nothing is created in another app's data
    mkdirs(&h.home, &[".config", ".var/app/org.other.App"]);
    let other = format!("{}/.var/app/org.other.App", h.home);
    relink(&other, &format!("{}/.config/foo", h.home));
    exported(&h, &["xdg-config/foo/new:create"], &[]);
    assert!(!util::exists(&format!("{}/new", other)));
}

/// The file that names the user directories can be another app's work: it
/// leads into no other sandbox's data either.
#[test]
fn user_dirs_do_not_lead_into_other_sandboxes_data() {
    let d = tmp("user-dirs-private");
    let h = host(&d.0);
    mkdirs(
        &h.home,
        &[
            ".config",
            ".var/app/org.other.App/config",
            ".var/app/org.example.App/docs",
            ".var/cli/tool",
            ".local/share/flatpak",
            "elsewhere/app",
        ],
    );
    let ex = |dir: &str, grant: &str| {
        std::fs::write(
            format!("{}/.config/user-dirs.dirs", h.home),
            format!("XDG_DOCUMENTS_DIR=\"$HOME/{}\"\n", dir),
        )
        .unwrap();
        exported(&h, &[grant], &[])
    };
    for t in [
        ".var/app",
        ".var/app/org.other.App",
        ".var/app/org.other.App/config",
        ".var/cli",
        ".var/cli/tool",
        ".local/share/flatpak",
        ".config",
    ] {
        let p = format!("{}/{}", h.home, t);
        assert_eq!(ex(t, "xdg-documents").path_get_mode(&p), FsMode::None, "{}", t);
    }
    let other = format!("{}/.var/app/org.other.App", h.home);
    assert_eq!(ex(".var", "xdg-documents/app").path_get_mode(&other), FsMode::None);
    // the app's own data, and any other place
    for t in [".var/app/org.example.App/docs", "elsewhere"] {
        let p = format!("{}/{}", h.home, t);
        assert_eq!(ex(t, "xdg-documents").path_get_mode(&p), FsMode::ReadWrite, "{}", t);
    }
}

/// A grant names another sandbox's data only by the path the launcher
/// knows, not by one that leads there through a link.
#[test]
fn private_directories_are_named_by_their_own_path() {
    let d = tmp("private-named");
    let h = host(&d.0);
    mkdirs(&h.home, &[".var/app/org.other.App/config", ".var/cli/tool"]);
    relink(&format!("{}/.var", h.home), &format!("{}/foo", h.home));
    for (grant, probe) in [
        ("~/foo/app", ".var/app/org.other.App"),
        ("~/foo/cli:ro", ".var/cli/tool"),
        ("~/foo/app/org.other.App/config", ".var/app/org.other.App/config"),
    ] {
        let p = format!("{}/{}", h.home, probe);
        assert_eq!(exported(&h, &[grant], &[]).path_get_mode(&p), FsMode::None, "{}", grant);
    }
    // by its own path, also where ~/.var is the user's link
    let disk = format!("{}/disk", d.0);
    std::fs::rename(format!("{}/.var", h.home), &disk).unwrap();
    relink(&disk, &format!("{}/.var", h.home));
    let p = format!("{}/app/org.other.App", disk);
    for grant in ["~/.var/app/org.other.App", &p] {
        assert_eq!(
            exported(&h, &[grant], &[]).path_get_mode(&p),
            FsMode::ReadWrite,
            "{}",
            grant
        );
    }
}

/// An app's data directory that is a link is writable where it leads.
#[test]
fn moved_data_directories_are_writable_places() {
    let d = tmp("moved-data");
    let h = host(&d.0);
    mkdirs(&h.home, &[".config", ".ssh", ".var/app"]);
    mkdirs(&d.0, &["disk/ID/config"]);
    let ssh = format!("{}/.ssh", h.home);
    relink(
        &format!("{}/disk/ID", d.0),
        &format!("{}/.var/app/org.example.App", h.home),
    );
    relink(
        &format!("{}/.var/app/org.example.App/config/foo", h.home),
        &format!("{}/.config/foo", h.home),
    );
    relink(&ssh, &format!("{}/disk/ID/config/foo", d.0));
    let ex = exported(&h, &["xdg-config/foo"], &[]);
    assert_eq!(ex.path_get_mode(&ssh), FsMode::None);
    // its own data is still shared
    let ex = exported(&h, &[], &[]);
    assert_eq!(ex.path_get_mode(&format!("{}/disk/ID/config", d.0)), FsMode::ReadWrite);
}

/// A program's own link to a directory that another grant names is shared.
#[test]
fn links_to_what_another_grant_names_are_shared() {
    let d = tmp("named-target");
    let h = host(&d.0);
    mkdirs(&h.home, &[".vmgrant", ".local/share/vmtarget/in"]);
    relink(
        &format!("{}/.local/share/vmtarget", h.home),
        &format!("{}/.vmgrant/sub", h.home),
    );
    let ex = exported(&h, &["~/.vmgrant", "~/.vmgrant/sub", "~/.local/share/vmtarget"], &[]);
    assert_eq!(
        ex.path_get_mode(&format!("{}/.vmgrant/sub/in", h.home)),
        FsMode::ReadWrite
    );
}

/// The checks, the directory that is created and the mount read a user
/// directory with `..` in it the same way.
#[test]
fn user_dirs_with_parent_components() {
    let d = tmp("user-dirs-dotdot");
    let h = host(&d.0);
    for (i, private) in [
        ".local/share/flatnix/overrides",
        ".local/share/flatpak",
        ".var/app/org.other.App",
        ".var/cli/tool",
    ]
    .into_iter()
    .enumerate()
    {
        let real = format!("{}/{}", h.home, private);
        mkdirs(&h.home, &[private, ".config"]);
        // resolved link by link, the value is in the directory a<i>
        mkdirs(
            &h.home,
            &[&format!(".config/a{}/b/c", i), &format!(".config/a{}/{}", i, private)],
        );
        relink(&format!("a{}/b/c", i), &format!("{}/.config/l", h.home));
        std::fs::write(
            format!("{}/.config/user-dirs.dirs", h.home),
            format!("XDG_DOCUMENTS_DIR=\"$HOME/.config/l/../../{}\"\n", private),
        )
        .unwrap();
        let ex = exported(&h, &["xdg-documents"], &[]);
        assert_eq!(ex.path_get_mode(&real), FsMode::None, "{}", private);
    }
    // a grant cannot have one
    assert!(crate::context::parse_filesystem("~/.config/l/../../.local/share/flatnix/overrides", false).is_err());
}

/// Private directories that do not exist yet are not created through a link.
#[test]
fn missing_private_directories_are_private() {
    for private in [".local/share/flatpak", ".var/cli"] {
        let d = tmp("missing-private");
        let h = host(&d.0);
        mkdirs(&h.home, &["shared", ".config"]);
        let real = format!("{}/{}", h.home, private);
        relink(&real, &format!("{}/shared/foo", h.home));
        let ex = exported(&h, &["~/shared/foo:create"], &[]);
        assert_eq!(ex.path_get_mode(&real), FsMode::None, "{}", private);
        assert!(!util::exists(&real), "{} was created", private);
        std::fs::write(
            format!("{}/.config/user-dirs.dirs", h.home),
            format!("XDG_DOCUMENTS_DIR=\"$HOME/{}\"\n", private),
        )
        .unwrap();
        let ex = exported(&h, &["xdg-documents:create"], &[]);
        assert_eq!(ex.path_get_mode(&real), FsMode::None, "{}", private);
        assert!(!util::exists(&real), "{} was created", private);
    }
}

/// A link does not lead into another sandbox's data by the other path of a
/// bind mount either, nor to a directory that shows it there.
#[test]
fn private_directories_at_two_mounts() {
    let d = tmp("private-mounts");
    let h = host(&d.0);
    mkdirs(&h.home, &["shared", ".var/app/org.other.App", ".var/app/org.third.App"]);
    mkdirs(
        &d.0,
        &[
            "persist/u/.var/app/org.other.App",
            "persist/u/.var/app/org.example.App/x",
            "persist/u/pics",
            "third",
            "disk/home",
        ],
    );
    let mounts = format!(
        "1 0 9:1 / / rw - ext4 a rw\n\
         2 1 9:2 / {d}/persist rw - ext4 b rw\n\
         3 1 9:2 /u/.var {h}/.var rw - ext4 b rw\n\
         4 3 9:3 /third {h}/.var/app/org.third.App rw - ext4 c rw\n\
         5 1 9:3 /third {d}/third rw - ext4 c rw\n\
         6 1 9:1 {h} {d}/disk/home rw - ext4 a rw\n",
        d = d.0,
        h = h.home
    );
    let link = format!("{}/shared/foo", h.home);
    for (to, shown) in [
        ("persist/u/.var/app/org.other.App", false),
        ("persist/u/.var", false),
        ("persist/u", false),
        ("persist", false),
        ("third", false),
        // it contains the link
        ("disk/home", false),
        ("persist/u/pics", true),
        ("persist/u/.var/app/org.example.App/x", true),
    ] {
        let to = format!("{}/{}", d.0, to);
        relink(&to, &link);
        let mode = if shown { FsMode::ReadWrite } else { FsMode::None };
        let ex = exported_with_mounts(&h, &["~/shared/foo"], &mounts);
        assert_eq!(ex.path_get_mode(&to), mode, "{}", to);
        // a grant of the path itself is the user's decision
        let ex = exported_with_mounts(&h, &[&to], &mounts);
        assert_eq!(ex.path_get_mode(&to), FsMode::ReadWrite, "{}", to);
    }
}

/// The two spellings of a home are both known.
#[test]
fn private_directories_of_a_home_with_two_names() {
    let d = tmp("two-homes");
    let mut h = host(&d.0);
    mkdirs(&h.home, &[".var/app/org.other.App"]);
    let real = format!("{}/.var/app/org.other.App", h.home);
    let pw = h.pw_home.clone();
    // whichever of the two sorts first
    for name in ["a-home", "z-home"] {
        let alias = format!("{}/{}", d.0, name);
        relink(&pw, &alias);
        h.home = alias;
        for grant in ["~/.var/app/org.other.App", &format!("{}/.var/app/org.other.App", pw)] {
            let ex = exported(&h, &[grant], &[]);
            assert_eq!(ex.path_get_mode(&real), FsMode::ReadWrite, "{} {}", name, grant);
        }
    }
}

/// bwrap's limit counts its own arguments without its name, and the
/// message advises only what helps.
#[test]
fn argument_limit() {
    let argv = vec![b"a".to_vec(); 1001];
    assert!(check_arg_count(8000, &argv, Some(2000), false).is_ok());
    let refused = |closure, cli| {
        let e = check_arg_count(8001, &argv, closure, cli).unwrap_err();
        assert_eq!(e.code, util::EXIT_SETUP);
        assert!(e.msg.contains("needs 9001 bwrap arguments"), "{}", e.msg);
        e.msg
    };
    let all = "nixStore = \"all\"";
    let m = refused(Some(2000), true);
    assert!(m.contains("2000 store paths") && m.contains(all), "{}", m);
    let m = refused(Some(2000), false);
    assert!(m.contains("2000 store paths") && !m.contains(all), "{}", m);
    // the whole store is one argument, and the setting is already in use
    let m = refused(None, true);
    assert!(!m.contains("store paths") && !m.contains(all), "{}", m);
}

/// A cli bind below /etc (docs/cli-sandbox.md 5.5): the rules that an
/// administrator set for a tool are in the sandbox, read-only, with the store
/// paths they name. On NixOS they are links into the store.
#[test]
fn a_bind_below_etc_shows_what_its_links_lead_to() {
    use std::os::unix::fs::PermissionsExt;
    let d = tmp("etcbind");
    let set = |p: &str, m: u32| std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).unwrap();
    let src = format!("{}/etc/tool", d.0);
    for p in [&d.0, &format!("{}/etc", d.0), &src] {
        std::fs::create_dir_all(p).unwrap();
        set(p, 0o755);
    }
    let files = storelinks::tests::store_files();
    let (root, file) = files.first().expect("no file in the store");
    symlink(file, format!("{}/rules.json", src)).unwrap();
    std::fs::write(format!("{}/local.json", src), "{}").unwrap();
    set(&format!("{}/local.json", src), 0o644);
    // SAFETY: geteuid cannot fail.
    let uid = unsafe { libc::geteuid() };
    let trust = storelinks::Trust {
        uid,
        below: d.0.clone(),
    };
    let own = |r: &str| vec![r.to_string(), "/nix/store/x-hook".to_string()];
    let store = storelinks::Store {
        closure: &own,
        deny: &|_| false,
    };
    let mut bw = Bwrap::new(true);
    let paths = add_etc_bind(&mut bw, "/etc/tool", &src, "/etc/tool", &trust, &store).unwrap();
    assert_eq!(
        bw.render_dry().join(" "),
        format!(
            "--tmpfs /etc/tool --ro-bind {src}/local.json /etc/tool/local.json \
             --ro-bind {file} /etc/tool/rules.json --remount-ro /etc/tool"
        )
    );
    assert_eq!(
        paths,
        [root.clone(), "/nix/store/x-hook".to_string()].into_iter().collect()
    );
    // refused as the user wrote it
    set(&src, 0o777);
    let e = add_etc_bind(&mut bw, "~/link", &src, "/etc/tool", &trust, &store).unwrap_err();
    assert_eq!(e.code, util::EXIT_USAGE);
    assert!(
        e.msg.starts_with("binds: source ~/link: somebody other than root"),
        "{}",
        e.msg
    );
}
