# Sandboxes for CLI tools and coding agents

Status: **implemented** (branch `feat/cli-sandbox`, 2026-12-13; revised
after the security review the same day, §11), binding for cli mode.
This document describes the opt-in sandbox for command-line tools, aimed at coding-agent CLIs and other dev tools that you run in a
project directory. The README has the user-facing summary;
`docs/architecture.md` (I4, I5), `docs/interfaces.md` (§2, §3, §4, §5) and
`docs/profile-schema.md` (§10) carry the interface parts. Where the
implementation differs from the original design, §11 says so.

Contents:

1. [Goal and scope](#1-goal-and-scope)
2. [Rule: no per-tool knowledge](#2-rule-no-per-tool-knowledge)
3. [Research](#3-research)
4. [Threat model](#4-threat-model)
5. [Design](#5-design)
6. [Interfaces](#6-interfaces)
7. [Decisions and trade-offs](#7-decisions-and-trade-offs)
8. [Test plan](#8-test-plan)
9. [Implementation plan](#9-implementation-plan)
10. [Open questions](#10-open-questions)
11. [Implementation notes and differences from the design](#11-implementation-notes-and-differences-from-the-design)

---------------------------------------------------------------------------
## 1. Goal and scope

flatnix today sandboxes **GUI apps**. Terminal programs pass through
unsandboxed (architecture.md §5.1 rule 2). That is the right default: a
compiler or `grep` must see your files. One class of terminal programs
is different, though: tools that act on their own, such as coding agents
that read a project, run commands and talk to a remote service. They are
also driven by input you do not control, such as files in the project,
web pages and tool output, which can steer them through prompt injection.
For them you want the opposite default:

* the tool sees **one project directory** (read-write) and **its own
  state**, and nothing else of your home;
* network only if you grant it;
* no access to your desktop session (bus, display, sound, keyring) unless
  you grant it;
* the terminal behaves as usual: TUIs, ^C, ^Z, resizing and exit codes
  work.

What changes for the user:

```nix
security.flatnix.cli.my-agent = {
  package = pkgs.some-agent;   # any package with programs in bin/
  network = true;
};
```

After a rebuild, the programs in `pkgs.some-agent`'s `bin/` are on `PATH`
as wrappers. Run in a project directory, each one starts in a sandbox
that holds that directory and a private home `~/.var/cli/my-agent`. The tool
keeps its configuration, state and login there. You log in once, inside the
sandbox, and flatnix never needs to know where any tool keeps its files.

> **Warning: residual host escape (§4.3).** The project is writable,
> and programs on the host run some project files by themselves:
> version-control hooks and configuration, a `.envrc` that direnv loads
> on `cd`. A tool that writes them gets code run **outside the sandbox**.
> By default the well-known ones are read-only (`protectHostExecuted`,
> §5.4: a repository's configuration and hooks, `.envrc`, `.direnv`, at
> the project root), the one built-in list and a deliberate exception to
> §2. Files the tool **adds**, and repositories below the project root,
> are not covered (§4.3).

A second front end, `flatnix-shell [dir]`, starts a shell (or a given
command) in the same kind of sandbox: a lightweight dev container limited to
one project.

Out of scope: sandboxing every terminal program by default; network
filtering by destination (see §10); macOS.

---------------------------------------------------------------------------
## 2. Rule: no per-tool knowledge

The project owner requires that **nothing in code, data files or module
defaults encode knowledge about specific apps or tools**: no program names,
no tool-specific paths (such as a tool's dot-directory under `~`), no
per-tool flags or presets and no name lists. This design meets that rule as
follows.

* **State location is not configured, it is contained.** The tool gets a
  whole private home as `$HOME` and its XDG directories. Wherever it keeps
  its files, they land there. There is nothing to list per tool.
* **Every behaviour comes from a generic signal or a user option.**
  Generic signals are the capabilities the user grants (`network`,
  `allowSshAgent`, ...), the closure contents the wrapper builder already
  inspects generically (an Electron or Chromium runtime, §5.10),
  protocol and interface names (D-Bus, the portal interfaces, the
  `ssh-auth` socket, the Nix daemon socket) and the terminal's own
  variables (`TERM`, `TERMINFO_DIRS`).
* **The cli path never reads the per-app data** that exists for GUI apps
  (`lib/data/aliases.json`, `excludes.json`, `nix-overrides.json`, the
  Flathub database). No new data file is added.
* **No project format is known either.** An earlier revision knew git's
  repository layout (a `cwd-git-root` project root, protection of the
  repository's configuration and hooks found by following `.git` files
  and `commondir`, binding `~/.gitconfig`). The owner did not accept that
  (§10), and the security review showed the protection was incomplete
  anyway (§11). What it did is now done with generic options the user
  sets: `projectRootMarkers` (names that mark a project root),
  `projectReadOnly` (paths made read-only) and `binds` (host files such
  as a configuration file). Their defaults are empty.
* **The one exception: files the host runs by itself.** The owner
  accepted a single built-in list (§10): the default of
  `protectHostExecuted` (`lib/cli-host-executed.nix`), project-relative
  paths that widespread host programs run or obey without being asked
  (`.git/config`, `.git/config.worktree`, `.git/hooks`, `.envrc`,
  `.direnv`). The justification is that these are
  security-critical conventions of tools on the **host**, which the
  sandbox exists to protect, not configuration of the sandboxed tool.
  The list is data in one Nix file: the launcher and the builder only
  see a list of paths ("read-only if present", §5.4), parse no file
  format and follow no `.git` file. An entry belongs on the list only if
  a widespread host program executes code from it on its own (prompt,
  `cd`, any command in the project) and it is not ordinary project
  content; the user can shorten or empty the list.
* **Docs** explain the generic options and show how to set them for a
  common case (a git checkout) as an example. Apart from that one list
  they ship no presets: no data file and no code path names a tool.

---------------------------------------------------------------------------
## 3. Research

### 3.1 What coding-agent CLIs need

Looking at the common agent CLIs and the sandboxes people build around them
(§3.2), they all need the same things. None of them needs anything tool
specific from the sandbox:

| need | how they get it | design answer |
|---|---|---|
| configuration, session state, history, auth token | files under `$HOME` (a dot-directory or `$XDG_CONFIG_HOME`/`$XDG_DATA_HOME`/`$XDG_STATE_HOME`), sometimes an API key in an environment variable | private home (§5.2); `envPassthrough` for keys |
| network | HTTPS to the vendor's API; for login a browser redirect to a `127.0.0.1` callback, or a device code you type in a browser | `network` shares the host network namespace, so a host browser reaches the callback; `portals` lets `xdg-open` open the browser (§5.7) |
| the project | read-write at its real path; often the repository root rather than the cwd, so that the root's instruction files and the repository are visible | `projectDir`, `projectRootMarkers` (§5.3) |
| a terminal | full-screen TUI, raw mode, `SIGWINCH`, ^C | the launcher's supervisor (architecture.md §6.12), unchanged |
| tools | `git`, `rg`, language toolchains, often a shell and `node`/`python` from `PATH` | `extraPackages`, `inheritPath`, `allowNixDaemon` (§5.8, §5.9) |
| optionally git push | `ssh-agent`, `~/.ssh/known_hosts`, git config | `allowSshAgent`, `binds` (the user lists the files) |
| optionally their own sandbox for the commands they run | bubblewrap (needs user namespaces), or Landlock plus seccomp (needs none), or a container engine | §5.10 |

### 3.2 Prior art

* **numtide/claudebox** (bubblewrap, Nix): shadows `$HOME` but binds the
  tool's own dot-directory from the real home; the project's parent is
  read-only; SSH agent, GPG agent and `$XDG_RUNTIME_DIR` are opt-in. It
  states it is "not a security boundary".
* **aibox** (bubblewrap, Nix): `$HOME` is a tmpfs skeleton; a hard-coded
  list of agent state directories is bound back read-write; the
  environment is **not** cleared (API tokens pass through); the Nix daemon
  socket and `/nix/store` are bound; nested user namespaces are allowed.
  It describes itself as accident protection, not containment.
* Other bwrap- and Landlock-based wrappers (ai-jail, jail-nix based
  "jailed agents", cplt, agent-locker, agentpen) combine bubblewrap,
  Landlock and seccomp. agentpen adds a separate network namespace with
  `passt` and nftables. agent-locker blocks `TIOCSTI`.
* Agent CLIs with a built-in sandbox use either bubblewrap (which needs
  unprivileged user namespaces, so it fails inside another bwrap started
  with `--disable-userns`, inside many containers and under the AppArmor
  userns restriction of some distributions) or Landlock plus seccomp (which
  needs no namespace and nests). One of them offers a documented "weaker
  nested sandbox" mode for exactly this case.

What flatnix does differently: **no list of tool directories** (claudebox
and aibox both bind per-tool paths), an **environment allowlist** instead of
a pass-through, Flatpak's seccomp filter and namespace setup, and the
existing supervisor for terminals and signals.

### 3.3 The nesting problem

flatnix's sandbox has `--unshare-user --disable-userns` and Flatpak's
seccomp filter, which returns `EPERM` for `unshare`, `setns`, `mount`,
`umount2`, `pivot_root`, `chroot` and `clone(CLONE_NEWUSER)`, and `ENOSYS`
for `clone3` and the new mount API. A tool that starts its own bubblewrap
therefore fails inside flatnix. The fix belongs in the tool or in the
user's configuration of it (most such tools let you turn their own sandbox
off when an outer one exists). flatnix offers one **generic** switch for
the other case, `allowUserNamespaces` (§5.10), off by default. It never
looks at which tool is running.

Even with user namespaces allowed, a nested bubblewrap that mounts a fresh
`/proc` might fail: bwrap's own `--proc` covers parts of `/proc` with
read-only mounts, those are locked in a nested user namespace, and the
kernel can then refuse a new procfs (`mount_too_revealing`); some tools
offer a "no proc" mode for containers for this reason. **Result
(vm-cli-grants, nixos-unstable kernel, 2026-12-13):** with
`allowUserNamespaces`, `unshare -U`, a nested `bwrap --ro-bind / / --dev
/dev` and the same with `--proc /proc` all work. The test asserts it, so a
kernel that starts refusing it shows up as a test failure.

---------------------------------------------------------------------------
## 4. Threat model

### 4.1 Attacker and assets

As for GUI apps (architecture.md §1), the **sandboxed program is
untrusted**. Here that includes every command it runs, everything it
downloads, and an adversary who controls its input (a malicious file in the
project, a web page, a poisoned dependency). The launcher, bwrap, the Nix
configuration and the user's other processes are trusted.

Assets the sandbox protects: the rest of the home directory (SSH and GPG
keys, cloud and package-registry credentials, browser profiles, password
stores, other repositories, shell start-up files), the desktop session
(session and system bus, display, clipboard, sound, keyring, portals), host
processes, other sandboxes' data, the Nix store's integrity and the host's
`/etc` and `/run`.

### 4.2 What the tool gets by design

The tool needs these to work, so the sandbox does not protect them:

* **The project, read-write.** The tool can read every file in it,
  including untracked secrets such as `.env` files, and can delete or
  rewrite it, including git history. Keep a remote or a backup.
* **Its private home**, including its auth token and the history of every
  session, from every project unless `homePerProject` is set (§5.2).
* **The network** when `network = true`. With the project and the token in
  reach, **exfiltration is possible** and the sandbox does not try to
  prevent it. The host network namespace is shared, as with Flatpak's
  `--share=network`, so the tool can also reach services listening on the
  host's loopback (databases, dev servers, local model servers) and
  **abstract Unix sockets** of the host (for example an X11 server's
  abstract socket). Landlock scoping (§5.12) closes the abstract sockets
  where the kernel offers it; a separate network mode (§10) would close
  the loopback.
* **The terminal.** The tool writes to your terminal, so it can send escape
  sequences (title, hyperlinks, OSC 52 clipboard writes on terminals that
  allow it). Injecting input into the terminal (`TIOCSTI`, `TIOCLINUX`) is
  blocked by the seccomp filter.

### 4.3 Residual host escape: code you run later

The tool writes files that **you**, or programs on the host acting for
you, later run. This is the main residual risk, and no sandbox around the
tool can close it:

* host programs run some project files **implicitly**. Git is the
  common case: the repository's `config` (`core.fsmonitor`, `core.pager`,
  `core.sshCommand`, filter and diff drivers, aliases) and `hooks/*` run
  commands, often from a shell prompt that calls git on every `cd`.
  `protectHostExecuted` (by default) and `projectReadOnly` (§5.4) make
  such files read-only, but only the paths they name: the security
  review ran code on the host through files the tool **adds**, which a
  list of paths cannot cover (masking a missing `commondir` breaks git
  on the host, which then fails to read it):
  a `commondir` file (git then loads the configuration and hooks of a
  directory the tool made; the existing `commondir` of a linked worktree,
  `.git/worktrees/<name>/commondir`, is writable too, so a worktree
  **outside** the project, which the tool cannot see, runs the
  configuration of a directory the tool made inside it on its next
  `git status`), a `config.worktree` file (with
  `extensions.worktreeConfig`), a nested repository recorded as a
  gitlink in the index (a plain `git status` in the user's checkout runs
  `git status` in it, with its configuration), a repository in a
  subdirectory (runs when a git-aware prompt shows that directory), and a
  planted `rebase-merge/git-rebase-todo` with `exec` lines (runs on
  `git rebase --continue`). In a superproject the submodules' git
  directories (`.git/modules/*`, with their `config` and `hooks`) and the
  submodules' `.git` files stay writable, and `git status` in the
  superproject runs `git status` in each submodule; the default does not
  follow them (a gitlink reaches the same trigger anyway). Repositories
  that **already exist** below the project root are not protected
  either: every path is relative to the root, so when the root is a
  directory of checkouts (`cd ~/src` and start the tool), a workspace
  with vendored clones or a repository with a nested one that is not a
  submodule, each `sub/.git/config` and `sub/.git/hooks` stays writable
  (`projectRootMarkers` does not help when the root has no marker). The
  launcher prints a notice when the root has none of the entries but a
  directory directly below it does (§5.4). A missing
  default path (no `.envrc`, no `.git` yet) can be created (§5.4). Git's
  own `diff.ignoreSubmodules = dirty` stops the `git status` trigger of
  the gitlink case, not `git diff` (`all` stopped `status`, `diff`,
  `diff HEAD` and `commit --dry-run` in a check with git 2.56); that is a
  setting of the user's git, not of flatnix;
* build files, scripts, `.envrc` (direnv runs it on `cd`), a flake's
  `shellHook`, editor task files and the code itself are ordinary project
  files. Anything the tool changed there is code the tool wrote.

What to do: review the diff before you run anything on the host; run
git and builds on the project inside `flatnix-shell` (§5.11) after a
session; or inspect the repository directory and new nested repositories
first. `protectHostExecuted` and `projectReadOnly` are defence in depth,
not a boundary: they stop a tool that edits the well-known files
(`pre-commit install`, `git config core.hooksPath`, a prompt-injected
"add this hook"), not one that sets out to get around them.

The same holds for a directory you bind read-write (`binds`, §5.5), such
as a tool's state directory in your real home: if a program on the host
later runs or loads files from it (hooks, plugins, a settings file that
defines commands), the tool can change them. The bind's `readOnly` keeps
the paths you name read-only, with the rules and the limits of
`projectReadOnly`: a file the tool adds elsewhere in the directory is not
covered. A `readOnly` path that the sandbox could also write through the
project root or another writable mount refuses the launch (§5.5).

### 4.4 Grants that change the model

| grant | what the tool can then do |
|---|---|
| `allowNixDaemon` | build and realise arbitrary derivations through the host's daemon. Builds are sandboxed by Nix only when the host's `nix.settings.sandbox` is `true` (with `"relaxed"` any client may opt out with `__noChroot`; the NixOS module warns). Fixed-output derivations and substituters fetch from the network, **even with `network = false`**, so it is an exfiltration channel; fixed-output builds also run in the host's network namespace, so the tool can talk to services on the host's loopback (`127.0.0.1`) and abstract sockets and read their answers through the build log, **even with `network = false`** and outside Landlock's scope (§5.9). It can fill the disk and read the whole `/nix/store`. **If your user is in `nix.settings.trusted-users`, this grant is equivalent to root** (a trusted client can disable the build sandbox and add substituters), and the module warns (§5.9) |
| `allowSshAgent` | use (not read) every key in your agent, for any host, for as long as it runs. Prefer an agent with only a deploy key, or confirm-on-use keys (`ssh-add -c`) |
| `allowUserNamespaces` | create user, mount, pid and network namespaces: the kernel's user-namespace attack surface (historically a frequent source of local privilege escalations), and a flatnix-only seccomp variant instead of Flatpak's filter. It cannot undo the outer sandbox's mounts (they are locked in a nested namespace) |
| `portals` | call xdg-desktop-portal interfaces as app `org.flatnix.cli.<name>` (open URLs, notifications, the file chooser). Each portal applies its own consent |
| `permissions` | anything a Flatpak finish-arg grants (§6.1), with the same meaning as for GUI apps |

### 4.5 Invariants

The GUI invariants I1-I8 hold for cli sandboxes, with two scoped changes:

* **I4** gains: "unless the profile has `cli.userNamespaces = true`; then
  `--disable-userns` is omitted and the seccomp file is the flatnix-only
  `userns` variant (§5.10)".
* **I5** gains: "unless the profile has `cli.nixStore = "all"`; then
  `/nix/store` is bound read-only as a whole (never `/nix/var` except the
  daemon socket with `cli.nixDaemon`)".

New invariants for cli profiles:

| # | invariant |
|---|---|
| C1 | The project root is never `/`, `$HOME` or an ancestor of it, a directory under `/nix`, `/proc`, `/sys`, `/dev`, `/run`, `/etc`, `/boot` or `/usr`, `$XDG_RUNTIME_DIR`, `~/.var` or anything below `~/.var`. Nor is it a directory every user can write (`/tmp`, `/var/tmp`: other programs keep sockets there, and a socket works across the network namespace), or a directory that directly holds one (`/var`). The check runs on the realpath, and on the directory the launcher opened once and binds by fd; a violation is exit 125 with a message naming the option to use. Nor is it chosen through a symbolic link that is not owned by root and leads out of the directory that holds it (the working directory as `$PWD` names it, or `--project DIR`): exit 125 |
| C2 | No session bus, system bus, a11y bus, Wayland, X11, PulseAudio, PipeWire, document portal, GPU device or host font/icon mount unless the profile grants it (`portals`, `permissions`) |
| C3 | A private home is mounted only into the sandboxes of its own entry. `~/.var/cli` is hidden (an empty tmpfs) in every other flatnix sandbox, GUI or cli, that can see the home directory, as `~/.var/app` is |
| C4 | Each `projectReadOnly` path, and each `protectHostExecuted` path that exists at launch, or the first component on the way to it that is not a directory, is read-only; a missing `projectReadOnly` path is an empty read-only directory, so the tool cannot create it (a missing `protectHostExecuted` path gets no mount); the directories above it are mount points, so they cannot be renamed or replaced. Bind sources are opened below the project root without following a link; a symbolic link on the way is exit 125 (for both options). Only listed paths are covered (§4.3). The `readOnly` paths of a read-write `binds` entry get the same treatment below the bind's source, which is opened once and bound by fd (§5.5) |
| C5 | The environment is the host allowlist of architecture.md §6.6 plus the terminal allowlist (§5.6) plus only the names the user lists. No `SSH_AUTH_SOCK`, `DBUS_*`, `DISPLAY`, `WAYLAND_DISPLAY`, `NIX_*` or `PATH` from the host unless granted |

---------------------------------------------------------------------------
## 5. Design

### 5.1 Overview

A **cli profile** is an ordinary flatnix profile (same launcher, same
bwrap argv order, same instance directory and `/.flatpak-info`, same
seccomp filter, same supervisor) with an extra top-level `cli` object
(§6.2). The object switches the launcher into cli mode:

```
EVAL                                   BUILD                                  LAUNCH
security.flatnix.cli.<name> ─┐         flatnix-mkprofile wrap-cli            bin/<prog>: exec flatnix-run --profile P -- <orig prog> "$@"
  package, programs,         ├─ lib ─▶  no classification, no app-ID lookup,   flatnix-shell [-s name] [dir] [-- cmd]
  extraPackages, options     │ wrapCli   no DB; base context = empty;         flatnix-run (cli mode)
                             │           layers = options, then permissions    1. resolve project root (cwd, marker or path) + C1
 wrapper on PATH (hiPrio) ◀──┘           closure = package + shell +            2. private home ~/.var/cli/<name>[/by-project/…]
 flatnix-shell (one script               extraPackages + sh/env providers      3. GUI steps that the context grants, nothing else
  naming every entry's profile)          writes share/flatnix/<id>.profile.json  4. project, read-only paths, nix, binds (step M), chdir
                                         and bin/<prog> wrappers               5. supervise as today (§6.12)
```

App ID: `org.flatnix.cli.<name>`. `<name>` (the option key) must match
`^[A-Za-z_][A-Za-z0-9_-]{0,63}$`; the dash is allowed because it is the
last ID element. The ID is used where every flatnix ID is: the instance
directory, `flatpak ps`, the systemd scope, the per-app `tmp`, and the
portal identity when `portals` is set. It never collides with a Flathub ID.

The Flatpak identity stays (`/.flatpak-info`, `container=flatpak`,
`FLATPAK_ID`). A tool that detects Flatpak and calls `flatpak-spawn --host`
fails closed: there is no session bus, and with `portals` the proxy does not
allow `org.freedesktop.Flatpak`.

### 5.2 Private home

* Path: `~/.var/cli/<name>` (0700), created by the launcher with the
  `mkdir_open_beneath` helper (no symlink following), like
  `~/.var/app/<id>`.
* Inside the sandbox it is bound **at its real path** and is `$HOME`. The
  synthesized `/etc/passwd` names it as the home directory, so tools that
  use `getpwuid()` instead of `$HOME` agree. `XDG_CONFIG_HOME`,
  `XDG_DATA_HOME`, `XDG_CACHE_HOME` and `XDG_STATE_HOME` are the XDG
  defaults below it (`.config`, `.local/share`, `.cache`, `.local/state`),
  so the tool behaves as in a fresh home. `HOST_XDG_*_HOME` are not set.
* The real `$HOME` is the usual empty tmpfs (architecture.md §6.3). The
  private home, the project and the read-only project paths are mounted at
  their real paths on top of it, so bwrap creates mount points only in
  that tmpfs, never inside the private home or the real home on disk.
* `~/.var/app` is not created and `/var/{cache,data,config,tmp}` are not
  bound: they are Flatpak app conventions.
* `homePerProject = true`: the home is
  `~/.var/cli/<name>/by-project/<16 hex of sha256(project realpath)>-<basename>`.
  Each project then has its own state and history, and a prompt injected in
  one project cannot read another project's transcripts. The cost: you log
  in once **per project**, because flatnix cannot split the token from the
  history without knowing the tool.

Logging in: the tool runs its usual flow inside the sandbox. A device-code
flow works with `network`. A browser flow with a `127.0.0.1` callback works
with `network`, because the host network namespace is shared: copy the URL
into your browser, or set `portals = true` so that `xdg-open` opens it
through the OpenURI portal. An API key can come from your environment
(`envPassthrough`) or a file in the private home.

### 5.3 Project directory

`projectDir` selects the project root; the cwd selects nothing else.

| value | project root |
|---|---|
| `"cwd"` (default) | `realpath(cwd)`; with `projectRootMarkers`, the nearest ancestor of it (itself included) that has an entry with one of those names (any type, by `lstat`), else the cwd with a one-line notice on stderr |
| a path | that path (realpath), whatever the cwd |

`projectRootMarkers` (list of file names, default `[ ]`) is the user's
description of their projects, for example `[ ".git" ]` or
`[ "flake.nix" ]`. The launcher attaches no meaning to the names.

`flatnix-run --project DIR` (used by `flatnix-shell DIR`) overrides it for
one launch. The caller is trusted, so this is not a privilege, but C1
still applies.

**Planted links (security review).** The tool can create symbolic links
in its project. If the user later works in `notes`, a link the tool made
to `~/.ssh`, `realpath(cwd)` would make `~/.ssh` the next project. So
when `$PWD` names the working directory (same inode) through a link that
is not owned by root and leads out of the directory that holds it, the
launch is refused (exit 125); the message says to `cd` to the real path or
to name the project. `--project DIR` gets the same check on DIR. A link
that stays inside its directory (`docs -> real-docs`) and system links
(owned by root, such as a symlinked `/home`) are accepted. A convenience
link of your own that leads elsewhere (`~/src -> /data/src`) is refused
too: use the real path. The check needs `$PWD`: a shell that resolves
links on `cd` (`set -P`, or zsh's `chase_links`) sets `$PWD` to the real
path, so a planted link that leads to a directory C1 does not refuse is
not noticed there. Look where you `cd` in a project a tool has written.

Then:

1. The root is opened once (`O_PATH`), and the launcher checks that the
   kernel names the opened directory exactly like the chosen root. Another
   running sandbox that can write the root's parent (a sandbox started in
   `~/src/mono` while the next one starts in `~/src/mono/pkg`) could
   otherwise swap the directory for a link to `$HOME` between the checks
   and bwrap's mount (security review). A swap is exit 125; a swap after
   the open changes nothing, because the fd is what is bound.
2. C1 check on that directory (§4.5). Typical failure: a home directory
   that itself has a root marker (a home directory kept in git, with
   `projectRootMarkers = [ ".git" ]`) resolves to `$HOME`. The message
   names `projectRootMarkers`, `projectDir` and `flatnix-shell DIR`.
   `cd /tmp` and then starting the tool is refused as well: the shared
   temporary directory holds other programs' sockets (a terminal
   multiplexer's, an X server's), and a sandbox that can connect to them
   can run commands on the host (security review). Use a directory of
   your own below it (`/tmp/scratch`).
3. `--bind-fd <fd> <root>` (step M, after the home tmpfs and the private
   home), from the fd of step 1.
4. `--chdir <realpath(cwd)>` if the cwd is inside the root, else
   `--chdir <root>`. bwrap's implicit "chdir to the old cwd, else `$HOME`"
   is not relied on.

### 5.4 Read-only project paths

Two options name project-relative paths that are made read-only:

* `protectHostExecuted` (default: the list in `lib/cli-host-executed.nix`,
  §2) names files that host programs run or obey by themselves:
  `.git/config`, `.git/config.worktree`, `.git/hooks`, `.envrc`,
  `.direnv`. Only paths that **exist** at launch are
  protected; a missing one gets no mount. The user can shorten the list
  or set `[ ]`; the report then flags the entry
  (`CHECK: host-executed paths writable: …`). No warning: the default
  is the documented behaviour, and turning it off is a deliberate
  choice.
* `projectReadOnly` (default `[ ]`) names further paths of the user's
  own (a `mise.toml` the shell trusts, the directory `core.hooksPath`
  names). A missing one is masked, so the tool cannot create it.

The builder passes them to the profile as `project.readOnlyIfPresent`
and `project.readOnly`; the launcher knows no names. For each entry it
walks the path from the root (C4):

* the path itself, or the first component on the way that is a file
  instead of a directory, is bound read-only at itself. When `.git` is a
  file (a linked worktree, a submodule checkout), `.git/config` thus
  protects the `.git` file: the tool cannot point it at a git directory
  of its own. In a linked worktree or a submodule checkout the git
  directory it names is outside the project and then not visible at all
  (§11). **Not covered:** a git directory that the `.git` file names
  *inside* the project, as in the bare-repository layout (`.bare/` plus a
  `.git` file with `gitdir: ./.bare`, worktrees in subdirectories) or
  after `git init --separate-git-dir=<directory in the project>`. Its
  `config` and `hooks` stay writable, and no notice is printed, because
  the launcher parses no file. Users of such a layout add those paths
  to `projectReadOnly` (e.g. `[ ".bare/config" ".bare/hooks" ]`);
* a path that cannot be checked because a directory on the way is not
  searchable (`EACCES`), or any other error than "does not exist",
  refuses the launch (exit 125) with the path and the directory's mode,
  for both options. Before the security audit of 2026-12-16 such a path
  counted as missing, so a tool could `chmod 000 .git` in one session and
  have the next one start without any `.git` protection;
* if a component is missing: for `projectReadOnly` the first missing one
  gets an empty read-only directory (`--tmpfs` followed by
  `--remount-ro`), so neither it nor anything below it can be created;
  for `protectHostExecuted` the entry is skipped (no mount, not even for
  the directories above it);
* every directory above it is bound read-write at itself. That changes
  nothing about access, but makes it a mount point: the tool cannot
  rename it (`EBUSY`) and put a directory of its own in its place;
* a symbolic link on the way refuses the launch (exit 125), for both
  options: the path cannot be protected, and a launch that silently left
  it writable would fail open. For a `protectHostExecuted` entry the
  message says that a tool (possibly a sandboxed one) may have planted
  the link and asks to check and remove it; it does not suggest dropping
  the entry;
* bind sources are passed as file descriptors (`--ro-bind-fd`,
  `--bind-fd`) that the launcher opens below the project root,
  component by component with `O_NOFOLLOW`, so a link swapped in after
  the check cannot redirect a bind.

A path below a read-only entry is never bound read-write again; a path
in both lists is masked when missing. For a git checkout the default
keeps the repository writable (objects, refs, the index: commits work)
while its configuration and hooks are not, and `.git` cannot be renamed.
Git commands that write the configuration (`git config`, `git remote
add`, setting an upstream branch, `git submodule init`) fail inside.

Why missing defaults are not masked: bubblewrap needs a mount point, and
it creates it in the project on the host, where it stays (§11: removing
it would lift the mask of another sandbox on the same project). An empty
`.git` directory in every project a tool ever ran in would make it look
like a repository root to editors and to `projectRootMarkers`, and block
`git init` inside; an empty `.envrc` directory or file makes direnv
complain on every `cd`. For direnv a new `.envrc` still needs `direnv
allow` (unless the directory is trusted by prefix); a new repository is
like any repository the tool creates (§4.3). A user who wants a missing
path blocked lists it in `projectReadOnly` and accepts the mount point.

Every entry is relative to the project root: a repository below it (the
root is a directory of checkouts, or a repository holds another one) is
not protected. When the root has none of the first components of the
`protectHostExecuted` entries (`.git`, `.envrc`, `.direnv` by default)
but a directory directly below it has one, the launcher prints a notice
naming those directories (one `readdir` of the root; no name is known to
the launcher, it only compares the entries' first components). Starting
the tool inside such a repository makes it the project.

§4.3 lists what this does **not** cover: files the tool adds, such as a
`commondir` file or a nested repository, and repositories below the root.

### 5.5 Base context, sockets and buses

The base context is **empty**: no `shared`, `sockets`, `devices`,
`features` or `filesystems`. The cli options become context layers, then
the user's `permissions` are applied in order, with the same parser and
merge as `apps.<n>.permissions`:

| option | layer |
|---|---|
| `network = true` | `--share=network` |
| `allowSshAgent = true` | `--socket=ssh-auth` (existing code: `SSH_AUTH_SOCK=/run/flatpak/ssh-auth`) |
| `portals = true` | session bus through `xdg-dbus-proxy` with Flatpak's default rules only (portal calls, no talk names) |
| `permissions = [ … ]` | as given, e.g. `--socket=wayland` for a tool that pastes images, `--device=dri` |

Steps the launcher **skips in cli mode** unless the context grants them
(C2): the session-bus proxy (started only with `portals` or a
`sessionBus` policy), the system-bus proxy (only with a `systemBus`
policy), the a11y proxy (never), the document portal mount (only with
`portals`), fonts, icon farms and GPU host closures (only with a display
socket or `devices=dri`). Without a session bus,
`DBUS_SESSION_BUS_ADDRESS` is absent and `/.flatpak-info` gets
`[Instance] session-bus-proxy` only when a proxy runs.

**`binds`** (generic): `{ src; dest ? null; mode ? "ro"; optional ? false;
create ? false; readOnly ? [ ]; }`. In `src`, `~` is your real home; in `dest`, `~` is the
sandbox's home (the private home); `dest` defaults to `src` (with `~` the
private home). Validation is that of `extraBinds` (architecture.md §6.11)
plus: no `src` at or above `$HOME`, under `~/.var` or under `/nix/var`.
A read-only bind whose symlinks lead into the store (a NixOS
`environment.etc` directory) gets those store paths with their closures,
as for `extraBinds`.
Examples: `{ src = "~/.ssh/known_hosts"; }` for `git push` over SSH;
`{ src = "~/.gitconfig"; optional = true; }` for your git identity. A
bound configuration file is readable by the tool, including any token in
it (an `http.extraHeader`, a credential helper's arguments). Commit
signing needs the agent socket (`allowSshAgent`, or `permissions = [
"--socket=gpg-agent" ]`).

**Read-only paths in a read-write bind** (`readOnly`). A user may bind a
tool's state directory from the real home read-write (to share it with
the same tool run outside the sandbox), but some files in it are run or
loaded later by programs on the host: hooks, plugins, a settings file
that defines commands. `readOnly` lists paths relative to `src` that stay
read-only:

```nix
binds = [ {
  src = "~/.config/some-tool";
  mode = "rw";
  readOnly = [ "hooks" "plugins" "settings.json" ];
} ];
```

The launcher applies the walk of `projectReadOnly` (§5.4) below the
bind's source, with the mounts at the bind's destination: the path, or
the first component on the way that is not a directory, is bound
read-only; a missing one is masked by an empty read-only directory, so
the tool cannot create it; the directories above it are mount points that
cannot be renamed; a symbolic link on the way refuses the launch (exit
125). The source is opened once (`O_PATH`, checked to be the directory
that was resolved) and bound by fd, and every read-only path is opened
below that fd without following a link, so the bind and its protection
are the same directory even if another running sandbox swaps a component.
As in the project, the mask of a missing path stays on the host as an
empty directory in `src` (§11); if a host program expects a file there,
create the file before the first launch. `readOnly` needs `mode = "rw"`
and a directory as `src` (the builder and the launcher refuse anything
else). There is no default list: flatnix does not know where any tool
keeps what.

The protection mounts exist only below the bind's destination. When the
same host directory is also writable through another mount, the launch is
refused (exit 125) rather than leaving the path writable there: a
`readOnly` path (at its host path below the source's realpath) that is
at, above or below the project root (bound read-write at its real path,
so a tool started in `src` or in a directory above it), another
read-write bind's source (a later bind of a parent directory would also
cover this bind's destination), a read-write `extraBinds` source or a
read-write filesystem grant. Start the tool elsewhere, or drop the
overlapping grant.

**`/etc`.** A cli sandbox gets the `/etc` that flatnix synthesizes for
every sandbox (`passwd`, `group`, `nsswitch.conf`, `machine-id`, the
time zone, the CA bundle, the resolver files; architecture.md §6.3 B)
plus `/etc/hostname`, written from `uname()`'s node name: the UTS
namespace is not unshared (as in Flatpak), so `uname -n` and `hostname`
show the host name anyway, and tools that read the file (shell prompts,
logs) see the same name. GUI sandboxes do not get the file, as in
Flatpak. `/etc` stays a reserved destination for `binds`; the Nix
configuration comes with `allowNixDaemon` (§5.9).

### 5.6 Environment

envp is built as for GUI apps (architecture.md §6.6: allowlist, then
defaults, then context `[Environment]`, then flatnix variables), with
these cli rules:

* `HOME`, `XDG_*_HOME`: the private home (§5.2). `SHELL`: the profile's
  shell (§5.11). `PATH`: §5.8.
* **Terminal allowlist** (in addition to the host allowlist): `COLUMNS`,
  `LINES`, `TERM_PROGRAM`, `TERM_PROGRAM_VERSION`, `COLORFGBG`,
  `NO_COLOR`, `FORCE_COLOR`, `CLICOLOR`, `CLICOLOR_FORCE`. These are
  conventions many terminals and programs share, which TUIs read to
  choose colours and key handling; variables of one terminal or library
  are not passed (add them with `envPassthrough`).
* **Terminal database.** `TERMINFO_DIRS` and `TERMINFO` on NixOS point into
  profiles (`/run/current-system/sw/share/terminfo`) that the sandbox
  does not have, so a TUI under a less common `$TERM` would fail with
  "unknown terminal". The launcher walks those directories like an icon
  farm (architecture.md §6.4): only `<package>/share/terminfo` of each
  link target is bound read-only, and `TERMINFO_DIRS` is rewritten to
  them. A `TERMINFO` directory is bound read-only at its path only when it
  is in the store; elsewhere it is dropped (it could be a directory the
  tool writes).
* `envPassthrough` (names) and `env` (fixed values, null = unset), as for
  apps. A passed-through secret is of course visible to the tool. It is
  also in the instance's `run-environ` on the host (0400, as in Flatpak).

### 5.7 Network

`network = false` (default) is `--unshare-net`: loopback only. Neither
login nor the vendor's API works then; it is for offline tools and for
`flatnix-shell`.

`network = true` is Flatpak's `--share=network`: the host network
namespace, with DNS from the session helper's monitor or the host
`resolv.conf` (architecture.md §6.3 B). §4.2 lists what that exposes.

### 5.8 Tools on `PATH`

`PATH` inside is, in order: the package's `bin` directories (the
**original** programs, so a program can call its siblings), then each
`extraPackages` entry's `bin`, the shell, `coreutils`, `bash`. Everything
on it is in the closure, as for GUI apps.

* `extraPackages` (build time) is how a tool gets `git`, `rg`, a
  compiler: you choose them.
* `inheritPath = true` (default `false`) additionally keeps the caller's
  `PATH` entries that resolve into `/nix/store` (a `nix develop` or
  `nix shell` environment, never a profile such as
  `/run/current-system/sw`) and binds their closures read-only, through
  the host-closure machinery and its cache (architecture.md §6.4). The
  devshell's other variables pass only through `envPassthrough`. With
  `nixStore = "all"` no closure computation is needed.
* `nixStore = "all"` binds `/nix/store` read-only as a whole (I5 change),
  so any store path the user names is reachable. It costs one mount instead
  of thousands and lists everything in the store.

### 5.9 Nix daemon (`allowNixDaemon`)

Off by default. When on:

* `nixStore` is forced to `"all"`: anything the daemon builds lands in
  `/nix/store` and must be visible;
* `/nix/var/nix/daemon-socket/socket` is bound read-only (a socket on a
  read-only mount still accepts `connect`, as Wayland and PulseAudio
  sockets do in Flatpak), `NIX_REMOTE=daemon` is set, the host's Nix
  configuration is bound (below), and the module adds
  `config.nix.package` to `extraPackages`;
* **the host's Nix configuration.** Each entry directly in `/etc/nix`
  whose resolved target is a regular file **every user can read** is
  bound read-only at `/etc/nix/<name>`, from that target. On NixOS
  `/etc/nix/nix.conf`, `registry.json` and `machines` are links into
  `/etc/static`, which the sandbox does not have (and which stays a
  reserved destination for `binds`); binding the links' directory left
  them dangling, so `nix` inside ran without the host's settings (no
  `experimental-features`, no substituters). Now `nix` inside reads the
  same `nix.conf` as on the host. On NixOS the generated files are in the
  store, which the sandbox sees as a whole anyway, so they disclose
  nothing new. Anything written directly in a world-readable `nix.conf`
  (such as `access-tokens`, which a non-NixOS host may keep in a plain
  0644 `/etc/nix/nix.conf`) is visible inside: keep secrets in a file
  only some users can read and pull it in with `!include`.
  Left out: files only some users can read, which is how credentials are
  kept (a `netrc` of mode 0600 or 0640, a signing key, a secret managed
  outside the store), directories, and files outside `/etc/nix` that
  `nix.conf` includes. On the host the client only reads such a file when
  your user may; the daemon (root) reads its own `netrc-file` for
  substitution either way. A file left out is absent inside, so pull it in
  with `!include` (skipped when missing), not `include`: a plain
  `include` of a missing file makes `nix` fail inside the sandbox (the
  launcher reports what it left out with `FLATNIX_DEBUG`). To give the tool a credentials file, bind it
  to a path of the private home and name it there: `binds = [ { src =
  "/run/secrets/nix-netrc"; dest = "~/.config/nix/netrc"; } ];` with
  `env.NIX_CONFIG = "netrc-file = <private home>/.config/nix/netrc";`
  (the tool can then read it, like any bound file). The private home's
  `~/.config/nix/nix.conf` is the tool's own user configuration, as on the
  host;
* `nix develop`, `nix build` and `nix-shell` then work from inside, and
  the devshell's `shellHook` runs inside the sandbox.

**Reach of daemon builds.** The daemon builds outside the tool's sandbox,
so `network = false` and Landlock scoping (§5.12) do not apply to them.
A fixed-output derivation (one with `outputHash`) is built in the host's
network namespace even with `sandbox = true`, and its builder's output
streams back to the client as the build log: a tool can build one whose
builder connects to `127.0.0.1:<port>` or a host abstract socket, sends
requests and prints the answers, and read them, repeatedly (Nix gives
fixed-output builds no private network namespace, so that they can
fetch; reported in the security audit of 2026-12-16). Who is
affected: hosts that run unauthenticated services on loopback (databases,
dev servers, a Docker TCP API, Jupyter, Syncthing's GUI port).
Recommended: do not combine `allowNixDaemon` with such services, or run
the tool as a separate user. With `nix.settings.sandbox = false` every
build, and with `"relaxed"` any build marked `__noChroot`, runs without
Nix's sandbox as a build user in the host's mount and network namespaces:
it can read world-readable host files and use world-accessible sockets
(e.g. `/tmp/.X11-unix/X0` where local X clients are allowed); the NixOS
module warns unless it is `true`.

Module warnings: always one line naming the entry and the risk (§4.4);
with `network = false`, that the daemon still fetches and reaches the
host's loopback; on NixOS, when `nix.settings.sandbox` is not `true`, that
builds may run unsandboxed; on NixOS, when
`nix.settings.trusted-users` has an entry other than `root`, that a
trusted user with this grant is root-equivalent (the module cannot know
which user will run the tool, so it names the setting). Home Manager
cannot see that setting and always prints the generic warning.

### 5.10 Nested sandboxes (`allowUserNamespaces`)

Off by default. When on:

* the bwrap argv keeps `--unshare-user` but drops `--disable-userns`;
* the seccomp file gets the flatnix-only flag `userns`, appended to the
  existing order (`devel, multiarch, bluetooth, canbus, userns`). The
  generator gains `--allow-userns`, which leaves out exactly the rules
  for `unshare`, `mount`, `umount`, `umount2`, `pivot_root`, `chroot` and
  `clone(CLONE_NEWUSER)`. Every other rule stays: `setns`, `clone3`
  (`ENOSYS`, glibc falls back to `clone`), the new mount API, `TIOCSTI`,
  `TIOCLINUX` and the socket families. The 16 Flatpak variants stay
  byte-identical; the 16 `userns` variants are documented as flatnix-only.
  (GUI apps with `apps.<name>.allowUserNamespaces` get the narrower
  flatnix-only `nsnomount` variants instead, which keep the mount
  syscalls blocked; README "Firefox-based browsers".)
  If the VM test (§8.3) shows that bwrap needs one of the new mount
  syscalls, that syscall is allowed in this variant and the document
  says so;
* the report marks the entry `CHECK: user namespaces allowed`.

GUI apps have the same switch as `apps.<name>.allowUserNamespaces`
(profile `options.userNamespaces`, README "Firefox-based browsers"), for
apps such as Gecko-based browsers that build their own namespace sandbox.
There the Chromium/Electron handling below does not change:
`chromiumSandbox` keeps deciding, and zypak together with the option is a
build error (zypak's sub-sandboxes would join the app's user namespace).

The existing generic Chromium/Electron detection of the wrapper builder
(the engine signatures of docs/spawn.md §6.5, architecture.md §8.3) runs
on the programs of cli entries too. With
`allowUserNamespaces` the builder does **not** add
`ELECTRON_DISABLE_SANDBOX=1` or `--no-sandbox`: Chromium's namespace
sandbox can then start, so that is the generic consequence of the
capability, not tool knowledge.

By default, then, a tool that runs the commands it starts through its own
bubblewrap sandbox cannot run them: its bwrap fails with "No permissions
to create a new namespace" (seen with a real agent CLI in a probe VM
during the review). The recommended path, which the docs give first: if
a tool's own sandbox can be turned off in the tool's configuration, turn
it off and rely on flatnix. If not, either set `allowUserNamespaces` with
the trade-off in §4.4, or prefer tools whose inner sandbox uses Landlock
and seccomp (those nest without it).

### 5.11 `flatnix-shell`

```
flatnix-shell [-s|--sandbox NAME] [DIR] [-- CMD [ARG...]]
```

* Starts `CMD` (default: the entry's `shell` option, default
  `pkgs.bashInteractive`) in the sandbox of entry `NAME`: same profile,
  private home and grants as that entry's programs. `NAME` may be omitted
  when exactly one entry exists, or when `security.flatnix.cliShell.default`
  names one.
* `DIR` becomes the project root (`--project DIR`, C1 applies); without
  it the entry's `projectDir` rule applies to the cwd.
* `CMD` is resolved against the sandbox `PATH` and must be in the closure
  (the acceptance rule of profile-schema.md §2). A host path such as
  `$SHELL=/run/current-system/sw/bin/zsh` is not used; set the entry's
  `shell = pkgs.zsh` instead. Your rc files are not in the private home;
  add them with `binds` if you want them (read-only is advisable: the
  tool could otherwise make your shell start-up run its code).
* An entry may have `package = null`: then it has no wrapped programs and
  is only a dev sandbox, e.g. `security.flatnix.cli.dev = { allowNixDaemon
  = true; network = true; };` for `flatnix-shell -s dev ~/src/x -- nix
  develop`.
* Inside a tool's own `flatnix-shell`, the tool's programs are on `PATH`
  unwrapped (they are already in their sandbox). A wrapped flatnix program
  run inside any sandbox is refused (`/.flatpak-info` exists), as today.

`flatnix-shell` is a generated script (one per NixOS or Home Manager
configuration) with a `case` from entry names to profile paths. It holds no
host state and needs no index file.

### 5.12 Landlock (optional, not a dependency)

cli profiles take the global `security.flatnix.landlock` (docs/wayland-only.md
§3) like apps: with `auto` (the default) on kernels that offer it (Linux
6.12+, Landlock ABI 6) the launcher applies
`LANDLOCK_SCOPE_ABSTRACT_UNIX_SOCKET` (the host's abstract sockets, §4.2,
become unreachable even with `network`) and `LANDLOCK_SCOPE_SIGNAL`;
`require` refuses to start without it, `off` never uses it. Processes the
tool starts, a nested bubblewrap included, stay in the same domain.
Filesystem rules that mirror the bind set, as further defence in depth,
are not implemented. Nothing else in this design needs Landlock.

Host theming (`security.flatnix.hostTheming`) is off in every cli
profile: it shows parts of the host's home (GTK and Qt configuration,
theme directories), and a cli sandbox shows nothing of the home beyond
what the entry grants. The launcher also ignores `hostTheming` for a cli
profile, so a hand-written profile cannot turn it on.

### 5.13 Processes and the terminal

Unchanged from architecture.md §6.12: the sandbox runs in its own process
group, gets the terminal's foreground when the launcher had it, signals
are forwarded, ^Z stops the launcher too, and the exit status is the
tool's (128+N for a signal). Child processes the tool starts (language
servers, dev servers) live in the sandbox's pid namespace and end with it.
Known limitation: bwrap's `--dev` gives a new `devpts`, so `ttyname()` of
the inherited terminal fails inside (`tty` prints "not a tty"). `isatty`,
raw mode and window-size ioctls work; Flatpak has the same limitation.

---------------------------------------------------------------------------
## 6. Interfaces

### 6.1 Module options

`security.flatnix.cli.<name>` (NixOS and Home Manager, declared in
`modules/common-options.nix`; independent of `security.flatnix.enable`,
which only governs GUI wrapping):

| option | type | default | meaning |
|---|---|---|---|
| `enable` | bool | `true` | build this entry |
| `package` | nullOr package | `null` | the tool; `null` = shell-only sandbox (§5.11) |
| `programs` | nullOr (listOf str) | `null` | names in `bin/` to wrap; `null` = every executable. Unlisted programs are not installed (never exposed unsandboxed) |
| `extraPackages` | listOf package | `[ ]` | on the sandbox `PATH` and in the closure |
| `shell` | package | `pkgs.bashInteractive` | `flatnix-shell`'s default command (`meta.mainProgram` or `bin/<pname>`) |
| `projectDir` | either (enum `"cwd"`) path | `"cwd"` | §5.3 |
| `projectRootMarkers` | listOf str (file names) | `[ ]` | names that mark a project root (§5.3) |
| `protectHostExecuted` | listOf str | `.git/config` `.git/config.worktree` `.git/hooks` `.envrc` `.direnv` | paths relative to the project root that host programs run by themselves, read-only when they exist (§5.4); the one built-in list (§2); `[ ]` turns it off |
| `projectReadOnly` | listOf str | `[ ]` | further project-relative paths made read-only, masked when missing (§5.4) |
| `homePerProject` | bool | `false` | §5.2 |
| `network` | bool | `false` | §5.7 |
| `portals` | bool | `false` | session-bus proxy with portal access only (§5.5) |
| `binds` | listOf (submodule `{ src; dest ? null; mode ? "ro" (enum ro rw); optional ? false; create ? false; readOnly ? [ ]; }`) | `[ ]` | §5.5; `readOnly`: paths relative to `src` kept read-only in a `rw` bind |
| `env` | attrsOf (nullOr str) | `{ }` | fixed variables (null = unset) |
| `envPassthrough` | listOf str | `[ ]` | host variable names copied in |
| `inheritPath` | bool | `false` | §5.8 |
| `nixStore` | enum `"closure"` `"all"` | `"closure"` | §5.8 |
| `allowNixDaemon` | bool | `false` | §5.9, with warnings |
| `allowSshAgent` | bool | `false` | `--socket=ssh-auth` |
| `allowUserNamespaces` | bool | `false` | §5.10 |
| `permissions` | listOf (Flatpak finish-arg string) | `[ ]` | applied last (interfaces.md §5.3) |

Also `security.flatnix.cliShell.default` (nullOr str, default `null`).

Outputs: NixOS adds the wrapper derivations (`lib.hiPrio`, so they shadow
an unwrapped copy of the same package elsewhere in the same profile) and
`flatnix-shell` to `environment.systemPackages`; Home Manager adds them to
`home.packages`. **Limit:** priority only decides inside one profile. On
NixOS the per-user profiles (`/etc/profiles/per-user/$USER`, filled by
`users.users.<u>.packages` and Home Manager's `useUserPackages`),
`~/.nix-profile` and `~/.local/state/nix/profile` come before
`/run/current-system/sw` on `PATH`, so an unwrapped copy of the tool there
(or in `~/.local/bin`) runs instead of the sandbox wrapper, without a
warning: flatnix cannot see every place a user installs programs. Who is
affected: a user who installs the tool both as a NixOS cli entry and in a
per-user profile (e.g. a Home Manager module that enables the same tool).
Recommended: install it only through the cli entry, or declare the cli
entry in that user's Home Manager configuration. The wrappers carry `flatnixWrapped = true`, so the GUI hook
leaves them alone. `exclude`, the built-in excludes and `apps.*` do not
apply to cli entries. The report lists every entry with its grants, `CHECK`
for `allowNixDaemon`, `allowUserNamespaces` and `nixStore = "all"`, and
for default `protectHostExecuted` paths the entry no longer protects, and
each bind with its mode and its `readOnly` paths. It is a section `cli
sandboxes (security.flatnix.cli)` of `system.build.flatnixReport` (NixOS)
and of `home.flatnixReport` (Home Manager, the configuration's own
entries); `system.build.flatnixCliReport` is the same list as a text
file.

Library: `wrapCli { package ? null; name; programs ? null; ... }` in
`lib/default.nix`, with the same arguments as the module entry.

### 6.2 Profile (`schemaVersion` 1, new optional object)

```jsonc
"cli": {
  "name": "my-agent",
  "home": { "perProject": false },            // path is always ~/.var/cli/<name>
  "project": { "mode": "cwd",                 // cwd | path
               "path": null,
               "rootMarkers": [],             // file names, set by the user
               "readOnly": [],                // masked when missing
               "readOnlyIfPresent": [ ".git/config", ".git/config.worktree", ".git/hooks",
                                      ".envrc", ".direnv" ] },  // protectHostExecuted
  "sessionBus": false,                        // computed at build time: portals or a sessionBus policy
  "nixStore": "closure",                      // closure | all
  "nixDaemon": false,
  "userNamespaces": false,
  "inheritPath": false,
  "shell": "/nix/store/…-bash-interactive-…/bin/bash",
  "binds": [ { "src": "~/.ssh/known_hosts", "dest": "~/.ssh/known_hosts", "mode": "ro", "optional": true, "create": false },
             { "src": "~/.config/some-tool", "mode": "rw", "optional": false, "create": false,
               "readOnly": [ "hooks", "settings.json" ] } ]   // readOnly only when set
}
```

A launcher without cli support refuses such a profile (unknown key), which
fails closed. `match.source` is `"cli"`, `match.method` `"cli"`.

### 6.3 Launcher CLI

`flatnix-run --profile P [--project DIR] [--] [CMD ...]`. `--project` is
accepted only for cli profiles (else exit 125). No new environment switch
(interfaces.md §2.1 stays true). `--print-bwrap-args` covers cli mode,
including the project and read-only binds (fd arguments are shown as
placeholders), with no side effects.

### 6.4 Wrapper builder

`flatnix-mkprofile wrap-cli` (a separate subcommand, §11): no
classification, no app-ID resolution, no DB or `lib/data` reads; one group
with ID `org.flatnix.cli.<name>`; `bin/<prog>` scripts for the selected
programs; the package's shell completions, `etc/profile.d` and other
host-loaded trees are left out, as for GUI wrappers (architecture.md §5.4);
desktop files, D-Bus services and units of the package are not exported.
The manifest has `"decision": "wrapped-cli"`.

---------------------------------------------------------------------------
## 7. Decisions and trade-offs

| decision | alternatives considered | why |
|---|---|---|
| private home as `$HOME` at `~/.var/cli/<name>` | bind per-tool dot-directories of the real home (claudebox, aibox); tmpfs home | the only option without per-tool knowledge; state persists; the real home's dotfiles stay out |
| `$HOME` is the private home path, not the real home path with the private home bound over it | bind the private home at the real `$HOME` | binding at the real path makes bwrap create mount-point stubs (project path, read-only project paths) inside the private home on disk; paths in the tool's state stay valid either way |
| host network namespace for `network` | `pasta`/`slirp4netns` in a private netns | parity with Flatpak and with login callbacks to `127.0.0.1`; a private mode is §10 |
| empty base context | the GUI strict profile | a CLI has no use for Wayland, X11 or the GPU; the strict profile would give it the display |
| keep the Flatpak identity (`/.flatpak-info`, instance dir) | a non-Flatpak "light" mode | invariants I1/I3/I6 and `flatpak ps` keep working; portals identify the tool when `portals` is set |
| no built-in project format: `projectRootMarkers`, `projectReadOnly` and `binds` set by the user | the earlier revision: git root search, protection of git's configuration and hooks and `~/.gitconfig` by default | the owner's rule (§2, §10); the review also showed the built-in protection could be bypassed with files the tool adds (§4.3), so it promised more than it held |
| one built-in list, `protectHostExecuted`, as plain paths "read-only if present" | no default and a module warning (the previous revision); a mandatory option; read-only dot-directories at the root; resolving `.git` files, `commondir` and submodule git directories in the launcher | the owner's decision (§10): safe by default for the common case. Plain paths keep the launcher free of any file format; resolving git's indirections was the earlier revision, which the review bypassed anyway (a gitlink or a planted `commondir` reach the same trigger) |
| missing `protectHostExecuted` paths are not masked | an empty read-only directory or file as a placeholder; remove the placeholder on exit | a mount point stays in the project on the host and changes how git and direnv see it; removing it would lift another sandbox's mask (§11) |
| `projectReadOnly` fails closed (a link on the way refuses the launch) and binds from fds | warn and skip; bind by path | a protection the user asked for must not silently vanish; a path string can be swapped between check and bind |
| `allowUserNamespaces` as a new seccomp variant | drop seccomp; allow only in `devel` | keeps every other Flatpak rule; explicit and reported |
| `allowNixDaemon` forces the whole store | closure plus a live view of new outputs | new build outputs are unknown before the launch |
| `flatnix-shell` is a generated script | a profile index under `/etc` | no host state, works the same with Home Manager |
| no project-dir switch in the environment | `FLATNIX_PROJECT` | interfaces.md §2.1: no environment variable changes the sandbox |

---------------------------------------------------------------------------
## 8. Test plan

All tests are NixOS VM tests or build-time checks; none touches a real
session. The stand-in agent is `tests/vm/agent.py` (stdlib Python), wrapped
under several entry names (one copy of the script per entry, so the bin/
names differ). `agent ops JSON` runs a list of operations (read, write,
mkdir, exists, listdir, env, id, http, unix connect, run a program, the
namespace syscalls, `setupterm`) in one sandbox and prints the results;
`exit N`, `signal SIG`, `wait MARK` and `tty` (isatty, window size,
`TIOCSTI`, reads a line) cover the terminal and process handling. A
`python3 -m http.server` on `127.0.0.1` serves the network check. As
implemented (tests/vm/cli.nix, tests/vm/README.md), `vm-cli` covers §8.1
and §8.2 and `vm-cli-grants` §8.3 except `portals`.

### 8.1 `vm-cli` (defaults plus `network = true`)

Setup for alice: `~/proj` (a git repository with a commit, `sub/`, a
`.env` file and `.git/hooks/` with a sample), `~/proj-wt` (a linked worktree
of `~/proj`), `~/other-repo/.git`, `~/.ssh/id_test`, `~/secret.txt`,
`~/.gitconfig` (`user.name = Alice Test`), a session bus with
`org.flatnix.HostSecret`, the nix-daemon, a running `ssh-agent` with a key.
`~/proj` also has `.envrc` and `.direnv/profile.rc`.
Entries: `agent` (`package = agent; network = true;` plus the README's
git example: `projectRootMarkers = [ ".git" ]`, a bind of
`~/.gitconfig`; `protectHostExecuted` at its default),
`agent-offline` (same package, defaults) and `agent-open`
(`protectHostExecuted = [ ]`).

| check | expected |
|---|---|
| run from `~/proj/sub` | project root `~/proj` (marker); cwd inside is `~/proj/sub`; reads `~/proj/README`; a file written in `~/proj` appears on the host |
| `agent-offline` (defaults) from `~/proj/sub` | the project is `~/proj/sub`; `~/proj/.git` and a git configuration are not visible |
| `~/proj-wt` | the main checkout's git directory is not visible (no `.git` file is followed); `git status` fails |
| `.git/config`, `.git/hooks/pre-commit`, a new hook, `mv .git`, `.envrc`, `mv .envrc`, `.direnv/profile.rc`, a new file in `.direnv` (default `protectHostExecuted`) | `EROFS` (`EBUSY` for the renames); host files unchanged; `git add` and `git commit` work |
| `~/proj-wt` and a submodule checkout `~/proj/mod` as the project | their `.git` file is `EROFS` and cannot be moved; `.git/config` below it fails |
| a linked worktree `~/proj/wt-in` inside the project | `git config` there fails (common configuration read-only), `git commit` there works |
| `~/proj5` without any of the paths | nothing appears in it on the host after a launch; the tool can create `.envrc` (§5.4) |
| a link `~/proj5/.direnv -> /tmp` | exit 125; the message says the link may have been planted and does not suggest dropping the entry |
| `~/ws` (no `.git`) with the repository `~/ws/repo1` | a notice that `repo1` below the root is not protected; from `~/ws/repo1` no notice, and its `.git/config` is `EROFS` |
| `agent-open` (`protectHostExecuted = [ ]`) | a new hook, `.envrc` and `git config --local` are written to the host |
| `cd ~/proj/notes` (a link to `~/.ssh`) and `flatnix-shell ~/proj/notes` | exit 125; a link inside the project is accepted |
| `cd /tmp`, `cd /var/tmp`, `flatnix-shell /tmp`, `flatnix-shell /var` | exit 125 (a directory every user can write, or one that holds such a directory); a directory of alice's own below `/tmp` is accepted |
| `~/other-repo`, `~/.ssh`, `~/secret.txt`, `~/.var/app`, other `~/.var/cli/*`, `/etc/nixos` | invisible |
| writes to the real home path, `/etc`, `/nix/store`, `/` | fail or vanish (tmpfs); host unchanged |
| `$HOME` | `/home/alice/.var/cli/agent`; `getpwuid` agrees; a config file written by run 1 is read by run 2 |
| `/etc/hostname` | the host's name, equal to `uname -n` inside |
| `system.build.flatnixReport` | a `cli sandboxes` section with one line per entry and its grants (`network`, binds with their `readOnly` paths, `CHECK` lines) in `report.txt` and `report.json` |
| `git config user.name` | `Alice Test`; `git config --global x.y z` fails |
| `http://127.0.0.1:<port>` | reachable for `agent`, unreachable for `agent-offline` (only `lo`) |
| a host abstract unix socket that the host reaches | `EPERM` for `agent` (Landlock IPC scoping, `landlock = "auto"`, §5.12) while loopback TCP works |
| session bus, system bus, a11y, Wayland, X11, pulse, nix-daemon, ssh-agent, gpg-agent sockets | unreachable; `DBUS_SESSION_BUS_ADDRESS`, `SSH_AUTH_SOCK`, `DISPLAY`, `WAYLAND_DISPLAY`, `NIX_REMOTE` absent |
| environment | keys within the §6.6 allowlist plus the terminal allowlist plus `envPassthrough`; a host `FOO_SECRET` is absent; a listed `MY_PASSTHROUGH` is present; `env` values set |
| `/nix/store` | closure only (package, `extraPackages`, shell, sh/env providers) |
| seccomp, NoNewPrivs, capabilities, `unshare(CLONE_NEWUSER)` | as `check_common_sandbox`; `EPERM` |
| run from `~/plain` (no marker above); from a dir whose marker root is `~` (a `.git` planted in alice's home) | `cwd` fallback with a notice for the first; exit 125 naming `projectRootMarkers` for the second |
| `flatnix-shell ~/proj -- sh -c 'pwd'` | `~/proj`; `flatnix-shell /` and `flatnix-shell ~` exit 125 |
| the `--print-bwrap-args` output | passes the existing bwrap option parser and `check_bwrap_argv` (I3-I6), with the cli-specific allowances |

### 8.2 TTY, signals and exit codes (in `vm-cli`, reusing `vm-process` helpers)

Under `script` on a pty: `agent tty` sees a terminal, is in the foreground
group, reads `hello`, gets the window size, and `TIOCSTI` fails; the shell
has the terminal back afterwards. `agent exit 42` gives 42; `agent signal
TERM` gives 143; SIGINT to the launcher reaches the agent's handler; ^Z
stops and `SIGCONT` resumes; nothing of the sandbox outlives the launcher.
A TUI under a `$TERM` whose entry exists only in the system profile's
terminfo (a test package installs it there) loads that entry through the rewritten `TERMINFO_DIRS`.

### 8.3 `vm-cli-grants`

| entry | check |
|---|---|
| `allowSshAgent` | `ssh-add -l` lists the VM agent's key; `~/.ssh` still invisible |
| `allowNixDaemon` | `nix-store --add` of a file succeeds and the path is visible; building a trivial derivation whose builder is a store path in the VM succeeds; the whole store is listed; the module warning is in the evaluation output (eval check); `/etc/nix/nix.conf` (a link into `/etc/static` on the host) is the host's file and not a link, `nix config show` reports the host's `experimental-features` and substituters; a `/etc/nix/netrc` of mode 0600 and `/etc/static` are not visible |
| `allowUserNamespaces` | `unshare -U true` works; `agent nested-bwrap` (bwrap from the closure, `--unshare-all --bind / /`) succeeds; `nested-bwrap --proc` result recorded and asserted to whatever the kernel does, with the documented outcome; `clone3` still `ENOSYS`, `setns` still `EPERM`; the outer mounts cannot be made writable from the nested namespace |
| `portals` | `xdg-open https://example.invalid` reaches the OpenURI portal (a stub backend records the call and the app ID `org.flatnix.cli.<name>`); `Ping` of `org.flatnix.HostSecret` refused |
| `homePerProject` | two projects get two homes; state written in one is not visible in the other |
| `inheritPath` | from a `nix shell`-style `PATH` with a VM store path, that program runs inside; a `/run/current-system/sw/bin` entry is dropped |
| `projectReadOnly = [ ".envrc" "missing-dir" "conf/run.sh" ]` | writing them fails, a missing one cannot be created, `conf` and `.envrc` cannot be renamed, `conf/other` is writable; a `.envrc` that is a symbolic link refuses the launch (125) |
| `binds = [ { src = "~/.config/vmtool"; mode = "rw"; readOnly = [ "hooks" "settings.json" "plugins" ]; } ]` | a new file in the bind reaches the host; `settings.json`, an existing and a new hook are `EROFS`, the missing `plugins` cannot be created (an empty directory on the host), `hooks` and `settings.json` cannot be renamed, the host files are unchanged; `hooks` as a symbolic link refuses the launch (125); the tool started in `src` or in its parent (the project root, read-write, would hold the `readOnly` paths) refuses the launch (125) |

### 8.4 Build and evaluation checks

* `launcher` (cargo test): root search (markers, symlinked components,
  planted links that lead out of their directory), every C1 refusal
  (shared directories by their mode, a root swapped after it was opened),
  the root bound from its fd, the
  `projectReadOnly` walk (ancestors, masks, links refused) and the
  if-present walk of `protectHostExecuted` (missing paths get no mount,
  links refused), the
  environment build, terminfo farm walking, `--project` refused for GUI
  profiles, and that the removed options are unknown profile keys.
* `seccomp-filters`, `seccomp-behaviour`: the 16 Flatpak variants are
  unchanged byte for byte; each `userns` variant allows exactly the listed
  syscalls and keeps every other rule, and each `nsnomount` variant allows
  only `unshare`, `chroot` and `clone(CLONE_NEWUSER)` (mount, umount2 and
  pivot_root in a new namespace stay EPERM).
* `lib-tests`: a cli wrapper's profile passes `--check-profile`; `programs`
  selection; completions not exported; no `lib/data` or DB file is read
  (the spec has no such paths); the builder adds no path of its own (no
  `git` in a profile built without `protectHostExecuted`), and the
  module's default list reaches `readOnlyIfPresent` unchanged.
* `eval-cli`: option types, the name regex, the warnings (daemon,
  daemon without network, trusted users; none for `protectHostExecuted`
  at its default or `[ ]`), the `protectHostExecuted` default,
  `hiPrio`, the Home Manager module equivalent, and that the GUI hook
  leaves the wrappers alone.

---------------------------------------------------------------------------
## 9. Implementation plan

Each step is one or more commits on `feat/cli-sandbox` with its tests:

1. Launcher: profile `cli` object and schema, project-root search and C1,
   private home and environment, skipping ungranted GUI steps, `--project`,
   read-only project paths, terminfo, binds; unit tests.
2. Wrapper builder and library: cli spec, `wrapCli`, profile writer;
   `lib-tests`.
3. Modules: `security.flatnix.cli.*` for NixOS and Home Manager,
   `flatnix-shell`, report lines, warnings; `eval-cli`.
4. `vm-cli` (§8.1, §8.2).
5. Grants: SSH agent, portals, Nix daemon and `nixStore`, `inheritPath`;
   then the `userns` seccomp variants and `allowUserNamespaces`;
   `vm-cli-grants`.
6. Docs: README section "Sandboxing CLI tools and coding agents" (what it
   protects, what the tool still has: the auth token and the project,
   possible network exfiltration, the code-you-run-later risk, the
   nix-daemon and userns grants), architecture.md (new §, I4/I5 text,
   parity table rows), interfaces.md §2 and §5, profile-schema.md,
   `tests/vm/README.md`, CHANGELOG.

---------------------------------------------------------------------------
## 10. Open questions

* ~~**Owner:** is git's repository layout an acceptable exception to the
  no-per-tool-knowledge rule (§2)?~~ Answered: no configuration for
  particular apps may be hard-coded. `projectDir` keeps `"cwd"` and a
  path, `repositoryMetadata`, `cwd-git-root` and `gitConfig` are removed,
  and the generic `projectRootMarkers` takes the place of the root search
  (§11).
* ~~**Owner:** should anything protect host-executed project files by
  default?~~ Answered: yes, a built-in default list of well-known files
  that host tools execute by themselves, as a deliberate and documented
  exception to §2 ("as generic as possible", naming the paths directly
  where a generic rule would not be simple). Implemented as
  `protectHostExecuted` (§2, §5.4); the `projectReadOnly` warning is
  gone.
* `network` default: `false` (least privilege, and most agents need it, so
  the user must say so) or `true`?
* A private network mode (`network = "isolated"`: `pasta` with no host
  loopback and no abstract sockets, ports forwarded for login callbacks).
  It would also be the base for destination filtering.
* Whether `inheritPath` is worth its complexity next to `nixStore = "all"`
  plus `allowNixDaemon`.
* With the Spawn portal (`feat/spawn-portal`), tools could get
  sub-sandboxes without user namespaces. That helps only tools that use the
  portal, which CLI tools do not today.

---------------------------------------------------------------------------
## 11. Implementation notes and differences from the design

* **Builder.** `flatnix-mkprofile wrap-cli` (lib/mkprofile/
  flatnix_mkprofile/wrapcli.py) instead of `wrap` with a `cli` spec: the
  GUI builder's classification and app-ID code is never involved.
  `lib.wrapCli` and `lib.mkCliShell` (lib/wrapCli.nix) build the wrapper
  and `flatnix-shell`; modules/cli.nix connects them to the options.
* **Per-entry `enable`** (default `true`) exists; the NixOS module adds
  `system.build.flatnixCliReport`. Home Manager has no report option.
* **Revision after the security review (2026-12-13).** The first
  implementation had `projectDir = "cwd-git-root"`, `repositoryMetadata =
  "protect"` (git directories of the project, its submodules and linked
  worktrees found and protected, `.git` files and `commondir` checked)
  and `gitConfig = true` as defaults. The owner's condition (no
  configuration for particular apps hard-coded) rules them out, and the
  review found that the protection could be bypassed: a planted
  `commondir` made host git load a configuration the tool wrote (and the
  next launch then started without protection), a missing
  `config.worktree` was not covered, more than 512 worktree or submodule
  directories truncated the protection, and a nested repository recorded
  as a gitlink ran its configuration from `git status` in the protected
  checkout. All of it is removed. In its place: `projectRootMarkers`
  (§5.3), a stricter `projectReadOnly` (§5.4: first non-directory
  component, masks, mount points above, links refused, fd binds), `binds`
  for configuration files, and the documentation of what no list of
  paths covers (§4.3). A linked worktree or submodule whose git directory
  is outside the project works inside only with a `binds` entry for that
  directory, which the user chooses.
* **Planted links** (review finding): the working directory reached
  through a link out of its directory, and `--project` through such a
  link, are refused (§5.3).
* **Shared directories and the root fd (second security review,
  2026-12-14).** `cd /tmp` made `/tmp` the project: the sandbox could
  connect to a terminal multiplexer's socket there and have it run a
  command on the host, even with `network = false`. C1 now refuses a
  directory every user can write, and a directory that directly holds
  one, by the directory's mode, not by a list of paths. A project
  directory that merely contains sockets (a database's socket in the
  project) is still accepted: that is the user's own choice of project.
  The same review found that the root was bound by path after the
  checks; it is now opened once and bound by fd (§5.3).
* **`TERMINFO`** outside the store is no longer bound, and the terminal
  allowlist no longer has a variable of one terminal library (§5.6).
* **`protectHostExecuted` (2026-12-14).** The owner's answer to §10:
  the default list described in §2 and §5.4, as plain paths in one Nix
  file (`lib/cli-host-executed.nix`), passed to the launcher as
  `project.readOnlyIfPresent`. Decisions: missing paths are not masked
  (§5.4); `.git` files, `commondir` and submodule git directories are
  not resolved (the default protects the `.git` file itself, and a git
  directory outside the project is invisible; inside a superproject the
  submodules' git directories stay writable, §4.3); `.gitattributes`,
  `.git/info/attributes` and `.gitmodules` are not on the list
  (attributes only select drivers that a configuration defines, and git
  ignores `update = !command` and refuses `ext::` URLs from
  `.gitmodules`); `.vscode/` and other editor files are not on it
  (editors ask before they trust a workspace), nor `.tool-versions`
  (versions, not commands), nor the files of less common tools that run
  project configuration (mise, other version-control systems): the user
  adds them to `projectReadOnly`. Mercurial's `.hg/hgrc` was on the list
  and was dropped after an adversarial review: `hg init` creates no
  hgrc (the entry is then skipped and the tool writes one), and in any
  repository hg also reads `.hg/hgrc-not-shared` and, with `shared` in
  `.hg/requires`, the hgrc of the repository `.hg/sharedpath` names, all
  files the tool can add (each ran a hook on the next `hg status` with
  Mercurial 7.2.2). Covering it would need masks for missing paths
  whose parent exists, a second kind of entry that git's
  `config.worktree` must not get (a directory there breaks git on the
  host once `extensions.worktreeConfig` is on); a read-only hgrc alone
  would suggest a protection that is not there. For a Mercurial project
  the user can list `.hg/hgrc`, `.hg/hgrc-not-shared` and `.hg/requires`
  in `projectReadOnly` (masked when missing; hg 7.2.2 accepts an empty
  directory in place of either hgrc, but in a project without `.hg` the
  mask is an empty `.hg` directory, so only for entries whose projects
  all use Mercurial). The module no longer warns; the report
  flags dropped defaults.
* **Mount points on the host.** Masking a missing `projectReadOnly` path
  makes bwrap create an empty directory at that path in the project on
  the host. The launcher does not remove it when the sandbox exits: on
  Linux, removing a directory that is a mount point in another mount
  namespace detaches that mount there, so the cleanup would lift the mask
  of another sandbox still running on the same project.
* **Protection is per sandbox.** The read-only binds and mount points
  exist in the sandbox that set them up. Another sandbox on the same
  project whose entry does not list the same paths can change, remove or
  rename them, and (by the rule above) that detaches the binds in the
  first one. Give every entry you use on a project the same
  `projectReadOnly` and `protectHostExecuted`.
* **Masks and swapped links.** A missing path is masked with `--tmpfs` at
  its path; that destination is resolved by bwrap. A link that another
  running sandbox of the same project swaps in at that moment makes the
  launch fail (bwrap refuses symbolic-link destinations) rather than
  escape.
* **Owner feedback (2026-12-14).** (1) `allowNixDaemon` bound `/etc/nix`
  from its realpath; on NixOS that directory holds links into
  `/etc/static`, which the sandbox does not have, so `nix` inside ran
  without `nix.conf`. The files are now bound one by one at their
  resolved targets, only those every user can read (§5.9). (2)
  `/etc/hostname` was missing and `/etc` is a reserved bind destination:
  it is synthesized from the node name (§5.5). (3) The report promised by
  §6.1 existed only as `system.build.flatnixCliReport`; it is now a
  section of `system.build.flatnixReport` and `home.flatnixReport`. (4)
  `binds` gained `readOnly`, the generic answer for state directories
  bound read-write whose hooks, plugins or settings the host later runs
  (§5.5). No tool is named and there is no default list.
* **Not covered by a VM test:** `portals` (implemented as the filtered
  session-bus proxy plus the document portal; the test VM runs no portal
  stack), the C3 tmpfs on `~/.var/cli` in GUI sandboxes that can see the
  home directory, and Landlock filesystem rules (not implemented, §5.12).
  The Landlock scopes are covered: `vm-cli` checks that the `agent`
  entry (with `network`) gets `EPERM` for a host abstract socket that the
  host reaches.
