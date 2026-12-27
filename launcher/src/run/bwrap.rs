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
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};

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

/// [+] A mount in the arguments so far (`Bwrap::mounts`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mount {
    /// The host path that it shows. `None`: nothing of the host.
    pub src: Option<String>,
    pub dest: String,
    pub writable: bool,
    /// The index of the argument after it.
    pub end: usize,
    /// Its opened source, when it has one.
    fd: Option<usize>,
}

#[derive(Clone)]
enum Arg {
    S(String),
    Fd(usize),
}

pub struct Bwrap {
    pub dry: bool,
    args: Vec<Arg>,
    fds: Vec<FdSlot>,
    /// `bwrap->envp`; converted to sorted `--setenv` at the end.
    pub env: BTreeMap<String, String>,
    pub runtime_dir_members: Vec<String>,
    sync_read: Option<usize>,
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
    /// No source on the host: a tmpfs, `/proc`, a remount.
    None,
}

/// A mount or link of the command line (`Bwrap::mount_args`), with what
/// bwrap itself makes too, unlike `Mount`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MountArg<'a> {
    pub opt: &'a str,
    pub src: MountSrc<'a>,
    pub dest: &'a str,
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
            fds: Vec::new(),
            env: BTreeMap::new(),
            runtime_dir_members: Vec::new(),
            sync_read: None,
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

    fn push_fd(&mut self, role: &str, src: FdSource) -> usize {
        let src = if self.dry {
            // Drop anything that was opened; nothing may leak in dry runs.
            FdSource::Dry
        } else {
            src
        };
        self.fds.push(FdSlot {
            role: role.to_string(),
            src,
            path: None,
        });
        self.fds.len() - 1
    }

    /// `<opt> <fd> [dest]`, e.g. `--ro-bind-data <fd> /etc/passwd`.
    pub fn add_fd_arg(&mut self, opt: &str, role: &str, src: FdSource, dest: Option<&str>) {
        let i = self.push_fd(role, src);
        self.args.push(Arg::S(opt.to_string()));
        self.args.push(Arg::Fd(i));
        if let Some(d) = dest {
            self.args.push(Arg::S(d.to_string()));
        }
    }

    /// [+] `--bind-fd` or `--ro-bind-fd` (`opt`) of the host path `path`,
    /// opened as `src`. The path is for `mounts`.
    pub fn add_host_fd(&mut self, opt: &str, role: &str, src: FdSource, path: &str, dest: &str) {
        self.add_fd_arg(opt, role, src, Some(dest));
        if let Some(slot) = self.fds.last_mut() {
            slot.path = Some(path.to_string());
        }
    }

    /// The number of arguments so far.
    pub fn len(&self) -> usize {
        self.args.len()
    }

    /// [+] The mounts so far, in order. A later one covers what an earlier
    /// one shows at or below its destination.
    pub fn mounts(&self) -> Vec<Mount> {
        let text = |i: usize| match self.args.get(i) {
            Some(Arg::S(s)) => Some(s.clone()),
            _ => None,
        };
        let mut out = Vec::new();
        let mut i = 0;
        while i < self.args.len() {
            let opt = text(i).unwrap_or_default();
            i += 1;
            let fd = match self.args.get(i) {
                Some(Arg::Fd(n)) => Some(*n),
                _ => None,
            };
            let (src, dest) = match opt.as_str() {
                "--bind" | "--bind-try" | "--dev-bind" | "--dev-bind-try" | "--ro-bind" | "--ro-bind-try" => {
                    (text(i), text(i + 1))
                }
                "--bind-fd" | "--ro-bind-fd" => match fd {
                    Some(n) => (self.fds[n].path.clone(), text(i + 1)),
                    None => continue,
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
                fd,
            });
        }
        out
    }

    /// [+] The opened source of the mount `m` (`None`: it is mounted by
    /// path, or this is a dry run).
    pub fn source_fd(&self, m: &Mount) -> Option<RawFd> {
        match &self.fds[m.fd?].src {
            FdSource::Owned(f) => Some(f.as_raw_fd()),
            _ => None,
        }
    }

    /// [+] Move the arguments from index `from` on in front of the one with
    /// index `to`.
    pub fn move_back(&mut self, from: usize, to: usize) {
        self.args[to..].rotate_left(from - to);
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
            let i = self.push_fd("sync", FdSource::Dry);
            self.args.push(Arg::S("--sync-fd".into()));
            self.args.push(Arg::Fd(i));
            self.sync_added = true;
            self.sync_read = Some(i);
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
        let i = self.push_fd("sync", FdSource::Owned(r));
        self.args.push(Arg::S("--sync-fd".into()));
        self.args.push(Arg::Fd(i));
        self.sync_added = true;
        self.sync_read = Some(i);
        let raw = w.as_raw_fd();
        self.sync_write = Some(w);
        Ok(Some(raw))
    }

    pub fn sync_read_fd(&self) -> Option<RawFd> {
        let i = self.sync_read?;
        match &self.fds[i].src {
            FdSource::Owned(f) => Some(f.as_raw_fd()),
            _ => None,
        }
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

    /// The mounts and links of the command line, in order. It ends at an option that
    /// `operands` does not know, which a debug build does not accept.
    pub fn mount_args(&self) -> Vec<MountArg<'_>> {
        let text = |i: usize| match self.args.get(i) {
            Some(Arg::S(s)) => s.as_str(),
            _ => "",
        };
        let mut out = Vec::new();
        let mut i = 0;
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
                ("--bind-data" | "--ro-bind-data", _) => Some(MountSrc::Data),
                ("--bind-fd" | "--ro-bind-fd", Some(Arg::Fd(f))) => match &self.fds[*f].src {
                    FdSource::Owned(fd) => Some(MountSrc::Fd(fd.as_raw_fd())),
                    _ => Some(MountSrc::None),
                },
                (o, Some(Arg::S(s))) if o.contains("bind") => Some(MountSrc::Path(s)),
                _ => None,
            };
            if let Some(src) = src {
                out.push(MountArg {
                    opt,
                    src,
                    dest: text(i + n),
                });
            }
            i += n + 1;
        }
        out
    }

    /// Render the arguments with `{fd:<role>}` placeholders.
    pub fn render_dry(&self) -> Vec<String> {
        self.args
            .iter()
            .map(|a| match a {
                Arg::S(s) => s.clone(),
                Arg::Fd(i) => format!("{{fd:{}}}", self.fds[*i].role),
            })
            .collect()
    }

    /// Materialize all fds and render the arguments with real fd numbers.
    fn render_real(&mut self, files: Option<&util::FileLimit>) -> Result<(Vec<String>, Vec<OwnedFd>)> {
        let mut keep: Vec<OwnedFd> = Vec::new();
        for slot in self.fds.drain(..) {
            let fd = match slot.src {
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
        let argv = self
            .args
            .iter()
            .map(|a| match a {
                Arg::S(s) => s.clone(),
                Arg::Fd(i) => keep[*i].as_raw_fd().to_string(),
            })
            .collect();
        self.sync_read = None;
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
