// SPDX-License-Identifier: GPL-3.0-or-later
//
//! Sub-sandbox permissions (docs/spawn.md 5.2, 5.4): a port of
//! `flatpak_context_make_sandboxed` and of the grants flatpak-portal derives
//! from the sandbox flags, intersected with the caller's recorded effective
//! permissions. Every grant needs the request **and** the caller to have it,
//! so the result is a subset of the caller in every dimension (I9).

use super::record::Access;
use super::request::Request;
use crate::context::*;

/// Effective permissions of a sub-sandbox.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Grants {
    pub shares: u32,
    pub sockets: u32,
    pub devices: u32,
    pub features: u32,
}

impl Grants {
    pub fn subset_of(&self, o: &Grants) -> bool {
        self.shares & !o.shares == 0
            && self.sockets & !o.sockets == 0
            && self.devices & !o.devices == 0
            && self.features & !o.features == 0
    }
}

/// Sockets a sub-sandbox may ever get.
const SUB_SOCKETS: u32 = SOCKET_WAYLAND | SOCKET_X11 | SOCKET_PULSEAUDIO;
/// Features a sub-sandbox may ever get.
const SUB_FEATURES: u32 = FEATURE_MULTIARCH;

/// Grants for a `--sandbox` request from a caller with `caller` permissions.
/// `caller.sockets` is the computed set (x11 already resolved from
/// fallback-x11, as Context::compute_allowed does).
pub fn sandbox_grants(req: &Request, caller: &Grants) -> Grants {
    let has_dev = |name: &str| req.devices.contains(name);
    let mut g = Grants::default();
    // shares
    if req.network == Some(true) && caller.shares & SHARED_NETWORK != 0 {
        g.shares |= SHARED_NETWORK;
    }
    // sockets
    if req.sockets.contains("wayland") && caller.sockets & SOCKET_WAYLAND != 0 {
        g.sockets |= SOCKET_WAYLAND;
    }
    if (req.sockets.contains("x11") || req.sockets.contains("fallback-x11")) && caller.sockets & SOCKET_X11 != 0 {
        g.sockets |= SOCKET_X11;
    }
    if req.sockets.contains("pulseaudio") && caller.sockets & SOCKET_PULSEAUDIO != 0 {
        g.sockets |= SOCKET_PULSEAUDIO;
    }
    // ipc only with a display (X11 MIT-SHM), as flatpak-portal decides
    if req.share_ipc && caller.shares & SHARED_IPC != 0 && g.sockets & SOCKET_X11 != 0 {
        g.shares |= SHARED_IPC;
    }
    // devices
    let all = caller.devices & DEVICE_ALL != 0;
    for (name, bit) in [
        ("dri", DEVICE_DRI),
        ("input", DEVICE_INPUT),
        ("usb", DEVICE_USB),
        ("kvm", DEVICE_KVM),
    ] {
        if has_dev(name) && (caller.devices & bit != 0 || all) {
            g.devices |= bit;
        }
    }
    if has_dev("shm") && caller.devices & DEVICE_SHM != 0 {
        g.devices |= DEVICE_SHM;
    }
    if has_dev("all") && all {
        g.devices |= DEVICE_ALL;
    }
    // features: only multiarch is inherited (flatpak_context_make_sandboxed)
    g.features = caller.features & FEATURE_MULTIARCH;
    g.sockets &= SUB_SOCKETS;
    g.features &= SUB_FEATURES;
    // A device the caller has only through `all` is granted by name; the
    // subset check below is on "what the caller can reach", so map it.
    debug_assert!(narrower(&g, caller));
    g
}

/// I9 for devices counts a named device as covered by the caller's `all`.
pub fn narrower(sub: &Grants, caller: &Grants) -> bool {
    let caller_dev = if caller.devices & DEVICE_ALL != 0 {
        DEVICE_ALL | DEVICE_DRI | DEVICE_INPUT | DEVICE_USB | DEVICE_KVM | (caller.devices & DEVICE_SHM)
    } else {
        caller.devices
    };
    let c = Grants {
        devices: caller_dev,
        ..*caller
    };
    sub.subset_of(&c)
}

/// The seccomp filter a sub-sandbox gets: `base` or `multiarch`, never
/// wider than the caller's (whose name is `caller_filter`).
pub fn sub_seccomp(sub: &Grants) -> String {
    seccomp_filter_name(sub.features & FEATURE_MULTIARCH)
}

/// Whether filter `sub` is at most as permissive as `caller`: every feature
/// in its name is in the caller's.
pub fn seccomp_subset(sub: &str, caller: &str) -> bool {
    if sub == "base" {
        return true;
    }
    let c: Vec<&str> = caller.split('-').collect();
    sub.split('-').all(|f| c.contains(&f))
}

/// Whether the caller's `spawn` access allows the request.
pub fn access_allows(access: Access, req: &Request) -> bool {
    match access {
        Access::None => false,
        Access::Sandbox => req.sandbox,
        Access::All => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spawn::request::parse;

    fn req(extra: &[&str]) -> Request {
        let mut a: Vec<Vec<u8>> = vec![b"--sandbox".to_vec()];
        a.extend(extra.iter().map(|s| s.as_bytes().to_vec()));
        a.push(b"org.example.App/x86_64/stable".to_vec());
        parse(&a).unwrap()
    }

    const EVERYTHING: &[&str] = &[
        "--socket=wayland",
        "--socket=x11",
        "--socket=fallback-x11",
        "--socket=pulseaudio",
        "--share=ipc",
        "--device=dri",
        "--device=input",
        "--device=usb",
        "--device=kvm",
        "--device=shm",
        "--device=all",
        "--share=network",
    ];

    #[test]
    fn nothing_requested_gives_nothing() {
        let caller = Grants {
            shares: SHARED_NETWORK | SHARED_IPC,
            sockets: SOCKET_WAYLAND | SOCKET_X11 | SOCKET_PULSEAUDIO | SOCKET_SESSION_BUS,
            devices: DEVICE_ALL,
            features: FEATURE_DEVEL | FEATURE_MULTIARCH | FEATURE_BLUETOOTH,
        };
        let g = sandbox_grants(&req(&["--unshare=network"]), &caller);
        assert_eq!(
            g,
            Grants {
                features: FEATURE_MULTIARCH,
                ..Default::default()
            }
        );
        assert_eq!(sub_seccomp(&g), "multiarch");
    }

    #[test]
    fn caller_without_permissions_gives_nothing() {
        let g = sandbox_grants(&req(EVERYTHING), &Grants::default());
        assert_eq!(g, Grants::default());
        assert_eq!(sub_seccomp(&g), "base");
    }

    #[test]
    fn never_devel_bluetooth_or_buses() {
        let caller = Grants {
            shares: SHARED_NETWORK | SHARED_IPC,
            sockets: u32::MAX,
            devices: u32::MAX,
            features: u32::MAX,
        };
        let g = sandbox_grants(&req(EVERYTHING), &caller);
        assert_eq!(g.features, FEATURE_MULTIARCH);
        assert_eq!(g.sockets & !(SOCKET_WAYLAND | SOCKET_X11 | SOCKET_PULSEAUDIO), 0);
        assert!(g.sockets & SOCKET_SESSION_BUS == 0 && g.sockets & SOCKET_SYSTEM_BUS == 0);
        assert!(seccomp_subset(&sub_seccomp(&g), "devel-multiarch-bluetooth"));
    }

    #[test]
    fn ipc_needs_x11() {
        let caller = Grants {
            shares: SHARED_IPC,
            sockets: SOCKET_WAYLAND,
            ..Default::default()
        };
        let g = sandbox_grants(&req(&["--unshare=network", "--socket=wayland", "--share=ipc"]), &caller);
        assert_eq!(g.shares, 0);
        assert_eq!(g.sockets, SOCKET_WAYLAND);
    }

    /// Property: for random callers and random requests the result is a
    /// subset of the caller and its seccomp filter is no wider.
    #[test]
    fn property_subset_of_caller() {
        let mut s: u64 = 0x2545f4914f6cdd1d;
        let mut rnd = || {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            s
        };
        // every dimension is granted for some inputs: the property is not
        // vacuously true of an always-empty result
        let mut nonempty = [false; 4];
        for _ in 0..5000 {
            let caller = Grants {
                shares: (rnd() as u32) & 0b11,
                sockets: (rnd() as u32) & 0x7ff,
                devices: (rnd() as u32) & 0x3f,
                features: (rnd() as u32) & 0x1f,
            };
            let mut extra: Vec<&str> = EVERYTHING
                .iter()
                .copied()
                .filter(|_| rnd() % 2 == 0)
                .filter(|t| *t != "--share=network")
                .collect();
            extra.push(if rnd() % 2 == 0 {
                "--share=network"
            } else {
                "--unshare=network"
            });
            let g = sandbox_grants(&req(&extra), &caller);
            nonempty[0] |= g.shares != 0;
            nonempty[1] |= g.sockets != 0;
            nonempty[2] |= g.devices != 0;
            nonempty[3] |= g.features != 0;
            assert!(narrower(&g, &caller), "{:?} not within {:?}", g, caller);
            let cf = seccomp_filter_name(caller.features);
            assert!(seccomp_subset(&sub_seccomp(&g), &cf), "{} vs {}", sub_seccomp(&g), cf);
        }
        assert_eq!(nonempty, [true; 4]);
    }

    #[test]
    fn access() {
        let sb = req(&["--unshare=network"]);
        let mut rl = sb.clone();
        rl.sandbox = false;
        assert!(!access_allows(Access::None, &sb));
        assert!(access_allows(Access::Sandbox, &sb));
        assert!(!access_allows(Access::Sandbox, &rl));
        assert!(access_allows(Access::All, &rl));
    }

    #[test]
    fn seccomp_names() {
        assert!(seccomp_subset("base", "base"));
        assert!(seccomp_subset("multiarch", "devel-multiarch"));
        assert!(!seccomp_subset("multiarch", "devel"));
        assert!(!seccomp_subset("multiarch", "base"));
    }

    fn g(shares: u32, sockets: u32, devices: u32, features: u32) -> Grants {
        Grants {
            shares,
            sockets,
            devices,
            features,
        }
    }

    /// The I9 oracle itself: one extra bit in any single dimension is not a
    /// subset (so a property test built on it cannot pass vacuously).
    #[test]
    fn subset_of_fails_per_dimension() {
        let caller = g(SHARED_NETWORK, SOCKET_WAYLAND, DEVICE_DRI, FEATURE_MULTIARCH);
        assert!(caller.subset_of(&caller));
        assert!(Grants::default().subset_of(&caller));
        for extra in [
            g(SHARED_IPC, 0, 0, 0),
            g(0, SOCKET_X11, 0, 0),
            g(0, 0, DEVICE_KVM, 0),
            g(0, 0, 0, FEATURE_DEVEL),
        ] {
            let sub = g(
                caller.shares | extra.shares,
                caller.sockets | extra.sockets,
                caller.devices | extra.devices,
                caller.features | extra.features,
            );
            assert!(!sub.subset_of(&caller), "{:?}", extra);
            assert!(!narrower(&sub, &caller), "{:?}", extra);
            // the extra bit alone is not a subset either
            assert!(!extra.subset_of(&caller), "{:?}", extra);
        }
    }

    /// A named device is within a caller's `all`, never within another
    /// named device; `shm` is not part of `all` and follows the caller's.
    #[test]
    fn narrower_devices() {
        let dev = |d: u32| g(0, 0, d, 0);
        assert!(!narrower(&dev(DEVICE_KVM), &dev(DEVICE_DRI)));
        assert!(narrower(&dev(DEVICE_KVM), &dev(DEVICE_ALL)));
        assert!(narrower(
            &dev(DEVICE_DRI | DEVICE_INPUT | DEVICE_USB | DEVICE_KVM | DEVICE_ALL),
            &dev(DEVICE_ALL)
        ));
        assert!(!narrower(&dev(DEVICE_SHM), &dev(DEVICE_ALL)));
        assert!(narrower(&dev(DEVICE_SHM), &dev(DEVICE_ALL | DEVICE_SHM)));
        assert!(!narrower(&dev(DEVICE_ALL), &dev(DEVICE_DRI)));
        // `all` widens devices only, not the other dimensions
        assert!(!narrower(&g(SHARED_NETWORK, 0, 0, 0), &dev(DEVICE_ALL)));
        assert!(!narrower(&g(0, SOCKET_X11, 0, 0), &dev(DEVICE_ALL)));
        assert!(!narrower(&g(0, 0, 0, FEATURE_MULTIARCH), &dev(DEVICE_ALL)));
    }

    /// What is permitted is actually granted (each grant needs the request
    /// and the caller).
    #[test]
    fn permitted_grants_are_given() {
        let table: &[(&[&str], Grants, Grants)] = &[
            (
                &["--share=network"],
                g(SHARED_NETWORK, 0, 0, 0),
                g(SHARED_NETWORK, 0, 0, 0),
            ),
            (&["--unshare=network"], g(SHARED_NETWORK, 0, 0, 0), g(0, 0, 0, 0)),
            (
                &["--unshare=network", "--socket=wayland"],
                g(0, SOCKET_WAYLAND, 0, 0),
                g(0, SOCKET_WAYLAND, 0, 0),
            ),
            (
                &["--unshare=network", "--socket=fallback-x11"],
                g(0, SOCKET_X11, 0, 0),
                g(0, SOCKET_X11, 0, 0),
            ),
            (
                &["--unshare=network", "--socket=x11"],
                g(0, SOCKET_X11, 0, 0),
                g(0, SOCKET_X11, 0, 0),
            ),
            (
                &["--unshare=network", "--socket=pulseaudio"],
                g(0, SOCKET_PULSEAUDIO, 0, 0),
                g(0, SOCKET_PULSEAUDIO, 0, 0),
            ),
            (
                &["--unshare=network", "--socket=x11", "--share=ipc"],
                g(SHARED_IPC, SOCKET_X11, 0, 0),
                g(SHARED_IPC, SOCKET_X11, 0, 0),
            ),
            (
                &["--unshare=network", "--device=kvm"],
                g(0, 0, DEVICE_ALL, 0),
                g(0, 0, DEVICE_KVM, 0),
            ),
            (
                &["--unshare=network", "--device=dri", "--device=input", "--device=usb"],
                g(0, 0, DEVICE_DRI | DEVICE_INPUT | DEVICE_USB, 0),
                g(0, 0, DEVICE_DRI | DEVICE_INPUT | DEVICE_USB, 0),
            ),
            (
                &["--unshare=network", "--device=all", "--device=shm"],
                g(0, 0, DEVICE_ALL | DEVICE_SHM, 0),
                g(0, 0, DEVICE_ALL | DEVICE_SHM, 0),
            ),
            (
                &["--unshare=network", "--device=shm"],
                g(0, 0, DEVICE_ALL, 0),
                g(0, 0, 0, 0),
            ),
            (
                &["--unshare=network", "--device=kvm"],
                g(0, 0, DEVICE_DRI, 0),
                g(0, 0, 0, 0),
            ),
            (
                &["--unshare=network"],
                g(0, 0, 0, FEATURE_MULTIARCH | FEATURE_DEVEL),
                g(0, 0, 0, FEATURE_MULTIARCH),
            ),
            (
                &[
                    "--share=network",
                    "--socket=wayland",
                    "--socket=x11",
                    "--socket=pulseaudio",
                    "--device=dri",
                ],
                g(
                    SHARED_NETWORK,
                    SOCKET_WAYLAND | SOCKET_X11 | SOCKET_PULSEAUDIO,
                    DEVICE_DRI,
                    0,
                ),
                g(
                    SHARED_NETWORK,
                    SOCKET_WAYLAND | SOCKET_X11 | SOCKET_PULSEAUDIO,
                    DEVICE_DRI,
                    0,
                ),
            ),
        ];
        for (extra, caller, want) in table {
            assert_eq!(
                sandbox_grants(&req(extra), caller),
                *want,
                "{:?} from {:?}",
                extra,
                caller
            );
        }
    }
}
