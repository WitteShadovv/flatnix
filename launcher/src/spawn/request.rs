// SPDX-License-Identifier: GPL-3.0-or-later
//
//! The `flatpak run` command line that flatpak-portal builds for a Spawn call
//! (portal/flatpak-portal.c), parsed as data (docs/spawn.md 4.2). A closed
//! grammar: every token is one the portal can emit, each valued option is a
//! single `--name=value` token, singletons may appear once, and the first
//! token that does not start with `--` is the ref. Everything after the ref
//! is the payload's argv[1..], kept verbatim and never interpreted.

use std::collections::BTreeSet;
use std::os::fd::RawFd;

use crate::util::{Error, Result};

pub const MAX_ARGS: usize = 4096;
pub const MAX_TOTAL: usize = 1 << 20;
pub const MAX_TOKEN: usize = 128 << 10;
/// Highest fd number accepted in an option (the portal remaps into a small range).
pub const MAX_FD: RawFd = 65535;
pub const MAX_EXPOSE_FDS: usize = 64;

/// The flatnix runtime name (`[Application] runtime` of every flatnix
/// instance is `runtime/org.flatnix.Platform/<arch>/<version>`).
pub const FLATNIX_RUNTIME: &str = "org.flatnix.Platform";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Request {
    pub clear_env: bool,
    pub sandbox: bool,
    /// `--socket=` values (wayland, fallback-x11, x11, pulseaudio).
    pub sockets: BTreeSet<String>,
    pub share_ipc: bool,
    /// `--device=` values (dri, input, usb, kvm, shm, all).
    pub devices: BTreeSet<String>,
    /// `--share=network` (Some(true)) or `--unshare=network` (Some(false)).
    pub network: Option<bool>,
    pub no_session_bus: bool,
    pub nosocket_session_bus: bool,
    pub no_a11y_bus: bool,
    pub env_fd: Option<RawFd>,
    pub unset_env: Vec<String>,
    pub parent_pid: Option<i32>,
    pub parent_expose_pids: bool,
    pub parent_share_pids: bool,
    pub instance_id_fd: Option<RawFd>,
    pub bind_fds: Vec<RawFd>,
    pub ro_bind_fds: Vec<RawFd>,
    pub usr_fd: Option<RawFd>,
    pub app_fd: Option<RawFd>,
    pub empty_app: bool,
    pub runtime: Option<String>,
    pub runtime_version: Option<String>,
    pub cwd: Option<Vec<u8>>,
    pub command: Option<Vec<u8>>,
    pub app_id: String,
    pub arch: String,
    pub branch: String,
    pub args: Vec<Vec<u8>>,
}

impl Request {
    /// Every fd number named by an option (not the payload's inherited fds).
    pub fn option_fds(&self) -> Vec<RawFd> {
        let mut v = Vec::new();
        v.extend(self.env_fd);
        v.extend(self.instance_id_fd);
        v.extend(&self.bind_fds);
        v.extend(&self.ro_bind_fds);
        v.extend(self.usr_fd);
        v.extend(self.app_fd);
        v
    }

    /// A relaunch-mode request (no `--sandbox`).
    pub fn is_relaunch(&self) -> bool {
        !self.sandbox
    }
}

fn refuse(msg: impl Into<String>) -> Error {
    Error::usage(msg)
}

fn parse_fd(name: &str, v: &[u8]) -> Result<RawFd> {
    let s = std::str::from_utf8(v).map_err(|_| refuse(format!("{}: not a number", name)))?;
    if s.is_empty() || s.len() > 5 || !s.bytes().all(|b| b.is_ascii_digit()) || (s.len() > 1 && s.starts_with('0')) {
        return Err(refuse(format!("{}: malformed fd {:?}", name, s)));
    }
    let n: RawFd = s
        .parse()
        .map_err(|_| refuse(format!("{}: malformed fd {:?}", name, s)))?;
    if n > MAX_FD {
        return Err(refuse(format!("{}: fd {} out of range", name, n)));
    }
    Ok(n)
}

fn parse_pid(v: &[u8]) -> Result<i32> {
    let s = std::str::from_utf8(v).map_err(|_| refuse("--parent-pid: not a number"))?;
    if s.is_empty() || s.len() > 10 || !s.bytes().all(|b| b.is_ascii_digit()) || s.starts_with('0') {
        return Err(refuse(format!("--parent-pid: malformed pid {:?}", s)));
    }
    let n: i64 = s.parse().map_err(|_| refuse("--parent-pid: malformed pid"))?;
    if n <= 1 || n > i32::MAX as i64 {
        return Err(refuse("--parent-pid: out of range"));
    }
    Ok(n as i32)
}

fn utf8(name: &str, v: &[u8]) -> Result<String> {
    String::from_utf8(v.to_vec()).map_err(|_| refuse(format!("{}: not valid UTF-8", name)))
}

/// An environment variable name as flatpak-portal accepts it: non-empty,
/// no `=`, no NUL (bytes are already NUL-free). Also bounded.
pub fn valid_env_name(n: &[u8]) -> bool {
    !n.is_empty() && n.len() <= 4096 && !n.contains(&b'=') && !n.contains(&0)
}

/// Parse the arguments after `run`.
pub fn parse(args: &[Vec<u8>]) -> Result<Request> {
    if args.len() > MAX_ARGS {
        return Err(refuse(format!("more than {} arguments", MAX_ARGS)));
    }
    let mut total = 0usize;
    for a in args {
        if a.len() > MAX_TOKEN {
            return Err(refuse("argument too long"));
        }
        total += a.len() + 1;
    }
    if total > MAX_TOTAL {
        return Err(refuse("arguments too long in total"));
    }

    let mut r = Request::default();
    let mut seen: BTreeSet<&'static str> = BTreeSet::new();
    let mut once = |key: &'static str| -> Result<()> {
        if !seen.insert(key) {
            return Err(refuse(format!("{} given twice", key)));
        }
        Ok(())
    };
    let mut i = 0;
    let mut ref_: Option<&[u8]> = None;
    while i < args.len() {
        let a = args[i].as_slice();
        i += 1;
        if !a.starts_with(b"--") {
            ref_ = Some(a);
            break;
        }
        let (name, value): (&[u8], Option<&[u8]>) = match a.iter().position(|b| *b == b'=') {
            Some(p) => (&a[..p], Some(&a[p + 1..])),
            None => (a, None),
        };
        let name_s = std::str::from_utf8(name).map_err(|_| refuse("option name is not UTF-8"))?;
        match (name_s, value) {
            ("--clear-env", None) => {
                once("--clear-env")?;
                r.clear_env = true;
            }
            ("--sandbox", None) => {
                once("--sandbox")?;
                r.sandbox = true;
            }
            ("--socket", Some(v)) => {
                let v = utf8("--socket", v)?;
                if !matches!(v.as_str(), "wayland" | "fallback-x11" | "x11" | "pulseaudio") {
                    return Err(refuse(format!("--socket={} is not accepted", v)));
                }
                if !r.sockets.insert(v.clone()) {
                    return Err(refuse(format!("--socket={} given twice", v)));
                }
            }
            ("--nosocket", Some(b"session-bus")) => {
                once("--nosocket=session-bus")?;
                r.nosocket_session_bus = true;
            }
            ("--share", Some(b"ipc")) => {
                once("--share=ipc")?;
                r.share_ipc = true;
            }
            ("--share", Some(b"network")) | ("--unshare", Some(b"network")) => {
                once("--share/--unshare=network")?;
                r.network = Some(name == b"--share");
            }
            ("--device", Some(v)) => {
                let v = utf8("--device", v)?;
                if !matches!(v.as_str(), "dri" | "input" | "usb" | "kvm" | "shm" | "all") {
                    return Err(refuse(format!("--device={} is not accepted", v)));
                }
                if !r.devices.insert(v.clone()) {
                    return Err(refuse(format!("--device={} given twice", v)));
                }
            }
            ("--session-bus", None) | ("--a11y-bus", None) | ("--a11y-own-name", Some(_)) => {
                return Err(refuse(format!(
                    "{}: D-Bus access for sub-sandboxes is not supported (see \"Sandbox mode (`SANDBOX`, zypak)\" in docs/spawn.md)",
                    name_s
                )));
            }
            ("--no-session-bus", None) => {
                once("--no-session-bus")?;
                r.no_session_bus = true;
            }
            ("--no-a11y-bus", None) => {
                once("--no-a11y-bus")?;
                r.no_a11y_bus = true;
            }
            ("--env-fd", Some(v)) => {
                once("--env-fd")?;
                r.env_fd = Some(parse_fd("--env-fd", v)?);
            }
            ("--unset-env", Some(v)) => {
                if !valid_env_name(v) {
                    return Err(refuse("--unset-env: invalid variable name"));
                }
                if r.unset_env.len() >= 4096 {
                    return Err(refuse("too many --unset-env"));
                }
                r.unset_env.push(utf8("--unset-env", v)?);
            }
            ("--parent-pid", Some(v)) => {
                once("--parent-pid")?;
                r.parent_pid = Some(parse_pid(v)?);
            }
            ("--parent-expose-pids", None) => {
                once("--parent-expose-pids")?;
                r.parent_expose_pids = true;
            }
            ("--parent-share-pids", None) => {
                once("--parent-share-pids")?;
                r.parent_share_pids = true;
            }
            ("--instance-id-fd", Some(v)) => {
                once("--instance-id-fd")?;
                r.instance_id_fd = Some(parse_fd("--instance-id-fd", v)?);
            }
            ("--bind-fd", Some(v)) => r.bind_fds.push(parse_fd("--bind-fd", v)?),
            ("--ro-bind-fd", Some(v)) => r.ro_bind_fds.push(parse_fd("--ro-bind-fd", v)?),
            ("--usr-fd", Some(v)) => {
                once("--usr-fd")?;
                r.usr_fd = Some(parse_fd("--usr-fd", v)?);
            }
            ("--app-fd", Some(v)) => {
                once("--app-fd")?;
                r.app_fd = Some(parse_fd("--app-fd", v)?);
            }
            ("--app-path", Some(b"")) => {
                once("--app-path")?;
                r.empty_app = true;
            }
            ("--runtime", Some(v)) => {
                once("--runtime")?;
                r.runtime = Some(utf8("--runtime", v)?);
            }
            ("--runtime-version", Some(v)) => {
                once("--runtime-version")?;
                r.runtime_version = Some(utf8("--runtime-version", v)?);
            }
            ("--cwd", Some(v)) => {
                once("--cwd")?;
                if !v.starts_with(b"/") || v.len() > libc::PATH_MAX as usize {
                    return Err(refuse("--cwd must be an absolute path"));
                }
                r.cwd = Some(v.to_vec());
            }
            ("--command", Some(v)) => {
                once("--command")?;
                if v.is_empty() || v.starts_with(b"-") {
                    // CVE-2024-32462: a command that looks like an option
                    return Err(refuse("--command must not be empty or start with '-'"));
                }
                r.command = Some(v.to_vec());
            }
            ("--commit", Some(_)) | ("--runtime-commit", Some(_)) | ("--devel", None) => {
                return Err(refuse(format!("{} is not accepted for flatnix callers", name_s)));
            }
            _ => {
                return Err(refuse(format!(
                    "unknown or malformed option {:?}",
                    String::from_utf8_lossy(&a[..a.len().min(64)])
                )))
            }
        }
    }
    let Some(ref_) = ref_ else {
        return Err(refuse("no ref"));
    };
    let ref_s = utf8("ref", ref_)?;
    let parts: Vec<&str> = ref_s.split('/').collect();
    if parts.len() != 3 || parts.iter().any(|p| p.is_empty()) {
        return Err(refuse(format!("malformed ref {:?}", ref_s)));
    }
    if !crate::context::is_valid_app_id(parts[0]) {
        return Err(refuse(format!("invalid app id in ref {:?}", ref_s)));
    }
    r.app_id = parts[0].into();
    r.arch = parts[1].into();
    r.branch = parts[2].into();
    r.args = args[i..].to_vec();

    // cross-option rules
    if r.network.is_none() {
        return Err(refuse(
            "neither --share=network nor --unshare=network (not a flatpak-portal request)",
        ));
    }
    if r.parent_expose_pids && r.parent_share_pids {
        return Err(refuse("--parent-expose-pids and --parent-share-pids are exclusive"));
    }
    if (r.parent_expose_pids || r.parent_share_pids) != r.parent_pid.is_some() {
        return Err(refuse(
            "--parent-pid goes with exactly one of --parent-expose-pids/--parent-share-pids",
        ));
    }
    if r.empty_app && r.app_fd.is_some() {
        return Err(refuse("--app-fd and an empty --app-path are exclusive"));
    }
    if r.nosocket_session_bus != r.no_session_bus {
        return Err(refuse("--no-session-bus and --nosocket=session-bus come together"));
    }
    if r.sandbox && (r.usr_fd.is_some() || r.app_fd.is_some() || r.empty_app) {
        return Err(refuse("--usr-fd/--app-fd/--app-path are for relaunches, not --sandbox"));
    }
    if !r.sandbox && (!r.sockets.is_empty() || !r.devices.is_empty() || r.share_ipc) {
        return Err(refuse("--socket/--device/--share=ipc are only emitted with --sandbox"));
    }
    if r.bind_fds.len() + r.ro_bind_fds.len() > MAX_EXPOSE_FDS {
        return Err(refuse(format!("more than {} expose fds", MAX_EXPOSE_FDS)));
    }
    let fds = r.option_fds();
    let uniq: BTreeSet<RawFd> = fds.iter().copied().collect();
    if uniq.len() != fds.len() {
        return Err(refuse("the same fd is named by two options"));
    }
    if fds.iter().any(|fd| *fd <= 2) {
        return Err(refuse("option fds must not be stdin/stdout/stderr"));
    }
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(args: &[&str]) -> Vec<Vec<u8>> {
        args.iter().map(|s| s.as_bytes().to_vec()).collect()
    }

    /// What flatpak-portal 1.18 emits for zypak's child launch.
    const ZYPAK: &[&str] = &[
        "--sandbox",
        "--device=dri",
        "--env-fd=7",
        "--parent-pid=4242",
        "--parent-expose-pids",
        "--instance-id-fd=8",
        "--unshare=network",
        "--runtime=org.flatnix.Platform",
        "--runtime-version=26.11",
        "--cwd=/",
        "--command=/nix/store/x-zypak/bin/zypak-helper",
        "org.chromium.Chromium/x86_64/stable",
        "child",
        "-",
        "/nix/store/x-chromium/libexec/chromium/chromium",
        "--type=renderer",
    ];

    #[test]
    fn zypak_request() {
        let r = parse(&v(ZYPAK)).unwrap();
        assert!(r.sandbox && r.parent_expose_pids);
        assert_eq!(r.network, Some(false));
        assert_eq!(r.devices.iter().collect::<Vec<_>>(), ["dri"]);
        assert_eq!(r.env_fd, Some(7));
        assert_eq!(r.instance_id_fd, Some(8));
        assert_eq!(r.parent_pid, Some(4242));
        assert_eq!(r.app_id, "org.chromium.Chromium");
        assert_eq!(r.command.as_deref(), Some(&b"/nix/store/x-zypak/bin/zypak-helper"[..]));
        // payload arguments are kept verbatim, also when they look like options
        assert_eq!(r.args.last().unwrap(), b"--type=renderer");
    }

    #[test]
    fn pressure_vessel_request() {
        let r = parse(&v(&[
            "--env-fd=5",
            "--unset-env=LD_PRELOAD",
            "--parent-pid=99",
            "--parent-share-pids",
            "--share=network",
            "--app-path=",
            "--usr-fd=6",
            "--runtime=org.flatnix.Platform",
            "--runtime-version=26.11",
            "--cwd=/home/u",
            "--command=/run/pressure-vessel/pv-adverb",
            "com.valvesoftware.Steam/x86_64/stable",
            "--",
            "game",
        ]))
        .unwrap();
        assert!(r.is_relaunch() && r.empty_app && r.parent_share_pids);
        assert_eq!(r.usr_fd, Some(6));
        assert_eq!(r.unset_env, ["LD_PRELOAD"]);
        assert_eq!(r.args, v(&["--", "game"]));
    }

    #[test]
    fn hostile_tokens_are_refused() {
        let base = |extra: &[&str]| {
            let mut a: Vec<&str> = vec!["--sandbox", "--unshare=network"];
            a.extend_from_slice(extra);
            a.push("org.example.App/x86_64/stable");
            parse(&v(&a))
        };
        assert!(base(&[]).is_ok());
        for bad in [
            &["--filesystem=host"][..],
            &["--talk-name=org.freedesktop.Flatpak"],
            &["--session-bus"],
            &["--a11y-bus"],
            &["--a11y-own-name=org.example.App.x"],
            &["--commit=abc"],
            &["--runtime-commit=abc"],
            &["--devel"],
            &["--socket=session-bus"],
            &["--socket=system-bus"],
            &["--socket=ssh-auth"],
            &["--device=bogus"],
            &["--share=bogus"],
            &["--sandbox"],
            &["--command=--bind=/ /"],
            &["--command=-x"],
            &["--command="],
            &["--cwd=relative"],
            &["--env-fd=-1"],
            &["--env-fd=07"],
            &["--env-fd=1"],
            &["--env-fd=99999999"],
            &["--env-fd=7", "--env-fd=8"],
            &["--env-fd=7", "--ro-bind-fd=7"],
            &["--parent-pid=5"],
            &["--parent-pid=1", "--parent-expose-pids"],
            &["--parent-pid=5", "--parent-expose-pids", "--parent-share-pids"],
            &["--usr-fd=9"],
            &["--app-path=/x"],
            &["--unset-env=A=B"],
            &["--unset-env="],
            &["--socket=wayland", "--socket=wayland"],
            &["--no-session-bus"],
            &["--file-forwarding"],
            &["--env=LD_PRELOAD=/x"],
            &["--clear-env=1"],
            &["--"],
        ] {
            assert!(base(bad).is_err(), "{:?} accepted", bad);
        }
        // no ref, bad refs
        assert!(parse(&v(&["--sandbox", "--unshare=network"])).is_err());
        for r in [
            "org.example.App",
            "org.example.App/x86_64",
            "a/b/c/d",
            "../x/y",
            "org.example.App//stable",
        ] {
            assert!(parse(&v(&["--unshare=network", r])).is_err(), "{}", r);
        }
        // no network token: not something the portal emits
        assert!(parse(&v(&["--sandbox", "org.example.App/x86_64/stable"])).is_err());
    }

    #[test]
    fn limits() {
        let mut a: Vec<Vec<u8>> = v(&["--unshare=network", "org.example.App/x86_64/stable"]);
        a.push(vec![b'x'; MAX_TOKEN + 1]);
        assert!(parse(&a).is_err());
        let mut a: Vec<Vec<u8>> = v(&["--unshare=network", "org.example.App/x86_64/stable"]);
        a.extend(std::iter::repeat(b"x".to_vec()).take(MAX_ARGS));
        assert!(parse(&a).is_err());
        let mut a: Vec<String> = vec!["--sandbox".into(), "--unshare=network".into()];
        for i in 0..=MAX_EXPOSE_FDS {
            a.push(format!("--ro-bind-fd={}", 10 + i));
        }
        a.push("org.example.App/x86_64/stable".into());
        assert!(parse(&a.iter().map(|s| s.as_bytes().to_vec()).collect::<Vec<_>>()).is_err());
    }

    #[test]
    fn non_utf8_payload_args_are_kept() {
        let mut a = v(&["--unshare=network", "--cwd=/tmp", "org.example.App/x86_64/stable"]);
        a.push(vec![0xff, 0xfe]);
        let r = parse(&a).unwrap();
        assert_eq!(r.args, vec![vec![0xff, 0xfe]]);
    }

    fn err(r: Result<Request>) -> String {
        let e = r.unwrap_err();
        assert_eq!(e.code, crate::util::EXIT_USAGE, "{}", e.msg);
        e.msg
    }

    const REF: &str = "org.example.App/x86_64/stable";

    fn with(opts: &[&str]) -> Result<Request> {
        let mut a = v(opts);
        a.push(REF.as_bytes().to_vec());
        parse(&a)
    }

    /// Sandbox-only grants without --sandbox (a relaunch) are refused; the
    /// same options with --sandbox are accepted.
    #[test]
    fn sandbox_only_options_need_sandbox() {
        for opt in ["--socket=wayland", "--device=dri", "--share=ipc"] {
            assert_eq!(
                err(with(&["--unshare=network", opt])),
                "--socket/--device/--share=ipc are only emitted with --sandbox",
                "{}",
                opt
            );
            let r = with(&["--sandbox", "--unshare=network", opt]).unwrap();
            assert!(!r.is_relaunch());
        }
        assert!(with(&["--unshare=network"]).unwrap().is_relaunch());
    }

    #[test]
    fn option_refusals() {
        let cases: &[(&[&str], &str)] = &[
            (
                &["--sandbox", "--unshare=network", "--env-fd=65536"],
                "--env-fd: fd 65536 out of range",
            ),
            (
                &[
                    "--sandbox",
                    "--unshare=network",
                    "--parent-pid=0abc",
                    "--parent-expose-pids",
                ],
                "--parent-pid: malformed pid \"0abc\"",
            ),
            (
                &["--sandbox", "--unshare=network", "--device=dri", "--device=dri"],
                "--device=dri given twice",
            ),
            (
                &["--unshare=network", "--app-path=", "--app-fd=5"],
                "--app-fd and an empty --app-path are exclusive",
            ),
            (
                &["--sandbox", "--unshare=network", "--app-fd=5"],
                "--usr-fd/--app-fd/--app-path are for relaunches, not --sandbox",
            ),
            (
                &["--sandbox", "--unshare=network", "--app-path="],
                "--usr-fd/--app-fd/--app-path are for relaunches, not --sandbox",
            ),
            (
                &["--sandbox", "--unshare=network", "--usr-fd=5"],
                "--usr-fd/--app-fd/--app-path are for relaunches, not --sandbox",
            ),
            (
                &["--sandbox", "--unshare=network", "--env-fd=2"],
                "option fds must not be stdin/stdout/stderr",
            ),
            (
                &["--sandbox", "--unshare=network", "--no-session-bus"],
                "--no-session-bus and --nosocket=session-bus come together",
            ),
            (
                &["--sandbox", "--share=network", "--unshare=network"],
                "--share/--unshare=network given twice",
            ),
        ];
        for (opts, want) in cases {
            assert_eq!(err(with(opts)), *want, "{:?}", opts);
        }
        // positive controls
        assert_eq!(
            with(&["--sandbox", "--unshare=network", "--env-fd=65535"])
                .unwrap()
                .env_fd,
            Some(MAX_FD)
        );
        let r = with(&["--unshare=network", "--app-fd=5", "--usr-fd=6"]).unwrap();
        assert_eq!((r.app_fd, r.usr_fd), (Some(5), Some(6)));
        assert!(with(&["--sandbox", "--unshare=network", "--device=dri", "--device=kvm"]).is_ok());
    }

    /// The --unset-env count is bounded by MAX_ARGS before its own cap of
    /// 4096 can be reached: as many as fit are accepted, 4097 are refused.
    #[test]
    fn unset_env_limit() {
        let b = |n: usize| {
            let mut a: Vec<String> = vec!["--unshare=network".into()];
            a.extend((0..n).map(|i| format!("--unset-env=V{}", i)));
            a.push(REF.into());
            parse(&a.iter().map(|s| s.as_bytes().to_vec()).collect::<Vec<_>>())
        };
        assert_eq!(b(MAX_ARGS - 2).unwrap().unset_env.len(), MAX_ARGS - 2);
        assert_eq!(err(b(MAX_ARGS - 1)), format!("more than {} arguments", MAX_ARGS));
        assert_eq!(err(b(4097)), format!("more than {} arguments", MAX_ARGS));
    }

    /// Every size limit is accepted at N and refused at N+1.
    #[test]
    fn limits_at_the_boundary() {
        let base = || v(&["--unshare=network", REF]);
        // MAX_ARGS
        let mut a = base();
        a.extend(std::iter::repeat(b"x".to_vec()).take(MAX_ARGS - 2));
        assert_eq!(a.len(), MAX_ARGS);
        assert!(parse(&a).is_ok());
        a.push(b"x".to_vec());
        assert_eq!(err(parse(&a)), format!("more than {} arguments", MAX_ARGS));
        // MAX_TOKEN
        let mut a = base();
        a.push(vec![b'x'; MAX_TOKEN]);
        assert!(parse(&a).is_ok());
        a.last_mut().unwrap().push(b'x');
        assert_eq!(err(parse(&a)), "argument too long");
        // MAX_TOTAL (each token plus its NUL), with every token below MAX_TOKEN
        let mut a = base();
        let mut total: usize = a.iter().map(|t| t.len() + 1).sum();
        while total < MAX_TOTAL {
            let n = (MAX_TOTAL - total - 1).min(MAX_TOKEN - 1);
            a.push(vec![b'x'; n]);
            total += n + 1;
        }
        assert_eq!(total, MAX_TOTAL);
        assert!(a.iter().all(|t| t.len() < MAX_TOKEN));
        assert!(parse(&a).is_ok());
        a.last_mut().unwrap().push(b'x');
        assert_eq!(err(parse(&a)), "arguments too long in total");
        // MAX_FD
        assert!(with(&["--sandbox", "--unshare=network", "--ro-bind-fd=65535"]).is_ok());
        assert_eq!(
            err(with(&["--sandbox", "--unshare=network", "--ro-bind-fd=65536"])),
            "--ro-bind-fd: fd 65536 out of range"
        );
        // MAX_EXPOSE_FDS, counted over both kinds
        let fds = |n: usize| {
            let mut a: Vec<String> = vec!["--sandbox".into(), "--unshare=network".into()];
            for i in 0..n {
                let kind = if i % 2 == 0 { "--bind-fd" } else { "--ro-bind-fd" };
                a.push(format!("{}={}", kind, 10 + i));
            }
            a.push(REF.into());
            parse(&a.iter().map(|s| s.as_bytes().to_vec()).collect::<Vec<_>>())
        };
        let r = fds(MAX_EXPOSE_FDS).unwrap();
        assert_eq!(r.bind_fds.len() + r.ro_bind_fds.len(), MAX_EXPOSE_FDS);
        assert_eq!(
            err(fds(MAX_EXPOSE_FDS + 1)),
            format!("more than {} expose fds", MAX_EXPOSE_FDS)
        );
    }

    #[test]
    fn fd_and_pid_numbers() {
        assert_eq!(parse_fd("--x", b"0").unwrap(), 0);
        assert_eq!(parse_fd("--x", b"10").unwrap(), 10);
        for bad in ["00", "07", "123456", "", "+1", "-1", "1a", " 1"] {
            assert_eq!(
                parse_fd("--x", bad.as_bytes()).unwrap_err().msg,
                format!("--x: malformed fd {:?}", bad)
            );
        }
        assert_eq!(parse_fd("--x", b"65536").unwrap_err().msg, "--x: fd 65536 out of range");
        assert_eq!(parse_fd("--x", &[0xff]).unwrap_err().msg, "--x: not a number");
        assert_eq!(parse_pid(b"2").unwrap(), 2);
        assert_eq!(parse_pid(i32::MAX.to_string().as_bytes()).unwrap(), i32::MAX);
        assert_eq!(parse_pid(b"1").unwrap_err().msg, "--parent-pid: out of range");
        assert_eq!(
            parse_pid((i32::MAX as i64 + 1).to_string().as_bytes()).unwrap_err().msg,
            "--parent-pid: out of range"
        );
        for bad in ["01", "0", "", "+5", "12345678901", "1 "] {
            assert_eq!(
                parse_pid(bad.as_bytes()).unwrap_err().msg,
                format!("--parent-pid: malformed pid {:?}", bad)
            );
        }
    }
}
