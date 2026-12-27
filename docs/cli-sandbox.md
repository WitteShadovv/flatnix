# Sandboxes for CLI tools and coding agents

flatnix can run a command-line tool, such as a coding agent, in a sandbox
that sees one project directory and a private home, and nothing else of
your home directory. The first part of this page explains how to set one
up. Sections 1 to 10 describe the design, the threat model and the tests.

The interface details are in [`architecture.md`](architecture.md) (I4,
I5), [`interfaces.md`](interfaces.md) (§2 to §5) and
[`profile-schema.md`](profile-schema.md) (§10). The trade-offs are
summarised in [`security-tradeoffs.md`](security-tradeoffs.md) §8.

Contents:

- [Using CLI sandboxes](#using-cli-sandboxes)
1. [Goal and scope](#1-goal-and-scope)
2. [Rule: no per-tool knowledge](#2-rule-no-per-tool-knowledge)
3. [Research](#3-research)
4. [Threat model](#4-threat-model)
5. [Design](#5-design)
6. [Interfaces](#6-interfaces)
7. [Decisions and trade-offs](#7-decisions-and-trade-offs)
8. [Tests](#8-tests)
9. [Implementation notes](#9-implementation-notes)
10. [Not implemented](#10-not-implemented)

---------------------------------------------------------------------------
## Using CLI sandboxes

`security.flatnix.enable` does not sandbox terminal programs: a compiler
or `grep` must see your files. For a tool that acts on its own, such as a
coding agent that reads a project, runs commands and talks to a remote
service, add an entry to `security.flatnix.cli`. Entries work whether or
not `enable` is set.

```nix
security.flatnix.cli.my-agent = {
  package = pkgs.some-agent;                  # any package with programs in bin/
  network = true;
  extraPackages = [ pkgs.git pkgs.ripgrep ];  # what the tool may run
};
```

After a rebuild, the programs in the package's `bin/` are wrappers on
`PATH`. Each one starts the program in a sandbox with:

- the project, read-write at its real path ([Choosing the project
  directory](#choosing-the-project-directory));
- a private home, `~/.var/cli/my-agent`, as `$HOME` and the XDG
  directories. The tool keeps its configuration, state and login there,
  wherever it puts them, so you log in once, inside the sandbox. With
  `homePerProject = true` each project gets its own home;
- an environment built from an allowlist. `envPassthrough` adds variable
  names (for example the variable that holds an API key), `env` sets
  values;
- loopback networking only, unless you set `network`;
- nothing else of your home: no session bus, display, sound, GPU, SSH
  agent or Nix daemon unless you [grant them](#grants);
- Landlock IPC scoping as for apps (`security.flatnix.landlock`, Linux
  6.12 or later): the host's abstract Unix sockets and processes outside
  the sandbox are out of reach, also with `network`;
- Flatpak's seccomp filter, and a terminal that works as usual: TUIs,
  ^C, ^Z, window size and exit status. With
  `security.flatnix.hardening.ioUring = "deny"` (or the entry's own
  `ioUring = "deny"`), io_uring returns `ENOSYS` as well
  ([security-tradeoffs.md 1.5](security-tradeoffs/01-kernel-surface.md#15-io_uring-hardeningiouring)).

flatnix knows nothing about any tool or project format. Everything above
comes from the options you set.

> **Warning: the tool can plant code that your host runs by itself.** The
> project is writable, and some programs on your host run or obey files in
> it without asking: a version-control tool's hooks and repository
> configuration, a `.envrc` that direnv loads on `cd`, a shell prompt that
> calls such tools on every `cd`. Whatever the tool writes there runs
> outside the sandbox. By default flatnix makes the well-known files
> read-only at the project root ([`protectHostExecuted`](#files-your-host-runs-by-itself-protecthostexecuted)),
> but no list covers files the tool adds, nor repositories below the
> project root ([What the tool can still do](#what-the-tool-can-still-do)).

### Choosing the project directory

The project is the working directory (`projectDir = "cwd"`, the default)
or a fixed absolute path (`projectDir = "/home/me/src/x"`). With
`projectRootMarkers`, it is the nearest directory at or above the working
directory that has an entry with one of the names you list.

The launcher refuses these as a project (exit 125):

- `/`, your home directory and its ancestors, `~/.var`, the runtime
  directory and system directories;
- a directory at, in or above `~/.local/share/flatnix/overrides` or
  Flatpak's user directory (`~/.local`, `~/.local/share` and so on),
  which every sandbox hides;
- a directory every user can write, such as `/tmp`, because other
  programs keep their sockets there;
- a working directory reached through a symbolic link that leads out of
  its directory, because a sandboxed tool may have planted the link. `cd`
  to the real path instead.

§5.3 has the details.

### `flatnix-shell`

`flatnix-shell [-s NAME] [DIR] [-- CMD...]` starts a shell (the entry's
`shell` option) or `CMD` in the sandbox of entry `NAME`, with `DIR` as the
project: a lightweight dev container. An entry without `package` is a
shell-only sandbox:

```nix
security.flatnix.cli.dev = { network = true; allowNixDaemon = true; };
```

```sh
flatnix-shell -s dev ~/src/project -- nix develop
```

### Grants

All grants are off by default. §4.4 describes what each one lets the tool
do.

| Option | What the sandbox gets |
|---|---|
| `network` | the host network namespace, as Flatpak's `--share=network`; with `networkMode = "no-loopback"` or `"no-lan"` a private one without the host's loopback (and LAN) instead (§5.7) |
| `allowSshAgent` | your SSH agent: the tool can use its keys, not read them, to authenticate and to sign (git commits and tags too) |
| `portals` | a session bus filtered to the desktop portals |
| `binds` | further host paths, such as `{ src = "~/.ssh/known_hosts"; dest = "~/.ssh/known_hosts"; }`. In `src`, `~` is your home; in `dest`, it is the private home |
| `inheritPath` | the programs a `nix shell` or `nix develop` put on `PATH` |
| `allowNixDaemon` | the Nix daemon (as an untrusted client, even if you are in `trusted-users`; `nixDaemonTrust = "inherit"` keeps your own trust), the whole store and the host's Nix configuration, so `nix` inside uses your substituters and experimental features |
| `allowUserNamespaces` | user namespaces, for tools that start their own sandbox (§5.10) |
| `permissions` | Flatpak finish-args |
| `landlock` | Landlock IPC scoping for this entry; `null` uses `security.flatnix.landlock` (§5.12) |

### Files your host runs by itself (`protectHostExecuted`)

flatnix has one built-in list of project files: files that widespread
host programs run or obey by themselves. A tool that writes them gets code
run outside its sandbox the next time you `cd` into the project or run
git there. The list is an exception to the rule of no per-tool knowledge
(§2), because these files are conventions of security-critical host
programs, not configuration of the sandboxed tool. The default:

| Path | Why |
|---|---|
| `.git/config`, `.git/config.worktree` | every git command obeys it, including the one your prompt runs: `core.fsmonitor`, `core.pager`, `core.hooksPath`, aliases, filter and diff drivers run commands (`config.worktree` with `extensions.worktreeConfig`) |
| `.git/hooks` | run by commit, merge, checkout and push |
| `.git/commondir` | git loads the configuration and hooks of the directory it names; a main repository has none, so this entry mostly makes a new one show up in the check at exit |
| `.envrc` | direnv runs it on `cd` (once allowed, or at once under a trusted prefix) |
| `.direnv` | direnv's directory: environments that extensions such as nix-direnv load from cache without a new `direnv allow`, and `bin` directories that `layout` puts on `PATH` |

Each path that exists when the sandbox starts is read-only inside, at the
project root and in the directories directly below it (see below). The
directories above it cannot be renamed. A symbolic link on the way, or a
directory on the way that cannot be searched, refuses the launch.

Commits still work: objects, refs and the index stay writable. Commands
that change the repository's configuration (`git config`, `git remote
add`, setting an upstream branch) fail inside. Setting an upstream fails
quietly: `git switch <remote-branch>`, `git checkout -b x origin/main` and
`git push -u` print "could not write config file" but exit 0, and `git
switch` still says "set up to track", although git recorded no upstream.

When `.git` is a file (a linked worktree or a submodule checkout), that
file is read-only, so the tool cannot point it at a git directory of its
own. If that git directory lies inside the project, its configuration and
hooks are not protected. This happens with a bare repository in `.bare`
and a `.git` file that says `gitdir: ./.bare`, or after `git init
--separate-git-dir` into the project. Add those paths to
`projectReadOnly`, for example `[ ".bare/config" ".bare/hooks" ]`.

A path that does not exist is left alone, and the tool can create it.
Blocking it would need a mount point in your project on the host (an
empty `.git` or `.envrc` directory there), which changes how git and
direnv see the project. direnv still asks before it runs a new `.envrc`,
unless the directory is in direnv's whitelist (`prefix` or `exact` in
`direnv.toml`): then a new `.envrc` runs on the next `cd` without `direnv
allow`. Do not whitelist directories where sandboxed tools run.

When the sandbox has exited, the launcher looks at the missing paths again
and prints one line for each one that appeared while the tool ran:

```
flatnix-run: .git appeared in /home/me/proj while the tool ran: it is a path of protectHostExecuted, ...
```

It does the same for new `<dir>/.git`, `<dir>/.envrc` and `<dir>/.direnv`
directly below the root (the first component of each entry). A tool that
ran `git init`, or wrote an `.envrc` or a `.git/commondir`, is reported
this way. A directory the tool turned into a bare repository (`HEAD`,
`objects`, `refs` and `config`, no `.git`) is not: the launcher looks
for the names on the list only. If the tool made the project root
unreadable, so that the directories below it cannot be listed, the
launcher says so instead, and the next launch refuses to start until the
permissions are restored. Inspect what appeared before you run git or `cd` into the
directory on the host, or run git there inside `flatnix-shell`. This is
detection, not protection: a host program can run the file before the
session ends (a git-aware prompt in another terminal), the line can also
mean that you or another sandbox created the path, and a launcher killed
with `SIGKILL` checks nothing.

The paths also apply one level down. Each directory directly below the
project root that has the first component of an entry (`.git`, `.envrc`,
`.direnv` by default) gets the same protection, existing paths only. If
you start the tool in a directory of checkouts (`cd ~/src`), each
`repo/.git/config` and `repo/.git/hooks` is read-only. Those directories
become mount points: the tool cannot rename or delete them, and `git
config` in them fails, as at the root. A file cannot be renamed from one
of them into another, or between one of them and the rest of the project:
`rename` fails with `EXDEV`, so `git mv web/x api/x` fails inside the
sandbox (`mv` copies instead). This holds for any directory there with
`.git`, `.envrc` or `.direnv`, such as the packages of a monorepo. At most
32 such directories are covered, because each one costs a few mounts.
With more, none of them is, and the launcher prints a notice that names
them. Repositories deeper down (`~/src/group/repo`) are not covered. Start
the tool inside the repository you work on.

If a symbolic link sits at one of the paths, the launcher refuses to
start: the path cannot be protected, and a sandboxed tool may have planted
the link. Check where it points and remove it. This applies one level down
too: a monorepo whose packages link `.envrc` to the root's
(`svc/.envrc -> ../.envrc`) does not start with the default list.

Mercurial is not on the list. hg reads several files that the tool can
add next to `.hg/hgrc` (`hgrc-not-shared`, and a `sharedpath` with
`shared` in `requires`), and `hg init` creates no hgrc at all, so a
read-only hgrc would protect almost nothing. For a Mercurial project, list
`.hg/hgrc`, `.hg/hgrc-not-shared` and `.hg/requires` in `projectReadOnly`
(§9.3 explains the limits).

To shorten the list or turn it off:

```nix
security.flatnix.cli.my-agent.protectHostExecuted = [ ".git/config" ".git/hooks" ]; # fewer
security.flatnix.cli.my-agent.protectHostExecuted = [ ];  # off (the report flags it)
```

### Describing your projects

Everything else about your projects is a generic option. For git
checkouts, for example:

```nix
security.flatnix.cli.my-agent = {
  # ...
  projectRootMarkers = [ ".git" ];                  # the checkout, not the subdirectory
  projectReadOnly = [ ".envrc" "scripts/hooks" ];   # more paths, also when missing
  binds = [ { src = "~/.gitconfig"; optional = true; } ];  # your identity, read-only
};
```

`projectReadOnly` adds paths of your own. Add every file that something on
your host runs or loads from your projects, for example a `mise.toml` your
shell trusts, or the directory `core.hooksPath` names. It works like
`protectHostExecuted`, except that a missing path, or its first missing
parent, is masked by an empty read-only directory, so the tool cannot
create it. bubblewrap leaves that directory in the project on the host.

Both options protect only what they name. A file the tool adds elsewhere
is not covered, and for git several new files redirect it ([What the tool
can still do](#what-the-tool-can-still-do)). A bound configuration file is
readable by the tool, with any token in it.

The project is only what the root is. A linked worktree's or submodule's
git directory outside it is not visible unless you bind it, and then
nothing protects its configuration.

### Read-only paths in a writable bind

A bind can be writable with some paths inside it kept read-only. Use this
for a tool's own state directory in which programs on your host later run
or load some files (hooks, plugins, a settings file that defines
commands):

```nix
binds = [ {
  src = "~/.config/some-tool";
  mode = "rw";
  readOnly = [ "hooks" "plugins" "settings.json" ];
} ];
```

The paths are protected like `projectReadOnly`: a missing path is masked
so the tool cannot create it, and a symbolic link on the way refuses the
launch. bubblewrap leaves an empty directory at a masked path on the
host, so create the file first if a host program expects a file there.
Nothing is read-only by default, because flatnix does not know any tool's
layout.

### What the tool can still do

The sandbox gives the tool some things by design. §4.2 to §4.4 have the
full list.

- **Read and send the project.** It can read every file in the project,
  including untracked secrets such as `.env`, and rewrite or delete it,
  including git history: keep a remote or a backup. With `network` it can
  send the project and its own auth token anywhere; the sandbox does not
  filter destinations. Through the host network namespace it also reaches
  services on your loopback, and abstract Unix sockets of the host where
  Landlock is not used, the X server's among them: with an X server that
  accepts local clients without a cookie, that is your whole desktop. The
  launcher warns at each launch then (§5.12); on a kernel with Landlock,
  `landlock = "require"` makes sure it is used.
- **Plant code that runs later.** Whatever the tool writes, you may later
  run on the host: build files, scripts, `.envrc`, a flake's `shellHook`,
  the code itself. Some host programs also run files from the project
  without you asking, as soon as you or your shell prompt use them there.
  `protectHostExecuted` keeps the tool from changing git's configuration
  and hooks, but it can still add files that git obeys: a `commondir` or
  `config.worktree` file, a nested repository recorded as a submodule, a
  repository in a subdirectory, or a half-finished rebase. Through the
  `commondir` of a linked worktree, even your other worktrees outside the
  project run a configuration the tool planted. In a repository with
  submodules, their git directories (`.git/modules`) and their `.git`
  files inside the project stay writable too. §4.3 lists each case.
- **Write to your terminal.** It can send escape sequences (titles,
  hyperlinks, clipboard writes on terminals that allow OSC 52). Injecting
  input (`TIOCSTI`) is blocked.
- **Use the Nix daemon**, with `allowNixDaemon`: build and realise
  arbitrary derivations, see the whole `/nix/store` and download through
  the daemon even without `network`. The tool is an untrusted client by
  default. With `nixDaemonTrust = "inherit"` and your user in
  `nix.settings.trusted-users`, this grant is equivalent to root. The
  module and the launcher warn.

`protectHostExecuted` and `projectReadOnly` are defence in depth, not a
boundary. After a session, review the diff before you run anything the
tool wrote. Run git on the project inside `flatnix-shell`, or inspect
`.git` and new nested repositories before you run git on the host.

Tools that start their own bubblewrap sandbox for the commands they run
fail inside flatnix by default ("No permissions to create a new
namespace"). Turn the tool's own sandbox off in its configuration, since
flatnix already sandboxes it, or set `allowUserNamespaces`. That grant
exposes the kernel's user-namespace attack surface and uses a flatnix-only
seccomp variant. Tools whose own sandbox uses Landlock and seccomp nest
without it.

### An unsandboxed copy earlier on `PATH`

NixOS installs the wrappers into the system profile with high priority,
which wins only inside that profile. A copy of the same tool in a per-user
profile (`users.users.<u>.packages`, Home Manager's `home.packages`,
`~/.nix-profile`, `nix profile install`) or in `~/.local/bin` comes first
on `PATH` and runs unsandboxed. So does the tool in `nix run`, `nix shell`
or a dev shell, and a copy an editor extension bundles. Install the tool
only through the `security.flatnix.cli` entry, or declare the entry in
that user's Home Manager configuration (§6.1).

The NixOS module warns when `users.users.<u>.packages`, or a Home Manager
user's `home.packages`, holds a copy of a cli entry's package (by
`lib.getName`, `meta.mainProgram` or the entry's `programs`), and names
the user and the profile. With `useUserPackages` it also warns about a
copy in `users.users.<u>.packages` of a Home Manager entry's package:
both end up in one profile at the same priority. A copy in the wrapper's
own profile does not warn. `flatnix check` lists the copies that come
first on the `PATH` of the user who runs it, including `~/.nix-profile`
and `~/.local/bin`
([security-tradeoffs.md 8.4](security-tradeoffs/08-cli-sandboxes.md#84-an-unsandboxed-copy-earlier-on-path)).

### Checking the result

The report lists every entry with its grants in a section `cli
sandboxes`: `system.build.flatnixReport` on NixOS, `home.flatnixReport`
with Home Manager. `system.build.flatnixCliReport` is that section alone.
Lines marked `CHECK` need a look (§6.1).

---------------------------------------------------------------------------
## 1. Goal and scope

flatnix sandboxes GUI apps. Terminal programs pass through unsandboxed
(architecture.md §5.1 rule 2). That is the right default: a compiler or
`grep` must see your files. Tools that act on their own are different,
such as coding agents that read a project, run commands and talk to a
remote service. Input you do not control drives them too: files in the
project, web pages and tool output can steer them through prompt
injection. For them you want the opposite default:

* the tool sees one project directory (read-write) and its own state, and
  nothing else of your home;
* network only if you grant it;
* no access to your desktop session (bus, display, sound, keyring) unless
  you grant it;
* the terminal behaves as usual: TUIs, ^C, ^Z, resizing and exit codes
  work;
* background processes end with the tool: what it leaves running is asked to
  exit and killed two seconds later (§5.13).

Each entry of `security.flatnix.cli` puts the programs of one package on
`PATH` as wrappers ([Using CLI sandboxes](#using-cli-sandboxes)). Run in a
project directory, each one starts in a sandbox that holds that directory
and a private home `~/.var/cli/<name>`. The tool keeps its configuration,
state and login there, so flatnix never needs to know where any tool keeps
its files. A second front end, `flatnix-shell [dir]`, starts a shell (or a
given command) in the same kind of sandbox: a lightweight dev container
limited to one project.

The project is writable, and programs on the host run some project files
by themselves. By default the well-known ones at the project root are
read-only (`protectHostExecuted`, §5.4). This is the one built-in list and
the one exception to §2. Files the tool adds, and repositories below the
project root, are not covered (§4.3).

Out of scope: sandboxing every terminal program by default, network
filtering by destination (§10), and macOS.

---------------------------------------------------------------------------
## 2. Rule: no per-tool knowledge

flatnix contains no knowledge of specific apps or tools: no program names,
no tool-specific paths (such as a tool's dot-directory under `~`), no
per-tool flags or presets and no name lists, in code, data files or module
defaults. Every behaviour comes from a generic signal or an option you
set. The CLI sandbox meets this rule as follows.

* **State location is contained, not configured.** The tool gets a whole
  private home as `$HOME` and its XDG directories. Wherever it keeps its
  files, they land there. There is nothing to list per tool.
* **Every behaviour comes from a generic signal or a user option.**
  Generic signals are the capabilities the user grants (`network`,
  `allowSshAgent` and the other grants), the closure contents the wrapper
  builder already inspects generically (an Electron or Chromium runtime,
  §5.10), protocol and interface names (D-Bus, the portal interfaces, the
  `ssh-auth` socket, the Nix daemon socket) and the terminal's own
  variables (`TERM`, `TERMINFO_DIRS`).
* **The CLI sandbox never reads the per-app data** that exists for GUI
  apps (`lib/data/aliases.json`, `excludes.json`, `nix-overrides.json`,
  the Flathub database). It adds no data file.
* **No project format is known either.** flatnix does not search for a
  repository root, follow `.git` files or `commondir`, or bind
  `~/.gitconfig`. Generic options do these jobs when you set them:
  `projectRootMarkers` (names that mark a project root), `projectReadOnly`
  (paths made read-only) and `binds` (host files such as a configuration
  file). Their defaults are empty. Resolving git's indirections in the
  launcher would also not hold: files the tool adds reach the same
  triggers (§4.3).
* **The exception: files the host runs by itself.** `protectHostExecuted`
  has one built-in default list (`lib/cli-host-executed.nix`):
  project-relative paths that widespread host programs run or obey
  without being asked (`.git/config`, `.git/config.worktree`,
  `.git/hooks`, `.envrc`, `.direnv`). It is allowed because these files are
  conventions of security-critical programs on the host, which the sandbox
  exists to protect, not configuration of the sandboxed tool. The list is
  data in one Nix file. The launcher and the builder only see a list of
  paths ("read-only if present", §5.4): they parse no file format and
  follow no `.git` file. An entry belongs on the list only if a widespread
  host program executes code from it on its own (prompt, `cd`, any command
  in the project) and it is not ordinary project content. The user can
  shorten or empty the list.
* **Documentation** explains the generic options and shows how to set
  them for a common case (a git checkout) as an example. Apart from the
  one list, flatnix ships no presets: no data file and no code path names
  a tool.

---------------------------------------------------------------------------
## 3. Research

### 3.1 What coding-agent CLIs need

The common agent CLIs, and the sandboxes people build around them (§3.2),
all need the same things. None of them needs anything tool-specific from
the sandbox:

| Need | How they get it | Design answer |
|---|---|---|
| configuration, session state, history, auth token | files under `$HOME` (a dot-directory or `$XDG_CONFIG_HOME`/`$XDG_DATA_HOME`/`$XDG_STATE_HOME`), sometimes an API key in an environment variable | private home (§5.2); `envPassthrough` for keys |
| network | HTTPS to the vendor's API; for login a browser redirect to a `127.0.0.1` callback, or a device code you type in a browser | `network` shares the host network namespace, so a host browser reaches the callback; `portals` lets `xdg-open` open the browser (§5.7) |
| the project | read-write at its real path; often the repository root rather than the working directory, so that the root's instruction files and the repository are visible | `projectDir`, `projectRootMarkers` (§5.3) |
| a terminal | full-screen TUI, raw mode, `SIGWINCH`, ^C | the launcher's supervisor (architecture.md §6.12), unchanged |
| tools | `git`, `rg`, language toolchains, often a shell and `node`/`python` from `PATH` | `extraPackages`, `inheritPath`, `allowNixDaemon` (§5.8, §5.9) |
| optionally git push | `ssh-agent`, `~/.ssh/known_hosts`, git config | `allowSshAgent`, `binds` (the user lists the files) |
| optionally their own sandbox for the commands they run | bubblewrap (needs user namespaces), or Landlock plus seccomp (needs none), or a container engine | §5.10 |

### 3.2 Prior art

* **numtide/claudebox** (bubblewrap, Nix) shadows `$HOME` but binds the
  tool's own dot-directory from the real home. The project's parent is
  read-only. SSH agent, GPG agent and `$XDG_RUNTIME_DIR` are opt-in. It
  states it is "not a security boundary".
* **aibox** (bubblewrap, Nix) makes `$HOME` a tmpfs skeleton and binds a
  hard-coded list of agent state directories back read-write. It does not
  clear the environment (API tokens pass through), binds the Nix daemon
  socket and `/nix/store`, and allows nested user namespaces. It describes
  itself as accident protection, not containment.
* Other wrappers (ai-jail, jail-nix based "jailed agents", cplt,
  agent-locker, agentpen) combine bubblewrap, Landlock and seccomp.
  agentpen adds a separate network namespace with `passt` and nftables.
  agent-locker blocks `TIOCSTI`.
* Agent CLIs with a built-in sandbox use either bubblewrap or Landlock
  plus seccomp. bubblewrap needs unprivileged user namespaces, so it fails
  inside another bwrap started with `--disable-userns`, inside many
  containers and under the AppArmor userns restriction of some
  distributions. Landlock plus seccomp needs no namespace and nests. One of
  these CLIs offers a documented "weaker nested sandbox" mode for this
  case.

flatnix differs in four ways: no list of tool directories (claudebox and
aibox both bind per-tool paths), an environment allowlist instead of a
pass-through, Flatpak's seccomp filter and namespace setup, and the
existing supervisor for terminals and signals.

### 3.3 The nesting problem

flatnix's sandbox has `--unshare-user --disable-userns` and Flatpak's
seccomp filter. The filter returns `EPERM` for `unshare`, `setns`,
`mount`, `umount2`, `pivot_root`, `chroot` and `clone(CLONE_NEWUSER)`, and
`ENOSYS` for `clone3` and the new mount API. A tool that starts its own
bubblewrap therefore fails inside flatnix. The fix belongs in the tool or
in the user's configuration of it: most such tools let you turn their own
sandbox off when an outer one exists. For the other case flatnix offers
one generic switch, `allowUserNamespaces` (§5.10), off by default. It
never looks at which tool is running.

Even with user namespaces allowed, a nested bubblewrap that mounts a fresh
`/proc` could fail. bwrap's own `--proc` covers parts of `/proc` with
read-only mounts, those are locked in a nested user namespace, and the
kernel can then refuse a new procfs (`mount_too_revealing`). Some tools
offer a "no proc" mode for containers for this reason. On the
nixos-unstable kernel of the VM tests, with `allowUserNamespaces`,
`unshare -U`, a nested `bwrap --ro-bind / / --dev /dev` and the same with
`--proc /proc` all work. `vm-cli-grants` asserts it, so a kernel that
starts refusing it shows up as a test failure.

---------------------------------------------------------------------------
## 4. Threat model

### 4.1 Attacker and assets

As for GUI apps (architecture.md §1), the sandboxed program is untrusted.
Here that includes every command it runs, everything it downloads, and an
adversary who controls its input (a malicious file in the project, a web
page, a poisoned dependency). The launcher, bwrap, the Nix configuration
and the user's other processes are trusted.

The sandbox protects:

* the rest of the home directory: SSH and GPG keys, cloud and
  package-registry credentials, browser profiles, password stores, other
  repositories, shell start-up files;
* the desktop session: session and system bus, display, clipboard, sound,
  keyring, portals;
* host processes and other sandboxes' data;
* the Nix store's integrity and the host's `/etc` and `/run`.

### 4.2 What the tool gets by design

The tool needs these to work, so the sandbox does not protect them:

* **The project, read-write.** The tool can read every file in it,
  including untracked secrets such as `.env` files, and can delete or
  rewrite it, including git history. Keep a remote or a backup.
* **Its private home**, including its auth token and the history of every
  session, from every project unless `homePerProject` is set (§5.2).
* **The network** when `network = true`. With the project and the token in
  reach, exfiltration is possible, and the sandbox does not try to prevent
  it. The host network namespace is shared, as with Flatpak's
  `--share=network`, so the tool can also reach services listening on the
  host's loopback (databases, dev servers, local model servers) and
  abstract Unix sockets of the host (for example an X11 server's abstract
  socket). Landlock scoping (§5.12) closes the abstract sockets where the
  kernel offers it. A separate network mode (§10) would close the
  loopback. An X server that listens on TCP (`ssh -X` forwarding on
  `localhost:6010`) stays reachable; the launcher warns about it once per
  login session
  ([security-tradeoffs.md 2.2](security-tradeoffs/02-display.md#22-x11-over-tcp)).
* **The terminal.** The tool writes to your terminal, so it can send escape
  sequences (title, hyperlinks, OSC 52 clipboard writes on terminals that
  allow it). The seccomp filter blocks injecting input into the terminal
  (`TIOCSTI`, `TIOCLINUX`).

### 4.3 Residual host escape: code you run later

The tool writes files that you, or programs on the host acting for you,
later run. This is the main residual risk, and no sandbox around the tool
can close it.

Host programs run some project files implicitly. Git is the common case:
the repository's `config` (`core.fsmonitor`, `core.pager`,
`core.sshCommand`, filter and diff drivers, aliases) and `hooks/*` run
commands, often from a shell prompt that calls git on every `cd`.
`protectHostExecuted` (by default) and `projectReadOnly` (§5.4) make such
files read-only, but only the paths they name. Files the tool adds can
still get code run on the host, and a list of paths cannot cover them
(masking a missing `commondir` breaks git on the host, which then fails to
read it):

* **A `commondir` file.** Git then loads the configuration and hooks of a
  directory the tool made. A new `.git/commondir` at the root (or in a
  checkout directly below it) is reported when the sandbox exits. The
  existing `commondir` of a linked worktree,
  `.git/worktrees/<name>/commondir`, is writable and not reported. So a
  worktree outside the project, which the tool cannot see, runs the
  configuration of a directory the tool made inside the project on its
  next `git status`.
* **A `config.worktree` file**, with `extensions.worktreeConfig`.
* **A nested repository recorded as a gitlink in the index.** A plain `git
  status` in the user's checkout runs `git status` in it, with its
  configuration.
* **A repository in a subdirectory.** It runs when a git-aware prompt shows
  that directory. A new one with a `.git` directly below the root is
  reported when the sandbox exits; a deeper one is not, and neither is a
  directory below the root that the tool turned into a bare repository
  (`HEAD`, `objects`, `refs`, `config`, no `.git`).
* **A planted `rebase-merge/git-rebase-todo` with `exec` lines.** It runs
  on `git rebase --continue`.
* **Submodules.** In a superproject the submodules' git directories
  (`.git/modules/*`, with their `config` and `hooks`) and the submodules'
  `.git` files stay writable, and `git status` in the superproject runs
  `git status` in each submodule. The default does not follow them; a
  gitlink reaches the same trigger anyway.
* **Repositories deeper below the project root.** The entries apply at
  the root and in up to 32 directories directly below it (§5.4). A
  repository two levels down (`~/src/group/repo`), or any of them when
  more than 32 directories below the root have something to protect,
  keeps a writable `.git/config` and `.git/hooks`; in the second case the
  launcher prints a notice. `projectRootMarkers` does not help when the
  root has no marker.
* **A missing default path** (no `.envrc`, no `.git` yet) can be created
  (§5.4). The launcher reports it when the sandbox exits, but a host
  program can run it before then.

Git's own `diff.ignoreSubmodules = dirty` stops the `git status` trigger
of the gitlink case, but not `git diff`. With `all`, a check with git 2.56
found `status`, `diff`, `diff HEAD` and `commit --dry-run` stopped. That
is a setting of the user's git, not of flatnix.

Build files, scripts, `.envrc` (direnv runs it on `cd`), a flake's
`shellHook`, editor task files and the code itself are ordinary project
files. Anything the tool changed there is code the tool wrote.

What to do: review the diff before you run anything on the host, and read
the lines the launcher prints at exit about paths that appeared. Run git
and builds on the project inside `flatnix-shell` (§5.11) after a session,
or inspect the repository directory and new nested repositories first.
`protectHostExecuted` and `projectReadOnly` are defence in depth, not a
boundary. They stop a tool that edits the well-known files (`pre-commit
install`, `git config core.hooksPath`, a prompt-injected "add this hook"),
not one that sets out to get around them.

The same holds for a directory you bind read-write (`binds`, §5.5), such
as a tool's state directory in your real home. If a program on the host
later runs or loads files from it (hooks, plugins, a settings file that
defines commands), the tool can change them. The bind's `readOnly` keeps
the paths you name read-only, with the rules and the limits of
`projectReadOnly`: a file the tool adds elsewhere in the directory is not
covered. A `readOnly` path that the sandbox could also write through the
project root or another writable mount refuses the launch (§5.5). The
report marks every read-write bind into a home directory (`~/`, `/home`,
`/root`) with a `CHECK`, `readOnly` or not, and so does a writable home
grant in `permissions` (§6.1).

### 4.4 Grants that change the model

| Grant | What the tool can then do |
|---|---|
| `allowNixDaemon` | Build and realise arbitrary derivations through the host's daemon. Nix sandboxes builds only when the host's `nix.settings.sandbox` is `true`; with `"relaxed"` any client may opt out with `__noChroot`, and the NixOS module warns. Fixed-output derivations and substituters fetch from the network even with `network = false`, so the daemon is an exfiltration channel. Fixed-output builds also run in the host's network namespace, so the tool can talk to services on the host's loopback (`127.0.0.1`) and abstract sockets and read their answers through the build log, even with `network = false` and outside Landlock's scope (§5.9). It can fill the disk and read the whole `/nix/store`. The tool reaches the daemon as an untrusted client through a per-launch proxy. With `nixDaemonTrust = "inherit"`, or a Nix without the proxy's feature, and your user in `nix.settings.trusted-users`, this grant is equivalent to root (a trusted client can disable the build sandbox and add substituters), and the module and the launcher warn (§5.9). |
| `allowSshAgent` | Use (not read) every key in your agent, for any host, for as long as it runs: to log in, and to sign, for example git commits and tags (`gpg.format = ssh`). Prefer an agent with only a deploy key, or confirm-on-use keys (`ssh-add -c`). The report marks it `CHECK`. |
| `allowUserNamespaces` | Create user, mount, pid and network namespaces: the kernel's user-namespace attack surface (historically a frequent source of local privilege escalations), and a flatnix-only seccomp variant instead of Flatpak's filter. That variant refuses netfilter configuration and io_uring, so a tool that sets up a firewall in its own network namespace fails at that step, and one that requires io_uring fails. It cannot undo the outer sandbox's mounts: they are locked in a nested namespace. |
| `portals` | Call xdg-desktop-portal interfaces as app `org.flatnix.cli.<name>` (open URLs, notifications, the file chooser). Each portal applies its own consent. |
| `permissions` | Anything a Flatpak finish-arg grants (§6.1), with the same meaning as for GUI apps. The report marks host-escape grants (the names, sockets and paths that the GUI builder never takes from Flathub, security-tradeoffs.md §4.3) and runtime-directory grants with a `CHECK`, as the GUI report does for `apps.<name>.permissions`. |

### 4.5 Invariants

The GUI invariants I1 to I8 hold for CLI sandboxes, with two scoped
changes:

* **I4** gains: "unless the profile has `cli.userNamespaces = true`; then
  `--disable-userns` is omitted and the seccomp file is the flatnix-only
  `userns` variant (§5.10)".
* **I5** gains: "unless the profile has `cli.nixStore = "all"`; then
  `/nix/store` is bound read-only as a whole (never `/nix/var` except a
  daemon socket with `cli.nixDaemon`)".

New invariants for cli profiles (profiles with a `cli` object):

| # | Invariant |
|---|---|
| C1 | The project root is never `/`, `$HOME` or an ancestor of it, a directory under `/nix`, `/proc`, `/sys`, `/dev`, `/run`, `/etc`, `/boot`, `/usr`, `/bin`, `/sbin`, `/lib`, `/lib32`, `/lib64`, `/efi` or `/root`, `$XDG_RUNTIME_DIR`, `~/.var` or anything below `~/.var`, or a directory at, in or above `~/.local/share/flatnix/overrides` or Flatpak's user directory. If `$HOME` is not your home directory in the user database, the same holds for that one. Nor is it a directory every user can write (`/tmp`, `/var/tmp`: other programs keep sockets there, and a socket works across the network namespace), or a directory that directly holds one (`/var`). The check runs on the realpath, and on the directory the launcher opened once and binds by fd. A violation is exit 125 with a message naming the option to use. Nor is the root chosen through a symbolic link that is not owned by root and leads out of the directory that holds it (the working directory as `$PWD` names it, or `--project DIR`): exit 125. |
| C2 | No session bus, system bus, a11y bus, Wayland, X11, PulseAudio, PipeWire, document portal, GPU device or host font or icon mount unless the profile grants it (`portals`, `permissions`). |
| C3 | A private home is mounted only into the sandboxes of its own entry. `~/.var/cli` is hidden (an empty tmpfs) in every other flatnix sandbox, GUI or CLI, that can see the home directory, as `~/.var/app` is. |
| C4 | Each `projectReadOnly` path, and each `protectHostExecuted` path that exists at launch, is read-only, or the first component on the way to it that is not a directory is. A missing `projectReadOnly` path is an empty read-only directory, so the tool cannot create it; a missing `protectHostExecuted` path gets no mount. The directories above it are mount points, so they cannot be renamed or replaced. Bind sources are opened below the project root without following a link; a symbolic link on the way is exit 125 (for both options). Only listed paths are covered (§4.3). The `readOnly` paths of a read-write `binds` entry get the same treatment below the bind's source, which is opened once and bound by fd (§5.5). A read-write bind or grant that shows the project again gets the project's read-only paths too (§5.5). |
| C5 | The environment is the host allowlist of architecture.md §6.6 plus the terminal allowlist (§5.6) plus only the names the user lists. No `SSH_AUTH_SOCK`, `DBUS_*`, `DISPLAY`, `WAYLAND_DISPLAY`, `NIX_*` or `PATH` from the host unless granted. |

---------------------------------------------------------------------------
## 5. Design

### 5.1 From option to sandbox

A cli profile is an ordinary flatnix profile (same launcher, same bwrap
argv order, same instance directory and `/.flatpak-info`, same seccomp
filter, same supervisor) with an extra top-level `cli` object (§6.2). The
object switches the launcher into cli mode:

```text
EVAL                                   BUILD                                  LAUNCH
security.flatnix.cli.<name> ─┐         flatnix-mkprofile wrap-cli            bin/<prog>: exec flatnix-run --profile P -- <orig prog> "$@"
  package, programs,         ├─ lib ─▶  no classification, no app-ID lookup,   flatnix-shell [-s name] [dir] [-- cmd]
  extraPackages, options     │ wrapCli   no Flathub database; base context    flatnix-run (cli mode)
                             │           = empty; layers = options, then       1. resolve project root (cwd, marker or path) + C1
 wrapper on PATH (hiPrio) ◀──┘           permissions                           2. private home ~/.var/cli/<name>[/by-project/…]
 flatnix-shell (one script               closure = package + shell +            3. GUI steps that the context grants, nothing else
  naming every entry's profile)          extraPackages + sh/env providers      4. project, read-only paths, nix, binds (step M), chdir
                                         writes share/flatnix/<id>.profile.json  5. supervise as for GUI apps (§6.12)
                                         and bin/<prog> wrappers
```

App ID: `org.flatnix.cli.<name>`. `<name>` (the option key) must match
`^[A-Za-z_][A-Za-z0-9_-]{0,63}$`. The dash is allowed because it is the
last ID element. The ID is used where every flatnix ID is: the instance
directory, `flatpak ps`, the systemd scope, the per-app `tmp`, and the
portal identity when `portals` is set. It never collides with a Flathub
ID.

The Flatpak identity stays (`/.flatpak-info`, `container=flatpak`,
`FLATPAK_ID`). A tool that detects Flatpak and calls `flatpak-spawn
--host` fails closed: there is no session bus, and with `portals` the
proxy does not allow `org.freedesktop.Flatpak`.

### 5.2 Private home

* Path: `~/.var/cli/<name>` (mode 0700). The launcher creates it with the
  `mkdir_open_beneath` helper (no symlink following), like
  `~/.var/app/<appId>`.
* Inside the sandbox it is bound at its real path and is `$HOME`. The
  synthesised `/etc/passwd` names it as the home directory, so tools that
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
* With `homePerProject = true` the home is
  `~/.var/cli/<name>/by-project/<16 hex digits of sha256(project realpath)>-<basename>`
  (the basename with characters other than ASCII letters, digits, `.`, `_` and
  `-` replaced by `_`, at most 32 of them, leading dots removed). Each
  project then has its own state and history, and a prompt injected in one
  project cannot read another project's transcripts. The cost: you log in
  once per project, because flatnix cannot split the token from the
  history without knowing the tool.

Logging in: the tool runs its usual flow inside the sandbox. A device-code
flow works with `network`. A browser flow with a `127.0.0.1` callback also
works with `network`, because the host network namespace is shared: copy
the URL into your browser, or set `portals = true` so that `xdg-open`
opens it through the OpenURI portal. An API key can come from your
environment (`envPassthrough`) or a file in the private home.

### 5.3 Project directory

`projectDir` selects the project root. The working directory selects
nothing else.

| Value | Project root |
|---|---|
| `"cwd"` (default) | `realpath(cwd)`. With `projectRootMarkers`: the nearest ancestor of it (itself included) that has an entry with one of those names (any type, by `lstat`), else the working directory with a one-line notice on stderr. |
| an absolute path | that path (realpath), whatever the working directory |

`projectRootMarkers` (list of file names, default `[ ]`) is the user's
description of their projects, for example `[ ".git" ]` or
`[ "flake.nix" ]`. The launcher attaches no meaning to the names.

`flatnix-run --project DIR` (used by `flatnix-shell DIR`) overrides it for
one launch. The caller is trusted, so this is not a privilege, but C1
still applies.

#### Planted links

The tool can create symbolic links in its project. Say it makes `notes` a
link to `~/.ssh`. If the user later works in `notes`, `realpath(cwd)`
would make `~/.ssh` the next project. So when `$PWD` names the working
directory (same inode) through a link that is not owned by root and leads
out of the directory that holds it, the launcher refuses to start (exit
125). The message says to `cd` to the real path or to name the project.
`--project DIR` gets the same check on `DIR`.

A link that stays inside its directory (`docs -> real-docs`) and system
links (owned by root, such as a symlinked `/home`) are accepted. A
convenience link of your own that leads elsewhere (`~/src -> /data/src`)
is refused too: use the real path.

The check needs `$PWD`. A shell that resolves links on `cd` (`set -P`, or
zsh's `chase_links`) sets `$PWD` to the real path, so a planted link that
leads to a directory C1 does not refuse goes unnoticed there. Look where
you `cd` in a project a tool has written.

#### Opening and binding the root

1. The launcher opens the root once (`O_PATH`) and checks that the kernel
   names the opened directory exactly like the chosen root. Otherwise
   another running sandbox that can write the root's parent (a sandbox
   started in `~/src/mono` while the next one starts in `~/src/mono/pkg`)
   could swap the directory for a link to `$HOME` between the checks and
   bwrap's mount. A swap is exit 125. A swap after the open changes
   nothing, because the fd is what is bound.
2. C1 check on that directory (§4.5). A typical failure: a home directory
   that itself has a root marker (a home directory kept in git, with
   `projectRootMarkers = [ ".git" ]`) resolves to `$HOME`. The message
   names `projectRootMarkers`, `projectDir` and `flatnix-shell DIR`.
   `cd /tmp` and then starting the tool is refused as well: the shared
   temporary directory holds other programs' sockets (a terminal
   multiplexer's, an X server's), and a sandbox that can connect to them
   can run commands on the host, even with `network = false`. Use a
   directory of your own below it (`/tmp/scratch`). The check goes by the
   directory's mode, not by a list of paths. A project directory that
   merely contains sockets (a database's socket in the project) is
   accepted: that is the user's own choice of project.
3. `--bind-fd <fd> <root>` (step M, after the home tmpfs and the private
   home), from the fd of step 1.
4. `--chdir <realpath(cwd)>` if the working directory is inside the root,
   else `--chdir <root>`. flatnix does not rely on bwrap's implicit "chdir
   to the old working directory, else `$HOME`".

### 5.4 Read-only project paths

Two options name project-relative paths that are made read-only:

* `protectHostExecuted` (default: the list in `lib/cli-host-executed.nix`,
  §2) names files that host programs run or obey by themselves:
  `.git/config`, `.git/config.worktree`, `.git/hooks`, `.git/commondir`,
  `.envrc`, `.direnv`. Only paths that exist at launch are protected; a
  missing one gets no mount, and is checked again at exit (below). The user can shorten the list or set `[ ]`. The report
  then flags the entry (`CHECK: host-executed paths writable: …`). There
  is no warning: the default is the documented behaviour, and turning it
  off is your choice.
* `projectReadOnly` (default `[ ]`) names further paths of the user's own
  (a `mise.toml` the shell trusts, the directory `core.hooksPath` names).
  A missing one is masked, so the tool cannot create it.

The builder passes them to the profile as `project.readOnlyIfPresent` and
`project.readOnly`. The launcher knows no names. For each entry it walks
the path from the root (C4):

* **The path, or the first component on the way that is a file instead of
  a directory**, is bound read-only at itself. When `.git` is a file (a
  linked worktree, a submodule checkout), `.git/config` thus protects the
  `.git` file, and the tool cannot point it at a git directory of its own.
  In a linked worktree or a submodule checkout the git directory it names
  is outside the project and not visible at all (§9.2).
* **A component that cannot be checked** because a directory on the way is
  not searchable (`EACCES`), or any error other than "does not exist",
  refuses the launch (exit 125) with the path and the directory's mode,
  for both options. Otherwise a tool could `chmod 000 .git` in one session
  and have the next one start without any `.git` protection.
* **A missing component**: for `projectReadOnly` the first missing one gets
  an empty read-only directory (`--tmpfs` followed by `--remount-ro`), so
  neither it nor anything below it can be created. For
  `protectHostExecuted` the entry is skipped (no mount, not even for the
  directories above it) and its first missing component is checked again
  at exit.
* **Every directory above it** is bound read-write at itself. That changes
  nothing about access, but makes it a mount point: the tool cannot rename
  it (`EBUSY`) and put a directory of its own in its place. A file cannot
  be renamed into or out of it either (`EXDEV`): `rename` does not cross
  mounts.
* **A symbolic link on the way** refuses the launch (exit 125), for both
  options: the path cannot be protected, and a launch that silently left
  it writable would fail open. For a `protectHostExecuted` entry the
  message says that a tool (possibly a sandboxed one) may have planted the
  link and asks to check and remove it. It does not suggest dropping the
  entry.
* **Bind sources are file descriptors** (`--ro-bind-fd`, `--bind-fd`) that
  the launcher opens below the project root, component by component with
  `O_NOFOLLOW`, so a link swapped in after the check cannot redirect a
  bind.

A path below a read-only entry is never bound read-write again. A path in
both lists is masked when missing. For a git checkout the default keeps
the repository writable (objects, refs, the index: commits work) while its
configuration and hooks are not, and `.git` cannot be renamed. Git
commands that write the configuration (`git config`, `git remote add`,
setting an upstream branch, `git submodule init`) fail inside.

Not covered: a git directory that the `.git` file names inside the
project, as in the bare-repository layout (`.bare/` plus a `.git` file
with `gitdir: ./.bare`, worktrees in subdirectories) or after `git init
--separate-git-dir=<directory in the project>`. Its `config` and `hooks`
stay writable, and no notice is printed, because the launcher parses no
file. Users of such a layout add those paths to `projectReadOnly` (for
example `[ ".bare/config" ".bare/hooks" ]`).

Why missing defaults are not masked: bubblewrap needs a mount point, and
it creates it in the project on the host, where it stays (§9.4: removing it
would lift the mask of another sandbox on the same project). An empty
`.git` directory in every project a tool ever ran in would make it look
like a repository root to editors and to `projectRootMarkers`, and block
`git init` inside. An empty `.envrc` directory or file makes direnv
complain on every `cd`. For direnv a new `.envrc` still needs `direnv
allow` (unless the directory is trusted by prefix). A new repository is
like any repository the tool creates (§4.3). A user who wants a missing
path blocked lists it in `projectReadOnly` and accepts the mount point.

#### Directories directly below the root

The root may be a directory of checkouts, or a repository may hold another
one. The launcher reads the root once (`readdir`, no link followed) and
looks in each directory there for the first component of each
`protectHostExecuted` entry (`.git`, `.envrc`, `.direnv` by default). A
directory that has one gets every entry below it, as the root does
(`repo/.git/config`, `repo/.git/hooks`, `repo/.envrc`, ...), through the
same walk: existing paths only, so nothing is created on the host, and a
symbolic link refuses the launch. A directory there that cannot be
searched refuses the launch too when the user owns it (the tool could have
made it so), and is skipped otherwise (`lost+found`, another user's
directory, which the tool cannot write either). The root's own `.git`,
`.envrc` and `.direnv` (a directory named like a first component) are
paths of the list, not directories below the root, and are not looked
into. The launcher knows no names: it is the same list with a prefix.

A root that cannot be listed (`readdir` fails, or an entry in it cannot
be checked with any error but "does not exist") refuses the launch (exit
125) with the root's mode, whoever owns the root. The tool owns the root
and can `chmod 0300` it, and a root that can be searched but not read
still lets host git into `repo/.git`: without the refusal, a later
session would leave every repository below the root writable and say
nothing. A project root the user cannot list is not a setup that
otherwise works with tools, so the refusal costs nothing in practice.

At most 32 directories are covered. The launcher holds an open file
descriptor for every bind until it starts bubblewrap, and each directory
adds up to eight with the default list (the directory, `.git`, and one per
entry that exists). With more than 32, none of them is covered, and the
launcher prints a notice naming them (the first three, then a count),
whatever the root has. A directory whose name is not valid UTF-8 is never
covered and is named in the same notice. A tool can create directories
with `.git` or `.envrc` to push the count over 32; the session that
created them reports them at exit, and every later launch prints the
notice. Starting the tool inside a repository makes it the project.

The cost: one `readdir` of the root and one `lstat` per entry there and
per first component of the list (three by default), at launch and again
for the check at exit (below), so a root with very many entries, such as
a large flat data directory, pays it twice; and up to eight more binds
per covered directory. The covered directories and their `.git` become
mount points, so the tool cannot rename or delete those checkouts
(`EBUSY`), `git config` in them fails, as at the root, and a file cannot
be renamed from one of them into another or into the rest of the project
(`EXDEV`).

#### The check at exit

The launcher waits for the sandbox (§5.13), so it can look at the project
again when the sandbox has exited. `project_read_only` records, for each
`protectHostExecuted` path missing at launch, its first missing component
(`.git` when there is no `.git`, `.git/commondir` when `.git` exists
without it). The launcher also records which `<dir>/<first component>`
exist directly below the root, from the same `readdir` that chose the
directories to protect. After the sandbox has exited, on both ways out (an
exit code, or the signal that killed it), it runs `lstat` on the recorded
paths again, without following links, and reads the root once more. For
each path that exists now, it prints one line on stderr (at most eight,
then a count). A `.git` file (`gitdir: ...`) or a dangling link is
reported like a `.git` directory. A path that cannot be checked (`lstat`
fails with anything but "does not exist", because a directory on the way
was made unsearchable) is reported with the error: a tool could hide a
path it created that way. The same holds for the root: if it cannot be
listed at exit, the first line says so, with the error. A directory on
the way to a recorded path that is no longer a directory (a `.git`
directory without any of the entries, so not a mount point, replaced by a
`gitdir:` file) is reported as replaced. A path at or below a masked `projectReadOnly`
path is not reported: the mask's mount point is created by bubblewrap,
and the tool cannot write below it. Names in these lines, and in the
notice at launch, are shown with control and bidirectional formatting
characters escaped (`\u{1b}`, `\n`) and bytes that are not UTF-8 as
`\xff`, so a name the tool chose cannot hide or forge lines. When stderr
is a terminal, the launcher resets its attributes before the lines.

This is detection, not a boundary. A host program can run the file while
the session is still going (a git-aware prompt in another terminal), a
launcher killed with `SIGKILL` checks nothing, and the line does not say
who created the path: you or another sandbox on the same project may have.

§4.3 lists what this does not cover: files the tool adds elsewhere, such
as a gitlink or a `commondir` in `.git/worktrees`, and repositories
deeper below the root.

### 5.5 Base context, sockets and buses

The base context is empty: no `shared`, `sockets`, `devices`, `features`
or `filesystems`. The CLI options become context layers, then the user's
`permissions` are applied in order, with the same parser and merge as
`apps.<name>.permissions`:

| Option | Layer |
|---|---|
| `network = true` | `--share=network` |
| `allowSshAgent = true` | `--socket=ssh-auth` (existing code: `SSH_AUTH_SOCK=/run/flatpak/ssh-auth`) |
| `portals = true` | session bus through `xdg-dbus-proxy` with Flatpak's default rules only (portal calls, no talk names) |
| `permissions = [ … ]` | as given, for example `--socket=wayland` for a tool that pastes images, or `--device=dri` |

In cli mode the launcher skips these steps unless the context grants them
(C2):

* the session-bus proxy (started only with `portals` or a `sessionBus`
  policy);
* the system-bus proxy (only with a `systemBus` policy);
* the a11y proxy (never);
* the document portal mount (only with `portals`);
* fonts, icon farms and GPU host closures (only with a display socket or
  `devices=dri`).

Without a session bus, `DBUS_SESSION_BUS_ADDRESS` is absent, and
`/.flatpak-info` gets `[Instance] session-bus-proxy` only when a proxy
runs.

#### `binds`

A bind is `{ src; dest ? null; mode ? "ro"; optional ? false; create ?
false; readOnly ? [ ]; }`. In `src`, `~` is your real home; in `dest`, `~`
is the sandbox's home (the private home). `dest` defaults to `src` (with
`~` the private home). A `src` is refused:

* at, under or above a path that `extraBinds` refuses (architecture.md
  §6.11): `/run/dbus` (the raw system bus), `/run/systemd`,
  `/run/flatpak`, `/proc`, `/nix/var` (Nix's state, the daemon socket)
  and `/tmp/.X11-unix` (the raw X11 sockets), so also `/tmp` and `/`;
* in the runtime directory, the runtime directory itself or a directory
  above it (`/run`, `/run/user`), which would show every host socket there
  and flatnix's own state, and `/nix`;
* at or above `$HOME`, or in `~/.var` (the data of the sandboxes). If
  `$HOME` is not your home directory in the user database, the same holds for
  that one;
* in `~/.local/share/flatnix/overrides`. A bind of a parent of it (such
  as `~/.local/share`) is allowed, but the directory is masked at the
  bind's destination, and for a read-write bind the directories between
  are pinned so that the tool cannot rename them (roadmap-v2.md §5).
  Flatpak's user directory `~/.local/share/flatpak` is masked the same way.
  To give a tool that directory, bind it by its own path, after the bind of a
  parent. A later bind covers an earlier one.
* Read-write, when one of these two directories or a directory above it is a
  symbolic link in the bind. A link cannot be masked. Use a bind mount instead.
  The other end of a bind mount, such as a path in `/persist`, is not masked
  ([security-tradeoffs.md 6.11](security-tradeoffs/06-host-exposure.md#611-flatpaks-directory-is-hidden-below-broader-grants)).

These rules apply in any spelling (`/var/run/dbus`, `//tmp/.X11-unix`).
The module type and the builder check the path as written; they refuse
`~/`, `~/.var/…` and `/`, but cannot know where `$HOME` is, so `/home` or
an absolute spelling of your home passes them. The launcher checks every
rule again on the resolved path, with the real `$HOME`, before it creates
a missing source (`create`). A read-only bind whose symlinks lead into the store
(a NixOS `environment.etc` directory) gets those store paths with their
closures, as for `extraBinds`.

Examples: `{ src = "~/.ssh/known_hosts"; }` for `git push` over SSH;
`{ src = "~/.gitconfig"; optional = true; }` for your git identity. A
bound configuration file is readable by the tool, including any token in
it (an `http.extraHeader`, a credential helper's arguments). Commit
signing needs the agent socket (`allowSshAgent`, or `permissions = [
"--socket=gpg-agent" ]`).

#### Read-only paths in a read-write bind (`readOnly`)

A user may bind a tool's state directory from the real home read-write,
to share it with the same tool run outside the sandbox. Programs on the
host may later run or load some files in it: hooks, plugins, a settings
file that defines commands. `readOnly` lists paths relative to `src` that
stay read-only:

```nix
binds = [ {
  src = "~/.config/some-tool";
  mode = "rw";
  readOnly = [ "hooks" "plugins" "settings.json" ];
} ];
```

The launcher applies the walk of `projectReadOnly` (§5.4) below the bind's
source, with the mounts at the bind's destination:

* the path, or the first component on the way that is not a directory, is
  bound read-only;
* a missing one is masked by an empty read-only directory, so the tool
  cannot create it;
* the directories above it are mount points that cannot be renamed;
* a symbolic link on the way refuses the launch (exit 125).

The source is opened once (`O_PATH`, checked to be the directory that was
resolved) and bound by fd, and every read-only path is opened below that
fd without following a link. So the bind and its protection are the same
directory even if another running sandbox swaps a component. As in the
project, the mask of a missing path stays on the host as an empty
directory in `src` (§9.4). If a host program expects a file there, create
the file before the first launch. `readOnly` needs `mode = "rw"` and a
directory as `src`; the builder and the launcher refuse anything else.
There is no default list: flatnix does not know where any tool keeps
what.

The protection mounts exist only below the bind's destination. When the
same host directory is also writable through another mount, the launcher
refuses to start (exit 125) rather than leave the path writable there.
That is the case for a `readOnly` path (at its host path below the
source's realpath) that is:

* at, above or below the project root, which is bound read-write at its
  real path (a tool started in `src` or in a directory above it);
* below another read-write bind's source (a later bind of a parent
  directory would also cover this bind's destination);
* below a read-write `extraBinds` source or a read-write filesystem grant.

Start the tool elsewhere, or drop the overlapping grant.

#### The project in a read-write bind or grant

A read-write bind can show the project a second time. That happens when
`src` holds the project (`~/src` for a tool started in `~/src/proj`), is the
project or is a directory in it. A read-write `--filesystem` grant can do
the same, and a grant of `xdg-config/<x>` also shows its directory in the
private home. The launcher repeats the project's read-only paths (§5.4) in
each of these places. The directories from the bind or grant down to the
project become mount points too, so the tool cannot rename them.

* Other repositories in such a directory are not protected. Name their paths
  in the bind's `readOnly`, or bind only what the tool needs.
* A bind whose `src` is itself a protected path, or lies in one, is writable
  as you set it.
* A read-write `host` or `host-root` grant shows the whole file system again
  below `/run/host/root`, and the project's paths are writable there. A tool
  with that grant can also write your shell's start-up files.
* Each bind or grant that shows the project adds mounts for all its
  repositories. bubblewrap takes at most 9000 arguments, which is enough for
  about 30 repositories in ten binds. With more it stops with an error.

#### `/etc`

A CLI sandbox gets the `/etc` that flatnix synthesises for every sandbox
(`passwd`, `group`, `nsswitch.conf`, `machine-id`, the time zone, the CA
bundle, the resolver files; architecture.md §6.3 B), plus
`/etc/hostname`, written from `uname()`'s node name. The UTS namespace is
not unshared (as in Flatpak), so `uname -n` and `hostname` show the host
name anyway, and tools that read the file (shell prompts, logs) see the
same name. GUI sandboxes do not get the file, as in Flatpak. `/etc` stays
a reserved destination for `binds`; the Nix configuration comes with
`allowNixDaemon` (§5.9).

### 5.6 Environment

The environment is built as for GUI apps (architecture.md §6.6:
allowlist, then defaults, then context `[Environment]`, then flatnix
variables), with these rules for cli mode:

* `HOME`, `XDG_*_HOME`: the private home (§5.2). `SHELL`: the profile's
  shell (§5.11). `PATH`: §5.8.
* **Terminal allowlist**, in addition to the host allowlist: `COLUMNS`,
  `LINES`, `TERM_PROGRAM`, `TERM_PROGRAM_VERSION`, `COLORFGBG`,
  `NO_COLOR`, `FORCE_COLOR`, `CLICOLOR`, `CLICOLOR_FORCE`. Many terminals
  and programs share these conventions, and TUIs read them to choose
  colours and key handling. Variables of one terminal or library are not
  passed; add them with `envPassthrough`.
* **Terminal database.** On NixOS, `TERMINFO_DIRS` and `TERMINFO` point
  into profiles (`/run/current-system/sw/share/terminfo`) that the sandbox
  does not have, so a TUI under a less common `$TERM` would fail with
  "unknown terminal". The launcher walks those directories like an icon
  farm (architecture.md §6.4): only `<package>/share/terminfo` of each
  link target is bound read-only, and `TERMINFO_DIRS` is rewritten to
  them. A `TERMINFO` directory is bound read-only at its path only when it
  is in the store. Elsewhere it is dropped, because it could be a
  directory the tool writes.
* `envPassthrough` (names) and `env` (fixed values, `null` unsets), as for
  apps. The tool can see a passed-through secret. The secret is also in
  the instance's `run-environ` on the host (mode 0400, as in Flatpak).

### 5.7 Network

`network = false` (default) is `--unshare-net`: loopback only. Neither
login nor the vendor's API works then. It is for offline tools and for
`flatnix-shell`.

`network = true` is Flatpak's `--share=network`: the host network
namespace, with DNS from the session helper's monitor or the host
`resolv.conf` (architecture.md §6.3 B). §4.2 lists what that exposes.

`networkMode` (with `network = true`; default `null`, the host's
namespace) gives the sandbox a private network namespace instead,
connected through `pasta`, exactly as `apps.<name>.network` does for
apps ([security-tradeoffs 6.5](security-tradeoffs/06-host-exposure.md#65-network-control-a-private-namespace-through-pasta)):

* `"no-loopback"`: the internet and the LAN, but not the host's
  loopback (`127.0.0.1`, `::1`: local databases, development servers,
  admin interfaces, debugging ports) nor its abstract Unix sockets, and
  no port of the tool is reachable from outside;
* `"no-lan"`: as `"no-loopback"`, and no private, link-local,
  shared-address or multicast destination, nor any network the host's
  interfaces are on when the tool starts (a public IPv4 subnet, the
  global IPv6 `/64` of the home network). A network the host joins later
  (a VPN) is not covered until the next launch.

```nix
security.flatnix.cli.agent = { package = pkgs.my-agent; network = true; networkMode = "no-lan"; };
```

What breaks: logins through a browser callback on `127.0.0.1` (§3.1:
use a device code, or keep the default for the login), and
anything the tool should reach on the host or the LAN (a local model
server, a local registry). Spawn sub-sandboxes of the tool get no
network. `networkMode` without `network = true` is an evaluation error.
For a coding agent that needs only its vendor's API and package
registries, `"no-lan"` is recommended.

### 5.8 Tools on `PATH`

`PATH` inside is, in order: the package's `bin` directories (the original
programs, so a program can call its siblings), then each `extraPackages`
entry's `bin`, the shell, `coreutils`, `bash`. Everything on it is in the
closure, as for GUI apps.

* `extraPackages` (build time) is how a tool gets `git`, `rg` or a
  compiler: you choose them.
* `inheritPath = true` (default `false`) also keeps the caller's `PATH`
  entries that resolve into `/nix/store` (a `nix develop` or `nix shell`
  environment, never a profile such as `/run/current-system/sw`) and binds
  their closures read-only, through the host-closure machinery and its
  cache (architecture.md §6.4). The devshell's other variables pass only
  through `envPassthrough`. With `nixStore = "all"` no closure computation
  is needed.
* `nixStore = "all"` binds `/nix/store` read-only as a whole (the I5
  change), so any store path the user names is reachable. It costs one
  mount instead of thousands, and lists everything in the store.

### 5.9 Nix daemon (`allowNixDaemon`)

Off by default. When on:

* `nixStore` is forced to `"all"`: anything the daemon builds lands in
  `/nix/store` and must be visible.
* A daemon socket is bound read-only at
  `/nix/var/nix/daemon-socket/socket` (a socket on a read-only mount still
  accepts `connect`, as Wayland and PulseAudio sockets do in Flatpak):
  by default that of an untrusted proxy (below), with
  `nixDaemonTrust = "inherit"` the host daemon's own.
  `NIX_REMOTE=daemon` is set, the host's Nix configuration is bound
  (below), and the module adds `config.nix.package` to `extraPackages`.
* `nix develop`, `nix build` and `nix-shell` then work from inside, and
  the devshell's `shellHook` runs inside the sandbox.

#### Trust (`nixDaemonTrust`)

The daemon gives a trusted client (a user in `trusted-users`) what root
has: it accepts the client's restricted settings (`sandbox`,
`substituters`, `builders` and others), imports paths without a trusted
signature, and builds input-addressed derivations sent directly. A tool
that connects with that trust is equivalent to root. Many users are
trusted (for remote deployment or extra caches), so the default makes the
tool an untrusted client whoever runs it:

* `"untrusted"` (default): at each launch the launcher starts
  `nix daemon --force-untrusted` from the entry's Nix package (Nix's
  experimental feature `daemon-trust-override`), listening on a socket in
  the instance's private directory (`$XDG_RUNTIME_DIR/.flatpak/<instance>-private/nix-daemon`).
  The sandbox gets that socket. Nix applies every trusted-only check in
  the proxy and then forwards the connection to the host's daemon, so a
  restricted setting is ignored with a warning, an unsigned import is
  refused, and `nix store info --json` inside reports `"trusted": false`.
  Normal use works as before: evaluating, building from derivation files,
  substituting from the daemon's own substituters, adding files to the
  store, `nix path-info`. What stops working is what needs a trusted
  client. Most often that is a flake whose `nixConfig` sets
  `extra-substituters` and `extra-trusted-public-keys` (a Cachix cache):
  the daemon ignores them, and Nix builds from source what it would have
  downloaded. Add such caches to the host's `nix.settings.substituters`
  (or `trusted-substituters`) and `trusted-public-keys`.
* `"inherit"`: the host daemon's socket itself, with your own trust.

The proxy runs in a bubblewrap sandbox of its own: every namespace
unshared (and no further user namespace inside), the store and the host
daemon's socket directory read-only, its socket directory, a private
`/tmp` and a clean environment. Its Nix
configuration is the host's only: the files of `/etc/nix` that the tool's
sandbox gets (below), never yours (`NIX_USER_CONF_FILES` is empty, and
`NIX_CONFIG` is not set). The proxy forwards its own settings to the
daemon as a trusted client, so a user setting such as `sandbox = false`
must not reach it. The host's settings are the daemon's own, and they
decide which of the tool's substituters the proxy accepts, as the daemon
would for an untrusted client. This assumes that the daemon runs with
`/etc/nix` as its configuration, as on NixOS. A daemon started with
another configuration (`NIX_CONF_DIR` or `NIX_CONFIG` in its service
environment), or one not restarted after `/etc/nix` changed, gets the
values of `/etc/nix` from the proxy for the tool's connections. It is in a
process group of its own, so a signal to your terminal's group does not
end it under the tool. The launcher kills it when the sandbox exits, and
it dies with the launcher (`--die-with-parent` and the parent-death
signal), together with the per-connection workers in its pid namespace.

The wrapper build checks the entry's Nix: it runs the handshake against
`nix daemon --stdio --force-untrusted` on a dummy store and expects the
answer "not trusted". A Nix that refuses the command or answers otherwise
(an older version, an implementation without the feature) gets the
host's socket directly, and the build log says so. A check that gets no
answer within 120 seconds, whose Nix dies of a signal, or whose Nix
cannot run on the build machine (a cross build) says nothing about the
feature, so the build fails instead: build again, or build with a Nix
that runs on the build machine. The error does not suggest
`nixDaemonTrust = "inherit"`, which is root-equivalent for a trusted user
(see "Trust" above). Without a
Nix package (`lib.wrapCli` without `nixPackage`) there is nothing to
check; the sandbox gets the host's socket and the build log says so. At launch, the launcher waits for the proxy's
socket and does the same handshake there. If the proxy does not start
within 20 seconds, or answers anything other than "not trusted", the
launch stops with an error that says what to check: that the host's
`nix-daemon` runs, that bubblewrap can create the proxy's namespaces,
and `FLATNIX_DEBUG=1` for the proxy's command line and errors. It does
not suggest `nixDaemonTrust = "inherit"`: for a user in `trusted-users`
that is root-equivalent, a choice to make with the warning under "Trust"
above, not to fix a failed launch. It never falls back to the host's
socket. On a host where bubblewrap cannot
set up the proxy's user and network namespaces (bubblewrap reports
`setting up uid map` or `loopback: Failed RTM_NEWADDR`), every launch
stops this way; such a host usually cannot run the tool's sandbox
either. `FLATNIX_DEBUG=1` shows the proxy's command line and its errors.

When the sandbox gets the host's socket directly (`"inherit"`, a Nix
without the feature, or `lib.wrapCli` without `nixPackage`), the launcher
asks the daemon whether you are trusted before the sandbox starts: the
protocol's handshake (magic, protocol version, client version 1.37, no
CPU affinity, no reserved space, then the daemon's version string and its
trust word). If the daemon says "trusted", each launch prints:

```
allowNixDaemon: you are a trusted Nix user; this tool has root-equivalent access through the daemon
```

A daemon that does not answer only gets a `FLATNIX_DEBUG` line. The
launcher reads the daemon's answer to the end of the handshake before it
hangs up, so the check leaves no error in the daemon's log.

What the proxy does not change: with `nix.settings.sandbox = "relaxed"`
the daemon honours `__noChroot` for untrusted clients too, and
fixed-output builds still reach the host's loopback (below). The
trade-off is in
[security-tradeoffs.md 8.2](security-tradeoffs/08-cli-sandboxes.md#82-allownixdaemon).

#### The host's Nix configuration

Each entry directly in `/etc/nix` whose resolved target is a regular file
every user can read is bound read-only at `/etc/nix/<name>`, from that
target. So `nix` inside reads the same `nix.conf` as on the host, with its
`experimental-features` and substituters. The files are bound one by one
because on NixOS `/etc/nix/nix.conf`, `registry.json` and `machines` are
links into `/etc/static`, which the sandbox does not have (and which stays
a reserved destination for `binds`): binding the directory would leave
them dangling.

On NixOS the generated files are in the store, which the sandbox sees as
a whole anyway, so they disclose nothing new. Anything written directly in
a world-readable `nix.conf` is visible inside, such as `access-tokens`,
which a non-NixOS host may keep in a plain 0644 `/etc/nix/nix.conf`. Keep
secrets in a file only some users can read and pull it in with
`!include`.

Left out: files only some users can read, which is how credentials are
kept (a `netrc` of mode 0600 or 0640, a signing key, a secret managed
outside the store), directories, and files outside `/etc/nix` that
`nix.conf` includes. On the host the client only reads such a file when
your user may; the daemon (root) reads its own `netrc-file` for
substitution either way. A file left out is absent inside, so pull it in
with `!include` (skipped when missing), not `include`: a plain `include`
of a missing file makes `nix` fail inside the sandbox. With
`FLATNIX_DEBUG` the launcher reports what it left out.

To give the tool a credentials file, bind it to a path of the private home
and name it there (the tool can then read it, like any bound file):

```nix
binds = [ { src = "/run/secrets/nix-netrc"; dest = "~/.config/nix/netrc"; } ];
env.NIX_CONFIG = "netrc-file = <private home>/.config/nix/netrc";
```

The private home's `~/.config/nix/nix.conf` is the tool's own user
configuration, as on the host.

#### Reach of daemon builds

The daemon builds outside the tool's sandbox, so `network = false` and
Landlock scoping (§5.12) do not apply to its builds. Nix gives
fixed-output derivations (those with `outputHash`) no private network
namespace, even with `sandbox = true`, so that they can fetch. Their
builder's output streams back to the client as the build log. A tool can
therefore build one whose builder connects to `127.0.0.1:<port>` or a host
abstract socket, sends requests and prints the answers, and read them,
repeatedly.

- **Who is affected:** hosts that run unauthenticated services on loopback
  (databases, dev servers, a Docker TCP API, Jupyter, Syncthing's GUI
  port).
- **Recommended:** do not combine `allowNixDaemon` with such services, or
  run the tool as a separate user.

With `nix.settings.sandbox = false` every build, and with `"relaxed"` any
build marked `__noChroot`, runs without Nix's sandbox as a build user in
the host's mount and network namespaces. It can read world-readable host
files and use world-accessible sockets (for example
`/tmp/.X11-unix/X0` where local X clients are allowed). The NixOS module
warns unless the setting is `true`.

#### Module warnings

* Always: one line naming the entry and the risk (§4.4).
* With `network = false`: that the daemon still fetches and reaches the
  host's loopback.
* On NixOS, when the Nix sandbox setting is not `true`: that builds may
  run unsandboxed.
* On NixOS, for entries with `nixDaemonTrust = "inherit"`, when the
  trusted users have an entry other than `root`: that a trusted user with
  this grant is root-equivalent. The module cannot know which user will
  run the tool, so it names the users.
* On NixOS, when `nix.extraOptions` has `include` or `!include` lines:
  that the files they name are not inspected. A sandbox setting there
  applies to every entry. A `trusted-users` line there matters only for
  entries that reach the host's socket directly, which the launcher's
  handshake covers at each launch.

The NixOS module reads the trusted users from
`nix.settings.trusted-users`, `nix.settings.extra-trusted-users` and the
`trusted-users` and `extra-trusted-users` lines of `nix.extraOptions`
(written after `nix.settings`, so a `trusted-users` line there replaces
the list). The sandbox setting is the last `sandbox` line of
`nix.extraOptions` (or of its other names, `build-use-sandbox` and
`build-use-chroot`), else `nix.settings.sandbox`. Home Manager cannot see
the daemon's settings and prints no trusted-user warning: the launcher's
handshake reports the real state at each launch.

### 5.10 Nested sandboxes (`allowUserNamespaces`)

Off by default. When on:

* the bwrap argv keeps `--unshare-user` but drops `--disable-userns`;
* the seccomp file gets the flatnix-only flag `userns`, appended to the
  existing order (`devel, multiarch, bluetooth, canbus, userns`). The
  generator's `--userns` option leaves out exactly the rules for
  `unshare`, `mount`, `umount`, `umount2`, `pivot_root`, `chroot` and
  `clone(CLONE_NEWUSER)`. Every other rule stays: `setns`, `clone3`
  (`ENOSYS`; glibc falls back to `clone`), the new mount API, `TIOCSTI`,
  `TIOCLINUX` and the socket families. The variant also refuses
  netfilter configuration in the tool's own network namespace: netlink
  protocol `NETLINK_NETFILTER` and the x_tables replace and add-counters
  socket options (not with `multiarch`;
  [security trade-offs](security-tradeoffs.md) 8.3), and io_uring
  (`ENOSYS`, also with `multiarch`), whose requests seccomp does not see.
  A nested bubblewrap starts with these rules (§3.3), also with
  `--unshare-net`. The 16 Flatpak variants stay byte-identical to Flatpak's; the 16
  `userns` variants are documented as flatnix-only;
* the report marks the entry `CHECK: user namespaces`.

GUI apps have the same switch as `apps.<name>.allowUserNamespaces`
(profile `options.userNamespaces`), for apps such as Gecko-based browsers
that build their own namespace sandbox. They get the narrower flatnix-only
`nsnomount` variants instead, which keep the mount syscalls blocked
([Firefox-based browsers](apps.md#firefox-based-browsers)). For GUI apps
the Chromium and Electron handling below does not change:
`chromiumSandbox` keeps deciding, and zypak together with the option is a
build error (zypak's sub-sandboxes would join the app's user namespace).

The wrapper builder's existing generic Chromium and Electron detection
(the engine signatures of [spawn.md](spawn.md) §6.5, architecture.md
§8.3) runs on the programs of CLI sandboxes too. With
`allowUserNamespaces` the builder does not add
`ELECTRON_DISABLE_SANDBOX=1` or `--no-sandbox`: Chromium's namespace
sandbox can then start. That is the generic consequence of the
capability, not tool knowledge.

By default, then, a tool that runs the commands it starts through its own
bubblewrap sandbox cannot run them. Its bwrap fails with "No permissions
to create a new namespace" (seen with a real agent CLI in a test VM). The
documentation recommends, in this order:

1. If the tool's own sandbox can be turned off in the tool's
   configuration, turn it off and rely on flatnix.
2. If not, set `allowUserNamespaces`, with the trade-off in §4.4.
3. Or prefer tools whose inner sandbox uses Landlock and seccomp: those
   nest without it.

### 5.11 `flatnix-shell`

```text
flatnix-shell [-s|--sandbox NAME] [DIR] [-- CMD [ARG...]]
flatnix-shell --help | --version
```

* Starts `CMD` (default: the entry's `shell` option, default
  `pkgs.bashInteractive`) in the sandbox of entry `NAME`: same profile,
  private home and grants as that entry's programs. `NAME` may be omitted
  when exactly one entry exists, or when
  `security.flatnix.cliShell.default` names one.
* `DIR` becomes the project root (`--project DIR`, C1 applies). Without
  it the entry's `projectDir` rule applies to the working directory.
* `CMD` is resolved against the sandbox `PATH` and must be in the closure
  (the acceptance rule of profile-schema.md §2). A host path such as
  `$SHELL=/run/current-system/sw/bin/zsh` is not used; set the entry's
  `shell = pkgs.zsh` instead. Your rc files are not in the private home.
  Add them with `binds` if you want them; read-only is advisable, or the
  tool could make your shell start-up run its code.
* An entry may have `package = null`. It then has no wrapped programs and
  is only a dev sandbox, for example `security.flatnix.cli.dev = {
  allowNixDaemon = true; network = true; };` for `flatnix-shell -s dev
  ~/src/x -- nix develop`.
* Inside a tool's own `flatnix-shell`, the tool's programs are on `PATH`
  unwrapped (they are already in their sandbox). A wrapped flatnix program
  run inside any sandbox is refused, because `/.flatpak-info` exists.

`flatnix-shell` is a generated script (one per NixOS or Home Manager
configuration) with a `case` from entry names to profile paths. It holds no
host state and needs no index file. A bad command line exits 125 and names
the bad argument; bash and zsh complete its options and entry names.

### 5.12 Landlock (optional, not a dependency)

cli profiles take `cli.<name>.landlock`, or the global
`security.flatnix.landlock` ([wayland-only.md](wayland-only.md) §3) when
it is `null` (the default). With `auto` (the global default), on kernels
that offer it (Linux 6.12 and later, Landlock ABI 6), the launcher applies
`LANDLOCK_SCOPE_ABSTRACT_UNIX_SOCKET` (the host's abstract sockets, §4.2,
become unreachable even with `network`) and `LANDLOCK_SCOPE_SIGNAL`.
`require` refuses to start without it (exit 126); `off` never uses it.
Processes the tool starts, a nested bubblewrap included, stay in the same
domain. Filesystem rules that mirror the bind set, as further defence in
depth, are not implemented. Nothing else in this design needs Landlock.

Without the abstract-socket scope (an older kernel, Landlock left out of
`lsm=`, a setuid `bwrap`), an entry with `network` shares every abstract
socket of the host, the X server's `@/tmp/.X11-unix/X<n>` among them,
although a cli entry has no X11 grant. An X server that accepts local
clients without a cookie (wlroots' Xwayland, `xhost +SI:localuser:<you>`)
then gives the tool full X11 access to your desktop: it can read other
windows and inject input. The launcher warns at each launch while
`DISPLAY` names a local display and the entry is not granted X11:
`the sandbox shares the host network and Landlock is not used (<why>):
host abstract sockets, including the X server's, are reachable`. It does
not warn when `landlock` is `"off"`, set on the entry or, with the
entry's `null`, globally; the
report marks an entry with `network` and `off` with a `CHECK` instead.
Without a local `DISPLAY` the launcher says nothing, but the entry still
shares the host's other abstract sockets.

For a networked tool, such as a coding agent, on a host whose kernel has
Landlock, set `cli.<name>.landlock = "require"`: the tool then never runs
without the scope, also not on an older or rescue kernel. A tool that
needs an abstract socket of the host gets `cli.<name>.landlock = "off"`,
which leaves every GUI app and other entry as it is
([security-tradeoffs.md](security-tradeoffs.md) §1.2).

Host theming (`security.flatnix.hostTheming`) is off in every cli
profile: it shows parts of the host's home (GTK and Qt configuration,
theme directories), and a CLI sandbox shows nothing of the home beyond
what the entry grants. The launcher also ignores `hostTheming` for a cli
profile, so a hand-written profile cannot turn it on.

### 5.13 Processes and the terminal

This works as in architecture.md §6.12. The sandbox runs in its own
process group and gets the terminal's foreground when the launcher had it.
Signals are forwarded, and ^Z stops the launcher too. The exit status is
the tool's (128+N for a signal). Child processes the tool starts, such as
language servers and dev servers, live in the sandbox's pid namespace and
end with the tool.

When the tool has exited, the launcher looks at what still runs:

- A process that still works may go on for up to five seconds, for example
  git when it cleans up the repository after a commit. After one second the
  launcher says what it waits for.
- A process that only waits is asked to exit (SIGTERM) after 0.3 seconds, and
  the launcher names it. A process works if it used CPU time or waited for a
  disk since the last look. An upload that waits for the network counts as
  waiting and is cut off.
- What still runs two seconds after that is killed. ^C does it at once.

To keep a server running, start it in a `flatnix-shell` of its own.

Known limitation: bwrap's `--dev` gives a new `devpts`, so `ttyname()` of
the inherited terminal fails inside (`tty` prints "not a tty"). `isatty`,
raw mode and window-size ioctls work. Flatpak has the same limitation.

---------------------------------------------------------------------------
## 6. Interfaces

### 6.1 Module options

`security.flatnix.cli.<name>` exists in the NixOS and the Home Manager
module, declared in `modules/common-options.nix`. It is independent of
`security.flatnix.enable`, which only governs GUI wrapping.

| Option | Type | Default | Meaning |
|---|---|---|---|
| `enable` | bool | `true` | build this entry |
| `package` | nullOr package | `null` | the tool; `null` = shell-only sandbox (§5.11) |
| `programs` | nullOr (listOf str) | `null` | names in `bin/` to wrap; `null` = every executable. Unlisted programs are not installed (never exposed unsandboxed) |
| `extraPackages` | listOf package | `[ ]` | on the sandbox `PATH` and in the closure |
| `shell` | package | `pkgs.bashInteractive` | `$SHELL` inside and `flatnix-shell`'s default command (`meta.mainProgram`, else `bin/<pname>`) |
| `projectDir` | `"cwd"` or an absolute path (string) | `"cwd"` | §5.3 |
| `projectRootMarkers` | listOf str (file names) | `[ ]` | names that mark a project root (§5.3) |
| `protectHostExecuted` | listOf str | `.git/config` `.git/config.worktree` `.git/hooks` `.envrc` `.direnv` | paths relative to the project root that host programs run by themselves, read-only when they exist (§5.4); the one built-in list (§2); `[ ]` turns it off |
| `projectReadOnly` | listOf str | `[ ]` | further project-relative paths made read-only, masked when missing (§5.4) |
| `homePerProject` | bool | `false` | §5.2 |
| `network` | bool | `false` | §5.7 |
| `networkMode` | null or enum `"host"` `"no-loopback"` `"no-lan"` | `null` | §5.7: a private network namespace through `pasta`; needs `network` |
| `portals` | bool | `false` | session-bus proxy with portal access only (§5.5) |
| `binds` | listOf (submodule `{ src; dest ? null; mode ? "ro" (enum ro rw); optional ? false; create ? false; readOnly ? [ ]; }`) | `[ ]` | §5.5; `readOnly`: paths relative to `src` kept read-only in a `rw` bind |
| `env` | attrsOf (nullOr str) | `{ }` | fixed variables (`null` unsets) |
| `envPassthrough` | listOf str | `[ ]` | host variable names copied in |
| `inheritPath` | bool | `false` | §5.8 |
| `nixStore` | enum `"closure"` `"all"` | `"closure"` | §5.8 |
| `allowNixDaemon` | bool | `false` | §5.9, with warnings |
| `nixDaemonTrust` | enum `"untrusted"` `"inherit"` | `"untrusted"` | §5.9: through an untrusted proxy, or with your own trust |
| `allowSshAgent` | bool | `false` | `--socket=ssh-auth` |
| `allowUserNamespaces` | bool | `false` | §5.10 |
| `ioUring` | nullOr (enum `"allow"` `"deny"`) | `null` | io_uring in the sandbox; `null` uses `security.flatnix.hardening.ioUring` ([security-tradeoffs.md 1.5](security-tradeoffs/01-kernel-surface.md#15-io_uring-hardeningiouring)); the library takes it as `options.ioUring` |
| `permissions` | listOf (Flatpak finish-arg string) | `[ ]` | applied last (interfaces.md §5.3) |
| `landlock` | nullOr enum `"auto"` `"require"` `"off"` | `null` | §5.12; `null` = `security.flatnix.landlock` |

Also `security.flatnix.cliShell.default` (nullOr str, default `null`):
the entry `flatnix-shell` uses without `-s`.

Library: `wrapCli { package ? null; name; programs ? null; ... }` in
`lib/default.nix`, with the same arguments as the module entry.

#### Outputs

NixOS adds the wrapper derivations and `flatnix-shell` to
`environment.systemPackages`; Home Manager adds them to `home.packages`.
The wrappers have `lib.hiPrio`, so they shadow an unwrapped copy of the
same package elsewhere in the same profile. The GUI hook leaves them
alone: the module passes their store paths to it (the `flatnixWrapped`
attribute alone would not count, security-tradeoffs.md 5.6). `exclude`, the built-in excludes
and `apps.*` do not apply to CLI sandboxes.

Priority only decides inside one profile. On NixOS the per-user profiles
(`/etc/profiles/per-user/$USER`, filled by `users.users.<u>.packages` and
Home Manager's `useUserPackages`), `~/.nix-profile` and
`~/.local/state/nix/profile` come before `/run/current-system/sw` on
`PATH`. So an unwrapped copy of the tool there, or in `~/.local/bin`, runs
instead of the sandbox wrapper, without a warning: flatnix cannot see
every place a user installs programs.

- **Who is affected:** a user who installs the tool both as a NixOS
  `security.flatnix.cli` entry and in a per-user profile (for example a
  Home Manager module that enables the same tool).
- **Recommended:** install it only through the `security.flatnix.cli`
  entry, or declare the entry in that user's Home Manager configuration.

#### Report

The report has a section `cli sandboxes (security.flatnix.cli)` in
`system.build.flatnixReport` (NixOS) and in `home.flatnixReport` (Home
Manager, the configuration's own entries), in `report.txt` and
`report.json`. It lists every entry with its grants:

* `CHECK: nix-daemon (untrusted client if Nix supports it)` for
  `allowNixDaemon`, and `CHECK: nix-daemon with your own Nix trust` with
  `nixDaemonTrust = "inherit"`. The report is made from the
  configuration, before the wrapper's build checks the entry's Nix: if
  that Nix cannot run the proxy, the build log says so and the entry gets
  the host's socket (§5.9);
* `CHECK: user namespaces` for `allowUserNamespaces`;
* `CHECK: whole /nix/store` for `nixStore = "all"` or `allowNixDaemon`;
* `CHECK: host-executed paths writable: …` for default
  `protectHostExecuted` paths the entry does not protect (neither in
  `protectHostExecuted` nor in `projectReadOnly`);
* each bind with its mode and its `readOnly` paths.

At build time, `flatnix-mkprofile cli-report` adds the `CHECK` lines for
the grants the profile gets, from the options and `permissions` merged:

* `CHECK: ssh-agent` for the SSH agent socket, from `allowSshAgent` or
  `--socket=ssh-auth`;
* `CHECK: landlock = off with the network` for the network, from
  `network` or `--share=network`, with `landlock = "off"` (§5.12).

It then adds the `CHECK` lines of the generic classifiers that the GUI
report uses (`lib/mkprofile/flatnix_mkprofile/context.py`):

* `CHECK: host-escape grant: …` for grants in `permissions` and binds
  that run code outside the sandbox: the session-bus names, sockets and
  paths that the GUI builder never takes from Flathub
  ([security-tradeoffs.md](security-tradeoffs.md) §4.3), such as
  `--talk-name=org.freedesktop.Flatpak`, `--socket=session-bus`, a
  container engine socket or a writable `~/.config/autostart`;
* `CHECK: runtime-directory grant: …` for grants in `permissions` in
  `$XDG_RUNTIME_DIR`, read-only ones too: a socket there can be connected
  to through a read-only bind (binds there are refused, §5.5);
* `CHECK: writable home path: …` for read-write binds into a home
  directory (`~/`, `/home`, `/root`, with or without `readOnly`) and
  writable home grants in `permissions`, in the `~/` and XDG spellings
  and as absolute paths (`/home/<user>/…`, `/root/…`, `/home`): a host
  program that later runs or loads files from there runs code the tool
  wrote (§4.3). An absolute path in a home directory that is a
  host-escape path in its `~/` spelling (`/home/<user>/.config/autostart`)
  gets the host-escape `CHECK` instead. A home directory elsewhere
  (`users.users.<name>.home = "/srv/me"`) is not recognised in its
  absolute spelling; write such binds as `~/…`;
* `CHECK: user namespaces with …` for `allowUserNamespaces` together with
  a socket of a service that may identify its clients by `/.flatpak-info`
  (PulseAudio, PipeWire, Wayland without the security context): with
  `chroot` the tool can hide or forge that file
  ([apps.md](apps.md#firefox-based-browsers)).

`system.build.flatnixCliReport` (NixOS only) is the same list as a text
file.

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
  "nixDaemonTrust": "untrusted",              // with nixDaemon only: untrusted | inherit
  "nixDaemonProxy": "/nix/store/…-nix-…/bin/nix",  // when the build check passed
  "userNamespaces": false,
  "inheritPath": false,
  "shell": "/nix/store/…-bash-interactive-…/bin/bash",
  "binds": [ { "src": "~/.ssh/known_hosts", "dest": "~/.ssh/known_hosts", "mode": "ro", "optional": true, "create": false },
             { "src": "~/.config/some-tool", "mode": "rw", "optional": false, "create": false,
               "readOnly": [ "hooks", "settings.json" ] } ]   // readOnly only when set
}
```

A launcher without cli support refuses such a profile (unknown key), so
it fails closed. `match.source` is `"cli"`, `match.method` `"cli"`.

### 6.3 Launcher command line

`flatnix-run --profile P [--project DIR] [--] [CMD ...]`. `--project` is
accepted only for cli profiles (else exit 125). There is no new
environment switch (interfaces.md §2.1 stays true). `--print-bwrap-args`
covers cli mode, including the project and read-only binds (fd arguments
are shown as placeholders), with no side effects.

### 6.4 Wrapper builder

`flatnix-mkprofile wrap-cli` is a separate subcommand (§9.1). It does no
classification, no app-ID resolution and no Flathub database or
`lib/data` reads. It writes one group with ID `org.flatnix.cli.<name>` and
`bin/<prog>` scripts for the selected programs. The package's shell
completions, `etc/profile.d` and other host-loaded trees are left out, as
for GUI wrappers (architecture.md §5.4). Desktop files, D-Bus services and
units of the package are not exported. The manifest has `"decision":
"wrapped-cli"`.

---------------------------------------------------------------------------
## 7. Decisions and trade-offs

| Decision | Alternatives considered | Why |
|---|---|---|
| private home as `$HOME` at `~/.var/cli/<name>` | bind per-tool dot-directories of the real home (claudebox, aibox); tmpfs home | the only option without per-tool knowledge; state persists; the real home's dotfiles stay out |
| `$HOME` is the private home path, not the real home path with the private home bound over it | bind the private home at the real `$HOME` | binding at the real path makes bwrap create mount-point stubs (project path, read-only project paths) inside the private home on disk; paths in the tool's state stay valid either way |
| host network namespace for `network` by default | `pasta`/`slirp4netns` in a private network namespace | parity with Flatpak and with login callbacks to `127.0.0.1`; the private namespace is opt-in (`networkMode`, §5.7) |
| empty base context | the GUI strict profile | a CLI tool has no use for Wayland, X11 or the GPU; the strict profile would give it the display |
| keep the Flatpak identity (`/.flatpak-info`, instance directory) | a non-Flatpak "light" mode | invariants I1, I3 and I6 and `flatpak ps` keep working; portals identify the tool when `portals` is set |
| no built-in project format: `projectRootMarkers`, `projectReadOnly` and `binds` set by the user | search for the git root, protect git's configuration and hooks and bind `~/.gitconfig` by default | the rule of §2; built-in protection of git's layout can also be bypassed with files the tool adds (§4.3), so it would promise more than it holds |
| one built-in list, `protectHostExecuted`, as plain paths "read-only if present" | no default and a module warning; a mandatory option; read-only dot-directories at the root; resolving `.git` files, `commondir` and submodule git directories in the launcher | safe by default for the common case (§2). Plain paths keep the launcher free of any file format. Resolving git's indirections does not hold anyway: a gitlink or a planted `commondir` reach the same trigger |
| missing `protectHostExecuted` paths are not masked | an empty read-only directory or file as a placeholder; remove the placeholder on exit | a mount point stays in the project on the host and changes how git and direnv see it; removing it would lift another sandbox's mask (§9.4) |
| missing paths that appear while the tool runs are reported at exit | nothing; a mask (above) | the launcher waits for the sandbox anyway; a few `lstat` calls and one `readdir` tell the user which new repository or `.envrc` to inspect. Detection only (§5.4) |
| `protectHostExecuted` also in up to 32 directories directly below the root | only a notice; a recursive walk | a directory of checkouts is a common place to start a tool; one level costs one `readdir`; deeper walks cost launch time and mounts, and each mount holds a file descriptor until bubblewrap starts |
| `projectReadOnly` fails closed (a link on the way refuses the launch) and binds from fds | warn and skip; bind by path | a protection the user asked for must not silently vanish; a path string can be swapped between check and bind |
| `allowUserNamespaces` as a new seccomp variant | drop seccomp; allow only in `devel` | keeps every other Flatpak rule; explicit and reported |
| `allowNixDaemon` forces the whole store | closure plus a live view of new outputs | new build outputs are unknown before the launch |
| `flatnix-shell` is a generated script | a profile index under `/etc` | no host state, works the same with Home Manager |
| no project-directory switch in the environment | `FLATNIX_PROJECT` | interfaces.md §2.1: no environment variable changes the sandbox |

---------------------------------------------------------------------------
## 8. Tests

All tests are NixOS VM tests or build-time checks; none touches a real
session. The stand-in agent is `tests/vm/agent.py` (stdlib Python),
wrapped under several entry names (one copy of the script per entry, so
the `bin/` names differ). `agent ops JSON` runs a list of operations in
one sandbox and prints the results: read, write, mkdir, exists, listdir,
env, id, http, Unix connect, run a program, the namespace syscalls and
`setupterm`. `exit N`, `signal SIG`, `wait MARK` and `tty` (isatty, window
size, `TIOCSTI`, reads a line) cover the terminal and process handling. A
`python3 -m http.server` on `127.0.0.1` serves the network check. The
tests are in `tests/vm/cli.nix` and described in `tests/vm/README.md`.
`vm-cli` covers §8.1 and §8.2, `vm-cli-grants` §8.3 except `portals`.

### 8.1 `vm-cli` (defaults plus `network = true`)

Setup for alice:

* `~/proj`: a git repository with a commit, `sub/`, a `.env` file,
  `.git/hooks/` with a sample, `.envrc` and `.direnv/profile.rc`;
* `~/proj-wt`, a linked worktree of `~/proj`;
* `~/other-repo/.git`, `~/.ssh/id_test`, `~/secret.txt`, `~/.gitconfig`
  (`user.name = Alice Test`);
* a session bus with `org.flatnix.HostSecret`, the nix-daemon, a running
  `ssh-agent` with a key.

Entries: `agent` (`package = agent; network = true;` plus the git example
of [Describing your projects](#describing-your-projects):
`projectRootMarkers = [ ".git" ]` and a bind of `~/.gitconfig`;
`protectHostExecuted` at its default), `agent-offline` (same package,
defaults) and `agent-open` (`protectHostExecuted = [ ]`).

| Check | Expected |
|---|---|
| run from `~/proj/sub` | project root `~/proj` (marker); the working directory inside is `~/proj/sub`; reads `~/proj/README`; a file written in `~/proj` appears on the host |
| `agent-offline` (defaults) from `~/proj/sub` | the project is `~/proj/sub`; `~/proj/.git` and a git configuration are not visible |
| `~/proj-wt` | the main checkout's git directory is not visible (no `.git` file is followed); `git status` fails |
| `.git/config`, `.git/hooks/pre-commit`, a new hook, `mv .git`, `.envrc`, `mv .envrc`, `.direnv/profile.rc`, a new file in `.direnv` (default `protectHostExecuted`) | `EROFS` (`EBUSY` for the renames); host files unchanged; `git add` and `git commit` work |
| `~/proj-wt` and a submodule checkout `~/proj/mod` as the project | their `.git` file is `EROFS` and cannot be moved; `.git/config` below it fails |
| a linked worktree `~/proj/wt-in` inside the project | `git config` there fails (common configuration read-only), `git commit` there works |
| `~/proj5` without any of the paths | nothing appears in it on the host after a launch; the tool can create `.envrc` (§5.4) |
| a link `~/proj5/.direnv -> /tmp` | exit 125; the message says the link may have been planted and does not suggest dropping the entry |
| `~/ws` (no `.git`) with the repository `~/ws/repo1` and `~/ws/env1/.envrc` | `repo1/.git/config`, a new hook and `env1/.envrc` are `EROFS`, `repo1` cannot be moved, other files in `repo1`, `env1` and `notes` are writable, host files unchanged, no notice; from `~/ws/repo1` its `.git/config` is `EROFS` |
| `~/proj6` without `.git` or `.envrc` | a session that only writes ordinary files prints nothing at exit; one that writes `.envrc` and runs `git init` and `git init sub` gets a line each for `.envrc`, `.git` and `sub/.git`; a new `late/.git` is reported also when `timeout -s TERM` ends the session; the next session finds them protected and reports nothing |
| `agent-open` (`protectHostExecuted = [ ]`) | a new hook, `.envrc` and `git config --local` are written to the host |
| `cd ~/proj/notes` (a link to `~/.ssh`) and `flatnix-shell ~/proj/notes` | exit 125; a link inside the project is accepted |
| `cd /tmp`, `cd /var/tmp`, `flatnix-shell /tmp`, `flatnix-shell /var` | exit 125 (a directory every user can write, or one that holds such a directory); a directory of alice's own below `/tmp` is accepted |
| `~/other-repo`, `~/.ssh`, `~/secret.txt`, `~/.var/app`, other `~/.var/cli/*`, `/etc/nixos` | invisible |
| writes to the real home path, `/etc`, `/nix/store`, `/` | fail or vanish (tmpfs); host unchanged |
| `$HOME` | `/home/alice/.var/cli/agent`; `getpwuid` agrees; a configuration file written by run 1 is read by run 2 |
| `/etc/hostname` | the host's name, equal to `uname -n` inside |
| `system.build.flatnixReport` | a `cli sandboxes` section with one line per entry and its grants (`network`, binds with their `readOnly` paths, `CHECK` lines) in `report.txt` and `report.json` |
| `git config user.name` | `Alice Test`; `git config --global x.y z` fails |
| `http://127.0.0.1:<port>` | reachable for `agent`, unreachable for `agent-offline` (only `lo`) |
| a host abstract Unix socket that the host reaches | `EPERM` for `agent` (Landlock IPC scoping, `landlock = "auto"`, §5.12) while loopback TCP works |
| session bus, system bus, a11y, Wayland, X11, PulseAudio, nix-daemon, ssh-agent, gpg-agent sockets | unreachable; `DBUS_SESSION_BUS_ADDRESS`, `SSH_AUTH_SOCK`, `DISPLAY`, `WAYLAND_DISPLAY`, `NIX_REMOTE` absent |
| environment | keys within the architecture.md §6.6 allowlist plus the terminal allowlist plus `envPassthrough`; a host `FOO_SECRET` is absent; a listed `MY_PASSTHROUGH` is present; `env` values set |
| `/nix/store` | closure only (package, `extraPackages`, shell, sh/env providers) |
| seccomp, NoNewPrivs, capabilities, `unshare(CLONE_NEWUSER)` | as `check_common_sandbox`; `EPERM` |
| run from `~/plain` (no marker above); from a directory whose marker root is `~` (a `.git` planted in alice's home) | the working directory with a notice for the first; exit 125 naming `projectRootMarkers` for the second |
| `flatnix-shell ~/proj -- sh -c 'pwd'` | `~/proj`; `flatnix-shell /` and `flatnix-shell ~` exit 125 |
| the `--print-bwrap-args` output | passes the existing bwrap option parser and `check_bwrap_argv` (I3 to I6), with the cli-specific allowances |

### 8.2 Terminal, signals and exit codes (in `vm-cli`, with `vm-process` helpers)

Under `script` on a pty, `agent tty` sees a terminal, is in the foreground
group, reads `hello`, gets the window size, and `TIOCSTI` fails. The shell
has the terminal back afterwards. `agent exit 42` gives 42; `agent signal
TERM` gives 143. SIGINT to the launcher reaches the agent's handler. ^Z
stops and `SIGCONT` resumes. Nothing of the sandbox outlives the launcher.
`agent leave 5` starts a process in a session of its own that ignores SIGTERM,
and exits. The launcher returns 5 within seconds and names the process.
A TUI under a `$TERM` whose entry exists only in the system profile's
terminfo (a test package installs it there) loads that entry through the
rewritten `TERMINFO_DIRS`.

### 8.3 `vm-cli-grants`

| Entry | Check |
|---|---|
| `allowSshAgent` | `ssh-add -l` lists the VM agent's key; `~/.ssh` is still invisible |
| `allowNixDaemon` (alice is in `trusted-users`) | `nix store info --json` reports `"trusted": false` (the untrusted proxy) and no trusted-user warning is printed; `nix path-info` of a store path works; no proxy process is left after the launch; `nix-store --add` of a file succeeds and the path is visible; building a trivial derivation whose builder is a store path in the VM succeeds; the whole store is listed; the module warning is in the evaluation output (eval check); `/etc/nix/nix.conf` (a link into `/etc/static` on the host) is the host's file and not a link; `nix config show` reports the host's `experimental-features` and substituters; a `/etc/nix/netrc` of mode 0600 and `/etc/static` are not visible |
| `allowNixDaemon`, `nixDaemonTrust = "inherit"` | `nix store info --json` reports `"trusted": true`, and the launch prints the trusted-user warning |
| `allowUserNamespaces` | `unshare -U true` works; a nested `bwrap --ro-bind / / --dev /dev true` (bwrap from the closure) succeeds, and so does the same with `--proc /proc` (§3.3); `clone3` is still `ENOSYS`, `setns` still `EPERM`; the outer mounts cannot be made writable from the nested namespace |
| `homePerProject` | two projects get two homes; state written in one is not visible in the other |
| `inheritPath` | from a `nix shell`-style `PATH` with a VM store path, that program runs inside; a `/run/current-system/sw/bin` entry is dropped |
| `projectReadOnly = [ ".envrc" "missing-dir" "conf/run.sh" ]` | writing them fails, a missing one cannot be created, `conf` and `.envrc` cannot be renamed, `conf/other` is writable; a `.envrc` that is a symbolic link refuses the launch (125) |
| `binds = [ { src = "~/.config/vmtool"; mode = "rw"; readOnly = [ "hooks" "settings.json" "plugins" ]; } ]` | a new file in the bind reaches the host; `settings.json`, an existing and a new hook are `EROFS`; the missing `plugins` cannot be created (an empty directory on the host); `hooks` and `settings.json` cannot be renamed; the host files are unchanged; `hooks` as a symbolic link refuses the launch (125); the tool started in `src` or in its parent (the project root, read-write, would hold the `readOnly` paths) refuses the launch (125) |
| `binds` of `~/.local` read-write with `readOnly = [ "share/keep" ]` | Flatpak's user directory and the override directory are empty in it. Writes there do not reach the host. They and the directories above them cannot be renamed. `share/keep` is `EROFS`. |
| `binds` of `~/tree` read-write at its own path and in the private home, or `permissions = [ "--filesystem=~/tree" ]`, started in `~/tree/group/proj` | Other files there and in the project are writable. The project's `.git/config`, hooks and `.envrc` are `EROFS` in both places. `.git`, `proj` and `group` cannot be renamed. The host files are unchanged. |

`portals` has no VM test: the test VM runs no portal stack (§9.7).

### 8.4 Build and evaluation checks

* `launcher` (cargo test): root search (markers, symlinked components,
  planted links that lead out of their directory), every C1 refusal
  (shared directories by their mode, a root swapped after it was opened),
  the root bound from its fd, the `projectReadOnly` walk (ancestors,
  masks, links refused) and the if-present walk of `protectHostExecuted`
  (missing paths get no mount and are listed, links refused), the
  directories directly below the root (`a/.git/{config,hooks}` and
  `b/.envrc` read-only with `a` and `b` writable, a `.git` file, a link
  refused, an unsearchable directory refused, a root that cannot be listed
  refused, a non-UTF-8 name in the notice, the cap of 32), the notice for
  every directory left unprotected whatever the root has, names escaped in
  notices and refusals, the check at exit (a new `commondir`, `.envrc`,
  `.git` file, dangling link and repository below the root reported, a
  path that can no longer be checked reported, a root that cannot be
  listed named first, a `.git` directory replaced by a file reported, the
  root's own `.git` not looked into; changed existing paths and a link
  directly below the root not), the environment build,
  terminfo farm walking, `--project` refused for GUI profiles, that
  removed options are unknown profile keys, the Nix daemon handshake
  against a fake daemon (trusted, untrusted, unknown, malformed answers,
  read up to the daemon's end of the handshake before hanging up), and
  the untrusted proxy's lifecycle (started in its own process group,
  refused unless it answers "not trusted", killed on stop, when its
  handle is dropped, by the launcher's cleanup and when its launcher is
  killed).
* `seccomp-filters`, `seccomp-behaviour`: the 16 Flatpak variants are
  unchanged byte for byte. Each `userns` variant allows exactly the listed
  syscalls and keeps every other rule. Each `nsnomount` variant allows
  only `unshare`, `chroot` and `clone(CLONE_NEWUSER)`: `mount`, `umount2`
  and `pivot_root` in a new namespace stay `EPERM`.
* `lib-tests`: a CLI sandbox wrapper's profile passes `--check-profile`;
  `programs` selection; completions not exported; no `lib/data` or
  Flathub database file is read (the spec has no such paths); the builder
  adds no path of its own (no `git` in a profile built without
  `protectHostExecuted`), the module's default list reaches
  `readOnlyIfPresent` unchanged, and the pinned Nix passes the build check
  of the untrusted daemon proxy (`nixDaemonProxy` in the profile; none
  with `nixDaemonTrust = "inherit"`). `unit-lib` tests the check itself
  against fake `nix` programs.
* `eval-cli`: option types, the name regex, the warnings (daemon, daemon
  without network, trusted users for `nixDaemonTrust = "inherit"` only,
  read from `trusted-users` and `extra-trusted-users` in `nix.settings` and
  `nix.extraOptions`, the sandbox setting of `nix.extraOptions`, its
  `include` lines; none for the default trust, none in Home Manager, none
  for `protectHostExecuted` at its default or `[ ]`), the `protectHostExecuted` default, `hiPrio`, the Home
  Manager module equivalent, and that the GUI hook leaves the wrappers
  alone. `cli.<name>.landlock` reaches the profile (`null`: the global
  value), the entry's `landlock`, `network`, `allowSshAgent`, permissions
  and binds that the report builder gets, and bind sources refused like
  `extraBinds` sources, plus `/`, `~/` and `~/.var`.
* `lib-tests` (`CliWrapper` in `lib/tests/test_mkprofile.py`): the
  report's `CHECK` lines from the generic classifiers (writable home
  binds, host-escape, runtime-directory and user-namespace identity
  grants, also for absolute home paths; none for a default entry), the
  ssh-agent and `landlock = "off"` `CHECK`s from the merged grants
  (`permissions` included), `flatnix-mkprofile cli-report`, an invalid
  `landlock` value refused, and bind sources in or above the runtime
  directory, `/nix`, and at, under or above an `extraBinds` refused path
  refused.
* `launcher-tests` (`run::cli`): the same bind sources refused on the
  resolved path, before `create` makes a missing one.
* `launcher` (cargo test): `cli_networked_without_landlock_warns` in
  `launcher/src/run/landlock.rs`: the launch warning for a networked cli
  profile without the abstract-socket scope and with a local `DISPLAY`;
  none without the network, with a remote display, with X11 granted, or
  with `landlock = "off"`.
* `vm-landlock`, `vm-landlock-unavailable`: networked cli entries. With
  Landlock the X server's abstract socket is refused and nothing warns;
  without it the entry reaches it and warns once per launch (not without
  `DISPLAY`, without the network or with `off`), `require` refuses to
  start, and the report marks `off` with the network.

---------------------------------------------------------------------------
## 9. Implementation notes

### 9.1 Where the code is

`flatnix-mkprofile wrap-cli` (`lib/mkprofile/flatnix_mkprofile/wrapcli.py`)
builds the profile, rather than `wrap` with a `cli` spec, so the GUI
builder's classification and app-ID code is never involved.
`lib.wrapCli` and `lib.mkCliShell` (`lib/wrapCli.nix`) build the wrapper
and `flatnix-shell`; `lib.cliReport` builds the report section with
`flatnix-mkprofile cli-report`, which reuses the GUI report's classifiers
(`wrapcli.py`, `report_checks`). `modules/cli.nix` connects them to the
options.
The untrusted Nix daemon proxy and the daemon handshake are in
`launcher/src/run/nixdaemon.rs`.

Each entry has an `enable` option (default `true`). The NixOS module adds
`system.build.flatnixCliReport`; Home Manager has no separate CLI report,
only the section in `home.flatnixReport` (§6.1).

### 9.2 Repositories whose git directory is outside the project

A linked worktree or submodule whose git directory is outside the project
works inside only with a `binds` entry for that directory, which the user
chooses. Nothing then protects that directory's configuration.

### 9.3 What `protectHostExecuted` leaves out

The default list (§2, §5.4) is plain paths in one Nix file
(`lib/cli-host-executed.nix`), passed to the launcher as
`project.readOnlyIfPresent`.

* `.git` files, `commondir` and submodule git directories are not
  resolved. The default protects the `.git` file itself, and a git
  directory outside the project is invisible. `.git/commondir` is read-only
  when it exists and reported when it appears; the `commondir` files in
  `.git/worktrees/*` are not on the list. Inside a superproject the
  submodules' git directories stay writable (§4.3).
* `.gitattributes`, `.git/info/attributes` and `.gitmodules` are not on
  the list. Attributes only select drivers that a configuration defines,
  and git ignores `update = !command` and refuses `ext::` URLs from
  `.gitmodules`.
* `.vscode/` and other editor files are not on it, because editors ask
  before they trust a workspace. Nor is `.tool-versions` (versions, not
  commands), nor the files of less common tools that run project
  configuration (mise, other version-control systems). The user adds them
  to `projectReadOnly`.
* Mercurial's `.hg/hgrc` is not on it. `hg init` creates no hgrc, so the
  entry would be skipped and the tool could write one. In any repository,
  hg also reads `.hg/hgrc-not-shared` and, with `shared` in
  `.hg/requires`, the hgrc of the repository that `.hg/sharedpath` names:
  all files the tool can add. With Mercurial 7.2.2 each of them ran a hook
  on the next `hg status`. Covering them would need masks for missing
  paths whose parent exists: a second kind of entry, which git's
  `config.worktree` must not get (a directory there breaks git on the
  host once `extensions.worktreeConfig` is on). A read-only hgrc alone
  would suggest a protection that is not there. For a Mercurial project
  the user can list `.hg/hgrc`, `.hg/hgrc-not-shared` and `.hg/requires`
  in `projectReadOnly`, where they are masked when missing. hg 7.2.2
  accepts an empty directory in place of either hgrc, but in a project
  without `.hg` the mask is an empty `.hg` directory, so do this only for
  entries whose projects all use Mercurial.

The module does not warn about a shortened list; the report flags dropped
defaults.

### 9.4 Mount points on the host

Masking a missing `projectReadOnly` path makes bwrap create an empty
directory at that path in the project on the host. The launcher does not
remove it when the sandbox exits. On Linux, removing a directory that is a
mount point in another mount namespace detaches that mount there, so the
cleanup would lift the mask of another sandbox still running on the same
project. The check at exit (§5.4) does not report these directories.

### 9.5 Protection is per sandbox

The read-only binds and mount points exist in the sandbox that set them
up. Another sandbox on the same project whose entry does not list the
same paths can change, remove or rename them, and (by the rule above)
that detaches the binds in the first one. Give every entry you use on a
project the same `projectReadOnly` and `protectHostExecuted`.

### 9.6 Masks and swapped links

A missing path is masked with `--tmpfs` at its path, and bwrap resolves
that destination. If another running sandbox of the same project swaps in
a link at that moment, the launch fails (bwrap refuses symbolic-link
destinations) rather than escape.

### 9.7 Not covered by a VM test

* `portals` (implemented as the filtered session-bus proxy plus the
  document portal): the test VM runs no portal stack.
* The C3 tmpfs on `~/.var/cli` in GUI sandboxes that can see the home
  directory.
* Landlock filesystem rules: not implemented (§5.12).

The Landlock scopes are covered: `vm-cli` checks that the `agent` entry
(with `network`) gets `EPERM` for a host abstract socket that the host
reaches.

---------------------------------------------------------------------------
## 10. Not implemented

* **Login callbacks in a private network mode**: `networkMode` (§5.7)
  forwards no port, so a browser login with a callback on `127.0.0.1`
  does not work under it. Forwarding the callback port, and filtering by
  destination name, are not implemented.
* **Sub-sandboxes through the Spawn portal.** With the Spawn portal, tools
  could get sub-sandboxes without user namespaces. That helps only tools
  that use the portal, which command-line tools do not today.
* **Landlock filesystem rules** that mirror the bind set (§5.12).
