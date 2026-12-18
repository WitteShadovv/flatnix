// SPDX-License-Identifier: GPL-3.0-or-later
//
// The bus-name squatting decisions (portal.rs first_foreign_owner,
// first_foreign_activatable) with the bus replaced by closures, and the
// checks on flatpak-session-helper's reply.

use super::*;

/// A temporary directory, removed when dropped.
pub(super) struct Tmp(pub String);

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Tmp {
    pub(super) fn new(tag: &str) -> Tmp {
        let d = std::env::temp_dir().join(format!("flatnix-portal-{}-{}", tag, std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Tmp(util::realpath(d.to_str().unwrap()).unwrap())
    }
}

/// A temporary directory short enough for unix sockets a few levels below
/// it ($TMPDIR, else /tmp). None, with a message, if there is none: binding
/// a socket at a longer path fails (SUN_LEN), which is no test result.
pub(super) fn short_tmp(tag: &str) -> Option<Tmp> {
    for base in [std::env::temp_dir(), "/tmp".into()] {
        let d = base.join(format!("fnx-{}-{}", tag, std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        if std::fs::create_dir_all(&d).is_err() {
            continue;
        }
        let t = Tmp(util::realpath(d.to_str().unwrap()).unwrap());
        if t.0.len() + 48 <= util::UNIX_PATH_MAX {
            return Some(t);
        }
    }
    eprintln!("skipped: no temporary directory short enough for unix socket paths");
    None
}

const APP: &str = "org.example.App";

fn names(n: &[&str]) -> Vec<String> {
    n.iter().map(|s| s.to_string()).collect()
}

fn no_owner() -> DbusError {
    DbusError {
        name: "org.freedesktop.DBus.Error.NameHasNoOwner".into(),
        message: "gone".into(),
    }
}

/// first_foreign_owner with the bus answering from `table`.
/// A bus name's owner: (name, its pid as the bus answers, the app ID of
/// that pid's sandbox).
type Owner<'a> = (&'a str, Result<Option<u32>, DbusError>, Option<&'a str>);

fn owners(n: &[&str], table: &[Owner]) -> Option<String> {
    let lookup = |name: &str| table.iter().find(|(t, _, _)| *t == name).cloned();
    let mut asked = Vec::new();
    let mut owner_pid = |name: &str| {
        asked.push(name.to_string());
        lookup(name).map(|(_, r, _)| r).unwrap_or(Ok(None))
    };
    let pid_app = |pid: u32| {
        table
            .iter()
            .find(|(_, r, _)| matches!(r, Ok(Some(p)) if *p == pid))
            .and_then(|(_, _, a)| a.map(str::to_string))
    };
    let r = first_foreign_owner(names(n), APP, &mut owner_pid, &pid_app);
    // names outside the app's subtrees are never asked about
    for a in &asked {
        assert!(
            in_subtree(a, APP) || in_subtree(a, &format!("org.mpris.MediaPlayer2.{}", APP)),
            "asked about {}",
            a
        );
    }
    r
}

#[test]
fn foreign_owner_is_reported() {
    let host = [("org.example.App.Helper", Ok(Some(10)), None)];
    assert_eq!(
        owners(&["org.example.App.Helper"], &host).as_deref(),
        Some("org.example.App.Helper")
    );
    // another app below this one
    let other = [("org.example.App.Helper", Ok(Some(11)), Some("org.example.App.Helper"))];
    assert_eq!(
        owners(&["org.example.App.Helper"], &other).as_deref(),
        Some("org.example.App.Helper")
    );
    // the app ID itself and its MPRIS name
    for n in [
        "org.example.App",
        "org.mpris.MediaPlayer2.org.example.App.x",
        "org.mpris.MediaPlayer2.org.example.App",
    ] {
        assert_eq!(owners(&[n], &[(n, Ok(Some(12)), None)]).as_deref(), Some(n));
    }
    // an owner whose pid the bus does not tell, or which it cannot be asked about
    assert_eq!(
        owners(&["org.example.App.X"], &[("org.example.App.X", Ok(None), None)]).as_deref(),
        Some("org.example.App.X")
    );
    let denied = DbusError {
        name: "org.freedesktop.DBus.Error.AccessDenied".into(),
        message: "no".into(),
    };
    assert_eq!(
        owners(&["org.example.App.X"], &[("org.example.App.X", Err(denied), Some(APP))]).as_deref(),
        Some("org.example.App.X")
    );
}

#[test]
fn own_instances_and_other_names_are_fine() {
    // an instance of the same app
    let same = [
        ("org.example.App", Ok(Some(20)), Some(APP)),
        ("org.mpris.MediaPlayer2.org.example.App.i1", Ok(Some(20)), Some(APP)),
    ];
    assert_eq!(
        owners(&["org.example.App", "org.mpris.MediaPlayer2.org.example.App.i1"], &same),
        None
    );
    // a name that lost its owner meanwhile is skipped, the next one decides
    let gone = [
        ("org.example.App.Gone", Err(no_owner()), None),
        ("org.example.App.Mine", Ok(Some(21)), Some(APP)),
    ];
    assert_eq!(owners(&["org.example.App.Gone", "org.example.App.Mine"], &gone), None);
    let gone_then_foreign = [
        ("org.example.App.Gone", Err(no_owner()), None),
        ("org.example.App.Host", Ok(Some(22)), None),
    ];
    assert_eq!(
        owners(&["org.example.App.Gone", "org.example.App.Host"], &gone_then_foreign).as_deref(),
        Some("org.example.App.Host")
    );
    // names outside the subtrees, whoever owns them
    let outside = [
        ("org.example.AppOther", Ok(Some(23)), None),
        ("org.example", Ok(Some(23)), None),
        ("org.mpris.MediaPlayer2.org.example.AppOther", Ok(Some(23)), None),
        ("org.mpris.MediaPlayer2.vlc", Ok(Some(23)), None),
        (":1.42", Ok(Some(23)), None),
    ];
    assert_eq!(
        owners(
            &[
                "org.example.AppOther",
                "org.example",
                "org.mpris.MediaPlayer2.org.example.AppOther",
                "org.mpris.MediaPlayer2.vlc",
                ":1.42"
            ],
            &outside
        ),
        None
    );
    assert_eq!(owners(&[], &[]), None);
}

/// A service file per name, Exec as given; `exec_is_app` is the real one,
/// with profiles in `t`.
#[test]
fn foreign_activatable_names() {
    let t = Tmp::new("act");
    let prof = |name: &str, id: &str| {
        let p = format!("{}/{}.json", t.0, name);
        std::fs::write(&p, format!(r#"{{"appId":"{}"}}"#, id)).unwrap();
        p
    };
    let mine = prof("mine", APP);
    let theirs = prof("theirs", "org.example.Other");
    let launcher = "/nix/store/00000000000000000000000000000000-flatnix-run/bin/flatnix-run";
    let ours = format!("{} --profile {} -- /bin/app", launcher, mine);
    let decide = |n: &[&str], files: &[(&str, &str)]| {
        let files: Vec<(String, String)> = files.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
        first_foreign_activatable(names(n), APP, &|| files.clone(), &exec_is_app)
    };
    // the app's own service file (any name in its subtrees)
    assert_eq!(
        decide(
            &["org.example.App", "org.example.App.Helper"],
            &[("org.example.App", &ours), ("org.example.App.Helper", &ours)]
        ),
        None
    );
    // any other Exec starts a host program
    for exec in [
        "/usr/bin/app-server".to_string(),
        format!("{} --profile {} -- /bin/app", launcher, theirs),
        format!("{} --profile /nonexistent -- /bin/app", launcher),
        format!("{} {} --profile -- /bin/app", launcher, mine),
        format!("{} --profile", launcher),
        String::new(),
    ] {
        assert_eq!(
            decide(&["org.example.App.Helper"], &[("org.example.App.Helper", &exec)]).as_deref(),
            Some("org.example.App.Helper"),
            "{:?}",
            exec
        );
    }
    let mpris = "org.mpris.MediaPlayer2.org.example.App.x";
    assert_eq!(decide(&[mpris], &[(mpris, "/usr/bin/player")]).as_deref(), Some(mpris));
    // a name without a service file here, and names outside the subtrees
    assert_eq!(decide(&["org.example.App.X"], &[("org.example.App.Y", "/x")]), None);
    assert_eq!(
        decide(
            &["org.example.AppOther", "org.example"],
            &[("org.example.AppOther", "/x"), ("org.example", "/x")]
        ),
        None
    );
    // the first foreign one of several files for a name decides
    assert_eq!(
        decide(
            &["org.example.App"],
            &[("org.example.App", &ours), ("org.example.App", "/usr/bin/app-server")]
        )
        .as_deref(),
        Some("org.example.App")
    );
    // no name in the subtrees: the service directories are not read
    let read = std::cell::Cell::new(false);
    let r = first_foreign_activatable(
        names(&["org.example.AppOther"]),
        APP,
        &|| {
            read.set(true);
            vec![]
        },
        &exec_is_app,
    );
    assert_eq!(r, None);
    assert!(!read.get());
}

/// Fail-open: with no session bus the checks cannot ask and report
/// nothing. The launch goes on, and its sandbox gets no session bus either
/// (the proxy has no bus to connect to), so there is no name to reach.
#[test]
fn unreachable_bus_reports_nothing() {
    let mut s = Session {
        conn: None,
        failed: true,
    };
    assert_eq!(foreign_name_in_subtree(&mut s, APP), None);
    assert_eq!(
        foreign_activatable_in_subtree(&mut s, APP, &["/nonexistent".into()]),
        None
    );
    assert!(s.get().is_none());
}

/// More of what flatpak-session-helper's reply must be to be bound.
#[test]
fn session_helper_reply_refusals() {
    let Some(d) = short_tmp("fsr") else { return };
    let rt = format!("{}/rt", d.0);
    let hd = format!("{}/.flatpak-helper", rt);
    std::fs::create_dir_all(format!("{}/monitor", hd)).unwrap();
    let sock = format!("{}/pkcs11-flatpak-42", hd);
    let _l = std::os::unix::net::UnixListener::bind(&sock).unwrap();
    // SAFETY: getuid has no preconditions.
    let uid = unsafe { libc::getuid() };
    let ask = |m: &str, p: &str, uid: u32| {
        let r = checked_session_data(
            SessionData {
                monitor_path: Some(m.into()),
                pkcs11_socket: Some(p.into()),
            },
            &rt,
            uid,
        );
        (r.monitor_path, r.pkcs11_socket)
    };
    let monitor = format!("{}/monitor", hd);
    assert_eq!(ask(&monitor, &sock, uid), (Some(monitor.clone()), Some(sock.clone())));
    // owned by another user
    assert_eq!(ask(&monitor, &sock, uid.wrapping_add(1)), (None, None));
    // names that are not flatpak-session-helper's socket names
    for name in [
        "pkcs11-flatpak-",
        "pkcs11-flatpak-4a",
        "pkcs11-flatpak--1",
        "pkcs11-flatpak-4 ",
        "x-pkcs11-flatpak-4",
    ] {
        let p = format!("{}/{}", hd, name);
        let _l = std::os::unix::net::UnixListener::bind(&p).unwrap();
        assert_eq!(ask(&monitor, &p, uid).1, None, "{}", name);
    }
    // a regular file named like the socket
    std::fs::write(format!("{}/pkcs11-flatpak-7", hd), "").unwrap();
    assert_eq!(ask(&monitor, &format!("{}/pkcs11-flatpak-7", hd), uid).1, None);
    // a missing field stays missing
    let r = checked_session_data(
        SessionData {
            monitor_path: None,
            pkcs11_socket: None,
        },
        &rt,
        uid,
    );
    assert_eq!((r.monitor_path, r.pkcs11_socket), (None, None));
    // .flatpak-helper a regular file (or missing): nothing is bound
    std::fs::remove_dir_all(&hd).unwrap();
    assert_eq!(ask(&monitor, &sock, uid), (None, None));
    std::fs::write(&hd, "").unwrap();
    assert_eq!(ask(&monitor, &sock, uid), (None, None));
    // .flatpak-helper a symlink to a directory that has both
    std::fs::remove_file(&hd).unwrap();
    let real = format!("{}/real", d.0);
    std::fs::create_dir_all(format!("{}/monitor", real)).unwrap();
    let _l2 = std::os::unix::net::UnixListener::bind(format!("{}/pkcs11-flatpak-42", real)).unwrap();
    std::os::unix::fs::symlink(&real, &hd).unwrap();
    assert_eq!(ask(&monitor, &sock, uid), (None, None));
}
