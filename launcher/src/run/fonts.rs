// SPDX-License-Identifier: GPL-3.0-or-later
//
//! [+] Host font directories beyond the user's own (architecture.md 6.3 K,
//! security-tradeoffs.md 6.10): the system fonts of a non-NixOS host, which
//! Flatpak mounts at /run/host/fonts, and the `share/fonts` directories of
//! the user's Nix profiles, where Home Manager installs fonts.
//!
//! Everything here is mounted read-only. System font directories are root's;
//! a profile's font directory counts only when the profile and its
//! `share/fonts` resolve into the immutable store, so a user-writable link
//! (`~/.nix-profile`) can choose a store path's font directory and nothing
//! else. A profile's font directory is mounted at
//! `/run/host/profile-fonts/<n>`, never at its store path, so the profile's
//! contents stay out of the sandbox's /nix/store (its name still shows in
//! /proc/self/mountinfo, as the system profile's does for icons); the font
//! packages its links point at are bound at their store paths, `share/fonts`
//! only (`HostClosures::farm_dirs_of`).

/// One host font directory: bound read-only from `src` (a real path) at
/// `dest` in the sandbox, and listed in font-dirs.xml as
/// `<remap-dir as-path="as_path">dest</remap-dir>`, so that fontconfig uses
/// the host's cache entries for the path the host knows it by.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FontDir {
    pub src: String,
    pub dest: String,
    pub as_path: String,
    /// A profile's font farm (in the store): the `share/fonts` directories
    /// of the packages its links point at are bound too.
    pub farm: bool,
}

/// Where the `n`th profile font directory is mounted.
pub fn profile_fonts_dest(n: usize) -> String {
    format!("/run/host/profile-fonts/{}", n)
}

/// Flatpak's system font directories (`add_font_path_args`): host path and
/// where the sandbox sees it.
pub const SYSTEM_FONT_DIRS: [(&str, &str); 2] = [
    ("/usr/share/fonts", "/run/host/fonts"),
    ("/usr/local/share/fonts", "/run/host/local-fonts"),
];

/// Flatpak's host font caches, in its order: the first that is a directory
/// is mounted read-only at /run/host/fonts-cache.
pub const SYSTEM_FONT_CACHES: [&str; 2] = ["/var/cache/fontconfig", "/usr/lib/fontconfig/cache"];

/// The system font directories that exist on the host (non-NixOS hosts;
/// NixOS has none of them).
pub fn system_font_dirs(realpath: impl Fn(&str) -> Option<String>, is_dir: impl Fn(&str) -> bool) -> Vec<FontDir> {
    SYSTEM_FONT_DIRS
        .iter()
        .filter_map(|(p, dest)| {
            let r = realpath(p).filter(|r| is_dir(r))?;
            Some(FontDir {
                src: r,
                dest: dest.to_string(),
                as_path: p.to_string(),
                farm: false,
            })
        })
        .collect()
}

/// The first system font cache directory, real path.
pub fn system_font_cache(realpath: impl Fn(&str) -> Option<String>, is_dir: impl Fn(&str) -> bool) -> Option<String> {
    SYSTEM_FONT_CACHES
        .iter()
        .find_map(|p| realpath(p).filter(|r| is_dir(r)))
}

/// The user's Nix profiles whose fonts Home Manager's `fonts.fontconfig`
/// lists (`<profile>/share/fonts`): the per-user profile
/// (`home-manager.useUserPackages`), `~/.nix-profile` and the XDG profile
/// (`nix.settings.use-xdg-base-directories`).
pub fn profile_candidates(user: &str, home: &str, state_home: &str) -> Vec<String> {
    vec![
        format!("/etc/profiles/per-user/{}", user),
        format!("{}/.nix-profile", home),
        format!("{}/nix/profile", state_home),
    ]
}

/// The `share/fonts` directories of `profiles` that resolve into the store
/// (each real path once), at `/run/host/profile-fonts/<n>`.
pub fn profile_font_dirs(
    profiles: &[String],
    realpath: impl Fn(&str) -> Option<String>,
    is_dir: impl Fn(&str) -> bool,
) -> Vec<FontDir> {
    let mut v: Vec<FontDir> = Vec::new();
    for p in profiles {
        let Some(r) = realpath(p) else { continue };
        if crate::util::store_root(&r).is_none() {
            crate::debug(&format!(
                "{} does not resolve into the store; its fonts are not used",
                p
            ));
            continue;
        }
        let Some(f) = realpath(&format!("{}/share/fonts", r)) else {
            continue;
        };
        if crate::util::store_root(&f).is_none() || !is_dir(&f) {
            continue;
        }
        if v.iter().any(|d| d.src == f) {
            continue;
        }
        v.push(FontDir {
            src: f,
            dest: profile_fonts_dest(v.len()),
            as_path: format!("{}/share/fonts", p),
            farm: true,
        });
    }
    v
}

/// What the launch mounts of the host's fonts beyond the user's font
/// directories.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HostFonts {
    /// System directories, then the profiles'.
    pub dirs: Vec<FontDir>,
    /// The system font cache (real path), mounted at /run/host/fonts-cache.
    pub cache: Option<String>,
    /// Links in wrapper packages that the profiles' font farms lead
    /// through, `(link, target)`, recreated with `--symlink` (step A).
    pub links: Vec<(String, String)>,
}

impl HostFonts {
    /// Those of the running host: `state_home` is `$XDG_STATE_HOME` (or
    /// its default).
    pub fn of_host(user: &str, home: &str, state_home: &str) -> Self {
        let rp = crate::util::realpath;
        let is_dir = crate::util::is_dir;
        let mut dirs = system_font_dirs(rp, is_dir);
        dirs.extend(profile_font_dirs(
            &profile_candidates(user, home, state_home),
            rp,
            is_dir,
        ));
        HostFonts {
            dirs,
            cache: system_font_cache(rp, is_dir),
            links: Vec::new(),
        }
    }

    /// The font farms whose packages are bound (step A).
    pub fn farms(&self) -> impl Iterator<Item = &FontDir> {
        self.dirs.iter().filter(|d| d.farm)
    }

    /// Their `<remap-dir>` lines for font-dirs.xml.
    pub fn remap_dirs(&self) -> String {
        self.dirs.iter().map(|d| remap_dir(&d.as_path, &d.dest)).collect()
    }
}

/// Text for an XML attribute or element.
pub fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// One `<remap-dir>` line of font-dirs.xml.
pub fn remap_dir(as_path: &str, dest: &str) -> String {
    format!(
        "\t<remap-dir as-path=\"{}\">{}</remap-dir>\n",
        xml_escape(as_path),
        xml_escape(dest)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    const H: &str = "0123456789abcdfghijklmnpqrsvwxyz"; // pragma: allowlist secret

    fn fake(map: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let m: BTreeMap<String, String> = map.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
        move |p: &str| m.get(p).cloned()
    }

    /// Ubuntu or Fedora: /usr/share/fonts and /usr/local/share/fonts at
    /// Flatpak's paths; a missing one is skipped.
    #[test]
    fn system_fonts_at_flatpak_paths() {
        let rp = fake(&[
            ("/usr/share/fonts", "/usr/share/fonts"),
            ("/var/cache/fontconfig", "/var/cache/fontconfig"),
        ]);
        let v = system_font_dirs(&rp, |_| true);
        assert_eq!(
            v,
            vec![FontDir {
                src: "/usr/share/fonts".into(),
                dest: "/run/host/fonts".into(),
                as_path: "/usr/share/fonts".into(),
                farm: false,
            }]
        );
        assert_eq!(
            system_font_cache(&rp, |_| true).as_deref(),
            Some("/var/cache/fontconfig")
        );
        // NixOS: neither exists
        assert!(system_font_dirs(fake(&[]), |_| true).is_empty());
        assert_eq!(system_font_cache(fake(&[]), |_| true), None);
        // not a directory
        assert!(system_font_dirs(&rp, |_| false).is_empty());
    }

    /// Home Manager's fonts (`~/.nix-profile/share/fonts`, the per-user
    /// profile): the store directory behind each, at
    /// `/run/host/profile-fonts/<n>`, known to fontconfig by the profile path.
    #[test]
    fn profile_fonts_from_the_store_only() {
        let hm = format!("/nix/store/{}-home-manager-path", H);
        let user = format!("/nix/store/{}-user-environment", H[..31].to_string() + "0");
        let rp = fake(&[
            ("/home/u/.nix-profile", &hm),
            (&format!("{}/share/fonts", hm), &format!("{}/share/fonts", hm)),
            // a profile link that leaves the store is ignored
            ("/home/u/.local/state/nix/profile", "/home/u/evil"),
            ("/home/u/evil/share/fonts", "/home/u/evil/share/fonts"),
            // per-user profile whose share/fonts is one package's
            ("/etc/profiles/per-user/u", &user),
            (
                &format!("{}/share/fonts", user),
                &format!("/nix/store/{}-dejavu-fonts/share/fonts", H),
            ),
        ]);
        let c = profile_candidates("u", "/home/u", "/home/u/.local/state");
        let v = profile_font_dirs(&c, &rp, |_| true);
        assert_eq!(
            v,
            vec![
                FontDir {
                    src: format!("/nix/store/{}-dejavu-fonts/share/fonts", H),
                    dest: "/run/host/profile-fonts/0".into(),
                    as_path: "/etc/profiles/per-user/u/share/fonts".into(),
                    farm: true,
                },
                FontDir {
                    src: format!("{}/share/fonts", hm),
                    dest: "/run/host/profile-fonts/1".into(),
                    as_path: "/home/u/.nix-profile/share/fonts".into(),
                    farm: true,
                },
            ]
        );
        // the same store directory through two profiles: once
        let rp2 = fake(&[
            ("/home/u/.nix-profile", &hm),
            ("/home/u/.local/state/nix/profile", &hm),
            (&format!("{}/share/fonts", hm), &format!("{}/share/fonts", hm)),
        ]);
        assert_eq!(profile_font_dirs(&c, &rp2, |_| true).len(), 1);
        // a profile in the store whose share/fonts leads out of it
        let rp3 = fake(&[
            ("/home/u/.nix-profile", &hm),
            (&format!("{}/share/fonts", hm), "/home/u/fonts"),
        ]);
        assert!(profile_font_dirs(&c, &rp3, |_| true).is_empty());
    }

    /// font-dirs.xml names every host font directory by its host path.
    #[test]
    fn remap_dirs_of_host_fonts() {
        let hm = format!("/nix/store/{}-home-manager-path/share/fonts", H);
        let f = HostFonts {
            dirs: vec![
                FontDir {
                    src: "/usr/share/fonts".into(),
                    dest: "/run/host/fonts".into(),
                    as_path: "/usr/share/fonts".into(),
                    farm: false,
                },
                FontDir {
                    src: hm.clone(),
                    dest: "/run/host/profile-fonts/0".into(),
                    as_path: "/home/u/.nix-profile/share/fonts".into(),
                    farm: true,
                },
            ],
            cache: None,
            links: Vec::new(),
        };
        assert_eq!(
            f.remap_dirs(),
            "\t<remap-dir as-path=\"/usr/share/fonts\">/run/host/fonts</remap-dir>\n\
             \t<remap-dir as-path=\"/home/u/.nix-profile/share/fonts\">/run/host/profile-fonts/0</remap-dir>\n"
        );
        assert_eq!(f.farms().map(|d| d.src.clone()).collect::<Vec<_>>(), vec![hm]);
    }

    #[test]
    fn remap_dir_is_escaped() {
        assert_eq!(
            remap_dir("/home/a&b/<x>\"", "/run/host/fonts"),
            "\t<remap-dir as-path=\"/home/a&amp;b/&lt;x&gt;&quot;\">/run/host/fonts</remap-dir>\n"
        );
    }
}
