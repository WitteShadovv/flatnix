// SPDX-License-Identifier: GPL-3.0-or-later
//
//! Runtime permission overrides (docs/roadmap-v2.md section 5). PROTOTYPE.
//!
//! Flatpak reads, at every `flatpak run`, up to four override keyfiles and
//! merges them over the app's metadata, in this order (flatpak-dir.c
//! flatpak_deploy_get_overrides()):
//!
//! ```text
//! system global  <system>/overrides/global
//! system app     <system>/overrides/<appid>
//! user global    ~/.local/share/flatpak/overrides/global
//! user app       ~/.local/share/flatpak/overrides/<appid>
//! ```
//!
//! each a keyfile with the same `[Context]` / `[Session Bus Policy]` /
//! `[System Bus Policy]` / `[Environment]` / `[USB Devices]` groups as the app's
//! `metadata` (flatpak_context_load_metadata). flatnix reads the same layout
//! from /etc/flatnix/overrides (admin) and ~/.local/share/flatnix/overrides
//! (user; the home directory of the user database, whatever `$HOME` and
//! `$XDG_DATA_HOME` say, so that every launch masks the same directory) and
//! merges it over the profile's already-merged permissions.

use crate::context::Context;
use crate::keyfile::{is_glib_key_name, is_glib_space, KeyFile};
use crate::util;

/// Files larger than this are refused (Flatpak has no limit; a 64 KiB cap
/// keeps a hostile same-uid writer from making launches slow).
const MAX_OVERRIDE_SIZE: u64 = 64 * 1024;

/// The override directories in application order (lowest priority first):
/// the admin's, then the user's (`None`: none).
pub fn default_dirs(user: Option<&str>) -> Vec<String> {
    std::iter::once("/etc/flatnix/overrides".to_string())
        .chain(user.map(str::to_string))
        .collect()
}

/// Read one override file. `Ok(None)` when it does not exist.
/// Refused: symlinks, non-regular files, files owned by neither root nor
/// `uid`, group/world-writable files, oversize files.
fn read_file(path: &str, uid: u32) -> Result<Option<String>, String> {
    let st = match util::lstat(path) {
        None => return Ok(None),
        Some(st) => st,
    };
    check_file(path, &st, uid)?;
    // O_NOFOLLOW and O_NONBLOCK keep a link or a FIFO swapped in after the
    // lstat from being followed or blocking; the fstat checks what was
    // opened.
    let fd = util::open_fd(
        path,
        libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK,
        0,
    )
    .map_err(|e| format!("{}: {}", path, e))?;
    use std::os::fd::AsRawFd;
    let st = util::fstat(fd.as_raw_fd()).ok_or_else(|| format!("{}: fstat failed", path))?;
    check_file(path, &st, uid)?;
    let mut s = String::new();
    use std::io::Read;
    std::fs::File::from(fd)
        .read_to_string(&mut s)
        .map_err(|e| format!("{}: {}", path, e))?;
    Ok(Some(s))
}

/// What [`read_file`] accepts: a regular file of `uid` or root, not
/// writable by group or others, at most [`MAX_OVERRIDE_SIZE`] bytes.
fn check_file(path: &str, st: &libc::stat, uid: u32) -> Result<(), String> {
    if !util::is_type(st, libc::S_IFREG) {
        return Err(format!("{}: not a regular file", path));
    }
    check_owner(path, st, uid)?;
    if st.st_size as u64 > MAX_OVERRIDE_SIZE {
        return Err(format!("{}: larger than {} bytes", path, MAX_OVERRIDE_SIZE));
    }
    Ok(())
}

/// Owned by `uid` or root and not writable by group or others.
fn check_owner(path: &str, st: &libc::stat, uid: u32) -> Result<(), String> {
    if st.st_uid != uid && st.st_uid != 0 {
        return Err(format!("{}: owned by uid {}", path, st.st_uid));
    }
    if st.st_mode & 0o022 != 0 {
        return Err(format!("{}: writable by group or others", path));
    }
    Ok(())
}

/// The override directory `dir` must pass the same owner checks as its
/// files: a directory someone else can write lets them replace a file in
/// it. Missing is fine (nothing to read).
fn check_dir(dir: &str, uid: u32) -> Result<(), String> {
    let Ok(st) = std::fs::metadata(dir) else {
        return Ok(());
    };
    use std::os::unix::fs::MetadataExt;
    if !st.is_dir() {
        return Err(format!("{}: not a directory", dir));
    }
    // SAFETY: a zeroed stat is valid; only the fields read below are set.
    let mut s: libc::stat = unsafe { std::mem::zeroed() };
    s.st_uid = st.uid();
    s.st_mode = st.mode();
    check_owner(dir, &s, uid)
}

/// Check `data` the way `g_key_file_load_from_data` does before Flatpak
/// merges an override file (flatpak_load_override_keyfile): every line is a
/// comment, a blank line, a group header or a `key=value` pair inside a
/// group. A file that GLib rejects makes `flatpak run` fail, so flatnix
/// fails too instead of applying the part of it that its lenient
/// [`KeyFile::parse`] would understand.
pub fn check_keyfile_syntax(data: &str) -> Result<(), String> {
    // GLib checks `Encoding` only in the first group of the file
    // (`key_file->start_group`), also when that group is opened again.
    let mut first_group: Option<&str> = None;
    let mut group: Option<&str> = None;
    let mut lines: Vec<&str> = data.split('\n').collect();
    if data.ends_with('\n') {
        lines.pop();
    }
    // a `\r` is dropped only before a `\n` (not at the end of a file
    // without a final newline)
    let terminated = lines.len() - usize::from(!data.ends_with('\n'));
    for (n, raw) in lines.iter().enumerate() {
        let line = if n < terminated {
            raw.strip_suffix('\r').unwrap_or(raw)
        } else {
            raw
        };
        let l = line.trim_start_matches(is_glib_space);
        let bad = |what: &str| Err(format!("line {}: {}: {:?}", n + 1, what, line));
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        if let Some(rest) = l.strip_prefix('[') {
            let Some(end) = rest.find(']') else {
                return bad("not a key-value pair, group or comment");
            };
            if !rest[end + 1..].chars().all(|c| c == ' ' || c == '\t') {
                return bad("not a key-value pair, group or comment");
            }
            let g = &rest[..end];
            if g.is_empty() || g.chars().any(|c| c == '[' || c.is_ascii_control()) {
                return bad("invalid group name");
            }
            first_group.get_or_insert(g);
            group = Some(g);
            continue;
        }
        let Some(eq) = l.find('=').filter(|e| *e > 0) else {
            return bad("not a key-value pair, group or comment");
        };
        if group.is_none() {
            return bad("key file does not start with a group");
        }
        let key = l[..eq].trim_end_matches(is_glib_space);
        if !is_glib_key_name(key) {
            return bad("invalid key name");
        }
        let value = l[eq + 1..].trim_start_matches(is_glib_space);
        if key == "Encoding" && group == first_group && !value.eq_ignore_ascii_case("UTF-8") {
            return bad("unsupported encoding");
        }
    }
    Ok(())
}

/// Parse one override file and merge it into a fresh layer, failing like
/// Flatpak (a GLib parse error or a `flatpak_context_load_metadata` error
/// aborts the launch). Filesystem entries Flatpak would skip as unknown are
/// skipped here too and reported in `dropped`.
pub fn load_layer(path: &str, data: &str, dropped: &mut Vec<String>) -> Result<Context, String> {
    check_keyfile_syntax(data).map_err(|e| format!("{}: {}", path, e))?;
    let mut o = Context::new();
    o.load_metadata(&KeyFile::parse(data), dropped)
        .map_err(|e| format!("{}: {}", path, e))?;
    Ok(o)
}

/// Merge `global` then `<app_id>` from every dir in `dirs` over `ctx`.
/// Returns the list of files that contributed. A bad file is an error: the
/// launch fails closed rather than silently ignoring a restriction the user
/// asked for.
pub fn apply(ctx: &mut Context, app_id: &str, dirs: &[String], uid: u32) -> Result<Vec<String>, String> {
    if !crate::context::is_valid_app_id(app_id) {
        return Err(format!("invalid app id {:?}", app_id));
    }
    let mut used = Vec::new();
    for d in dirs {
        check_dir(d, uid)?;
        for name in ["global", app_id] {
            let path = format!("{}/{}", d, name);
            if let Some(data) = read_file(&path, uid)? {
                let mut dropped = Vec::new();
                let o = load_layer(&path, &data, &mut dropped)?;
                for x in dropped {
                    crate::debug(&format!("override {}: dropped {}", path, x));
                }
                ctx.merge(&o);
                used.push(path);
            }
        }
    }
    Ok(used)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    /// A temporary directory, removed when dropped.
    struct Tmp(String);

    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    impl std::ops::Deref for Tmp {
        type Target = String;
        fn deref(&self) -> &String {
            &self.0
        }
    }

    fn tmp(name: &str) -> Tmp {
        let d = std::env::temp_dir().join(format!("flatnix-ovr-{}-{}", name, std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        Tmp(d.to_str().unwrap().to_string())
    }

    fn put(dir: &str, name: &str, body: &str, mode: u32) {
        let p = format!("{}/{}", dir, name);
        let _ = fs::remove_file(&p); // it may be read-only
        fs::write(&p, body).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(mode)).unwrap();
    }

    fn uid() -> u32 {
        unsafe { libc::getuid() }
    }

    #[test]
    fn merge_order_and_negation() {
        let sys = tmp("sys");
        let usr = tmp("usr");
        put(&sys, "global", "[Context]\nsockets=ssh-auth;\n", 0o644);
        put(
            &usr,
            "org.example.App",
            "[Context]\nsockets=!ssh-auth;x11;\nfilesystems=~/Docs:ro;\n",
            0o644,
        );
        let mut c = Context::new();
        let used = apply(&mut c, "org.example.App", &[sys.clone(), usr.clone()], uid()).unwrap();
        assert_eq!(used.len(), 2);
        // user app override negates the admin's ssh-auth and adds x11
        assert!(!c.sockets.allows_unconditionally("ssh-auth"));
        assert!(c.sockets.allows_unconditionally("x11"));
        assert!(c.filesystem_mode("~/Docs").is_some());
    }

    /// Flatpak never reads `[Accessibility Bus Policy]` from an override
    /// file. A runtime override must not grant more there.
    #[test]
    fn accessibility_bus_names_are_not_granted() {
        let d = tmp("a11y");
        put(
            &d,
            "org.example.App",
            "[Accessibility Bus Policy]\norg.a11y.atspi.Registry=talk\n\
             [Session Bus Policy]\norg.example.Bus=talk\n",
            0o644,
        );
        let mut c = Context::new();
        apply(&mut c, "org.example.App", std::slice::from_ref(&*d), uid()).unwrap();
        assert!(c.a11y_bus.is_empty(), "{:?}", c.a11y_bus);
        assert!(c.session_bus.contains_key("org.example.Bus"));
    }

    #[test]
    fn missing_dirs_are_fine() {
        let mut c = Context::new();
        let used = apply(&mut c, "org.example.App", &["/nonexistent/x".to_string()], uid()).unwrap();
        assert!(used.is_empty());
    }

    #[test]
    fn refuses_symlink_and_group_writable() {
        let d = tmp("bad");
        put(&d, "target", "[Context]\nsockets=x11;\n", 0o644);
        std::os::unix::fs::symlink(format!("{}/target", *d), format!("{}/org.example.A", *d)).unwrap();
        let mut c = Context::new();
        assert!(apply(&mut c, "org.example.A", std::slice::from_ref(&*d), uid()).is_err());
        put(&d, "org.example.B", "[Context]\nsockets=x11;\n", 0o664);
        assert!(apply(&mut c, "org.example.B", std::slice::from_ref(&*d), uid()).is_err());
    }

    #[test]
    fn keyfile_syntax_like_glib() {
        for ok in [
            "",
            "\n\n# only comments\n",
            "[Context]\nshared=network;\n",
            "[Context]  \t\r\n  shared = network;\r\n",
            "[Policy a.b]\nk=v\n[Context]\nfilesystems=\n",
            "[Desktop Entry]\nName[de_DE.UTF-8@euro]=x\nKey With Spaces=1\n",
            "[Context]\nEncoding=utf-8\n",
            "[Context]\nno-final-newline=1",
            // only the first group's Encoding is checked
            "[Context]\n[Other]\nEncoding=latin1\n",
        ] {
            assert!(
                check_keyfile_syntax(ok).is_ok(),
                "{:?}: {:?}",
                ok,
                check_keyfile_syntax(ok)
            );
        }
        for (bad, why) in [
            ("shared=network;\n", "does not start with a group"),
            ("[Context]\njunk\n", "not a key-value pair"),
            ("[Context]\n=value\n", "not a key-value pair"),
            ("[Context\nk=v\n", "not a key-value pair"),
            ("[Context]x\nk=v\n", "not a key-value pair"),
            ("[]\n", "invalid group name"),
            ("[a[b]\n", "invalid group name"),
            ("[a\x01]\n", "invalid group name"),
            ("[Context]\n k ey [x y]=1\n", "invalid key name"),
            ("[Context]\nk]=1\n", "invalid key name"),
            ("[Context]\nk[a]b=1\n", "invalid key name"),
            // a combining mark in a locale: GLib refuses it (found by the
            // fuzz target overrides_glib; Rust's is_alphanumeric took it)
            ("[Context]\nk[\u{1924}]=1\n", "invalid key name"),
            ("[Context]\nEncoding=latin1\n", "unsupported encoding"),
            ("[A]\n[B]\n[A]\nEncoding=latin1\n", "unsupported encoding"),
            // \r only before \n: a last line without one keeps it (found by
            // the fuzz target overrides_glib)
            ("[Context]\n[A] \r", "not a key-value pair"),
        ] {
            let e = check_keyfile_syntax(bad).unwrap_err();
            assert!(e.contains(why), "{:?}: {}", bad, e);
        }
        // the line number is reported
        assert!(check_keyfile_syntax("[A]\nk=v\n\nbroken\n")
            .unwrap_err()
            .starts_with("line 4:"));
    }

    #[test]
    fn malformed_override_fails_closed() {
        let d = tmp("malformed");
        put(&d, "global", "[Context]\nshared=!network;\nnot a key\n", 0o644);
        let mut c = Context::new();
        let e = apply(&mut c, "org.example.App", std::slice::from_ref(&*d), uid()).unwrap_err();
        assert!(e.contains("global: line 3"), "{}", e);
        put(&d, "global", "[Session Bus Policy]\nnot a name=talk\n", 0o644);
        assert!(apply(&mut c, "org.example.App", std::slice::from_ref(&*d), uid()).is_err());
    }

    /// What `read_file` refuses, with its message; the limits exactly.
    #[test]
    fn read_file_trust_checks() {
        let d = tmp("trust");
        let p = format!("{}/org.example.App", *d);
        put(&d, "org.example.App", "[Context]\n", 0o644);
        assert_eq!(read_file(&p, uid()).unwrap().as_deref(), Some("[Context]\n"));
        // another user's file (root's would be fine)
        let other = uid().wrapping_add(1);
        if uid() != 0 {
            assert_eq!(
                read_file(&p, other).unwrap_err(),
                format!("{}: owned by uid {}", p, uid())
            );
        }
        // writable by others
        for mode in [0o602, 0o620, 0o666] {
            put(&d, "org.example.App", "[Context]\n", mode);
            assert_eq!(
                read_file(&p, uid()).unwrap_err(),
                format!("{}: writable by group or others", p),
                "{:o}",
                mode
            );
        }
        for mode in [0o600, 0o400, 0o644, 0o755] {
            put(&d, "org.example.App", "[Context]\n", mode);
            assert!(read_file(&p, uid()).is_ok(), "{:o}", mode);
        }
        // the size limit
        let max = MAX_OVERRIDE_SIZE as usize;
        put(&d, "org.example.App", &"#".repeat(max), 0o644);
        assert_eq!(read_file(&p, uid()).unwrap().map(|s| s.len()), Some(max));
        put(&d, "org.example.App", &"#".repeat(max + 1), 0o644);
        assert_eq!(
            read_file(&p, uid()).unwrap_err(),
            format!("{}: larger than {} bytes", p, MAX_OVERRIDE_SIZE)
        );
        // not a regular file: a directory, a FIFO
        fs::remove_file(&p).unwrap();
        fs::create_dir(&p).unwrap();
        assert_eq!(read_file(&p, uid()).unwrap_err(), format!("{}: not a regular file", p));
        let mut c = Context::new();
        assert_eq!(
            apply(&mut c, "org.example.App", std::slice::from_ref(&*d), uid()).unwrap_err(),
            format!("{}: not a regular file", p)
        );
        fs::remove_dir(&p).unwrap();
        let cp = util::cstr(&p).unwrap();
        // SAFETY: a valid C string.
        assert_eq!(unsafe { libc::mkfifo(cp.as_ptr(), 0o600) }, 0);
        assert_eq!(read_file(&p, uid()).unwrap_err(), format!("{}: not a regular file", p));
        // missing: nothing to read
        fs::remove_file(&p).unwrap();
        assert_eq!(read_file(&p, uid()), Ok(None));
    }

    #[test]
    fn non_graphical_path_fails_the_override() {
        // Flatpak fails `flatpak run` on such an override file; so does flatnix
        for c in ['\u{202e}', '\u{200b}', '\u{a0}', '\u{3000}', '\u{feff}'] {
            for key in ["filesystems", "persistent"] {
                let d = tmp("nongraph");
                put(&d, "global", &format!("[Context]\n{}=a{}b;\n", key, c), 0o644);
                let mut ctx = Context::new();
                let e = apply(&mut ctx, "org.example.App", std::slice::from_ref(&d), uid()).unwrap_err();
                assert!(e.contains("Non-graphical character"), "{:?} {}: {}", c, key, e);
            }
        }
    }

    /// The directory gets the owner checks of the files in it (someone
    /// who can write it can replace a file there).
    #[test]
    fn refuses_a_directory_others_can_write() {
        let d = tmp("dirtrust");
        put(&d, "org.example.App", "[Context]\n", 0o644);
        let mut c = Context::new();
        for mode in [0o775, 0o757, 0o777] {
            fs::set_permissions(&*d, fs::Permissions::from_mode(mode)).unwrap();
            assert_eq!(
                apply(&mut c, "org.example.App", std::slice::from_ref(&*d), uid()).unwrap_err(),
                format!("{}: writable by group or others", *d),
                "{:o}",
                mode
            );
        }
        fs::set_permissions(&*d, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(apply(&mut c, "org.example.App", std::slice::from_ref(&*d), uid()).is_ok());
        if uid() != 0 {
            assert_eq!(
                apply(
                    &mut c,
                    "org.example.App",
                    std::slice::from_ref(&*d),
                    uid().wrapping_add(1)
                )
                .unwrap_err(),
                format!("{}: owned by uid {}", *d, uid())
            );
        }
        let f = format!("{}/file", *d);
        fs::write(&f, "").unwrap();
        assert_eq!(
            apply(&mut c, "org.example.App", std::slice::from_ref(&f), uid()).unwrap_err(),
            format!("{}: not a directory", f)
        );
    }

    #[test]
    fn rejects_path_traversal_app_id() {
        let mut c = Context::new();
        assert!(apply(&mut c, "../../etc/passwd", &["/etc".to_string()], uid()).is_err());
    }
}
