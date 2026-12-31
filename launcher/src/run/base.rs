// SPDX-License-Identifier: GPL-3.0-or-later
//
// Derived from Flatpak (https://github.com/flatpak/flatpak), which is
// LGPL-2.1-or-later; distributed here under GPL-3.0-or-later as permitted
// by section 3 of the LGPL-2.1. Flatpak's copyright notices are retained.
//
//! What a launch (`prepare_full` in mod.rs) and a sub-sandbox
//! (`build_sandbox` in sub.rs) have in common. The two decide what an app
//! gets. How it gets there is written here once.

use super::*;

const NSSWITCH: &str = "passwd: files\ngroup: files\nshadow: files\nhosts: files dns\nnetworks: files\nprotocols: files\nservices: files\nethers: files\nrpc: files\n";
const PKCS11_CONF: &str =
    "# Disable user pkcs11 config, because the host modules don't work in the runtime\nuser-config: none\n";
const DEFAULT_SHELL: &str = "/bin/sh";
const SYSFS_DIRS: &[&str] = &["/sys/block", "/sys/bus", "/sys/class", "/sys/dev", "/sys/devices"];
const CA_BUNDLES: &[&str] = &[
    "/etc/ssl/certs/ca-certificates.crt",
    "/etc/ssl/certs/ca-bundle.crt",
    "/etc/pki/tls/certs/ca-bundle.crt",
];
const DRI_DEVICES: &[&str] = &[
    "/dev/dri",
    "/dev/udmabuf",
    "/dev/mali",
    "/dev/mali0",
    "/dev/umplock",
    "/dev/nvidiactl",
    "/dev/nvidia-modeset",
    "/dev/nvidia-uvm",
    "/dev/nvidia-uvm-tools",
    "/dev/kfd",
];

/// Adds the closure of the store path that the host's `path` leads to, and
/// returns that store path.
pub(super) fn add_closure(hc: &HostClosures, path: &str, binds: &mut BTreeSet<String>) -> Option<String> {
    let root = HostClosures::root_of(path)?;
    binds.extend(hc.closure_of(&root));
    Some(root)
}

/// The host's GPU drivers as links, `(path, target)`. Their closures go into
/// `binds`.
pub(super) fn gpu_drivers(hc: &HostClosures, binds: &mut BTreeSet<String>) -> Vec<(String, String)> {
    let mut links = Vec::new();
    for path in ["/run/opengl-driver", "/run/opengl-driver-32"] {
        if let Some(root) = add_closure(hc, path, binds) {
            links.push((path.to_string(), util::realpath(path).unwrap_or(root)));
        }
    }
    links
}

/// The host's ALSA configuration, `(path, real path)`. The closures behind it
/// go into `binds`.
/// [+] /etc/alsa on NixOS is a real directory of links into /etc/static and
/// the store: each entry is bound at its own name.
pub(super) fn alsa_files(hc: &HostClosures, binds: &mut BTreeSet<String>) -> Vec<(String, String)> {
    let main = "/etc/asound.conf".to_string();
    let mut files: Vec<_> = util::realpath(&main).map(|real| (main, real)).into_iter().collect();
    files.extend(alsa_entries());
    for (_, real) in &files {
        if let Some(root) = util::store_root(real) {
            binds.extend(hc.closure_of(&root));
        }
    }
    files
}

/// [+] Files below /etc/alsa (depth <= 3) with their real paths.
fn alsa_entries() -> Vec<(String, String)> {
    fn rec(dir: &str, depth: u32, out: &mut Vec<(String, String)>) {
        if depth > 3 {
            return;
        }
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        let mut names: Vec<String> = rd
            .flatten()
            .filter_map(|e| e.path().to_str().map(str::to_string))
            .collect();
        names.sort();
        for p in names {
            let Some(r) = util::realpath(&p) else { continue };
            if util::is_dir(&r) {
                rec(&p, depth + 1, out);
            } else if util::is_regular(&r) {
                out.push((p, r));
            }
        }
    }
    let mut v = Vec::new();
    if util::is_dir("/etc/alsa") {
        rec("/etc/alsa", 0, &mut v);
    }
    v
}

/// The directories of /sys that an app may read.
pub(super) fn add_sysfs(bw: &mut Bwrap) {
    for d in SYSFS_DIRS {
        if util::access_rx(d) {
            bw.add(&["--ro-bind", d, d]);
        }
    }
}

/// /etc/passwd with `home` as the user's home directory.
pub(super) fn add_passwd(bw: &mut Bwrap, h: &Host, home: &str) {
    let passwd = format!(
        "{}:x:{}:{}:{}:{}:{}\nnfsnobody:x:65534:65534:Unmapped user:/:/sbin/nologin\n",
        h.user, h.uid, h.gid, h.real_name, home, DEFAULT_SHELL
    );
    bw.add_data("passwd", passwd.as_bytes(), "/etc/passwd");
}

/// The files of /etc that every sandbox gets (they replace the runtime's
/// /etc), but passwd. `fonts`: fontconfig's configuration too. `alsa`: what
/// `alsa_files` found.
pub(super) fn add_etc(bw: &mut Bwrap, h: &Host, fonts: bool, alsa: &[(String, String)]) {
    let mut group = String::new();
    if let Some(g) = group_name(h.gid) {
        group.push_str(&format!("{}:x:{}:{}\n", g, h.gid, h.user));
    }
    group.push_str("nfsnobody:x:65534:\n");
    bw.add_data("group", group.as_bytes(), "/etc/group");
    bw.add_data("pkcs11-conf", PKCS11_CONF.as_bytes(), "/etc/pkcs11/pkcs11.conf");
    add_machine_id(bw);
    bw.add_data("nsswitch", NSSWITCH.as_bytes(), "/etc/nsswitch.conf");
    if let Some(r) = util::realpath("/etc/fonts").filter(|r| fonts && util::is_dir(r)) {
        bw.add(&["--ro-bind", &r, "/etc/fonts"]);
    }
    for f in CA_BUNDLES {
        if let Some(r) = util::realpath(f) {
            bw.add(&["--ro-bind", &r, f]);
        }
    }
    for (dest, real) in alsa {
        bw.add(&["--ro-bind", real, dest]);
    }
    bw.add(&["--symlink", "../run/host/os-release", "/etc/os-release"]);
}

/// The host's time zone and its zone database. `below_etc`: the database goes
/// to /etc/zoneinfo, for a root whose /usr is read-only (FHS mode).
pub(super) fn add_time_zone(bw: &mut Bwrap, below_etc: bool) {
    let tz = host_timezone();
    if let Some(tzdir) = host_tzdir() {
        add_zone_files(bw, below_etc, &tzdir, &tz);
    }
    bw.add_data("timezone", format!("{}\n", tz).as_bytes(), "/etc/timezone");
}

fn add_zone_files(bw: &mut Bwrap, below_etc: bool, tzdir: &str, tz: &str) {
    if below_etc {
        fhs::add_tz_args(bw, tzdir, tz);
    } else {
        bw.add(&["--ro-bind", tzdir, "/usr/share/zoneinfo"]);
        bw.add(&["--symlink", &format!("../usr/share/zoneinfo/{}", tz), "/etc/localtime"]);
        bw.add(&["--symlink", "../usr/share/zoneinfo", "/etc/zoneinfo"]);
    }
}

/// `flatpak_get_timezone`.
fn host_timezone() -> String {
    if let Some(link) = util::resolve_link("/etc/localtime") {
        let canonical = util::canonicalize_filename(&link);
        let mut tzdirs: Vec<String> = Vec::new();
        if let Ok(t) = std::env::var("TZDIR") {
            tzdirs.push(t);
        }
        tzdirs.push("/usr/share/zoneinfo".into());
        tzdirs.push("/etc/zoneinfo".into());
        for tzdir in tzdirs {
            if let Some(rest) = canonical.strip_prefix(&tzdir) {
                let rest = rest.trim_start_matches('/');
                if !rest.is_empty() {
                    return rest.to_string();
                }
            }
        }
        // NixOS: /etc/localtime -> /etc/zoneinfo/Area/City (chain)
        if let Some(i) = canonical.find("/zoneinfo/") {
            return canonical[i + 10..].to_string();
        }
    }
    if let Some(s) = util::read_to_string("/etc/timezone") {
        return s.trim_end().to_string();
    }
    "UTC".into()
}

fn host_tzdir() -> Option<String> {
    let cands = [
        std::env::var("TZDIR").ok(),
        Some("/etc/zoneinfo".into()),
        Some("/usr/share/zoneinfo".into()),
    ];
    cands
        .into_iter()
        .flatten()
        .find_map(|d| util::realpath(&d).filter(|r| util::is_dir(r)))
}

fn group_name(gid: u32) -> Option<String> {
    let mut buf = vec![0u8; 16384];
    // SAFETY: zeroed group is a valid out-parameter.
    let mut gr: libc::group = unsafe { std::mem::zeroed() };
    let mut res: *mut libc::group = std::ptr::null_mut();
    // SAFETY: valid buffers.
    let r = unsafe { libc::getgrgid_r(gid, &mut gr, buf.as_mut_ptr() as *mut libc::c_char, buf.len(), &mut res) };
    if r != 0 || res.is_null() {
        return None;
    }
    // SAFETY: gr_name points into buf.
    Some(
        unsafe { std::ffi::CStr::from_ptr(gr.gr_name) }
            .to_string_lossy()
            .into_owned(),
    )
}

/// The host's machine ID, which may only be D-Bus's own.
fn add_machine_id(bw: &mut Bwrap) {
    let files = ["/etc/machine-id", "/var/lib/dbus/machine-id"];
    if let Some(f) = files.into_iter().find(|f| util::exists(f)) {
        bw.add(&["--ro-bind", f, "/etc/machine-id"]);
    }
}

/// What to say about the host's /dev/shm if it is a `link` that add_devices does
/// not know: with `--dev-bind /dev` the app gets the link alone. Flatpak warns too.
pub(super) fn shm_link_warning(link: Option<String>) -> Option<String> {
    let to = link.filter(|to| to != "/run/shm")?;
    Some(format!(
        "/dev/shm is a link to {:?} on this host, not to /run/shm. This app may get no shared memory",
        to
    ))
}

/// `/dev` with the devices of the permissions `devices`
/// (`flatpak_run_add_environment_args`), for a launch and a sub-sandbox.
/// `per_app_shm` gives the directory for /dev/shm that the instances of an app
/// share (`per-app-dev-shm`).
pub(super) fn add_devices(
    bw: &mut Bwrap,
    devices: u32,
    per_app_shm: Option<&dyn Fn() -> Result<String>>,
) -> Result<()> {
    if devices & DEVICE_ALL != 0 {
        bw.add(&["--dev-bind", "/dev", "/dev"]);
        if let Some(m) = shm_link_warning(util::readlink("/dev/shm")) {
            crate::warn(&m);
        }
        if util::lstat("/dev/shm")
            .map(|s| util::is_type(&s, libc::S_IFDIR))
            .unwrap_or(false)
        {
            if devices & DEVICE_SHM != 0 {
            } else if let Some(shm) = per_app_shm {
                bw.add(&["--bind", &shm()?, "/dev/shm"]);
            } else {
                bw.add(&["--tmpfs", "/dev/shm"]);
            }
        } else if util::readlink("/dev/shm").as_deref() == Some("/run/shm") {
            if devices & DEVICE_SHM != 0 && util::is_dir("/run/shm") {
                bw.add(&["--bind", "/run/shm", "/run/shm"]);
            } else if let Some(shm) = per_app_shm {
                bw.add(&["--bind", &shm()?, "/run/shm"]);
            } else {
                // [+] Flatpak's --dir would be read-only with readOnlyRoot
                bw.add(&["--tmpfs", "/run/shm"]);
            }
        }
        return Ok(());
    }
    bw.add(&["--dev", "/dev"]);
    bw.add(&["--dev-bind-try", "/dev/ntsync", "/dev/ntsync"]);
    if devices & DEVICE_USB != 0 && util::is_dir("/dev/bus/usb") {
        bw.add(&["--dev-bind", "/dev/bus/usb", "/dev/bus/usb"]);
    }
    if devices & DEVICE_DRI != 0 {
        for d in DRI_DEVICES {
            if util::exists(d) {
                bw.add(&["--dev-bind", d, d]);
            }
        }
        for i in 0..20 {
            let d = format!("/dev/nvidia{}", i);
            if util::exists(&d) {
                bw.add(&["--dev-bind", &d, &d]);
            }
        }
    }
    if devices & DEVICE_INPUT != 0 && util::is_dir("/dev/input") {
        bw.add(&["--dev-bind", "/dev/input", "/dev/input"]);
    }
    if devices & DEVICE_KVM != 0 && util::exists("/dev/kvm") {
        bw.add(&["--dev-bind", "/dev/kvm", "/dev/kvm"]);
    }
    if devices & DEVICE_SHM != 0 {
        if let Some(r) = util::realpath("/dev/shm") {
            bw.add(&["--bind", &r, "/dev/shm"]);
        }
    } else if let Some(shm) = per_app_shm {
        bw.add(&["--bind", &shm()?, "/dev/shm"]);
    }
    Ok(())
}

/// Mounts the directory of the instance `inst`, one of those in `base`. None is
/// a dry run. Returns its ID and the directory.
pub(super) fn add_instance_dir(bw: &mut Bwrap, base: &str, inst: Option<&instance::Instance>) -> (String, String) {
    let id = inst.map_or("{instance-id}", |i| &i.id).to_string();
    let dir = format!("{}/{}", base, id);
    let inside = format!("/run/flatpak/.flatpak/{}", id);
    let lock = format!("{}/.ref", inside);
    bw.add(&["--ro-bind", &dir, &inside, "--lock-file", &lock]);
    bw.add_runtime_dir_member(".flatpak");
    (id, dir)
}

/// Opens the file `name` of the instance's directory `dir`.
pub(super) fn open_instance_file(dir: &str, name: &str, flags: i32) -> Result<OwnedFd> {
    let path = format!("{}/{}", dir, name);
    util::open_fd(&path, flags | libc::O_CLOEXEC, 0o644)
        .map_err(|e| Error::setup(format!("Failed to open {}: {}", path, e)))
}

/// Writes the files of the instance `inst` (None: a dry run) and gives the
/// sandbox its /.flatpak-info, with the text `info`. Returns the file for
/// `--info-fd` and the lock on the instance.
pub(super) fn add_instance_files(
    bw: &mut Bwrap,
    inst: Option<instance::Instance>,
    info: &str,
) -> Result<(FdSource, Option<OwnedFd>)> {
    let (file, data, bwrapinfo, lock) = match inst {
        None => (FdSource::Dry, FdSource::Dry, FdSource::Dry, None),
        Some(i) => {
            let (tmp, path) = (format!("{}/.info.tmp", i.dir), format!("{}/info", i.dir));
            std::fs::write(&tmp, info).map_err(|e| Error::setup(format!("{}: {}", tmp, e)))?;
            std::fs::rename(&tmp, &path).map_err(|e| Error::setup(format!("{}: {}", path, e)))?;
            let open = |name: &str, flags: i32| open_instance_file(&i.dir, name, flags).map(FdSource::Owned);
            let (file, data) = (open("info", libc::O_RDONLY)?, open("info", libc::O_RDONLY)?);
            let bwrapinfo = open("bwrapinfo.json", libc::O_RDWR | libc::O_CREAT | libc::O_TRUNC)?;
            save_environ(&i)?;
            (file, data, bwrapinfo, Some(i.lock))
        }
    };
    bw.add(&["--perms", "0600"]);
    bw.add_fd_arg("--file", "flatpak-info-file", file, Some("/.flatpak-info"));
    bw.add_fd_arg("--ro-bind-data", "flatpak-info-data", data, Some("/.flatpak-info"));
    Ok((bwrapinfo, lock))
}

/// run-environ (`flatpak_run_save_environ`): the launcher's environment, which
/// in flatnix-spawn is the caller's run-environ.
/// [+] FLATNIX_INSTANCE_ID names this instance to flatnix-spawn, which
/// flatpak-portal starts with this file as its environment (docs/spawn.md
/// 3.1); an inherited value is dropped first.
fn save_environ(i: &instance::Instance) -> Result<()> {
    let mut environ = Vec::new();
    for (k, v) in std::env::vars_os() {
        if k == "FLATNIX_INSTANCE_ID" {
            continue;
        }
        environ.extend_from_slice(k.as_bytes());
        environ.push(b'=');
        environ.extend_from_slice(v.as_bytes());
        environ.push(0);
    }
    environ.extend_from_slice(format!("FLATNIX_INSTANCE_ID={}", i.id).as_bytes());
    environ.push(0);
    let path = format!("{}/run-environ", i.private_dir);
    let flags = libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_CLOEXEC;
    let fd = util::open_fd(&path, flags, 0o400).map_err(|e| Error::setup(format!("{}: {}", path, e)))?;
    util::write_all(fd.as_raw_fd(), &environ).map_err(|e| Error::setup(format!("{}: {}", path, e)))
}

/// The command line that a dry run shows: bwrap at `bwrap`, its options and
/// the app's `command` with `args`.
pub(super) fn dry_command_line(bw: &Bwrap, bwrap: &str, command: &str, args: &[Vec<u8>]) -> Vec<String> {
    let mut v = vec![bwrap.to_string()];
    v.extend(bw.render_dry());
    v.extend(["--".into(), command.into()]);
    v.extend(args.iter().map(|a| String::from_utf8_lossy(a).into_owned()));
    v
}

/// The ruleset for `plan`. The child restricts itself with it right before it
/// execs bwrap (supervise.rs).
pub(super) fn landlock_ruleset(plan: Option<&landlock::Plan>) -> Result<Option<landlock::Ruleset>> {
    let Some(p) = plan else { return Ok(None) };
    let fd = landlock::create_ruleset(p.scoped)
        .map_err(|e| Error::setup(format!("Landlock ruleset: {}", std::io::Error::from_raw_os_error(e))))?;
    Ok(Some(landlock::Ruleset { fd, flags: p.flags }))
}

impl Launch {
    /// The start of `command` with `args` in the sandbox `fin`, whose `info`
    /// is `Bwrap::info`. The rest is empty: a caller sets what it has.
    pub(super) fn new(fin: bwrap::Finished, info: std::fs::File, command: Vec<u8>, args: Vec<Vec<u8>>) -> Launch {
        let mut argv: Vec<Vec<u8>> = fin.argv.into_iter().map(String::into_bytes).collect();
        argv.extend([b"--".to_vec(), command]);
        argv.extend(args);
        Launch {
            argv,
            inherit: fin.inherit,
            noinherit: fin.noinherit,
            info,
            pid1: None,
            locks: Vec::new(),
            monitor: None,
            pid_file: None,
            notify: None,
            cleanup: Vec::new(),
            spare_outer: false,
            stop_leftovers: false,
            landlock: None,
            pending: None,
            nix_proxy: None,
            bus_proxy: None,
            audit: None,
            watch: None,
            advice: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The /dev/shm that the instances of an app share is not made next to
    /// the host's.
    #[test]
    fn the_hosts_dev_shm_wins_over_a_shared_one() {
        let shm = |devices: u32| {
            let made = std::cell::Cell::new(false);
            let make = || {
                made.set(true);
                Ok("/shared".to_string())
            };
            let mut bw = Bwrap::new(true);
            add_devices(&mut bw, devices, Some(&make)).unwrap();
            (
                made.get(),
                bw.render_dry()
                    .ends_with(&["--bind", "/shared", "/dev/shm"].map(String::from)),
            )
        };
        assert_eq!(shm(0), (true, true));
        assert_eq!(shm(DEVICE_SHM), (false, false));
        assert_eq!(shm(DEVICE_ALL | DEVICE_SHM), (false, false));
    }

    #[test]
    fn the_zone_database_goes_where_it_can() {
        let mut bw = Bwrap::new(true);
        add_zone_files(&mut bw, true, "/zi", "Europe/Zurich");
        assert_eq!(
            bw.render_dry().join(" "),
            "--ro-bind /zi /etc/zoneinfo --symlink zoneinfo/Europe/Zurich /etc/localtime"
        );
        let mut bw = Bwrap::new(true);
        add_zone_files(&mut bw, false, "/zi", "Europe/Zurich");
        assert_eq!(
            bw.render_dry().join(" "),
            "--ro-bind /zi /usr/share/zoneinfo --symlink ../usr/share/zoneinfo/Europe/Zurich /etc/localtime \
             --symlink ../usr/share/zoneinfo /etc/zoneinfo"
        );
    }

    /// A CLI sandbox has a home directory of its own.
    #[test]
    fn passwd_names_the_home_of_the_sandbox() {
        let dir = |name: &str| format!("/home/user/{}", name);
        let h = Host {
            uid: 1000,
            gid: 100,
            user: "user".into(),
            real_name: "A User".into(),
            home: "/home/user".into(),
            pw_home: "/home/user".into(),
            runtime_dir: "/run/user/1000".into(),
            real_rt: "/run/user/1000".into(),
            config_home: dir(".config"),
            cache_home: dir(".cache"),
            data_home: dir(".local/share"),
        };
        let mut bw = Bwrap::new(false);
        add_passwd(&mut bw, &h, "/home/user/.var/cli/tool");
        let files = bw.finish("bwrap", None).map_err(|e| e.msg).unwrap().inherit;
        let passwd = std::fs::read_to_string(format!("/proc/self/fd/{}", files[0].as_raw_fd())).unwrap();
        let first = "user:x:1000:100:A User:/home/user/.var/cli/tool:/bin/sh";
        assert_eq!(passwd.lines().next(), Some(first));
    }

    #[test]
    fn a_launch_takes_over_the_files_and_the_command() {
        let mut bw = Bwrap::new(false);
        bw.add_data("data", b"data", "/data");
        bw.add_sync_fd().map_err(|e| e.msg).unwrap();
        let info = std::fs::File::open("/dev/null").unwrap();
        let fin = bw.finish("bwrap", None).map_err(|e| e.msg).unwrap();
        let fds = |l: &[OwnedFd]| Vec::from_iter(l.iter().map(|f| f.as_raw_fd()));
        let (inherit, noinherit) = (fds(&fin.inherit), fds(&fin.noinherit));
        assert_eq!(noinherit.len(), 1, "the other end of the sync pipe");
        let l = Launch::new(fin, info, b"/bin/app".to_vec(), vec![b"-x".to_vec()]);
        assert_eq!((fds(&l.inherit), fds(&l.noinherit)), (inherit, noinherit));
        assert_eq!((l.spare_outer, l.stop_leftovers), (false, false));
        assert!(l
            .argv
            .ends_with(&[b"--".to_vec(), b"/bin/app".to_vec(), b"-x".to_vec()]));
    }

    /// Only a /dev/shm that is a link to an unknown place is worth a warning.
    #[test]
    fn an_unexpected_dev_shm_link_is_named() {
        let said = |link: Option<&str>| shm_link_warning(link.map(str::to_string));
        assert_eq!(said(None), None);
        assert_eq!(said(Some("/run/shm")), None);
        assert!(said(Some("/srv/shm")).unwrap().contains("link to \"/srv/shm\" on"));
    }
}
