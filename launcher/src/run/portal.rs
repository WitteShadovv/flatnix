// SPDX-License-Identifier: GPL-3.0-or-later
//
// Derived from Flatpak (https://github.com/flatpak/flatpak), which is
// LGPL-2.1-or-later; distributed here under GPL-3.0-or-later as permitted
// by section 3 of the LGPL-2.1. Flatpak's copyright notices are retained.
//
//! Host-side D-Bus queries made by `flatpak run`, ported from
//! common/flatpak-run.c (check_usb_portal, add_monitor_path_args,
//! try_add_document_portal_args, forward_file, flatpak_run_in_transient_unit)
//! and common/flatpak-run-dbus.c (a11y bus address).
//   Copyright © 2014-2019 Red Hat, Inc

use std::ffi::{OsStr, OsString};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::time::{Duration, Instant};

use super::bwrap::Bwrap;
use super::exports::Exports;
use super::{expand_bind_path, monitor, netns, Host};
use crate::dbus::{Connection, DbusError, Value, SIGNAL};
use crate::profile::Profile;
use crate::util::{self, Error};

const TIMEOUT: Duration = Duration::from_secs(30);

/// Lazily opened session bus connection.
#[derive(Default)]
pub struct Session {
    conn: Option<Connection>,
    /// Why the connection could not be opened, once it was tried.
    error: Option<DbusError>,
    /// The bus address; None: the session bus's, from the environment.
    address: Option<String>,
}

impl Session {
    /// A session bus at `address` in place of the environment's.
    pub fn at(address: &str) -> Session {
        Session {
            address: Some(address.to_string()),
            ..Session::default()
        }
    }

    pub fn get(&mut self) -> Option<&mut Connection> {
        if self.conn.is_none() && self.error.is_none() {
            let c = match &self.address {
                Some(a) => Connection::open(a, true, true),
                None => Connection::session(true),
            };
            match c {
                Ok(c) => self.conn = Some(c),
                Err(e) => {
                    crate::debug(&format!("session bus unavailable: {}", e));
                    self.error = Some(e);
                }
            }
        }
        self.conn.as_mut()
    }

    /// [+] The connection, for checks that fail closed: `Ok(None)` only
    /// when there is no session bus to connect to (no address, no socket
    /// there, or nothing listening on it); `Err` when a bus took the
    /// connection but the handshake (AUTH, Hello) failed or timed out.
    pub fn get_checked(&mut self) -> Result<Option<&mut Connection>, String> {
        self.get();
        match (&mut self.conn, &self.error) {
            (Some(c), _) => Ok(Some(c)),
            (None, Some(e)) if e.name != crate::dbus::NO_BUS => {
                Err(format!("the session bus did not complete the connection: {}", e))
            }
            (None, _) => Ok(None),
        }
    }
}

/// `check_usb_portal`.
pub fn has_usb_portal(s: &mut Session) -> bool {
    let Some(c) = s.get() else { return false };
    match c.get_property(
        "org.freedesktop.portal.Desktop",
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.Usb",
        "version",
    ) {
        Ok(_) => true,
        Err(e) => {
            if e.name != "org.freedesktop.DBus.Error.InvalidArgs" && !e.is_service_unknown() {
                crate::warn(&format!("Querying availability of USB Portal failed: {}", e));
            }
            false
        }
    }
}

pub struct SessionData {
    pub monitor_path: Option<String>,
    pub pkcs11_socket: Option<String>,
}

/// `flatpak_session_helper_call_request_session_sync`.
pub fn request_session(s: &mut Session) -> Option<SessionData> {
    let c = s.get()?;
    match c.call(
        Some("org.freedesktop.Flatpak"),
        "/org/freedesktop/Flatpak/SessionHelper",
        Some("org.freedesktop.Flatpak.SessionHelper"),
        "RequestSession",
        vec![],
        vec![],
        TIMEOUT,
    ) {
        Ok(m) => {
            let d = m.body.into_iter().next()?;
            Some(SessionData {
                monitor_path: d.dict_lookup("path").and_then(|v| v.as_str()).map(|s| s.to_string()),
                pkcs11_socket: d
                    .dict_lookup("pkcs11-socket")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string()),
            })
        }
        Err(e) => {
            crate::debug(&format!("flatpak-session-helper unavailable: {}", e));
            None
        }
    }
}

/// [+] The trusted part of a RequestSession reply. flatpak-session-helper
/// answers with `<runtime dir>/.flatpak-helper/monitor` (a directory) and
/// `<runtime dir>/.flatpak-helper/pkcs11-flatpak-<pid>` (a socket); both are
/// bound into the sandbox, so anything else is dropped: whoever owns the name
/// must not choose host paths to mount. Each path is checked without
/// following symlinks, must be owned by `uid` and directly inside the user's
/// `.flatpak-helper` directory, itself a directory of `uid`. Returns the
/// checked paths.
pub fn checked_session_data(sd: SessionData, real_rt: &str, uid: u32) -> SessionData {
    let helper_dir = format!("{}/.flatpak-helper", real_rt);
    let dir_ok = match util::lstat(&helper_dir) {
        Some(st) => util::is_type(&st, libc::S_IFDIR) && st.st_uid == uid,
        None => false,
    };
    let check = |p: Option<String>, what: &str, kind: libc::mode_t, name_ok: &dyn Fn(&str) -> bool| {
        let p = p?;
        let ok = dir_ok
            && util::realpath(&util::dirname(&p)).as_deref() == util::realpath(&helper_dir).as_deref()
            && name_ok(&util::basename(&p))
            && util::lstat(&format!("{}/{}", helper_dir, util::basename(&p)))
                .is_some_and(|st| util::is_type(&st, kind) && st.st_uid == uid);
        if ok {
            Some(format!("{}/{}", helper_dir, util::basename(&p)))
        } else {
            crate::warn(&format!(
                "flatpak-session-helper: ignoring {} {:?}: not flatpak-session-helper's own path in {}",
                what, p, helper_dir
            ));
            None
        }
    };
    SessionData {
        monitor_path: check(sd.monitor_path, "monitor path", libc::S_IFDIR, &|n| n == "monitor"),
        pkcs11_socket: check(sd.pkcs11_socket, "pkcs11 socket", libc::S_IFSOCK, &|n| {
            n.strip_prefix("pkcs11-flatpak-")
                .is_some_and(|r| !r.is_empty() && r.bytes().all(|b| b.is_ascii_digit()))
        }),
    }
}

/// The host's resolv.conf, host.conf, hosts and gai.conf (add_monitor_path_args):
/// the copies of flatpak-session-helper, which also lends the host's
/// certificates, or without it the files themselves. [+] With a private
/// network the resolvers are the ones pasta forwards. Returns whether the
/// launcher has to keep a copy of resolv.conf up to date.
pub(super) fn add_monitor(
    bw: &mut Bwrap,
    session: &mut Session,
    profile: &Profile,
    h: &Host,
    private_net: bool,
) -> bool {
    // A file the profile binds itself is no link here: bwrap cannot mount
    // over one. An optional bind without its source is not mounted.
    let bound = |f: &str| {
        profile.permissions.extra_binds.iter().any(|b| {
            let dest = expand_bind_path(b.dest.as_deref().unwrap_or(&b.src), h, true);
            let skipped = b.optional && !util::exists(&expand_bind_path(&b.src, h, false));
            !skipped && util::canonicalize_filename(&dest) == f
        })
    };
    let mut follow = false;
    match request_session(session).map(|sd| checked_session_data(sd, &h.real_rt, h.uid)) {
        Some(sd) => {
            if let Some(mp) = &sd.monitor_path {
                bw.add(&["--ro-bind", mp, "/run/host/monitor"]);
                for f in ["resolv.conf", "host.conf", "hosts", "gai.conf"] {
                    let dest = format!("/etc/{}", f);
                    if (f == "resolv.conf" && private_net) || bound(&dest) {
                        continue;
                    }
                    bw.add(&["--symlink", &format!("/run/host/monitor/{}", f), &dest]);
                }
            }
            if let Some(p11) = &sd.pkcs11_socket {
                bw.add_data(
                    "p11-kit-trust",
                    b"# This overrides the runtime p11-kit-trusted module with a client one talking to the trust module on the host\nmodule: p11-kit-client.so\n",
                    "/etc/pkcs11/modules/p11-kit-trust.module",
                );
                bw.add(&["--ro-bind", p11, "/run/flatpak/p11-kit/pkcs11"]);
                bw.unset_env("P11_KIT_SERVER_ADDRESS");
                bw.add_runtime_dir_member("p11-kit");
            }
        }
        None => {
            for f in ["/etc/resolv.conf", "/etc/host.conf", "/etc/hosts", "/etc/gai.conf"] {
                if f == monitor::RESOLV_CONF && (private_net || !bound(f)) {
                    // [+] followed while the sandbox runs (monitor.rs)
                    follow = !private_net;
                    continue;
                }
                if util::exists(f) {
                    bw.add(&["--ro-bind", f, f]);
                }
            }
        }
    }
    // [+] options.network: the resolvers pasta forwards (netns.rs)
    if private_net {
        bw.add_data(
            "resolv-conf",
            netns::resolv_conf(&std::fs::read_to_string("/etc/resolv.conf").unwrap_or_default()).as_bytes(),
            "/etc/resolv.conf",
        );
    }
    follow
}

/// [+] The app ID in `/.flatpak-info` of process `pid`'s root, i.e. of the
/// flatnix (or Flatpak) sandbox it runs in; None for a host process.
pub fn instance_app_id(pid: u32) -> Option<String> {
    let data = std::fs::read_to_string(format!("/proc/{}/root/.flatpak-info", pid)).ok()?;
    crate::keyfile::KeyFile::parse(&data).get_string("Application", "name")
}

/// The names of a `ListNames`/`ListActivatableNames` reply.
fn reply_names(m: &crate::dbus::Message) -> Option<Vec<String>> {
    match m.body.first() {
        Some(Value::Array(_, v)) => Some(v.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()),
        _ => None,
    }
}

/// [+] The bus's `method` (`ListNames` or `ListActivatableNames`), or why
/// it gave no list: an error reply, a timeout or a malformed reply.
fn list_names(c: &mut Connection, method: &str) -> Result<Vec<String>, String> {
    let m = c
        .call(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus"),
            method,
            vec![],
            vec![],
            TIMEOUT,
        )
        .map_err(|e| format!("the session bus did not answer {}: {}", method, e))?;
    reply_names(&m).ok_or_else(|| format!("the session bus answered {} with a malformed reply", method))
}

/// `names` the app could own through its implicit `--own=<appId>.*` or
/// `--own=org.mpris.MediaPlayer2.<appId>.*`.
fn names_in_app_subtrees(names: Vec<String>, app_id: &str) -> Vec<String> {
    let mpris = format!("org.mpris.MediaPlayer2.{}", app_id);
    names
        .into_iter()
        .filter(|n| in_subtree(n, app_id) || in_subtree(n, &mpris))
        .collect()
}

/// [+] A bus name the app could own through its implicit `--own=<appId>.*`
/// (or `org.mpris.MediaPlayer2.<appId>.*`) that some other connection owns
/// now: a host service, or another app whose ID lies below this one. Names
/// owned by instances of the same app (their sandbox's `/.flatpak-info`
/// names `app_id`) are fine. Used for app IDs that only the package chose.
/// `Ok(None)` without a session bus to connect to (`Session::get_checked`):
/// there is no name to squat, and the launch gets no bus either. `Err`
/// when a bus is there but does not complete the connection or list its
/// names (fails closed).
pub fn foreign_name_in_subtree(s: &mut Session, app_id: &str) -> Result<Option<String>, String> {
    let Some(c) = s.get_checked()? else { return Ok(None) };
    let names = list_names(c, "ListNames")?;
    let mut owner_pid = |n: &str| {
        c.call(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus"),
            "GetConnectionUnixProcessID",
            vec![Value::Str(n.to_string())],
            vec![],
            TIMEOUT,
        )
        .map(|m| m.body.first().and_then(|v| v.as_u32()))
    };
    Ok(first_foreign_owner(names, app_id, &mut owner_pid, &instance_app_id))
}

/// The decision of `foreign_name_in_subtree`: the first of `names` in the
/// app's subtrees whose owner is not an instance of `app_id`.
/// `owner_pid` asks the bus for the pid of a name's owner, `pid_app_id`
/// gives the app ID of the sandbox a pid runs in (`instance_app_id`). A
/// name that has no owner by the time it is asked (`NameHasNoOwner`) is
/// skipped; an owner whose pid or sandbox cannot be told is foreign.
pub fn first_foreign_owner(
    names: Vec<String>,
    app_id: &str,
    owner_pid: &mut dyn FnMut(&str) -> Result<Option<u32>, DbusError>,
    pid_app_id: &dyn Fn(u32) -> Option<String>,
) -> Option<String> {
    for n in names_in_app_subtrees(names, app_id) {
        let pid = match owner_pid(&n) {
            Ok(pid) => pid,
            Err(e) if e.name == "org.freedesktop.DBus.Error.NameHasNoOwner" => continue,
            Err(_) => None,
        };
        if pid.and_then(pid_app_id).as_deref() != Some(app_id) {
            return Some(n);
        }
    }
    None
}

/// [+] A name below an app's own ID that the session bus would start a
/// program for (`foreign_activatable_in_subtree`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Activatable {
    pub name: String,
    pub why: Foreign,
}

/// [+] Why an activatable name counts as another program's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Foreign {
    /// The service file the bus uses starts something other than the app.
    OtherProgram,
    /// No service file for the name is in the bus's service directories:
    /// the bus starts it from a file the launcher cannot see.
    NoServiceFile,
    /// A service file (or directory) at or before the name's in the bus's
    /// search order cannot be read: it may be the one the bus uses.
    Unreadable,
}

/// [+] A bus name the app could reach through its implicit `--own=<appId>.*`
/// (or `org.mpris.MediaPlayer2.<appId>.*`) that nobody owns yet but the bus
/// can start (ListActivatableNames), and whose D-Bus service file, the one
/// the bus picks from `service_dirs` (its search order, busconf.rs),
/// starts something other than this app: talking to the name would start
/// that host program, outside any sandbox, for the app. A service file
/// counts as the app's own when its Exec runs a launcher with `--profile`
/// P and P's app ID is `app_id`. A name with no service file in
/// `service_dirs` counts as another program's. `Ok(None)` without a
/// session bus; `Err` when a bus is there but does not complete the
/// connection or list the names (fails closed, as
/// `foreign_name_in_subtree`).
pub fn foreign_activatable_in_subtree(
    s: &mut Session,
    app_id: &str,
    service_dirs: &[String],
) -> Result<Option<Activatable>, String> {
    let Some(c) = s.get_checked()? else { return Ok(None) };
    let names = list_names(c, "ListActivatableNames")?;
    Ok(first_foreign_activatable(
        names,
        app_id,
        &|| service_files(service_dirs),
        &exec_is_app,
    ))
}

/// The decision of `foreign_activatable_in_subtree`: the first of `names`
/// in the app's subtrees that none of the (Name, Exec) `service_files`
/// names, that one of them names with an Exec the launcher could not read
/// (None), or that one of them starts with an Exec that `exec_is_app` does
/// not take for `app_id`'s. The service files are read only when a name
/// is in the subtrees.
pub fn first_foreign_activatable(
    names: Vec<String>,
    app_id: &str,
    service_files: &dyn Fn() -> Vec<(String, Option<String>)>,
    exec_is_app: &dyn Fn(&str, &str) -> bool,
) -> Option<Activatable> {
    let names = names_in_app_subtrees(names, app_id);
    if names.is_empty() {
        return None;
    }
    let files = service_files();
    names.into_iter().find_map(|n| {
        let execs: Vec<Option<&str>> = files
            .iter()
            .filter(|(name, _)| *name == n)
            .map(|(_, e)| e.as_deref())
            .collect();
        let why = if execs.is_empty() {
            Foreign::NoServiceFile
        } else if execs.iter().any(|e| e.is_none()) {
            Foreign::Unreadable
        } else if execs.iter().flatten().any(|&e| !exec_is_app(e, app_id)) {
            Foreign::OtherProgram
        } else {
            return None;
        };
        Some(Activatable { name: n, why })
    })
}

/// [+] The launch-time bus checks of an app ID that only the package
/// chose (`who` names the package and its match): no other program may
/// own a name below the ID now (`foreign_name_in_subtree`), and the bus
/// may start none for it from `service_dirs` (its service directories in
/// its search order, busconf.rs) (`foreign_activatable_in_subtree`).
/// `Ok(true)` when the checks passed, `Ok(false)` when there is no session
/// bus to connect to (the launch then gets none either); otherwise a setup
/// error (exit 126) that names the bus name or the bus error.
pub fn own_id_bus_checks(s: &mut Session, app_id: &str, who: &str, service_dirs: &[String]) -> util::Result<bool> {
    const FIX: &str = "Set security.flatnix.apps.<name>.appId to use another ID";
    let unchecked = |e: String| {
        util::Error::setup(format!(
            "app ID {} of {}: cannot check the session bus names below it ({}). Refusing to \
             start. Retry once the session bus answers, or set \
             security.flatnix.apps.<name>.appId to use another ID",
            app_id, who, e
        ))
    };
    if s.get_checked().map_err(unchecked)?.is_none() {
        crate::debug("no session bus: the app gets none either");
        return Ok(false);
    }
    if let Some(name) = foreign_name_in_subtree(s, app_id).map_err(unchecked)? {
        return Err(util::Error::setup(format!(
            "app ID {} of {} covers the bus name {}, which another program owns. The app could \
             talk to it as its own. {}",
            app_id, who, name, FIX
        )));
    }
    let Some(a) = foreign_activatable_in_subtree(s, app_id, service_dirs).map_err(unchecked)? else {
        return Ok(true);
    };
    let why = match a.why {
        Foreign::OtherProgram => {
            "which the session bus starts as another program. The app could start it and \
             talk to it as its own"
        }
        Foreign::NoServiceFile => {
            "which the session bus can start, but no service file for it is in the bus's \
             service directories. It counts as another program's"
        }
        Foreign::Unreadable => {
            "which the session bus can start, but a service file or directory the bus may \
             take it from cannot be read. It counts as another program's"
        }
    };
    Err(util::Error::setup(format!(
        "app ID {} of {} covers the bus name {}, {}. {}",
        app_id, who, a.name, why, FIX
    )))
}

/// (Name, Exec) of the D-Bus session service files the bus would use from
/// `dirs`, searched in order (the bus reads every `*.service` file of a
/// directory, whatever its name). A name keeps the files of the first
/// directory that has one, as in the bus: a later copy is shadowed. When
/// a directory has a service file that cannot be read, or cannot be
/// listed itself, the names of that directory and of every later one get
/// no Exec (None, never the app's): that file may be the one the bus
/// picks. Entries nobody can open (a dangling symlink, a symlink loop, a
/// directory) are not service files, for the bus either, and are skipped.
pub fn service_files(dirs: &[String]) -> Vec<(String, Option<String>)> {
    let mut out: Vec<(String, Option<String>)> = Vec::new();
    let mut unreadable = false;
    for d in dirs {
        let rd = match std::fs::read_dir(d) {
            Ok(rd) => rd,
            Err(e) => {
                if e.kind() == std::io::ErrorKind::PermissionDenied {
                    unreadable = true;
                }
                continue;
            }
        };
        let mut paths: Vec<std::path::PathBuf> = rd.flatten().map(|e| e.path()).collect();
        paths.sort();
        let mut here: Vec<(String, String)> = Vec::new();
        for p in paths {
            if p.extension().and_then(|x| x.to_str()) != Some("service") {
                continue;
            }
            let data = match std::fs::read(&p) {
                Ok(d) => d,
                Err(e) => {
                    // A file that cannot be read may be one the bus reads:
                    // its groups can differ from the launcher's. Nothing
                    // can read a directory named *.service, a dangling
                    // symlink (a Flatpak export directory mid-update) or
                    // a symlink loop.
                    if !matches!(
                        e.raw_os_error(),
                        Some(libc::EISDIR) | Some(libc::ENOENT) | Some(libc::ELOOP) | Some(libc::ENOTDIR)
                    ) {
                        unreadable = true;
                    }
                    continue;
                }
            };
            let kf = crate::keyfile::KeyFile::parse(&String::from_utf8_lossy(&data));
            if let Some(name) = kf.get_string("D-BUS Service", "Name") {
                here.push((name, kf.get_string("D-BUS Service", "Exec").unwrap_or_default()));
            }
        }
        // names an earlier directory has are shadowed here
        let earlier = out.len();
        for (name, exec) in here {
            if !out[..earlier].iter().any(|(n, _)| *n == name) {
                out.push((name, (!unreadable).then_some(exec)));
            }
        }
    }
    out
}

/// A service file's Exec runs a launcher with a profile of `app_id`
/// (`<launcher> --profile <P> -- ...`, as lib/mkprofile writes it).
pub fn exec_is_app(exec: &str, app_id: &str) -> bool {
    let argv: Vec<&str> = exec.split_whitespace().collect();
    if argv.get(1) != Some(&"--profile") {
        return false;
    }
    let Some(p) = argv.get(2) else { return false };
    let Ok(data) = std::fs::read_to_string(p) else {
        return false;
    };
    serde_json::from_str::<serde_json::Value>(&data)
        .ok()
        .and_then(|v| v.get("appId").and_then(|a| a.as_str()).map(|a| a == app_id))
        .unwrap_or(false)
}

/// `name` is `prefix` or below it (`prefix.*`).
pub fn in_subtree(name: &str, prefix: &str) -> bool {
    name.strip_prefix(prefix)
        .is_some_and(|r| r.is_empty() || r.starts_with('.'))
}

/// `org.freedesktop.portal.Documents.GetMountPoint`.
pub fn documents_mount_point(s: &mut Session) -> Option<String> {
    let c = s.get()?;
    match c.call(
        Some("org.freedesktop.portal.Documents"),
        "/org/freedesktop/portal/documents",
        Some("org.freedesktop.portal.Documents"),
        "GetMountPoint",
        vec![],
        vec![],
        TIMEOUT,
    ) {
        Ok(m) => m
            .body
            .first()
            .and_then(|v| v.as_bytestring())
            .and_then(|b| String::from_utf8(b).ok()),
        Err(e) => {
            if e.is_service_unknown() {
                // [+] louder than Flatpak's g_debug: without xdg-desktop-portal
                // a sandboxed app can neither open nor receive files (also
                // the only check standalone Home Manager users get).
                crate::warn(
                    "the document portal (xdg-desktop-portal) is not available: the app cannot \
                     open or receive host files. Enable xdg.portal (NixOS) or install \
                     xdg-desktop-portal",
                );
            } else {
                crate::warn(&format!("Can't get document portal: {}", e));
            }
            None
        }
    }
}

/// The document portal's mount point to bind into the sandbox: the
/// `GetMountPoint` reply, if `checked_doc_mount_point` accepts it for one of
/// `runtime_dirs` (`$XDG_RUNTIME_DIR` as set, the portal's
/// g_get_user_runtime_dir, then resolved); a refusal is a warning and no
/// mount. [+] The reply comes from whoever owns the portal's name. A dry
/// run (`dry`) prints the bind unchecked: it looks at no mount.
pub fn document_mount(s: &mut Session, runtime_dirs: &[&str], uid: u32, dry: bool) -> Option<String> {
    let mp = documents_mount_point(s)?;
    if dry {
        return Some(mp);
    }
    let mut first = None;
    for rt in runtime_dirs {
        match checked_doc_mount_point(&mp, rt, uid) {
            Ok(()) => return Some(mp),
            Err(e) => {
                first.get_or_insert(e);
            }
        }
    }
    crate::warn(&format!(
        "document portal mount refused: {}. The app cannot open or receive host files",
        first.unwrap_or_else(|| "no runtime directory".into())
    ));
    None
}

/// FUSE's `statfs` type (linux/magic.h `FUSE_SUPER_MAGIC`).
const FUSE_SUPER_MAGIC: i64 = 0x6573_5546;

/// [+] The document portal's mount point, as `GetMountPoint` returned it,
/// is bound into the sandbox only if it is the user's own FUSE mount at
/// `$XDG_RUNTIME_DIR/doc` (where xdg-document-portal mounts it): the reply
/// comes from whoever owns `org.freedesktop.portal.Documents`.
pub fn checked_doc_mount_point(mp: &str, runtime_dir: &str, uid: u32) -> Result<(), String> {
    let want = format!("{}/doc", runtime_dir.trim_end_matches('/'));
    if mp.trim_end_matches('/') != want {
        return Err(format!("{:?} is not $XDG_RUNTIME_DIR/doc ({})", mp, want));
    }
    let cp = util::cpath(std::path::Path::new(&want)).map_err(|e| e.to_string())?;
    // SAFETY: valid C string; O_PATH|O_NOFOLLOW opens the entry itself, so
    // a symlink in its place is not followed (fstatfs then reports the
    // runtime directory's file system, not FUSE)
    let fd = unsafe {
        libc::open(
            cp.as_ptr(),
            libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_DIRECTORY,
        )
    };
    if fd < 0 {
        return Err(format!("{}: {}", want, std::io::Error::last_os_error()));
    }
    // SAFETY: fresh fd we own.
    let fd = unsafe { <std::os::fd::OwnedFd as std::os::fd::FromRawFd>::from_raw_fd(fd) };
    let raw = std::os::fd::AsRawFd::as_raw_fd(&fd);
    // SAFETY: zeroed structs are valid for fstatfs/fstat to fill.
    let mut sfs: libc::statfs = unsafe { std::mem::zeroed() };
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: valid fd and out-pointers.
    if unsafe { libc::fstatfs(raw, &mut sfs) } != 0 || unsafe { libc::fstat(raw, &mut st) } != 0 {
        return Err(format!("{}: {}", want, std::io::Error::last_os_error()));
    }
    if sfs.f_type as i64 != FUSE_SUPER_MAGIC {
        return Err(format!("{} is not a FUSE mount", want));
    }
    if st.st_uid != uid {
        return Err(format!("{} belongs to uid {}, not {}", want, st.st_uid, uid));
    }
    Ok(())
}

/// `%XX`-decoding of a D-Bus address value (dbus-specification
/// "Server Addresses"); None for a malformed escape or non-UTF-8 result.
fn dbus_address_unescape(v: &str) -> Option<String> {
    let b = v.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let h = v.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(h, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// [+] The accessibility bus address that `org.a11y.Bus.GetAddress`
/// returned is proxied only if it is at-spi-bus-launcher's socket: one
/// `unix:` address whose `path` is a file directly in
/// `$XDG_RUNTIME_DIR/at-spi` (at-spi2-core bus/at-spi-bus-launcher.c), with
/// no other key but `guid`. The reply comes from whoever owns
/// `org.a11y.Bus`. Returns the address as given.
pub fn checked_a11y_address(addr: &str, runtime_dir: &str) -> Result<String, String> {
    let bad = |why: &str| Err(format!("accessibility bus address {:?} refused: {}", addr, why));
    let Some(rest) = addr.strip_prefix("unix:") else {
        return bad("not a unix: address");
    };
    if addr.contains(';') {
        return bad("more than one address");
    }
    let mut path = None;
    for kv in rest.split(',') {
        match kv.split_once('=') {
            Some(("path", v)) if path.is_none() => path = Some(v),
            Some(("guid", _)) => {}
            _ => return bad("only path and guid are allowed"),
        }
    }
    let Some(p) = path.and_then(dbus_address_unescape) else {
        return bad("no valid path");
    };
    let dir = format!("{}/at-spi", runtime_dir.trim_end_matches('/'));
    let Some(file) = p.strip_prefix(&format!("{}/", dir)) else {
        return bad("not in $XDG_RUNTIME_DIR/at-spi");
    };
    if file.is_empty() || file.contains('/') || file == "." || file == ".." {
        return bad("not a file directly in $XDG_RUNTIME_DIR/at-spi");
    }
    Ok(addr.to_string())
}

/// a11y bus address: `AT_SPI_BUS_ADDRESS` (the caller's environment), else
/// `org.a11y.Bus.GetAddress`, which must name at-spi-bus-launcher's socket
/// in one of `runtime_dirs` (`$XDG_RUNTIME_DIR` as set and resolved;
/// `checked_a11y_address`).
pub fn a11y_address(s: &mut Session, runtime_dirs: &[&str]) -> Option<String> {
    if let Ok(v) = std::env::var("AT_SPI_BUS_ADDRESS") {
        if !v.is_empty() {
            return Some(v);
        }
    }
    let c = s.get()?;
    match c.call(
        Some("org.a11y.Bus"),
        "/org/a11y/bus",
        Some("org.a11y.Bus"),
        "GetAddress",
        vec![],
        vec![],
        TIMEOUT,
    ) {
        Ok(m) => {
            let addr = m.body.first().and_then(|v| v.as_str()).unwrap_or("");
            let mut checked = runtime_dirs.iter().map(|d| checked_a11y_address(addr, d));
            match checked
                .find(Result::is_ok)
                .unwrap_or_else(|| checked_a11y_address(addr, runtime_dirs[0]))
            {
                Ok(a) => Some(a),
                Err(e) => {
                    crate::warn(&format!("{}. The app gets no accessibility bus", e));
                    None
                }
            }
        }
        Err(e) => {
            if !e.is_service_unknown() {
                crate::warn(&format!("Can't find a11y bus: {}", e));
            }
            None
        }
    }
}

/// `forward_file`: export `file` through the document portal for `app_id`.
pub fn forward_file(s: &mut Session, app_id: &str, file: &std::path::Path) -> Result<String, String> {
    let c = s.get().ok_or("no session bus")?;
    let fd = util::cpath(file)
        .map_err(|e| e.to_string())
        .and_then(|cp| {
            // SAFETY: valid C string.
            let fd = unsafe { libc::open(cp.as_ptr(), libc::O_PATH | libc::O_CLOEXEC) };
            if fd < 0 {
                Err(std::io::Error::last_os_error().to_string())
            } else {
                // SAFETY: fresh fd we own.
                Ok(unsafe { <std::os::fd::OwnedFd as std::os::fd::FromRawFd>::from_raw_fd(fd) })
            }
        })
        .map_err(|e| format!("Failed to open ‘{}’: {}", file.display(), e))?;
    let is_dir = std::fs::metadata(file).map(|m| m.is_dir()).unwrap_or(false);
    let version = c
        .get_property(
            "org.freedesktop.portal.Documents",
            "/org/freedesktop/portal/documents",
            "org.freedesktop.portal.Documents",
            "version",
        )
        .ok()
        .and_then(|v| v.as_u32())
        .unwrap_or(1);
    if version < 4 && is_dir {
        return Err(format!(
            "Directory forwarding needs version 4 of the document portal (have version {})",
            version
        ));
    }
    let perms = Value::str_array(&["read", "write"]);
    if version >= 2 {
        // DOCUMENT_ADD_FLAGS_REUSE_EXISTING = 1, DIRECTORY = 8
        let flags = 1u32 | if is_dir { 8 } else { 0 };
        let m = c
            .call(
                Some("org.freedesktop.portal.Documents"),
                "/org/freedesktop/portal/documents",
                Some("org.freedesktop.portal.Documents"),
                "AddFull",
                vec![
                    Value::Array("h".into(), vec![Value::Fd(0)]),
                    Value::U32(flags),
                    Value::Str(app_id.into()),
                    perms,
                ],
                vec![fd.as_raw_fd()],
                TIMEOUT,
            )
            .map_err(|e: DbusError| e.message)?;
        match m.body.first() {
            Some(Value::Array(_, ids)) if !ids.is_empty() => Ok(ids[0].as_str().unwrap_or("").to_string()),
            _ => Err("document portal returned no id".into()),
        }
    } else {
        let m = c
            .call(
                Some("org.freedesktop.portal.Documents"),
                "/org/freedesktop/portal/documents",
                Some("org.freedesktop.portal.Documents"),
                "Add",
                vec![Value::Fd(0), Value::Bool(true), Value::Bool(false)],
                vec![fd.as_raw_fd()],
                TIMEOUT,
            )
            .map_err(|e| e.message)?;
        let id = m.body.first().and_then(|v| v.as_str()).unwrap_or("").to_string();
        c.call(
            Some("org.freedesktop.portal.Documents"),
            "/org/freedesktop/portal/documents",
            Some("org.freedesktop.portal.Documents"),
            "GrantPermissions",
            vec![Value::Str(id.clone()), Value::Str(app_id.into()), perms],
            vec![],
            TIMEOUT,
        )
        .map_err(|e| e.message)?;
        Ok(id)
    }
}

/// The arguments of a launch with `--file-forwarding` (add_rest_args). The
/// files between two `@@`, or as URIs between `@@u` and `@@`, are exported
/// through the document portal if the app does not see them, and the app gets
/// their paths there. `available`: the sandbox has the portal's mount.
/// Without it the arguments stay as they are. A dry run exports nothing.
pub(super) fn forward_files(
    args: &[OsString],
    available: bool,
    ex: &Exports,
    session: &mut Session,
    app_id: &str,
    dry: bool,
) -> util::Result<Vec<Vec<u8>>> {
    let mut rest: Vec<Vec<u8>> = Vec::new();
    let mut forwarding = false;
    let mut forwarding_uri = false;
    if !available {
        crate::warn("Can't get document portal mount path");
    }
    for a in args {
        let ab = a.as_bytes();
        if ab == b"@@" || ab == b"@@u" {
            forwarding_uri = ab == b"@@u";
            forwarding = !forwarding;
            continue;
        }
        let mut file: Option<Vec<u8>> = None;
        if available && forwarding {
            if forwarding_uri {
                if let Some(p) = ab.strip_prefix(b"file:") {
                    file = Some(
                        file_uri_to_path(p)
                            .ok_or_else(|| Error::usage(format!("Invalid path ‘{}’", String::from_utf8_lossy(ab))))?,
                    );
                } else if ab.starts_with(b"/") {
                    file = Some(ab.to_vec());
                }
            } else {
                let p = if ab.starts_with(b"/") {
                    ab.to_vec()
                } else {
                    let mut cwd = std::env::current_dir()
                        .map(|p| p.into_os_string().into_vec())
                        .unwrap_or_else(|_| b"/".to_vec());
                    cwd.push(b'/');
                    cwd.extend_from_slice(ab);
                    cwd
                };
                file = Some(canonicalize_bytes(&p));
            }
        }
        // Visibility is decided on the lossy form: a wrong answer either
        // forwards a visible file (harmless) or passes an invisible
        // path unchanged (the app cannot open it).
        match file {
            Some(f) if !ex.path_is_visible(&String::from_utf8_lossy(&f)) => {
                let doc_id = if dry {
                    "{doc-id}".to_string()
                } else {
                    forward_file(session, app_id, std::path::Path::new(OsStr::from_bytes(&f))).map_err(Error::setup)?
                };
                let mut doc_path = format!("/run/flatpak/doc/{}/", doc_id).into_bytes();
                doc_path.extend_from_slice(basename_bytes(&f));
                rest.push(if forwarding_uri {
                    path_to_file_uri(&doc_path).into_bytes()
                } else {
                    doc_path
                });
            }
            _ => rest.push(ab.to_vec()),
        }
    }
    Ok(rest)
}

/// `g_canonicalize_filename` on raw bytes (absolute input).
fn canonicalize_bytes(path: &[u8]) -> Vec<u8> {
    let mut out: Vec<&[u8]> = Vec::new();
    for comp in path.split(|b| *b == b'/') {
        match comp {
            b"" | b"." => {}
            b".." => {
                out.pop();
            }
            c => out.push(c),
        }
    }
    if out.is_empty() {
        return b"/".to_vec();
    }
    let mut v = Vec::new();
    for c in out {
        v.push(b'/');
        v.extend_from_slice(c);
    }
    v
}

fn basename_bytes(path: &[u8]) -> &[u8] {
    let mut end = path.len();
    while end > 1 && path[end - 1] == b'/' {
        end -= 1;
    }
    let t = &path[..end];
    match t.iter().rposition(|b| *b == b'/') {
        Some(i) if t.len() > 1 => &t[i + 1..],
        _ => t,
    }
}

/// `file:` URI (after the scheme) to raw path bytes. Accepts the forms
/// GLib accepts: `file:///p`, `file://localhost/p` and `file:/p`.
fn file_uri_to_path(rest: &[u8]) -> Option<Vec<u8>> {
    let p: &[u8] = if let Some(r) = rest.strip_prefix(b"//") {
        if r.starts_with(b"/") {
            r
        } else {
            r.strip_prefix(b"localhost")?
        }
    } else if rest.starts_with(b"/") {
        rest
    } else {
        return None;
    };
    if !p.starts_with(b"/") {
        return None;
    }
    let mut out = Vec::new();
    let mut i = 0;
    while i < p.len() {
        if p[i] == b'%' {
            let h = std::str::from_utf8(p.get(i + 1..i + 3)?).ok()?;
            let v = u8::from_str_radix(h, 16).ok()?;
            if v == 0 || v == b'/' {
                return None;
            }
            out.push(v);
            i += 3;
        } else {
            out.push(p[i]);
            i += 1;
        }
    }
    Some(out)
}

fn path_to_file_uri(p: &[u8]) -> String {
    let mut s = String::from("file://");
    for &b in p {
        if b.is_ascii_alphanumeric() || b"/-._~!$&'()*+,;=:@".contains(&b) {
            s.push(b as char);
        } else {
            s.push_str(&format!("%{:02X}", b));
        }
    }
    s
}

/// `systemd_unit_name_escape`.
pub fn unit_name_escape(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b == b':' || b == b'_' || b == b'.' {
            out.push(b as char);
        } else {
            out.push_str(&format!("\\x{:02x}", b));
        }
    }
    out
}

/// True when this process already runs in a systemd service cgroup
/// (architecture.md 6.10: then the scope step is skipped).
pub fn in_service_cgroup() -> bool {
    match util::read_to_string("/proc/self/cgroup") {
        Some(s) => s.lines().any(|l| l.trim_end().ends_with(".service")),
        None => false,
    }
}

/// [+] The properties of the transient scope: `PIDs`, and the resource
/// limits of `options.limits` (docs/configuration.md, "Resource limits").
pub fn scope_properties(pid: u32, limits: Option<&crate::profile::Limits>) -> Vec<Value> {
    let prop = |name: &str, v: Value| Value::Struct(vec![Value::Str(name.into()), Value::Variant(Box::new(v))]);
    let mut props = vec![prop("PIDs", Value::Array("u".into(), vec![Value::U32(pid)]))];
    if let Some(l) = limits {
        if let Some(m) = l.memory_max {
            props.push(prop("MemoryMax", Value::U64(m)));
        }
        if let Some(c) = l.cpu_quota {
            // CPUQuota=N% is N% of one second of CPU time per second
            props.push(prop("CPUQuotaPerSecUSec", Value::U64(c.saturating_mul(10_000))));
        }
        if let Some(w) = l.io_weight {
            props.push(prop("IOWeight", Value::U64(w)));
        }
        if let Some(t) = l.tasks_max {
            props.push(prop("TasksMax", Value::U64(t)));
        }
    }
    props
}

/// `flatpak_run_in_transient_unit`, named `app-flatnix-<app>-<id>.scope`.
/// [+] With `limits`, the scope also gets those resource limits; the job's
/// result must be `done`.
pub fn run_in_transient_unit(
    uid: u32,
    app_id: &str,
    instance_id: &str,
    limits: Option<&crate::profile::Limits>,
) -> Result<(), String> {
    let path = format!("/run/user/{}/systemd/private", uid);
    if !util::exists(&path) {
        return Err("No systemd user session available, cgroups not available".into());
    }
    let mut c = Connection::open(&format!("unix:path={}", path), false, false).map_err(|e| e.to_string())?;
    let name = format!(
        "app-flatnix-{}-{}.scope",
        unit_name_escape(app_id),
        unit_name_escape(instance_id)
    );
    // SAFETY: getpid has no preconditions.
    let pid = unsafe { libc::getpid() } as u32;
    let props = Value::Array("(sv)".into(), scope_properties(pid, limits));
    let aux = Value::Array("(sa(sv))".into(), vec![]);
    let reply = c
        .call(
            Some("org.freedesktop.systemd1"),
            "/org/freedesktop/systemd1",
            Some("org.freedesktop.systemd1.Manager"),
            "StartTransientUnit",
            vec![Value::Str(name.clone()), Value::Str("fail".into()), props, aux],
            vec![],
            TIMEOUT,
        )
        .map_err(|e| e.to_string())?;
    let job = reply.body.first().and_then(|v| v.as_str()).unwrap_or("").to_string();
    crate::debug(&format!("StartTransientUnit {} -> job {}", name, job));
    // Wait for JobRemoved(u id, o job, s unit, s result) of our job. On
    // systemd's private socket signals reach every peer.
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err("timed out waiting for JobRemoved".into());
        }
        let m = c.read_message(left).map_err(|e| e.to_string())?;
        if m.msg_type == SIGNAL
            && m.member.as_deref() == Some("JobRemoved")
            && m.body.get(1).and_then(|v| v.as_str()) == Some(job.as_str())
        {
            return match m.body.get(3).and_then(|v| v.as_str()) {
                Some("done") | None => Ok(()),
                Some(r) => Err(format!("{}: job result {}", name, r)),
            };
        }
    }
}

/// [+] Move this process into its transient scope (architecture.md 6.10).
/// Without limits a failure is only logged, as in Flatpak. With
/// `options.limits` the scope is created even inside a `.service` cgroup,
/// and a launch without it is refused: the limits would silently not apply.
pub fn enter_scope(
    uid: u32,
    app_id: &str,
    instance_id: &str,
    limits: Option<&crate::profile::Limits>,
    skip_in_service: bool,
) -> crate::util::Result<()> {
    if limits.is_none() && skip_in_service && in_service_cgroup() {
        crate::debug("already in a .service cgroup. Not creating a scope");
        return Ok(());
    }
    match run_in_transient_unit(uid, app_id, instance_id, limits) {
        Ok(()) => Ok(()),
        Err(e) if limits.is_some() => Err(crate::util::Error::setup(format!(
            "cannot create the systemd scope that carries apps.<name>.limits: {}",
            e
        ))),
        Err(e) => {
            crate::debug(&format!("Failed to run in transient scope: {}", e));
            Ok(())
        }
    }
}

#[cfg(test)]
#[path = "portal_tests.rs"]
mod decision_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_uris() {
        assert_eq!(file_uri_to_path(b"///a/b%20c").unwrap(), b"/a/b c");
        assert_eq!(file_uri_to_path(b"//localhost/a").unwrap(), b"/a");
        assert_eq!(file_uri_to_path(b"/a/%E9.txt").unwrap(), b"/a/\xe9.txt");
        assert!(file_uri_to_path(b"//host/a").is_none());
        assert!(file_uri_to_path(b"/a%2Fb").is_none());
        assert!(file_uri_to_path(b"a").is_none());
    }

    /// Only flatpak-session-helper's own paths in the user's .flatpak-helper
    /// directory are bound into the sandbox.
    #[test]
    fn session_helper_reply_is_checked() {
        // a unix socket path must fit in sun_path: a short directory, or none
        let Some(d) = super::decision_tests::short_tmp("fsh") else {
            // skip-ok: short_tmp reports the skip
            return;
        };
        let rt = format!("{}/rt", d.0);
        let hd = format!("{}/.flatpak-helper", rt);
        std::fs::create_dir_all(format!("{}/monitor", hd)).unwrap();
        std::fs::create_dir_all(format!("{}/monitor", rt)).unwrap();
        let sock = format!("{}/pkcs11-flatpak-42", hd);
        let _l = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        // SAFETY: getuid has no preconditions.
        let uid = unsafe { libc::getuid() };
        let ask = |m: &str, p: &str| {
            checked_session_data(
                SessionData {
                    monitor_path: Some(m.into()),
                    pkcs11_socket: Some(p.into()),
                },
                &rt,
                uid,
            )
        };
        let ok = ask(&format!("{}/monitor", hd), &sock);
        assert_eq!(ok.monitor_path, Some(format!("{}/monitor", hd)));
        assert_eq!(ok.pkcs11_socket, Some(sock.clone()));
        // another owner of the name answering with paths of its choice
        let home = std::env::var("HOME").unwrap_or_else(|_| "/".into());
        for (m, p) in [
            (home.as_str(), format!("{}/x/pkcs11-flatpak-1", rt)),
            ("/", format!("{}/monitor", hd)),
            (&format!("{}/monitor", rt) as &str, format!("{}/pkcs11-flatpak-x", hd)),
        ] {
            let r = ask(m, &p);
            assert_eq!((r.monitor_path, r.pkcs11_socket), (None, None), "{} {}", m, p);
        }
        // a symlink in place of the monitor directory
        std::fs::rename(format!("{}/monitor", hd), format!("{}/m", hd)).unwrap();
        std::os::unix::fs::symlink("/", format!("{}/monitor", hd)).unwrap();
        assert_eq!(ask(&format!("{}/monitor", hd), &sock).monitor_path, None);
        assert!(in_subtree("org.example.App", "org.example.App"));
        assert!(in_subtree("org.example.App.Helper", "org.example.App"));
        assert!(!in_subtree("org.example.AppX", "org.example.App"));
    }

    /// A host service the bus starts on demand under the app's own ID is told
    /// from the app's own service files by the profile its Exec names.
    #[test]
    fn activatable_service_owner() {
        let t = super::decision_tests::Tmp::new("svc");
        let d = std::path::Path::new(&t.0);
        let svc = d.join("services");
        std::fs::create_dir_all(&svc).unwrap();
        let prof = d.join("profile.json");
        std::fs::write(&prof, r#"{"appId":"org.example.Term"}"#).unwrap();
        let p = prof.to_str().unwrap();
        let ours = format!("/nix/store/x-flatnix-run/bin/flatnix-run --profile {} -- /bin/term", p);
        std::fs::write(
            svc.join("a.service"),
            format!("[D-BUS Service]\nName=org.example.Term.Helper\nExec={}\n", ours),
        )
        .unwrap();
        std::fs::write(
            svc.join("b.service"),
            "[D-BUS Service]\nName=org.example.Term\nExec=/usr/bin/term-server\n",
        )
        .unwrap();
        std::fs::write(svc.join("c.txt"), "[D-BUS Service]\nName=org.example.Term.X\nExec=/x\n").unwrap();
        let files = service_files(&[svc.to_str().unwrap().to_string(), "/nonexistent".into()]);
        assert_eq!(files.len(), 2, "{:?}", files);
        assert!(exec_is_app(&ours, "org.example.Term"));
        assert!(!exec_is_app(&ours, "org.example.Other"));
        assert!(!exec_is_app("/usr/bin/term-server", "org.example.Term"));
        assert!(!exec_is_app("/x --profile /nonexistent --", "org.example.Term"));
        let foreign: Vec<_> = files
            .iter()
            .filter(|(n, e)| {
                in_subtree(n, "org.example.Term") && !e.as_deref().is_some_and(|e| exec_is_app(e, "org.example.Term"))
            })
            .map(|(n, _)| n.as_str())
            .collect();
        assert_eq!(foreign, ["org.example.Term"]);
    }

    #[test]
    fn scope_properties_carry_the_limits() {
        let names = |v: &[Value]| -> Vec<(String, String)> {
            v.iter()
                .map(|p| match p {
                    Value::Struct(f) => (
                        f[0].as_str().unwrap().to_string(),
                        match &f[1] {
                            Value::Variant(b) => format!("{:?}", b),
                            x => panic!("not a variant: {:?}", x),
                        },
                    ),
                    x => panic!("not a struct: {:?}", x),
                })
                .collect()
        };
        // no limits: PIDs only, as before
        let p = names(&scope_properties(7, None));
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].0, "PIDs");
        let l = crate::profile::Limits {
            memory_max: Some(512 << 20),
            cpu_quota: Some(150),
            io_weight: Some(20),
            tasks_max: Some(64),
        };
        let p = names(&scope_properties(7, Some(&l)));
        let want = [
            ("PIDs", "Array(\"u\", [U32(7)])".to_string()),
            ("MemoryMax", format!("U64({})", 512u64 << 20)),
            ("CPUQuotaPerSecUSec", "U64(1500000)".to_string()),
            ("IOWeight", "U64(20)".to_string()),
            ("TasksMax", "U64(64)".to_string()),
        ];
        assert_eq!(p.len(), want.len());
        for ((n, v), (wn, wv)) in p.iter().zip(want.iter()) {
            assert_eq!((n.as_str(), v), (*wn, wv));
        }
        // the D-Bus signature systemd expects: a(sv)
        let arr = Value::Array("(sv)".into(), scope_properties(7, Some(&l)));
        assert_eq!(arr.signature(), "a(sv)");
        // a field left out is not sent
        let only = crate::profile::Limits {
            tasks_max: Some(10),
            ..Default::default()
        };
        let p = names(&scope_properties(1, Some(&only)));
        assert_eq!(p.iter().map(|x| x.0.as_str()).collect::<Vec<_>>(), ["PIDs", "TasksMax"]);
    }

    #[test]
    fn escape() {
        assert_eq!(unit_name_escape("org.gnome.TextEditor"), "org.gnome.TextEditor");
        assert_eq!(unit_name_escape("org.flatnix.my-app"), "org.flatnix.my\\x2dapp");
    }
}
