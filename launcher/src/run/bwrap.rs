// SPDX-License-Identifier: GPL-3.0-or-later
//
// Derived from Flatpak (https://github.com/flatpak/flatpak), which is
// LGPL-2.1-or-later; distributed here under GPL-3.0-or-later as permitted
// by section 3 of the LGPL-2.1. Flatpak's copyright notices are retained.
//
//! bwrap argument builder, a port of the parts of Flatpak's
//! common/flatpak-bwrap.c the launcher needs (args, fds, envp, runtime dir
//! members, sync fd, bundling into a sealed memfd).
//   Copyright © 2014-2019 Red Hat, Inc

use std::collections::BTreeMap;
use std::ops::Range;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd, RawFd};

use crate::util::{self, Error, Result};

/// bwrap's own limit (MAX_ARGS in bubblewrap.c): its command line without
/// its name, the app's arguments included, plus what `--args` names.
pub const MAX_ARGS: usize = 9000;

pub enum FdSource {
    /// Content for a sealed memfd (`flatpak_bwrap_add_args_data`).
    Data(Vec<u8>),
    /// An already open fd (bind-fd dirs, seccomp filter, info files, ...).
    Owned(OwnedFd),
    /// Dry run: nothing is opened.
    Dry,
}

struct FdSlot {
    role: String,
    src: FdSource,
    /// The host path that it is, when it is the source of a mount
    /// (`add_host_fd`).
    path: Option<String>,
}

impl FdSlot {
    fn raw(&self) -> Option<RawFd> {
        match &self.src {
            FdSource::Owned(f) => Some(f.as_raw_fd()),
            _ => None,
        }
    }
}

/// [+] A mount in the arguments so far (`Bwrap::mounts`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mount {
    /// The host path that it shows. `None`: nothing of the host.
    pub src: Option<String>,
    pub dest: String,
    pub writable: bool,
    /// The index of the argument after it.
    pub end: usize,
}

enum Arg {
    S(String),
    Fd(FdSlot),
    /// The path of a file that only the launcher has open
    /// (`add_opened_path`).
    Opened(String, OwnedFd),
}

pub struct Bwrap {
    pub dry: bool,
    args: Vec<Arg>,
    /// `bwrap->envp`; converted to sorted `--setenv` at the end.
    pub env: BTreeMap<String, String>,
    pub runtime_dir_members: Vec<String>,
    sync_write: Option<OwnedFd>,
    sync_added: bool,
}

/// The source of a `MountArg`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MountSrc<'a> {
    Path(&'a str),
    Fd(RawFd),
    /// Content that bwrap writes to a file.
    Data,
    /// Where a link leads.
    Link(&'a str),
    /// No mount either: a directory or a file.
    Node,
    /// No source on the host: a tmpfs, `/proc`, a remount.
    None,
}

/// An argument of the command line that makes or changes something in the
/// sandbox's file system (`Bwrap::mount_args`), with what bwrap itself makes
/// too, unlike `Mount`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MountArg<'a> {
    pub opt: &'a str,
    pub src: MountSrc<'a>,
    pub dest: &'a str,
    /// Its arguments, a `--perms` or `--size` before them included.
    pub at: Range<usize>,
}

/// How many operands a bwrap option takes, or None for an unknown one.
fn operands(opt: &str) -> Option<usize> {
    Some(match opt {
        "--clearenv"
        | "--new-session"
        | "--die-with-parent"
        | "--as-pid-1"
        | "--disable-userns"
        | "--assert-userns-disabled"
        | "--share-net" => 0,
        o if o.starts_with("--unshare-") => 0,
        "--tmpfs" | "--proc" | "--dev" | "--mqueue" | "--dir" | "--remount-ro" | "--perms" | "--size" | "--chdir"
        | "--unsetenv" | "--lock-file" | "--sync-fd" | "--userns" | "--userns2" | "--pidns" | "--seccomp"
        | "--add-seccomp-fd" | "--block-fd" | "--userns-block-fd" | "--info-fd" | "--json-status-fd" | "--hostname"
        | "--uid" | "--gid" | "--argv0" => 1,
        "--bind" | "--bind-try" | "--ro-bind" | "--ro-bind-try" | "--dev-bind" | "--dev-bind-try" | "--bind-fd"
        | "--ro-bind-fd" | "--bind-data" | "--ro-bind-data" | "--file" | "--symlink" | "--setenv" | "--chmod" => 2,
        _ => return None,
    })
}

/// Result of finalizing: argv for execve and the fds that must survive it.
pub struct Finished {
    pub argv: Vec<String>,
    /// How many arguments the `--args` file holds.
    pub n_args: usize,
    pub inherit: Vec<OwnedFd>,
    /// Closed once bwrap runs (the sync pipe's write end).
    pub noinherit: Vec<OwnedFd>,
}

impl Bwrap {
    pub fn new(dry: bool) -> Self {
        Bwrap {
            dry,
            args: Vec::new(),
            env: BTreeMap::new(),
            runtime_dir_members: Vec::new(),
            sync_write: None,
            sync_added: false,
        }
    }

    pub fn add(&mut self, args: &[&str]) {
        for a in args {
            self.args.push(Arg::S(a.to_string()));
        }
    }

    pub fn is_empty(&self) -> bool {
        self.args.is_empty()
    }

    fn push_fd(&mut self, role: &str, src: FdSource, path: Option<&str>) {
        let src = if self.dry {
            // Drop anything that was opened; nothing may leak in dry runs.
            FdSource::Dry
        } else {
            src
        };
        self.args.push(Arg::Fd(FdSlot {
            role: role.to_string(),
            src,
            path: path.map(String::from),
        }));
    }

    /// The open file that `role` names. It is borrowed because `finish` can
    /// change its number.
    pub fn fd_of(&self, role: &str) -> Option<BorrowedFd<'_>> {
        self.args.iter().find_map(|a| match a {
            Arg::Fd(FdSlot {
                role: r,
                src: FdSource::Owned(f),
                ..
            }) if r == role => Some(f.as_fd()),
            _ => None,
        })
    }

    /// `<opt> <fd> [dest]`, e.g. `--ro-bind-data <fd> /etc/passwd`.
    pub fn add_fd_arg(&mut self, opt: &str, role: &str, src: FdSource, dest: Option<&str>) {
        self.add(&[opt]);
        self.push_fd(role, src, None);
        self.add(dest.as_slice());
    }

    /// [+] `--bind-fd` or `--ro-bind-fd` (`opt`) of the host path `path`,
    /// opened as `src`. The path is for `mounts`.
    pub fn add_host_fd(&mut self, opt: &str, role: &str, src: FdSource, path: &str, dest: &str) {
        self.add(&[opt]);
        self.push_fd(role, src, Some(path));
        self.add(&[dest]);
    }

    /// [+] `<opt> <path> <dest>` where the launcher has opened `path` as
    /// `fd`, for an option without a form for open files. bwrap does not see
    /// that it is still the same file, so the launcher looks (places.rs).
    pub fn add_opened_path(&mut self, opt: &str, path: &str, fd: OwnedFd, dest: &str) {
        self.add(&[opt]);
        self.args.push(Arg::Opened(path.to_string(), fd));
        self.add(&[dest]);
    }

    /// The number of arguments so far.
    pub fn len(&self) -> usize {
        self.args.len()
    }

    /// [+] The mounts so far, in order. A later one covers what an earlier
    /// one shows at or below its destination.
    pub fn mounts(&self) -> Vec<Mount> {
        let text = |i: usize| match self.args.get(i) {
            Some(Arg::S(s) | Arg::Opened(s, _)) => Some(s.clone()),
            _ => None,
        };
        let mut out = Vec::new();
        let mut i = 0;
        while i < self.args.len() {
            let opt = text(i).unwrap_or_default();
            i += 1;
            let (src, dest) = match opt.as_str() {
                "--bind" | "--bind-try" | "--dev-bind" | "--dev-bind-try" | "--ro-bind" | "--ro-bind-try" => {
                    (text(i), text(i + 1))
                }
                "--bind-fd" | "--ro-bind-fd" => match self.args.get(i) {
                    Some(Arg::Fd(s)) => (s.path.clone(), text(i + 1)),
                    _ => continue,
                },
                "--tmpfs" => (None, text(i)),
                _ => continue,
            };
            i += if opt == "--tmpfs" { 1 } else { 2 };
            let Some(dest) = dest else { continue };
            // where it leads is not known here (a socket, an expose of a
            // relaunch), so it covers nothing
            if src.is_none() && opt.ends_with("-fd") {
                continue;
            }
            // bwrap leaves it out
            if opt.ends_with("-try") && !src.as_deref().is_some_and(util::exists) {
                continue;
            }
            out.push(Mount {
                src,
                dest: util::canonicalize_filename(&dest),
                writable: !opt.starts_with("--ro-"),
                end: i,
            });
        }
        out
    }

    /// [+] The opened source of the mount `m` (`None`: it is mounted by
    /// path, or this is a dry run).
    pub fn source_fd(&self, m: &Mount) -> Option<RawFd> {
        match self.args.get(m.end.checked_sub(2)?)? {
            Arg::Fd(s) => s.raw(),
            _ => None,
        }
    }

    /// [+] Move the arguments from index `from` on in front of the one with
    /// index `to`.
    pub fn move_back(&mut self, from: usize, to: usize) {
        self.args[to..].rotate_left(from - to);
    }

    /// [+] Put `text` in the place of the argument `i`.
    pub fn set(&mut self, i: usize, text: String) {
        self.args[i] = Arg::S(text);
    }

    /// [+] Leave out these arguments, in their order, and close their files.
    /// Later arguments can come in their place.
    pub fn replace(&mut self, parts: Vec<(Range<usize>, Option<Range<usize>>)>) {
        let mut old: Vec<Option<Arg>> = std::mem::take(&mut self.args).into_iter().map(Some).collect();
        let mut done = 0;
        for (at, by) in parts {
            self.args
                .extend(old[done..at.start].iter_mut().filter_map(Option::take));
            self.args
                .extend(old[by.unwrap_or(0..0)].iter_mut().filter_map(Option::take));
            done = at.end;
        }
        self.args.extend(old.drain(done..).flatten());
    }

    /// `flatpak_bwrap_add_args_data`.
    pub fn add_data(&mut self, role: &str, data: &[u8], dest: &str) {
        self.add_fd_arg("--ro-bind-data", role, FdSource::Data(data.to_vec()), Some(dest));
    }

    pub fn set_env(&mut self, k: &str, v: &str) {
        self.env.insert(k.to_string(), v.to_string());
    }

    pub fn set_env_if_unset(&mut self, k: &str, v: &str) {
        self.env.entry(k.to_string()).or_insert_with(|| v.to_string());
    }

    pub fn unset_env(&mut self, k: &str) {
        self.env.remove(k);
    }

    pub fn add_runtime_dir_member(&mut self, name: &str) {
        self.runtime_dir_members.push(name.to_string());
    }

    /// `flatpak_bwrap_add_sync_fd`: `--sync-fd <read end>` is added once; the
    /// write end is returned (None in dry runs).
    pub fn add_sync_fd(&mut self) -> Result<Option<RawFd>> {
        if self.sync_added {
            return Ok(self.sync_write.as_ref().map(|f| f.as_raw_fd()));
        }
        if self.dry {
            self.add_fd_arg("--sync-fd", "sync", FdSource::Dry, None);
            self.sync_added = true;
            return Ok(None);
        }
        let mut p = [0 as RawFd; 2];
        // SAFETY: p is a valid 2-element array.
        if unsafe { libc::pipe2(p.as_mut_ptr(), libc::O_CLOEXEC) } < 0 {
            return Err(Error::setup(format!(
                "Unable to create sync pipe: {}",
                std::io::Error::last_os_error()
            )));
        }
        // SAFETY: fresh fds from pipe2.
        let (r, w) = unsafe { (OwnedFd::from_raw_fd(p[0]), OwnedFd::from_raw_fd(p[1])) };
        self.add_fd_arg("--sync-fd", "sync", FdSource::Owned(r), None);
        self.sync_added = true;
        let raw = w.as_raw_fd();
        self.sync_write = Some(w);
        Ok(Some(raw))
    }

    /// [+] `Launch::info`.
    pub fn info(&self) -> Result<std::fs::File> {
        let info = self
            .fd_of("info")
            .ok_or_else(|| Error::setup("bwrap has no --info-fd"))?;
        let info = info.try_clone_to_owned().map_err(|e| Error::setup(e.to_string()))?;
        Ok(info.into())
    }

    /// [+] `Launch::pid1`: a write end of that pipe for the launcher (None in
    /// dry runs). Only the sandbox's pid 1 keeps the read end, so a poll reports
    /// an error once it is gone. The proxy and the compositor use the same pipe:
    /// before 0.13.1 bubblewrap uses only the last `--sync-fd`.
    pub fn watch_pid1(&mut self) -> Result<Option<OwnedFd>> {
        self.add_sync_fd()?;
        let Some(read) = self.fd_of("sync") else {
            return Ok(None);
        };
        let path = format!("/proc/self/fd/{}", read.as_raw_fd());
        let write = util::open_fd(&path, libc::O_WRONLY | libc::O_CLOEXEC, 0);
        write.map(Some).map_err(|e| Error::setup(format!("sync pipe: {}", e)))
    }

    /// Give up the launcher's copy of the sync write end (after the proxy
    /// was spawned with its own copy).
    pub fn take_sync_write(&mut self) -> Option<OwnedFd> {
        self.sync_write.take()
    }

    /// `flatpak_bwrap_sort_envp` + `flatpak_bwrap_envp_to_args`.
    pub fn envp_to_args(&mut self) {
        let env = std::mem::take(&mut self.env);
        for (k, v) in env {
            self.args.push(Arg::S("--setenv".into()));
            self.args.push(Arg::S(k));
            self.args.push(Arg::S(v));
        }
    }

    /// What the command line makes in the sandbox's file system, in order.
    /// It ends at an option that `operands` does not know, which a debug
    /// build does not accept.
    pub fn mount_args(&self) -> Vec<MountArg<'_>> {
        let text = |i: usize| match self.args.get(i) {
            Some(Arg::S(s)) => s.as_str(),
            _ => "",
        };
        let mut out = Vec::new();
        let (mut start, mut i) = (0, 0);
        while i < self.args.len() {
            let opt = text(i);
            let Some(n) = operands(opt) else {
                debug_assert!(false, "unknown bwrap option {:?}", opt);
                crate::debug(&format!("unknown bwrap option {:?}", opt));
                break;
            };
            let src = match (opt, self.args.get(i + 1)) {
                ("--tmpfs" | "--proc" | "--dev" | "--mqueue" | "--remount-ro", _) => Some(MountSrc::None),
                ("--symlink", _) => Some(MountSrc::Link(text(i + 1))),
                ("--dir" | "--file" | "--chmod", _) => Some(MountSrc::Node),
                ("--bind-data" | "--ro-bind-data", _) => Some(MountSrc::Data),
                // (a dry run opens none)
                ("--bind-fd" | "--ro-bind-fd", Some(Arg::Fd(s))) => Some(MountSrc::Fd(s.raw().unwrap_or(-1))),
                (_, Some(Arg::Opened(_, fd))) => Some(MountSrc::Fd(fd.as_raw_fd())),
                (o, Some(Arg::S(s))) if o.contains("bind") => Some(MountSrc::Path(s)),
                _ => None,
            };
            i += n + 1;
            if let Some(src) = src {
                out.push(MountArg {
                    opt,
                    src,
                    dest: text(i - 1),
                    at: start..i,
                });
            }
            if !matches!(opt, "--perms" | "--size") {
                start = i;
            }
        }
        out
    }

    /// Render the arguments with `{fd:<role>}` placeholders.
    pub fn render_dry(&self) -> Vec<String> {
        self.args
            .iter()
            .map(|a| match a {
                Arg::S(s) | Arg::Opened(s, _) => s.clone(),
                Arg::Fd(s) => format!("{{fd:{}}}", s.role),
            })
            .collect()
    }

    /// Materialize all fds and render the arguments with real fd numbers.
    fn render_real(&mut self, files: Option<&util::FileLimit>) -> Result<(Vec<String>, Vec<OwnedFd>)> {
        let mut keep: Vec<OwnedFd> = Vec::new();
        for a in &mut self.args {
            let Arg::Fd(slot) = a else { continue };
            let fd = match std::mem::replace(&mut slot.src, FdSource::Dry) {
                FdSource::Owned(f) => f,
                FdSource::Data(d) => util::sealed_memfd(&slot.role, &d)
                    .map_err(|e| Error::setup(format!("memfd for {}: {}", slot.role, e)))?,
                FdSource::Dry => return Err(Error::setup("internal: dry fd in real run")),
            };
            keep.push(fd);
        }
        if let Some(l) = files {
            l.make_room(&mut keep)
                .map_err(|e| Error::setup(format!("open files: {}", e)))?;
        }
        let mut fds = keep.iter().map(|f| f.as_raw_fd().to_string());
        let argv = self
            .args
            .iter()
            .filter_map(|a| match a {
                Arg::S(s) | Arg::Opened(s, _) => Some(s.clone()),
                Arg::Fd(_) => fds.next(),
            })
            .collect();
        Ok((argv, keep))
    }

    /// `flatpak_bwrap_bundle_args(bwrap, 1, -1, FALSE)`: put every argument
    /// into a sealed memfd and return `[bwrap, --args, N]` plus fds.
    /// `files`: the old limit, put back once every file is open.
    pub fn finish(mut self, bwrap_path: &str, files: Option<util::FileLimit>) -> Result<Finished> {
        let (args, mut inherit) = self.render_real(files.as_ref())?;
        let mut data = Vec::new();
        for a in &args {
            data.extend_from_slice(a.as_bytes());
            data.push(0);
        }
        let memfd = util::sealed_memfd("bwrap-args", &data).map_err(|e| Error::setup(format!("memfd: {}", e)))?;
        let argv = vec![
            bwrap_path.to_string(),
            "--args".to_string(),
            memfd.as_raw_fd().to_string(),
        ];
        inherit.push(memfd);
        drop(files);
        Ok(Finished {
            argv,
            n_args: args.len(),
            inherit,
            noinherit: self.sync_write.take().into_iter().collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mounts_in_the_arguments() {
        let mut bw = Bwrap::new(true);
        bw.add(&["--dir", "/a", "--ro-bind", "/", "/a/./b", "--remount-ro", "/a/b"]);
        bw.add_host_fd("--bind-fd", "x", FdSource::Dry, "/h", "/c");
        // a source that is not known, one that does not exist, and data
        bw.add_fd_arg("--bind-fd", "y", FdSource::Dry, Some("/d"));
        bw.add(&["--bind-try", "/no/such/path", "/e"]);
        bw.add_data("z", b"", "/f");
        bw.add(&["--tmpfs", "/g"]);
        let m = bw.mounts();
        let got: Vec<_> = m
            .iter()
            .map(|m| (m.src.as_deref(), m.dest.as_str(), m.writable))
            .collect();
        assert_eq!(
            got,
            [(Some("/"), "/a/b", false), (Some("/h"), "/c", true), (None, "/g", true)]
        );
        let from = bw.len();
        bw.add(&["--tmpfs", "/a/b/c"]);
        bw.move_back(from, m[0].end);
        assert_eq!(
            bw.render_dry()[2..8],
            ["--ro-bind", "/", "/a/./b", "--tmpfs", "/a/b/c", "--remount-ro"]
        );
        assert_eq!(bw.len(), bw.render_dry().len());
    }
}
