// SPDX-License-Identifier: GPL-3.0-or-later
//
//! Tests of whole sub-sandboxes on a host of their own (host_tests.rs).

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::super::host_tests::{
    answer, app_host, difference, expected, full_host, input, options, profile, store, test_user, TestHost, ENV, UID,
};
use super::super::launch_tests::launched;
use super::*;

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
    /// Exposes of /srv/ro and /srv/rw, and /app as the working directory.
    exposes: bool,
    /// The PID namespace is below the caller's.
    expose_pids: bool,
    /// `extraBinds` of the app: source, place, mode.
    binds: Vec<(String, String, String)>,
    /// What its own grants hide from it.
    caller_exports: Vec<Export>,
    /// Not a dry run.
    start: bool,
}

type Built = Result<(Outcome, Option<Record>)>;

/// Builds `c` for its app, in the process on the test host.
fn build(c: &Case) -> Built {
    let dir = |path: &str| util::open_fd(path, libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC, 0).unwrap();
    // SAFETY: trivial syscall.
    let pid = unsafe { libc::getpid() };
    let mut p = profile(c.fhs);
    let bind = |(src, dest, mode)| json!({ "src": src, "dest": dest, "mode": mode });
    p["permissions"]["extraBinds"] = c.binds.iter().cloned().map(bind).collect();
    let exposed = |(dest, writable): (&str, bool)| Exposed {
        fd: dir(dest),
        dest: dest.into(),
        writable,
    };
    let exposes = [("/srv/ro", false), ("/srv/rw", true)];
    let s = SubSandbox {
        dry: !c.start,
        profile: &Profile::from_json(&p.to_string()).unwrap(),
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
        exposes: exposes.into_iter().filter(|_| c.exposes).map(exposed).collect(),
        caller_exports: &c.caller_exports,
        pid_mode: if c.expose_pids { PidMode::Expose } else { PidMode::New },
        cwd: c.exposes.then(|| relaunch::APP_DIR.into()),
        command: b"/bin/sh".to_vec(),
        args: vec![b"-c".to_vec(), b"true".to_vec()],
        notify_fd: c.start.then(|| dir("/")),
    };
    build_sandbox(s, host_info()?)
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
        format!("{} files that bwrap does not get", l.noinherit.len()),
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
    let all = cases.iter().map(|c| got(build(c)).unwrap());
    answer(&Vec::from_iter(all));
}

fn built_on(h: &TestHost, cases: &[Case]) -> Vec<Got> {
    // the caller's ID in the environment of flatnix-spawn
    let env = [&ENV[..], &[("FLATNIX_INSTANCE_ID", "1")]].concat();
    h.run("run::sub::sub_tests::built_there", &env, &cases)
}

/// The options of a sub-sandbox in their order, each with the grants that it
/// needs. The filter of multiarch has the same name in a dry run
/// (`a_start_is_what_the_dry_run_shows`).
const OPTIONS: &str = r"
@bwrap/bin/bwrap
--clearenv
sound: --ro-bind @alsa @alsa
--ro-bind @app @app
dri|all: --ro-bind @driver @driver
dri|all: --ro-bind @driver-32 @driver-32
fhs: --ro-bind @fhs @fhs
--ro-bind @font/share/fonts @font/share/fonts
--ro-bind @fontconfig @fontconfig
!clear: --ro-bind @locales @locales
dri|all: --ro-bind @mesa @mesa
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
!pids: --unshare-user
!pids: --disable-userns
pids: --assert-userns-disabled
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
all: --dev-bind /dev /dev
all !shm: --tmpfs /dev/shm
!all: --dev /dev
!all: --dev-bind-try /dev/ntsync /dev/ntsync
!all usb: --dev-bind /dev/bus/usb /dev/bus/usb
!all dri: --dev-bind /dev/dri /dev/dri
!all dri: --dev-bind /dev/udmabuf /dev/udmabuf
!all dri: --dev-bind /dev/nvidiactl /dev/nvidiactl
!all dri: --dev-bind /dev/nvidia0 /dev/nvidia0
!all input: --dev-bind /dev/input /dev/input
!all kvm: --dev-bind /dev/kvm /dev/kvm
!all shm: --bind /dev/shm /dev/shm
--tmpfs /home/user
--tmpfs /tmp
--tmpfs /var/tmp
exposes: --ro-bind-fd {fd:expose:0} /srv/ro
exposes: --bind-fd {fd:expose:1} /srv/rw
wayland: --ro-bind /run/user/65534/wayland-0 /run/flatpak/wayland-0
--tmpfs /tmp/.X11-unix
x11: --ro-bind /tmp/.X11-unix/X7 /tmp/.X11-unix/X7
x11: --ro-bind-data {fd:xauthority} /run/flatpak/Xauthority
sound: --ro-bind-data {fd:pulse-config} /run/flatpak/pulse/config
sound: --ro-bind-fd {fd:socket:/run/user/65534/pulse/native} /run/flatpak/pulse/native
pids: --userns {fd:userns}
pids: --userns2 {fd:userns2}
pids: --pidns {fd:pidns}
pids: --sync-fd {fd:sync}
--tmpfs /run/host/fonts-cache
--remount-ro /run/host/fonts-cache
--ro-bind @profile/share/fonts /run/host/profile-fonts/0
--ro-bind-fd {fd:theme:/home/user/.local/share/fonts} /run/host/user-fonts
--tmpfs /run/host/user-fonts-cache
--remount-ro /run/host/user-fonts-cache
--ro-bind-data {fd:font-dirs} /run/host/font-dirs.xml
--ro-bind-data {fd:fonts-conf} /run/flatnix/fonts.conf
dri|all: --symlink @driver /run/opengl-driver
dri|all: --symlink @driver-32 /run/opengl-driver-32
--symlink ../../../.flatpak-info /run/user/65534/flatpak-info
--symlink ../../flatpak/.flatpak /run/user/65534/.flatpak
wayland: --symlink ../../flatpak/wayland-0 /run/user/65534/wayland-0
sound: --symlink ../../flatpak/pulse /run/user/65534/pulse
exposes: --dir /app
--remount-ro /
exposes: --chdir /app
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
            "all" => c.devices |= DEVICE_ALL,
            "multiarch" => c.features |= FEATURE_MULTIARCH,
            "exposes" => c.exposes = true,
            "pids" => c.expose_pids = true,
            "clear" => c.clear_env = true,
            other => panic!("{}", other),
        }
    }
    c
}

/// A sub-sandbox gets these options in this order, and each grant adds its own.
#[test]
fn each_grant_adds_its_options() {
    let Some(h) = full_host("options") else {
        return; // skip-ok: TestHost::new reports the skip
    };
    let all = [
        "all",
        "network",
        "ipc",
        "wayland",
        "x11",
        "sound",
        "dri",
        "input",
        "usb",
        "kvm",
        "shm",
        "multiarch",
        "exposes",
        "pids",
        "fhs",
        "clear",
    ];
    // devices=all takes the place of the single ones
    let several = [&all[..0], &all[..], &all[1..]];
    let grants = Vec::from_iter(several.into_iter().chain(all.chunks(1)));
    let cases = Vec::from_iter(grants.iter().map(|on| case_of(on)));
    let wrong = grants.iter().zip(built_on(&h, &cases)).filter_map(|(on, got)| {
        let d = difference(&got.options, &expected(OPTIONS, on))?;
        Some(format!("with {:?}: {}", on, d))
    });
    let wrong = Vec::from_iter(wrong);
    assert!(wrong.is_empty(), "{:#?}", wrong);
}

/// A start gets what the dry run shows, with these files behind it.
#[test]
fn a_start_is_what_the_dry_run_shows() {
    let Some(h) = full_host("start") else {
        return; // skip-ok: TestHost::new reports the skip
    };
    let dry = case_of(&["network", "wayland", "sound", "dri", "multiarch", "pids", "fhs"]);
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
        ("{fd:seccomp}", "@filters/multiarch.bpf"),
        ("{fd:socket:", ""),
        ("{fd:theme:", ""),
        ("{fd:userns}", "/caller/run/.userns"),
        ("{fd:userns2}", "user"),
        ("{fd:pidns}", "pid"),
        ("{fd:sync}", "pipe"),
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
            "has pid1 monitor spare_outer".to_string(),
            "1 locks, cleanup []".into(),
            // the other end of the pipe
            "1 files that bwrap does not get".into(),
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
            got(build(&case)).unwrap().options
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

/// The place of an option of bwrap that shows something: a bind, a file with
/// the launcher's text, or a link that does not lead into the store. A link
/// that does shows only what both sandboxes have.
fn shows(option: &str) -> Option<&str> {
    let mut words = option.split(' ');
    let (opt, from, at) = (words.next()?, words.next()?, words.next()?);
    let shows = opt.contains("bind") || opt == "--symlink" && !from.starts_with('@');
    (shows && words.next().is_none()).then_some(at)
}

/// Every place that `extraBinds` can cover, with each directory above it, is
/// gone from the sub-sandbox then, and nothing else is. The places come from
/// the options themselves, so a new one counts too.
#[test]
fn a_covered_place_is_not_in_the_sub_sandbox() {
    let Some(h) = full_host("covered") else {
        return; // skip-ok: TestHost::new reports the skip
    };
    let all = [
        "network",
        "ipc",
        "wayland",
        "x11",
        "sound",
        "dri",
        "input",
        "usb",
        "kvm",
        "shm",
        "multiarch",
    ];
    for grants in [&all[..], &[&all[..], &["fhs"]].concat()] {
        let base = case_of(grants);
        let full = built_on(&h, std::slice::from_ref(&base)).remove(0).options;
        let mut places = BTreeSet::new();
        for at in full.iter().filter_map(|o| shows(o)) {
            let at = at.replace('@', &store(""));
            places.extend(Path::new(&at).ancestors().map(|a| a.to_str().unwrap().to_string()));
        }
        places.retain(|at| {
            let closure = [store("app"), store("fhs")].into();
            check_extra_bind("/srv/ro", at, "ro", &test_user(), &closure).is_ok()
        });
        for known in ["/etc", "/etc/machine-id", "/dev/ntsync", "/sys/class", "/etc/timezone"] {
            assert!(places.contains(known), "{}: {:?}", known, places);
        }
        let cases = Vec::from_iter(places.iter().map(|at| Case {
            binds: vec![("/srv/ro".into(), at.clone(), "ro".into())],
            ..base.clone()
        }));
        let wrong = places.iter().zip(built_on(&h, &cases)).filter_map(|(at, got)| {
            let at = at.replace(&store(""), "@");
            let below = |o: &&String| shows(o).is_some_and(|p| util::has_path_prefix(p, &at));
            let want = Vec::from_iter(full.iter().filter(|o| !below(o)).cloned());
            Some(format!("{}: {}", at, difference(&got.options, &want)?))
        });
        let wrong = Vec::from_iter(wrong);
        assert!(wrong.is_empty(), "{:#?}", wrong);
    }
}

/// Source, place and mode of a bind, and the options that come and go with it.
type CoverCase<'a> = (&'a str, &'a str, &'a str, &'a [String], &'a [&'a str]);

/// What the settings cover inside a directory of the host is empty in the
/// sub-sandbox. The host's own file of a place covers nothing, unless the app
/// may do less with it.
#[test]
fn a_covered_place_in_a_directory_is_empty() {
    let Some(h) = full_host("covered-inside") else {
        return; // skip-ok: TestHost::new reports the skip
    };
    h.dir("/sys/class/net");
    h.link("/sys/class/link", "net");
    h.file("/dev/dri/card0", "");
    let tmpfs = |at: &str| format!("--tmpfs {}", at);
    let empty = |at: &str| format!("--ro-bind-data {{fd:covered}} {}", at);
    let app = store("app/bin/app");
    let zurich = "/etc/zoneinfo/Europe/Zurich";
    let other = "/srv/ro";
    let fonts = "--ro-bind-fd {fd:theme:/home/user/.local/share/fonts} /run/host/user-fonts";
    let zoneinfo = "--ro-bind @tzdata/share/zoneinfo /usr/share/zoneinfo";
    let cases: &[CoverCase] = &[
        (other, "/sys/class/net", "ro", &[tmpfs("/sys/class/net")], &[]),
        (other, "/dev/dri/card0", "ro", &[empty("/dev/dri/card0")], &[]),
        (
            other,
            "/etc/fonts/fonts.conf",
            "ro",
            &[empty("/etc/fonts/fonts.conf")],
            &[],
        ),
        (other, &app, "ro", &[empty("@app/bin/app")], &[]),
        // through a link of the launcher
        (other, zurich, "ro", &[empty("/usr/share/zoneinfo/Europe/Zurich")], &[]),
        // the host has nothing there
        (other, "/sys/class/none", "ro", &[], &[]),
        // nothing can lie on a link, or in a directory known only as an open file
        (
            other,
            "/sys/class/link",
            "ro",
            &[],
            &["--ro-bind /sys/class /sys/class"],
        ),
        (other, "/run/host/user-fonts/mono.ttf", "ro", &[], &[fonts]),
        // the host's own
        ("/etc", "/etc", "ro", &[], &[]),
        ("/etc/hosts", "/etc//hosts", "ro", &[], &[]),
        // this one is not the host's
        ("/usr", "/usr", "ro", &[], &[zoneinfo]),
        ("/dev/dri", "/dev/dri", "dev", &[], &[]),
        ("/dev/dri/card0", "/dev/dri/card0", "dev", &[], &[]),
        ("/dev/dri", "/dev/dri", "ro", &[], &["--dev-bind /dev/dri /dev/dri"]),
        (
            "/dev/dri/card0",
            "/dev/dri/card0",
            "rw",
            &[empty("/dev/dri/card0")],
            &[],
        ),
        ("/dev/shm", "/dev/shm", "rw", &[], &[]),
        ("/dev/shm", "/dev/shm", "ro", &[], &["--bind /dev/shm /dev/shm"]),
    ];
    let base = case_of(&["network", "sound", "dri", "shm"]);
    let mut input = vec![base.clone()];
    input.extend(cases.iter().map(|(src, dest, mode, ..)| Case {
        binds: vec![(src.to_string(), dest.to_string(), mode.to_string())],
        ..base.clone()
    }));
    // a grant with an exception
    input.push(Case {
        caller_exports: vec![
            Export {
                path: "/sys".into(),
                mode: record::MODE_RO.into(),
            },
            hidden("/sys/class/net"),
        ],
        ..base.clone()
    });
    let mut got = built_on(&h, &input).into_iter().map(|g| g.options);
    let full = got.next().unwrap();
    let hidden = [tmpfs("/sys/class/net")];
    let want = cases
        .iter()
        .map(|(_, dest, mode, new, gone)| (format!("{} {}", mode, dest), *new, *gone));
    let want = want.chain([("hidden".to_string(), &hidden[..], &[][..])]);
    let wrong = want.zip(got).filter_map(|((what, new, gone), got)| {
        let mut want = full.clone();
        want.retain(|o| !gone.contains(&o.as_str()));
        // where the grants of a launch are, or its extraBinds
        let next = if what == "hidden" {
            "--tmpfs /tmp/.X11-unix"
        } else {
            "--remount-ro /"
        };
        let at = want.iter().position(|o| o == next).unwrap();
        want.splice(at..at, new.iter().cloned());
        Some(format!("{}: {}", what, difference(&got, &want)?))
    });
    let wrong = Vec::from_iter(wrong);
    assert!(wrong.is_empty(), "{:#?}", wrong);
}

fn hidden(path: &str) -> Export {
    Export {
        path: path.into(),
        mode: record::MODE_HIDDEN.into(),
    }
}

/// Of what a launch and a sub-sandbox both mount, the same part comes before
/// the grants, the same between these and the `extraBinds`, and the same after.
/// So each covers the same in both.
#[test]
fn covers_come_where_a_launch_has_them() {
    let Some(h) = full_host("cover-order") else {
        return; // skip-ok: TestHost::new reports the skip
    };
    h.dir("/sys/class/net");
    h.dir("/sys/class/tty");
    let launch: Vec<String> = launched(&h, "covered", false);
    let sub = Case {
        binds: vec![("/srv/ro".into(), "/sys/class/tty".into(), "ro".into())],
        caller_exports: vec![hidden("/sys/class/net")],
        ..case_of(&["network", "ipc", "wayland", "x11", "sound", "dri"])
    };
    let sub = built_on(&h, &[sub]).remove(0).options;
    let parts = |options: &[String], bind: &str| {
        let at = |o: &str| options.iter().position(|x| x == o).unwrap();
        let (grants, binds) = (at("--tmpfs /sys/class/net"), at(bind));
        assert!(grants < binds, "{:#?}", options);
        let mounts = options.iter().enumerate();
        let mounts = mounts.filter(|(i, o)| ![grants, binds].contains(i) && !o.starts_with("--setenv"));
        BTreeMap::from_iter(mounts.map(|(i, o)| (o.clone(), (i > grants) as u8 + (i > binds) as u8)))
    };
    let launch = parts(&launch, "--ro-bind /srv/ro /sys/class/tty");
    let sub = parts(&sub, "--tmpfs /sys/class/tty");
    let of = |what: &str| Vec::from_iter(sub.iter().filter(|(o, _)| o.contains(what)).map(|(_, part)| *part));
    // each kind is there
    for (what, part) in [
        (" /etc/machine-id", 0),
        (" /dev/dri", 0),
        (" /run/flatpak/wayland-0", 1),
        (" /tmp/.X11-unix/X7", 1),
        (" /run/flatpak/pulse/native", 1),
        (" /run/host/user-fonts", 1),
        (" /run/opengl-driver", 1),
    ] {
        assert!(of(what).contains(&part), "{}: {:?}", what, of(what));
    }
    let wrong = sub.iter().filter_map(|(o, part)| {
        let there = launch.get(o)?;
        (there != part).then(|| format!("{}: part {} of a launch, here {}", o, there, part))
    });
    let wrong = Vec::from_iter(wrong);
    assert!(wrong.is_empty(), "{:#?}", wrong);
}

/// The display comes after the grants, so an app without /tmp has it. So have
/// its sub-sandboxes.
#[test]
fn a_hidden_tmp_leaves_the_display() {
    let Some(h) = full_host("hidden-tmp") else {
        return; // skip-ok: TestHost::new reports the skip
    };
    let x11 = "--ro-bind /tmp/.X11-unix/X7 /tmp/.X11-unix/X7".to_string();
    let launch: Vec<String> = launched(&h, "no-tmp", false);
    assert!(launch.contains(&x11), "{:#?}", launch);
    let with = case_of(&["ipc", "x11"]);
    let without = Case {
        caller_exports: vec![hidden("/tmp")],
        ..with.clone()
    };
    let got = built_on(&h, &[with, without]);
    assert!(got[0].options.contains(&x11), "{:#?}", got[0].options);
    assert_eq!(difference(&got[1].options, &got[0].options), None);
}

/// The kernel allows 249 bytes for the name of a file in memory.
#[test]
fn a_covered_place_can_have_a_long_path() {
    let Some(h) = full_host("long") else {
        return; // skip-ok: TestHost::new reports the skip
    };
    let path = format!("/sys/class/{}/{}", "a".repeat(200), "b".repeat(200));
    h.file(&path, "of the host");
    let case = Case {
        binds: vec![("/srv/ro".into(), path.clone(), "ro".into())],
        start: true,
        ..case_of(&["network"])
    };
    let got = built_on(&h, &[case]).remove(0);
    let empty = format!("--ro-bind-data {{fd:covered}} {}", path);
    assert!(got.options.contains(&empty), "{:#?}", got.options);
    assert_eq!(got.files["{fd:covered}"], "");
}

/// Without the host's /dev there is still one. What the caller exposes stays.
#[test]
fn a_covered_dev_leaves_the_plain_one() {
    let Some(h) = full_host("covered-dev") else {
        return; // skip-ok: TestHost::new reports the skip
    };
    let cover = |src: &str, at: &str, mode: &str| Case {
        binds: vec![(src.into(), at.into(), mode.into())],
        ..case_of(&["all", "shm", "exposes"])
    };
    let cases = [
        cover("/srv/ro", "/dev", "ro"),
        cover("/dev", "/dev", "rw"),
        cover("/dev", "/dev", "dev"),
        cover("/srv/ro", "/srv/rw", "ro"),
    ];
    let got = built_on(&h, &cases);
    let has = |g: &Got, o: &str| g.options.iter().any(|x| x == o);
    for plain in &got[..2] {
        assert!(has(plain, "--dev /dev"), "{:?}", plain.options);
        let bound = |o: &String| o.contains("bind") && o.ends_with(" /dev");
        assert!(!plain.options.iter().any(bound), "{:?}", plain.options);
    }
    for full in &got[2..] {
        assert!(has(full, "--dev-bind /dev /dev"), "{:?}", full.options);
        assert!(has(full, "--bind-fd {fd:expose:1} /srv/rw"), "{:?}", full.options);
    }
}
