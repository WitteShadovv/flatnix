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
    crate::test_skip("no temporary directory short enough for unix socket paths");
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
        let files: Vec<(String, Option<String>)> = files
            .iter()
            .map(|(a, b)| (a.to_string(), Some(b.to_string())))
            .collect();
        first_foreign_activatable(names(n), APP, &|| files.clone(), &exec_is_app).map(|a| {
            assert_eq!(a.why, Foreign::OtherProgram, "{}", a.name);
            a.name
        })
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
    // names outside the subtrees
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
    // a name below the app ID without a service file: the bus starts
    // something the launcher cannot see, which counts as another program
    let files = vec![("org.example.App.Y".to_string(), Some("/x".to_string()))];
    assert_eq!(
        first_foreign_activatable(names(&["org.example.App.X"]), APP, &|| files.clone(), &exec_is_app),
        Some(Activatable {
            name: "org.example.App.X".into(),
            why: Foreign::NoServiceFile
        })
    );
    // a file the launcher could not read (no Exec) is never the app's own
    let files = vec![(APP.to_string(), None)];
    assert_eq!(
        first_foreign_activatable(names(&[APP]), APP, &|| files.clone(), &|_, _| true),
        Some(Activatable {
            name: APP.into(),
            why: Foreign::Unreadable
        })
    );
}

/// The bus picks a name's service file from the first directory that has
/// one: a copy in a later directory (the raw package's, next to the
/// wrapped one) is shadowed, whichever it is. A service file that cannot
/// be read may be the one the bus picks: the names of its directory and
/// of later ones count as another program's.
#[test]
fn service_file_precedence() {
    let t = Tmp::new("prec");
    let prof = format!("{}/p.json", t.0);
    std::fs::write(&prof, format!(r#"{{"appId":"{}"}}"#, APP)).unwrap();
    let ours = format!(
        "/nix/store/x-flatnix-run/bin/flatnix-run --profile {} -- /bin/app",
        prof
    );
    let dir = |n: &str| {
        let d = format!("{}/{}", t.0, n);
        std::fs::create_dir_all(&d).unwrap();
        d
    };
    let (first, second, third) = (dir("1"), dir("2"), dir("3"));
    let svc = |d: &str, file: &str, name: &str, exec: &str| {
        std::fs::write(
            format!("{}/{}", d, file),
            format!("[D-BUS Service]\nName={}\nExec={}\n", name, exec),
        )
        .unwrap();
    };
    let decide = |dirs: &[&String]| {
        let dirs: Vec<String> = dirs.iter().map(|d| d.to_string()).collect();
        first_foreign_activatable(names(&[APP]), APP, &|| service_files(&dirs), &exec_is_app)
    };
    // the wrapped copy first, the raw one later: the wrapped one is used
    svc(&first, "app.service", APP, &ours);
    svc(
        &second,
        "raw.service",
        APP,
        "/nix/store/x-app/bin/app --gapplication-service",
    );
    assert_eq!(decide(&[&first, &second]), None);
    // the other way round: the raw one would start
    assert_eq!(decide(&[&second, &first]).map(|a| a.name).as_deref(), Some(APP));
    // two files for the name in one directory: a foreign one decides
    svc(&first, "zz.service", APP, "/usr/bin/other");
    assert!(decide(&[&first, &second]).is_some());
    std::fs::remove_file(format!("{}/zz.service", first)).unwrap();
    // a directory named like a service file is ignored
    std::fs::create_dir_all(format!("{}/dir.service", third)).unwrap();
    assert_eq!(decide(&[&third, &first]), None);
    // so are a dangling symlink and a symlink loop: the bus cannot load
    // them either (a Flatpak export directory can hold dangling links)
    std::os::unix::fs::symlink(format!("{}/gone", t.0), format!("{}/dangling.service", third)).unwrap();
    std::os::unix::fs::symlink(format!("{}/loop.service", third), format!("{}/loop.service", third)).unwrap();
    assert_eq!(decide(&[&third, &first]), None);
    // SAFETY: geteuid has no preconditions.
    if unsafe { libc::geteuid() } == 0 {
        crate::test_skip("the unreadable-file case: root reads every file");
        return;
    }
    let locked = format!("{}/locked.service", third);
    svc(&third, "locked.service", "org.example.Unknown", "/x");
    std::fs::set_permissions(&locked, std::os::unix::fs::PermissionsExt::from_mode(0o000)).unwrap();
    let unreadable = Some(Activatable {
        name: APP.into(),
        why: Foreign::Unreadable,
    });
    assert_eq!(decide(&[&third, &first]), unreadable);
    // before the unreadable one, the app's own file is still its own
    assert_eq!(decide(&[&first, &third]), None);
    std::fs::remove_file(&locked).unwrap();
    assert_eq!(decide(&[&third, &first]), None);
    // a service directory that cannot be listed: any file in it may be
    // the one the bus uses
    let closed = dir("closed");
    std::fs::set_permissions(&closed, std::os::unix::fs::PermissionsExt::from_mode(0o000)).unwrap();
    assert_eq!(decide(&[&closed, &first]), unreadable);
    assert_eq!(decide(&[&first, &closed]), None);
    std::fs::set_permissions(&closed, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
}

/// No session bus to connect to: the checks have nothing to ask and report
/// nothing. The launch goes on without a session bus
/// (`own_id_bus_checks`), so there is no name to reach.
#[test]
fn unreachable_bus_reports_nothing() {
    let Some(d) = short_tmp("nobus") else { return };
    let mut s = Session::at(&format!("unix:path={}/nonexistent", d.0));
    assert_eq!(foreign_name_in_subtree(&mut s, APP), Ok(None));
    assert_eq!(
        foreign_activatable_in_subtree(&mut s, APP, &["/nonexistent".into()]),
        Ok(None)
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

// ---------------------------------------------------------------------------
// A fake session bus on a unix socket: enough of the protocol for the
// name checks (AUTH, Hello, ListNames, ListActivatableNames,
// GetConnectionUnixProcessID), with answers chosen by the test.

/// What the fake bus answers: the names, or an error name.
#[derive(Clone)]
pub(super) struct FakeBus {
    pub names: Result<Vec<String>, String>,
    pub activatable: Result<Vec<String>, String>,
}

/// A little-endian D-Bus message writer for the fake bus's replies.
struct W(Vec<u8>);

impl W {
    fn pad(&mut self, a: usize) {
        while self.0.len() % a != 0 {
            self.0.push(0);
        }
    }
    fn u32(&mut self, v: u32) {
        self.pad(4);
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn str(&mut self, s: &str) {
        self.u32(s.len() as u32);
        self.0.extend_from_slice(s.as_bytes());
        self.0.push(0);
    }
    fn sig(&mut self, s: &str) {
        self.0.push(s.len() as u8);
        self.0.extend_from_slice(s.as_bytes());
        self.0.push(0);
    }
}

/// A reply (`error` None) or an error reply to `reply_serial`, with a body
/// of signature `sig` already marshalled (from offset 0, 8-aligned).
fn wire(reply_serial: u32, error: Option<&str>, sig: &str, body: &[u8]) -> Vec<u8> {
    let mut f = W(Vec::new());
    if let Some(e) = error {
        f.pad(8);
        f.0.push(4);
        f.sig("s");
        f.str(e);
    }
    f.pad(8);
    f.0.push(5);
    f.sig("u");
    f.u32(reply_serial);
    if !sig.is_empty() {
        f.pad(8);
        f.0.push(8);
        f.sig("g");
        f.sig(sig);
    }
    let ty = if error.is_some() {
        crate::dbus::ERROR
    } else {
        crate::dbus::METHOD_RETURN
    };
    let mut m = W(vec![b'l', ty, 0, 1]);
    m.0.extend_from_slice(&(body.len() as u32).to_le_bytes());
    m.0.extend_from_slice(&(reply_serial + 1000).to_le_bytes());
    m.0.extend_from_slice(&(f.0.len() as u32).to_le_bytes());
    m.0.extend_from_slice(&f.0);
    m.pad(8);
    m.0.extend_from_slice(body);
    m.0
}

fn body_str(s: &str) -> Vec<u8> {
    let mut b = W(Vec::new());
    b.str(s);
    b.0
}

/// An `ay` body: the bytes and a trailing NUL (a GLib bytestring).
fn body_bytestring(s: &str) -> Vec<u8> {
    let mut b = W(Vec::new());
    b.u32(s.len() as u32 + 1);
    b.0.extend_from_slice(s.as_bytes());
    b.0.push(0);
    b.0
}

fn body_names(v: &[String]) -> Vec<u8> {
    let mut items = W(Vec::new());
    for n in v {
        items.str(n);
    }
    let mut b = W(Vec::new());
    b.u32(items.0.len() as u32);
    b.0.extend_from_slice(&items.0);
    b.0
}

impl FakeBus {
    /// Serve one client on a socket in `dir`; returns a Session connected
    /// to it. The serving thread ends when the client goes away.
    pub(super) fn session(self, dir: &str) -> Session {
        self.session_with(dir, Vec::new())
    }

    /// `session`, and a reply of signature `.1` with body `.2` to each
    /// method call named `.0` (GetMountPoint, GetAddress, ...).
    pub(super) fn session_with(self, dir: &str, replies: Vec<(&'static str, &'static str, Vec<u8>)>) -> Session {
        use std::io::{Read, Write};
        let path = format!("{}/bus", dir);
        let _ = std::fs::remove_file(&path);
        let l = std::os::unix::net::UnixListener::bind(&path).unwrap();
        std::thread::spawn(move || {
            let Ok((mut s, _)) = l.accept() else { return };
            let _ = s.write_all(b"OK 0123456789abcdef0123456789abcdef\r\n");
            let mut buf: Vec<u8> = Vec::new();
            let mut begun = false;
            let mut chunk = [0u8; 4096];
            loop {
                if !begun {
                    if let Some(i) = buf.windows(7).position(|w| w == b"BEGIN\r\n") {
                        buf.drain(..i + 7);
                        begun = true;
                    }
                }
                if begun {
                    while let Ok(Some((m, used, _))) = crate::dbus::parse_message(&buf) {
                        buf.drain(..used);
                        let names = |r: &Result<Vec<String>, String>| match r {
                            Ok(v) => wire(m.serial, None, "as", &body_names(v)),
                            Err(e) => wire(m.serial, Some(e), "s", &body_str("refused by the test")),
                        };
                        let out = match m.member.as_deref() {
                            Some("Hello") => wire(m.serial, None, "s", &body_str(":1.7")),
                            Some("ListNames") => names(&self.names),
                            Some("ListActivatableNames") => names(&self.activatable),
                            Some(x) if replies.iter().any(|r| r.0 == x) => {
                                let r = replies.iter().find(|r| r.0 == x).unwrap();
                                wire(m.serial, None, r.1, &r.2)
                            }
                            // GetConnectionUnixProcessID: the owner
                            // cannot be told
                            _ => wire(
                                m.serial,
                                Some("org.freedesktop.DBus.Error.Failed"),
                                "s",
                                &body_str("unknown"),
                            ),
                        };
                        if s.write_all(&out).is_err() {
                            return;
                        }
                    }
                }
                match s.read(&mut chunk) {
                    Ok(0) | Err(_) => return,
                    Ok(n) => buf.extend_from_slice(&chunk[..n]),
                }
            }
        });
        let c = crate::dbus::Connection::open(&format!("unix:path={}", path), true, false).unwrap();
        Session {
            conn: Some(c),
            ..Session::default()
        }
    }
}

fn ok_names(n: &[&str]) -> Result<Vec<String>, String> {
    Ok(names(n))
}

/// The fake bus answers as a bus would: the checks see its names.
#[test]
fn fake_bus_answers() {
    let Some(d) = short_tmp("fb1") else { return };
    let bus = FakeBus {
        names: ok_names(&["org.freedesktop.DBus", "org.example.App.Squat"]),
        activatable: ok_names(&["org.freedesktop.DBus"]),
    };
    let mut s = bus.session(&d.0);
    // the owner's pid cannot be told: foreign
    assert_eq!(
        foreign_name_in_subtree(&mut s, APP),
        Ok(Some("org.example.App.Squat".into()))
    );
    assert_eq!(foreign_name_in_subtree(&mut s, "org.example.Other"), Ok(None));
    assert_eq!(foreign_activatable_in_subtree(&mut s, APP, &[]), Ok(None));
}

/// Fail-closed: a bus that is there but will not list its names stops a
/// launch of an ID the package chose; it does not wave it through.
#[test]
fn bus_errors_refuse() {
    let Some(d) = short_tmp("fb2") else { return };
    let err = || Err::<Vec<String>, String>("org.freedesktop.DBus.Error.AccessDenied".into());
    let mut s = FakeBus {
        names: err(),
        activatable: ok_names(&[]),
    }
    .session(&d.0);
    let e = foreign_name_in_subtree(&mut s, APP).expect_err("ListNames error waved through");
    assert!(
        e.contains("did not answer ListNames: org.freedesktop.DBus.Error.AccessDenied"),
        "{}",
        e
    );
    let mut s = FakeBus {
        names: ok_names(&[]),
        activatable: err(),
    }
    .session(&d.0);
    let e = foreign_activatable_in_subtree(&mut s, APP, &["/nonexistent".into()])
        .expect_err("ListActivatableNames error waved through");
    assert!(e.contains("did not answer ListActivatableNames"), "{}", e);
}

/// An activatable name below the app ID whose service file is in none of
/// the bus's service directories: the bus starts something the launcher
/// cannot see, which it takes for another program.
#[test]
fn activatable_name_without_a_service_file_refuses() {
    let Some(d) = short_tmp("fb3") else { return };
    let svc = format!("{}/services", d.0);
    std::fs::create_dir_all(&svc).unwrap();
    let mut s = FakeBus {
        names: ok_names(&[]),
        activatable: ok_names(&["org.example.App.Hidden"]),
    }
    .session(&d.0);
    assert_eq!(
        foreign_activatable_in_subtree(&mut s, APP, std::slice::from_ref(&svc)),
        Ok(Some(Activatable {
            name: "org.example.App.Hidden".into(),
            why: Foreign::NoServiceFile
        })),
        "an activatable name without a service file was waved through"
    );
}

/// A session bus socket that takes the connection but never completes the
/// handshake (AUTH, then Hello): the bus is there, so the checks cannot
/// tell what it would let the app reach, and refuse. The proxy is given
/// the same address and would connect once the bus answers.
#[test]
fn bus_that_never_completes_the_handshake_refuses() {
    let Some(d) = short_tmp("hung") else { return };
    let path = format!("{}/bus", d.0);
    // connect(2) succeeds on a listening socket that never accepts
    let _l = std::os::unix::net::UnixListener::bind(&path).unwrap();
    let mut s = Session::at(&format!("unix:path={}", path));
    let e = foreign_name_in_subtree(&mut s, APP).expect_err("a hung bus was taken for no bus");
    assert!(e.contains("auth timeout"), "{}", e);
    let e = foreign_activatable_in_subtree(&mut s, APP, &[]).expect_err("a hung bus was taken for no bus");
    assert!(e.contains("auth timeout"), "{}", e);
    let e = own_id_bus_checks(&mut s, APP, WHO, &[]).expect_err("the launch went ahead on a hung bus");
    assert_eq!(e.code, util::EXIT_SETUP);
    assert!(e.msg.contains("cannot check the session bus names below it"), "{}", e);
}

const WHO: &str = "package app (match nixpkgs/metainfo)";

/// The launch's checks (`own_id_bus_checks`, all `flatnix-run` calls for
/// an ID only the package chose) refuse with exit 126 on each bus error
/// and on a name below the ID that has no service file, and pass a bus
/// with nothing below the ID.
#[test]
fn launch_checks_fail_closed() {
    let Some(d) = short_tmp("lc") else { return };
    let svc = format!("{}/services", d.0);
    std::fs::create_dir_all(&svc).unwrap();
    let dirs = std::slice::from_ref(&svc);
    let err = || Err::<Vec<String>, String>("org.freedesktop.DBus.Error.AccessDenied".into());
    let refused = |bus: FakeBus, what: &str| {
        let e = own_id_bus_checks(&mut bus.session(&d.0), APP, WHO, dirs).expect_err(what);
        assert_eq!(e.code, util::EXIT_SETUP, "{}: {}", what, e);
        assert!(e.msg.starts_with(&format!("app ID {} of {}", APP, WHO)), "{}", e);
        e.msg
    };
    let m = refused(
        FakeBus {
            names: err(),
            activatable: ok_names(&[]),
        },
        "ListNames error waved through",
    );
    assert!(m.contains("did not answer ListNames"), "{}", m);
    let m = refused(
        FakeBus {
            names: ok_names(&[]),
            activatable: err(),
        },
        "ListActivatableNames error waved through",
    );
    assert!(m.contains("did not answer ListActivatableNames"), "{}", m);
    let m = refused(
        FakeBus {
            names: ok_names(&[]),
            activatable: ok_names(&["org.example.App.X"]),
        },
        "an activatable name without a service file waved through",
    );
    assert!(
        m.contains("covers the bus name org.example.App.X, which the session bus can start, but no service file"),
        "{}",
        m
    );
    std::fs::write(
        format!("{}/x.service", svc),
        "[D-BUS Service]\nName=org.example.App.X\nExec=/usr/bin/x\n",
    )
    .unwrap();
    let m = refused(
        FakeBus {
            names: ok_names(&[]),
            activatable: ok_names(&["org.example.App.X"]),
        },
        "a host service below the ID waved through",
    );
    assert!(m.contains("which the session bus starts as another program"), "{}", m);
    let m = refused(
        FakeBus {
            names: ok_names(&["org.example.App.Squat"]),
            activatable: ok_names(&[]),
        },
        "a foreign owner waved through",
    );
    assert!(
        m.contains("covers the bus name org.example.App.Squat, which another program owns"),
        "{}",
        m
    );
    // nothing below the ID: the launch goes on, with its session bus
    let bus = FakeBus {
        names: ok_names(&["org.freedesktop.DBus", "org.example.AppX"]),
        activatable: ok_names(&["org.example.AppX"]),
    };
    assert_eq!(own_id_bus_checks(&mut bus.session(&d.0), APP, WHO, dirs), Ok(true));
}

/// No session bus to connect to: no socket at the address, or nothing
/// listening on it. The checks pass and say so (`Ok(false)`): the launch
/// then gets no session bus. A bus that refuses the client's
/// authentication is there, and refuses the launch.
#[test]
fn launch_checks_without_a_bus() {
    let Some(d) = short_tmp("lnb") else { return };
    let path = format!("{}/bus", d.0);
    let at = |p: &str| Session::at(&format!("unix:path={}", p));
    assert_eq!(own_id_bus_checks(&mut at(&path), APP, WHO, &[]), Ok(false));
    // a socket whose listener is gone: ECONNREFUSED
    crate::test_dead_socket(&path);
    assert_eq!(own_id_bus_checks(&mut at(&path), APP, WHO, &[]), Ok(false));
    std::fs::remove_file(&path).unwrap();
    let l = std::os::unix::net::UnixListener::bind(&path).unwrap();
    let t = std::thread::spawn(move || {
        use std::io::Write;
        let (mut c, _) = l.accept().unwrap();
        let _ = c.write_all(b"REJECTED EXTERNAL\r\n");
        std::thread::sleep(std::time::Duration::from_millis(200));
    });
    let e = own_id_bus_checks(&mut at(&path), APP, WHO, &[]).expect_err("a bus that rejected us was taken for none");
    assert_eq!(e.code, util::EXIT_SETUP);
    assert!(e.msg.contains("authentication rejected"), "{}", e);
    t.join().unwrap();
}

/// The document portal's mount point comes from whoever owns
/// org.freedesktop.portal.Documents: only the user's own FUSE mount at
/// `$XDG_RUNTIME_DIR/doc` is bound into the sandbox.
#[test]
fn doc_mount_point_must_be_the_users_fuse_mount() {
    let rt = std::env::temp_dir().join(format!("flatnix-docmp-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&rt);
    std::fs::create_dir_all(rt.join("doc")).unwrap();
    std::fs::create_dir_all(rt.join("elsewhere")).unwrap();
    let rts = rt.to_str().unwrap();
    // SAFETY: getuid has no preconditions.
    let uid = unsafe { libc::getuid() };
    for mp in [
        "/".to_string(),
        "/home".to_string(),
        format!("{}/elsewhere", rts),
        format!("{}/doc/..", rts),
        format!("{}/doc/../elsewhere", rts),
        format!("{}//doc/by-app", rts),
        format!("{}/doc/by-app", rts),
        format!("{}/docx", rts),
        "relative/doc".to_string(),
        String::new(),
    ] {
        let e = checked_doc_mount_point(&mp, rts, uid).expect_err(&mp);
        assert!(e.contains("not $XDG_RUNTIME_DIR/doc"), "{}: {}", mp, e);
    }
    // the right path, but a plain directory: no FUSE mount
    for mp in [format!("{}/doc", rts), format!("{}/doc/", rts)] {
        let e = checked_doc_mount_point(&mp, rts, uid).expect_err(&mp);
        assert!(e.contains("not a FUSE mount"), "{}: {}", mp, e);
    }
    // a symlink in its place
    std::fs::remove_dir(rt.join("doc")).unwrap();
    std::os::unix::fs::symlink(rt.join("elsewhere"), rt.join("doc")).unwrap();
    assert!(checked_doc_mount_point(&format!("{}/doc", rts), rts, uid).is_err());
    let _ = std::fs::remove_dir_all(&rt);
}

/// The accessibility bus address comes from whoever owns org.a11y.Bus:
/// only at-spi-bus-launcher's socket in `$XDG_RUNTIME_DIR/at-spi` is
/// proxied (at-spi2-core bus/at-spi-bus-launcher.c).
#[test]
fn a11y_address_must_be_the_launchers_socket() {
    let rt = "/run/user/1000";
    for addr in [
        "unix:path=/run/user/1000/at-spi/bus_0",
        "unix:path=/run/user/1000/at-spi/bus",
        "unix:path=/run/user/1000/at-spi/bus_1,guid=0123456789abcdef0123456789abcdef",
        "unix:guid=00,path=/run/user/1000/at-spi/bus_0",
        "unix:path=/run/user/1000/at-spi/bus%5f0",
    ] {
        assert_eq!(checked_a11y_address(addr, rt), Ok(addr.to_string()), "{}", addr);
    }
    for addr in [
        "",
        "unix:path=/run/user/1000/bus",
        "unix:path=/run/user/1000/wayland-0",
        "unix:path=/run/user/1001/at-spi/bus_0",
        "unix:path=/run/user/1000/at-spi/../bus",
        "unix:path=/run/user/1000/at-spi/x/bus_0",
        "unix:path=/run/user/1000/at-spi/",
        "unix:path=/run/user/1000/at-spi/..",
        "unix:path=/run/user/1000/at-spi/%2e%2e",
        "unix:path=/run/user/1000/at-spi/bus_0%2f..%2f..%2fbus",
        "unix:path=/run/user/1000/at-spi/bus_0;unix:path=/run/user/1000/bus",
        "unix:path=/run/user/1000/at-spi/bus_0,path=/run/user/1000/bus",
        "unix:abstract=/tmp/dbus-x",
        "unix:path=/run/user/1000/at-spi/bus_0,abstract=x",
        "tcp:host=127.0.0.1,port=1234",
        "unixexec:path=/bin/sh",
        "unix:path=relative/at-spi/bus_0",
        "unix:path=/run/user/1000/at-spi/bus%zz",
    ] {
        assert!(checked_a11y_address(addr, rt).is_err(), "{}", addr);
    }
}

/// The launcher's own use of the two checks above (run/mod.rs binds what
/// `document_mount` returns and proxies what `a11y_address` returns): a
/// reply from whoever owns the portal's or the a11y bus's name is used only
/// when the check accepts it.
#[test]
fn document_mount_and_a11y_address_use_the_checks() {
    let Some(d) = short_tmp("dm1") else { return };
    let rt = d.0.clone();
    std::fs::create_dir_all(format!("{}/doc", rt)).unwrap();
    // SAFETY: getuid has no preconditions.
    let uid = unsafe { libc::getuid() };
    let bus = || FakeBus {
        names: ok_names(&[]),
        activatable: ok_names(&[]),
    };
    // GetMountPoint names $XDG_RUNTIME_DIR/doc, a plain directory, then
    // the host's root: neither is bound
    for mp in [format!("{}/doc", rt), "/".to_string()] {
        let mut s = bus().session_with(&rt, vec![("GetMountPoint", "ay", body_bytestring(&mp))]);
        assert_eq!(document_mount(&mut s, &[&rt], uid, false), None, "{}", mp);
        // a dry run binds the reply unchecked (it looks at no mount)
        let mut s = bus().session_with(&rt, vec![("GetMountPoint", "ay", body_bytestring(&mp))]);
        assert_eq!(document_mount(&mut s, &[&rt], uid, true), Some(mp.clone()));
    }
    // GetAddress names the session bus, not at-spi-bus-launcher's socket
    let bad = format!("unix:path={}/bus", rt);
    let good = format!("unix:path={}/at-spi/bus_0", rt);
    // AT_SPI_BUS_ADDRESS (the caller's environment) would win: not set here
    if std::env::var_os("AT_SPI_BUS_ADDRESS").is_some() {
        crate::test_skip("AT_SPI_BUS_ADDRESS is set; the GetAddress half");
        return;
    }
    let mut s = bus().session_with(&rt, vec![("GetAddress", "s", body_str(&bad))]);
    assert_eq!(a11y_address(&mut s, &["/nonexistent", &rt]), None);
    let mut s = bus().session_with(&rt, vec![("GetAddress", "s", body_str(&good))]);
    assert_eq!(a11y_address(&mut s, &["/nonexistent", &rt]), Some(good));
}

/// File names need not be UTF-8: the app gets them as they are, with or
/// without the portal.
#[test]
fn forwarded_arguments_keep_their_bytes() {
    let odd = OsString::from_vec(b"/gone/\xff".to_vec());
    let args = ["@@".into(), odd.clone(), "@@".into(), odd];
    let (ex, mut s) = (Exports::new(vec![]), Session::default());
    let mut forward = |available| forward_files(&args, available, &ex, &mut s, "org.example.App", true).unwrap();
    assert_eq!(forward(false), [b"/gone/\xff", b"/gone/\xff"]);
    assert_eq!(forward(true), [&b"/run/flatpak/doc/{doc-id}/\xff"[..], b"/gone/\xff"]);
}

/// What flatpak-session-helper lends is mounted, the app finds its socket in
/// the runtime directory, and the host's variable for it is gone.
#[test]
fn the_session_helper_lends_its_files() {
    let Some(d) = short_tmp("lend") else { return };
    let dir = format!("{}/.flatpak-helper", d.0);
    let (monitor, socket) = (format!("{}/monitor", dir), format!("{}/pkcs11-flatpak-42", dir));
    std::fs::create_dir_all(&monitor).unwrap();
    let _l = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    let mut entries = W(Vec::new());
    for (k, v) in [("path", &monitor), ("pkcs11-socket", &socket)] {
        entries.pad(8);
        entries.str(k);
        entries.sig("s");
        entries.str(v);
    }
    let mut body = W(Vec::new());
    body.u32(entries.0.len() as u32);
    body.pad(8);
    body.0.extend_from_slice(&entries.0);
    let bus = FakeBus {
        names: ok_names(&[]),
        activatable: ok_names(&[]),
    };
    let mut s = bus.session_with(&d.0, vec![("RequestSession", "a{sv}", body.0)]);
    let h = Host {
        // SAFETY: getuid has no preconditions.
        uid: unsafe { libc::getuid() },
        real_rt: d.0.clone(),
        ..crate::run::host_tests::test_user()
    };
    let p = Profile::from_json(include_str!("../../../docs/examples/org.gnome.TextEditor.profile.json")).unwrap();
    let mut bw = Bwrap::new(true);
    bw.set_env("P11_KIT_SERVER_ADDRESS", "unix:path=/gone");
    assert!(!add_monitor(&mut bw, &mut s, &p, &h, false));
    assert_eq!(bw.runtime_dir_members, ["p11-kit"]);
    assert!(!bw.env.contains_key("P11_KIT_SERVER_ADDRESS"));
    let a = bw.render_dry();
    for mount in [
        ["--ro-bind", &monitor, "/run/host/monitor"],
        ["--ro-bind", &socket, "/run/flatpak/p11-kit/pkcs11"],
        ["--symlink", "/run/host/monitor/resolv.conf", "/etc/resolv.conf"],
    ] {
        assert!(a.windows(3).any(|w| w == mount), "{:?} {:?}", mount, a);
    }
}
