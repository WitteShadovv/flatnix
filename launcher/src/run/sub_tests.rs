// SPDX-License-Identifier: GPL-3.0-or-later
//
//! Tests of whole sub-sandboxes on a host of their own (host_tests.rs).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::super::host_tests::{answer, input, store, TestHost, UID};
use super::*;

#[path = "sub_before_tests.rs"]
mod before;

const EXAMPLE: &str = include_str!("../../../docs/examples/org.gnome.TextEditor.profile.json");

/// The environment of the launcher there.
const ENV: [(&str, &str); 3] = [
    ("DISPLAY", ":7"),
    ("LANG", "de_CH.UTF-8"),
    ("LOCALE_ARCHIVE", "/run/current-system/sw/lib/locale/locale-archive"),
];

/// A host with the two apps of `profile`.
fn app_host(name: &str) -> Option<TestHost> {
    let h = TestHost::new(name)?;
    for f in ["app/bin/env", "app/bin/sh", "bwrap/bin/bwrap"] {
        h.file(&store(f), "");
    }
    // one sock_filter each: open_seccomp_filter checks the size only
    for f in ["base", "multiarch"] {
        h.file(&store(&format!("filters/{}.bpf", f)), [0; 8]);
    }
    h.file(&store("closure/closure"), store("app"));
    // one has an FHS root, with a cache of its libraries in the caller
    h.dir(&store("fhs/usr/lib64"));
    h.link(&store("fhs/lib64"), "/usr/lib64");
    h.file(&store("fhs/etc/profile"), "");
    h.file(&store("closure/fhs"), [store("app"), store("fhs")].join("\n"));
    h.file("/caller/run/flatnix/fhs/ld.so.cache", "cache");
    Some(h)
}

/// The same with everything that a sub-sandbox may get.
fn full_host(name: &str) -> Option<TestHost> {
    let h = app_host(name)?;
    let rt = format!("/run/user/{}", UID);
    for d in ["block", "bus", "class", "dev", "devices"] {
        h.dir(&format!("/sys/{}", d));
    }
    for d in ["bus/usb", "dri", "input", "shm"] {
        h.dir(&format!("/dev/{}", d));
    }
    for f in ["kvm", "nvidia0", "nvidiactl", "udmabuf"] {
        h.file(&format!("/dev/{}", f), "");
    }
    for f in ["gai.conf", "host.conf", "hosts", "machine-id", "resolv.conf"] {
        h.file(&format!("/etc/{}", f), f);
    }
    h.file("/etc/group", format!("people:x:{}:\n", UID));
    h.file(
        "/etc/passwd",
        format!("user:x:{0}:{0}:A User:/home/user:/bin/sh\n", UID),
    );
    // the host's own store paths, and what leads to them
    for f in ["driver/lib/libGL.so", "driver-32/lib/libGL.so", "fontconfig/fonts.conf"] {
        h.file(&store(f), "");
    }
    for (path, target) in [
        ("/etc/alsa/conf.d/50-pipewire.conf", "pipewire/alsa.conf"),
        ("/etc/asound.conf", "alsa/asound.conf"),
        ("/etc/ssl/certs/ca-bundle.crt", "cacert/ca.crt"),
        ("/etc/ssl/certs/ca-certificates.crt", "cacert/ca.crt"),
        (ENV[2].1, "locales/lib/locale/locale-archive"),
    ] {
        h.file(&store(target), "");
        h.link(path, &store(target));
    }
    h.link("/etc/fonts", &store("fontconfig"));
    h.link("/run/opengl-driver", &store("driver"));
    h.link("/run/opengl-driver-32", &store("driver-32"));
    h.file(&store("tzdata/share/zoneinfo/Europe/Zurich"), "");
    h.link("/etc/zoneinfo", &store("tzdata/share/zoneinfo"));
    h.link("/etc/localtime", "/etc/zoneinfo/Europe/Zurich");
    h.dir(&store("mesa"));
    h.file("/etc/flatnix/driver", [store("driver"), store("mesa")].join("\n"));
    let index = json!({ "schemaVersion": 1, "closures": { store("driver"): "/etc/flatnix/driver" } });
    h.file("/etc/flatnix/host.json", index.to_string());
    // the user's fonts and sockets
    h.file(&store("font/share/fonts/mono.ttf"), "");
    h.link(
        &store("profile/share/fonts/mono.ttf"),
        &store("font/share/fonts/mono.ttf"),
    );
    h.link("/home/user/.nix-profile", &store("profile"));
    h.dir("/home/user/.local/share/fonts");
    h.socket("/tmp/.X11-unix/X7");
    h.socket(&format!("{}/pulse/native", rt));
    h.socket(&format!("{}/wayland-0", rt));
    Some(h)
}

/// A sub-sandbox to build.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Case {
    shares: u32,
    sockets: u32,
    devices: u32,
    features: u32,
    /// The caller has an FHS root.
    fhs: bool,
    clear_env: bool,
    env: Vec<(String, String)>,
    cwd: Option<String>,
    /// It gets a PID namespace below the caller's.
    expose_pids: bool,
    /// Directories that the caller shares, and whether to write.
    exposes: Vec<(String, bool)>,
    /// Not a dry run.
    start: bool,
}

/// Everything that a request may ask for, but `devices=all`.
fn everything() -> Case {
    Case {
        shares: SHARED_NETWORK | SHARED_IPC,
        sockets: SOCKET_WAYLAND | SOCKET_X11 | SOCKET_PULSEAUDIO,
        devices: DEVICE_DRI | DEVICE_INPUT | DEVICE_USB | DEVICE_KVM | DEVICE_SHM,
        ..Case::default()
    }
}

fn profile(fhs: bool) -> Profile {
    let mut v: serde_json::Value = serde_json::from_str(EXAMPLE).unwrap();
    v["command"] = json!({
        "default": [store("app/bin/app")],
        "path": [store("app/bin")],
        "xdgDataDirs": [store("app/share")],
        "xdgConfigDirs": [store("app/etc/xdg")],
        "binaries": {},
    });
    v["storeClosure"] = json!(store(if fhs { "closure/fhs" } else { "closure/closure" }));
    v["hostClosures"]["fallback"] = json!("none");
    v["seccomp"]["filtersDir"] = json!(store("filters"));
    v["tools"]["bwrap"] = json!(store("bwrap/bin/bwrap"));
    v["fhs"] = json!({ "binSh": store("app/bin/sh"), "usrBinEnv": store("app/bin/env") });
    if fhs {
        v["fhs"]["rootfs"] = json!(store("fhs"));
        v["fhs"]["init"] = json!(store("app/bin/sh"));
    }
    v["options"]["waylandSecurityContext"] = json!("off");
    v["options"]["systemdScope"] = json!(false);
    Profile::from_json(&v.to_string()).unwrap()
}

type Built = Result<(Outcome, Option<Record>)>;

/// Builds `c` for an app with the profile `p`, in the process on the test host.
fn build(c: &Case, p: &Profile, build_sandbox: fn(SubSandbox, Host) -> Built) -> Built {
    let dir = |path: &str| util::open_fd(path, libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC, 0).unwrap();
    // SAFETY: trivial syscall.
    let pid = unsafe { libc::getpid() };
    let s = SubSandbox {
        dry: !c.start,
        profile: p,
        caller_id: "1",
        caller_root_id: "2",
        caller_proc_root: &dir("/caller"),
        caller_pid: pid,
        caller_pidfd: &crate::spawn::sys::pidfd_open(pid).unwrap(),
        grants: Grants {
            shares: c.shares,
            sockets: c.sockets,
            devices: c.devices,
            features: c.features,
        },
        clear_env: c.clear_env,
        env: c.env.clone(),
        unset_env: vec!["UNWANTED".into()],
        exposes: Vec::from_iter(c.exposes.iter().map(|(path, writable)| Exposed {
            fd: dir(path),
            dest: path.clone(),
            writable: *writable,
        })),
        pid_mode: if c.expose_pids { PidMode::Expose } else { PidMode::New },
        cwd: c.cwd.clone(),
        command: b"/bin/sh".to_vec(),
        args: vec![b"-c".to_vec(), b"true".to_vec()],
        notify_fd: c.start.then(|| dir("/")),
    };
    build_sandbox(s, host_info()?)
}

/// An option of bwrap with its values per line. The test's store paths are
/// `@<name>`.
fn options(args: Vec<String>) -> Vec<String> {
    let mut each: Vec<String> = Vec::new();
    for a in args {
        let a = a.replace(&store(""), "@");
        match each.last_mut().filter(|_| !a.starts_with("--")) {
            Some(option) => *option += &format!(" {}", a),
            None => each.push(a),
        }
    }
    each.iter().map(|o| o.trim_end().to_string()).collect()
}

/// What a sub-sandbox gets.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Got {
    options: Vec<String>,
    /// The content of the files that it gets as open ones and of those that its
    /// instance has on the host, by name.
    files: BTreeMap<String, String>,
    /// The other parts of the dry run or of the launch, and the record.
    rest: Vec<String>,
}

fn got(built: Built) -> std::result::Result<Got, String> {
    let (outcome, record) = built.map_err(|e| format!("{}: {}", e.code, e.msg))?;
    Ok(match outcome {
        Outcome::Printed(d) => Got {
            options: options(d.bwrap),
            files: BTreeMap::new(),
            rest: vec![
                format!("{:?} {:?} {:?} {:?}", d.proxy, d.env, d.landlock, d.network),
                format!("{:?}", record),
            ],
        },
        Outcome::Exec(l) => started(*l, record),
    })
}

/// The options of bwrap whose first value is an open file.
const TAKE_FILES: [&str; 11] = [
    "--add-seccomp-fd",
    "--bind-fd",
    "--file",
    "--info-fd",
    "--pidns",
    "--ro-bind-data",
    "--ro-bind-fd",
    "--seccomp",
    "--sync-fd",
    "--userns",
    "--userns2",
];

/// `got` for a launch. An open file is named by its path, and one that is only
/// in memory by its role as in a dry run. The ID of the instance is random.
fn started(l: Launch, record: Option<Record>) -> Got {
    let pid_file = l.pid_file.unwrap();
    let instance = util::dirname(&pid_file);
    let id = util::basename(&instance).to_string();
    let same = |s: &str| s.replace(&id, "{instance-id}");
    let name = |fd: &str| {
        let path = same(&util::readlink(&format!("/proc/self/fd/{}", fd)).unwrap());
        match path.strip_prefix("/memfd:").and_then(|n| n.strip_suffix(" (deleted)")) {
            Some(role) => format!("{{fd:{}}}", role),
            // without the number of a pipe or of a namespace
            None => path.split(":[").next().unwrap().to_string(),
        }
    };
    let mut files = BTreeMap::new();
    let mut read = |name: String, path: &str| {
        let content = std::fs::read(path).unwrap();
        files.insert(name, same(&String::from_utf8_lossy(&content)));
    };
    let mut argv = Vec::from_iter(l.argv.into_iter().map(|a| String::from_utf8(a).unwrap()));
    let args = std::fs::read_to_string(format!("/proc/self/fd/{}", argv[2])).unwrap();
    let mut args = Vec::from_iter(args.split_terminator('\0').map(same));
    for i in 1..args.len() {
        if TAKE_FILES.contains(&args[i - 1].as_str()) {
            let fd = format!("/proc/self/fd/{}", args[i]);
            args[i] = name(&args[i]);
            // a namespace is a regular file too, but nobody can read it
            if util::is_regular(&fd) && args[i].starts_with(['/', '{']) {
                read(args[i].clone(), &fd);
            }
        }
    }
    let environ = format!("{}-private/run-environ", instance);
    for f in [format!("{}/info", instance), environ.clone()] {
        read(same(&f), &f);
    }
    // bwrap inherits only what supervise.rs gives it
    for f in l.inherit.iter().chain(&l.noinherit) {
        // SAFETY: trivial syscall.
        assert_eq!(unsafe { libc::fcntl(f.as_raw_fd(), libc::F_GETFD) }, libc::FD_CLOEXEC);
    }
    let has = [
        ("pid1", l.pid1.is_some()),
        ("monitor", l.monitor.is_some()),
        ("pending", l.pending.is_some()),
        ("nix_proxy", l.nix_proxy.is_some()),
        ("bus_proxy", l.bus_proxy.is_some()),
        ("audit", l.audit.is_some()),
        ("watch", l.watch.is_some()),
        ("advice", l.advice.is_some()),
        ("spare_outer", l.spare_outer),
        ("stop_leftovers", l.stop_leftovers),
    ];
    let has = has.iter().filter(|(_, is)| *is).map(|(name, _)| *name);
    let rest = vec![
        format!("has {}", Vec::from_iter(has).join(" ")),
        format!("{} locks, cleanup {:?}", l.locks.len(), l.cleanup),
        format!("pid file {}", same(&pid_file)),
        format!("info {}", name(&l.info.as_raw_fd().to_string())),
        format!("landlock {}", l.landlock.is_some()),
        format!("notify {:?}", l.notify.map(|(_, id)| same(&id))),
        format!("run-environ {:o}", util::stat(&environ).unwrap().st_mode & 0o777),
        same(&format!("{:?}", record)),
    ];
    argv.splice(1..3, args);
    Got {
        options: options(argv),
        files,
        rest,
    }
}

/// Not a test on its own: the sub-sandboxes of `built_on`.
#[test]
#[ignore]
fn built_there() {
    let Some(cases) = input::<Vec<Case>>() else {
        // skip-ok: a helper process, run only by the test that starts it
        return;
    };
    let all = cases
        .iter()
        .map(|c| got(build(c, &profile(c.fhs), build_sandbox)).unwrap());
    answer(&Vec::from_iter(all));
}

fn built_on(h: &TestHost, cases: &[Case]) -> Vec<Got> {
    // the caller's ID in the environment of flatnix-spawn
    let env = [&ENV[..], &[("FLATNIX_INSTANCE_ID", "1")]].concat();
    h.run("run::sub::sub_tests::built_there", &env, &cases)
}

/// Not a test on its own: compares `build_sandbox` with the copy of the old one.
#[test]
#[ignore]
fn compared_there() {
    let Some(cases) = input::<Vec<Case>>() else {
        // skip-ok: a helper process, run only by the test that starts it
        return;
    };
    let profiles = [false, true].map(profile);
    let mut wrong = Vec::new();
    let mut n = 0;
    let mut check = |c: &Case| {
        let p = &profiles[usize::from(c.fhs)];
        let [old, new] = [before::build_sandbox, build_sandbox].map(|f| got(build(c, p, f)));
        n += 1;
        if old != new && wrong.len() < 3 {
            wrong.push(format!("{:?}\nold {:#?}\nnew {:#?}", c, old, new));
        }
        old.is_ok()
    };
    let bits = |all: &[u32], n: usize| {
        all.iter()
            .enumerate()
            .fold(0, |m, (i, b)| m | if n >> i & 1 == 1 { *b } else { 0 })
    };
    for n in 0..1 << 13 {
        let ok = check(&Case {
            shares: bits(&[SHARED_NETWORK, SHARED_IPC], n),
            sockets: bits(&[SOCKET_WAYLAND, SOCKET_X11, SOCKET_PULSEAUDIO], n >> 2),
            devices: bits(
                &[DEVICE_DRI, DEVICE_ALL, DEVICE_KVM, DEVICE_SHM, DEVICE_INPUT, DEVICE_USB],
                n >> 5,
            ),
            fhs: n >> 11 & 1 == 1,
            clear_env: n >> 12 & 1 == 1,
            ..Case::default()
        });
        assert!(ok);
    }
    for c in &cases {
        for start in [false, true] {
            assert!(check(&Case { start, ..c.clone() }), "{:?}", c);
        }
    }
    answer(&(n, wrong));
}

/// The sub-sandbox is the same as before it shared code with the launch.
#[test]
fn nothing_has_changed() {
    let Some(h) = full_host("compare") else {
        return; // skip-ok: TestHost::new reports the skip
    };
    h.dir("/home/user/docs/in");
    let docs = |d: &str, writable: bool| (format!("/home/user/docs{}", d), writable);
    let env = |k: &str, v: String| (k.to_string(), v);
    let all = everything();
    let cases = [
        Case::default(),
        all.clone(),
        Case {
            fhs: true,
            ..all.clone()
        },
        Case {
            clear_env: true,
            ..all.clone()
        },
        Case {
            devices: DEVICE_ALL,
            features: FEATURE_MULTIARCH,
            ..all.clone()
        },
        Case {
            expose_pids: true,
            cwd: Some("/app".into()),
            ..all.clone()
        },
        Case {
            exposes: vec![docs("", true), docs("/in", false)],
            ..all.clone()
        },
        Case {
            env: vec![
                env("LOCALE_ARCHIVE", store("locales/lib/locale/locale-archive")),
                env("A", "b".into()),
            ],
            ..all
        },
    ];
    let compared = |h: &TestHost, env: &[(&str, &str)]| {
        let (n, wrong): (u32, Vec<String>) = h.run("run::sub::sub_tests::compared_there", env, &cases);
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
        assert_eq!(n, (1 << 13) + 2 * cases.len() as u32);
    };
    compared(&h, &ENV);
}

/// The options of a sub-sandbox in their order, each with the grants that it
/// needs. `!` is for a grant that it must not have.
const OPTIONS: &str = r"
@bwrap/bin/bwrap
--clearenv
sound: --ro-bind @alsa @alsa
--ro-bind @app @app
dri: --ro-bind @driver @driver
dri: --ro-bind @driver-32 @driver-32
fhs: --ro-bind @fhs @fhs
--ro-bind @font/share/fonts @font/share/fonts
--ro-bind @fontconfig @fontconfig
!clear: --ro-bind @locales @locales
dri: --ro-bind @mesa @mesa
sound: --ro-bind @pipewire @pipewire
fhs: --symlink /usr/lib64 /lib64
fhs: --ro-bind @fhs/usr /usr
fhs: --ro-bind @fhs/etc/profile /etc/profile
fhs: --ro-bind-data {fd:fhs-ld-so-conf} /etc/ld.so.conf
fhs: --size 16777216
fhs: --tmpfs /run/flatnix/fhs
fhs: --symlink /run/flatnix/fhs/ld.so.cache /etc/ld.so.cache
fhs: --ro-bind-data {fd:fhs-ld-cache} /run/flatnix/fhs/ld.so.cache
!fhs: --symlink @app/bin/sh /bin/sh
!fhs: --symlink @app/bin/env /usr/bin/env
--unshare-user
--disable-userns
--proc /proc
--unshare-pid
--die-with-parent
--dir /tmp
--dir /var/tmp
--dir /run/host
--perms 0700
--dir /run/user/65534
--symlink ../run /var/run
--ro-bind-try /proc/self/ns/user /run/.userns
--symlink /etc/timezone /var/db/zoneinfo
--ro-bind /sys/block /sys/block
--ro-bind /sys/bus /sys/bus
--ro-bind /sys/class /sys/class
--ro-bind /sys/dev /sys/dev
--ro-bind /sys/devices /sys/devices
--ro-bind-data {fd:passwd} /etc/passwd
--ro-bind-data {fd:group} /etc/group
--ro-bind-data {fd:pkcs11-conf} /etc/pkcs11/pkcs11.conf
--ro-bind /etc/machine-id /etc/machine-id
--ro-bind-data {fd:nsswitch} /etc/nsswitch.conf
--ro-bind @fontconfig /etc/fonts
--ro-bind @cacert/ca.crt /etc/ssl/certs/ca-certificates.crt
--ro-bind @cacert/ca.crt /etc/ssl/certs/ca-bundle.crt
sound: --ro-bind @alsa/asound.conf /etc/asound.conf
sound: --ro-bind @pipewire/alsa.conf /etc/alsa/conf.d/50-pipewire.conf
--symlink ../run/host/os-release /etc/os-release
fhs: --ro-bind @tzdata/share/zoneinfo /etc/zoneinfo
fhs: --symlink zoneinfo/Europe/Zurich /etc/localtime
!fhs: --ro-bind @tzdata/share/zoneinfo /usr/share/zoneinfo
!fhs: --symlink ../usr/share/zoneinfo/Europe/Zurich /etc/localtime
!fhs: --symlink ../usr/share/zoneinfo /etc/zoneinfo
--ro-bind-data {fd:timezone} /etc/timezone
--seccomp {fd:seccomp}
network: --ro-bind /etc/host.conf /etc/host.conf
network: --ro-bind /etc/hosts /etc/hosts
network: --ro-bind /etc/gai.conf /etc/gai.conf
--ro-bind /run/user/65534/.flatpak/{instance-id} /run/flatpak/.flatpak/{instance-id}
--lock-file /run/flatpak/.flatpak/{instance-id}/.ref
network: --ro-bind /run/user/65534/.flatpak/{instance-id}-private/monitor /run/host/monitor
network: --symlink /run/host/monitor/resolv.conf /etc/resolv.conf
--perms 0600
--file {fd:flatpak-info-file} /.flatpak-info
--ro-bind-data {fd:flatpak-info-data} /.flatpak-info
--ro-bind-data {fd:container-manager} /run/host/container-manager
--info-fd {fd:info}
--perms 0700
--tmpfs /run/user/65534
!ipc: --unshare-ipc
!network: --unshare-net
--dev /dev
--dev-bind-try /dev/ntsync /dev/ntsync
usb: --dev-bind /dev/bus/usb /dev/bus/usb
dri: --dev-bind /dev/dri /dev/dri
dri: --dev-bind /dev/udmabuf /dev/udmabuf
dri: --dev-bind /dev/nvidiactl /dev/nvidiactl
dri: --dev-bind /dev/nvidia0 /dev/nvidia0
input: --dev-bind /dev/input /dev/input
kvm: --dev-bind /dev/kvm /dev/kvm
shm: --bind /dev/shm /dev/shm
--tmpfs /home/user
--tmpfs /tmp
--tmpfs /var/tmp
wayland: --ro-bind /run/user/65534/wayland-0 /run/flatpak/wayland-0
--tmpfs /tmp/.X11-unix
x11: --ro-bind /tmp/.X11-unix/X7 /tmp/.X11-unix/X7
x11: --ro-bind-data {fd:xauthority} /run/flatpak/Xauthority
sound: --ro-bind-data {fd:pulse-config} /run/flatpak/pulse/config
sound: --ro-bind-fd {fd:socket:/run/user/65534/pulse/native} /run/flatpak/pulse/native
--tmpfs /run/host/fonts-cache
--remount-ro /run/host/fonts-cache
--ro-bind @profile/share/fonts /run/host/profile-fonts/0
--ro-bind-fd {fd:theme:/home/user/.local/share/fonts} /run/host/user-fonts
--tmpfs /run/host/user-fonts-cache
--remount-ro /run/host/user-fonts-cache
--ro-bind-data {fd:font-dirs} /run/host/font-dirs.xml
--ro-bind-data {fd:fonts-conf} /run/flatnix/fonts.conf
dri: --symlink @driver /run/opengl-driver
dri: --symlink @driver-32 /run/opengl-driver-32
--symlink ../../../.flatpak-info /run/user/65534/flatpak-info
--symlink ../../flatpak/.flatpak /run/user/65534/.flatpak
wayland: --symlink ../../flatpak/wayland-0 /run/user/65534/wayland-0
sound: --symlink ../../flatpak/pulse /run/user/65534/pulse
--remount-ro /
x11: --setenv DISPLAY :7
--setenv FLATPAK_ID org.gnome.TextEditor
--setenv FONTCONFIG_FILE /run/flatnix/fonts.conf
!clear: --setenv HOME /home/user
!clear: --setenv LANG de_CH.UTF-8
!clear: --setenv LOCALE_ARCHIVE @locales/lib/locale/locale-archive
--setenv PATH @app/bin
--setenv PS1 [📦 $FLATPAK_ID \W]\$
sound: --setenv PULSE_CLIENTCONFIG /run/flatpak/pulse/config
sound: --setenv PULSE_SERVER unix:/run/flatpak/pulse/native
--setenv SHELL /bin/sh
x11: --setenv XAUTHORITY /run/flatpak/Xauthority
--setenv XDG_CONFIG_DIRS @app/etc/xdg:/etc/xdg
--setenv XDG_DATA_DIRS @app/share:/run/host/share
--setenv XDG_RUNTIME_DIR /run/user/65534
wayland !x11: --setenv XDG_SESSION_TYPE wayland
x11 !wayland: --setenv XDG_SESSION_TYPE x11
--setenv container flatpak
-- /bin/sh -c true
";

/// The case with these grants of `OPTIONS`.
fn case_of(on: &[&str]) -> Case {
    let mut c = Case::default();
    for name in on {
        match *name {
            "network" => c.shares |= SHARED_NETWORK,
            "ipc" => c.shares |= SHARED_IPC,
            "wayland" => c.sockets |= SOCKET_WAYLAND,
            "x11" => c.sockets |= SOCKET_X11,
            "sound" => c.sockets |= SOCKET_PULSEAUDIO,
            "dri" => c.devices |= DEVICE_DRI,
            "input" => c.devices |= DEVICE_INPUT,
            "usb" => c.devices |= DEVICE_USB,
            "kvm" => c.devices |= DEVICE_KVM,
            "shm" => c.devices |= DEVICE_SHM,
            "fhs" => c.fhs = true,
            "clear" => c.clear_env = true,
            other => panic!("{}", other),
        }
    }
    c
}

fn expected(on: &[&str]) -> Vec<String> {
    let has = |need: &str| match need.strip_prefix('!') {
        Some(grant) => !on.contains(&grant),
        None => on.contains(&need),
    };
    let rows = OPTIONS.trim().lines().map(|l| l.split_once(": ").unwrap_or(("", l)));
    rows.filter(|(needs, _)| needs.split_whitespace().all(has))
        .map(|(_, option)| option.to_string())
        .collect()
}

/// A sub-sandbox gets these options in this order, and each grant adds its own.
#[test]
fn each_grant_adds_its_options() {
    let Some(h) = full_host("options") else {
        return; // skip-ok: TestHost::new reports the skip
    };
    let all = [
        "network", "ipc", "wayland", "x11", "sound", "dri", "input", "usb", "kvm", "shm", "fhs", "clear",
    ];
    let grants = Vec::from_iter([&all[..0], &all[..]].into_iter().chain(all.chunks(1)));
    let cases = Vec::from_iter(grants.iter().map(|on| case_of(on)));
    let mut wrong = Vec::new();
    for (on, got) in grants.iter().zip(built_on(&h, &cases)) {
        let (got, want) = (got.options, expected(on));
        if got != want {
            let not_in = |a: &[String], b: &[String]| Vec::from_iter(a.iter().filter(|o| !b.contains(o)).cloned());
            let (new, gone) = (not_in(&got, &want), not_in(&want, &got));
            wrong.push(format!(
                "with {:?}: new {:?}, gone {:?}, or another order",
                on, new, gone
            ));
        }
    }
    assert!(wrong.is_empty(), "{:#?}", wrong);
}

/// A start gets what the dry run shows, with these files behind it.
#[test]
fn a_start_is_what_the_dry_run_shows() {
    let Some(h) = full_host("start") else {
        return; // skip-ok: TestHost::new reports the skip
    };
    let dry = case_of(&["network", "wayland", "sound", "dri", "fhs"]);
    let start = Case {
        start: true,
        ..dry.clone()
    };
    let mut both = built_on(&h, &[dry, start]);
    let (start, dry) = (both.remove(1), both.remove(0));
    let instance = format!("/run/user/{}/.flatpak/{{instance-id}}", UID);
    let info = format!("{}/info", instance);
    // what is not only in memory. The host has no /dev/ntsync.
    let mut want = dry.options.join("\n");
    for (role, path) in [
        ("{fd:flatpak-info-file}", info.as_str()),
        ("{fd:flatpak-info-data}", &info),
        ("{fd:info}", &format!("{}/bwrapinfo.json", instance)),
        ("{fd:seccomp}", "@filters/base.bpf"),
        ("{fd:socket:", ""),
        ("{fd:theme:", ""),
        ("/native}", "/native"),
        ("/fonts}", "/fonts"),
        ("--dev-bind-try /dev/ntsync /dev/ntsync\n", ""),
    ] {
        assert!(want.contains(role), "{}", role);
        want = want.replace(role, path);
    }
    assert_eq!(start.options, Vec::from_iter(want.lines()));

    let file = |name: &str| start.files[name].as_str();
    assert_eq!(
        file("{fd:passwd}").lines().next(),
        Some("user:x:65534:65534:A User:/home/user:/bin/sh")
    );
    assert_eq!(file("{fd:group}").lines().next(), Some("people:x:65534:user"));
    assert!(file("{fd:nsswitch}").contains("\nhosts: files dns\n"));
    assert!(file("{fd:pkcs11-conf}").ends_with("\nuser-config: none\n"));
    assert_eq!(file("{fd:timezone}"), "Europe/Zurich\n");
    assert_eq!(file("{fd:container-manager}"), "flatpak\n");
    let text = file(&info);
    assert!(
        text.starts_with("[Application]\nname=org.gnome.TextEditor\n"),
        "{}",
        text
    );
    assert!(text.contains("\ninstance-id={instance-id}\n"), "{}", text);
    // flatpak-portal starts flatnix-spawn with it for a sub-sandbox of this one
    let environ = file(&format!("{}-private/run-environ", instance));
    let ids = environ.split('\0').filter(|v| v.starts_with("FLATNIX_INSTANCE_ID="));
    assert_eq!(Vec::from_iter(ids), ["FLATNIX_INSTANCE_ID={instance-id}"]);
    assert!(environ.split('\0').any(|v| v == "DISPLAY=:7"), "{}", environ);

    let record = start.rest.last().unwrap();
    assert!(record.contains("instance_id: \"{instance-id}\""), "{}", record);
    assert_eq!(
        start.rest[..start.rest.len() - 1],
        [
            "has monitor spare_outer".to_string(),
            "1 locks, cleanup []".into(),
            format!("pid file {}/pid", instance),
            format!("info {}/bwrapinfo.json", instance),
            // an old kernel has none
            format!("landlock {}", dry.rest[0].contains("Plan {")),
            "notify Some(\"{instance-id}\")".into(),
            "run-environ 400".into(),
        ]
    );
}

/// The variables that a caller chooses decide no mount: the locale archive
/// comes from the launcher's own environment. A caller could show any store
/// path to its sub-sandbox otherwise.
#[test]
fn a_caller_chooses_no_store_path() {
    let Some(h) = full_host("locale") else {
        return; // skip-ok: TestHost::new reports the skip
    };
    let theirs = store("theirs/lib/locale/locale-archive");
    h.file(&theirs, "");
    for k in env::LOCALE_ARCHIVE_VARS {
        let case = Case {
            env: vec![(k.to_string(), theirs.clone())],
            ..Case::default()
        };
        let options = built_on(&h, &[case]).remove(0).options;
        let has = |want: &str| options.iter().any(|o| o == want);
        assert!(has("--ro-bind @locales @locales"), "{}: {:#?}", k, options);
        assert!(
            has(&format!("--setenv {} @theirs/lib/locale/locale-archive", k)),
            "{}: {:#?}",
            k,
            options
        );
        assert!(!has("--ro-bind @theirs @theirs"), "{}: {:#?}", k, options);
    }
}

/// Not a test on its own: the options for the machine ID, /dev and /run/shm,
/// and the warnings about /dev/shm.
/// With `shared` those of a launch whose app has a /dev/shm for its instances,
/// which a sub-sandbox never has.
#[test]
#[ignore]
fn devices_there() {
    let Some(cases) = input::<Vec<(u32, bool)>>() else {
        // skip-ok: a helper process, run only by the test that starts it
        return;
    };
    let all = cases.into_iter().map(|(devices, shared)| {
        let mut got = if shared {
            let mut bw = Bwrap::new(true);
            add_etc(&mut bw, &host_info().unwrap(), false, &[]);
            add_devices(&mut bw, devices, Some(&|| Ok("/shared".into()))).unwrap();
            options(bw.render_dry())
        } else {
            let case = Case {
                devices,
                ..Case::default()
            };
            got(build(&case, &profile(false), build_sandbox)).unwrap().options
        };
        got.retain(|o| {
            let at = o.rsplit(' ').next().unwrap();
            at == "/etc/machine-id" || ["/dev", "/run/shm"].iter().any(|d| util::has_path_prefix(at, d))
        });
        let warnings = crate::TEST_WARNINGS.take().into_iter();
        got.extend(warnings.filter(|w| w.contains("/dev/shm")));
        got
    });
    answer(&Vec::from_iter(all));
}

/// A sub-sandbox gets the machine ID and the devices as a launch does,
/// however the host has them. The machine ID may only be D-Bus's own.
/// /dev/ntsync needs no permission. /dev/shm may be a link to /run/shm, on
/// which bwrap cannot mount. /run/shm is a mount then: a directory of the
/// root would be read-only (readOnlyRoot). Of another link the app gets only
/// the link with devices=all, and only that is worth a warning.
#[test]
fn a_sub_sandbox_follows_the_host_as_a_launch_does() {
    let Some(h) = app_host("devices") else {
        return; // skip-ok: TestHost::new reports the skip
    };
    h.dir("/dev/shm");
    let mut wrong = Vec::new();
    let mut check = |what: &str, id: &[&str], cases: [(u32, bool, &[&str]); 5]| {
        let input = cases.map(|(devices, shared, _)| (devices, shared));
        let got: Vec<Vec<String>> = h.run("run::sub::sub_tests::devices_there", &[], &input);
        for ((devices, shared, want), got) in cases.into_iter().zip(got) {
            let want = [id, want].concat();
            if got != want {
                wrong.push(format!(
                    "{}, devices {:#x}, shared {}: {:?}, not {:?}",
                    what, devices, shared, got, want
                ));
            }
        }
    };
    let own = "--dev /dev";
    let ntsync = "--dev-bind-try /dev/ntsync /dev/ntsync";
    let all = "--dev-bind /dev /dev";
    check(
        "no machine ID",
        &[],
        [
            (0, false, &[own, ntsync]),
            (DEVICE_SHM, false, &[own, ntsync, "--bind /dev/shm /dev/shm"]),
            (DEVICE_ALL, false, &[all, "--tmpfs /dev/shm"]),
            (DEVICE_ALL, true, &[all, "--bind /shared /dev/shm"]),
            (DEVICE_ALL | DEVICE_SHM, false, &[all]),
        ],
    );
    std::fs::remove_dir(h.at("/dev/shm")).unwrap();
    h.dir("/run/shm");
    h.link("/dev/shm", "/run/shm");
    for (file, what) in [
        ("/var/lib/dbus/machine-id", "/dev/shm is a link, D-Bus's machine ID"),
        ("/etc/machine-id", "/dev/shm is a link, both machine IDs"),
    ] {
        h.file(file, "");
        check(
            what,
            &[&format!("--ro-bind {} /etc/machine-id", file)],
            [
                (0, false, &[own, ntsync]),
                (DEVICE_SHM, false, &[own, ntsync, "--bind /run/shm /dev/shm"]),
                (DEVICE_ALL, false, &[all, "--tmpfs /run/shm"]),
                (DEVICE_ALL, true, &[all, "--bind /shared /run/shm"]),
                (DEVICE_ALL | DEVICE_SHM, false, &[all, "--bind /run/shm /run/shm"]),
            ],
        );
    }
    std::fs::remove_file(h.at("/dev/shm")).unwrap();
    h.dir("/srv/shm");
    h.link("/dev/shm", "/srv/shm");
    let warning = &base::shm_link_warning(Some("/srv/shm".into())).unwrap();
    check(
        "/dev/shm is another link",
        &["--ro-bind /etc/machine-id /etc/machine-id"],
        [
            (0, false, &[own, ntsync]),
            (DEVICE_SHM, false, &[own, ntsync, "--bind /srv/shm /dev/shm"]),
            (DEVICE_ALL, false, &[all, warning]),
            (DEVICE_ALL, true, &[all, warning]),
            (DEVICE_ALL | DEVICE_SHM, false, &[all, warning]),
        ],
    );
    assert!(wrong.is_empty(), "{:#?}", wrong);
}

/// Not a test on its own: /etc of a CLI tool without a display and sound.
#[test]
#[ignore]
fn plain_etc_there() {
    if input::<()>().is_none() {
        // skip-ok: a helper process, run only by the test that starts it
        return;
    }
    let mut bw = Bwrap::new(true);
    add_etc(&mut bw, &host_info().unwrap(), false, &[]);
    answer(&options(bw.render_dry()));
}

/// A CLI tool without a display does not learn which fonts the host has. A
/// sub-sandbox always gets them (`each_grant_adds_its_options`).
#[test]
fn a_tool_without_a_display_gets_no_fonts() {
    let Some(h) = full_host("etc") else {
        return; // skip-ok: TestHost::new reports the skip
    };
    let options: Vec<String> = h.run("run::sub::sub_tests::plain_etc_there", &[], &());
    assert!(
        options.contains(&"--ro-bind /etc/machine-id /etc/machine-id".to_string()),
        "{:?}",
        options
    );
    assert!(!options.iter().any(|o| o.contains("fonts")), "{:?}", options);
}
