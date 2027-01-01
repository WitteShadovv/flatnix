// SPDX-License-Identifier: GPL-3.0-or-later
//
//! cli mode (docs/cli-sandbox.md): the project root, the private home, the
//! read-only project paths, the terminal database and the user's binds.
//! Everything here is generic: the launcher knows the layout of no tool and
//! of no project format. The only project paths it treats specially are the
//! ones the user lists (`projectRootMarkers`, `projectReadOnly`).
//!
//! Every path handed to bwrap from here is a checked realpath, or (the
//! read-only project paths) is opened component by component without
//! following symbolic links: a symlink the tool planted in the project or its
//! home must never steer a bind to somewhere else on the host.

use std::collections::{BTreeMap, BTreeSet};
use std::os::fd::{AsRawFd, OwnedFd};

use super::exports::{ExportError, Exports};
use super::{bind_refusal, etcfiles, expand_bind_path, homes_real, is_reserved_destination, Host};
use crate::context::FsMode;
use crate::profile::{Cli, CliBind, SHARED_LISTS};
use crate::util::{self, Error};

/// The directories that every launch creates in a tool's private home.
pub const HOME_SUBDIRS: &[&str] = &[".config", ".local/share", ".cache", ".local/state"];

/// Terminal capability variables a TUI reads (in addition to the host
/// allowlist of env.rs, which has `TERM` and `COLORTERM`). Conventions that
/// many terminals set, none specific to one terminal or library.
pub const TERMINAL_ENV: &[&str] = &[
    "COLUMNS",
    "LINES",
    "TERM_PROGRAM",
    "TERM_PROGRAM_VERSION",
    "COLORFGBG",
    "NO_COLOR",
    "FORCE_COLOR",
    "CLICOLOR",
    "CLICOLOR_FORCE",
];

/// Host directories a project root may never be in (C1).
const SYSTEM_DIRS: &[&str] = &[
    "/nix", "/proc", "/sys", "/dev", "/run", "/etc", "/boot", "/usr", "/bin", "/sbin", "/lib", "/lib32", "/lib64",
    "/efi", "/root",
];

/// The project of one launch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    /// realpath of the project root.
    pub root: String,
    /// The sandbox's working directory: realpath(cwd) when inside the root,
    /// else the root.
    pub chdir: String,
    /// A one-line notice for stderr (root markers set, none found).
    pub notice: Option<String>,
}

/// The nearest ancestor of `start` (itself included) that has an entry
/// (of any type, by `lstat` only) named like one of `markers`.
pub fn find_marked_root(start: &str, markers: &[String]) -> Option<String> {
    let mut d = util::canonicalize_filename(start);
    loop {
        if markers
            .iter()
            .any(|m| util::lstat(&util::build_filename(&d, m)).is_some())
        {
            return Some(d);
        }
        if d == "/" {
            return None;
        }
        d = util::dirname(&d);
    }
}

/// The first symbolic link on the way to `path` (absolute) that leads out
/// of the directory that holds it, as (link, target). The components are
/// walked as written, `..` included, so that `notes/..` is checked as the
/// kernel resolves it. Links owned by root (system links such as a
/// symlinked `/home`) are not considered: a sandboxed tool runs as the user
/// and cannot create one. A link that stays inside its directory
/// (`docs -> real-docs`) is fine.
pub fn escaping_link(path: &str) -> Option<(String, String)> {
    let mut cur = String::new();
    for c in path.split('/').filter(|c| !c.is_empty() && *c != ".") {
        cur.push('/');
        cur.push_str(c);
        if c == ".." {
            continue;
        }
        let st = util::lstat(&cur)?;
        if util::is_type(&st, libc::S_IFLNK) && st.st_uid != 0 {
            let parent = util::realpath(&util::dirname(&cur))?;
            let target = util::realpath(&cur)?;
            if !util::has_path_prefix(&target, &parent) {
                return Some((cur, target));
            }
        }
    }
    None
}

fn same_file(a: &str, b: &str) -> bool {
    match (util::stat(a), util::stat(b)) {
        (Some(x), Some(y)) => x.st_dev == y.st_dev && x.st_ino == y.st_ino,
        _ => false,
    }
}

/// Select the project root (docs/cli-sandbox.md 5.3). `override_dir` is
/// `--project DIR`; `cwd` the caller's working directory (physical, from
/// `getcwd`); `logical_cwd` the caller's `$PWD`, which tells whether the
/// working directory was reached through a symbolic link.
pub fn resolve_project(
    cli: &Cli,
    override_dir: Option<&str>,
    cwd: &str,
    logical_cwd: Option<&str>,
) -> Result<Project, String> {
    let cwd_real = util::realpath(cwd).ok_or_else(|| format!("cannot resolve the working directory {}", cwd))?;
    let (root, notice) = if let Some(d) = override_dir {
        let abs = if d.starts_with('/') {
            d.to_string()
        } else {
            util::build_filename(&cwd_real, d)
        };
        if let Some((link, target)) = escaping_link(&abs) {
            return Err(format!(
                "project directory {}: {} is a symbolic link to {}, outside the directory that holds it. \
                 Name the real path if that is the project you mean",
                d, link, target
            ));
        }
        (
            util::realpath(&abs).ok_or_else(|| format!("project directory {} does not exist", d))?,
            None,
        )
    } else if cli.project.mode == "path" {
        let p = cli.project.path.as_deref().unwrap_or("/");
        (
            util::realpath(p).ok_or_else(|| format!("project directory {} does not exist", p))?,
            None,
        )
    } else {
        // "cwd": the working directory, or the nearest ancestor with a
        // root marker. A link planted in a project (by a sandboxed tool) must
        // not make another directory the next project.
        if let Some(pwd) = logical_cwd.filter(|p| p.starts_with('/') && *p != cwd_real && same_file(p, &cwd_real)) {
            if let Some((link, target)) = escaping_link(pwd) {
                return Err(format!(
                    "the working directory {} was reached through the symbolic link {} to {}, which leads out \
                     of the directory that holds it. A sandboxed tool can plant such a link in a project. \
                     cd to {} or name the project explicitly (flatnix-shell DIR)",
                    pwd, link, target, cwd_real
                ));
            }
        }
        let markers = &cli.project.root_markers;
        if markers.is_empty() {
            (cwd_real.clone(), None)
        } else {
            match find_marked_root(&cwd_real, markers) {
                Some(r) => (r, None),
                None => (
                    cwd_real.clone(),
                    Some(format!(
                        "no {} at or above {}. The project is that directory",
                        markers.join(", "),
                        cwd_real
                    )),
                ),
            }
        }
    };
    if !util::is_dir(&root) {
        return Err(format!("project root {} is not a directory", root));
    }
    let chdir = if util::has_path_prefix(&cwd_real, &root) {
        cwd_real
    } else {
        root.clone()
    };
    Ok(Project { root, chdir, notice })
}

/// C1: why `root` (a realpath) cannot be a project root, if it cannot.
/// `homes` (`$HOME`, and the home of the user database when it is another
/// one) and `runtime_dir` are realpaths. `hidden` are the real places of
/// the directories every sandbox hides (the runtime override directory,
/// Flatpak's user directory, the data of the apps and tools): a root at, in
/// or above one would show it read-write, below the exports that hide it.
pub fn refuse_root(root: &str, homes: &[String], runtime_dir: &str, hidden: &[String]) -> Option<String> {
    if root == "/" {
        return Some("the root directory".into());
    }
    for home in homes {
        if util::has_path_prefix(home, root) {
            return Some(if root == home {
                "your home directory".into()
            } else {
                format!("an ancestor of your home directory {}", home)
            });
        }
        let var = util::build_filename(home, ".var");
        if util::has_path_prefix(root, &var) {
            return Some(format!("inside {} (sandbox data)", var));
        }
    }
    if util::has_path_prefix(root, runtime_dir) {
        return Some(format!("inside the runtime directory {}", runtime_dir));
    }
    for d in hidden {
        if util::has_path_prefix(root, d) || util::has_path_prefix(d, root) {
            return Some(format!("at, in or above {}, which flatnix hides from every sandbox", d));
        }
    }
    for d in SYSTEM_DIRS {
        if util::has_path_prefix(root, d) {
            return Some(format!("inside the system directory {}", d));
        }
    }
    None
}

/// Open the project root (a realpath) once, as the O_PATH fd that bwrap
/// binds (docs/cli-sandbox.md 5.3): the checks below run on what this fd
/// is, so a directory swapped for a link after the root was chosen (by
/// another sandbox that can write the root's parent) cannot change what is
/// bound.
pub fn open_root(root: &str) -> Result<OwnedFd, String> {
    let fd = util::open_fd(root, libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC, 0)
        .map_err(|e| format!("cannot open the project root {}: {}", root, e))?;
    opened_as(&fd, root)?;
    Ok(fd)
}

/// Open the source of a `binds` entry that has `readOnly` paths (a
/// realpath) once, as the O_PATH fd that bwrap binds and that the read-only
/// paths are opened below: the bind and its read-only paths are then the
/// same directory, even if another sandbox that can write its parent swaps
/// it for a link meanwhile.
pub fn open_bind_source(src: &str) -> Result<OwnedFd, String> {
    let fd = util::open_fd(src, libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC, 0)
        .map_err(|e| format!("binds: cannot open {} (readOnly needs a directory): {}", src, e))?;
    match util::readlink(&format!("/proc/self/fd/{}", fd.as_raw_fd())) {
        Some(p) if p == src => Ok(fd),
        p => Err(format!(
            "binds: refusing {}: it was replaced while flatnix-run was starting (it now opens {})",
            src,
            p.as_deref().unwrap_or("an unknown path")
        )),
    }
}

/// Whether `fd` is (still) the directory at `path`, as the kernel names it.
pub fn opened_as(fd: &OwnedFd, path: &str) -> Result<(), String> {
    match util::readlink(&format!("/proc/self/fd/{}", fd.as_raw_fd())) {
        Some(p) if p == path => Ok(()),
        p => Err(format!(
            "refusing project root {}: it was replaced while flatnix-run was starting (it now opens {})",
            path,
            p.as_deref().unwrap_or("an unknown path")
        )),
    }
}

/// C1, the shared directories: why the opened root `root_fd` (at `root`)
/// cannot be a project root, if it cannot. A directory that every user can
/// write (the shared temporary directories) holds other programs' sockets
/// and files, which a sandbox could use to run commands outside it; a root
/// that directly holds such a directory shares it too.
pub fn refuse_shared_root(root_fd: &OwnedFd, root: &str) -> Option<String> {
    // SAFETY: zeroed stat is a valid out-parameter.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: root_fd is open, st is a valid out-parameter.
    if unsafe { libc::fstat(root_fd.as_raw_fd(), &mut st) } != 0 {
        return Some("a directory flatnix-run cannot inspect".into());
    }
    if st.st_mode & libc::S_IWOTH != 0 {
        return Some("a directory every user can write (such as a shared temporary directory)".into());
    }
    let entries = std::fs::read_dir(format!("/proc/self/fd/{}", root_fd.as_raw_fd())).ok()?;
    let mut shared: Vec<String> = entries
        .flatten()
        .filter(|e| {
            // DirEntry::metadata does not follow a symbolic link
            e.metadata()
                .map(|m| {
                    use std::os::unix::fs::PermissionsExt;
                    m.is_dir() && m.permissions().mode() & libc::S_IWOTH != 0
                })
                .unwrap_or(false)
        })
        .map(|e| util::build_filename(root, &e.file_name().to_string_lossy()))
        .collect();
    shared.sort();
    shared.first().map(|d| {
        format!(
            "the parent of {}, a directory every user can write (such as a shared temporary directory)",
            d
        )
    })
}

/// The private home (docs/cli-sandbox.md 5.2), relative to the real home:
/// `.var/cli/<name>` or `.var/cli/<name>/by-project/<16 hex>-<basename>`.
pub fn private_home_rel(name: &str, per_project: bool, root: &str) -> String {
    if !per_project {
        return format!(".var/cli/{}", name);
    }
    let digest = sha256(root.as_bytes());
    let hex: String = digest[..8].iter().map(|b| format!("{:02x}", b)).collect();
    let base: String = util::basename(root)
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .take(32)
        .collect();
    let base = base.trim_start_matches('.');
    format!(".var/cli/{}/by-project/{}-{}", name, hex, base)
}

/// A mount below the project root for `projectReadOnly` (or below the
/// source of a `binds` entry for its `readOnly`), in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mount {
    /// `<root>/<rel>` bound at `path` (`<root>/<rel>`, or `<dest>/<rel>` for
    /// a bind) from an fd that the launcher opens below the root without
    /// following a symbolic link: read-only, or (a directory above a
    /// read-only path) read-write, only to make it a mount point that
    /// cannot be renamed or replaced.
    At { rel: String, path: String, ro: bool },
    /// An empty read-only directory at `path` (`--tmpfs` + `--remount-ro`).
    EmptyRo { path: String },
}

impl Mount {
    fn path(&self) -> &str {
        match self {
            Mount::At { path, .. } | Mount::EmptyRo { path } => path,
        }
    }

    /// The same mount with its destination below `dest` instead of `root`
    /// (a bind's source and its destination in the sandbox).
    fn rebased(self, root: &str, dest: &str) -> Mount {
        let move_ = |p: &str| match p.strip_prefix(root) {
            Some(r) => util::build_filename(dest, r.trim_start_matches('/')),
            None => p.to_string(),
        };
        match self {
            Mount::At { rel, path, ro } => Mount::At {
                path: move_(&path),
                rel,
                ro,
            },
            Mount::EmptyRo { path } => Mount::EmptyRo { path: move_(&path) },
        }
    }
}

/// `projectReadOnly` and `protectHostExecuted` (docs/cli-sandbox.md 5.4):
/// for each project-relative path, the first component on the way to it
/// that is not a directory (the path itself, a file in place of a
/// directory, or the first missing component) is made read-only. For an
/// entry of `entries` a missing one is masked by an empty read-only
/// directory, so the tool cannot create it; an entry of `if_present` whose
/// path is missing is left alone (a mask would leave a mount point in the
/// project on the host) and listed in `ReadOnly::missing`. The directories
/// above a protected path become mount points, so the tool cannot rename
/// them and put a directory of its own in their place. A symbolic link on
/// the way is an error: the launch is refused rather than leaving the path
/// writable.
///
/// `what` names the option of `entries` in messages (`projectReadOnly`, or
/// the `readOnly` of a bind).
pub fn project_read_only(
    root: &str,
    entries: &[String],
    if_present: &[String],
    what: &str,
) -> Result<ReadOnly, String> {
    // components -> 0 directory above, 1 read-only, 2 masked
    let mut kinds: BTreeMap<Vec<String>, u8> = BTreeMap::new();
    let mut missing: BTreeSet<Vec<String>> = BTreeSet::new();
    let tagged = entries
        .iter()
        .map(|e| (e, false))
        .chain(if_present.iter().map(|e| (e, true)));
    for (e, optional) in tagged {
        let comps: Vec<&str> = e.split('/').filter(|c| !c.is_empty()).collect();
        let mut walk: Vec<(Vec<String>, u8)> = Vec::new();
        for i in 0..comps.len() {
            let key: Vec<String> = comps[..=i].iter().map(|s| s.to_string()).collect();
            let p = util::build_filename(root, &key.join("/"));
            let kind = match util::lstat_errno(&p) {
                Err(libc::ENOENT) => 2,
                // [+] Only a path that does not exist is missing. Any other
                // failure (EACCES below a directory the tool made
                // unsearchable, ELOOP, EIO, ...) refuses the launch: for
                // protectHostExecuted, "missing" would mean no protection
                // at all.
                Err(errno) => {
                    let parent = util::build_filename(root, &key[..key.len() - 1].join("/"));
                    let mode = util::lstat(&parent)
                        .map(|st| format!("{:o}", st.st_mode & 0o7777))
                        .unwrap_or_else(|| "?".into());
                    // the names below the root are the tool's choice
                    return Err(format!(
                        "{} {}: cannot check {} ({}, {} has mode {}). Refusing to start (the \
                         path could not be protected). Restore the permissions, e.g. chmod u+rwx {}",
                        if optional { "protectHostExecuted" } else { what },
                        shown(e.as_ref()),
                        shown(p.as_ref()),
                        std::io::Error::from_raw_os_error(errno),
                        shown(parent.as_ref()),
                        mode,
                        shown(parent.as_ref())
                    ));
                }
                Ok(st) if util::is_type(&st, libc::S_IFLNK) => {
                    // protectHostExecuted: the link may be one a sandboxed
                    // tool planted, so the message asks to look first, and
                    // only then says how to drop the protection
                    let (opt, advice) = if optional {
                        let through = through_link(if_present, &key);
                        (
                            "protectHostExecuted",
                            format!(
                                "A tool run in this project (possibly a sandboxed one) may have planted \
                                 it: check where it points, and remove it. If you made the link, drop {} \
                                 from protectHostExecuted (docs/cli-sandbox.md, \"Files your host runs by \
                                 itself\", shows how)",
                                through.iter().map(|o| shown(o.as_ref())).collect::<Vec<_>>().join(", ")
                            ),
                        )
                    } else {
                        (what, "Remove the link, or the entry".to_string())
                    };
                    return Err(format!(
                        "{} {}: {} is a symbolic link. Refusing to start (the path could not be \
                         protected). {}",
                        opt,
                        shown(e.as_ref()),
                        shown(p.as_ref()),
                        advice
                    ));
                }
                Ok(st) if util::is_type(&st, libc::S_IFDIR) && i + 1 < comps.len() => 0,
                Ok(_) => 1,
            };
            walk.push((key, kind));
            if kind != 0 {
                break;
            }
        }
        // missing, and only to be protected if present: no mounts at all,
        // but remembered (SessionWatch)
        if let Some((key, 2)) = walk.last().filter(|_| optional) {
            missing.insert(key.clone());
            continue;
        }
        for (key, kind) in walk {
            let k = kinds.entry(key).or_insert(kind);
            *k = (*k).max(kind);
        }
    }
    let mut out = Vec::new();
    let mut covered: Vec<Vec<String>> = Vec::new();
    // component order: every directory comes before what is below it
    for (k, kind) in &kinds {
        if covered.iter().any(|c| k.len() > c.len() && k[..c.len()] == c[..]) {
            continue;
        }
        let rel = k.join("/");
        let path = util::build_filename(root, &rel);
        match kind {
            0 => out.push(Mount::At { rel, path, ro: false }),
            1 => {
                covered.push(k.clone());
                out.push(Mount::At { rel, path, ro: true });
            }
            _ => {
                covered.push(k.clone());
                out.push(Mount::EmptyRo { path });
            }
        }
    }
    // a path at or below a mask is not missing: the mask's mount point is
    // on the host (bubblewrap creates it) and read-only in the sandbox,
    // whatever the tool does
    let masked: Vec<&Vec<String>> = kinds.iter().filter(|(_, k)| **k == 2).map(|(c, _)| c).collect();
    let missing = missing
        .into_iter()
        .filter(|m| !masked.iter().any(|c| m.len() >= c.len() && m[..c.len()] == c[..]))
        .map(|m| m.join("/"))
        .collect();
    Ok(ReadOnly { mounts: out, missing })
}

/// The entries of `if_present` that lead through the link at `link` (its
/// components), by their names in the option: an entry of a directory below
/// the root (`below_root`) without that directory.
fn through_link(if_present: &[String], link: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for e in if_present {
        let mut comps = e.split('/').filter(|c| !c.is_empty());
        if !link.iter().all(|l| comps.next() == Some(l)) {
            continue;
        }
        let own = match e.split_once('/') {
            Some((_, o)) if if_present.iter().any(|i| i == o) => o,
            _ => e,
        };
        if !out.iter().any(|o| o == own) {
            out.push(own.to_string());
        }
    }
    out
}

/// What `project_read_only` binds, and what of its `if_present` list it
/// left alone because it was missing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReadOnly {
    pub mounts: Vec<Mount>,
    /// The first missing component of each missing `if_present` path
    /// (`.git` when there is no `.git`, `.git/commondir` when `.git` is a
    /// directory without it), relative to the root, sorted, once each.
    pub missing: Vec<String>,
}

/// The most directories directly below the project root that
/// `protectHostExecuted` covers (docs/cli-sandbox.md 5.4). Each one costs a
/// few bind mounts, and the launcher holds an open fd for every mount until
/// it starts bwrap.
pub const BELOW_ROOT_MAX: usize = 32;

/// The first component of each path (`.git` of `.git/config`), sorted, once
/// each.
fn first_components(paths: &[String]) -> Vec<String> {
    let set: BTreeSet<String> = paths
        .iter()
        .filter_map(|e| e.split('/').find(|c| !c.is_empty()))
        .map(str::to_string)
        .collect();
    set.into_iter().collect()
}

/// A name or path as shown on stderr: control and bidirectional formatting
/// characters escaped (`\u{1b}`, `\n`), bytes that are not UTF-8 as `\xff`.
/// The names below the project root are the tool's choice; they must not
/// hide or forge the lines around them.
pub fn shown(s: &std::ffi::OsStr) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut out = String::new();
    for chunk in s.as_bytes().utf8_chunks() {
        for c in chunk.valid().chars() {
            if util::hides_text(c) {
                out.extend(c.escape_default());
            } else {
                out.push(c);
            }
        }
        for b in chunk.invalid() {
            out.push_str(&format!("\\x{:02x}", b));
        }
    }
    out
}

/// A directory directly below the project root that has the first
/// component of an entry of `protectHostExecuted` (`dirs_below_with`).
#[derive(Debug, Clone)]
struct Child {
    name: std::ffi::OsString,
    /// The first components it has, sorted.
    has: Vec<String>,
    /// The error of a directory the user owns that could not be searched:
    /// it counts as having all of them.
    errno: Option<i32>,
}

/// The directories directly below `root` (by `readdir`; a symbolic link is
/// not followed) that have one of `firsts`, sorted by name. A directory
/// named like one of `firsts` (the root's own `.git` or `.direnv`) is one
/// of the protected paths, not a project below the root, and is skipped. A
/// directory that cannot be searched counts as having all of them when the
/// user owns it (a tool may have made it so; `project_read_only` then
/// refuses the launch, as for the root), and is skipped otherwise (another
/// user's directory, such as `lost+found`, which the tool cannot write).
///
/// Fails closed: the root is the tool's, and it can make it unreadable or
/// unsearchable, so an error listing the root or checking an entry in it
/// (any but "does not exist") is returned, never read as "nothing there".
fn dirs_below_with(root: &str, firsts: &[String]) -> Result<Vec<Child>, i32> {
    use std::os::unix::fs::MetadataExt;
    let errno_of = |e: std::io::Error| e.raw_os_error().unwrap_or(libc::EIO);
    let rd = std::fs::read_dir(root).map_err(errno_of)?;
    // SAFETY: geteuid has no preconditions.
    let me = unsafe { libc::geteuid() };
    let mut out = Vec::new();
    for d in rd {
        let d = d.map_err(errno_of)?;
        let name = d.file_name();
        if firsts.iter().any(|f| std::ffi::OsStr::new(f) == name) {
            continue;
        }
        // DirEntry::metadata does not follow a symbolic link
        let md = match d.metadata() {
            Ok(md) if md.is_dir() => md,
            Ok(_) => continue,
            Err(e) if e.raw_os_error() == Some(libc::ENOENT) => continue,
            Err(e) => return Err(errno_of(e)),
        };
        let sub = d.path();
        let mut has = Vec::new();
        let mut errno = None;
        for f in firsts {
            match std::fs::symlink_metadata(sub.join(f)) {
                Ok(_) => has.push(f.clone()),
                Err(e) if matches!(e.raw_os_error(), Some(libc::ENOENT | libc::ENOTDIR)) => {}
                Err(e) if md.uid() == me => {
                    errno = errno.or(e.raw_os_error());
                    has.push(f.clone());
                }
                Err(_) => {}
            }
        }
        if !has.is_empty() {
            out.push(Child { name, has, errno });
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

/// Why the directories directly below `root` could not be listed, for
/// stderr.
fn cannot_list(root: &str, errno: i32) -> String {
    let mode = util::lstat(root)
        .map(|st| format!("{:o}", st.st_mode & 0o7777))
        .unwrap_or_else(|| "?".into());
    format!(
        "protectHostExecuted: cannot list the project root {} ({}, it has mode {}). Refusing to \
         start (the directories directly below it could not be checked, and a repository there \
         could not be protected). Restore the permissions, e.g. chmod u+rwx {}",
        shown(root.as_ref()),
        std::io::Error::from_raw_os_error(errno),
        mode,
        shown(root.as_ref())
    )
}

/// The paths of `entries` (relative to `dir`) at or below `at` that exist.
/// A file or a link on the way counts as the path: the launch would bind or
/// refuse it. No link is followed. `Err` for one that cannot be checked.
fn existing(dir: &std::path::Path, at: &str, entries: &[String]) -> Result<Vec<String>, i32> {
    fn comps(p: &str) -> Vec<&str> {
        p.split('/').filter(|c| !c.is_empty()).collect()
    }
    let at = comps(at);
    let mut out = Vec::new();
    'entries: for e in entries {
        let c = comps(e);
        if !c.starts_with(&at) {
            continue;
        }
        let mut p = dir.to_path_buf();
        for part in c {
            p.push(part);
            match std::fs::symlink_metadata(&p) {
                Ok(md) if md.is_dir() => {}
                Ok(_) => break,
                Err(e) if e.raw_os_error() == Some(libc::ENOENT) => continue 'entries,
                Err(e) => return Err(e.raw_os_error().unwrap_or(libc::EIO)),
            }
        }
        out.push(e.clone());
    }
    Ok(out)
}

/// What `below_root` found.
#[derive(Debug, Clone, Default)]
pub struct BelowRoot {
    /// The entries below the root, for `project_read_only`'s `if_present`.
    pub entries: Vec<String>,
    /// For stderr: the directories it left unprotected, if any.
    pub notice: Option<String>,
    /// `<dir>/<first component>` directly below the root, from the same
    /// scan (`SessionWatch::new`): what the check at exit does not report.
    pub present: BTreeSet<std::path::PathBuf>,
}

/// `protectHostExecuted` for the directories directly below the project
/// root (docs/cli-sandbox.md 5.4): a directory there that has the first
/// component of an entry (`a/.git`, `b/.envrc`) gets the entries below it,
/// as the root does (`a/.git/config`, `b/.envrc`, ...), for
/// `project_read_only`'s `if_present`: existing paths only, nothing is
/// created on the host. One `readdir` of the root and one `lstat` per
/// directory in it and first component; no names known here. At most
/// `BELOW_ROOT_MAX` directories: above that, none, and a notice that names
/// them. Only a directory where one of the paths exists counts: another one
/// (a `.meta` directory without any of them) costs no mount, and its entries
/// are only checked at exit. A directory whose name is not UTF-8 is never
/// protected and is
/// named in the same notice. A root that cannot be listed (the tool may
/// have made it so) refuses the launch: what is below it is unknown.
pub fn below_root(root: &str, if_present: &[String]) -> Result<BelowRoot, String> {
    let firsts = first_components(if_present);
    if firsts.is_empty() {
        return Ok(BelowRoot::default());
    }
    let found = dirs_below_with(root, &firsts).map_err(|errno| cannot_list(root, errno))?;
    let path = std::path::Path::new(root);
    // has something to protect, or may have
    let holds = |c: &Child, f: &str| {
        c.errno.is_some() || existing(&path.join(&c.name), f, if_present).map_or(true, |e| !e.is_empty())
    };
    let (full, bare): (Vec<Child>, Vec<Child>) = found.into_iter().partition(|c| c.has.iter().any(|f| holds(c, f)));
    let names = |v: &[Child]| -> Vec<String> { v.iter().filter_map(|c| c.name.to_str().map(str::to_string)).collect() };
    let mut dirs = names(&full);
    if dirs.len() > BELOW_ROOT_MAX {
        dirs.clear();
    }
    let notice = notice_below(root, &full, &dirs);
    dirs.extend(names(&bare));
    dirs.sort();
    let entries = dirs
        .iter()
        .flat_map(|d| {
            if_present
                .iter()
                .map(move |e| format!("{}/{}", d, e.trim_start_matches('/')))
        })
        .collect();
    // a directory without `entries` is only watched by its first components,
    // so one that holds nothing yet is not "present"
    let covered = |c: &Child| c.name.to_str().is_some_and(|n| dirs.iter().any(|d| d == n));
    let present = full
        .iter()
        .chain(&bare)
        .flat_map(|c| c.has.iter().map(move |f| (c, f)))
        .filter(|(c, f)| covered(c) || holds(c, f))
        .map(|(c, f)| std::path::Path::new(&c.name).join(f))
        .collect();
    Ok(BelowRoot {
        entries,
        notice,
        present,
    })
}

/// A notice for the directories of `found` that are not in `protected`:
/// their paths stay writable (docs/cli-sandbox.md 5.4).
fn notice_below(root: &str, found: &[Child], protected: &[String]) -> Option<String> {
    let mut hits: Vec<String> = found
        .iter()
        .filter(|c| !protected.iter().any(|p| std::ffi::OsStr::new(p) == c.name))
        .map(|c| shown(&c.name))
        .collect();
    if hits.is_empty() {
        return None;
    }
    let n = hits.len();
    hits.truncate(3);
    let one = n == 1;
    Some(format!(
        "protectHostExecuted: {}{} below the project root {} {} not protected (it covers the \
         root and up to {} directories directly below it, with names in UTF-8. Start the tool \
         inside {} to protect {})",
        hits.join(", "),
        if n > 3 {
            format!(" and {} more", n - 3)
        } else {
            String::new()
        },
        shown(root.as_ref()),
        if one { "is" } else { "are" },
        BELOW_ROOT_MAX,
        if one { "it" } else { "one" },
        if one { "it" } else { "that one" },
    ))
}

/// At most this many paths are named one per line at exit
/// (`SessionWatch::notices`); the rest are counted.
pub const NOTICE_MAX: usize = 8;

/// The check when the sandbox has exited (docs/cli-sandbox.md 5.4): paths
/// of `protectHostExecuted` that were missing at launch, so not protected,
/// and appeared while the tool ran. Detection only: a host program can run
/// one before the session ends, and a launcher killed with SIGKILL checks
/// nothing.
#[derive(Debug, Clone, Default)]
pub struct SessionWatch {
    root: String,
    /// `ReadOnly::missing` (relative to the root).
    missing: Vec<String>,
    /// The entries, relative to the root or a directory directly below it.
    entries: Vec<String>,
    /// The first components of the entries.
    firsts: Vec<String>,
    /// `<dir>/<first component>` directly below the root at launch
    /// (`BelowRoot::present`).
    below: BTreeSet<std::path::PathBuf>,
}

impl SessionWatch {
    /// At launch, with `missing` from `project_read_only` and `below` from
    /// `below_root`.
    pub fn new(
        root: &str,
        if_present: &[String],
        missing: Vec<String>,
        below: BTreeSet<std::path::PathBuf>,
    ) -> SessionWatch {
        SessionWatch {
            root: root.to_string(),
            missing,
            entries: if_present.to_vec(),
            firsts: first_components(if_present),
            below,
        }
    }

    /// The paths, relative to the root and `shown`, that exist now but did
    /// not at launch (by `lstat`: a symbolic link is not followed), or that
    /// could not be checked, and whether the directories directly below
    /// the root could be listed (`Err` with the error if not). Fails
    /// closed: a path whose directory the tool made unsearchable may be one
    /// it created, so any error but "does not exist" reports it, and so
    /// does a root the tool made unreadable. A new directory that has none
    /// of the entries (`.meta` for `.meta/config`) is not reported.
    fn check(&self) -> (BTreeMap<String, Found>, Result<(), i32>) {
        let mut out = BTreeMap::new();
        for m in &self.missing {
            match util::lstat_errno(&util::build_filename(&self.root, m)) {
                Ok(_) => {
                    // relative to the root, or to a directory below it
                    let first = m.split('/').next().unwrap_or(m);
                    let (dir, at) = match m.split_once('/') {
                        Some((d, rest)) if !self.firsts.iter().any(|f| f == first) => {
                            (std::path::Path::new(&self.root).join(d), rest)
                        }
                        _ => (std::path::PathBuf::from(&self.root), m.as_str()),
                    };
                    if let Some(f) = self.appeared_at(&dir, at) {
                        out.insert(shown(m.as_ref()), f);
                    }
                }
                Err(libc::ENOENT) => {}
                // every directory on the way was one at launch (`missing`
                // is the first missing component): one of them was replaced
                Err(libc::ENOTDIR) => {
                    let comps: Vec<&str> = m.split('/').collect();
                    let replaced = (1..comps.len()).map(|i| comps[..i].join("/")).find(|p| {
                        util::lstat_errno(&util::build_filename(&self.root, p))
                            .is_ok_and(|st| !util::is_type(&st, libc::S_IFDIR))
                    });
                    match replaced {
                        Some(p) => out.insert(shown(p.as_ref()), Found::Replaced),
                        None => out.insert(shown(m.as_ref()), Found::Unchecked(libc::ENOTDIR)),
                    };
                }
                Err(errno) => {
                    out.insert(shown(m.as_ref()), Found::Unchecked(errno));
                }
            }
        }
        let mut listed = Ok(());
        if !self.firsts.is_empty() {
            match dirs_below_with(&self.root, &self.firsts) {
                Ok(children) => {
                    for c in children {
                        for f in &c.has {
                            let p = std::path::Path::new(&c.name).join(f);
                            if self.below.contains(&p) {
                                continue;
                            }
                            let state = match c.errno {
                                Some(e) => Some(Found::Unchecked(e)),
                                None => self.appeared_at(&std::path::Path::new(&self.root).join(&c.name), f),
                            };
                            if let Some(s) = state {
                                out.entry(shown(p.as_os_str())).or_insert(s);
                            }
                        }
                    }
                }
                Err(errno) => listed = Err(errno),
            }
        }
        (out, listed)
    }

    /// What to say about `at`, which exists now in `dir` and did not at
    /// launch: the entries there, nothing if it has none.
    fn appeared_at(&self, dir: &std::path::Path, at: &str) -> Option<Found> {
        match existing(dir, at, &self.entries) {
            Ok(e) if e.is_empty() => None,
            Ok(e) => {
                let is_dir = std::fs::symlink_metadata(dir.join(at)).is_ok_and(|md| md.is_dir());
                let itself = !is_dir || e.iter().any(|x| x.trim_matches('/') == at);
                Some(Found::Appeared(if itself { vec![] } else { e }))
            }
            Err(errno) => Some(Found::Unchecked(errno)),
        }
    }

    /// The paths of `check`, sorted; `.` first when the root could not be
    /// listed.
    pub fn appeared(&self) -> Vec<String> {
        let (paths, listed) = self.check();
        listed
            .err()
            .map(|_| ".".to_string())
            .into_iter()
            .chain(paths.into_keys())
            .collect()
    }

    /// One line per path that appeared, for stderr; first the root, when
    /// it could not be listed.
    pub fn notices(&self) -> Vec<String> {
        let (all, listed) = self.check();
        let root = shown(self.root.as_ref());
        let mut out: Vec<String> = Vec::new();
        if let Err(e) = listed {
            out.push(format!(
                "the directories directly below the project root {} could not be listed when the \
                 tool exited ({}): a tool can hide a repository or .envrc it created there by \
                 making the root unreadable. Restore the permissions (chmod u+rwx {}) and inspect \
                 them before you run host programs there",
                root,
                std::io::Error::from_raw_os_error(e),
                root
            ));
        }
        out.extend(all.iter().take(NOTICE_MAX).map(|(p, found)| match found {
            Found::Appeared(has) => format!(
                "{} appeared in {} while the tool ran: it {} of protectHostExecuted, \
                 which only protects paths that exist at launch, and host programs may run \
                 code from it. Inspect it, or run those programs there inside flatnix-shell, \
                 before you run them on the host",
                p,
                root,
                if has.is_empty() {
                    "is a path".to_string()
                } else {
                    let has: Vec<String> = has.iter().map(|e| shown(e.as_ref())).collect();
                    format!("has {}, on the list", has.join(", "))
                }
            ),
            Found::Replaced => format!(
                "{} in {} was a directory at launch and is not one now: it was replaced while \
                 the tool ran, and host programs may run code from what is there now (it is on \
                 the way to a path of protectHostExecuted). Inspect it before you run them there",
                p, root
            ),
            Found::Unchecked(e) => format!(
                "{} in {} could not be checked when the tool exited ({}): it is a path of \
                 protectHostExecuted that was missing at launch, and a tool can hide one it \
                 created by making a directory on the way unsearchable. Restore the \
                 permissions and inspect it before you run host programs there",
                p,
                root,
                std::io::Error::from_raw_os_error(*e)
            ),
        }));
        if all.len() > NOTICE_MAX {
            out.push(format!(
                "{} more paths of protectHostExecuted appeared in {} while the tool ran, or could \
                 not be checked",
                all.len() - NOTICE_MAX,
                root
            ));
        }
        out
    }
}

/// What `SessionWatch::check` found at a path.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Found {
    /// It exists now and did not at launch. The entries in it, if it is a
    /// directory above them.
    Appeared(Vec<String>),
    /// A directory on the way to a path that was missing at launch is not
    /// a directory now.
    Replaced,
    /// It could not be checked: the error.
    Unchecked(i32),
}

/// A bind: the bwrap option, the source and the destination.
pub type Bind = (String, String, String);

/// One `cli.binds` entry: `~/` in `src` is the real home, in `dest` the
/// sandbox home. Returns the bind or why it is refused. The builder refuses
/// the same destinations (`refused_bind_dest` in
/// lib/mkprofile/flatnix_mkprofile/wrapcli.py).
/// `None` in the Ok case: an optional source that does not exist. `create`
/// makes the directory of a `create` entry. `homes`: as in `refuse_root`.
pub fn user_bind(
    b: &CliBind,
    home: &str,
    homes: &[String],
    sandbox_home: &str,
    runtime_dir: &str,
    create: &dyn Fn(&str),
) -> Result<Option<Bind>, String> {
    let exp = |s: &str, h: &str| match s.strip_prefix("~/") {
        Some(r) => util::build_filename(h, r),
        None => s.to_string(),
    };
    let src = exp(&b.src, home);
    let dest = util::canonicalize_filename(&exp(b.dest.as_deref().unwrap_or(&b.src), sandbox_home));
    let refuse = |real: &str| match refused_bind_source(real, homes, runtime_dir) {
        Some(why) => Err(format!("binds: source {} is {}", b.src, why)),
        None => Ok(()),
    };
    if b.create && util::lstat(&src).is_none() {
        // judged by where it would be created, before it is
        let at = super::realpath_existing_prefix(&src);
        refuse(&at)?;
        create(&src);
    }
    let Some(real) = util::realpath(&src) else {
        if b.optional {
            return Ok(None);
        }
        return Err(format!("binds: source {} does not exist", b.src));
    };
    refuse(&real)?;
    if let Some(why) = etcfiles::refused_dest(&dest, &b.mode) {
        return Err(format!("binds: destination {} is {}", dest, why));
    }
    let mut dirs = SHARED_LISTS.cli_reserved_destinations.iter();
    if is_reserved_destination(&dest) || dirs.any(|d| util::has_path_prefix(&dest, d)) {
        return Err(format!("binds: destination {} is reserved, choose another one", dest));
    }
    let opt = match (b.mode.as_str(), b.optional) {
        ("rw", false) => "--bind",
        ("rw", true) => "--bind-try",
        (_, false) => "--ro-bind",
        (_, true) => "--ro-bind-try",
    };
    Ok(Some((opt.to_string(), real, dest)))
}

/// Why a resolved cli bind source `real` is refused, or None
/// (docs/cli-sandbox.md 5.5): your home directory or above it; in or above
/// `~/.var` (the data of the sandboxes) or the runtime directory; at, under
/// or above a path of the extraBinds source rules (`system_secrets`).
/// `homes`: as in `refuse_root`.
pub fn refused_bind_source(real: &str, homes: &[String], runtime_dir: &str) -> Option<String> {
    let mut bad = vec![(runtime_dir.to_string(), "the runtime directory".to_string())];
    for home in homes {
        if util::has_path_prefix(home, real) {
            return Some("your home directory or above it".into());
        }
        bad.push((util::build_filename(home, ".var"), "sandbox data".to_string()));
    }
    for s in &SHARED_LISTS.system_secrets {
        for p in std::iter::once(s.to_string()).chain(util::realpath(s)) {
            bad.push((p, "never bound".to_string()));
        }
    }
    for (bad, what) in &bad {
        if util::has_path_prefix(real, bad) {
            return Some(format!("in {} ({})", bad, what));
        }
        // a directory above it shows it too (/run, /run/user, /nix, /tmp)
        if util::has_path_prefix(bad, real) {
            return Some(format!("above {} ({})", bad, what));
        }
    }
    None
}

/// Where the source of the bind `b` leads now, or None if it does not exist.
/// This is the answer that counts: a link can have changed since `user_bind`
/// looked at it. `homes`: as in `refuse_root`, `store_ok`: as in
/// `bind_sources`.
fn source_now(
    b: &CliBind,
    homes: &[String],
    ex: &Exports,
    h: &Host,
    store_ok: &dyn Fn(&str) -> Result<(), String>,
) -> util::Result<Option<String>> {
    let src = expand_bind_path(&b.src, h, false);
    let mode = if b.mode == "rw" {
        FsMode::ReadWrite
    } else {
        FsMode::ReadOnly
    };
    let check = |r: &str, app_made: bool| {
        if let Some(why) = refused_bind_source(r, homes, &h.real_rt) {
            return Err(format!("it is {}", why));
        }
        if app_made {
            store_ok(r)
        } else {
            Ok(())
        }
    };
    match ex.source(&src, mode, true, &check) {
        Ok(s) => Ok(Some(s.path)),
        Err(ExportError::NotFound(_)) => Ok(None),
        Err(e) => Err(Error::usage(format!(
            "binds: source {}: {}",
            b.src,
            bind_refusal(&e, h)
        ))),
    }
}

/// The `binds` of a tool whose sandbox has its home at `sandbox_home`, each
/// with its bind from the real path of its source, which was checked. An
/// optional one without its source is left out.
/// `store_ok`: whether a link that the tool may have made can lead to this
/// store path.
pub(super) fn bind_sources<'a>(
    binds: &'a [CliBind],
    sandbox_home: &str,
    ex: &Exports,
    h: &Host,
    store_ok: &dyn Fn(&str) -> Result<(), String>,
) -> util::Result<Vec<(&'a CliBind, Bind)>> {
    let mut resolved = Vec::new();
    let homes = homes_real(h);
    for b in binds {
        let create = |s: &str| {
            if let Err(e) = ex.create_dir(s, 0o700) {
                crate::debug(&format!("Unable to create directory {}: {}", s, e));
            }
        };
        match user_bind(b, &h.home, &homes, sandbox_home, &h.real_rt, &create).map_err(Error::usage)? {
            // bound where the checked links lead
            Some((opt, _, dest)) => match source_now(b, &homes, ex, h, store_ok)? {
                Some(path) => resolved.push((b, (opt, path, dest))),
                None if b.optional => {}
                None => return Err(Error::usage(format!("binds: source {} does not exist", b.src))),
            },
            None => crate::debug(&format!("optional bind {} does not exist", b.src)),
        }
    }
    Ok(resolved)
}

/// The `readOnly` paths of a `binds` entry (docs/cli-sandbox.md 5.5): the
/// walk of `projectReadOnly` below the bind's source `real` (a realpath),
/// with the mounts at the bind's destination `dest`. Every path is made
/// read-only, a missing one is masked, the directories above it become
/// mount points, and a symbolic link on the way refuses the launch.
pub fn bind_read_only(b: &CliBind, real: &str, dest: &str) -> Result<Vec<Mount>, String> {
    if b.read_only.is_empty() {
        return Ok(vec![]);
    }
    if b.mode != "rw" {
        return Err(format!(
            "binds: {}: readOnly needs mode \"rw\" (a read-only bind is read-only as a whole)",
            b.src
        ));
    }
    if !util::is_dir(real) {
        return Err(format!("binds: {}: readOnly needs a directory as the source", b.src));
    }
    let what = format!("binds ({}) readOnly", b.src);
    Ok(project_read_only(real, &b.read_only, &[], &what)?
        .mounts
        .into_iter()
        .map(|m| m.rebased(real, dest))
        .collect())
}

/// The mounts on top of a read-write mount of the directory `real` (a
/// realpath) at `dest`, all in one order (docs/cli-sandbox.md 5.5):
///
/// * `own`: its `readOnly` paths (`bind_read_only`).
/// * `project`: the protected paths of the project at `root`
///   (`project_read_only`), where the mount shows them again because it
///   holds the project or a directory in it. The directories from `real`
///   down to the root become mount points too: the tool could otherwise
///   move the project aside and put a directory of its own there.
/// * The directories above each of `hidden`, the directories the launcher
///   masks after these mounts (relative to `real`), as mount points for the
///   same reason.
///
/// Every directory comes before what is below it, for a later mount covers
/// an earlier one. For the same reason nothing is mounted at or below a
/// read-only path again.
pub fn bind_mounts(
    own: Vec<Mount>,
    project: &[Mount],
    root: &str,
    hidden: &[String],
    real: &str,
    dest: &str,
) -> Vec<Mount> {
    let at = |rel: &str, ro: bool| Mount::At {
        path: util::build_filename(dest, rel),
        rel: rel.to_string(),
        ro,
    };
    let above = |rel: &str| -> Vec<Mount> { rel.match_indices('/').map(|(i, _)| at(&rel[..i], false)).collect() };
    let mut all = own;
    for rel in hidden {
        all.extend(above(rel));
    }
    if let (false, Some(rel)) = (project.is_empty(), super::relative_below(root, real)) {
        all.extend(above(rel));
        all.push(at(rel, false));
    }
    all.extend(project.iter().filter_map(|m| {
        let rel = super::relative_below(m.path(), real)?;
        Some(match m {
            Mount::At { ro, .. } => at(rel, *ro),
            Mount::EmptyRo { .. } => Mount::EmptyRo {
                path: util::build_filename(dest, rel),
            },
        })
    }));
    // component order, and for one path the read-only mount first
    let writable = |m: &Mount| matches!(m, Mount::At { ro: false, .. });
    all.sort_by(|a, b| {
        a.path()
            .split('/')
            .cmp(b.path().split('/'))
            .then(writable(a).cmp(&writable(b)))
    });
    let mut out: Vec<Mount> = Vec::new();
    for m in all {
        let covered = out
            .iter()
            .any(|o| m.path() == o.path() || (!writable(o) && util::has_path_prefix(m.path(), o.path())));
        if !covered {
            out.push(m);
        }
    }
    out
}

/// `readOnly` of a `binds` entry (docs/cli-sandbox.md 5.5) protects its
/// paths below the bind's destination only. A host directory that the
/// sandbox can also write through another mount (the project root, another
/// read-write bind, a filesystem grant) would stay writable there, so the
/// launch is refused when a protected path `protected` (host paths, below
/// the bind's realpath) is at, above or below a writable source in
/// `writable` (realpath, what it is).
pub fn bind_read_only_overlap(bind: &str, protected: &[String], writable: &[(String, String)]) -> Result<(), String> {
    for p in protected {
        if let Some((w, what)) = writable
            .iter()
            .find(|(w, _)| util::has_path_prefix(p, w) || util::has_path_prefix(w, p))
        {
            return Err(format!(
                "binds {}: read-only path {} is also writable in the sandbox through {} ({}), \
                 refusing to start (the path could not be protected)",
                bind, p, w, what
            ));
        }
    }
    Ok(())
}

/// The entry that `nix_path` falls back to: the flake registry's nixpkgs.
const NIX_PATH_DEFAULT: &str = "nixpkgs=flake:nixpkgs";

/// Where a Nix without `NIX_PATH` and `nix-path` looks for root's channels.
const ROOT_CHANNELS: &str = "/nix/var/nix/profiles/per-user/root/channels";

/// The entries of a `NIX_PATH`, split where Nix splits them: a `:` in a URL,
/// or in `flake:` and `channel:`, does not end one.
fn split_nix_path(v: &str) -> Vec<&str> {
    const URLS: [&str; 7] = ["http", "https", "file", "channel", "git", "s3", "ssh"];
    let mut out = Vec::new();
    let mut rest = v;
    while !rest.is_empty() {
        let mut end = rest.find(':').unwrap_or(rest.len());
        let value = rest[..end].rfind('=').map_or(0, |i| i + 1);
        let scheme = &rest[value..end];
        let after = &rest[end..];
        if after.len() > 1
            && (["flake", "channel"].contains(&scheme) || URLS.contains(&scheme) && after.starts_with("://"))
        {
            end += 1 + after[1..].find(':').unwrap_or(after.len() - 1);
        }
        if end > 0 {
            out.push(&rest[..end]);
        }
        rest = rest.get(end + 1..).unwrap_or("");
    }
    out
}

/// Whether `s` is a name, and not a path (`.`, `..`) or a part of a URL.
fn is_plain_name(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_alphanumeric())
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// `NIX_PATH` for a sandbox with `nixDaemon` (docs/cli-sandbox.md 5.9), from
/// the host's value `host`, and the entries of it that were left out. Kept
/// are the entries that work inside and tell the tool nothing new:
///
/// * a path that `realpath` leads into the store, as that store path. The
///   sandbox has the whole store, but neither the home directory nor the
///   profiles that hold channels.
/// * a name in the flake registry (`flake:nixpkgs`) or a channel's name.
///
/// Another path or URL is left out: it can name a private directory or hold
/// a token. If nothing names `nixpkgs` then, the registry's comes last. An
/// empty value stays empty, as on the host. Without a value Nix looks in
/// `nix.conf`, which the sandbox has: `conf_sets_it` keeps that, else root's
/// channels are looked up as Nix does. The value is only a search path of
/// the evaluator in the sandbox, so it binds and grants nothing.
pub fn nix_path(
    host: Option<&str>,
    conf_sets_it: bool,
    realpath: &dyn Fn(&str) -> Option<String>,
) -> (Option<String>, Vec<String>) {
    let default;
    let host = match host {
        Some(v) => v,
        None if conf_sets_it => return (None, vec![]),
        None => {
            default = format!("nixpkgs={0}/nixpkgs:{0}", ROOT_CHANNELS);
            &default
        }
    };
    if host.is_empty() {
        return (Some(String::new()), vec![]);
    }
    let (mut kept, mut dropped) = (Vec::new(), Vec::new());
    for e in split_nix_path(host) {
        let (name, value) = e.split_once('=').map_or(("", e), |(n, v)| (n, v));
        let inside = if value.starts_with('/') {
            realpath(value).filter(|r| util::store_root(r).is_some() && !r.contains([':', '=']))
        } else if let Some(id) = value.strip_prefix("flake:") {
            let mut parts = id.splitn(2, '/');
            (parts.next().is_some_and(is_plain_name) && parts.next().map_or(true, is_plain_name))
                .then(|| value.to_string())
        } else {
            value
                .strip_prefix("channel:")
                .is_some_and(is_plain_name)
                .then(|| value.to_string())
        };
        match inside {
            Some(v) if name.is_empty() => kept.push(v),
            Some(v) => kept.push(format!("{}={}", name, v)),
            None => dropped.push(e.to_string()),
        }
    }
    if !kept.iter().any(|e| e.starts_with("nixpkgs=")) {
        kept.push(NIX_PATH_DEFAULT.into());
    }
    (Some(kept.join(":")), dropped)
}

/// The entries that `nix_path` left out, as a message may name them: a plain
/// name, or only their number. Nix splits a URL at its colons, so what
/// follows one can be the rest of it, and `TOKEN=` looks like a name.
pub fn nix_path_names(dropped: &[String]) -> String {
    let mut names: Vec<String> = Vec::new();
    let (mut unnamed, mut after_url) = (0, false);
    for e in dropped {
        let (name, value) = e.split_once('=').unwrap_or(("", e));
        if is_plain_name(name) && !after_url {
            names.push(name.to_string());
        } else {
            unnamed += 1;
        }
        after_url |= !value.starts_with(['/', '.']);
    }
    if unnamed > 0 {
        names.push(format!("{} without a name", unnamed));
    }
    names.join(", ")
}

/// Whether one of the host's Nix configuration files `files` sets
/// `nix-path`.
pub fn nix_conf_sets_path(files: &[(String, String)]) -> bool {
    files
        .iter()
        .filter_map(|(real, _)| std::fs::read_to_string(real).ok())
        .any(|t| {
            t.lines()
                .filter_map(|l| l.split_once('='))
                .any(|(k, _)| matches!(k.trim(), "nix-path" | "extra-nix-path"))
        })
}

/// The terminal database (docs/cli-sandbox.md 5.6): the `share/terminfo`
/// directories of the packages that `TERMINFO_DIRS` (typically a profile's
/// `share/terminfo`, a farm of links into the store) points at. Only those
/// directories are bound, never a profile. Returns the directories in
/// order.
pub fn terminfo_dirs(terminfo_dirs: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let add = |d: String, out: &mut Vec<String>| {
        if !out.contains(&d) {
            out.push(d);
        }
    };
    let mut budget = 20000usize;
    for entry in terminfo_dirs.split(':').filter(|e| e.starts_with('/')) {
        let Some(real) = util::realpath(entry).filter(|r| util::is_dir(r)) else {
            continue;
        };
        // The directory itself (a package's share/terminfo, or a profile's
        // farm of links into packages): links at depth 1 (letter
        // directories) or 2 (entries) lead to the packages; a regular entry
        // means the directory holds entries of its own (in the store only).
        let own = package_terminfo(&real);
        let Ok(rd) = std::fs::read_dir(&real) else { continue };
        let mut subs: Vec<String> = rd
            .flatten()
            .filter_map(|e| e.path().to_str().map(str::to_string))
            .collect();
        subs.sort();
        for s in subs {
            budget = budget.saturating_sub(1);
            if budget == 0 {
                return out;
            }
            if let Some(d) = link_target_terminfo(&s) {
                add(d, &mut out);
                continue;
            }
            let Ok(rd2) = std::fs::read_dir(&s) else { continue };
            for e in rd2.flatten() {
                budget = budget.saturating_sub(1);
                if budget == 0 {
                    return out;
                }
                let Some(ep) = e.path().to_str().map(str::to_string) else {
                    continue;
                };
                if let Some(d) = link_target_terminfo(&ep) {
                    add(d, &mut out);
                } else if let Some(d) = own.as_ref().filter(|_| util::is_regular(&ep)) {
                    if real == *d {
                        add(d.clone(), &mut out);
                    }
                }
            }
        }
    }
    out
}

/// `<store root>/share/terminfo` if `real` is (inside) one.
fn package_terminfo(real: &str) -> Option<String> {
    let root = util::store_root(real)?;
    let d = format!("{}/share/terminfo", root);
    util::has_path_prefix(real, &d).then_some(d)
}

fn link_target_terminfo(p: &str) -> Option<String> {
    let st = util::lstat(p)?;
    if !util::is_type(&st, libc::S_IFLNK) {
        return None;
    }
    let real = util::realpath(p)?;
    package_terminfo(&real).filter(|d| util::is_dir(d))
}

/// The caller's `PATH` entries that are store directories themselves
/// (`inheritPath`): a `nix shell`/`nix develop` environment, never a
/// profile such as /run/current-system/sw/bin.
pub fn inherited_path(path: &str) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    for e in path.split(':') {
        if util::store_root(e).is_none() || e.contains("/../") || e.ends_with("/..") {
            continue;
        }
        if util::realpath(e).as_deref() == Some(e) && util::is_dir(e) && !v.iter().any(|x| x == e) {
            v.push(e.to_string());
        }
    }
    v
}

// ---------------------------------------------------------------------------
// SHA-256 (FIPS 180-4), for the per-project home name.

pub fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5, 0xd807aa98,
        0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786,
        0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8,
        0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13,
        0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819,
        0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a,
        0x5b9cca4f, 0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];
    let mut msg = data.to_vec();
    let bits = (data.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bits.to_be_bytes());
    for chunk in msg.chunks(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([chunk[4 * i], chunk[4 * i + 1], chunk[4 * i + 2], chunk[4 * i + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let mut a = h;
        for i in 0..64 {
            let s1 = a[4].rotate_right(6) ^ a[4].rotate_right(11) ^ a[4].rotate_right(25);
            let ch = (a[4] & a[5]) ^ (!a[4] & a[6]);
            let t1 = a[7]
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a[0].rotate_right(2) ^ a[0].rotate_right(13) ^ a[0].rotate_right(22);
            let maj = (a[0] & a[1]) ^ (a[0] & a[2]) ^ (a[1] & a[2]);
            let t2 = s0.wrapping_add(maj);
            a = [
                t1.wrapping_add(t2),
                a[0],
                a[1],
                a[2],
                a[3].wrapping_add(t1),
                a[4],
                a[5],
                a[6],
            ];
        }
        for i in 0..8 {
            h[i] = h[i].wrapping_add(a[i]);
        }
    }
    let mut out = [0u8; 32];
    for i in 0..8 {
        out[4 * i..4 * i + 4].copy_from_slice(&h[i].to_be_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::{CliHome, CliProject};

    /// A temporary directory (its real path), removed when dropped.
    struct Tmp(String);

    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    impl std::ops::Deref for Tmp {
        type Target = String;
        fn deref(&self) -> &String {
            &self.0
        }
    }

    impl std::fmt::Display for Tmp {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str(&self.0)
        }
    }

    impl AsRef<std::path::Path> for Tmp {
        fn as_ref(&self) -> &std::path::Path {
            self.0.as_ref()
        }
    }

    fn tmp(tag: &str) -> Tmp {
        let d = std::env::temp_dir().join(format!("flatnix-cli-{}-{}", tag, std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Tmp(util::realpath(d.to_str().unwrap()).unwrap())
    }

    /// `below_root` as (entries, notice).
    fn below_of(root: &str, list: &[String]) -> (Vec<String>, Option<String>) {
        let b = below_root(root, list).unwrap();
        (b.entries, b.notice)
    }

    /// `SessionWatch::new` with the directories below the root as they are
    /// now.
    fn watch(root: &str, list: &[String], missing: Vec<String>) -> SessionWatch {
        SessionWatch::new(root, list, missing, below_root(root, list).unwrap().present)
    }

    fn cli(mode: &str, path: Option<&str>, markers: &[&str]) -> Cli {
        Cli {
            name: "t".into(),
            home: CliHome::default(),
            project: CliProject {
                mode: mode.into(),
                path: path.map(str::to_string),
                root_markers: markers.iter().map(|s| s.to_string()).collect(),
                read_only: vec![],
                read_only_if_present: vec![],
            },
            session_bus: false,
            nix_store: "closure".into(),
            nix_daemon: false,
            nix_daemon_trust: None,
            nix_daemon_proxy: None,
            user_namespaces: false,
            inherit_path: false,
            shell: "/nix/store/0123456789abcdfghijklmnpqrsvwxyz-bash/bin/bash".into(), // pragma: allowlist secret
            binds: vec![],
        }
    }

    #[test]
    fn sha256_vectors() {
        let hex = |d: [u8; 32]| d.iter().map(|b| format!("{:02x}", b)).collect::<String>();
        assert_eq!(
            hex(sha256(b"")),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855" // pragma: allowlist secret
        );
        assert_eq!(
            hex(sha256(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad" // pragma: allowlist secret
        );
        assert_eq!(
            hex(sha256(&[b'a'; 1000])),
            "41edece42d63e8d9bf515a9ba6932e1c20cbc9f5a5d134645adb5db1b9737ea3" // pragma: allowlist secret
        );
    }

    #[test]
    fn private_home_names() {
        assert_eq!(private_home_rel("agent", false, "/home/u/p"), ".var/cli/agent");
        let p = private_home_rel("agent", true, "/home/u/my proj");
        assert!(p.starts_with(".var/cli/agent/by-project/"), "{}", p);
        assert!(p.ends_with("-my_proj"), "{}", p);
        assert_eq!(p.len(), ".var/cli/agent/by-project/".len() + 16 + 1 + 7);
        assert_ne!(p, private_home_rel("agent", true, "/home/v/my proj"));
        // a dot-only basename cannot climb out
        assert!(!private_home_rel("a", true, "/x/..").contains("/.."));
    }

    #[test]
    fn c1_refusals() {
        let rt = "/run/user/1000";
        // $HOME, and the home of the user database when it is another one
        let h = &["/home/u".to_string(), "/srv/pw/u".to_string()];
        for bad in [
            "/",
            "/home",
            "/home/u",
            "/home/u/.var",
            "/home/u/.var/cli/agent",
            "/home/u/.var/app/x/y",
            "/srv/pw",
            "/srv/pw/u",
            "/srv/pw/u/.var/cli/agent",
            "/nix/store/abc",
            "/etc/nixos",
            "/run/user/1000/x",
            "/proc/1",
            "/usr/src",
        ] {
            assert!(refuse_root(bad, h, rt, &[]).is_some(), "{}", bad);
        }
        for ok in ["/home/u/src/p", "/srv/p", "/srv/pw/u/p", "/tmp/p", "/home/u/.variable"] {
            assert_eq!(refuse_root(ok, h, rt, &[]), None, "{}", ok);
        }
        // the hidden directories: at, in or above one is refused
        let hidden = [
            "/home/u/.local/share/flatnix/overrides".to_string(),
            "/home/u/.local/share/flatpak".to_string(),
        ];
        for bad in [
            "/home/u/.local",
            "/home/u/.local/share",
            "/home/u/.local/share/flatnix",
            "/home/u/.local/share/flatnix/overrides",
            "/home/u/.local/share/flatnix/overrides/x",
            "/home/u/.local/share/flatpak/db",
        ] {
            assert!(refuse_root(bad, h, rt, &hidden).is_some(), "{}", bad);
        }
        for ok in ["/home/u/src/p", "/home/u/.local/share/p", "/home/u/.local/bin"] {
            assert_eq!(refuse_root(ok, h, rt, &hidden), None, "{}", ok);
        }
    }

    #[test]
    fn c1_shared_directories() {
        use std::os::unix::fs::PermissionsExt;
        let d = tmp("shared");
        let set = |p: &str, m: u32| std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).unwrap();
        for sub in ["own/sub", "sticky", "open", "holder/tmp", "linker"] {
            std::fs::create_dir_all(format!("{}/{}", d, sub)).unwrap();
        }
        set(&format!("{}/sticky", d), 0o1777);
        set(&format!("{}/open", d), 0o777);
        set(&format!("{}/holder/tmp", d), 0o1777);
        // a link to a shared directory is not one (only real entries count)
        std::os::unix::fs::symlink(format!("{}/sticky", d), format!("{}/linker/t", d)).unwrap();
        let refused = |rel: &str| {
            let p = format!("{}/{}", d, rel);
            refuse_shared_root(&open_root(&p).unwrap(), &p)
        };
        assert_eq!(refused("own"), None);
        assert_eq!(refused("linker"), None);
        assert!(refused("sticky").unwrap().contains("every user can write"));
        assert!(refused("open").unwrap().contains("every user can write"));
        let w = refused("holder").unwrap();
        assert!(w.contains(&format!("{}/holder/tmp", d)), "{}", w);
        set(&format!("{}/sticky", d), 0o755);
        set(&format!("{}/open", d), 0o755);
        set(&format!("{}/holder/tmp", d), 0o755);
    }

    #[test]
    fn root_opened_once() {
        let d = tmp("swap");
        std::fs::create_dir_all(format!("{}/mono/pkg", d)).unwrap();
        std::fs::create_dir_all(format!("{}/elsewhere", d)).unwrap();
        let pkg = format!("{}/mono/pkg", d);
        let fd = open_root(&pkg).unwrap();
        opened_as(&fd, &pkg).unwrap();
        // the directory moved away and a link took its place: the fd still
        // is the directory that was checked, and it no longer opens as pkg
        std::fs::rename(&pkg, format!("{}/mono/pkg.old", d)).unwrap();
        std::os::unix::fs::symlink(format!("{}/elsewhere", d), &pkg).unwrap();
        let e = opened_as(&fd, &pkg).unwrap_err();
        assert!(e.contains("replaced"), "{}", e);
        // opening the path now leads elsewhere, which is refused
        assert!(open_root(&pkg).unwrap_err().contains("replaced"));
        assert!(open_root(&format!("{}/missing", d)).is_err());
    }

    #[test]
    fn project_root_search() {
        let d = tmp("root");
        std::fs::create_dir_all(format!("{}/repo/.marker", d)).unwrap();
        std::fs::create_dir_all(format!("{}/repo/sub/deep", d)).unwrap();
        std::fs::write(format!("{}/repo2-file-marker", d), "").unwrap();
        std::fs::create_dir_all(format!("{}/plain/x", d)).unwrap();
        // default: the working directory, whatever is above it
        let c = cli("cwd", None, &[]);
        let p = resolve_project(&c, None, &format!("{}/repo/sub/deep", d), None).unwrap();
        assert_eq!(p.root, format!("{}/repo/sub/deep", d));
        assert!(p.notice.is_none());
        // root markers the user set: the nearest ancestor that has one
        let c = cli("cwd", None, &["nothing", ".marker"]);
        let p = resolve_project(&c, None, &format!("{}/repo/sub/deep", d), None).unwrap();
        assert_eq!(p.root, format!("{}/repo", d));
        assert_eq!(p.chdir, format!("{}/repo/sub/deep", d));
        assert!(p.notice.is_none());
        // no marker: the cwd, with a notice (the temp dir has none above)
        let p = resolve_project(&c, None, &format!("{}/plain/x", d), None).unwrap();
        if find_marked_root(&d, &c.project.root_markers).is_none() {
            assert_eq!(p.root, format!("{}/plain/x", d));
            assert!(p.notice.as_deref().unwrap().contains(".marker"), "{:?}", p.notice);
        }
        // fixed path: chdir to it when the cwd is elsewhere
        let pp = format!("{}/repo", d);
        let p = resolve_project(&cli("path", Some(&pp), &[]), None, &format!("{}/plain", d), None).unwrap();
        assert_eq!((p.root.as_str(), p.chdir.as_str()), (pp.as_str(), pp.as_str()));
        // --project wins, relative to the cwd
        let p = resolve_project(&c, Some("plain"), &d, None).unwrap();
        assert_eq!(p.root, format!("{}/plain", d));
        assert!(resolve_project(&c, Some("missing"), &d, None).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn planted_links_cannot_choose_the_project() {
        // a link the tool plants in its project (`notes -> ~/.ssh`) must not
        // make ~/.ssh the next project when the user later works in `notes`
        let d = tmp("link");
        std::fs::create_dir_all(format!("{}/secret", d)).unwrap();
        std::fs::create_dir_all(format!("{}/proj/real-docs", d)).unwrap();
        std::os::unix::fs::symlink(format!("{}/secret", d), format!("{}/proj/notes", d)).unwrap();
        std::os::unix::fs::symlink("real-docs", format!("{}/proj/docs", d)).unwrap();
        let notes = format!("{}/proj/notes", d);
        let secret = format!("{}/secret", d);
        assert_eq!(escaping_link(&notes), Some((notes.clone(), secret.clone())));
        assert_eq!(escaping_link(&format!("{}/proj/docs", d)), None);
        assert_eq!(escaping_link(&format!("{}/proj", d)), None);
        for c in [cli("cwd", None, &[]), cli("cwd", None, &[".marker"])] {
            // getcwd() is the target, $PWD the link
            let e = resolve_project(&c, None, &secret, Some(&notes)).unwrap_err();
            assert!(e.contains("symbolic link"), "{}", e);
            // the real path itself, or a stale $PWD, is fine
            assert_eq!(resolve_project(&c, None, &secret, Some(&secret)).unwrap().root, secret);
            assert_eq!(resolve_project(&c, None, &secret, Some("/")).unwrap().root, secret);
            assert_eq!(resolve_project(&c, None, &secret, None).unwrap().root, secret);
            // a link that stays in its directory
            let p = resolve_project(
                &c,
                None,
                &format!("{}/proj/real-docs", d),
                Some(&format!("{}/proj/docs", d)),
            );
            assert!(p.is_ok(), "{:?}", p);
            // --project / flatnix-shell DIR through the link
            assert!(resolve_project(&c, Some(&notes), &d, None).is_err());
            assert!(resolve_project(&c, Some("proj/notes"), &d, None).is_err());
            // `..` after the link is resolved by the kernel, not lexically
            assert!(resolve_project(&c, Some("proj/notes/../secret"), &d, None).is_err());
            assert!(resolve_project(&c, Some("./proj/../secret"), &d, None).is_ok());
            assert_eq!(resolve_project(&c, Some(&secret), &d, None).unwrap().root, secret);
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn read_only_project_paths() {
        let d = tmp("ro");
        std::fs::write(format!("{}/.envrc", d), "x").unwrap();
        std::fs::create_dir_all(format!("{}/meta/hooks", d)).unwrap();
        std::fs::write(format!("{}/meta/config", d), "x").unwrap();
        std::fs::write(format!("{}/file", d), "x").unwrap();
        let at = |rel: &str, ro: bool| Mount::At {
            rel: rel.into(),
            path: format!("{}/{}", d, rel),
            ro,
        };
        let empty = |rel: &str| Mount::EmptyRo {
            path: format!("{}/{}", d, rel),
        };
        let e = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let m = project_read_only(
            &d,
            &e(&[
                ".envrc",
                "meta/config",
                "meta/hooks",
                "meta/missing",
                "new/deeper/x",
                "file/below",
            ]),
            &[],
            "projectReadOnly",
        )
        .unwrap()
        .mounts;
        assert_eq!(
            m,
            vec![
                at(".envrc", true),
                // a file where a directory is expected: the file
                at("file", true),
                // the directory above protected paths: a mount point
                at("meta", false),
                at("meta/config", true),
                at("meta/hooks", true),
                empty("meta/missing"),
                // the first missing component is masked
                empty("new"),
            ]
        );
        // a protected directory covers what is below it; nothing below it
        // is ever bound read-write again
        let m = project_read_only(
            &d,
            &e(&["meta/hooks/x/y", "meta", "meta/config"]),
            &[],
            "projectReadOnly",
        )
        .unwrap()
        .mounts;
        assert_eq!(m, vec![at("meta", true)]);
        // if present: an existing path as above, a missing one (or one
        // below a missing directory) gets no mount, not even the
        // directories above it; a path in both lists is masked
        let r = project_read_only(
            &d,
            &e(&["both", "masked/deeper"]),
            &e(&[
                ".envrc",
                "meta/hooks",
                "meta/missing",
                "new/x",
                "file/below",
                "both",
                "masked/y",
                "new/z",
            ]),
            "projectReadOnly",
        )
        .unwrap();
        assert_eq!(
            r.mounts,
            vec![
                at(".envrc", true),
                empty("both"),
                at("file", true),
                empty("masked"),
                at("meta", false),
                at("meta/hooks", true),
            ]
        );
        // the missing ones, by their first missing component, once each;
        // not a masked one (the mask leaves a directory on the host)
        assert_eq!(r.missing, e(&["meta/missing", "new"]));
        let r = project_read_only(&d, &[], &e(&["meta/missing", "nothing"]), "projectReadOnly").unwrap();
        assert_eq!(r.mounts, vec![]);
        assert_eq!(r.missing, e(&["meta/missing", "nothing"]));
        // a symbolic link on the way refuses the launch
        std::os::unix::fs::symlink("/etc", format!("{}/link", d)).unwrap();
        std::os::unix::fs::symlink("meta", format!("{}/inner", d)).unwrap();
        for bad in ["link", "link/passwd", "inner/config"] {
            let r = project_read_only(&d, &e(&[bad]), &[], "projectReadOnly");
            assert!(
                r.as_ref().is_err_and(|e| e.contains("symbolic link")),
                "{} {:?}",
                bad,
                r
            );
            // also when only protected if present: a link exists. The
            // tool may have planted it, so that comes first, then how to
            // drop the entry
            let m = project_read_only(&d, &[], &e(&[bad]), "projectReadOnly").unwrap_err();
            let link = format!("{}/{} is a symbolic link", d, bad.split('/').next().unwrap());
            for want in [link.as_str(), "protectHostExecuted", "planted", "remove it"] {
                assert!(m.contains(want), "{}: {} {}", bad, want, m);
            }
            assert!(
                m.contains(&format!("If you made the link, drop {} from protectHostExecuted", bad)),
                "{}",
                m
            );
        }
        // every entry that the link is on the way to, by its name in the
        // option: at the root, and in a directory below it
        let own = e(&["inner/config", "inner/hooks", "other"]);
        let m = project_read_only(&d, &[], &own, "projectReadOnly").unwrap_err();
        assert!(m.contains(&format!("{}/inner is a symbolic link", d)), "{}", m);
        assert!(
            m.contains("drop inner/config, inner/hooks from protectHostExecuted"),
            "{}",
            m
        );
        std::fs::remove_file(format!("{}/inner", d)).unwrap();
        std::fs::create_dir(format!("{}/sub", d)).unwrap();
        std::os::unix::fs::symlink("elsewhere", format!("{}/sub/inner", d)).unwrap();
        let both = [own.clone(), own.iter().map(|o| format!("sub/{}", o)).collect()].concat();
        let m = project_read_only(&d, &[], &both, "projectReadOnly").unwrap_err();
        assert!(m.contains(&format!("{}/sub/inner is a symbolic link", d)), "{}", m);
        assert!(
            m.contains("drop inner/config, inner/hooks from protectHostExecuted"),
            "{}",
            m
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A directory the tool made unsearchable (chmod 000 .git) is not
    /// "missing": the launch is refused instead of dropping the protection of
    /// everything below it.
    #[test]
    fn unsearchable_directory_refuses() {
        use std::os::unix::fs::PermissionsExt;
        // SAFETY: geteuid has no preconditions.
        if unsafe { libc::geteuid() } == 0 {
            crate::test_skip("root searches any directory");
            return;
        }
        let d = tmp("eacces");
        std::fs::create_dir_all(format!("{}/.git/hooks", d)).unwrap();
        std::fs::write(format!("{}/.git/config", d), "x").unwrap();
        let git = format!("{}/.git", d);
        std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o000)).unwrap();
        let e = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        for (ro, present) in [
            (vec![], vec![".git/config", ".git/hooks"]),
            (vec![".git/config"], vec![]),
        ] {
            let r = project_read_only(&d, &e(&ro), &e(&present), "projectReadOnly");
            assert!(
                r.as_ref()
                    .is_err_and(|m| m.contains("cannot check") && m.contains("mode 0")),
                "{:?}",
                r
            );
        }
        std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(project_read_only(&d, &[], &e(&[".git/config", ".git/hooks"]), "x").is_ok());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The notice names every directory below the root with something to
    /// protect that is not protected, whatever the root has.
    #[test]
    fn unprotected_below_notice() {
        let d = tmp("below");
        for sub in ["a/.meta", "b", "c/.meta"] {
            std::fs::create_dir_all(format!("{}/{}", d, sub)).unwrap();
        }
        std::fs::write(format!("{}/b/.rc", d), "x").unwrap();
        let e = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let firsts = e(&[".meta", ".rc"]);
        let found = dirs_below_with(&d, &firsts).unwrap();
        // none protected: all three are named
        let n = notice_below(&d, &found, &[]).unwrap();
        assert!(
            n.contains(": a, b, c below") && n.contains(d.as_str()) && n.contains("are not"),
            "{}",
            n
        );
        // no directory below has anything
        assert!(dirs_below_with(&d, &e(&[".other"])).unwrap().is_empty());
        assert_eq!(notice_below(&d, &[], &[]), None);
        // one hit
        let n = notice_below(&d, &dirs_below_with(&d, &e(&[".rc"])).unwrap(), &[]).unwrap();
        assert!(
            n.contains(": b below the project root") && n.contains("is not"),
            "{}",
            n
        );
        // the protected ones are not named
        let n = notice_below(&d, &found, &e(&["a", "c"])).unwrap();
        assert!(
            n.contains(": b below") && !n.contains("a, ") && !n.contains("c "),
            "{}",
            n
        );
        assert_eq!(notice_below(&d, &found, &e(&["a", "b", "c"])), None);
        // a link below the root is not followed
        std::os::unix::fs::symlink(format!("{}/a", d), format!("{}/link", d)).unwrap();
        let n = notice_below(&d, &dirs_below_with(&d, &firsts).unwrap(), &[]).unwrap();
        assert!(!n.contains("link"), "{}", n);
        // what the root has does not matter; the root's own .meta is one of
        // the protected paths, not a directory below the root
        std::fs::write(format!("{}/.rc", d), "x").unwrap();
        std::fs::create_dir_all(format!("{}/.meta/.rc", d)).unwrap();
        let n = notice_below(&d, &dirs_below_with(&d, &firsts).unwrap(), &[]).unwrap();
        assert!(n.contains(": a, b, c below") && !n.contains(".meta"), "{}", n);
        // below the cap, every one is protected: no notice
        assert_eq!(below_of(&d, &e(&[".meta/config", ".meta/hooks", ".rc"])).1, None);
    }

    /// A directory of checkouts as the project: every directory directly
    /// below the root that has the first component of an entry gets the
    /// entries as the root does, existing paths only.
    #[test]
    fn below_root_protection() {
        let d = tmp("belowro");
        for sub in ["a/.git/hooks", "b", "c/src", "w"] {
            std::fs::create_dir_all(format!("{}/{}", d, sub)).unwrap();
        }
        std::fs::write(format!("{}/a/.git/config", d), "x").unwrap();
        std::fs::write(format!("{}/b/.envrc", d), "x").unwrap();
        std::fs::write(format!("{}/.envrc", d), "x").unwrap();
        // a linked worktree or submodule: `.git` is a file
        std::fs::write(format!("{}/w/.git", d), "gitdir: x\n").unwrap();
        // a link below the root is not followed
        std::os::unix::fs::symlink(format!("{}/a", d), format!("{}/link", d)).unwrap();
        let e = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let list = e(&[".git/config", ".git/hooks", ".envrc"]);
        let (below, notice) = below_of(&d, &list);
        assert_eq!(notice, None);
        let mut all = list.clone();
        all.extend(below);
        let r = project_read_only(&d, &[], &all, "projectReadOnly").unwrap();
        let at = |rel: &str, ro: bool| Mount::At {
            rel: rel.into(),
            path: format!("{}/{}", d, rel),
            ro,
        };
        // a/ and b/ stay writable, only mount points; nothing is masked,
        // so nothing is created on the host
        assert_eq!(
            r.mounts,
            vec![
                at(".envrc", true),
                at("a", false),
                at("a/.git", false),
                at("a/.git/config", true),
                at("a/.git/hooks", true),
                at("b", false),
                at("b/.envrc", true),
                at("w", false),
                at("w/.git", true),
            ]
        );
        assert_eq!(r.missing, e(&[".git", "a/.envrc", "b/.git", "w/.envrc"]));
        // a link at a child's path refuses the launch, as at the root
        std::os::unix::fs::symlink("/etc", format!("{}/c/.envrc", d)).unwrap();
        let (below, _) = below_of(&d, &list);
        let r = project_read_only(&d, &[], &below, "projectReadOnly");
        assert!(r.is_err_and(|m| m.contains("symbolic link") && m.contains("c/.envrc")));
        std::fs::remove_file(format!("{}/c/.envrc", d)).unwrap();
        // a name that is not UTF-8 cannot be protected: the notice names it
        {
            use std::os::unix::ffi::OsStrExt;
            let odd = std::path::Path::new(d.as_str()).join(std::ffi::OsStr::from_bytes(b"x\xff"));
            std::fs::create_dir_all(odd.join(".git/hooks")).unwrap();
            let (below, notice) = below_of(&d, &list);
            assert!(below
                .iter()
                .all(|b| b.starts_with("a/") || b.starts_with("b/") || b.starts_with("w/")));
            assert!(notice.is_some_and(|n| n.contains('x') && !n.contains(" a,")));
            std::fs::remove_dir_all(odd).unwrap();
        }
        // a directory the user owns but cannot search below the root may
        // hide a repository: refused as at the root
        // SAFETY: geteuid has no preconditions.
        if unsafe { libc::geteuid() } != 0 {
            use std::os::unix::fs::PermissionsExt;
            let c = format!("{}/c", d);
            std::fs::set_permissions(&c, std::fs::Permissions::from_mode(0o000)).unwrap();
            let (below, _) = below_of(&d, &list);
            let r = project_read_only(&d, &[], &below, "projectReadOnly");
            std::fs::set_permissions(&c, std::fs::Permissions::from_mode(0o755)).unwrap();
            assert!(r.is_err_and(|m| m.contains("cannot check")));
        }
    }

    /// More directories with something to protect than BELOW_ROOT_MAX: none
    /// is protected (the launcher holds an fd per mount), the notice names
    /// them.
    #[test]
    fn below_root_cap() {
        let d = tmp("belowcap");
        let e = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let list = e(&[".git/config", ".envrc"]);
        for i in 0..BELOW_ROOT_MAX {
            std::fs::create_dir_all(format!("{}/r{:02}/.git", d, i)).unwrap();
            std::fs::write(format!("{}/r{:02}/.git/config", d, i), "x").unwrap();
        }
        let (below, notice) = below_of(&d, &list);
        assert_eq!(below.len(), BELOW_ROOT_MAX * list.len());
        assert!(below.contains(&"r00/.git/config".to_string()));
        assert_eq!(notice, None);
        std::fs::create_dir_all(format!("{}/r{:02}/.git", d, BELOW_ROOT_MAX)).unwrap();
        std::fs::write(format!("{}/r{:02}/.git/config", d, BELOW_ROOT_MAX), "x").unwrap();
        let (below, notice) = below_of(&d, &list);
        assert_eq!(below, Vec::<String>::new());
        let n = notice.unwrap();
        assert!(
            n.contains("r00, r01, r02 and 30 more") && n.contains("are not protected") && n.contains("32"),
            "{}",
            n
        );
    }

    /// A directory that has the first component of an entry but none of the
    /// entries has nothing to protect: it does not count towards the cap,
    /// also above it. An entry that appears in it is reported at exit.
    #[test]
    fn below_root_cap_counts_what_exists() {
        let d = tmp("belowcapbare");
        let e = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let list = e(&[".git/config", ".meta/run", ".meta/hooks"]);
        for i in 0..BELOW_ROOT_MAX {
            std::fs::create_dir_all(format!("{}/r{:02}/.git", d, i)).unwrap();
            std::fs::write(format!("{}/r{:02}/.git/config", d, i), "x").unwrap();
            std::fs::create_dir_all(format!("{}/s{:02}/.meta/notes", d, i)).unwrap();
        }
        for capped in [false, true] {
            if capped {
                std::fs::create_dir_all(format!("{}/t/.git", d)).unwrap();
                std::fs::write(format!("{}/t/.git/config", d), "x").unwrap();
            }
            let b = below_root(&d, &list).unwrap();
            assert_eq!(b.notice.is_some(), capped, "{:?}", b.notice);
            assert_eq!(b.entries.contains(&"r00/.git/config".to_string()), !capped);
            let mut all = list.clone();
            all.extend(b.entries);
            let r = project_read_only(&d, &[], &all, "projectReadOnly").unwrap();
            // no mount for what is not there
            assert!(r.mounts.iter().all(|m| !m.path().contains("/s0")), "{:?}", r.mounts);
            let w = SessionWatch::new(&d, &list, r.missing, b.present);
            assert_eq!(w.appeared(), Vec::<String>::new(), "capped {}", capped);
            std::fs::write(format!("{}/s01/.meta/run", d), "x").unwrap();
            assert_eq!(w.appeared(), e(&["s01/.meta/run"]), "capped {}", capped);
            std::fs::remove_file(format!("{}/s01/.meta/run", d)).unwrap();
        }
    }

    /// Entries in a directory that also holds ordinary files: a new
    /// directory is reported only when it has an entry, with its name.
    #[test]
    fn session_watch_ordinary_directory() {
        let d = tmp("watchplain");
        std::fs::create_dir_all(format!("{}/sub", d)).unwrap();
        let e = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let list = e(&[".meta/hooks", ".meta/run", ".rc"]);
        let b = below_root(&d, &list).unwrap();
        let r = project_read_only(&d, &[], &list, "projectReadOnly").unwrap();
        let w = SessionWatch::new(&d, &list, r.missing, b.present);
        for at in [".meta", "sub/.meta"] {
            std::fs::create_dir_all(format!("{}/{}/notes", d, at)).unwrap();
        }
        assert_eq!(w.notices(), Vec::<String>::new());
        for at in [".meta", "sub/.meta"] {
            std::fs::write(format!("{}/{}/run", d, at), "x").unwrap();
        }
        assert_eq!(w.appeared(), e(&[".meta", "sub/.meta"]));
        let n = w.notices();
        assert!(
            n.iter()
                .all(|l| l.contains("it has .meta/run, on the list of protectHostExecuted")),
            "{:?}",
            n
        );
        // a link in place of the directory is not followed, and reported
        for at in [".meta", "sub/.meta"] {
            std::fs::remove_dir_all(format!("{}/{}", d, at)).unwrap();
            std::os::unix::fs::symlink("elsewhere", format!("{}/{}", d, at)).unwrap();
        }
        assert_eq!(w.appeared(), e(&[".meta", "sub/.meta"]));
        assert!(
            w.notices().iter().all(|l| l.contains("it is a path of")),
            "{:?}",
            w.notices()
        );
    }

    /// Above the cap, the notice names every directory with something to
    /// protect, also when the root has every first component itself (a
    /// repository with direnv whose children are repositories too).
    #[test]
    fn below_root_cap_root_has_all() {
        let d = tmp("belowcapall");
        std::fs::create_dir_all(format!("{}/.git/hooks", d)).unwrap();
        std::fs::create_dir_all(format!("{}/.direnv", d)).unwrap();
        std::fs::write(format!("{}/.git/config", d), "x").unwrap();
        std::fs::write(format!("{}/.envrc", d), "x").unwrap();
        let e = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let list = e(&[".git/config", ".git/hooks", ".envrc", ".direnv"]);
        for i in 0..=BELOW_ROOT_MAX {
            std::fs::create_dir_all(format!("{}/r{:02}/.git/hooks", d, i)).unwrap();
            std::fs::write(format!("{}/r{:02}/.git/config", d, i), "x").unwrap();
        }
        let (below, notice) = below_of(&d, &list);
        assert_eq!(below, Vec::<String>::new());
        let n = notice.expect("more directories than BELOW_ROOT_MAX and no notice");
        assert!(
            n.contains(": r00, r01, r02 and 30 more below") && n.contains("are not protected"),
            "{}",
            n
        );
    }

    /// A directory whose name is not UTF-8 is not protected and is named,
    /// also when the root has the same first components.
    #[test]
    fn below_root_non_utf8_root_repository() {
        use std::os::unix::ffi::OsStrExt;
        let d = tmp("belowodd");
        std::fs::create_dir_all(format!("{}/.git/hooks", d)).unwrap();
        let odd = std::path::Path::new(d.as_str()).join(std::ffi::OsStr::from_bytes(b"x\xff"));
        std::fs::create_dir_all(odd.join(".git/hooks")).unwrap();
        let e = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let list = e(&[".git/config", ".git/hooks", ".envrc"]);
        let (below, notice) = below_of(&d, &list);
        assert_eq!(below, Vec::<String>::new());
        let n = notice.expect("an unprotected directory and no notice");
        assert!(n.contains(": x\\xff below") && n.contains("is not protected"), "{}", n);
    }

    /// Names a tool chose are shown with their control characters escaped:
    /// a name must not hide or forge the lines around it.
    #[test]
    fn notices_escape_names() {
        use std::os::unix::ffi::OsStrExt;
        let d = tmp("watchesc");
        let e = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let list = e(&[".git/config", ".envrc"]);
        let r = project_read_only(&d, &[], &list, "projectReadOnly").unwrap();
        let w = watch(&d, &list, r.missing);
        // ESC, a newline, and U+202E (right-to-left override)
        let odd = std::path::Path::new(d.as_str()).join(std::ffi::OsStr::from_bytes(b"x\x1b[8m\nforged\xe2\x80\xaey"));
        std::fs::create_dir_all(odd.join(".git")).unwrap();
        std::fs::write(odd.join(".git/config"), "x").unwrap();
        let n = w.notices();
        assert_eq!(n.len(), 1, "{:?}", n);
        assert!(
            !n[0].contains('\x1b')
                && !n[0].contains('\n')
                && !n[0].contains('\u{202e}')
                && n[0].contains("x\\u{1b}[8m\\nforged\\u{202e}y/.git"),
            "{:?}",
            n
        );
    }

    /// The check at exit fails closed: a path that was missing at launch
    /// and cannot be checked at exit (a tool made its directory
    /// unsearchable) is reported; a dangling link counts as present; the
    /// root's own `.git` is not a directory below the root.
    #[test]
    fn session_watch_fails_closed() {
        let d = tmp("watchclosed");
        std::fs::create_dir_all(format!("{}/.git/hooks", d)).unwrap();
        std::fs::create_dir_all(format!("{}/a/.git/hooks", d)).unwrap();
        let e = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let list = e(&[".git/config", ".git/commondir", ".git/hooks", ".envrc"]);
        let (below, _) = below_of(&d, &list);
        let mut all = list.clone();
        all.extend(below);
        let r = project_read_only(&d, &[], &all, "projectReadOnly").unwrap();
        let w = watch(&d, &list, r.missing);
        std::os::unix::fs::symlink("/nonexistent", format!("{}/.envrc", d)).unwrap();
        // inside the root's .git: not a checkout below the root
        std::fs::write(format!("{}/.git/.envrc", d), "x").unwrap();
        assert_eq!(w.appeared(), e(&[".envrc"]));
        // SAFETY: geteuid has no preconditions.
        if unsafe { libc::geteuid() } != 0 {
            use std::os::unix::fs::PermissionsExt;
            std::fs::write(format!("{}/a/.git/commondir", d), "../../elsewhere").unwrap();
            let git = format!("{}/a/.git", d);
            std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o600)).unwrap();
            let got = w.appeared();
            let n = w.notices();
            std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o755)).unwrap();
            assert!(got.contains(&"a/.git/commondir".to_string()), "{:?}", got);
            assert!(
                n.iter()
                    .any(|l| l.starts_with("a/.git/commondir") && l.contains("could not be checked")),
                "{:?}",
                n
            );
            // a new directory below the root that the tool made
            // unsearchable: its paths could not be checked
            std::fs::create_dir_all(format!("{}/b/.git", d)).unwrap();
            let b = format!("{}/b", d);
            std::fs::set_permissions(&b, std::fs::Permissions::from_mode(0o000)).unwrap();
            let n = w.notices();
            std::fs::set_permissions(&b, std::fs::Permissions::from_mode(0o755)).unwrap();
            assert!(
                n.iter()
                    .any(|l| l.starts_with("b/.git in") && l.contains("could not be checked")),
                "{:?}",
                n
            );
        }
    }

    /// A listed directory that the tool makes in one that was there.
    #[test]
    fn session_watch_new_directory() {
        let d = tmp("watchdir");
        std::fs::create_dir_all(format!("{}/tool/hooks", d)).unwrap();
        let list: Vec<String> = ["tool/hooks", "tool/skills"].map(String::from).to_vec();
        let r = project_read_only(&d, &[], &list, "projectReadOnly").unwrap();
        let w = watch(&d, &list, r.missing);
        assert_eq!(w.notices(), Vec::<String>::new());
        std::fs::create_dir_all(format!("{}/tool/skills/new", d)).unwrap();
        let n = w.notices();
        assert_eq!(n.len(), 1, "{:?}", n);
        assert!(n[0].contains("tool/skills appeared in"), "{:?}", n);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Paths of protectHostExecuted that were missing at launch and appear
    /// while the tool runs are reported when it exits.
    #[test]
    fn session_watch() {
        let d = tmp("watch");
        std::fs::create_dir_all(format!("{}/.git/hooks", d)).unwrap();
        std::fs::write(format!("{}/.git/config", d), "x").unwrap();
        std::fs::create_dir_all(format!("{}/a/.git", d)).unwrap();
        std::fs::create_dir_all(format!("{}/plain", d)).unwrap();
        let e = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let list = e(&[".git/config", ".git/commondir", ".git/hooks", ".envrc"]);
        let (below, _) = below_of(&d, &list);
        let mut all = list.clone();
        all.extend(below);
        let r = project_read_only(&d, &[], &all, "projectReadOnly").unwrap();
        assert!(r.missing.contains(&".git/commondir".to_string()), "{:?}", r.missing);
        let w = watch(&d, &list, r.missing);
        // nothing appeared, or only existing paths changed: nothing to say
        std::fs::write(format!("{}/.git/config", d), "changed").unwrap();
        std::fs::write(format!("{}/.git/hooks/pre-commit", d), "x").unwrap();
        std::fs::write(format!("{}/plain/file", d), "x").unwrap();
        assert_eq!(w.appeared(), Vec::<String>::new());
        assert_eq!(w.notices(), Vec::<String>::new());
        // a commondir in the root's repository, an .envrc at the root, a new
        // repository in a directory below it, and an .envrc next to a
        // repository that was protected
        std::fs::write(format!("{}/.git/commondir", d), "../elsewhere").unwrap();
        std::fs::write(format!("{}/.envrc", d), "x").unwrap();
        for r in ["plain", "new"] {
            std::fs::create_dir_all(format!("{}/{}/.git", d, r)).unwrap();
            std::fs::write(format!("{}/{}/.git/config", d, r), "x").unwrap();
        }
        std::fs::write(format!("{}/a/.envrc", d), "x").unwrap();
        // a link below the root is not followed
        std::os::unix::fs::symlink(format!("{}/new", d), format!("{}/link", d)).unwrap();
        assert_eq!(
            w.appeared(),
            e(&[".envrc", ".git/commondir", "a/.envrc", "new/.git", "plain/.git"])
        );
        let n = w.notices();
        assert_eq!(n.len(), 5);
        assert!(
            n[0].contains(".envrc appeared in") && n[0].contains(d.as_str()) && n[0].contains("Inspect"),
            "{:?}",
            n
        );
        // no repository at launch: a `.git` file (gitdir: elsewhere) counts
        let d2 = tmp("watch2");
        let r = project_read_only(&d2, &[], &list, "projectReadOnly").unwrap();
        assert_eq!(r.missing, e(&[".envrc", ".git"]));
        let w = watch(&d2, &list, r.missing);
        std::fs::write(format!("{}/.git", d2), "gitdir: /elsewhere\n").unwrap();
        assert_eq!(w.appeared(), e(&[".git"]));
        // many: the first ones, then a count
        for i in 0..12 {
            std::fs::create_dir_all(format!("{}/r{:02}/.git/hooks", d2, i)).unwrap();
        }
        let n = w.notices();
        assert_eq!(n.len(), NOTICE_MAX + 1, "{:?}", n);
        assert!(n[NOTICE_MAX].contains(&format!("{} more", 13 - NOTICE_MAX)), "{:?}", n);
        // nothing to watch
        assert_eq!(watch(&d2, &[], vec![]).appeared(), Vec::<String>::new());
    }

    /// A project root the user cannot list (readable or searchable only;
    /// the tool can chmod it) refuses the launch: a repository below it
    /// could be neither protected nor named.
    #[test]
    fn unreadable_root_refuses() {
        use std::os::unix::fs::PermissionsExt;
        // SAFETY: geteuid has no preconditions.
        if unsafe { libc::geteuid() } == 0 {
            crate::test_skip("root reads any directory");
            return;
        }
        let d = tmp("unlisted");
        std::fs::create_dir_all(format!("{}/sub/.git/hooks", d)).unwrap();
        std::fs::write(format!("{}/sub/.git/config", d), "x").unwrap();
        let e = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let list = e(&[".git/config", ".git/hooks", ".envrc"]);
        for mode in [0o300, 0o100, 0o600] {
            std::fs::set_permissions(&*d, std::fs::Permissions::from_mode(mode)).unwrap();
            let r = below_root(&d, &list);
            std::fs::set_permissions(&*d, std::fs::Permissions::from_mode(0o755)).unwrap();
            let m = r.map(|b| b.entries).unwrap_err();
            assert!(
                m.contains("cannot list the project root")
                    && m.contains(&format!("mode {:o}", mode))
                    && m.contains("Refusing to start"),
                "{:o}: {}",
                mode,
                m
            );
        }
        assert_eq!(
            below_of(&d, &list).0,
            e(&["sub/.git/config", "sub/.git/hooks", "sub/.envrc"])
        );
        // nothing to protect: nothing to list
        std::fs::set_permissions(&*d, std::fs::Permissions::from_mode(0o300)).unwrap();
        let r = below_root(&d, &[]);
        std::fs::set_permissions(&*d, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(r.is_ok_and(|b| b.entries.is_empty() && b.notice.is_none()));
    }

    /// The check at exit fails closed on a root the tool made unreadable
    /// or unsearchable: the root is named first, whatever else was found.
    #[test]
    fn session_watch_unreadable_root() {
        use std::os::unix::fs::PermissionsExt;
        // SAFETY: geteuid has no preconditions.
        if unsafe { libc::geteuid() } == 0 {
            crate::test_skip("root reads any directory");
            return;
        }
        let e = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        // with paths missing at launch (searchable, not readable), and with
        // none (readable, not searchable: only the scan can tell)
        for (tag, list, mode) in [
            (
                "watchunl1",
                e(&[
                    ".git/config",
                    ".git/config.worktree",
                    ".git/commondir",
                    ".git/hooks",
                    ".envrc",
                    ".direnv",
                ]),
                0o300,
            ),
            ("watchunl2", e(&[".git/config", ".envrc"]), 0o600),
        ] {
            let d = tmp(tag);
            std::fs::create_dir_all(format!("{}/.git/hooks", d)).unwrap();
            std::fs::create_dir_all(format!("{}/.direnv", d)).unwrap();
            std::fs::write(format!("{}/.git/config", d), "x").unwrap();
            std::fs::write(format!("{}/.envrc", d), "x").unwrap();
            let r = project_read_only(&d, &[], &list, "projectReadOnly").unwrap();
            let w = watch(&d, &list, r.missing);
            std::fs::create_dir_all(format!("{}/sub/.git", d)).unwrap();
            std::fs::write(format!("{}/sub/.git/config", d), "x").unwrap();
            assert_eq!(w.appeared(), e(&["sub/.git"]));
            std::fs::set_permissions(&*d, std::fs::Permissions::from_mode(mode)).unwrap();
            let (got, n) = (w.appeared(), w.notices());
            std::fs::set_permissions(&*d, std::fs::Permissions::from_mode(0o755)).unwrap();
            assert_eq!(got.first().map(String::as_str), Some("."), "{:o}: {:?}", mode, got);
            assert!(
                n.first().is_some_and(|l| l.contains("could not be listed")
                    && l.contains(d.as_str())
                    && l.contains("chmod u+rwx")),
                "{:o}: {:?}",
                mode,
                n
            );
        }
    }

    /// A directory on the way to a path that was missing at launch, and
    /// replaced while the tool ran (a `.git` directory with none of the
    /// paths, so no mount point, made a `gitdir:` file), is reported.
    #[test]
    fn session_watch_replaced_directory() {
        let d = tmp("watchrepl");
        std::fs::create_dir_all(format!("{}/.git/objects", d)).unwrap();
        std::fs::create_dir_all(format!("{}/a/.git/objects", d)).unwrap();
        let e = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let list = e(&[".git/config", ".git/hooks", ".envrc"]);
        let (below, _) = below_of(&d, &list);
        let mut all = list.clone();
        all.extend(below);
        let r = project_read_only(&d, &[], &all, "projectReadOnly").unwrap();
        assert!(r.missing.contains(&".git/config".to_string()), "{:?}", r.missing);
        let w = watch(&d, &list, r.missing);
        for g in [".git", "a/.git"] {
            std::fs::remove_dir_all(format!("{}/{}", d, g)).unwrap();
            std::fs::write(format!("{}/{}", d, g), "gitdir: .evil\n").unwrap();
        }
        assert_eq!(w.appeared(), e(&[".git", "a/.git"]));
        let n = w.notices();
        assert!(
            n.len() == 2 && n.iter().all(|l| l.contains("was a directory at launch")),
            "{:?}",
            n
        );
    }

    /// The refusals name paths below the root, which the tool chose, with
    /// their control characters escaped.
    #[test]
    fn refusal_messages_escape_names() {
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::PermissionsExt;
        let d = tmp("refuseesc");
        let e = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let list = e(&[".git/config", ".envrc"]);
        let odd = std::path::Path::new(d.as_str()).join(std::ffi::OsStr::from_bytes(b"x\x1b[2Jy"));
        std::fs::create_dir_all(&odd).unwrap();
        std::os::unix::fs::symlink("/etc", odd.join(".envrc")).unwrap();
        let (below, _) = below_of(&d, &list);
        let m = project_read_only(&d, &[], &below, "projectReadOnly").unwrap_err();
        assert!(
            m.contains("symbolic link") && !m.contains('\x1b') && m.contains("x\\u{1b}[2Jy/.envrc"),
            "{:?}",
            m
        );
        std::fs::remove_file(odd.join(".envrc")).unwrap();
        // SAFETY: geteuid has no preconditions.
        if unsafe { libc::geteuid() } != 0 {
            let git = odd.join(".git");
            std::fs::create_dir_all(&git).unwrap();
            std::fs::write(git.join("config"), "x").unwrap();
            std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o000)).unwrap();
            let (below, _) = below_of(&d, &list);
            let r = project_read_only(&d, &[], &below, "projectReadOnly");
            std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o755)).unwrap();
            let m = r.unwrap_err();
            assert!(m.contains("cannot check") && !m.contains('\x1b'), "{:?}", m);
        }
    }

    fn user_bind(
        b: &CliBind,
        home: &str,
        sandbox_home: &str,
        runtime_dir: &str,
    ) -> Result<Option<(String, String, String)>, String> {
        let homes = [util::realpath(home).unwrap()];
        super::user_bind(b, home, &homes, sandbox_home, runtime_dir, &|s| {
            let _ = util::mkdir_p(s, 0o700);
        })
    }

    #[test]
    fn user_binds() {
        let d = tmp("ub");
        let home = format!("{}/home", d);
        std::fs::create_dir_all(format!("{}/.ssh", home)).unwrap();
        std::fs::create_dir_all(format!("{}/.var/cli/x", home)).unwrap();
        std::fs::write(format!("{}/.ssh/known_hosts", home), "").unwrap();
        let sh = format!("{}/.var/cli/x", home);
        let b = |src: &str, dest: Option<&str>, mode: &str, optional: bool| CliBind {
            src: src.into(),
            dest: dest.map(str::to_string),
            mode: mode.into(),
            optional,
            create: false,
            read_only: vec![],
        };
        let r = user_bind(
            &b("~/.ssh/known_hosts", Some("~/.ssh/known_hosts"), "ro", false),
            &home,
            &sh,
            "/run/user/1",
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            r,
            (
                "--ro-bind".into(),
                format!("{}/.ssh/known_hosts", home),
                format!("{}/.ssh/known_hosts", sh)
            )
        );
        assert_eq!(
            user_bind(&b("~/missing", None, "ro", true), &home, &sh, "/run/user/1").unwrap(),
            None
        );
        assert!(user_bind(&b("~/missing", None, "ro", false), &home, &sh, "/run/user/1").is_err());
        for bad in ["~/.var/cli/x", "/", &home.clone(), &d.clone()] {
            assert!(
                user_bind(&b(bad, Some("/x"), "rw", false), &home, &sh, "/run/user/1").is_err(),
                "{}",
                bad
            );
        }
        // below /etc read-only, and not where flatnix has files of its own
        // (etcfiles.rs, which also checks who can change the source)
        let at = |dest: &str, mode: &str| user_bind(&b("~/.ssh", Some(dest), mode, false), &home, &sh, "/run/user/1");
        assert!(at("/etc/tool", "ro").is_ok());
        assert!(at("/etc/tool", "rw").unwrap_err().contains("read-only"));
        for d in ["/etc", "/etc/passwd", "/etc/../etc/passwd", "/etc/shadow"] {
            assert!(at(d, "ro").unwrap_err().contains("reserved"), "{}", d);
        }
        // the builder refuses the same: its test reads this file too
        let table: serde_json::Value =
            serde_json::from_str(include_str!("../../../tests/fixtures/bind-destinations.json")).unwrap();
        for verdict in ["refused", "accepted"] {
            for row in table[verdict].as_array().unwrap() {
                let (dest, mode) = (row["dest"].as_str().unwrap(), row["mode"].as_str().unwrap_or("ro"));
                let extra_only = mode == "dev" || dest.starts_with("$XDG_RUNTIME_DIR/");
                let got = ["accepted", "refused"][at(dest, mode).is_err() as usize];
                assert!(
                    extra_only || got == row["cli"].as_str().unwrap_or(verdict),
                    "{} {}",
                    got,
                    row
                );
            }
        }
        // the runtime directory, a directory above it (every host socket
        // in it, flatpak's and flatnix's state) and one above Nix's state
        // are refused like the directories in them
        let rt = format!("{}/run/user/1", d);
        std::fs::create_dir_all(format!("{}/bus", rt)).unwrap();
        for bad in [
            rt.clone(),
            format!("{}/run/user", d),
            format!("{}/run", d),
            format!("{}/bus", rt),
        ] {
            let e = user_bind(&b(&bad, Some("/hostrun"), "ro", false), &home, &sh, &rt);
            assert!(e.is_err(), "{}", bad);
        }
        assert!(user_bind(&b("/nix", Some("/hostnix"), "ro", false), &home, &sh, &rt).is_err());
        // a sibling is not above it
        std::fs::create_dir_all(format!("{}/run/media", d)).unwrap();
        assert!(user_bind(
            &b(&format!("{}/run/media", d), Some("/m"), "ro", false),
            &home,
            &sh,
            &rt
        )
        .is_ok());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn bind_sources_refused_like_extra_binds() {
        // the extraBinds source rules (`system_secrets`: the raw system bus,
        // systemd's sockets, Flatpak's state, /proc, Nix's state, the raw
        // X11 sockets) hold for cli binds too, at, under or above them,
        // judged on the resolved source
        let rt = "/run/user/1000";
        // $HOME, and the home of the user database when it is another one
        let homes = ["/home/u".to_string(), "/srv/pw/u".to_string()];
        for real in [
            "/run/dbus",
            "/run/dbus/system_bus_socket",
            "/run/systemd/private",
            "/run/flatpak",
            "/proc/1/root",
            "/nix/var/nix/daemon-socket/socket",
            "/tmp",
            "/tmp/.X11-unix",
            "/tmp/.X11-unix/X0",
            "/",
            "/home",
            "/home/u",
            "/home/u/.var",
            "/home/u/.var/cli/other",
            "/srv/pw",
            "/srv/pw/u",
            "/srv/pw/u/.var",
            "/srv/pw/u/.var/app/x",
            "/run",
            "/run/user/1000/bus",
            "/nix",
        ] {
            assert!(refused_bind_source(real, &homes, rt).is_some(), "{}", real);
        }
        for real in [
            "/tmp/work",
            "/srv/proc",
            "/nix/store",
            "/home/u/.varx",
            "/run/media",
            "/home/u/x",
            "/srv/pw/u/x",
        ] {
            assert_eq!(refused_bind_source(real, &homes, rt), None, "{}", real);
        }
    }

    /// A host with its home and its runtime directory below `d`, and a bind.
    fn host_and_bind(d: &str, src: &str) -> (Host, CliBind) {
        let h = Host {
            home: format!("{}/home", d),
            pw_home: format!("{}/home", d),
            real_rt: format!("{}/rt", d),
            ..crate::run::host_tests::test_user()
        };
        let b = CliBind {
            src: src.into(),
            dest: Some("/x".into()),
            mode: "ro".into(),
            optional: false,
            create: false,
            read_only: vec![],
        };
        (h, b)
    }

    /// A link into the store is followed even where the tool may have made
    /// it, so `store_ok` has to agree to where it leads. The user's own link
    /// may lead anywhere in the store.
    #[test]
    fn a_tools_link_into_the_store_needs_the_stores_consent() {
        let Some(store) = std::fs::read_dir("/nix/store").ok().and_then(|rd| {
            rd.flatten()
                .map(|e| format!("/nix/store/{}", e.file_name().to_string_lossy()))
                .find(|p| util::is_store_root(p) && util::is_dir(p))
        }) else {
            crate::test_skip("no directory in /nix/store");
            return;
        };
        let d = tmp("storeok");
        for dir in ["data", "other"] {
            std::fs::create_dir_all(format!("{}/home/{}", d, dir)).unwrap();
            std::os::unix::fs::symlink(&store, format!("{}/home/{}/link", d, dir)).unwrap();
        }
        let mut ex = Exports::new(vec![]);
        // the sandbox can write ~/data
        ex.settle(&[format!("{}/home/data", d)]);
        ex.add_path_expose(FsMode::ReadWrite, &format!("{}/home/data", d))
            .unwrap();
        let bind = |src: &str, mode: &str, store_ok: &dyn Fn(&str) -> Result<(), String>| {
            let (h, mut b) = host_and_bind(&d, src);
            b.mode = mode.into();
            bind_sources(&[b], "/sandbox", &ex, &h, store_ok)
                .map(|r| r.into_iter().map(|(_, (_, path, _))| path).collect::<Vec<_>>())
                .map_err(|e| e.to_string())
        };
        let no = |r: &str| Err(format!("no to {}", r));
        for mode in ["ro", "rw"] {
            let e = bind("~/data/link", mode, &no).expect_err(mode);
            assert!(e.contains(&format!("~/data/link: no to {}", store)), "{}: {}", mode, e);
            assert_eq!(bind("~/data/link", mode, &|_| Ok(())), Ok(vec![store.clone()]));
            assert_eq!(bind("~/other/link", mode, &no), Ok(vec![store.clone()]));
        }
    }

    /// A link that changes after `user_bind` accepted it is judged again,
    /// where it leads then.
    #[test]
    fn a_link_that_changes_is_judged_where_it_leads_now() {
        let d = tmp("bsnow");
        for dir in ["home/notes", "home/.var/cli/other", "rt/app"] {
            std::fs::create_dir_all(format!("{}/{}", d, dir)).unwrap();
        }
        let (h, b) = host_and_bind(&d, "~/link");
        let (homes, ex) = (homes_real(&h), Exports::new(vec![]));
        let link = |to: &str| {
            let at = format!("{}/home/link", d);
            let _ = std::fs::remove_file(&at);
            std::os::unix::fs::symlink(to, at).unwrap();
        };
        let now = || source_now(&b, &homes, &ex, &h, &|_| Ok(())).map_err(|e| e.to_string());
        link("notes");
        let (_, before, _) = user_bind(&b, &h.home, "/sandbox", &h.real_rt).unwrap().unwrap();
        assert_eq!(now(), Ok(Some(before)));
        for (to, why) in [
            (".var/cli/other", "sandbox data"),
            ("../rt/app", "the runtime directory"),
        ] {
            link(to);
            let e = now().expect_err(to);
            assert!(
                e.contains("source ~/link: it is in ") && e.contains(why),
                "{}: {}",
                to,
                e
            );
        }
        link("gone");
        assert_eq!(now(), Ok(None));
    }

    #[test]
    fn user_bind_refuses_before_create() {
        // a refused source that `create` would make is refused before it is
        // created (judged by where it would be created)
        let d = tmp("ubc");
        let home = format!("{}/home", d);
        std::fs::create_dir_all(format!("{}/.var/cli/x", home)).unwrap();
        let sh = format!("{}/.var/cli/x", home);
        let rt = format!("{}/rt", d);
        std::fs::create_dir_all(&rt).unwrap();
        let b = |src: &str| CliBind {
            src: src.into(),
            dest: Some("/x".into()),
            mode: "rw".into(),
            optional: false,
            create: true,
            read_only: vec![],
        };
        for (src, host) in [
            ("~/.var/cli/other/new".to_string(), format!("{}/.var/cli/other", home)),
            (format!("{}/new/dir", rt), format!("{}/new", rt)),
        ] {
            assert!(user_bind(&b(&src), &home, &sh, &rt).is_err(), "{}", src);
            assert!(util::lstat(&host).is_none(), "{} was created", host);
        }
        // an allowed one is still created
        assert!(user_bind(&b("~/made"), &home, &sh, &rt).unwrap().is_some());
        assert!(util::is_dir(&format!("{}/made", home)));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn bind_read_only_paths() {
        // binds = [ { src = "~/.config/tool"; mode = "rw"; readOnly = [ ... ]; } ]:
        // the walk of projectReadOnly below the source, at the destination
        let d = tmp("bro");
        let src = format!("{}/home/.config/tool", d);
        std::fs::create_dir_all(format!("{}/hooks", src)).unwrap();
        std::fs::create_dir_all(format!("{}/sub", src)).unwrap();
        std::fs::write(format!("{}/settings.json", src), "{}").unwrap();
        std::fs::write(format!("{}/sub/conf", src), "x").unwrap();
        let dest = "/home/u/.var/cli/t/.config/tool";
        let b = |mode: &str, ro: &[&str]| CliBind {
            src: "~/.config/tool".into(),
            dest: None,
            mode: mode.into(),
            optional: false,
            create: false,
            read_only: ro.iter().map(|s| s.to_string()).collect(),
        };
        let m = bind_read_only(
            &b("rw", &["hooks", "settings.json", "plugins", "sub/conf", "sub/new/x"]),
            &src,
            dest,
        )
        .unwrap();
        let at = |rel: &str, ro: bool| Mount::At {
            rel: rel.into(),
            path: format!("{}/{}", dest, rel),
            ro,
        };
        assert_eq!(
            m,
            vec![
                at("hooks", true),
                // missing: masked, so it cannot be created
                Mount::EmptyRo {
                    path: format!("{}/plugins", dest)
                },
                at("settings.json", true),
                // the directory above: a mount point that cannot be renamed
                at("sub", false),
                at("sub/conf", true),
                Mount::EmptyRo {
                    path: format!("{}/sub/new", dest)
                },
            ]
        );
        // nothing listed: nothing to do, whatever the mode
        assert_eq!(bind_read_only(&b("ro", &[]), &src, dest).unwrap(), vec![]);
        // a read-only bind, a file as the source: refused
        assert!(bind_read_only(&b("ro", &["hooks"]), &src, dest)
            .unwrap_err()
            .contains("rw"));
        let f = format!("{}/settings.json", src);
        assert!(bind_read_only(&b("rw", &["x"]), &f, dest)
            .unwrap_err()
            .contains("directory"));
        // a symbolic link on the way refuses the launch, naming the bind
        std::os::unix::fs::symlink("/etc", format!("{}/plugins", src)).unwrap();
        let e = bind_read_only(&b("rw", &["plugins/x"]), &src, dest).unwrap_err();
        assert!(
            e.contains("symbolic link") && e.contains("~/.config/tool") && e.contains("readOnly"),
            "{}",
            e
        );
        // the source is opened once; a replaced source is refused
        open_bind_source(&src).unwrap();
        assert!(open_bind_source(&f).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn mounts_on_a_bind() {
        // the project's protected paths, in a read-write bind of a
        // directory above the project, of the project, or in it
        let root = "/h/src/g/proj";
        let at = |dest: &str, rel: &str, ro| Mount::At {
            rel: rel.into(),
            path: format!("{}/{}", dest, rel),
            ro,
        };
        let empty = |p: &str| Mount::EmptyRo { path: p.into() };
        let project = vec![
            at(root, ".envrc", true),
            at(root, ".git", false),
            at(root, ".git/config", true),
            empty("/h/src/g/proj/hooks"),
        ];
        let none: Vec<Mount> = vec![];
        for dest in ["/h/src", "/h/.var/cli/t/src"] {
            assert_eq!(
                bind_mounts(vec![], &project, root, &[], "/h/src", dest),
                vec![
                    // cannot be renamed, so nothing can take the project's place
                    at(dest, "g", false),
                    at(dest, "g/proj", false),
                    at(dest, "g/proj/.envrc", true),
                    at(dest, "g/proj/.git", false),
                    at(dest, "g/proj/.git/config", true),
                    empty(&format!("{}/g/proj/hooks", dest)),
                ]
            );
        }
        assert_eq!(
            bind_mounts(vec![], &project, root, &[], root, "/x"),
            vec![
                at("/x", ".envrc", true),
                at("/x", ".git", false),
                at("/x", ".git/config", true),
                empty("/x/hooks"),
            ]
        );
        assert_eq!(
            bind_mounts(vec![], &project, root, &[], "/h/src/g/proj/.git", "/x"),
            vec![at("/x", "config", true)]
        );
        // beside the project, or a name that only starts like it: nothing
        for real in ["/h/src/g/other", "/h/src/g/pro", "/h/src/g/proj2", "/h/src/g/proj/web"] {
            assert_eq!(bind_mounts(vec![], &project, root, &[], real, real), none, "{}", real);
        }
        // a project without protected paths needs nothing
        assert_eq!(bind_mounts(vec![], &[], root, &[], "/h/src", "/h/src"), none);
        // together with the bind's own readOnly and a hidden directory: each
        // directory once and before what is below it
        let own = vec![at("/d", "g", false), at("/d", "g/a", true), at("/d", "ro", true)];
        let hidden = ["g/hid/den".to_string(), "ro/hid/den".to_string()];
        assert_eq!(
            bind_mounts(own, &project[..1], root, &hidden, "/h/src", "/d"),
            vec![
                at("/d", "g", false),
                at("/d", "g/a", true),
                at("/d", "g/hid", false),
                at("/d", "g/proj", false),
                at("/d", "g/proj/.envrc", true),
                // a pin below it would make that part writable again
                at("/d", "ro", true),
            ]
        );
    }

    #[test]
    fn bind_read_only_writable_elsewhere() {
        // readOnly = [ "hooks" ] protects the paths below the bind's
        // destination only: a writable mount of the same host directory
        // elsewhere in the sandbox refuses the launch
        let p = vec!["/h/.config/tool/hooks".to_string()];
        let w = |v: &[&str]| -> Vec<(String, String)> { v.iter().map(|s| (s.to_string(), "x".into())).collect() };
        // the project is the source, or above it (bound read-write at its
        // real path), or the protected path itself, or below it
        for bad in [
            "/h/.config/tool",
            "/h/.config",
            "/h/.config/tool/hooks",
            "/h/.config/tool/hooks/sub",
        ] {
            let e = bind_read_only_overlap("~/.config/tool", &p, &w(&[bad])).unwrap_err();
            assert!(
                e.contains(bad) && e.contains("hooks") && e.contains("refusing"),
                "{}",
                e
            );
        }
        // writable elsewhere: beside it, a sibling with the same prefix, a
        // directory of the source that is not protected
        assert!(bind_read_only_overlap(
            "~/.config/tool",
            &p,
            &w(&[
                "/h/code/proj",
                "/h/.config/tool/hooks2",
                "/h/.config/tool/cache",
                "/h/.config/other"
            ])
        )
        .is_ok());
        assert!(bind_read_only_overlap("~/.config/tool", &[], &w(&["/"])).is_ok());
    }

    #[test]
    fn nix_config_resolved_files() {
        // NixOS: /etc/nix/* are links into /etc/static, which the sandbox
        // does not have; the resolved targets are bound file by file
        use std::os::unix::fs::PermissionsExt;
        let d = tmp("nixconf");
        let set = |p: &str, m: u32| std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).unwrap();
        std::fs::create_dir_all(format!("{}/static/nix", d)).unwrap();
        std::fs::create_dir_all(format!("{}/etc-nix/subdir", d)).unwrap();
        for f in ["nix.conf", "registry.json"] {
            let t = format!("{}/static/nix/{}", d, f);
            std::fs::write(&t, "x").unwrap();
            set(&t, 0o444);
            std::os::unix::fs::symlink(&t, format!("{}/etc-nix/{}", d, f)).unwrap();
        }
        // a plain file every user can read (non-NixOS)
        let machines = format!("{}/etc-nix/machines", d);
        std::fs::write(&machines, "").unwrap();
        set(&machines, 0o644);
        // credentials only some users can read: left out
        for (f, m) in [("netrc", 0o600), ("key", 0o640)] {
            let p = format!("{}/etc-nix/{}", d, f);
            std::fs::write(&p, "secret").unwrap();
            set(&p, m);
        }
        std::os::unix::fs::symlink("/nonexistent", format!("{}/etc-nix/dangling", d)).unwrap();
        let dir = format!("{}/etc-nix", d);
        let found = etcfiles::nix_config(&dir, &d);
        assert_eq!(
            found.files(),
            vec![
                (machines.clone(), machines.clone()),
                (format!("{}/static/nix/nix.conf", d), format!("{}/nix.conf", dir)),
                (
                    format!("{}/static/nix/registry.json", d),
                    format!("{}/registry.json", dir)
                ),
            ]
        );
        for f in ["dangling", "key", "netrc", "subdir"] {
            let p = format!("{}/{}", dir, f);
            assert!(found.left.iter().any(|(l, _)| *l == p), "{} {:?}", f, found.left);
        }
        assert_eq!(etcfiles::nix_config(&format!("{}/missing", d), &d), Default::default());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// NIX_PATH inside: what works there and tells the tool nothing new.
    #[test]
    fn nix_path_entries() {
        const SRC: &str = "/nix/store/0123456789abcdfghijklmnpqrsvwxyz-nixos/nixos"; // pragma: allowlist secret
        const ENV: &str = "/nix/store/0123456789abcdfghijklmnpqrsvwxyz-user-environment"; // pragma: allowlist secret
        let real = |p: &str| -> Option<String> {
            match p {
                "/nix/var/nix/profiles/per-user/root/channels/nixos" => Some(SRC.into()),
                "/nix/var/nix/profiles/per-user/root/channels" | "/home/u/.nix-defexpr/channels" => Some(ENV.into()),
                "/home/u/nixpkgs" | "/etc/nixos/configuration.nix" => Some(p.into()),
                _ => p.starts_with("/nix/store/").then(|| p.to_string()),
            }
        };
        let of = |v: Option<&str>| nix_path(v, false, &real);
        let is = |v: &str, want: &str, left_out: &[&str]| {
            let (got, dropped) = of(Some(v));
            assert_eq!(got.as_deref(), Some(want), "{}", v);
            assert_eq!(dropped, left_out, "{}", v);
        };
        // a flake system, and a store path
        is("nixpkgs=flake:nixpkgs", "nixpkgs=flake:nixpkgs", &[]);
        is(
            "nixpkgs=flake:nixpkgs/nixos-25.11",
            "nixpkgs=flake:nixpkgs/nixos-25.11",
            &[],
        );
        is("nixpkgs=channel:nixos-unstable", "nixpkgs=channel:nixos-unstable", &[]);
        is(&format!("nixpkgs={}", SRC), &format!("nixpkgs={}", SRC), &[]);
        // NixOS with channels: the profiles are not in the sandbox, what
        // they lead to is
        is(
            "/home/u/.nix-defexpr/channels:nixpkgs=/nix/var/nix/profiles/per-user/root/channels/nixos:\
             nixos-config=/etc/nixos/configuration.nix:/nix/var/nix/profiles/per-user/root/channels",
            &format!("{}:nixpkgs={}:{}", ENV, SRC, ENV),
            &["nixos-config=/etc/nixos/configuration.nix"],
        );
        // a private path, a URL with a token, a flake elsewhere: left out,
        // and nixpkgs is still found
        for private in [
            "nixpkgs=/home/u/nixpkgs",
            "nixpkgs=/nonexistent",
            "nixpkgs=./here",
            "nixpkgs=https://user:token@example.org/x.tar.gz?key=1",
            "nixpkgs=flake:git+ssh://git@example.org/private",
            "nixpkgs=flake:/home/u/nixpkgs",
            "nixpkgs=flake:nixpkgs?dir=x",
            "nixpkgs=flake:..",
        ] {
            let (got, dropped) = of(Some(private));
            let got = got.unwrap();
            assert_eq!(got.split(':').next_back(), Some("nixpkgs"), "{}: {}", private, got);
            for secret in ["/home", "token", "example.org", "nonexistent", "here", "?"] {
                assert!(!got.contains(secret), "{}: {}", private, got);
            }
            assert!(!dropped.is_empty(), "{}", private);
        }
        is(
            "a=https://example.org/a.tar.gz:nixpkgs=flake:nixpkgs",
            "nixpkgs=flake:nixpkgs",
            &["a=https://example.org/a.tar.gz"],
        );
        // no search path on the host: none inside
        assert_eq!(of(Some("")), (Some(String::new()), vec![]));
        // unset: nix.conf decides, else root's channels as Nix finds them
        assert_eq!(nix_path(None, true, &real), (None, vec![]));
        assert_eq!(of(None).0.unwrap(), format!("{}:nixpkgs=flake:nixpkgs", ENV));
        assert_eq!(
            nix_path(None, false, &|_| None).0.as_deref(),
            Some("nixpkgs=flake:nixpkgs")
        );
    }

    /// What was left out of NIX_PATH, as the debug line names it: a URL can
    /// hold a token, and Nix splits it at its colons.
    #[test]
    fn nix_path_names_hold_no_part_of_a_url() {
        for (v, want) in [
            // pragma: allowlist nextline secret
            (
                "nixpkgs=https://user:SECRETTOKEN@example.org/x.tar.gz?key=1",
                "nixpkgs, 1 without a name",
            ),
            // pragma: allowlist nextline secret
            ("https://user:SECRETTOKEN=@example.org/x", "2 without a name"),
            // pragma: allowlist nextline secret
            (
                "a=/x:b=https://user:SECRETTOKEN=@example.org/x:c=/y",
                "a, b, 2 without a name",
            ),
            // pragma: allowlist nextline secret
            ("a=git+https://user:SECRETTOKEN=@example.org/x", "a, 2 without a name"),
            (
                "/home/u/private:my-nixpkgs_2.x=/home/u/x",
                "my-nixpkgs_2.x, 1 without a name",
            ),
            ("/home/u/a=b:..=/x", "2 without a name"),
        ] {
            let (_, dropped) = nix_path(Some(v), false, &|_| None);
            let got = nix_path_names(&dropped);
            assert_eq!(got, want, "{}", v);
            assert!(!got.contains("SECRET"), "{}", got);
        }
    }

    #[test]
    fn nix_conf_with_a_search_path() {
        let d = tmp("nixconfpath");
        let f = |body: &str| {
            let p = format!("{}/nix.conf", d);
            std::fs::write(&p, body).unwrap();
            nix_conf_sets_path(&[(p.clone(), p)])
        };
        assert!(f("cores = 0\nnix-path = nixpkgs=/x\n"));
        assert!(f("extra-nix-path = a=/x\n"));
        assert!(f("nix-path =\n"));
        assert!(!f("# nix-path = nixpkgs=/x\ncores = 0\n"));
        assert!(!nix_conf_sets_path(&[("/nonexistent".into(), "x".into())]));
    }

    #[test]
    fn terminfo_farm() {
        // a farm whose links lead into store-like paths: without a real
        // /nix/store only the walking logic (no output) is exercised
        let d = tmp("ti");
        std::fs::create_dir_all(format!("{}/farm/x", d)).unwrap();
        std::os::unix::fs::symlink("/etc/passwd", format!("{}/farm/x/xterm-test", d)).unwrap();
        assert!(terminfo_dirs(&format!("{}/farm::relative", d)).is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn inherited_path_keeps_store_dirs_only() {
        // entries that are not store directories never survive
        assert!(inherited_path("/run/current-system/sw/bin:/usr/bin:relative::/home/u/bin").is_empty());
        assert!(inherited_path("/nix/store/0123456789abcdfghijklmnpqrsvwxyz-x/../y/bin").is_empty());
    }
}
