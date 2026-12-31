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

/// The host's machine ID, which may only be D-Bus's own. For a launch and a
/// sub-sandbox.
pub(super) fn add_machine_id(bw: &mut Bwrap) {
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

    /// Only a /dev/shm that is a link to an unknown place is worth a warning.
    #[test]
    fn an_unexpected_dev_shm_link_is_named() {
        let said = |link: Option<&str>| shm_link_warning(link.map(str::to_string));
        assert_eq!(said(None), None);
        assert_eq!(said(Some("/run/shm")), None);
        assert!(said(Some("/srv/shm")).unwrap().contains("link to \"/srv/shm\" on"));
    }
}
