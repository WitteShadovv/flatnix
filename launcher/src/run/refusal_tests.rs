// SPDX-License-Identifier: GPL-3.0-or-later
//
// Unit tests of the launcher's refusals in run/mod.rs: the extraBinds
// source and destination rules (architecture.md 6.11) on the realpath of
// the source, the mask of the runtime override directory below a bind of
// one of its parents, the persist-path walk (mkdir_open_beneath), and the
// seccomp filter that must exist. Everything runs in a throwaway directory.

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
        runtime_dir: format!("{}/rt-link", d),
        real_rt: format!("{}/rt", d),
        config_home: format!("{}/home/.config", d),
        cache_home: format!("{}/home/.cache", d),
        data_home: format!("{}/home/.local/share", d),
    }
}

fn check(src: &str, dest: &str, mode: &str, h: &Host) -> std::result::Result<(), String> {
    check_extra_bind(src, dest, mode, h, &BTreeSet::new()).map_err(|e| {
        assert_eq!(e.code, util::EXIT_USAGE, "{}", e.msg);
        e.msg
    })
}

/// A source that is a link to (or below, or above) a path the modules
/// refuse is refused at launch too, under the module's `bindRules`: the
/// evaluation-time check cannot see links.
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
    // every runtime-directory entry of bindRules, as a file or directory,
    // and a path below it
    let mut refused: Vec<String> = Vec::new();
    for e in RUNTIME_SECRETS.iter().copied().chain(["wayland-0", "wayland-1.lock"]) {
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
    // the host paths of bindRules.sysSecret, at, below and above them
    for s in SYSTEM_SECRETS {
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
    // what bindRules allows stays allowed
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
    let closure: BTreeSet<String> = [store.to_string()].into();
    let c = |src: &str, dest: &str, mode: &str| check_extra_bind(src, dest, mode, &h, &closure).map_err(|e| e.msg);
    for (dest, mode, want) in [
        ("/", "ro", "destination / is forbidden"),
        ("//", "ro", "destination / is forbidden"),
        ("/proc/x", "ro", "forbidden"),
        ("/proc", "ro", "forbidden"),
        ("/run/host/x", "ro", "forbidden"),
        ("/run/flatpak/x", "ro", "forbidden"),
        ("/.flatpak-info", "ro", "forbidden"),
        ("/run/user/1000/.flatpak", "ro", "forbidden"),
        ("/run/user/1000/.flatpak/1/info", "ro", "forbidden"),
        ("/srv/../proc/1", "ro", "forbidden"),
        (other, "ro", "under /nix is forbidden"),
        ("/nix/var/nix", "ro", "under /nix is forbidden"),
        ("/nix", "ro", "under /nix is forbidden"),
        (store, "rw", "under /nix is forbidden"),
        ("/tmp/x", "dev", "mode dev is only allowed for /dev/*"),
    ] {
        let e = c(&ok, dest, mode).expect_err(dest);
        assert!(e.contains(want), "{} {}: {}", dest, mode, e);
    }
    for (dest, mode) in [
        (store, "ro"),
        ("/dev/dri", "dev"),
        ("/srv/x", "rw"),
        ("/run/user/1000/x", "ro"),
    ] {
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

/// A bind of a parent of the override directory gets a tmpfs over it, at
/// the destination; nothing else does.
#[test]
fn override_dir_masked_below_parent_binds() {
    let d = tmp("mask");
    let d = d.0.as_str();
    let h = host(d);
    let share = format!("{}/home/.local/share", d);
    symlink(&share, format!("{}/share-link", d)).unwrap();
    std::fs::create_dir_all(format!("{}/home/Documents", d)).unwrap();
    assert_eq!(
        overrides_mask_below(&h, &share, &share),
        Some(format!("{}/flatnix/overrides", share))
    );
    assert_eq!(
        overrides_mask_below(&h, &format!("{}/share-link", d), "/srv/share/"),
        Some("/srv/share/flatnix/overrides".into())
    );
    assert_eq!(
        overrides_mask_below(&h, &format!("{}/flatnix", share), "/x"),
        Some("/x/overrides".into())
    );
    assert_eq!(overrides_mask_below(&h, &format!("{}/home/Documents", d), "/x"), None);
    assert_eq!(overrides_mask_below(&h, &format!("{}/missing", d), "/x"), None);
    // the directory itself is refused by check_extra_bind, not masked
    assert_eq!(
        overrides_mask_below(&h, &format!("{}/flatnix/overrides", share), "/x"),
        None
    );
}

/// The directories between such a bind and the mask are bound over
/// themselves (at the destination), so that none can be renamed to plant a
/// fresh override directory on the host.
#[test]
fn override_dir_parents_pinned_below_parent_binds() {
    let d = tmp("pin");
    let d = d.0.as_str();
    let h = host(d);
    let home = format!("{}/home", d);
    let share = format!("{}/.local/share", home);
    symlink(&share, format!("{}/share-link", d)).unwrap();
    std::fs::create_dir_all(format!("{}/Documents", home)).unwrap();
    let pair = |s: String, t: &str| (s, t.to_string());
    assert_eq!(
        overrides_pins_below(&h, &home, "/srv/h/"),
        vec![
            pair(format!("{}/.local", home), "/srv/h/.local"),
            pair(share.clone(), "/srv/h/.local/share"),
            pair(format!("{}/flatnix", share), "/srv/h/.local/share/flatnix"),
        ]
    );
    assert_eq!(
        overrides_pins_below(&h, &format!("{}/share-link", d), "/s"),
        vec![pair(format!("{}/flatnix", share), "/s/flatnix")]
    );
    // the bind is the directory's parent: nothing between them
    assert_eq!(overrides_pins_below(&h, &format!("{}/flatnix", share), "/x"), vec![]);
    assert_eq!(overrides_pins_below(&h, &format!("{}/Documents", home), "/x"), vec![]);
    assert_eq!(
        overrides_pins_below(&h, &format!("{}/flatnix/overrides", share), "/x"),
        vec![]
    );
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
