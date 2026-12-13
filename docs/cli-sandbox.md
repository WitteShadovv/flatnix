# Sandboxes for CLI tools and coding agents

Status: **implemented** (branch `feat/cli-sandbox`, 2026-12-13), binding
for cli mode. This document describes the opt-in sandbox for command-line
tools, aimed at coding-agent CLIs and other dev tools that you run in a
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
as wrappers. Run from inside a git checkout, each one starts in a sandbox
that holds that checkout and a private home `~/.var/cli/my-agent`. The tool
keeps its configuration, state and login there. You log in once, inside the
sandbox, and flatnix never needs to know where any tool keeps its files.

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
* **The one piece of tool knowledge is git's repository layout**, used
  for three things: finding the project root (`projectDir =
  "cwd-git-root"`), protecting the files git executes implicitly
  (`repositoryMetadata = "protect"`, §5.4, including the checks that a
  `.git` file or `commondir` points back at the project) and sharing your
  git identity read-only (`gitConfig`, §5.5). This is a property of the *project*, not
  of the sandboxed tool: whichever tool you sandbox, the project is a git
  checkout that you will later use with git on the host. Each of the three
  is a switch, and with all three off the design has no tool knowledge at
  all. This exception needs the owner's confirmation (§10).
* **Docs** explain the generic options and show one neutral example. They
  ship no presets for named tools.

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
| the project | read-write at its real path; the git root rather than the cwd, so that the root's instruction files and `.git` are visible | `projectDir` (§5.3) |
| a terminal | full-screen TUI, raw mode, `SIGWINCH`, ^C | the launcher's supervisor (architecture.md §6.12), unchanged |
| tools | `git`, `rg`, language toolchains, often a shell and `node`/`python` from `PATH` | `extraPackages`, `inheritPath`, `allowNixDaemon` (§5.8, §5.9) |
| optionally git push | `ssh-agent`, `~/.ssh/known_hosts`, git config | `allowSshAgent`, `binds`, `gitConfig` |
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
  abstract socket). Landlock scoping (§5.12) and a separate network mode
  (§10) would close the last two.
* **The terminal.** The tool writes to your terminal, so it can send escape
  sequences (title, hyperlinks, OSC 52 clipboard writes on terminals that
  allow it). Injecting input into the terminal (`TIOCSTI`, `TIOCLINUX`) is
  blocked by the seccomp filter.

### 4.3 Residual host escape: code you run later

The tool writes files that **you** later run on the host. This is the main
residual risk, and no sandbox around the tool can close it:

* git runs some repository files implicitly: `.git/config`
  (`core.fsmonitor`, `core.pager`, `core.sshCommand`, filter and diff
  drivers, aliases) and `.git/hooks/*`. flatnix makes these read-only by
  default (§5.4);
* build files, scripts, `.envrc` (direnv runs it on `cd`), a flake's
  `shellHook`, editor task files, hook managers that keep hooks in the
  working tree (`core.hooksPath` pointing into the project) and the code
  itself are ordinary project files. Anything the tool changed there is
  code the tool wrote. Review the diff before you run it on the host, or
  run it in `flatnix-shell` (§5.11). `projectReadOnly` (§5.4) makes
  chosen in-tree paths read-only, and the launcher warns when the
  repository's `core.hooksPath` points into the project.

### 4.4 Grants that change the model

| grant | what the tool can then do |
|---|---|
| `allowNixDaemon` | build and realise arbitrary derivations through the host's daemon. Builds are sandboxed by Nix, but fixed-output derivations and substituters fetch from the network, **even with `network = false`**, so it is an exfiltration channel. It can fill the disk and read the whole `/nix/store`. **If your user is in `nix.settings.trusted-users`, this grant is equivalent to root** (a trusted client can disable the build sandbox and add substituters), and the module warns (§5.9) |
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
| C1 | The project root is never `/`, `$HOME` or an ancestor of it, a directory under `/nix`, `/proc`, `/sys`, `/dev`, `/run`, `/etc`, `/boot` or `/usr`, `$XDG_RUNTIME_DIR`, `~/.var` or anything below `~/.var`. The check runs on the realpath; a violation is exit 125 with a message naming the option to use |
| C2 | No session bus, system bus, a11y bus, Wayland, X11, PulseAudio, PipeWire, document portal, GPU device or host font/icon mount unless the profile grants it (`portals`, `permissions`) |
| C3 | A private home is mounted only into the sandboxes of its own entry. `~/.var/cli` is hidden (an empty tmpfs) in every other flatnix sandbox, GUI or cli, that can see the home directory, as `~/.var/app` is |
| C4 | With `repositoryMetadata = "protect"`, the repository's `config`, `config.worktree` and `hooks/` (and those of its submodules and linked worktrees) are read-only, and a missing `hooks/` is masked by an empty read-only directory, so the tool cannot create one |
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
                             │           layers = options, then permissions    1. resolve project root (cwd, git root or path) + C1
 wrapper on PATH (hiPrio) ◀──┘           closure = package + shell +            2. private home ~/.var/cli/<name>[/by-project/…]
 flatnix-shell (one script               extraPackages + sh/env providers      3. GUI steps that the context grants, nothing else
  naming every entry's profile)          writes share/flatnix/<id>.profile.json  4. project, git, nix, binds (step M), chdir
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
  private home, the project and the read-only git files are mounted at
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
| `"cwd-git-root"` (default) | the nearest ancestor of `realpath(cwd)` (itself included) that has a `.git` entry (a directory, or a file with `gitdir:` for linked worktrees and submodules). If there is none, the cwd itself, with a one-line notice on stderr |
| `"cwd"` | `realpath(cwd)` |
| a path | that path (realpath), whatever the cwd |

`flatnix-run --project DIR` (used by `flatnix-shell DIR`) overrides it for
one launch. The caller is trusted, so this is not a privilege, but C1
still applies.

The launcher searches for the root itself, with `lstat` and `openat`. It
never runs `git`, following the rule that no tool is looked up in `$PATH`.
Then:

1. C1 check on the root (§4.5). Typical failure: a home directory that is
   itself a git repository makes `cwd-git-root` resolve to `$HOME`. The
   message says to use `projectDir = "cwd"` or `flatnix-shell DIR`.
2. `--bind <root> <root>` (step M, after the home tmpfs and the private
   home).
3. `--chdir <realpath(cwd)>` if the cwd is inside the root, else
   `--chdir <root>`. bwrap's implicit "chdir to the old cwd, else `$HOME`"
   is not relied on.

### 5.4 Repository metadata and read-only project paths

`repositoryMetadata`:

* `"protect"` (default): the repository directory stays writable, so
  commits, branches and the index work, but the files git *executes or
  interprets as commands* are read-only (C4): `config`, `config.worktree`,
  `hooks/` of the git directory, of each `modules/*` (submodules, recursively,
  bounded depth) and of each `worktrees/*`. For a linked worktree or
  submodule (`.git` is a file), the `gitdir:` target and its `commondir`
  are bound read-write at their real paths, outside the project, with the
  same protection. A missing `hooks/` gets an empty read-only directory
  (one `--tmpfs` followed by `--remount-ro`). As a result, the tool cannot
  set `core.fsmonitor`, aliases, filters, `core.hooksPath`, remotes or the
  repository's `user.*`; `git config --local` fails with a read-only
  error.
* `"read-only"`: the whole git directory is read-only. The tool can read
  history but not commit.
* `"writable"`: no protection. The report marks it `CHECK`.

`projectReadOnly` (list of project-relative paths, default `[ ]`) makes
further paths read-only, masking missing ones the same way. This is
where you name **your** in-tree executable files (a hook manager's
directory, `.envrc`). The default is empty because those names are
project-specific.

At launch the launcher reads `core.hooksPath` from the repository's
`config` (one key, a plain INI scan). If it points inside the project and
is not covered by `projectReadOnly`, it prints one warning.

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

**Git identity** (`gitConfig = true`, default): if they exist, the host
files `~/.gitconfig` and `$XDG_CONFIG_HOME/git/config` are bound
read-only at `$HOME/.gitconfig` and `$HOME/.config/git/config` of the
sandbox. Nothing else from `~/.config/git` (no credential stores). Includes
that point elsewhere are not followed (git ignores missing includes).
Commit signing needs the agent socket (`allowSshAgent`, or
`permissions = [ "--socket=gpg-agent" ]`).

**`binds`** (generic): `{ src; dest ? null; mode ? "ro"; optional ? false;
create ? false; }`. In `src`, `~` is your real home; in `dest`, `~` is the
sandbox's home (the private home); `dest` defaults to `src`'s absolute
path. Validation is that of `extraBinds` (architecture.md §6.11) plus: no
`src` at or above `$HOME`, under `~/.var` or under `/nix/var`. Example:
`{ src = "~/.ssh/known_hosts"; dest = "~/.ssh/known_hosts"; }` for
`git push` over SSH.

### 5.6 Environment

envp is built as for GUI apps (architecture.md §6.6: allowlist, then
defaults, then context `[Environment]`, then flatnix variables), with
these cli rules:

* `HOME`, `XDG_*_HOME`: the private home (§5.2). `SHELL`: the profile's
  shell (§5.11). `PATH`: §5.8.
* **Terminal allowlist** (in addition to the host allowlist): `COLUMNS`,
  `LINES`, `TERM_PROGRAM`, `TERM_PROGRAM_VERSION`, `COLORFGBG`,
  `VTE_VERSION`, `NO_COLOR`, `FORCE_COLOR`, `CLICOLOR`,
  `CLICOLOR_FORCE`. These are terminal capability signals that TUIs read
  to choose colours and key handling.
* **Terminal database.** `TERMINFO_DIRS` and `TERMINFO` on NixOS point into
  profiles (`/run/current-system/sw/share/terminfo`) that the sandbox
  does not have, so a TUI under a less common `$TERM` would fail with
  "unknown terminal". The launcher walks those directories like an icon
  farm (architecture.md §6.4): only `<package>/share/terminfo` of each
  link target is bound read-only, and `TERMINFO_DIRS` is rewritten to
  them. A `TERMINFO` directory outside the store is bound read-only at its
  path.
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
  sockets do in Flatpak), `NIX_REMOTE=daemon` is set, `/etc/nix` is bound
  from its realpath, and the module adds `config.nix.package` to
  `extraPackages`;
* `nix develop`, `nix build` and `nix-shell` then work from inside, and
  the devshell's `shellHook` runs inside the sandbox.

Module warnings: always one line naming the entry and the risk (§4.4);
with `network = false`, that the daemon still fetches; on NixOS, when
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
  If the VM test (§8.3) shows that bwrap needs one of the new mount
  syscalls, that syscall is allowed in this variant and the document
  says so;
* the report marks the entry `CHECK: user namespaces allowed`.

The existing generic Chromium/Electron detection of the wrapper builder
(architecture.md §8.3) runs on cli closures too. With
`allowUserNamespaces` the builder does **not** add
`ELECTRON_DISABLE_SANDBOX=1` or `--no-sandbox`: Chromium's namespace
sandbox can then start, so that is the generic consequence of the
capability, not tool knowledge.

The recommended path, which the docs give first: if a tool's own sandbox
can be turned off in the tool's configuration, turn it off and rely on
flatnix. If not, either set `allowUserNamespaces` with the trade-off in
§4.4, or prefer tools whose inner sandbox uses Landlock and seccomp (those
nest without it).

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

If the launcher gains Landlock support (a separate track), cli profiles
add, on kernels that offer it: `LANDLOCK_SCOPE_ABSTRACT_UNIX_SOCKET` (the
host's abstract sockets, §4.2, become unreachable even with `network`) and
`LANDLOCK_SCOPE_SIGNAL`, plus filesystem rules that mirror the bind set as
defence in depth. Nothing in this design needs it.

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
| `projectDir` | either (enum `"cwd-git-root"` `"cwd"`) path | `"cwd-git-root"` | §5.3 |
| `repositoryMetadata` | enum `"protect"` `"read-only"` `"writable"` | `"protect"` | §5.4 |
| `projectReadOnly` | listOf str | `[ ]` | project-relative paths made read-only (§5.4) |
| `homePerProject` | bool | `false` | §5.2 |
| `network` | bool | `false` | §5.7 |
| `portals` | bool | `false` | session-bus proxy with portal access only (§5.5) |
| `gitConfig` | bool | `true` | §5.5 |
| `binds` | listOf (submodule `{ src; dest ? null; mode ? "ro" (enum ro rw); optional ? false; create ? false; }`) | `[ ]` | §5.5 |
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
an unwrapped copy of the same package elsewhere in the profile) and
`flatnix-shell` to `environment.systemPackages`; Home Manager adds them to
`home.packages`. The wrappers carry `flatnixWrapped = true`, so the GUI hook
leaves them alone. `exclude`, the built-in excludes and `apps.*` do not
apply to cli entries. The report lists every entry with its grants, `CHECK`
for `allowNixDaemon`, `allowUserNamespaces`, `nixStore = "all"` and
`repositoryMetadata = "writable"`.

Library: `wrapCli { package ? null; name; programs ? null; ... }` in
`lib/default.nix`, with the same arguments as the module entry.

### 6.2 Profile (`schemaVersion` 1, new optional object)

```jsonc
"cli": {
  "name": "my-agent",
  "home": { "perProject": false },            // path is always ~/.var/cli/<name>
  "project": { "mode": "cwd-git-root",        // cwd-git-root | cwd | path
               "path": null,
               "repositoryMetadata": "protect",
               "readOnly": [] },
  "gitConfig": true,
  "sessionBus": false,                        // computed at build time: portals or a sessionBus policy
  "nixStore": "closure",                      // closure | all
  "nixDaemon": false,
  "userNamespaces": false,
  "inheritPath": false,
  "shell": "/nix/store/…-bash-interactive-…/bin/bash",
  "binds": [ { "src": "~/.ssh/known_hosts", "dest": "~/.ssh/known_hosts", "mode": "ro", "optional": true, "create": false } ]
}
```

A launcher without cli support refuses such a profile (unknown key), which
fails closed. `match.source` is `"cli"`, `match.method` `"cli"`.

### 6.3 Launcher CLI

`flatnix-run --profile P [--project DIR] [--] [CMD ...]`. `--project` is
accepted only for cli profiles (else exit 125). No new environment switch
(interfaces.md §2.1 stays true). `--print-bwrap-args` covers cli mode,
including the project and git binds, with no side effects.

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
| `$HOME` is the private home path, not the real home path with the private home bound over it | bind the private home at the real `$HOME` | binding at the real path makes bwrap create mount-point stubs (project path, git files) inside the private home on disk; paths in the tool's state stay valid either way |
| host network namespace for `network` | `pasta`/`slirp4netns` in a private netns | parity with Flatpak and with login callbacks to `127.0.0.1`; a private mode is §10 |
| empty base context | the GUI strict profile | a CLI has no use for Wayland, X11 or the GPU; the strict profile would give it the display |
| keep the Flatpak identity (`/.flatpak-info`, instance dir) | a non-Flatpak "light" mode | invariants I1/I3/I6 and `flatpak ps` keep working; portals identify the tool when `portals` is set |
| launcher finds the git root itself | run `git rev-parse` | no `$PATH` lookups in the launcher; no git dependency |
| protect `.git/config` and `hooks` by default | everything writable; whole `.git` read-only | git runs those implicitly on the host; the rest of `.git` must stay writable for commits |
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
Entries: `agent` (`package = agent; network = true;`) and `agent-offline`
(same package, defaults).

| check | expected |
|---|---|
| run from `~/proj/sub` | project root `~/proj`; cwd inside is `~/proj/sub`; reads `~/proj/README`; a file written in `~/proj` appears on the host |
| `~/proj-wt` | commit succeeds (gitdir and commondir writable); `config` and `hooks/` there read-only |
| `.git/config`, `.git/hooks/pre-commit`, creating `.git/hooks` when absent | `EROFS`; host files unchanged |
| `~/other-repo`, `~/.ssh`, `~/secret.txt`, `~/.var/app`, other `~/.var/cli/*`, `/etc/nixos` | invisible |
| writes to the real home path, `/etc`, `/nix/store`, `/` | fail or vanish (tmpfs); host unchanged |
| `$HOME` | `/home/alice/.var/cli/agent`; `getpwuid` agrees; a config file written by run 1 is read by run 2 |
| `git config user.name` | `Alice Test`; `git config --global x.y z` fails |
| `http://127.0.0.1:<port>` | reachable for `agent`, unreachable for `agent-offline` (only `lo`) |
| session bus, system bus, a11y, Wayland, X11, pulse, nix-daemon, ssh-agent, gpg-agent sockets | unreachable; `DBUS_SESSION_BUS_ADDRESS`, `SSH_AUTH_SOCK`, `DISPLAY`, `WAYLAND_DISPLAY`, `NIX_REMOTE` absent |
| environment | keys within the §6.6 allowlist plus the terminal allowlist plus `envPassthrough`; a host `FOO_SECRET` is absent; a listed `MY_PASSTHROUGH` is present; `env` values set |
| `/nix/store` | closure only (package, `extraPackages`, shell, sh/env providers) |
| seccomp, NoNewPrivs, capabilities, `unshare(CLONE_NEWUSER)` | as `check_common_sandbox`; `EPERM` |
| run from `~` without `.git`; from a dir whose git root is `~` (a `.git` planted in alice's home) | `cwd` fallback with a notice for the first; exit 125 naming `projectDir` for the second |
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
| `allowNixDaemon` | `nix-store --add` of a file succeeds and the path is visible; building a trivial derivation whose builder is a store path in the VM succeeds; the whole store is listed; the module warning is in the evaluation output (eval check) |
| `allowUserNamespaces` | `unshare -U true` works; `agent nested-bwrap` (bwrap from the closure, `--unshare-all --bind / /`) succeeds; `nested-bwrap --proc` result recorded and asserted to whatever the kernel does, with the documented outcome; `clone3` still `ENOSYS`, `setns` still `EPERM`; the outer mounts cannot be made writable from the nested namespace |
| `portals` | `xdg-open https://example.invalid` reaches the OpenURI portal (a stub backend records the call and the app ID `org.flatnix.cli.<name>`); `Ping` of `org.flatnix.HostSecret` refused |
| `homePerProject` | two projects get two homes; state written in one is not visible in the other |
| `inheritPath` | from a `nix shell`-style `PATH` with a VM store path, that program runs inside; a `/run/current-system/sw/bin` entry is dropped |
| `projectReadOnly = [ ".envrc" ]` | writing it fails; the `core.hooksPath` warning appears for a repository that sets it inside the project |

### 8.4 Build and evaluation checks

* `launcher` (cargo test): root search (directories, `.git` files,
  `gitdir:` and `commondir` parsing, symlinked components), every C1
  refusal, the bind and `chdir` argv of cli mode, the environment build,
  terminfo farm walking, `--project` refused for GUI profiles.
* `seccomp-filters`, `seccomp-behaviour`: the 16 Flatpak variants are
  unchanged byte for byte; each `userns` variant allows exactly the listed
  syscalls and keeps every other rule.
* `lib-tests`: a cli wrapper's profile passes `--check-profile`; `programs`
  selection; completions not exported; no `lib/data` or DB file is read
  (the spec has no such paths).
* `eval-cli`: option types, the name regex, the warnings (daemon,
  daemon without network, trusted users), `hiPrio`, the Home Manager
  module equivalent, and that the GUI hook leaves the wrappers alone.

---------------------------------------------------------------------------
## 9. Implementation plan

Each step is one or more commits on `feat/cli-sandbox` with its tests:

1. Launcher: profile `cli` object and schema, project-root search and C1,
   private home and environment, skipping ungranted GUI steps, `--project`,
   git protection, terminfo, binds; unit tests.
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

* **Owner:** is git's repository layout an acceptable exception to the
  no-per-tool-knowledge rule (§2)? If not, `projectDir` keeps only `"cwd"`
  and a path, and `repositoryMetadata` and `gitConfig` are removed; the
  hooks risk (§4.3) is then documented only.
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
* **Repository protection, beyond §5.4:** the git directories are bound at
  themselves (mount points), so `.git` cannot be renamed or replaced; the
  `.git` file of a linked worktree or submodule, `commondir` and `gitdir`
  files and the `.git` files of submodules in the working tree are
  read-only too. A `.git` file whose git directory is outside the project
  is followed only when that directory points back at the project (its
  `gitdir` file, or `core.worktree`), and `commondir` only when the git
  directory is one of its `worktrees/<id>`; otherwise the launcher warns
  and binds nothing, so a `.git` file the tool wrote cannot expose another
  repository. A protected file that is a symbolic link is not protected
  (the launcher warns); every bind source is a checked realpath.
* **Mount points on the host.** Masking a missing `hooks/` or a missing
  `projectReadOnly` path makes bwrap create an empty directory at that
  path in the project on the host.
* **Not covered by a VM test:** `portals` (implemented as the filtered
  session-bus proxy plus the document portal; the test VM runs no portal
  stack), the C3 tmpfs on `~/.var/cli` in GUI sandboxes that can see the
  home directory, `repositoryMetadata = "read-only"`/`"writable"`, and
  Landlock (not implemented, §5.12).
* **Residual risk found while implementing:** a repository the tool
  creates inside the project (a new `.git` directory or file) is the
  tool's own code with its own `.git/config`; git on the host runs it when
  you work in that directory.
