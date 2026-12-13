// SPDX-License-Identifier: GPL-3.0-or-later
//
// cli mode (docs/cli-sandbox.md): the project root, the private home, the
// repository metadata that git on the host executes implicitly, the
// terminal database and the user's binds. Everything here is generic: the
// only layout the launcher knows is git's (the project's, not the tool's),
// and every piece of it can be switched off in the profile.
//
// Every path handed to bwrap from here is a realpath that was checked
// against the directory it belongs to: a symlink the tool planted in the
// project or its home must never steer a bind to somewhere else on the host.

use std::collections::BTreeSet;

use crate::profile::{Cli, CliBind};
use crate::util;

/// Terminal capability variables a TUI reads (in addition to the host
/// allowlist of env.rs, which has `TERM` and `COLORTERM`).
pub const TERMINAL_ENV: &[&str] = &[
    "COLUMNS",
    "LINES",
    "TERM_PROGRAM",
    "TERM_PROGRAM_VERSION",
    "COLORFGBG",
    "VTE_VERSION",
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

/// Most read-only binds the repository protection may add (submodules and
/// worktrees are walked; a pathological repository must not explode argv).
const MAX_PROTECTED: usize = 512;
/// Depth of `modules/` nesting that is walked.
const MAX_MODULE_DEPTH: usize = 6;

/// The project of one launch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    /// realpath of the project root.
    pub root: String,
    /// The sandbox's working directory: realpath(cwd) when inside the root,
    /// else the root.
    pub chdir: String,
    /// A one-line notice for stderr (cwd-git-root without a repository).
    pub notice: Option<String>,
}

/// The nearest ancestor of `start` (itself included) that has a `.git`
/// entry (directory, file or link), by `lstat` only.
pub fn find_git_root(start: &str) -> Option<String> {
    let mut d = util::canonicalize_filename(start);
    loop {
        if util::lstat(&util::build_filename(&d, ".git")).is_some() {
            return Some(d);
        }
        if d == "/" {
            return None;
        }
        d = util::dirname(&d);
    }
}

/// Select the project root (docs/cli-sandbox.md 5.3). `override_dir` is
/// `--project DIR`; `cwd` the caller's working directory.
pub fn resolve_project(cli: &Cli, override_dir: Option<&str>, cwd: &str) -> Result<Project, String> {
    let cwd_real = util::realpath(cwd).ok_or_else(|| format!("cannot resolve the working directory {}", cwd))?;
    let (root, notice) = if let Some(d) = override_dir {
        let abs = if d.starts_with('/') {
            d.to_string()
        } else {
            util::build_filename(&cwd_real, d)
        };
        (
            util::realpath(&abs).ok_or_else(|| format!("project directory {} does not exist", d))?,
            None,
        )
    } else {
        match cli.project.mode.as_str() {
            "cwd" => (cwd_real.clone(), None),
            "path" => {
                let p = cli.project.path.as_deref().unwrap_or("/");
                (
                    util::realpath(p).ok_or_else(|| format!("project directory {} does not exist", p))?,
                    None,
                )
            }
            _ => match find_git_root(&cwd_real) {
                Some(r) => (r, None),
                None => (
                    cwd_real.clone(),
                    Some(format!(
                        "no git repository at or above {}; the project is that directory",
                        cwd_real
                    )),
                ),
            },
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
/// `home` and `runtime_dir` are realpaths.
pub fn refuse_root(root: &str, home: &str, runtime_dir: &str) -> Option<String> {
    if root == "/" {
        return Some("the root directory".into());
    }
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
    if util::has_path_prefix(root, runtime_dir) {
        return Some(format!("inside the runtime directory {}", runtime_dir));
    }
    for d in SYSTEM_DIRS {
        if util::has_path_prefix(root, d) {
            return Some(format!("inside the system directory {}", d));
        }
    }
    None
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

/// A bind the launcher adds in cli mode, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mount {
    /// `--bind`/`--ro-bind src dest`.
    Bind { src: String, dest: String, ro: bool },
    /// An empty read-only directory at `path` (`--tmpfs` + `--remount-ro`).
    EmptyRo { path: String },
}

impl Mount {
    pub fn args(&self) -> Vec<String> {
        match self {
            Mount::Bind { src, dest, ro } => vec![
                if *ro { "--ro-bind" } else { "--bind" }.to_string(),
                src.clone(),
                dest.clone(),
            ],
            Mount::EmptyRo { path } => vec!["--tmpfs".into(), path.clone(), "--remount-ro".into(), path.clone()],
        }
    }
}

fn ro(p: &str) -> Mount {
    Mount::Bind {
        src: p.to_string(),
        dest: p.to_string(),
        ro: true,
    }
}

/// Where git keeps the repository of the project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitLayout {
    /// The project root the layout belongs to.
    pub root: String,
    /// `<root>/.git` when it is a file (linked worktree, submodule).
    pub dot_git_file: Option<String>,
    /// realpath of the git directory.
    pub gitdir: String,
    /// realpath of the common directory (= gitdir unless a linked worktree).
    pub commondir: String,
}

/// `git`'s own test for a repository directory (`is_git_directory`):
/// `HEAD`, `objects/` and `refs/`.
fn looks_like_gitdir(d: &str) -> bool {
    util::lstat(&format!("{}/HEAD", d)).is_some()
        && util::is_dir(&format!("{}/objects", d))
        && util::is_dir(&format!("{}/refs", d))
}

fn read_first_line(p: &str) -> Option<String> {
    let st = util::lstat(p)?;
    if !util::is_type(&st, libc::S_IFREG) || st.st_size > 4096 {
        return None;
    }
    util::read_to_string(p).map(|s| s.lines().next().unwrap_or("").trim().to_string())
}

fn resolve_rel(base: &str, p: &str) -> String {
    if p.starts_with('/') {
        p.to_string()
    } else {
        util::build_filename(base, p)
    }
}

/// The repository layout of `root`, or None (with the reason as Err when
/// something looked like a repository but was refused). The git directory
/// of a `.git` file outside the project is accepted only when it points back
/// at this project (the worktree's `gitdir` file or the submodule's
/// `core.worktree`), so that a `.git` file the tool wrote cannot make the
/// launcher bind some other directory; a `commondir` only when the git
/// directory is one of its `worktrees/<id>`.
pub fn git_layout(root: &str) -> Result<Option<GitLayout>, String> {
    let dot = util::build_filename(root, ".git");
    let Some(st) = util::lstat(&dot) else {
        return Ok(None);
    };
    let (dot_git_file, gitdir) = if util::is_type(&st, libc::S_IFDIR) {
        (None, dot.clone())
    } else if util::is_type(&st, libc::S_IFREG) {
        let line = read_first_line(&dot).unwrap_or_default();
        let Some(target) = line.strip_prefix("gitdir:") else {
            return Err(format!("{} is not a `gitdir:` file", dot));
        };
        let target = target.trim();
        let real = util::realpath(&resolve_rel(root, target))
            .ok_or_else(|| format!("{}: git directory {} does not exist", dot, target))?;
        if !util::has_path_prefix(&real, root) && !points_back(&real, root) {
            return Err(format!(
                "{}: git directory {} does not point back at this project; not bound",
                dot, real
            ));
        }
        (Some(dot.clone()), real)
    } else {
        return Err(format!("{} is neither a directory nor a file; ignored", dot));
    };
    let gitdir = util::realpath(&gitdir).ok_or_else(|| format!("cannot resolve {}", gitdir))?;
    if !looks_like_gitdir(&gitdir) && util::lstat(&format!("{}/commondir", gitdir)).is_none() {
        return Err(format!("{} is not a git directory", gitdir));
    }
    let mut commondir = gitdir.clone();
    if let Some(c) = read_first_line(&format!("{}/commondir", gitdir)) {
        match util::realpath(&resolve_rel(&gitdir, &c)) {
            Some(r) if util::dirname(&gitdir) == format!("{}/worktrees", r) && looks_like_gitdir(&r) => commondir = r,
            _ => {
                return Err(format!(
                    "{}/commondir ({}) is not the repository this worktree belongs to; not bound",
                    gitdir, c
                ))
            }
        }
    }
    Ok(Some(GitLayout {
        root: root.to_string(),
        dot_git_file,
        gitdir,
        commondir,
    }))
}

/// Does the git directory `gitdir` (outside the project) belong to the
/// working tree `root`? Linked worktree: `<gitdir>/gitdir` names
/// `<root>/.git`. Submodule: `core.worktree` in `<gitdir>/config` resolves
/// (relative to the git directory) to `root`.
fn points_back(gitdir: &str, root: &str) -> bool {
    if let Some(back) = read_first_line(&format!("{}/gitdir", gitdir)) {
        if util::realpath(&resolve_rel(gitdir, &back)).as_deref() == Some(&format!("{}/.git", root)) {
            return true;
        }
    }
    if let Some(text) = util::read_to_string(&format!("{}/config", gitdir)) {
        if let Some(wt) = config_value(&text, "core", "worktree") {
            return util::realpath(&resolve_rel(gitdir, &wt)).as_deref() == Some(root);
        }
    }
    false
}

/// A plain scan of a git config file for `[section] key = value` (no
/// subsection, case-insensitive names, last one wins, quotes removed).
pub fn config_value(text: &str, section: &str, key: &str) -> Option<String> {
    let mut cur = String::new();
    let mut found = None;
    for raw in text.lines() {
        let line = raw.trim();
        if line.starts_with('#') || line.starts_with(';') || line.is_empty() {
            continue;
        }
        let mut rest = line;
        if line.starts_with('[') {
            let Some(end) = line.find(']') else { continue };
            cur = line[1..end].trim().to_ascii_lowercase();
            rest = line[end + 1..].trim();
            if rest.is_empty() {
                continue;
            }
        }
        if cur != section {
            continue;
        }
        let (k, v) = match rest.split_once('=') {
            Some((k, v)) => (k.trim(), v.trim()),
            None => (rest.trim(), "true"),
        };
        if k.eq_ignore_ascii_case(key) {
            let v = v.split([';', '#']).next().unwrap_or("").trim();
            found = Some(v.trim_matches('"').to_string());
        }
    }
    found
}

/// Mounts for `repositoryMetadata` (docs/cli-sandbox.md 5.4) given the
/// layout. The git directories are bound at themselves, so that they are
/// mount points: `.git` cannot be renamed or replaced from inside the
/// sandbox. With `protect`, the files git executes or interprets as
/// commands are read-only, and a missing `hooks/` is masked by an empty
/// read-only directory.
pub fn repository_mounts(layout: &GitLayout, mode: &str, warnings: &mut Vec<String>) -> Vec<Mount> {
    let mut v = Vec::new();
    if mode == "writable" {
        // only the git directories outside the project need binding; the
        // caller binds every gitdir (inside or not) for uniformity
        for d in dirs(layout) {
            v.push(Mount::Bind {
                src: d.clone(),
                dest: d,
                ro: false,
            });
        }
        return v;
    }
    let read_only = mode == "read-only";
    for d in dirs(layout) {
        v.push(Mount::Bind {
            src: d.clone(),
            dest: d,
            ro: read_only,
        });
    }
    if let Some(f) = &layout.dot_git_file {
        v.push(ro(f));
    }
    if read_only {
        return v;
    }
    let mut seen = BTreeSet::new();
    if layout.gitdir != layout.commondir {
        protect_gitdir(&layout.gitdir, false, &mut v, &mut seen, warnings);
    }
    protect_gitdir(&layout.commondir, true, &mut v, &mut seen, warnings);
    // linked worktrees: their pointers and per-worktree config
    if let Ok(rd) = std::fs::read_dir(format!("{}/worktrees", layout.commondir)) {
        let mut names: Vec<String> = rd.flatten().filter_map(|e| e.file_name().into_string().ok()).collect();
        names.sort();
        for n in names {
            let wt = format!("{}/worktrees/{}", layout.commondir, n);
            for f in ["config.worktree", "gitdir", "commondir"] {
                add_existing(&format!("{}/{}", wt, f), &wt, &mut v, &mut seen, warnings);
            }
        }
    }
    // submodules: every git directory below modules/
    walk_modules(
        &format!("{}/modules", layout.commondir),
        &layout.root,
        0,
        &mut v,
        &mut seen,
        warnings,
    );
    if v.len() > MAX_PROTECTED {
        warnings.push(format!(
            "the repository has more than {} protected paths; protecting the first ones only",
            MAX_PROTECTED
        ));
        v.truncate(MAX_PROTECTED);
    }
    v
}

fn dirs(layout: &GitLayout) -> Vec<String> {
    let mut d = vec![layout.commondir.clone()];
    if layout.gitdir != layout.commondir {
        d.push(layout.gitdir.clone());
    }
    d
}

/// Read-only binds for one git directory's config files and hooks.
fn protect_gitdir(g: &str, mask_hooks: bool, v: &mut Vec<Mount>, seen: &mut BTreeSet<String>, w: &mut Vec<String>) {
    for f in ["config", "config.worktree", "commondir", "gitdir"] {
        add_existing(&format!("{}/{}", g, f), g, v, seen, w);
    }
    let hooks = format!("{}/hooks", g);
    if util::lstat(&hooks).is_some() {
        add_existing(&hooks, g, v, seen, w);
    } else if mask_hooks && seen.insert(hooks.clone()) {
        v.push(Mount::EmptyRo { path: hooks });
    }
}

fn walk_modules(
    dir: &str,
    root: &str,
    depth: usize,
    v: &mut Vec<Mount>,
    seen: &mut BTreeSet<String>,
    w: &mut Vec<String>,
) {
    if depth > MAX_MODULE_DEPTH || v.len() > MAX_PROTECTED {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut names: Vec<String> = rd.flatten().filter_map(|e| e.file_name().into_string().ok()).collect();
    names.sort();
    for n in names {
        let p = format!("{}/{}", dir, n);
        match util::lstat(&p) {
            Some(st) if util::is_type(&st, libc::S_IFDIR) => {}
            _ => continue,
        }
        if looks_like_gitdir(&p) {
            protect_gitdir(&p, true, v, seen, w);
            // the submodule's `.git` file in the working tree: rewritten,
            // it would point git on the host at a directory the tool made
            if let Some(wt) = util::read_to_string(&format!("{}/config", p))
                .and_then(|t| config_value(&t, "core", "worktree"))
                .and_then(|wt| util::realpath(&resolve_rel(&p, &wt)))
                .filter(|wt| util::has_path_prefix(wt, root))
            {
                let f = format!("{}/.git", wt);
                if util::lstat(&f).is_some_and(|st| util::is_type(&st, libc::S_IFREG)) {
                    add_existing(&f, root, v, seen, w);
                }
            }
            walk_modules(&format!("{}/modules", p), root, depth + 1, v, seen, w);
        } else {
            // module names may contain slashes: modules/a/b
            walk_modules(&p, root, depth + 1, v, seen, w);
        }
    }
}

/// Read-only bind of `p` if it exists and is (as a realpath) inside `within`.
fn add_existing(p: &str, within: &str, v: &mut Vec<Mount>, seen: &mut BTreeSet<String>, w: &mut Vec<String>) {
    if util::lstat(p).is_none() {
        return;
    }
    match util::realpath(p) {
        Some(r) if r == p && util::has_path_prefix(&r, within) => {
            if seen.insert(r.clone()) {
                v.push(ro(&r));
            }
        }
        _ => w.push(format!(
            "{} is a symbolic link: it is not protected (git on the host follows it)",
            p
        )),
    }
}

/// `projectReadOnly`: read-only binds of project-relative paths. A missing
/// path is masked by an empty read-only directory (bwrap creates the mount
/// point in the project); a symlink is refused (it could name a file
/// outside the project).
pub fn project_read_only(root: &str, entries: &[String], warnings: &mut Vec<String>) -> Vec<Mount> {
    let mut v = Vec::new();
    for e in entries {
        let p = util::build_filename(root, e);
        // every existing ancestor below the root must be a real directory
        let parent_ok = util::realpath(&util::dirname(&p))
            .map(|r| r == util::dirname(&p))
            .unwrap_or(false);
        match util::lstat(&p) {
            None if parent_ok => v.push(Mount::EmptyRo { path: p }),
            None => warnings.push(format!("projectReadOnly {}: parent missing or a link; skipped", e)),
            Some(st) if util::is_type(&st, libc::S_IFLNK) || !parent_ok => {
                warnings.push(format!("projectReadOnly {}: a symbolic link; skipped", e))
            }
            Some(_) => v.push(ro(&p)),
        }
    }
    v
}

/// The warning for a `core.hooksPath` that points into the project and is
/// not covered by `projectReadOnly`.
pub fn hooks_path_warning(layout: &GitLayout, root: &str, read_only: &[String]) -> Option<String> {
    let text = util::read_to_string(&format!("{}/config", layout.commondir))?;
    let hp = config_value(&text, "core", "hookspath")?;
    let abs = util::canonicalize_filename(&resolve_rel(root, &hp));
    if !util::has_path_prefix(&abs, root) {
        return None;
    }
    if read_only
        .iter()
        .any(|r| util::has_path_prefix(&abs, &util::build_filename(root, r)))
    {
        return None;
    }
    Some(format!(
        "core.hooksPath of this repository is {} inside the project: the tool can change those hooks, \
         and git runs them on the host. Add it to projectReadOnly",
        hp
    ))
}

/// The user's git configuration files (`gitConfig`): (host realpath,
/// sandbox path) for `~/.gitconfig` and `$XDG_CONFIG_HOME/git/config`.
pub fn git_config_mounts(home: &str, config_home: &str, sandbox_home: &str) -> Vec<Mount> {
    let mut v = Vec::new();
    for (host, inside) in [
        (format!("{}/.gitconfig", home), format!("{}/.gitconfig", sandbox_home)),
        (
            format!("{}/git/config", config_home),
            format!("{}/.config/git/config", sandbox_home),
        ),
    ] {
        if let Some(r) = util::realpath(&host).filter(|r| util::is_regular(r)) {
            v.push(Mount::Bind {
                src: r,
                dest: inside,
                ro: true,
            });
        }
    }
    v
}

/// One `cli.binds` entry: `~/` in `src` is the real home, in `dest` the
/// sandbox home. Returns (bwrap option, src, dest) or why it is refused.
/// `None` in the Ok case: an optional source that does not exist.
pub fn user_bind(
    b: &CliBind,
    home: &str,
    sandbox_home: &str,
    runtime_dir: &str,
) -> Result<Option<(String, String, String)>, String> {
    let exp = |s: &str, h: &str| match s.strip_prefix("~/") {
        Some(r) => util::build_filename(h, r),
        None => s.to_string(),
    };
    let src = exp(&b.src, home);
    let dest = util::canonicalize_filename(&exp(b.dest.as_deref().unwrap_or(&b.src), sandbox_home));
    if b.create && util::lstat(&src).is_none() {
        let _ = util::mkdir_p(&src, 0o700);
    }
    let Some(real) = util::realpath(&src) else {
        if b.optional {
            return Ok(None);
        }
        return Err(format!("binds: source {} does not exist", b.src));
    };
    let home_real = util::realpath(home).unwrap_or_else(|| home.to_string());
    if util::has_path_prefix(&home_real, &real) {
        return Err(format!("binds: source {} is your home directory or above it", b.src));
    }
    for (bad, what) in [
        (util::build_filename(&home_real, ".var"), "sandbox data"),
        ("/nix/var".to_string(), "Nix state"),
        (runtime_dir.to_string(), "the runtime directory"),
        ("/proc".to_string(), "/proc"),
    ] {
        if util::has_path_prefix(&real, &bad) {
            return Err(format!("binds: source {} is in {} ({})", b.src, bad, what));
        }
    }
    for f in [
        "/",
        "/.flatpak-info",
        "/proc",
        "/run/flatpak",
        "/run/host",
        "/nix",
        "/dev",
        "/etc",
        "/usr",
    ] {
        if dest == f || (f != "/" && util::has_path_prefix(&dest, f)) {
            return Err(format!("binds: destination {} is reserved", dest));
        }
    }
    let opt = match (b.mode.as_str(), b.optional) {
        ("rw", false) => "--bind",
        ("rw", true) => "--bind-try",
        (_, false) => "--ro-bind",
        (_, true) => "--ro-bind-try",
    };
    Ok(Some((opt.to_string(), real, dest)))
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

    fn tmp(tag: &str) -> String {
        let d = std::env::temp_dir().join(format!("flatnix-cli-{}-{}", tag, std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        util::realpath(d.to_str().unwrap()).unwrap()
    }

    fn cli(mode: &str, path: Option<&str>) -> Cli {
        Cli {
            name: "t".into(),
            home: CliHome::default(),
            project: CliProject {
                mode: mode.into(),
                path: path.map(str::to_string),
                repository_metadata: "protect".into(),
                read_only: vec![],
            },
            git_config: true,
            session_bus: false,
            nix_store: "closure".into(),
            nix_daemon: false,
            user_namespaces: false,
            inherit_path: false,
            shell: "/nix/store/0123456789abcdfghijklmnpqrsvwxyz-bash/bin/bash".into(), // pragma: allowlist secret
            binds: vec![],
        }
    }

    fn mkrepo(d: &str) {
        for s in ["objects", "refs", "hooks"] {
            std::fs::create_dir_all(format!("{}/.git/{}", d, s)).unwrap();
        }
        std::fs::write(format!("{}/.git/HEAD", d), "ref: refs/heads/main\n").unwrap();
        std::fs::write(format!("{}/.git/config", d), "[core]\n\tbare = false\n").unwrap();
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
        let (h, rt) = ("/home/u", "/run/user/1000");
        for bad in [
            "/",
            "/home",
            "/home/u",
            "/home/u/.var",
            "/home/u/.var/cli/agent",
            "/home/u/.var/app/x/y",
            "/nix/store/abc",
            "/etc/nixos",
            "/run/user/1000/x",
            "/proc/1",
            "/usr/src",
        ] {
            assert!(refuse_root(bad, h, rt).is_some(), "{}", bad);
        }
        for ok in ["/home/u/src/p", "/srv/p", "/tmp/p", "/home/u/.variable"] {
            assert_eq!(refuse_root(ok, h, rt), None, "{}", ok);
        }
    }

    #[test]
    fn project_root_search() {
        let d = tmp("root");
        mkrepo(&format!("{}/repo", d));
        std::fs::create_dir_all(format!("{}/repo/sub/deep", d)).unwrap();
        std::fs::create_dir_all(format!("{}/plain/x", d)).unwrap();
        std::os::unix::fs::symlink(format!("{}/repo/sub", d), format!("{}/link", d)).unwrap();
        let c = cli("cwd-git-root", None);
        let p = resolve_project(&c, None, &format!("{}/repo/sub/deep", d)).unwrap();
        assert_eq!(p.root, format!("{}/repo", d));
        assert_eq!(p.chdir, format!("{}/repo/sub/deep", d));
        assert!(p.notice.is_none());
        // through a symlinked cwd: realpath first
        let p = resolve_project(&c, None, &format!("{}/link", d)).unwrap();
        assert_eq!(p.root, format!("{}/repo", d));
        assert_eq!(p.chdir, format!("{}/repo/sub", d));
        // no repository: the cwd, with a notice (the temp dir has no .git above)
        let p = resolve_project(&c, None, &format!("{}/plain/x", d)).unwrap();
        if find_git_root(&d).is_none() {
            assert_eq!(p.root, format!("{}/plain/x", d));
            assert!(p.notice.is_some());
        }
        // cwd mode
        let p = resolve_project(&cli("cwd", None), None, &format!("{}/repo/sub", d)).unwrap();
        assert_eq!(p.root, format!("{}/repo/sub", d));
        // fixed path: chdir to it when the cwd is elsewhere
        let pp = format!("{}/repo", d);
        let p = resolve_project(&cli("path", Some(&pp)), None, &format!("{}/plain", d)).unwrap();
        assert_eq!((p.root.as_str(), p.chdir.as_str()), (pp.as_str(), pp.as_str()));
        // --project wins, relative to the cwd
        let p = resolve_project(&c, Some("plain"), &d).unwrap();
        assert_eq!(p.root, format!("{}/plain", d));
        assert!(resolve_project(&c, Some("missing"), &d).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn git_config_scan() {
        let t =
            "[core]\n\tbare = false\n\thooksPath = \"tools/hooks\" ; c\n[remote \"o\"]\n\turl = x\n[Core] fsmonitor\n";
        assert_eq!(config_value(t, "core", "hookspath").as_deref(), Some("tools/hooks"));
        assert_eq!(config_value(t, "core", "fsmonitor").as_deref(), Some("true"));
        assert_eq!(config_value(t, "core", "url"), None);
        assert_eq!(config_value(t, "core", "worktree"), None);
    }

    #[test]
    fn plain_repository_is_protected() {
        let d = tmp("plain");
        mkrepo(&d);
        let l = git_layout(&d).unwrap().unwrap();
        assert_eq!(l.gitdir, format!("{}/.git", d));
        assert_eq!(l.commondir, l.gitdir);
        assert!(l.dot_git_file.is_none());
        let mut w = Vec::new();
        let m = repository_mounts(&l, "protect", &mut w);
        let g = &l.gitdir;
        assert_eq!(
            m[0],
            Mount::Bind {
                src: g.clone(),
                dest: g.clone(),
                ro: false
            }
        );
        assert!(m.contains(&ro(&format!("{}/config", g))));
        assert!(m.contains(&ro(&format!("{}/hooks", g))));
        // missing hooks: masked
        std::fs::remove_dir(format!("{}/hooks", g)).unwrap();
        let m = repository_mounts(&l, "protect", &mut w);
        assert!(m.contains(&Mount::EmptyRo {
            path: format!("{}/hooks", g)
        }));
        // read-only: the whole git directory, nothing else
        let m = repository_mounts(&l, "read-only", &mut w);
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].args()[0], "--ro-bind");
        // a planted symlink is never followed
        std::fs::remove_file(format!("{}/config", g)).unwrap();
        std::os::unix::fs::symlink("/etc/passwd", format!("{}/config", g)).unwrap();
        let mut w = Vec::new();
        let m = repository_mounts(&l, "protect", &mut w);
        assert!(
            !m.iter().any(|x| x.args().iter().any(|a| a.contains("passwd"))),
            "{:?}",
            m
        );
        assert_eq!(w.len(), 1, "{:?}", w);
        // a planted commondir is refused
        std::fs::write(format!("{}/commondir", g), "/etc\n").unwrap();
        assert!(git_layout(&d).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn submodules_are_protected() {
        let d = tmp("sub");
        mkrepo(&d);
        let m = format!("{}/.git/modules/lib/inner", d);
        for s in ["objects", "refs", "hooks", "modules/deep/objects", "modules/deep/refs"] {
            std::fs::create_dir_all(format!("{}/{}", m, s)).unwrap();
        }
        std::fs::write(format!("{}/HEAD", m), "x\n").unwrap();
        std::fs::write(format!("{}/config", m), "[core]\n\tworktree = ../../../../lib/inner\n").unwrap();
        std::fs::write(format!("{}/modules/deep/HEAD", m), "x\n").unwrap();
        std::fs::write(format!("{}/modules/deep/config", m), "").unwrap();
        std::fs::create_dir_all(format!("{}/lib/inner", d)).unwrap();
        std::fs::write(
            format!("{}/lib/inner/.git", d),
            "gitdir: ../../.git/modules/lib/inner\n",
        )
        .unwrap();
        let l = git_layout(&d).unwrap().unwrap();
        let mut w = Vec::new();
        let ms = repository_mounts(&l, "protect", &mut w);
        // the submodule's .git file in the superproject's working tree
        assert!(ms.contains(&ro(&format!("{}/lib/inner/.git", d))), "{:?}", ms);
        assert!(ms.contains(&ro(&format!("{}/config", m))));
        assert!(ms.contains(&ro(&format!("{}/hooks", m))));
        assert!(ms.contains(&ro(&format!("{}/modules/deep/config", m))));
        assert!(ms.contains(&Mount::EmptyRo {
            path: format!("{}/modules/deep/hooks", m)
        }));
        // the submodule's working tree as the project: its .git file points into modules/
        let l = git_layout(&format!("{}/lib/inner", d)).unwrap().unwrap();
        assert_eq!(l.gitdir, m);
        assert_eq!(
            l.dot_git_file.as_deref(),
            Some(format!("{}/lib/inner/.git", d).as_str())
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn linked_worktrees_must_point_back() {
        let d = tmp("wt");
        mkrepo(&format!("{}/main", d));
        let wtd = format!("{}/main/.git/worktrees/wt", d);
        std::fs::create_dir_all(&wtd).unwrap();
        std::fs::write(format!("{}/HEAD", wtd), "x\n").unwrap();
        std::fs::write(format!("{}/commondir", wtd), "../..\n").unwrap();
        std::fs::create_dir_all(format!("{}/wt", d)).unwrap();
        std::fs::write(format!("{}/wt/.git", d), format!("gitdir: {}\n", wtd)).unwrap();
        // no back pointer yet: refused
        assert!(git_layout(&format!("{}/wt", d)).is_err());
        std::fs::write(format!("{}/gitdir", wtd), format!("{}/wt/.git\n", d)).unwrap();
        let l = git_layout(&format!("{}/wt", d)).unwrap().unwrap();
        assert_eq!(l.gitdir, wtd);
        assert_eq!(l.commondir, format!("{}/main/.git", d));
        let mut w = Vec::new();
        let m = repository_mounts(&l, "protect", &mut w);
        // both git directories are mount points, the .git file is read-only
        assert!(m.contains(&Mount::Bind {
            src: l.commondir.clone(),
            dest: l.commondir.clone(),
            ro: false
        }));
        assert!(m.contains(&Mount::Bind {
            src: wtd.clone(),
            dest: wtd.clone(),
            ro: false
        }));
        assert!(m.contains(&ro(&format!("{}/wt/.git", d))));
        assert!(m.contains(&ro(&format!("{}/gitdir", wtd))));
        assert!(m.contains(&ro(&format!("{}/main/.git/config", d))));
        // a .git file naming some other repository is refused
        mkrepo(&format!("{}/other", d));
        std::fs::create_dir_all(format!("{}/evil", d)).unwrap();
        std::fs::write(format!("{}/evil/.git", d), format!("gitdir: {}/other/.git\n", d)).unwrap();
        assert!(git_layout(&format!("{}/evil", d)).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn read_only_project_paths() {
        let d = tmp("ro");
        std::fs::write(format!("{}/.envrc", d), "x").unwrap();
        std::os::unix::fs::symlink("/etc/passwd", format!("{}/link", d)).unwrap();
        let mut w = Vec::new();
        let m = project_read_only(
            &d,
            &[".envrc".into(), "missing".into(), "link".into(), "no/parent".into()],
            &mut w,
        );
        assert_eq!(
            m,
            vec![
                ro(&format!("{}/.envrc", d)),
                Mount::EmptyRo {
                    path: format!("{}/missing", d)
                }
            ]
        );
        assert_eq!(w.len(), 2, "{:?}", w);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn hooks_path_inside_project_warns() {
        let d = tmp("hp");
        mkrepo(&d);
        let l = git_layout(&d).unwrap().unwrap();
        assert!(hooks_path_warning(&l, &d, &[]).is_none());
        std::fs::write(format!("{}/.git/config", d), "[core]\n\thooksPath = .githooks\n").unwrap();
        assert!(hooks_path_warning(&l, &d, &[]).is_some());
        assert!(hooks_path_warning(&l, &d, &[".githooks".into()]).is_none());
        std::fs::write(format!("{}/.git/config", d), "[core]\n\thooksPath = /etc/hooks\n").unwrap();
        assert!(hooks_path_warning(&l, &d, &[]).is_none());
        let _ = std::fs::remove_dir_all(&d);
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
        assert!(user_bind(&b("~/.ssh", Some("/etc/ssh"), "ro", false), &home, &sh, "/run/user/1").is_err());
        let _ = std::fs::remove_dir_all(&d);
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
