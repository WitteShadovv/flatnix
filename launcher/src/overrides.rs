// SPDX-License-Identifier: LGPL-2.1-or-later
//
// Runtime permission overrides (docs/roadmap-v2.md section 5). PROTOTYPE.
//
// Flatpak reads, at every `flatpak run`, up to four override keyfiles and
// merges them over the app's metadata, in this order (flatpak-dir.c
// flatpak_deploy_get_overrides()):
//
//   system global  <system>/overrides/global
//   system app     <system>/overrides/<appid>
//   user global    ~/.local/share/flatpak/overrides/global
//   user app       ~/.local/share/flatpak/overrides/<appid>
//
// each a keyfile with the same [Context] / [Session Bus Policy] /
// [System Bus Policy] / [Environment] / [USB Devices] groups as the app's
// `metadata` (flatpak_context_load_metadata). flatnix reads the same layout
// from /etc/flatnix/overrides (admin) and $XDG_DATA_HOME/flatnix/overrides
// (user) and merges it over the profile's already-merged permissions.

use crate::context::Context;
use crate::keyfile::KeyFile;
use crate::util;

/// Files larger than this are refused (Flatpak has no limit; a 64 KiB cap
/// keeps a hostile same-uid writer from making launches slow).
const MAX_OVERRIDE_SIZE: u64 = 64 * 1024;

/// The override directories in application order (lowest priority first).
pub fn default_dirs(data_home: &str) -> Vec<String> {
    vec![
        "/etc/flatnix/overrides".to_string(),
        format!("{}/flatnix/overrides", data_home),
    ]
}

/// Read one override file. `Ok(None)` when it does not exist.
/// Refused: symlinks, non-regular files, files owned by neither root nor
/// `uid`, group/world-writable files, oversize files.
fn read_file(path: &str, uid: u32) -> Result<Option<String>, String> {
    let st = match util::lstat(path) {
        None => return Ok(None),
        Some(st) => st,
    };
    if !util::is_type(&st, libc::S_IFREG) {
        return Err(format!("{}: not a regular file", path));
    }
    if st.st_uid != uid && st.st_uid != 0 {
        return Err(format!("{}: owned by uid {}", path, st.st_uid));
    }
    if st.st_mode & 0o022 != 0 {
        return Err(format!("{}: writable by group or others", path));
    }
    if st.st_size as u64 > MAX_OVERRIDE_SIZE {
        return Err(format!("{}: larger than {} bytes", path, MAX_OVERRIDE_SIZE));
    }
    // O_NOFOLLOW closes the lstat/open race.
    let fd = util::open_fd(path, libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NOFOLLOW, 0)
        .map_err(|e| format!("{}: {}", path, e))?;
    let mut s = String::new();
    use std::io::Read;
    std::fs::File::from(fd)
        .read_to_string(&mut s)
        .map_err(|e| format!("{}: {}", path, e))?;
    Ok(Some(s))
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
        for name in ["global", app_id] {
            let path = format!("{}/{}", d, name);
            if let Some(data) = read_file(&path, uid)? {
                let kf = KeyFile::parse(&data);
                let mut o = Context::new();
                let mut dropped = Vec::new();
                o.load_metadata(&kf, &mut dropped)
                    .map_err(|e| format!("{}: {}", path, e))?;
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

    fn tmp(name: &str) -> String {
        let d = std::env::temp_dir().join(format!("flatnix-ovr-{}-{}", name, std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d.to_str().unwrap().to_string()
    }

    fn put(dir: &str, name: &str, body: &str, mode: u32) {
        let p = format!("{}/{}", dir, name);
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
        std::os::unix::fs::symlink(format!("{}/target", d), format!("{}/org.example.A", d)).unwrap();
        let mut c = Context::new();
        assert!(apply(&mut c, "org.example.A", std::slice::from_ref(&d), uid()).is_err());
        put(&d, "org.example.B", "[Context]\nsockets=x11;\n", 0o664);
        assert!(apply(&mut c, "org.example.B", std::slice::from_ref(&d), uid()).is_err());
    }

    #[test]
    fn rejects_path_traversal_app_id() {
        let mut c = Context::new();
        assert!(apply(&mut c, "../../etc/passwd", &["/etc".to_string()], uid()).is_err());
    }
}
