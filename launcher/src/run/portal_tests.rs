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
        first_foreign_activatable(names(n), APP, &|| files.clone(), &exec_is_app).map(|a| {
            assert!(a.file_found, "{}", a.name);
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
    let files = vec![("org.example.App.Y".to_string(), "/x".to_string())];
    assert_eq!(
        first_foreign_activatable(names(&["org.example.App.X"]), APP, &|| files.clone(), &exec_is_app),
        Some(Activatable {
            name: "org.example.App.X".into(),
            file_found: false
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
    // SAFETY: geteuid has no preconditions.
    if unsafe { libc::geteuid() } == 0 {
        eprintln!("skipped the unreadable-file case: root reads every file");
        return;
    }
    let locked = format!("{}/locked.service", third);
    svc(&third, "locked.service", "org.example.Unknown", "/x");
    std::fs::set_permissions(&locked, std::os::unix::fs::PermissionsExt::from_mode(0o000)).unwrap();
    assert_eq!(
        decide(&[&third, &first]),
        Some(Activatable {
            name: APP.into(),
            file_found: true
        })
    );
    // before the unreadable one, the app's own file is still its own
    assert_eq!(decide(&[&first, &third]), None);
}

/// No session bus at all: the checks have nothing to ask and report
/// nothing. The launch goes on, and its sandbox gets no session bus either
/// (the proxy has no bus to connect to), so there is no name to reach.
#[test]
fn unreachable_bus_reports_nothing() {
    let mut s = Session {
        conn: None,
        failed: true,
    };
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
            failed: false,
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
            file_found: false
        })),
        "an activatable name without a service file was waved through"
    );
}
