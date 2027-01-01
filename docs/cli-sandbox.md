# Sandboxes for CLI tools and coding agents

flatnix can run a command-line tool, such as a coding agent, in a sandbox.
The tool sees one project directory and a private home. It sees nothing
else of your home directory. The first part of this page explains how to
set one up. Sections 1 to 10 describe the design, the threat model and the
tests.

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

`security.flatnix.enable` does not sandbox terminal programs, because a
compiler or `grep` must see your files. For a tool that acts on its own,
add an entry to `security.flatnix.cli`. A coding agent is an example: it
reads a project, runs commands and talks to a remote service. Entries work
whether or not `enable` is set.

```nix
security.flatnix.cli.my-agent = {
  package = pkgs.some-agent;                  # any package with programs in bin/
  network = true;
  extraPackages = [ pkgs.git pkgs.ripgrep ];  # what the tool may run
};
```

After a rebuild, the programs in the package's `bin/` are wrappers on
`PATH`. Each one starts the program in a sandbox with:

- The project, read-write at its real path. See [Choosing the project
  directory](#choosing-the-project-directory).
- A private home, `~/.var/cli/my-agent`, as `$HOME` and the XDG
  directories. The tool keeps its configuration, state and login there, so
  you log in once inside the sandbox. With `homePerProject = true` each
  project gets its own home.
- An environment built from an allowlist. `envPassthrough` adds variable
  names, for example the variable that holds an API key. `env` sets
  values.
- Loopback networking only, unless you set `network`.
- Nothing else of your home. There is no session bus, display, sound, GPU,
  SSH agent or Nix daemon unless you [grant them](#grants).
- Landlock IPC scoping as for apps (`security.flatnix.landlock`, Linux
  6.12 or later). The host's abstract Unix sockets and processes outside
  the sandbox are out of reach, also with `network`.
- Flatpak's seccomp filter. io_uring also returns `ENOSYS` if you set
  `security.flatnix.hardening.ioUring = "deny"` or the entry's own
  `ioUring = "deny"`. See
  [security-tradeoffs.md 1.5](security-tradeoffs/01-kernel-surface.md#15-io_uring-hardeningiouring).
- A terminal that works as usual: TUIs, ^C, ^Z, window size and exit
  status.

flatnix knows nothing about any tool or project format. Everything above
comes from the options you set.

> **Warning: the tool can plant code that your host runs by itself.** The
> project is writable, and some programs on your host run or obey files in
> it without asking. Examples are a version-control tool's hooks and
> repository configuration, or a `.envrc` that direnv loads on `cd`. A
> shell prompt may call such tools on every `cd`. Whatever the tool writes
> there runs outside the sandbox. By default flatnix makes the well-known
> files read-only at the project root
> ([`protectHostExecuted`](#files-your-host-runs-by-itself-protecthostexecuted)).
> Repositories directly below the root are covered too if there are at most 32.
> Files the tool adds and deeper repositories are not. See
> [What the tool can still do](#what-the-tool-can-still-do).

### Choosing the project directory

The project is the working directory (`projectDir = "cwd"`, the default)
or a fixed absolute path (`projectDir = "/home/me/src/x"`). With
`projectRootMarkers`, it is the nearest directory at or above the working
directory that has an entry with one of the names you list.

The launcher refuses these as a project (exit 125):

- `/`, your home directory and its ancestors, `~/.var`, the runtime
  directory and system directories.
- A directory at, in or above `~/.local/share/flatnix/overrides` or
  Flatpak's user directory. Every sandbox hides those. This includes
  `~/.local` and `~/.local/share`.
- A directory every user can write, such as `/tmp`. Other programs keep
  their sockets there.
- A working directory reached through a symbolic link that leads out of
  its directory. A sandboxed tool may have planted the link. `cd` to the
  real path instead.

§5.3 has the details.

### `flatnix-shell`

`flatnix-shell [-s NAME] [DIR] [-- CMD...]` starts a shell or `CMD` in the
sandbox of entry `NAME`, with `DIR` as the project. The shell is the
entry's `shell` option. You can use this as a lightweight dev container.
An entry without `package` is a shell-only sandbox:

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
| `network` | the host network namespace, as with Flatpak's `--share=network`. `networkMode = "no-loopback"` or `"no-lan"` gives it a private one instead, without the host's loopback (and LAN) (§5.7) |
| `allowSshAgent` | your SSH agent. The tool can authenticate and sign with its keys, git commits and tags too. It cannot read the keys |
| `portals` | a session bus filtered to the desktop portals |
| `binds` | further host paths, such as `{ src = "~/.ssh/known_hosts"; dest = "~/.ssh/known_hosts"; }`. `~` is your home in `src` and the private home in `dest`. The rules an administrator set in `/etc` need one too ([below](#rules-of-an-administrator)) |
| `inheritPath` | the programs a `nix shell` or `nix develop` put on `PATH` |
| `allowNixDaemon` | the Nix daemon, the whole store and the host's Nix configuration, so `nix` inside uses your substituters and experimental features. `nix-shell -p` finds nixpkgs as on the host (§5.9). The tool is an untrusted client even if you are in `trusted-users`. `nixDaemonTrust = "inherit"` keeps your own trust |
| `allowUserNamespaces` | user namespaces, for tools that start their own sandbox (§5.10) |
| `permissions` | Flatpak finish-args |
| `landlock` | Landlock IPC scoping for this entry. `null` uses `security.flatnix.landlock` (§5.12) |

### Files your host runs by itself (`protectHostExecuted`)

Some widespread host programs run or obey project files by themselves. A
tool that writes such a file gets code run outside its sandbox the next
time you `cd` into the project or run git there. flatnix has one built-in
list of these files. The list is an exception to the rule of no per-tool
knowledge (§2). Its files belong to security-critical host programs and not
to the sandboxed tool. The default:

| Path | Why |
|---|---|
| `.git/config`, `.git/config.worktree` | every git command obeys it, including the one your prompt runs. `core.fsmonitor`, `core.pager`, `core.hooksPath`, aliases, filter and diff drivers run commands. `config.worktree` counts with `extensions.worktreeConfig` |
| `.git/hooks` | run by commit, merge, checkout and push |
| `.git/commondir` | git loads the configuration and hooks of the directory it names. A main repository has none, so this entry mostly makes a new one show up in the check at exit |
| `.envrc` | direnv runs it on `cd`, once allowed or at once under a trusted prefix |
| `.direnv` | direnv's directory. Extensions such as nix-direnv load cached environments from it without a new `direnv allow`, and `layout` puts its `bin` directories on `PATH` |
| `.claude/settings.json`, `.claude/settings.local.json`, `.claude/hooks` | hooks and helper commands of Claude Code, and the scripts they name. Copilot CLI runs the hooks too |
| `.claude/skills`, `.claude/agents`, `.claude/commands` | plugins, skills, subagents and commands of Claude Code. A plugin's hooks run when a session starts, the others' hooks when the agent uses them |
| `.claude/launch.json` | servers that Claude Code's desktop app starts to check a change |
| `.mcp.json` | MCP servers, which are commands. `claude -p` and Copilot CLI start them |
| `.codex` | MCP servers of Codex, and its hook scripts |
| `.gemini` | MCP servers, a tool discovery command and hook scripts of Gemini CLI |
| `.cursor/hooks.json`, `.cursor/hooks`, `.cursor/mcp.json`, `.cursor/worktrees.json` | hooks, MCP servers and worktree setup commands of Grok Build and Cursor |
| `.grok` | hooks, plugins, MCP and language servers of Grok Build |
| `.github/hooks`, `.github/copilot`, `.github/mcp.json`, `.github/lsp.json`, `.github/agents` | hooks, MCP servers, language servers and custom agents of Copilot CLI |
| `opencode.json`, `opencode.jsonc`, `.opencode` | MCP servers and plugins of opencode |

The agents' files are on the list for one case. An agent works in the
sandbox, adds a hook to the project's settings, and you later start an agent
in the same project without a sandbox. [Project files of coding
agents](#project-files-of-coding-agents) has the reasons and the sources.

Each path that exists when the sandbox starts is read-only inside. This
applies at the project root and in the directories directly below it. The
directories above a protected path cannot be renamed. The launch is
refused if there is a symbolic link on the way, or a directory that cannot
be searched.

Commits still work, because objects, refs and the index stay writable.
Commands that change the repository's configuration fail inside, such as
`git config` and `git remote add`. Setting an upstream branch fails
quietly. `git switch <remote-branch>`, `git checkout -b x origin/main` and
`git push -u` print "could not write config file" but exit 0. `git switch`
still says "set up to track", although git recorded no upstream.

A tracked file on the list, such as `.claude/settings.json`, stays as it is
when git changes branches inside. If the branches differ there, `git switch`
prints "unable to unlink old '.claude/settings.json': Device or resource
busy" and exits 0. The file keeps its old content and shows up as modified.
Do not commit it then. Switch such branches on the host.

A program that replaces a protected file gets an error, and the file stays
as it was. Opening it for writing fails with "Read-only file system". Writing
a temporary file and renaming it fails with "Device or resource busy".

In a linked worktree or a submodule checkout, `.git` is a file. That file
is read-only, so the tool cannot point it at a git directory of its own.
If the real git directory lies inside the project, its configuration and
hooks are not protected. This happens with a bare repository in `.bare`
and a `.git` file that says `gitdir: ./.bare`. It also happens after `git
init --separate-git-dir` into the project. Add those paths to
`projectReadOnly`, for example `[ ".bare/config" ".bare/hooks" ]`.

A path that does not exist is left alone, and the tool can create it.
Blocking it would need a mount point in your project on the host, such as
an empty `.git` or `.envrc` directory. That changes how git and direnv see
the project. direnv still asks before it runs a new `.envrc`, unless the
directory is in direnv's whitelist (`prefix` or `exact` in `direnv.toml`).
Then a new `.envrc` runs on the next `cd` without `direnv allow`. Do not
whitelist directories where sandboxed tools run.

When the sandbox has exited, the launcher looks at the missing paths again.
It prints one line for each path that appeared while the tool ran:

```
flatnix-run: .envrc appeared in /home/me/proj while the tool ran: it is a path of protectHostExecuted, ...
flatnix-run: .git appeared in /home/me/proj while the tool ran: it has .git/config, .git/hooks, on the list of protectHostExecuted, ...
```

It does the same in the directories directly below the root. So you are
told if the tool ran `git init`, or wrote an `.envrc`, a `.git/commondir` or
an agent's settings. A new directory without any path of the list is not
reported, such as a `.github` that holds only workflows. Before you run git
or an agent there or `cd` into the directory on the host, inspect what
appeared. Or run git there inside `flatnix-shell`.

The check has limits:

- It only finds what appeared. A host program, such as a git-aware prompt
  in another terminal, can run the file before the session ends.
- It looks only for the names on the list. It misses a directory that the
  tool turned into a bare repository (`HEAD`, `objects`, `refs` and
  `config`, no `.git`).
- The line can also mean that you or another sandbox created the path.
- A launcher killed with `SIGKILL` checks nothing.
- If the tool made the project root unreadable, the directories below it
  cannot be listed. The launcher says so, and the next launch is refused
  until you restore the permissions.

The paths also apply one level down. A directory directly below the project
root gets the same protection if it has one of the paths. Again only existing
paths are covered. If you start the tool in a directory of checkouts (`cd
~/src`), each `repo/.git/config` and `repo/.git/hooks` is read-only. This
has side effects:

- Those directories become mount points. The tool cannot rename or delete
  them, and `git config` in them fails as at the root.
- `rename` fails with `EXDEV` between two of them, and between one of them
  and the rest of the project. `git mv web/x api/x` fails inside the
  sandbox. `mv` copies instead. The packages of a monorepo are affected
  too if they have one of the paths, for example an `.mcp.json`.
- At most 32 such directories are covered, because each one costs a few
  mounts. With more, none of them is covered, and the launcher prints a
  notice that names them. Only directories in which a path of the list exists
  count.

Repositories deeper down (`~/src/group/repo`) are not covered. Start the
tool inside the repository you work on.

If a symbolic link sits at one of the paths, the launcher refuses to
start. It cannot protect the path, and a sandboxed tool may have planted
the link. Check where it points and remove it. This applies one level down
too. A monorepo whose packages link `.envrc` to the root's
(`svc/.envrc -> ../.envrc`) does not start with the default list. Neither
does a project whose `.claude`, `.claude/skills` or `.mcp.json` is a link.
The message names the link and the entries that lead through it. If the link
is yours, drop those entries for that project's sandbox, as shown below. A
link inside a protected directory is fine, but its target stays writable.

Mercurial is not on the list. hg reads several files that the tool can
add next to `.hg/hgrc`: `hgrc-not-shared`, and a `sharedpath` with
`shared` in `requires`. `hg init` creates no hgrc at all, so a read-only
hgrc would protect almost nothing. For a Mercurial project, list
`.hg/hgrc`, `.hg/hgrc-not-shared` and `.hg/requires` in `projectReadOnly`.
§9.3 explains the limits.

To shorten the list or turn it off:

```nix
security.flatnix.cli.my-agent.protectHostExecuted = [ ".git/config" ".git/hooks" ]; # fewer
security.flatnix.cli.my-agent.protectHostExecuted = [ ];  # off (the report flags it)
```

To drop one entry and keep the rest, start from the list in the flatnix
source (`inputs.flatnix` is the flake input):

```nix
security.flatnix.cli.my-agent.protectHostExecuted =
  lib.remove ".claude/settings.local.json"
    (import "${inputs.flatnix}/lib/cli-host-executed.nix");
```

To drop several, for example because a project links its skills and its
subagents:

```nix
security.flatnix.cli.my-agent.protectHostExecuted =
  lib.subtractLists [ ".claude/skills" ".claude/agents" ]
    (import "${inputs.flatnix}/lib/cli-host-executed.nix");
```

#### Project files of coding agents

An entry is on the list if the agent runs a command from it when it starts
or works in the project, without a question or after one question for the
whole folder. You answered that question before the sandboxed tool changed
the file. The vendors' documentation, read in December 2026, says:

| Agent | What runs, and what it asks | Source |
|---|---|---|
| Claude Code, settings | Hooks, `env` and helper commands such as `apiKeyHelper` in both settings files. One trust question covers the whole repository, or the folder and those below it outside of one, and `claude -p` shows none. `claude -p` also starts the servers of `.mcp.json` without asking. An interactive session asks once per server, by name | [permissions](https://code.claude.com/docs/en/permissions#what-runs-before-you-trust-a-folder), [hooks](https://code.claude.com/docs/en/hooks), [MCP](https://code.claude.com/docs/en/mcp) |
| Claude Code, skills, subagents and commands | A folder in `.claude/skills` can be a plugin. It loads when a session starts in a trusted folder, with its hooks. A skill or a command brings hooks and `allowed-tools`, which apply once you or the agent use it, with `claude -p` in a folder you never trusted too. The hooks and MCP servers of a subagent need the folder trusted | [plugins](https://code.claude.com/docs/en/plugins/loading), [skills](https://code.claude.com/docs/en/skills), [subagents](https://code.claude.com/docs/en/sub-agents) |
| Claude Code, desktop app | The commands in `.claude/launch.json`. The agent starts these servers to check its changes. The documentation names no question for them | [preview servers](https://code.claude.com/docs/en/desktop#configure-preview-servers) |
| Codex | MCP servers in `.codex/config.toml`, once the project is trusted. It asks again when the definition of a hook changes. Nothing says that it does for the script the hook names | [configuration](https://learn.chatgpt.com/docs/config-file/config-advanced), [hooks](https://learn.chatgpt.com/docs/hooks), [MCP](https://learn.chatgpt.com/docs/extend/mcp) |
| Gemini CLI | MCP servers and `tools.discoveryCommand` in `.gemini/settings.json`, after at most one trust question for the folder. The page on trusted folders says that this question is off by default, the settings reference says that it is on. It warns when the name or command of a hook changes. Nothing says that it does for the script | [trusted folders](https://github.com/google-gemini/gemini-cli/blob/main/docs/cli/trusted-folders.md), [settings](https://github.com/google-gemini/gemini-cli/blob/main/docs/reference/configuration.md), [hooks](https://github.com/google-gemini/gemini-cli/blob/main/docs/hooks/index.md) |
| Grok Build, desktop app (Cursor's documentation leads here) | Hooks in `.cursor/hooks.json`, in a trusted workspace. The trust question is off by default. The commands in `.cursor/worktrees.json` run in each new worktree, and the documentation names no question for them. It asks about every MCP server. It also runs the hooks of Claude Code | [hooks](https://docs.grok.com/build/agents-window/hooks), [Claude Code's hooks](https://docs.grok.com/build/agents-window/reference/third-party-hooks), [security](https://docs.grok.com/build/agents-window/agent/security), [worktrees](https://docs.grok.com/build/agents-window/configuration/worktrees) |
| Grok Build, terminal (`grok`) | Hooks, plugins, MCP and language servers in `.grok`, after one trust question for the folder. It also reads the MCP servers of `.cursor/mcp.json` and `.mcp.json` and the hooks of Claude Code and Cursor | [hooks](https://docs.grok.com/build/features/hooks), [MCP](https://docs.grok.com/build/features/mcp-servers), [plugins](https://docs.grok.com/build/features/skills-plugins-marketplaces) |
| Copilot CLI | Hooks in `.github/hooks`, in `.github/copilot/settings.json` and `settings.local.json` and in Claude Code's two settings files. MCP servers in `.mcp.json` and `.github/mcp.json`, language servers in `.github/lsp.json`. Custom agents in `.github/agents` and `.claude/agents` bring hooks and MCP servers of their own. One trust question covers the folder | [hooks](https://docs.github.com/en/copilot/reference/hooks-reference), [MCP](https://docs.github.com/en/copilot/how-tos/copilot-cli/customize-copilot/add-mcp-servers), [language servers](https://docs.github.com/en/copilot/concepts/customizations/lsp-servers), [custom agents](https://docs.github.com/en/copilot/reference/copilot-cli-reference/cli-command-reference) |
| opencode | MCP servers in `opencode.json` and `opencode.jsonc` connect automatically, and plugins in `.opencode/plugins` load. The only question the documentation names is for plugins with an interface in the desktop app | [configuration](https://opencode.ai/docs/config), [plugins](https://opencode.ai/docs/plugins), [MCP](https://opencode.ai/docs/mcp-servers) |

`.codex`, `.gemini`, `.grok` and `.opencode` are protected as a whole. One
entry then also covers files in them that do not exist yet. `.claude`,
`.cursor` and `.github` also hold files that a tool writes while it works, so
only the paths in the table are.

**`.claude/settings.local.json`.** Claude Code writes this file when you
answer "Yes, and don't ask again". Inside the sandbox it cannot save the
approval once the file exists. It is on the list anyway. The file can hold the
same hooks as `settings.json`. A saved approval also works for a session on
the host, which then runs the command without asking. If you want approvals to
be saved, drop the entry as shown above. Then look at the file before you
start Claude Code on the host.

**`.claude/skills`, `.claude/agents` and `.claude/commands`.** They are on the
list because a session on the host runs what is in them. This has a price:

- In a project that already has one of these directories, an agent in the
  sandbox cannot add or change anything in it. In a project without it, the
  agent can create it, and the launcher reports it at exit.
- Projects often link them, for example to a directory shared by several
  agents. A linked one refuses the launch.

To let an agent write skills, drop the entry as shown above. Then review the
directory like code before you start an agent on the host.

These stay out:

- Files that the entries name. A hook can call a script anywhere in the
  project, and a plugin marketplace can be a directory in it. Add those paths
  to `projectReadOnly`.
- Skills and subagents of other agents (`.agents/skills`, `.cursor/skills`,
  `.cursor/agents`, `.github/skills`). Their documentation names no hooks in
  them. They can still tell the agent to run something. In Copilot CLI a skill
  can [approve
  tools](https://docs.github.com/en/copilot/reference/copilot-cli-reference/cli-command-reference)
  such as the shell for itself. A Codex skill can [name an MCP
  server](https://learn.chatgpt.com/docs/build-skills.md). Codex asks before it
  installs the server, but shows only its name. Add these directories to
  `projectReadOnly` if you use one of the two on the host.
- Lists of what an agent may do without asking, such as
  `.cursor/permissions.json` and `.cursor/sandbox.json`. They hold no commands,
  but they make the next session ask less.
- Checkouts deeper in the project, such as Claude Code's worktrees in
  `.claude/worktrees`. Each has project files of its own. The same goes for the
  skills of a package deeper in a large repository, such as
  `apps/web/.claude/skills`. Claude Code loads them when it works on files there.
  Add them to `projectReadOnly`.
- `.claude/workflows` and Copilot CLI's `.github/extensions`. By default the
  agent asks before it runs the workflow or starts the extension. A workflow has
  no shell of its own.
- `.env`, which is ordinary project content. Gemini CLI [loads
  it](https://github.com/google-gemini/gemini-cli/blob/main/docs/reference/configuration.md),
  so a tool can set environment variables for the next session there.
- `.vscode` and other editor files (§9.3).
- Instructions such as `CLAUDE.md` and `AGENTS.md`, and the saved prompts in
  `.claude/scheduled_tasks.json`. They run nothing by themselves, but they
  steer the next agent. Review them too.

An agent that needs to write its own directory in the project, for example to
install the dependencies of a plugin, gets an error there. Drop the entry for
that sandbox, or do that step on the host.

### Describing your projects

Everything else about your projects is a generic option. An example for
git checkouts:

```nix
security.flatnix.cli.my-agent = {
  # ...
  projectRootMarkers = [ ".git" ];                  # the checkout, not the subdirectory
  projectReadOnly = [ ".envrc" "scripts/hooks" ];   # more paths, also when missing
  binds = [ { src = "~/.gitconfig"; optional = true; } ];  # your identity, read-only
};
```

`projectReadOnly` adds paths of your own. Add every file that something on
your host runs or loads from your projects. Examples are a `mise.toml`
your shell trusts and the directory `core.hooksPath` names. It works like
`protectHostExecuted`, except for missing paths. A missing path, or its
first missing parent, is masked by an empty read-only directory, so the
tool cannot create it. bubblewrap leaves that directory in the project on
the host.

Both options protect only what they name. A file the tool adds elsewhere
is not covered, and several new files can redirect git. See [What the tool
can still do](#what-the-tool-can-still-do). The tool can read a bound
configuration file, with any token in it.

If a linked worktree's or submodule's git directory lies outside the
project root, the tool does not see it unless you bind it. Nothing
protects its configuration then.

### Read-only paths in a writable bind

You can keep some paths inside a writable bind read-only. Use this for a
tool's own state directory if programs on your host later run or load files
from it. Examples are hooks, plugins or a settings file that defines
commands.

```nix
binds = [ {
  src = "~/.config/some-tool";
  mode = "rw";
  readOnly = [ "hooks" "plugins" "settings.json" ];
} ];
```

The paths are protected like `projectReadOnly`. A missing path is masked
so the tool cannot create it, and a symbolic link on the way refuses the
launch. bubblewrap leaves an empty directory at a masked path on the host.
Create the file first if a host program expects a file there. Nothing is
read-only by default, because flatnix does not know any tool's layout.

### Rules of an administrator

Some tools read rules from a directory in `/etc` that every user has to
follow. The sandbox has its own `/etc`, so the tool does not see them and
starts without them. flatnix does not know which tools have such rules and
prints no message. Bind the directory for each tool that has one:

```nix
security.flatnix.cli.my-agent.binds = [ { src = "/etc/some-tool"; } ];
```

This works for files and directories that only root can change, and always
read-only. Files that not every user can read stay out. The tool cannot
change the rules or add to them inside. A later change on the host reaches
the tool at its next start. §5.5 has the details.

### What the tool can still do

The sandbox gives the tool some things by design. §4.2 to §4.4 have the
full list.

**Read and send the project.** The tool can read every file in the
project, including untracked secrets such as `.env`. It can rewrite or
delete them, git history too, so keep a remote or a backup. With `network`
it can send the project and its own auth token anywhere. The sandbox does
not filter destinations. It also reaches services on your loopback through
the host network namespace. Without Landlock it reaches the host's
abstract Unix sockets as well, including the X server's. If the X server
accepts local clients without a cookie, that is your whole desktop. The
launcher then warns at each launch (§5.12). On a kernel with Landlock,
`landlock = "require"` makes sure it is used.

**Plant code that runs later.** You may later run what the tool wrote on
the host: build files, scripts, `.envrc`, a flake's `shellHook` or the code
itself. Some host programs also run files from the project without asking,
as soon as you or your shell prompt use them there. `protectHostExecuted`
keeps the tool from changing git's configuration and hooks. It can still
add files that git obeys:

- a `commondir` or `config.worktree` file
- a nested repository recorded as a submodule
- a repository in a subdirectory
- a half-finished rebase

Through the `commondir` of a linked worktree, even your other worktrees
outside the project run a configuration the tool planted. In a repository
with submodules, their git directories (`.git/modules`) and their `.git`
files inside the project stay writable too. §4.3 lists each case.

**Write to your terminal.** The tool can send escape sequences: titles,
hyperlinks, and clipboard writes on terminals that allow OSC 52. Injecting
input (`TIOCSTI`) is blocked.

**Use the Nix daemon**, with `allowNixDaemon`. The tool can build and
realise arbitrary derivations and see the whole `/nix/store`. It can
download through the daemon even without `network`. It is an untrusted
client by default. With `nixDaemonTrust = "inherit"` and your user in
`nix.settings.trusted-users`, this grant is equivalent to root. The module
and the launcher warn.

`protectHostExecuted` and `projectReadOnly` are defence in depth. They are
not a boundary. After a session, review the diff before you run anything
the tool wrote. Run git on the project inside `flatnix-shell`, or inspect
`.git` and new nested repositories before you run git on the host.

Some tools start their own bubblewrap sandbox for the commands they run.
They fail inside flatnix by default ("No permissions to create a new
namespace"). Turn the tool's own sandbox off in its configuration, since
flatnix already sandboxes it. Or set `allowUserNamespaces`. That grant
exposes the kernel's user-namespace attack surface and uses a flatnix-only
seccomp variant. Tools whose own sandbox uses Landlock and seccomp nest
without it.

### An unsandboxed copy earlier on `PATH`

NixOS installs the wrappers into the system profile with high priority.
That priority counts only inside that profile. Other copies of the same
tool can come first on `PATH` and run unsandboxed:

- a copy in a per-user profile (`users.users.<u>.packages`, Home Manager's
  `home.packages`, `~/.nix-profile`, `nix profile install`)
- a copy in `~/.local/bin`
- the tool in `nix run`, `nix shell` or a dev shell
- a copy an editor extension bundles

Install the tool only through the `security.flatnix.cli` entry, or declare
the entry in that user's Home Manager configuration (§6.1).

The NixOS module warns when `users.users.<u>.packages` or a Home Manager
user's `home.packages` holds a copy of a cli entry's package. It compares
`lib.getName`, `meta.mainProgram` and the entry's `programs`, and names the
user and the profile. With `useUserPackages` it also warns about a copy in
`users.users.<u>.packages` of a Home Manager entry's package. Both would
end up in one profile at the same priority. A copy in the wrapper's own
profile does not warn.

`flatnix check` lists the copies that come first on the `PATH` of the user
who runs it, including `~/.nix-profile` and `~/.local/bin`. See
[security-tradeoffs.md 8.4](security-tradeoffs/08-cli-sandboxes.md#84-an-unsandboxed-copy-earlier-on-path).

### Checking the result

The report lists every entry with its grants in a section `cli
sandboxes`. It is `system.build.flatnixReport` on NixOS and
`home.flatnixReport` with Home Manager. `system.build.flatnixCliReport` is
that section alone. Lines marked `CHECK` need a look (§6.1).

---------------------------------------------------------------------------
## 1. Goal and scope

flatnix sandboxes GUI apps. Terminal programs pass through unsandboxed
(architecture.md §5.1 rule 2), because a compiler or `grep` must see your
files. Tools that act on their own are different. A coding agent reads a
project, runs commands and talks to a remote service. Files in the
project, web pages and tool output can steer it through prompt injection.
Such a tool gets the opposite default:

* It sees one project directory (read-write) and its own state. It sees
  nothing else of your home.
* It has network only if you grant it.
* It has no access to your desktop session (bus, display, sound, keyring)
  unless you grant it.
* The terminal behaves as usual. TUIs, ^C, ^Z, resizing and exit codes
  work.
* Background processes end with the tool. What it leaves running is asked to
  exit and killed two seconds later (§5.13).

Each entry of `security.flatnix.cli` puts the programs of one package on
`PATH` as wrappers ([Using CLI sandboxes](#using-cli-sandboxes)). Run in a
project directory, each one starts in a sandbox that holds that directory
and a private home `~/.var/cli/<name>`. The tool keeps its files there, so
flatnix never needs to know where any tool keeps them. A second front end,
`flatnix-shell [dir]`, starts a shell or a given command in the same kind
of sandbox.

The project is writable, and programs on the host run some project files
by themselves. By default the well-known ones at the project root are
read-only (`protectHostExecuted`, §5.4). This is the one built-in list and
the one exception to §2. The same files in directories directly below the root
are covered too, if there are at most 32 such directories. Files the tool adds
and deeper repositories are not (§4.3).

Out of scope: sandboxing every terminal program by default, network
filtering by destination (§10), and macOS.

---------------------------------------------------------------------------
## 2. Rule: no per-tool knowledge

flatnix knows nothing about specific apps or tools. Code, data files and
module defaults contain no program names, name lists, per-tool flags or
presets. They also contain no tool-specific paths, such as a tool's
dot-directory under `~`. Every behaviour comes from a generic signal or an
option you set. The CLI sandbox meets this rule as follows.

* The tool gets a whole private home as `$HOME` and its XDG directories.
  Wherever it keeps its files, they land there. There is nothing to list
  per tool.
* The generic signals are:
  * the capabilities you grant (`network`, `allowSshAgent` and the other
    grants)
  * the closure contents that the wrapper builder already inspects
    generically (an Electron or Chromium runtime, §5.10)
  * protocol and interface names (D-Bus, the portal interfaces, the
    `ssh-auth` socket, the Nix daemon socket)
  * the terminal's own variables (`TERM`, `TERMINFO_DIRS`)
* The CLI sandbox never reads the per-app data that exists for GUI apps
  (`lib/data/aliases.json`, `excludes.json`, `nix-overrides.json`, the
  Flathub database). It adds no data file.
* flatnix knows no project format either. It does not search for a
  repository root, follow `.git` files or `commondir`, or bind
  `~/.gitconfig`. Generic options do these jobs when you set them:
  `projectRootMarkers` (names that mark a project root), `projectReadOnly`
  (paths made read-only) and `binds` (host files such as a configuration
  file). They are empty by default. Resolving git's indirections in the
  launcher would not help, because files the tool adds reach the same
  triggers (§4.3).
* The documentation shows how to set the generic options for a git
  checkout as an example. Apart from the one list below, flatnix ships no
  presets.

The exception is `protectHostExecuted`. It has a built-in default list
(`lib/cli-host-executed.nix`) of project-relative paths that widespread
host programs run or obey without being asked: git's configuration and
hooks, direnv's files, and the project files from which coding agents run
commands. The list is allowed because these files belong to
security-critical programs on the host, which the sandbox exists to
protect. They do not configure the sandbox. A coding agent's file is there
because of the copy that runs on the host, whichever tool the sandbox holds.

The list is data in one Nix file. The launcher and the builder only see a
list of paths ("read-only if present", §5.4). They parse no file format
and follow no `.git` file. An entry belongs on the list only if both are
true:

* A widespread host program executes code from it on its own (prompt,
  `cd`, any command in the project, the start of an agent there), without a
  question or after one question for the whole folder.
* It is that program's own configuration, and not the content the sandboxed
  tool is there to work on.

You can shorten or empty the list.

---------------------------------------------------------------------------
## 3. Research

### 3.1 What coding-agent CLIs need

The common agent CLIs and the sandboxes people build around them (§3.2)
all need the same things. None of them needs anything tool-specific from
the sandbox:

| Need | How they get it | Design answer |
|---|---|---|
| configuration, session state, history, auth token | files under `$HOME` (a dot-directory or `$XDG_CONFIG_HOME`/`$XDG_DATA_HOME`/`$XDG_STATE_HOME`), sometimes an API key in an environment variable | private home (§5.2), and `envPassthrough` for keys |
| network | HTTPS to the vendor's API. Login uses a browser redirect to a `127.0.0.1` callback, or a device code you type in a browser | `network` shares the host network namespace, so a host browser reaches the callback. `portals` lets `xdg-open` open the browser (§5.7) |
| the project | read-write at its real path. Often this is the repository root and not the working directory, so that the root's instruction files and the repository are visible | `projectDir`, `projectRootMarkers` (§5.3) |
| a terminal | full-screen TUI, raw mode, `SIGWINCH`, ^C | the launcher's supervisor (architecture.md §6.12), unchanged |
| tools | `git`, `rg`, language toolchains, often a shell and `node`/`python` from `PATH` | `extraPackages`, `inheritPath`, `allowNixDaemon` (§5.8, §5.9) |
| optionally git push | `ssh-agent`, `~/.ssh/known_hosts`, git config | `allowSshAgent`, `binds` (you list the files) |
| optionally their own sandbox for the commands they run | bubblewrap (needs user namespaces), or Landlock plus seccomp (needs none), or a container engine | §5.10 |

### 3.2 Prior art

* **numtide/claudebox** (bubblewrap, Nix) shadows `$HOME` but binds the
  tool's own dot-directory from the real home. The project's parent is
  read-only. SSH agent, GPG agent and `$XDG_RUNTIME_DIR` are opt-in. It
  states it is "not a security boundary".
* **aibox** (bubblewrap, Nix) makes `$HOME` a tmpfs skeleton and binds a
  hard-coded list of agent state directories back read-write. It does not
  clear the environment, so API tokens pass through. It binds the Nix
  daemon socket and `/nix/store` and allows nested user namespaces. It
  describes itself as accident protection and not as containment.
* Other wrappers (ai-jail, jail-nix based "jailed agents", cplt,
  agent-locker, agentpen) combine bubblewrap, Landlock and seccomp.
  agentpen adds a separate network namespace with `passt` and nftables.
  agent-locker blocks `TIOCSTI`.
* Agent CLIs with a built-in sandbox use either bubblewrap or Landlock
  plus seccomp. bubblewrap needs unprivileged user namespaces. It fails
  inside another bwrap started with `--disable-userns`, inside many
  containers and under the AppArmor userns restriction of some
  distributions. Landlock plus seccomp needs no namespace and nests. One of
  these CLIs has a documented "weaker nested sandbox" mode for this case.

flatnix differs in four ways:

* It has no list of tool directories. claudebox and aibox both bind
  per-tool paths.
* It uses an environment allowlist and no pass-through.
* It uses Flatpak's seccomp filter and namespace setup.
* It uses the existing supervisor for terminals and signals.

### 3.3 The nesting problem

flatnix's sandbox has `--unshare-user --disable-userns` and Flatpak's
seccomp filter. The filter returns `EPERM` for `unshare`, `setns`,
`mount`, `umount2`, `pivot_root`, `chroot` and `clone(CLONE_NEWUSER)`. It
returns `ENOSYS` for `clone3` and the new mount API. So a tool that starts
its own bubblewrap fails inside flatnix. Most such tools let you turn
their own sandbox off when an outer one exists. That is the place to fix
it. For the other case flatnix has one generic switch,
`allowUserNamespaces` (§5.10), off by default. It never looks at which tool
is running.

Even with user namespaces allowed, a nested bubblewrap that mounts a fresh
`/proc` could fail. bwrap's own `--proc` covers parts of `/proc` with
read-only mounts, and those are locked in a nested user namespace. The
kernel can then refuse a new procfs (`mount_too_revealing`). Some tools
have a "no proc" mode for containers for this reason. On the
nixos-unstable kernel of the VM tests, these work with
`allowUserNamespaces`: `unshare -U`, a nested `bwrap --ro-bind / / --dev
/dev`, and the same with `--proc /proc`. `vm-cli-grants` asserts it, so
the test fails if a kernel starts refusing it.

---------------------------------------------------------------------------
## 4. Threat model

### 4.1 Attacker and assets

As for GUI apps (architecture.md §1), the sandboxed program is untrusted.
Here that includes every command it runs and everything it downloads. It
also includes an adversary who controls its input, through a malicious
file in the project, a web page or a poisoned dependency. The launcher,
bwrap, the Nix configuration and the user's other processes are trusted.

The sandbox protects:

* the rest of the home directory: SSH and GPG keys, cloud and
  package-registry credentials, browser profiles, password stores, other
  repositories, shell start-up files
* the desktop session: session and system bus, display, clipboard, sound,
  keyring, portals
* host processes and other sandboxes' data
* the Nix store's integrity and the host's `/etc` and `/run`

### 4.2 What the tool gets by design

The tool needs these to work, so the sandbox does not protect them.

**The project, read-write.** The tool can read every file in it, including
untracked secrets such as `.env` files. It can delete or rewrite the
project, including git history. Keep a remote or a backup.

**Its private home.** This includes its auth token and the history of
every session. The history covers every project unless `homePerProject` is
set (§5.2).

**The network** when `network = true`. The project and the token are in
reach, so exfiltration is possible. The sandbox does not try to prevent
it. The host network namespace is shared, as with Flatpak's
`--share=network`. The tool can also reach:

* Services listening on the host's loopback, such as databases, dev servers
  and local model servers. `networkMode = "no-loopback"` closes the
  loopback (§5.7).
* Abstract Unix sockets of the host, for example an X11 server's. Landlock
  scoping (§5.12) closes these where the kernel has it.
* An X server that listens on TCP (`ssh -X` forwarding on
  `localhost:6010`). The launcher warns about it once per login session.
  See [security-tradeoffs.md 2.2](security-tradeoffs/02-display.md#22-x11-over-tcp).

**The terminal.** The tool writes to your terminal, so it can send escape
sequences: title, hyperlinks, and OSC 52 clipboard writes on terminals
that allow it. The seccomp filter blocks injecting input into the terminal
(`TIOCSTI`, `TIOCLINUX`).

### 4.3 Residual host escape: code you run later

The tool writes files that you, or programs on the host acting for you,
later run. This is the main residual risk. No sandbox around the tool can
close it.

Host programs run some project files implicitly. Git is the common case. The
repository's `config` (`core.fsmonitor`, `core.pager`, `core.sshCommand`,
filter and diff drivers, aliases) and `hooks/*` run commands. Often a shell
prompt triggers them, because it calls git on every `cd`. A coding agent does
the same with the hooks and MCP servers in its project settings.
`protectHostExecuted` (by default) and `projectReadOnly` (§5.4) make such
files read-only, but only the paths they name. Files the tool adds can still
get code run on the host. A list of paths cannot cover them. For example,
masking a missing `commondir` breaks git on the host, which then fails to read
it. The cases are:

* With a new `commondir` file, git loads the configuration and hooks of a
  directory the tool made. A new `.git/commondir` at the root or in a
  checkout directly below it is reported when the sandbox exits. The
  existing `commondir` of a linked worktree,
  `.git/worktrees/<name>/commondir`, is writable and not reported. So the
  tool can affect a worktree outside the project that it cannot even see.
  On its next `git status` that worktree runs the configuration of a
  directory the tool made inside the project.
* Git obeys a new `config.worktree` file if `extensions.worktreeConfig` is
  on.
* The tool can record a nested repository as a gitlink in the index. A
  plain `git status` in your checkout then runs `git status` in it, with
  its configuration.
* The configuration of a repository in a subdirectory runs when a git-aware
  prompt shows that directory. A new repository with a `.git` directly
  below the root is reported when the sandbox exits. A deeper one is not.
  Neither is a directory below the root that the tool turned into a bare
  repository (`HEAD`, `objects`, `refs`, `config`, no `.git`).
* A planted `rebase-merge/git-rebase-todo` with `exec` lines runs on `git
  rebase --continue`.
* In a superproject the submodules' git directories (`.git/modules/*`, with
  their `config` and `hooks`) and the submodules' `.git` files stay
  writable. `git status` in the superproject runs `git status` in each
  submodule. The default does not follow them, since a gitlink reaches the
  same trigger anyway.
* The entries apply at the root and in up to 32 directories directly below
  it (§5.4). A repository two levels down (`~/src/group/repo`) keeps a
  writable `.git/config` and `.git/hooks`. So does any of them when more
  than 32 directories below the root have something to protect. The
  launcher prints a notice in that second case. `projectRootMarkers` does
  not help when the root has no marker.
* The tool can create a missing default path, such as `.envrc`, `.git` or
  `.claude/settings.json` (§5.4). The launcher reports it when the sandbox
  exits, but a host program can run it before then.

Git's own `diff.ignoreSubmodules = dirty` stops the `git status` trigger
of the gitlink case, but not `git diff`. With `all`, a check with git 2.56
found `status`, `diff`, `diff HEAD` and `commit --dry-run` stopped. This
is a setting of your git. flatnix does not set it.

Build files, scripts, `.envrc` (direnv runs it on `cd`), a flake's
`shellHook`, editor task files and the code itself are ordinary project
files. Anything the tool changed there is code the tool wrote.

What to do:

* Review the diff before you run anything on the host.
* Read the lines the launcher prints at exit about paths that appeared.
* After a session, run git and builds on the project inside
  `flatnix-shell` (§5.11). Or inspect the repository directory and new
  nested repositories first.

`protectHostExecuted` and `projectReadOnly` are defence in depth. They are
not a boundary. They stop a tool that edits the well-known files, for
example through `pre-commit install`, `git config core.hooksPath` or a
prompt-injected "add this hook". They do not stop a tool that sets out to
get around them.

The same holds for a directory you bind read-write (`binds`, §5.5), such as
a tool's state directory in your real home. The tool can change files there
that a program on the host later runs or loads, such as hooks, plugins or a
settings file that defines commands. The bind's `readOnly` keeps the paths
you name read-only, with the rules and the limits of `projectReadOnly`. A
file the tool adds elsewhere in the directory is not covered. The launch is
refused if the sandbox could also write a `readOnly` path through the
project root or another writable mount (§5.5). The report marks every
read-write bind into a home directory (`~/`, `/home`, `/root`) with a
`CHECK`, with or without `readOnly`. It does the same for a writable home
grant in `permissions` (§6.1).

### 4.4 Grants that change the model

| Grant | What the tool can then do |
|---|---|
| `allowNixDaemon` | Build and realise arbitrary derivations through the host's daemon, fill the disk and read the whole `/nix/store`. The daemon is an exfiltration channel, because fixed-output derivations and substituters fetch from the network even with `network = false`. Fixed-output builds also run in the host's network namespace. Through them the tool can talk to services on the host's loopback (`127.0.0.1`) and to abstract sockets, and read the answers in the build log. This works even with `network = false` and is outside Landlock's scope (§5.9). Nix sandboxes builds only when the host's `nix.settings.sandbox` is `true`. With `"relaxed"` any client may opt out with `__noChroot`, and the NixOS module warns. The tool reaches the daemon as an untrusted client through a per-launch proxy. The grant is equivalent to root if your user is in `nix.settings.trusted-users` and you set `nixDaemonTrust = "inherit"` or your Nix lacks the proxy's feature. A trusted client can disable the build sandbox and add substituters. The module and the launcher warn (§5.9). |
| `allowSshAgent` | Use every key in your agent, for any host, for as long as it runs. The tool cannot read the keys. It can log in and sign, for example git commits and tags (`gpg.format = ssh`). Prefer an agent with only a deploy key, or confirm-on-use keys (`ssh-add -c`). The report marks it `CHECK`. |
| `allowUserNamespaces` | Create user, mount, pid and network namespaces. This exposes the kernel's user-namespace attack surface, historically a frequent source of local privilege escalations. It also uses a flatnix-only seccomp variant and not Flatpak's filter. That variant refuses netfilter configuration and io_uring. A tool that sets up a firewall in its own network namespace fails at that step, and one that requires io_uring fails. The tool cannot undo the outer sandbox's mounts, because they are locked in a nested namespace. |
| `portals` | Call xdg-desktop-portal interfaces as app `org.flatnix.cli.<name>` (open URLs, notifications, the file chooser). Each portal applies its own consent. |
| `permissions` | Anything a Flatpak finish-arg grants (§6.1), with the same meaning as for GUI apps. The report marks host-escape grants and runtime-directory grants with a `CHECK`. Host-escape grants are the names, sockets and paths that the GUI builder never takes from Flathub (security-tradeoffs.md §4.3). |

### 4.5 Invariants

The GUI invariants I1 to I8 hold for CLI sandboxes, with two scoped
changes:

* **I4** gains: "unless the profile has `cli.userNamespaces = true`. Then
  `--disable-userns` is omitted and the seccomp file is the flatnix-only
  `userns` variant (§5.10)".
* **I5** gains: "unless the profile has `cli.nixStore = "all"`. Then
  `/nix/store` is bound read-only as a whole (never `/nix/var` except a
  daemon socket with `cli.nixDaemon`)".

New invariants for cli profiles (profiles with a `cli` object):

| # | Invariant |
|---|---|
| C1 | The project root is never `/`, `$HOME` or an ancestor of it, `$XDG_RUNTIME_DIR`, `~/.var` or anything below `~/.var`. If `$HOME` is not your home directory in the user database, the same holds for that one. It is never a directory under `/nix`, `/proc`, `/sys`, `/dev`, `/run`, `/etc`, `/boot`, `/usr`, `/bin`, `/sbin`, `/lib`, `/lib32`, `/lib64`, `/efi` or `/root`. It is never a directory at, in or above `~/.local/share/flatnix/overrides` or Flatpak's user directory. It is never a directory every user can write (`/tmp`, `/var/tmp`) or one that directly holds such a directory (`/var`). Other programs keep sockets there, and a socket works across the network namespace. The check runs on the realpath, and on the directory the launcher opened once and binds by fd. A violation is exit 125 with a message naming the option to use. The root is also never chosen through a symbolic link that is not owned by root and leads out of the directory that holds it. This applies to the working directory as `$PWD` names it and to `--project DIR`, and is exit 125 too. |
| C2 | No session bus, system bus, a11y bus, Wayland, X11, PulseAudio, PipeWire, document portal, GPU device or host font or icon mount unless the profile grants it (`portals`, `permissions`). |
| C3 | A private home is mounted only into the sandboxes of its own entry. `~/.var/cli` is hidden (an empty tmpfs) in every other flatnix sandbox, GUI or CLI, that can see the home directory, as `~/.var/app` is. |
| C4 | Each `projectReadOnly` path is read-only, and so is each `protectHostExecuted` path that exists at launch. If a component on the way is not a directory, the first such component is read-only instead. A missing `projectReadOnly` path is an empty read-only directory, so the tool cannot create it. A missing `protectHostExecuted` path gets no mount. The directories above a protected path are mount points, so they cannot be renamed or replaced. Bind sources are opened below the project root without following a link. A symbolic link on the way is exit 125 for both options. Only listed paths are covered (§4.3). The `readOnly` paths of a read-write `binds` entry get the same treatment below the bind's source, which is opened once and bound by fd (§5.5). A read-write bind or grant that shows the project again gets the project's read-only paths too (§5.5). |
| C5 | The environment is the host allowlist of architecture.md §6.6 plus the terminal allowlist (§5.6) plus only the names the user lists. No `SSH_AUTH_SOCK`, `DBUS_*`, `DISPLAY`, `WAYLAND_DISPLAY`, `NIX_*` or `PATH` from the host unless granted. With `allowNixDaemon`, `NIX_PATH` holds only what §5.9 lets through. |

---------------------------------------------------------------------------
## 5. Design

### 5.1 From option to sandbox

A cli profile is an ordinary flatnix profile with an extra top-level `cli`
object (§6.2). The launcher, the bwrap argv order, the instance directory,
`/.flatpak-info`, the seccomp filter and the supervisor are the same. The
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

The app ID is `org.flatnix.cli.<name>`. `<name>` (the option key) must
match `^[A-Za-z_][A-Za-z0-9_-]{0,63}$`. The dash is allowed because it is
the last ID element. The ID is used where every flatnix ID is: the
instance directory, `flatpak ps`, the systemd scope, the per-app `tmp`, and
the portal identity when `portals` is set. It never collides with a
Flathub ID.

The Flatpak identity stays (`/.flatpak-info`, `container=flatpak`,
`FLATPAK_ID`). A tool that detects Flatpak and calls `flatpak-spawn
--host` fails closed. Without `portals` there is no session bus. With
`portals` the proxy does not allow `org.freedesktop.Flatpak`.

### 5.2 Private home

* The path is `~/.var/cli/<name>` (mode 0700). The launcher creates it
  with the `mkdir_open_beneath` helper (no symlink following), like
  `~/.var/app/<appId>`.
* Inside the sandbox it is bound at its real path and is `$HOME`. The
  synthesised `/etc/passwd` names it as the home directory, so tools that
  use `getpwuid()` instead of `$HOME` agree. `XDG_CONFIG_HOME`,
  `XDG_DATA_HOME`, `XDG_CACHE_HOME` and `XDG_STATE_HOME` are the XDG
  defaults below it (`.config`, `.local/share`, `.cache`, `.local/state`).
  The tool behaves as in a fresh home. `HOST_XDG_*_HOME` are not set.
* The real `$HOME` is the usual empty tmpfs (architecture.md §6.3). The
  private home, the project and the read-only project paths are mounted at
  their real paths on top of it. Their mount points are in that tmpfs. A bind
  to a path below the private home needs a file or directory there on the host
  (§9.4).
* `~/.var/app` is not created and `/var/{cache,data,config,tmp}` are not
  bound. They are Flatpak app conventions.
* With `homePerProject = true` the home is
  `~/.var/cli/<name>/by-project/<16 hex digits of sha256(project realpath)>-<basename>`.
  In the basename, characters other than ASCII letters, digits, `.`, `_`
  and `-` are replaced by `_`. It is cut to 32 characters and leading dots
  are removed. Each project then has its own state and history. A prompt
  injected in one project cannot read another project's transcripts. You
  have to log in once per project, because flatnix cannot split the token
  from the history without knowing the tool.

To log in, the tool runs its usual flow inside the sandbox. A device-code
flow works with `network`. A browser flow with a `127.0.0.1` callback also
works with `network`, because the host network namespace is shared. Copy
the URL into your browser, or set `portals = true` so that `xdg-open`
opens it through the OpenURI portal. An API key can come from your
environment (`envPassthrough`) or a file in the private home.

### 5.3 Project directory

`projectDir` selects the project root. The working directory selects
nothing else.

| Value | Project root |
|---|---|
| `"cwd"` (default) | `realpath(cwd)`. With `projectRootMarkers` it is the nearest ancestor (itself included) that has an entry with one of those names, of any type, by `lstat`. If there is none, it is the working directory, with a one-line notice on stderr. |
| an absolute path | that path (realpath), whatever the working directory |

`projectRootMarkers` (list of file names, default `[ ]`) describes your
projects, for example `[ ".git" ]` or `[ "flake.nix" ]`. The launcher
attaches no meaning to the names.

`flatnix-run --project DIR` (used by `flatnix-shell DIR`) overrides it for
one launch. The caller is trusted, so this is not a privilege. C1 still
applies.

#### Planted links

The tool can create symbolic links in its project. Say it makes `notes` a
link to `~/.ssh`. If you later work in `notes`, `realpath(cwd)` would make
`~/.ssh` the next project. So the launcher checks whether `$PWD` names the
working directory (same inode) through a link. It refuses to start (exit
125) if the link is not owned by root and leads out of the directory that
holds it. The message says to `cd` to the real path or to name the project.
`--project DIR` gets the same check on `DIR`.

A link that stays inside its directory (`docs -> real-docs`) is accepted.
So are system links owned by root, such as a symlinked `/home`. A
convenience link of your own that leads elsewhere (`~/src -> /data/src`)
is refused too. Use the real path.

The check needs `$PWD`. A shell that resolves links on `cd` (`set -P`, or
zsh's `chase_links`) sets `$PWD` to the real path. There a planted link
goes unnoticed if it leads to a directory C1 does not refuse. Look where
you `cd` in a project a tool has written.

#### Opening and binding the root

1. The launcher opens the root once (`O_PATH`) and checks that the kernel
   names the opened directory exactly like the chosen root. Without this,
   another running sandbox that can write the root's parent could swap the
   directory for a link to `$HOME`. It could do so between the checks and
   bwrap's mount. An example is a sandbox started in `~/src/mono` while the
   next one starts in `~/src/mono/pkg`. A swap is exit 125. A swap after
   the open changes nothing, because the fd is what is bound.
2. The launcher runs the C1 check on that directory (§4.5). Two common
   refusals:
   * A home directory that itself has a root marker resolves to `$HOME`.
     This happens with a home directory kept in git and
     `projectRootMarkers = [ ".git" ]`. The message names
     `projectRootMarkers`, `projectDir` and `flatnix-shell DIR`.
   * `cd /tmp` and then starting the tool is refused. The shared temporary
     directory holds other programs' sockets, such as a terminal
     multiplexer's or an X server's. A sandbox that can connect to them
     can run commands on the host, even with `network = false`. Use a
     directory of your own below it (`/tmp/scratch`).

   The second check goes by the directory's mode and not by a list of
   paths. A project directory that merely contains sockets, such as a
   database's, is accepted. That is your own choice of project.
3. It passes `--bind-fd <fd> <root>` (step M, after the home tmpfs and the
   private home), from the fd of step 1.
4. It passes `--chdir <realpath(cwd)>` if the working directory is inside
   the root, else `--chdir <root>`. flatnix does not rely on bwrap's
   implicit "chdir to the old working directory, else `$HOME`".

### 5.4 Read-only project paths

Two options name project-relative paths that are made read-only.

`protectHostExecuted` names files that host programs run or obey by
themselves. The default is the list in `lib/cli-host-executed.nix` (§2, [Files
your host runs by
itself](#files-your-host-runs-by-itself-protecthostexecuted)). Only paths that
exist at launch are protected. A missing one gets no mount and is checked
again at exit (below). You can shorten the list or set `[ ]`. The report then
flags the entry (`CHECK: host-executed paths writable: …`). There is no
warning, because turning the documented default off is your choice.

`projectReadOnly` (default `[ ]`) names further paths of your own, such as
a `mise.toml` the shell trusts or the directory `core.hooksPath` names. A
missing one is masked, so the tool cannot create it.

The builder passes them to the profile as `project.readOnlyIfPresent` and
`project.readOnly`. The launcher knows no names. For each entry it walks
the path from the root (C4):

* If the path exists, it is bound read-only at itself. If a component on
  the way is a file and not a directory, that file is bound read-only
  instead. In a linked worktree or a submodule checkout, `.git` is a file.
  There `.git/config` protects the `.git` file, and the tool cannot point
  it at a git directory of its own. The git directory it names is outside
  the project there and not visible at all (§9.2).
* If a component cannot be checked, the launch is refused (exit 125) with
  the path and the directory's mode, for both options. This is when a
  directory on the way is not searchable (`EACCES`), or on any error other
  than "does not exist". Otherwise a tool could `chmod 000 .git` in one
  session and have the next one start without any `.git` protection.
* If a component is missing, it depends on the option. For
  `projectReadOnly` the first missing one gets an empty read-only directory
  (`--tmpfs` followed by `--remount-ro`). Neither it nor anything below it
  can be created. For `protectHostExecuted` the entry is skipped, with no
  mount even for the directories above it. Its first missing component is
  checked again at exit.
* If a symbolic link is on the way, the launch is refused (exit 125), for
  both options. The path cannot be protected, and a launch that silently
  left it writable would fail open. For a `protectHostExecuted` entry the
  message says that a tool, maybe a sandboxed one, may have planted the
  link. It asks you to check and remove it. For a link of your own it then
  names the entries that lead through it, which you can drop.

Every directory above a protected path is bound read-write at itself. That
changes nothing about access but makes it a mount point. The tool cannot
rename it (`EBUSY`) and put a directory of its own in its place. A file
cannot be renamed into or out of it either (`EXDEV`), because `rename` does
not cross mounts.

Bind sources are file descriptors (`--ro-bind-fd`, `--bind-fd`). The
launcher opens them below the project root, component by component with
`O_NOFOLLOW`. A link swapped in after the check cannot redirect a bind. Before
the tool runs, the launcher also checks that each of these mounts is in its place
([architecture.md §6.3](architecture.md#63-bwrap-argv-canonical-order)).

A path below a read-only entry is never bound read-write again. A path in
both lists is masked when missing.

In a git checkout with the default list, objects, refs and the index stay
writable, so commits work. The configuration and hooks are read-only, and
`.git` cannot be renamed. Git commands that write the configuration fail
inside: `git config`, `git remote add`, setting an upstream branch, `git
submodule init`.

A git directory inside the project that a `.git` file names is not covered.
Its `config` and `hooks` stay writable, and no notice is printed, because
the launcher parses no file. [Files your host runs by
itself](#files-your-host-runs-by-itself-protecthostexecuted) lists the
layouts and what to add to `projectReadOnly`.

Missing defaults are not masked, because bubblewrap needs a mount point
and creates it in the project on the host. It stays there, since removing
it would lift the mask of another sandbox on the same project (§9.4). That
would cause these problems:

* An empty `.git` directory in every project a tool ever ran in would look
  like a repository root to editors and to `projectRootMarkers`. It would
  also block `git init` inside.
* An empty `.envrc` directory or file makes direnv complain on every `cd`.

A new `.envrc` still needs `direnv allow`, unless the directory is trusted
by prefix. A new repository is like any repository the tool creates
(§4.3). If you want a missing path blocked, list it in `projectReadOnly`
and accept the mount point.

#### Directories directly below the root

The root may be a directory of checkouts, or a repository may hold another
one. The launcher reads the root once (`readdir`, no link followed). It looks
in each directory there for the first component of each `protectHostExecuted`
entry (`.git`, `.envrc`, `.claude`, `.mcp.json` and others by default). A
directory that has one gets every entry below it, as the root does
(`repo/.git/config`, `repo/.git/hooks`, `repo/.envrc`, ...). It is the same
list with a prefix, so the launcher needs to know no names. The walk is the
same too. Only existing paths count, so nothing is created on the host, and a
symbolic link refuses the launch.

A directory there that cannot be searched refuses the launch if you own
it, because the tool could have made it so. Otherwise it is skipped.
Examples are `lost+found` and another user's directory, which the tool
cannot write either. The root's own `.git`, `.envrc` and the like are
paths of the list. They do not count as directories below the root and are
not looked into.

A root that cannot be listed refuses the launch (exit 125) with the root's
mode, whoever owns it. That is the case if `readdir` fails, or if checking
an entry in the root fails with any error but "does not exist". The tool
owns the root and can `chmod 0300` it. A root that can be searched but not
read still lets host git into `repo/.git`. Without the refusal, a later
session would leave every repository below the root writable and say
nothing.

At most 32 directories are covered. The launcher holds an open file descriptor
for every bind until it starts bubblewrap, and raises its limit of open files
for that. Each directory adds up to 34 with the default list: the directory,
`.git`, `.claude`, `.cursor` and `.github`, and one per entry that exists. A
repository without agent files adds four or five as before. In the worst case
that is about 3300 of the 9000 arguments bubblewrap takes. A directory in
which no entry exists, such as one with a `.github` that holds only workflows,
costs no mount and does not count. With more than 32, none of them is covered.
The launcher then prints a notice naming them (the first three, then a count),
whatever the root has. A directory whose name is not valid UTF-8 is never
covered and is named in the same notice. A tool can create directories with
`.git` or `.envrc` to push the count over 32. The session that created them
reports them at exit, and every later launch prints the notice. To avoid the
limit, start the tool inside a repository, which makes that repository the
project.

The costs are:

* One `readdir` of the root, one `lstat` per entry there, and in each
  directory one per first component of the list (13 by default). This runs at
  launch and again for the check at exit (below). A root with very many
  entries, such as a large flat data directory, pays it twice.
* Up to 34 more binds per covered directory.
* The covered directories and the directories above an entry in them, such as
  `.git`, become mount points. The tool
  cannot rename or delete them (`EBUSY`), rename files between them
  (`EXDEV`) or run `git config` in them.

#### The check at exit

The launcher waits for the sandbox (§5.13), so it can look at the project
again when the sandbox has exited. At launch it records two things:

* For each missing `protectHostExecuted` path, `project_read_only` records
  its first missing component. That is `.git` when there is no `.git`, and
  `.git/commondir` when `.git` exists without it.
* It records which `<dir>/<first component>` exist directly below the
  root, from the same `readdir` that chose the directories to protect.

After the sandbox has exited, it runs `lstat` on the recorded paths again,
without following links, and reads the root once more. It does this for an
exit code and for a signal that killed the sandbox. It prints one line on
stderr for each path that exists now, at most eight and then a count. The
rules are:

* A new directory on the way to an entry (`.claude` for
  `.claude/settings.json`) is reported only if an entry exists in it. The
  line names the entries.
* A `.git` file (`gitdir: ...`) or a dangling link is reported like a
  `.git` directory.
* A path that cannot be checked is reported with the error. This is when
  `lstat` fails with anything but "does not exist", because a directory on
  the way was made unsearchable. A tool could hide a path it created that
  way.
* If the root cannot be listed at exit, the first line says so, with the
  error.
* A directory on the way to a recorded path that is no longer a directory
  is reported as replaced. An example is a `.git` directory without any of
  the entries, which is no mount point, replaced by a `gitdir:` file.
* A path at or below a masked `projectReadOnly` path is not reported.
  bubblewrap created the mask's mount point, and the tool cannot write
  below it.

Names in these lines and in the notice at launch are escaped, so a name
the tool chose cannot hide or forge lines. Control and bidirectional
formatting characters appear as `\u{1b}` or `\n`, and bytes that are not
UTF-8 as `\xff`. When stderr is a terminal, the launcher resets its
attributes before the lines.

This is detection and not a boundary. [Files your host runs by
itself](#files-your-host-runs-by-itself-protecthostexecuted) lists its
limits.

It does not cover repositories deeper below the root or files the tool adds
elsewhere, such as a gitlink or a `commondir` in `.git/worktrees`. §4.3
lists them.

### 5.5 Base context, sockets and buses

The base context is empty: no `shared`, `sockets`, `devices`, `features`
or `filesystems`. The CLI options become context layers. Then your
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
  policy)
* the system-bus proxy (only with a `systemBus` policy)
* the a11y proxy (never)
* the document portal mount (only with `portals`)
* fonts, icon farms and GPU host closures (only with a display socket or
  `devices=dri`)

Without a session bus, `DBUS_SESSION_BUS_ADDRESS` is absent.
`/.flatpak-info` gets `[Instance] session-bus-proxy` only when a proxy
runs.

#### `binds`

A bind is `{ src; dest ? null; mode ? "ro"; optional ? false; create ?
false; readOnly ? [ ]; }`. In `src`, `~` is your real home. In `dest`, `~`
is the sandbox's private home. `dest` defaults to `src`, with `~` as the
private home. A `src` is refused:

* At, under or above a path that `extraBinds` refuses (architecture.md
  §6.11). These are `/run/dbus` (the raw system bus), `/run/systemd`,
  `/run/flatpak`, `/proc`, `/nix/var` (Nix's state, the daemon socket)
  and `/tmp/.X11-unix` (the raw X11 sockets). So `/tmp` and `/` are
  refused too.
* In the runtime directory, at the runtime directory itself or above it
  (`/run`, `/run/user`). That would show every host socket there and
  flatnix's own state. `/nix` is refused as well.
* At or above `$HOME`, or in `~/.var` (the data of the sandboxes). If
  `$HOME` is not your home directory in the user database, the same holds for
  that one.
* In `~/.local/share/flatnix/overrides`. A bind of a parent of it (such
  as `~/.local/share`) is allowed, but the directory is masked at the
  bind's destination. For a read-write bind the directories between are
  pinned so that the tool cannot rename them (roadmap-v2.md §5). Flatpak's
  user directory `~/.local/share/flatpak` is masked the same way. To give a
  tool that directory, bind it by its own path, after the bind of a parent. A
  later bind covers an earlier one.
* Read-write, when one of these two directories or a directory above it is a
  symbolic link in the bind. A link cannot be masked. Use a bind mount instead.
  The other end of a bind mount, such as a path in `/persist`, is not masked
  ([security-tradeoffs.md 6.12](security-tradeoffs/06-host-exposure.md#612-flatpaks-directory-is-hidden-below-broader-grants)).

These rules apply in any spelling (`/var/run/dbus`, `//tmp/.X11-unix`).
The module type and the builder check the path as written. They refuse
`~/`, `~/.var/…` and `/`, but they cannot know where `$HOME` is. `/home` or
an absolute spelling of your home passes them. The launcher checks every
rule again on the resolved path, with the real `$HOME`, before it creates
a missing source (`create`). The symlinks of a read-only bind may lead into
the store, as in a NixOS `environment.etc` directory. The sandbox then gets
those store paths with their closures, as for `extraBinds`.

Use `{ src = "~/.ssh/known_hosts"; }` for `git push` over SSH and
`{ src = "~/.gitconfig"; optional = true; }` for your git identity. The
tool can read a bound configuration file, including any token in it (an
`http.extraHeader`, a credential helper's arguments). Commit signing needs
the agent socket (`allowSshAgent`, or `permissions = [
"--socket=gpg-agent" ]`).

#### Read-only paths in a read-write bind (`readOnly`)

You may bind a tool's state directory from the real home read-write, to
share it with the same tool run outside the sandbox. Programs on the host
may later run or load some files in it, such as hooks, plugins or a
settings file that defines commands. `readOnly` lists paths relative to
`src` that stay read-only:

```nix
binds = [ {
  src = "~/.config/some-tool";
  mode = "rw";
  readOnly = [ "hooks" "plugins" "settings.json" ];
} ];
```

The launcher applies the walk of `projectReadOnly` (§5.4) below the bind's
source, with the mounts at the bind's destination:

* The path is bound read-only, or the first component on the way that is
  not a directory.
* A missing one is masked by an empty read-only directory, so the tool
  cannot create it.
* The directories above it are mount points that cannot be renamed.
* A symbolic link on the way refuses the launch (exit 125).

The source is opened once (`O_PATH`, checked to be the directory that was
resolved) and bound by fd. Every read-only path is opened below that fd
without following a link. So the bind and its protection are the same
directory even if another running sandbox swaps a component. As in the
project, the mask of a missing path stays on the host as an empty
directory in `src` (§9.4). If a host program expects a file there, create
the file before the first launch.

`readOnly` needs `mode = "rw"` and a directory as `src`. The builder and
the launcher refuse anything else. There is no default list, because
flatnix does not know where any tool keeps what.

The protection mounts exist only below the bind's destination. If the same
host directory is also writable through another mount, the path would stay
writable there, so the launcher refuses to start (exit 125). That is the
case for a `readOnly` path (at its host path below the source's realpath)
that is:

* at, above or below the project root, which is bound read-write at its
  real path (a tool started in `src` or in a directory above it)
* below another read-write bind's source (a later bind of a parent
  directory would also cover this bind's destination)
* below a read-write `extraBinds` source or a read-write filesystem grant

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

A CLI sandbox gets the `/etc` that flatnix synthesises for every sandbox:
`passwd`, `group`, `nsswitch.conf`, `machine-id`, the time zone, the CA
bundle and the resolver files (architecture.md §6.3 B). It also gets
`/etc/hostname`, written from `uname()`'s node name. The UTS namespace is
not unshared (as in Flatpak), so `uname -n` and `hostname` show the host
name anyway. Tools that read the file, such as shell prompts, see the same
name. GUI sandboxes do not get the file, as in Flatpak. The Nix
configuration comes with `allowNixDaemon` (§5.9).

A `binds` entry can add a file or directory below `/etc`, such as the rules
an administrator set for a tool. On NixOS these are links into `/etc/static`
and from there into the store, which the sandbox does not have. So the
launcher walks the directory and binds each file from where its links lead,
as it does for `/etc/nix`. The store paths of the files come with their
closures. A rule can then name a program in the store.

* The bind is read-only. `mode = "rw"` refuses the launch, and the tool
  cannot add a file to the directory.
* Only root may be able to change the source. The launcher checks the owner
  and the mode of every directory, link and file on the way, also of those
  that links lead through. If somebody else can change one of them, in a
  bound directory too, the launch is refused (exit 125) and the message names
  the path.
* Files that not every user can read stay out, and so do directories that
  not every user can list. The launcher says so if you can read them on the
  host. Otherwise the tool could not read them there either, and only
  `FLATNIX_DEBUG` shows them. A bind that names such a file itself is refused.
* A directory may hold up to 256 files and directories, at most 8 levels deep.
  Name single files if it has more.

These destinations stay reserved, each with everything below it:

* What flatnix sets up itself: `alsa`, `asound.conf`, `fonts`, `gai.conf`,
  `glib-2.0`, `group`, `host.conf`, `hostname`, `hosts`, `ld.so.cache`,
  `ld.so.conf`, `localtime`, `machine-id`, `nix`, `nsswitch.conf`,
  `os-release`, `passwd`, `pkcs11`, `pki/tls/certs`, `resolv.conf`, `ssl`,
  `timezone` and `zoneinfo`.
* `/etc` as a whole and `/etc/static`.
* `shadow`, `gshadow`, the backup copies of the user database, `sudoers`,
  `sudoers.d` and the host keys in `ssh`. They are also left out of a bound
  directory, whatever their mode.

### 5.6 Environment

The environment is built as for GUI apps (architecture.md §6.6: allowlist,
then defaults, then context `[Environment]`, then flatnix variables). Cli
mode has these rules:

* `HOME` and `XDG_*_HOME` are the private home (§5.2). `SHELL` is the
  profile's shell (§5.11). For `PATH` see §5.8.
* **Terminal allowlist**, in addition to the host allowlist: `COLUMNS`,
  `LINES`, `TERM_PROGRAM`, `TERM_PROGRAM_VERSION`, `COLORFGBG`,
  `NO_COLOR`, `FORCE_COLOR`, `CLICOLOR`, `CLICOLOR_FORCE`. Many terminals
  and programs share these conventions, and TUIs read them to choose
  colours and key handling. Variables of one terminal or library are not
  passed. Add them with `envPassthrough`.
* **Terminal database.** On NixOS, `TERMINFO_DIRS` and `TERMINFO` point
  into profiles (`/run/current-system/sw/share/terminfo`) that the sandbox
  does not have. A TUI under a less common `$TERM` would fail with
  "unknown terminal". The launcher walks those directories like an icon
  farm (architecture.md §6.4). Only `<package>/share/terminfo` of each
  link target is bound read-only, and `TERMINFO_DIRS` is rewritten to
  them. A `TERMINFO` directory is bound read-only at its path only when it
  is in the store. Elsewhere it is dropped, because it could be a
  directory the tool writes.
* `envPassthrough` (names) and `env` (fixed values, `null` unsets) work as
  for apps. The tool can see a passed-through secret. The secret is also in
  the instance's `run-environ` on the host (mode 0400, as in Flatpak).

### 5.7 Network

`network = false` (default) is `--unshare-net`, loopback only. Neither
login nor the vendor's API works then. It is for offline tools and for
`flatnix-shell`.

`network = true` is Flatpak's `--share=network`. The tool gets the host
network namespace, with DNS from the session helper's monitor or the host
`resolv.conf` (architecture.md §6.3 B). §4.2 lists what that exposes.

`networkMode` needs `network = true`. `null` (the default) and `"host"`
mean the host's namespace. The other two values give the sandbox a private
network namespace connected through `pasta`, exactly as
`apps.<name>.network` does for apps ([security-tradeoffs
6.5](security-tradeoffs/06-host-exposure.md#65-network-control-a-private-namespace-through-pasta)):

* `"no-loopback"` gives the internet and the LAN. The tool cannot reach
  the host's abstract Unix sockets or its loopback (`127.0.0.1`, `::1`),
  where local databases, development servers, admin interfaces and
  debugging ports listen. No port of the tool is reachable from outside.
* `"no-lan"` also removes private, link-local, shared-address and multicast
  destinations. The networks the host's interfaces are on when the tool
  starts are removed too. Examples are a public IPv4 subnet and the global
  IPv6 `/64` of the home network. A network the host joins later (a VPN) is
  not covered until the next launch.

```nix
security.flatnix.cli.agent = { package = pkgs.my-agent; network = true; networkMode = "no-lan"; };
```

These things break:

* Logins through a browser callback on `127.0.0.1` (§3.1). Use a device
  code, or keep the default for the login.
* Anything the tool should reach on the host or the LAN, such as a local
  model server or registry.

`networkMode` without `network = true` is an evaluation error. `"no-lan"`
is recommended for a coding agent that needs only its vendor's API and
package registries.

### 5.8 Tools on `PATH`

`PATH` inside starts with the package's `bin` directories. They hold the
original programs, so a program can call its siblings. Then come each
`extraPackages` entry's `bin`, the shell, `coreutils` and `bash`.
Everything on it is in the closure, as for GUI apps.

* `extraPackages` (build time) is how a tool gets `git`, `rg` or a
  compiler. You choose them.
* `inheritPath = true` (default `false`) also keeps the caller's `PATH`
  entries that resolve into `/nix/store`. That is a `nix develop` or `nix
  shell` environment, never a profile such as `/run/current-system/sw`.
  Their closures are bound read-only, through the host-closure machinery
  and its cache (architecture.md §6.4). The devshell's other variables pass
  only through `envPassthrough`. With `nixStore = "all"` no closure
  computation is needed.
* `nixStore = "all"` binds `/nix/store` read-only as a whole (the I5
  change), so any store path you name is reachable. It costs one mount
  instead of thousands. The tool can list everything in the store.

### 5.9 Nix daemon (`allowNixDaemon`)

Off by default. When on:

* `nixStore` is forced to `"all"`. Anything the daemon builds lands in
  `/nix/store` and must be visible.
* A daemon socket is bound read-only at
  `/nix/var/nix/daemon-socket/socket`. A socket on a read-only mount still
  accepts `connect`, as Wayland and PulseAudio sockets do in Flatpak. By
  default it is the socket of an untrusted proxy (below). With
  `nixDaemonTrust = "inherit"` it is the host daemon's own.
* `NIX_REMOTE=daemon` and `NIX_PATH` are set, the host's Nix configuration
  is bound (below), and the module adds `config.nix.package` to `extraPackages`.
* `nix develop`, `nix build` and `nix-shell` then work from inside, and
  the devshell's `shellHook` runs inside the sandbox.

#### Trust (`nixDaemonTrust`)

A trusted client (a user in `trusted-users`) has what root has. The daemon
accepts its restricted settings (`sandbox`, `substituters`, `builders` and
others), imports paths without a trusted signature, and builds
input-addressed derivations sent directly. A tool that connects with that
trust is equivalent to root. Many users are trusted, for remote deployment
or extra caches. So the default makes the tool an untrusted client whoever
runs it.

**`"untrusted"` (default).** At each launch the launcher starts `nix
daemon --force-untrusted` from the entry's Nix package. This needs Nix's
experimental feature `daemon-trust-override`. The proxy listens on a
socket in the instance's private directory
(`$XDG_RUNTIME_DIR/.flatpak/<instance>-private/nix-daemon`), and the
sandbox gets that socket. Nix applies every trusted-only check in the
proxy and then forwards the connection to the host's daemon. A restricted
setting is ignored with a warning, an unsigned import is refused, and `nix
store info --json` inside reports `"trusted": false`.

Normal use works as before: evaluating, building from derivation files,
substituting from the daemon's own substituters, adding files to the
store, `nix path-info`. What needs a trusted client stops working. Most
often that is a flake whose `nixConfig` sets `extra-substituters` and
`extra-trusted-public-keys` (a Cachix cache). The daemon ignores them, and
Nix builds from source what it would have downloaded. Add such caches to
the host's `nix.settings.substituters` (or `trusted-substituters`) and
`trusted-public-keys`.

**`"inherit"`.** The sandbox gets the host daemon's socket itself, with
your own trust.

The proxy runs in a bubblewrap sandbox of its own. Every namespace is
unshared, with no further user namespace inside. It gets the store and the
host daemon's socket directory read-only, its own socket directory, a
private `/tmp` and a clean environment.

Its Nix configuration is the host's only, from the files of `/etc/nix`
that the tool's sandbox gets (below). It never reads yours.
`NIX_USER_CONF_FILES` is empty and `NIX_CONFIG` is not set. The proxy
forwards its own settings to the daemon as a trusted client, so a user
setting such as `sandbox = false` must not reach it. The host's settings
are the daemon's own. They decide which of the tool's substituters the
proxy accepts, as the daemon would for an untrusted client. This assumes
that the daemon runs with `/etc/nix` as its configuration, as on NixOS. The
tool's connections get the values of `/etc/nix` from the proxy even if the
daemon runs with others. That happens if its service environment sets
`NIX_CONF_DIR` or `NIX_CONFIG`, or if it was not restarted after `/etc/nix`
changed.

The proxy is in a process group of its own, so a signal to your terminal's
group does not end it under the tool. The launcher kills it when the
sandbox exits. It also dies with the launcher (`--die-with-parent` and the
parent-death signal), together with the per-connection workers in its pid
namespace.

The wrapper build checks the entry's Nix. It runs the handshake against
`nix daemon --stdio --force-untrusted` on a dummy store and expects the
answer "not trusted". There are three other outcomes:

* The Nix refuses the command or answers otherwise. It is an older version
  or an implementation without the feature. The entry gets the host's
  socket directly, and the build log says so.
* The check says nothing about the feature, so the build fails. This
  happens if there is no answer within 120 seconds or if Nix dies of a
  signal. It also happens if Nix cannot run on the build machine (a cross
  build). Build again, or build with a Nix that runs on the build machine.
* There is no Nix package to check (`lib.wrapCli` without `nixPackage`).
  The sandbox gets the host's socket and the build log says so.

At launch, the launcher waits for the proxy's socket and does the same
handshake there. The launch stops with an error if the proxy does not
start within 20 seconds or answers anything other than "not trusted". It
never falls back to the host's socket. The error says what to check:

* that the host's `nix-daemon` runs
* that bubblewrap can create the proxy's namespaces
* `FLATNIX_DEBUG=1` for the proxy's command line and errors

Neither error suggests `nixDaemonTrust = "inherit"`. For a user in
`trusted-users` that is root-equivalent, so it is no fix for a failed
launch.

On some hosts bubblewrap cannot set up the proxy's user and network
namespaces and reports `setting up uid map` or `loopback: Failed
RTM_NEWADDR`. Every launch stops this way there. Such a host usually
cannot run the tool's sandbox either.

The sandbox gets the host's socket directly with `"inherit"`, with a Nix
without the feature, or with `lib.wrapCli` without `nixPackage`. The
launcher then asks the daemon whether you are trusted before the sandbox
starts. It uses the protocol's handshake: magic, protocol version, client
version 1.37, no CPU affinity, no reserved space, then the daemon's version
string and its trust word. If the daemon says "trusted", each launch
prints:

```
allowNixDaemon: you are a trusted Nix user. This tool has root-equivalent access through the daemon
```

A daemon that does not answer only gets a `FLATNIX_DEBUG` line. The
launcher reads the whole handshake before it hangs up, so the check leaves
no error in the daemon's log.

The proxy does not change two things. With `nix.settings.sandbox =
"relaxed"` the daemon honours `__noChroot` for untrusted clients too. And
fixed-output builds still reach the host's loopback (below). The trade-off
is in
[security-tradeoffs.md 8.2](security-tradeoffs/08-cli-sandboxes.md#82-allownixdaemon).

#### The host's Nix configuration

Each entry directly in `/etc/nix` whose resolved target is a regular file
every user can read is bound read-only at `/etc/nix/<name>`, from that
target. "Can read" includes the directories above the target, which every user
must be able to search. So `nix` inside reads the same `nix.conf` as on the
host, with its `experimental-features` and substituters. The files are bound one
by one, because on NixOS `/etc/nix/nix.conf`, `registry.json` and `machines` are
links into `/etc/static`. The sandbox does not have that directory, and it
stays a reserved destination for `binds`. Binding `/etc/nix` as a whole
would leave the links dangling. A bind below `/etc` works the same way (§5.5)
but also checks who can change the files.

On NixOS the generated files are in the store, which the sandbox sees as
a whole anyway, so they disclose nothing new. Anything written directly in
a world-readable `nix.conf` is visible inside. An example is
`access-tokens`, which a non-NixOS host may keep in a plain 0644
`/etc/nix/nix.conf`. Keep secrets in a file only some users can read and
pull it in with `!include`.

These are left out:

* Files only some users can read, which is how credentials are kept: a
  `netrc` of mode 0600 or 0640, a signing key, a secret managed outside
  the store. The same goes for a file in a directory that others cannot
  search, whatever its own mode, such as a link into a home directory of mode
  0700. On the host the client only reads such a file when your user may. The
  daemon (root) reads its own `netrc-file` for substitution either way.
* Directories.
* Files outside `/etc/nix` that `nix.conf` includes.

A file left out is absent inside. Pull it in with `!include`, which skips a
missing file. A plain `include` of a missing file makes `nix` fail inside
the sandbox. With `FLATNIX_DEBUG` the launcher reports what it left out.

The launcher warns at each launch if you can read `nix.conf` and it is left
out, because Nix then runs inside without the host's settings. It also warns
for any other file that is left out only because of a directory above it. The
message names the directory or file and its mode. Keep the file where every
user can read it, for example `/etc/nix/nix.conf` itself, or give the tool the
settings it needs with `env.NIX_CONFIG`. With the daemon proxy the same files
are left out for the proxy.

To give the tool a credentials file, bind it to a path of the private home
and name it there. The tool can then read it, like any bound file:

```nix
binds = [ { src = "/run/secrets/nix-netrc"; dest = "~/.config/nix/netrc"; } ];
env.NIX_CONFIG = "netrc-file = <private home>/.config/nix/netrc";
```

The private home's `~/.config/nix/nix.conf` is the tool's own user
configuration, as on the host.

#### The search path (`NIX_PATH`)

`nix-shell -p` and `<nixpkgs>` look nixpkgs up in `NIX_PATH`. The launcher
sets it from the host's value, entry by entry:

| Entry on the host | Inside |
|---|---|
| a path that leads into `/nix/store`, such as a channel in your home directory or in `/nix/var/nix/profiles` | the store path it leads to. The sandbox has the store, but not those directories |
| `flake:NAME`, `flake:NAME/REF`, `channel:NAME` | the same. Nix looks a flake name up in the registry, which comes from the host's `/etc/nix/registry.json` |
| any other path or URL | left out. It could name a private directory or hold a token, and the sandbox does not have the path |

If no entry for `nixpkgs` is left, `nixpkgs=flake:nixpkgs` is added at the
end. So on a NixOS system built from a flake and on one with channels, the
tool gets the host's own nixpkgs, also without `network`. In other cases Nix
downloads what the registry names. That needs `network` and the experimental
feature `flakes`.

* If `NIX_PATH` is empty on the host, it is empty inside. The host has no
  search path then either.
* If it is unset, a `nix-path` in the host's `/etc/nix` applies inside as it
  does on the host, and the launcher sets nothing. Without one it uses root's
  channels and `nixpkgs=flake:nixpkgs`.
* The launcher does not read `NIX_CONFIG` or your own
  `~/.config/nix/nix.conf`. Both can hold access tokens. A `nix-path` that you
  set there does not reach the tool.
* `NIX_PATH` wins over a `nix-path` in the tool's own `nix.conf` and over
  channels it added in its private home.

The value never widens the sandbox. It binds nothing and changes no daemon
setting. The evaluator in the sandbox reads it, and that sees the same files
as the tool. With `FLATNIX_DEBUG` the launcher names the entries it left out.
It shows no part of a URL. An entry without a plain name, and any entry after
a URL, is only counted.

To choose the value yourself, set it. `null` leaves it unset:

```nix
security.flatnix.cli.dev.env.NIX_PATH = "nixpkgs=${pkgs.path}";
```

`envPassthrough = [ "NIX_PATH" ]` passes the host's value on unchanged, with
every path and URL in it.

#### Reach of daemon builds

The daemon builds outside the tool's sandbox, so `network = false` and
Landlock scoping (§5.12) do not apply to its builds. Nix gives
fixed-output derivations (those with `outputHash`) no private network
namespace, even with `sandbox = true`, so that they can fetch. Their
builder's output streams back to the client as the build log. A tool can
build one whose builder connects to `127.0.0.1:<port>` or a host abstract
socket, sends requests and prints the answers. It can do this repeatedly.

This affects hosts that run unauthenticated services on loopback, such as
databases, dev servers, a Docker TCP API, Jupyter or Syncthing's GUI port.
Do not combine `allowNixDaemon` with such services, or run the tool as a
separate user.

Some builds run without Nix's sandbox, as a build user in the host's mount
and network namespaces. With `nix.settings.sandbox = false` that is every
build. With `"relaxed"` it is any build marked `__noChroot`. Such a build
can read world-readable host files and use world-accessible sockets, for
example `/tmp/.X11-unix/X0` where local X clients are allowed. The NixOS
module warns unless the setting is `true`.

#### Module warnings

* The module always prints one line naming the entry and the risk (§4.4).
* With `network = false` it warns that the daemon still fetches and
  reaches the host's loopback.
* On NixOS, when the Nix sandbox setting is not `true`, it warns that
  builds may run unsandboxed.
* On NixOS, for entries with `nixDaemonTrust = "inherit"`, it warns that a
  trusted user with this grant is root-equivalent. It does so when the
  trusted users have an entry other than `root`. The module cannot know
  which user will run the tool, so it names the users.
* On NixOS, when `nix.extraOptions` has `include` or `!include` lines, it
  warns that the files they name are not inspected. A sandbox setting there
  applies to every entry. A `trusted-users` line there matters only for
  entries that reach the host's socket directly. The launcher's handshake
  covers those at each launch.

The NixOS module reads the trusted users from
`nix.settings.trusted-users`, `nix.settings.extra-trusted-users` and the
`trusted-users` and `extra-trusted-users` lines of `nix.extraOptions`.
Those lines are written after `nix.settings`, so a `trusted-users` line
there replaces the list. The sandbox setting is the last `sandbox` line of
`nix.extraOptions` (or of its other names, `build-use-sandbox` and
`build-use-chroot`), else `nix.settings.sandbox`. Home Manager cannot see
the daemon's settings and prints no trusted-user warning. The launcher's
handshake reports the real state at each launch.

### 5.10 Nested sandboxes (`allowUserNamespaces`)

Off by default. When on:

* The bwrap argv keeps `--unshare-user` but drops `--disable-userns`.
* The seccomp file gets the flatnix-only flag `userns`, appended to the
  existing order (`devel, multiarch, bluetooth, canbus, userns`). The
  generator's `--userns` option leaves out exactly the rules for
  `unshare`, `mount`, `umount`, `umount2`, `pivot_root`, `chroot` and
  `clone(CLONE_NEWUSER)`. Every other rule stays: `setns`, `clone3`
  (`ENOSYS`, so glibc falls back to `clone`), the new mount API, `TIOCSTI`,
  `TIOCLINUX` and the socket families.
* The report marks the entry `CHECK: user namespaces`.

The variant also refuses two more things:

* Netfilter configuration in the tool's own network namespace. That is the
  netlink protocol `NETLINK_NETFILTER` and the x_tables replace and
  add-counters socket options (not with `multiarch`,
  [security trade-offs](security-tradeoffs.md) 8.3).
* io_uring (`ENOSYS`, also with `multiarch`), because seccomp does not see
  its requests.

A nested bubblewrap starts with these rules (§3.3), also with
`--unshare-net`. The 16 Flatpak variants stay byte-identical to Flatpak's.
The 16 `userns` variants are documented as flatnix-only.

GUI apps have the same switch as `apps.<name>.allowUserNamespaces`
(profile `options.userNamespaces`), for apps such as Gecko-based browsers
that build their own namespace sandbox. They get the narrower flatnix-only
`nsnomount` variants instead, which keep the mount syscalls blocked
([Firefox-based browsers](apps.md#firefox-based-browsers)). For GUI apps
the Chromium and Electron handling below does not change.
`chromiumSandbox` keeps deciding. zypak together with the option is a build
error, because zypak's sub-sandboxes would join the app's user namespace.

The wrapper builder's generic Chromium and Electron detection runs on the
programs of CLI sandboxes too. It uses the engine signatures of
[spawn.md](spawn.md) §6.5 (architecture.md §8.3). With
`allowUserNamespaces` the builder does not add
`ELECTRON_DISABLE_SANDBOX=1` or `--no-sandbox`, so Chromium's namespace
sandbox can start. This follows from the capability and not from knowing
the tool.

By default, a tool that runs its commands through its own bubblewrap
sandbox cannot run them. Its bwrap fails with "No permissions to create a
new namespace". This was seen with a real agent CLI in a test VM. Try
these in order:

1. If the tool's own sandbox can be turned off in the tool's
   configuration, turn it off and rely on flatnix.
2. If not, set `allowUserNamespaces`, with the trade-off in §4.4.
3. Or prefer tools whose inner sandbox uses Landlock and seccomp. Those
   nest without it.

### 5.11 `flatnix-shell`

```text
flatnix-shell [-s|--sandbox NAME] [DIR] [-- CMD [ARG...]]
flatnix-shell --help | --version
```

* It starts `CMD` in the sandbox of entry `NAME`, with the same profile,
  private home and grants as that entry's programs. The default `CMD` is
  the entry's `shell` option (default `pkgs.bashInteractive`). You can omit
  `NAME` when exactly one entry exists, or when
  `security.flatnix.cliShell.default` names one.
* `DIR` becomes the project root (`--project DIR`, C1 applies). Without
  it the entry's `projectDir` rule applies to the working directory.
* `CMD` is resolved against the sandbox `PATH` and must be in the closure
  (the acceptance rule of profile-schema.md §2). A host path such as
  `$SHELL=/run/current-system/sw/bin/zsh` is not used. Set the entry's
  `shell = pkgs.zsh` instead.
* Your rc files are not in the private home. Add them with `binds` if you
  want them. Keep them read-only, or the tool could make your shell
  start-up run its code.
* An entry may have `package = null`. It then has no wrapped programs and
  is only a dev sandbox. For example, `security.flatnix.cli.dev = {
  allowNixDaemon = true; network = true; };` is for `flatnix-shell -s dev
  ~/src/x -- nix develop`.
* Inside a tool's own `flatnix-shell`, the tool's programs are on `PATH`
  unwrapped, because they are already in their sandbox. A wrapped flatnix
  program run inside any sandbox is refused, because `/.flatpak-info`
  exists.

`flatnix-shell` is a generated script (one per NixOS or Home Manager
configuration) with a `case` from entry names to profile paths. It holds no
host state and needs no index file. A bad command line exits 125 and names
the bad argument. bash and zsh complete its options and entry names.

### 5.12 Landlock (optional, not a dependency)

cli profiles take `cli.<name>.landlock`. When it is `null` (the default),
they use the global `security.flatnix.landlock`
([wayland-only.md](wayland-only.md) §3).

* `auto` (the global default) uses Landlock on kernels that have the scopes
  (Linux 6.12 and later, Landlock ABI 6). The launcher applies
  `LANDLOCK_SCOPE_ABSTRACT_UNIX_SOCKET` and `LANDLOCK_SCOPE_SIGNAL`. The
  first makes the host's abstract sockets (§4.2) unreachable even with
  `network`.
* `require` refuses to start without it (exit 126).
* `off` never uses it.

Processes the tool starts, a nested bubblewrap included, stay in the same
domain. Filesystem rules that mirror the bind set are not implemented.
Nothing else in this design needs Landlock.

An older kernel, Landlock left out of `lsm=` or a setuid `bwrap` means
there is no abstract-socket scope. An entry with `network` then shares
every abstract socket of the host. That includes the X server's
`@/tmp/.X11-unix/X<n>`, although a cli entry has no X11 grant. Some X
servers accept local clients without a cookie (wlroots' Xwayland, `xhost
+SI:localuser:<you>`). Such a server gives the tool full X11 access to your
desktop. It can read other windows and inject input.

The launcher warns at each launch while `DISPLAY` names a local display
and the entry is not granted X11: `the sandbox shares the host network and
Landlock is not used (<why>): host abstract sockets, including the X
server's, are reachable`. It does not warn when `landlock` is `"off"`, set
on the entry or globally with the entry's `null`. The report marks an
entry with `network` and `off` with a `CHECK` instead. Without a local
`DISPLAY` the launcher says nothing, but the entry still shares the host's
other abstract sockets.

For a networked tool on a host whose kernel has Landlock, set
`cli.<name>.landlock = "require"`. The tool then never runs without the
scope, also not on an older or rescue kernel. For a tool that needs an
abstract socket of the host, set `cli.<name>.landlock = "off"`. That leaves
every GUI app and other entry as it is
([security-tradeoffs.md](security-tradeoffs.md) §1.2).

Host theming (`security.flatnix.hostTheming`) is off in every cli profile.
It shows parts of the host's home, such as GTK and Qt configuration and
theme directories. A CLI sandbox shows nothing of the home beyond what the
entry grants. The launcher also ignores `hostTheming` for a cli profile, so
a hand-written profile cannot turn it on.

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
  launcher says what it waits for. If the clean-up takes longer in a very large
  repository, every commit starts it again. Set
  `git config maintenance.autoDetach false` there, and git finishes before it
  exits.
- A process that only waits is asked to exit (SIGTERM) after 0.3 seconds, and
  the launcher names it. A process works if it used CPU time or waited for a
  disk since the last look. An upload that waits for the network counts as
  waiting and is cut off.
- What still runs two seconds after that is killed. ^C does it at once.

To keep a server running, start it in a `flatnix-shell` of its own.

bwrap's `--dev` gives a new `devpts`, so `ttyname()` of the inherited
terminal fails inside (`tty` prints "not a tty"). `isatty`, raw mode and
window-size ioctls work. Flatpak has the same limitation.

---------------------------------------------------------------------------
## 6. Interfaces

### 6.1 Module options

`security.flatnix.cli.<name>` exists in the NixOS and the Home Manager
module, declared in `modules/common-options.nix`. It is independent of
`security.flatnix.enable`, which only governs GUI wrapping.

| Option | Type | Default | Meaning |
|---|---|---|---|
| `enable` | bool | `true` | build this entry |
| `package` | nullOr package | `null` | the tool. `null` is a shell-only sandbox (§5.11) |
| `programs` | nullOr (listOf str) | `null` | names in `bin/` to wrap. `null` means every executable. Unlisted programs are not installed (never exposed unsandboxed) |
| `extraPackages` | listOf package | `[ ]` | on the sandbox `PATH` and in the closure |
| `shell` | package | `pkgs.bashInteractive` | `$SHELL` inside and `flatnix-shell`'s default command (`meta.mainProgram`, else `bin/<pname>`) |
| `projectDir` | `"cwd"` or an absolute path (string) | `"cwd"` | §5.3 |
| `projectRootMarkers` | listOf str (file names) | `[ ]` | names that mark a project root (§5.3) |
| `protectHostExecuted` | listOf str | the list in `lib/cli-host-executed.nix`: files of git, direnv and coding agents | paths relative to the project root that host programs run by themselves, read-only when they exist (§5.4). This is the one built-in list (§2). `[ ]` turns it off |
| `projectReadOnly` | listOf str | `[ ]` | further project-relative paths made read-only, masked when missing (§5.4) |
| `homePerProject` | bool | `false` | §5.2 |
| `network` | bool | `false` | §5.7 |
| `networkMode` | null or enum `"host"` `"no-loopback"` `"no-lan"` | `null` | a private network namespace through `pasta` (§5.7). Needs `network` |
| `portals` | bool | `false` | session-bus proxy with portal access only (§5.5) |
| `binds` | listOf (submodule `{ src; dest ? null; mode ? "ro" (enum ro rw); optional ? false; create ? false; readOnly ? [ ]; }`) | `[ ]` | §5.5. `readOnly` lists paths relative to `src` kept read-only in a `rw` bind |
| `env` | attrsOf (nullOr str) | `{ }` | fixed variables (`null` unsets) |
| `envPassthrough` | listOf str | `[ ]` | host variable names copied in |
| `inheritPath` | bool | `false` | §5.8 |
| `nixStore` | enum `"closure"` `"all"` | `"closure"` | §5.8 |
| `allowNixDaemon` | bool | `false` | §5.9, with warnings |
| `nixDaemonTrust` | enum `"untrusted"` `"inherit"` | `"untrusted"` | through an untrusted proxy, or with your own trust (§5.9) |
| `allowSshAgent` | bool | `false` | `--socket=ssh-auth` |
| `allowUserNamespaces` | bool | `false` | §5.10 |
| `ioUring` | nullOr (enum `"allow"` `"deny"`) | `null` | io_uring in the sandbox. `null` uses `security.flatnix.hardening.ioUring` ([security-tradeoffs.md 1.5](security-tradeoffs/01-kernel-surface.md#15-io_uring-hardeningiouring)). The library takes it as `options.ioUring` |
| `permissions` | listOf (Flatpak finish-arg string) | `[ ]` | applied last (interfaces.md §5.3) |
| `landlock` | nullOr enum `"auto"` `"require"` `"off"` | `null` | §5.12. `null` uses `security.flatnix.landlock` |

`security.flatnix.cliShell.default` (nullOr str, default `null`) is the
entry `flatnix-shell` uses without `-s`.

The library function is `wrapCli { package ? null; name; programs ? null;
... }` in `lib/default.nix`, with the same arguments as the module entry. An
unknown argument or bind field fails the evaluation.

#### Outputs

NixOS adds the wrapper derivations and `flatnix-shell` to
`environment.systemPackages`. Home Manager adds them to `home.packages`.
The wrappers have `lib.hiPrio`, so they shadow an unwrapped copy of the
same package elsewhere in the same profile. The GUI hook leaves them
alone, because the module passes their store paths to it. The
`flatnixWrapped` attribute alone would not count (security-tradeoffs.md
5.6). `exclude`, the built-in excludes and `apps.*` do not apply to CLI
sandboxes.

A `wrapCli` result can be a module's `package`. Its `override`,
`overrideAttrs` and `overrideDerivation` (when the package has them)
override the original package and wrap the result again with the same
entry. So a module that calls `package.override` gets a sandbox and not the
plain tool. `override` keeps the argument names of the original's.
`lib.lowPrio` and `lib.setPrio` on a wrapper give a wrapper with that
priority. The GUI hook knows only the module's own entries by store path. A
`wrapCli` result of your own in a hooked package list stays sandboxed,
overridden or not. It gets the warning about packages that say they are
flatnix wrappers (security-tradeoffs.md 5.6).

Priority only decides inside one profile. On NixOS these come before
`/run/current-system/sw` on `PATH`:

- the per-user profiles (`/etc/profiles/per-user/$USER`, filled by
  `users.users.<u>.packages` and Home Manager's `useUserPackages`)
- `~/.nix-profile`
- `~/.local/state/nix/profile`

An unwrapped copy of the tool there, or in `~/.local/bin`, runs instead of
the sandbox wrapper. flatnix cannot see every place a user installs
programs, so it does not warn about every copy. This affects you if you
install the tool both as a NixOS `security.flatnix.cli` entry and in a
per-user profile. A Home Manager module that enables the same tool does
that too. [An unsandboxed copy earlier on
`PATH`](#an-unsandboxed-copy-earlier-on-path) says what to do and which
copies the module and `flatnix check` find.

#### Report

The report has a section `cli sandboxes (security.flatnix.cli)` in
`report.txt` and `report.json`. It is part of `system.build.flatnixReport`
(NixOS) and of `home.flatnixReport` (Home Manager, the configuration's own
entries). It lists every entry with its grants:

* `CHECK: nix-daemon (untrusted client if Nix supports it)` for
  `allowNixDaemon`, and `CHECK: nix-daemon with your own Nix trust` with
  `nixDaemonTrust = "inherit"`. The report is made from the configuration,
  before the wrapper's build checks the entry's Nix. If that Nix cannot run
  the proxy, the build log says so and the entry gets the host's socket
  (§5.9).
* `CHECK: user namespaces` for `allowUserNamespaces`.
* `CHECK: whole /nix/store` for `nixStore = "all"` or `allowNixDaemon`.
* `CHECK: host-executed paths writable: …` for default
  `protectHostExecuted` paths the entry does not protect (neither in
  `protectHostExecuted` nor in `projectReadOnly`).
* Each bind with its mode and its `readOnly` paths.

At build time, `flatnix-mkprofile cli-report` adds the `CHECK` lines for
the grants the profile gets, from the options and `permissions` merged:

* `CHECK: ssh-agent` for the SSH agent socket, from `allowSshAgent` or
  `--socket=ssh-auth`.
* `CHECK: landlock = off with the network` for the network, from
  `network` or `--share=network`, with `landlock = "off"` (§5.12).

It then adds the `CHECK` lines of the generic classifiers that the GUI
report uses (`lib/mkprofile/flatnix_mkprofile/context.py`):

* `CHECK: host-escape grant: …` is for grants in `permissions` and binds
  that run code outside the sandbox. These are the session-bus names,
  sockets and paths that the GUI builder never takes from Flathub
  ([security-tradeoffs.md](security-tradeoffs.md) §4.3). Examples are
  `--talk-name=org.freedesktop.Flatpak`, `--socket=session-bus`, a
  container engine socket and a writable `~/.config/autostart`.
* `CHECK: runtime-directory grant: …` is for grants in `permissions` in
  `$XDG_RUNTIME_DIR`. Read-only ones count too, because a socket there can
  be connected to through a read-only bind. Binds there are refused
  (§5.5).
* `CHECK: writable home path: …` is for read-write binds into a home
  directory (`~/`, `/home`, `/root`, with or without `readOnly`) and
  writable home grants in `permissions`. It covers the `~/` and XDG
  spellings and absolute paths (`/home/<user>/…`, `/root/…`, `/home`). A
  host program that later runs or loads files from there runs code the
  tool wrote (§4.3). An absolute path that is a host-escape path in its
  `~/` spelling (`/home/<user>/.config/autostart`) gets the host-escape
  `CHECK` instead. A home directory elsewhere (`users.users.<name>.home =
  "/srv/me"`) is not recognised in its absolute spelling. Write such binds
  as `~/…`.
* `CHECK: user namespaces with …` is for `allowUserNamespaces` together
  with a socket of a service that may identify its clients by
  `/.flatpak-info` (PulseAudio, PipeWire, Wayland without the security
  context). With `chroot` the tool can hide or forge that file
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
                                      ".git/commondir", ".envrc", ".direnv",
                                      ".claude/settings.json" /* … */ ] },  // protectHostExecuted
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

The command line is `flatnix-run --profile P [--project DIR] [--] [CMD
...]`. `--project` is accepted only for cli profiles (else exit 125). There
is no new environment switch (interfaces.md §2.1 stays true).
`--print-bwrap-args` covers cli mode, including the project and read-only
binds, with no side effects. fd arguments are shown as placeholders.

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
| private home as `$HOME` at `~/.var/cli/<name>` | bind per-tool dot-directories of the real home (claudebox, aibox), or a tmpfs home | It is the only option without per-tool knowledge. State persists, and the real home's dotfiles stay out. |
| `$HOME` is the private home path, not the real home path with the private home bound over it | bind the private home at the real `$HOME` | Binding at the real path makes bwrap create mount-point stubs (project path, read-only project paths) inside the private home on disk. Paths in the tool's state stay valid either way. |
| host network namespace for `network` by default | `pasta`/`slirp4netns` in a private network namespace | It matches Flatpak and works with login callbacks to `127.0.0.1`. The private namespace is opt-in (`networkMode`, §5.7). |
| empty base context | the GUI strict profile | A CLI tool has no use for Wayland, X11 or the GPU. The strict profile would give it the display. |
| keep the Flatpak identity (`/.flatpak-info`, instance directory) | a non-Flatpak "light" mode | Invariants I1, I3 and I6 and `flatpak ps` keep working. Portals identify the tool when `portals` is set. |
| no built-in project format: `projectRootMarkers`, `projectReadOnly` and `binds` set by the user | search for the git root, protect git's configuration and hooks and bind `~/.gitconfig` by default | This is the rule of §2. The tool can also bypass built-in protection of git's layout with files it adds (§4.3), so it would promise more than it holds. |
| one built-in list, `protectHostExecuted`, as plain paths "read-only if present" | no default and a module warning, a mandatory option, read-only dot-directories at the root, or resolving `.git` files, `commondir` and submodule git directories in the launcher | It is safe by default for the common case (§2). Plain paths keep the launcher free of any file format. Resolving git's indirections does not hold anyway, because a gitlink or a planted `commondir` reach the same trigger. |
| project settings of coding agents on the list, `.claude/settings.local.json` too | only git and direnv, or all of `.claude`, `.cursor` and `.github` | A hook planted there runs outside the sandbox with the next agent on the host. The local file holds the same hooks, and approvals saved there apply on the host. Whole directories would block files that agents and people write in them at work. |
| `.claude/skills`, `.claude/agents` and `.claude/commands` on the list | leave them writable and ask for a review, or only report changes | A folder in `.claude/skills` can be a plugin, whose hooks run when the next session on the host starts. The price is that an agent cannot write skills in a project that has some, and that a linked directory refuses the launch. Dropping the entry is one line. |
| missing `protectHostExecuted` paths are not masked | an empty read-only directory or file as a placeholder, or removing the placeholder on exit | A mount point stays in the project on the host and changes how git and direnv see it. Removing it would lift another sandbox's mask (§9.4). |
| missing paths that appear while the tool runs are reported at exit | nothing, or a mask (above) | The launcher waits for the sandbox anyway. A few `lstat` calls and one `readdir` tell you which new repository or `.envrc` to inspect. This is detection only (§5.4). |
| `protectHostExecuted` also in up to 32 directories directly below the root | only a notice, or a recursive walk | A directory of checkouts is a common place to start a tool. One level costs one `readdir`. Deeper walks cost launch time and mounts, and each mount holds a file descriptor until bubblewrap starts. |
| `projectReadOnly` fails closed (a link on the way refuses the launch) and binds from fds | warn and skip, or bind by path | A protection you asked for must not vanish silently. A path string can be swapped between check and bind. |
| `allowUserNamespaces` as a new seccomp variant | drop seccomp, or allow only in `devel` | It keeps every other Flatpak rule and is explicit and reported. |
| `allowNixDaemon` forces the whole store | closure plus a live view of new outputs | New build outputs are unknown before the launch. |
| `NIX_PATH` from the host's value, with links resolved into the store and other paths and URLs left out | the host's value unchanged, or always `nixpkgs=flake:nixpkgs` | The unchanged value names directories the sandbox does not have and can hold a token. The fixed one gives a host with channels another nixpkgs, and fails there without `flakes` or `network`. |
| `binds` below `/etc` only read-only and only of files that root alone can change | keep `/etc` reserved, or bind the rules of known tools by default | Without the bind a tool runs without its administrator's rules. A default would need knowledge of tools (§2). A file somebody else can change must not look like the system's configuration. |
| `flatnix-shell` is a generated script | a profile index under `/etc` | It holds no host state and works the same with Home Manager. |
| no project-directory switch in the environment | `FLATNIX_PROJECT` | No environment variable changes the sandbox (interfaces.md §2.1). |

---------------------------------------------------------------------------
## 8. Tests

All tests are NixOS VM tests or build-time checks. None touches a real
session. The stand-in agent is `tests/vm/agent.py` (stdlib Python), wrapped
under several entry names. There is one copy of the script per entry, so
the `bin/` names differ.

`agent ops JSON` runs a list of operations in one sandbox and prints the
results: read, write, mkdir, exists, listdir, env, id, http, Unix connect,
run a program, the namespace syscalls and `setupterm`. `exit N`, `signal
SIG`, `wait MARK` and `tty` (isatty, window size, `TIOCSTI`, reads a line)
cover the terminal and process handling. A `python3 -m http.server` on
`127.0.0.1` serves the network check.

The tests are in `tests/vm/cli.nix` and described in `tests/vm/README.md`.
`vm-cli` covers §8.1 and §8.2, `vm-cli-grants` §8.3 except `portals`.

### 8.1 `vm-cli` (defaults plus `network = true`)

Setup for alice:

* `~/proj`: a git repository with a commit, `sub/`, a `.env` file,
  `.git/hooks/` with a sample, `.envrc` and `.direnv/profile.rc`
* `~/proj-wt`, a linked worktree of `~/proj`
* `~/other-repo/.git`, `~/.ssh/id_test`, `~/secret.txt`, `~/.gitconfig`
  (`user.name = Alice Test`)
* a session bus with `org.flatnix.HostSecret`, the nix-daemon, a running
  `ssh-agent` with a key

Entries:

* `agent` has `package = agent; network = true;` plus the git example of
  [Describing your projects](#describing-your-projects):
  `projectRootMarkers = [ ".git" ]` and a bind of `~/.gitconfig`.
  `protectHostExecuted` is at its default.
* `agent-offline` is the same package with the defaults.
* `agent-open` has `protectHostExecuted = [ ]`.

| Check | Expected |
|---|---|
| run from `~/proj/sub` | The project root is `~/proj` (marker). The working directory inside is `~/proj/sub`. The tool reads `~/proj/README`, and a file written in `~/proj` appears on the host. |
| `agent-offline` (defaults) from `~/proj/sub` | The project is `~/proj/sub`. `~/proj/.git` and a git configuration are not visible. |
| `~/proj-wt` | The main checkout's git directory is not visible (no `.git` file is followed). `git status` fails. |
| `.git/config`, `.git/hooks/pre-commit`, a new hook, `mv .git`, `.envrc`, `mv .envrc`, `.direnv/profile.rc`, a new file in `.direnv` (default `protectHostExecuted`) | `EROFS` (`EBUSY` for the renames). Host files are unchanged. `git add` and `git commit` work. |
| `~/proj7` with `.claude/settings.json`, `.claude/hooks/check.sh`, `.claude/skills/mine` and `.mcp.json` | Writing them is `EROFS`. A temporary file renamed over them is `EBUSY`, and leaves them unchanged on the host. A new skill beside `mine` is `EROFS` too. Other files in `.claude` are writable. A new `.claude/skills` in a project without one is reported at exit. |
| `~/proj-wt` and a submodule checkout `~/proj/mod` as the project | Their `.git` file is `EROFS` and cannot be moved. `.git/config` below it fails. |
| a linked worktree `~/proj/wt-in` inside the project | `git config` there fails (common configuration read-only). `git commit` there works. |
| `~/proj5` without any of the paths | Nothing appears in it on the host after a launch. The tool can create `.envrc` (§5.4). |
| a link `~/proj5/.direnv -> /tmp` | Exit 125. The message names the link, says that it may have been planted, and says how to drop the entry. |
| `~/ws` (no `.git`) with the repository `~/ws/repo1` and `~/ws/env1/.envrc` | `repo1/.git/config`, a new hook and `env1/.envrc` are `EROFS`, and `repo1` cannot be moved. Other files in `repo1`, `env1` and `notes` are writable. Host files are unchanged, and there is no notice. From `~/ws/repo1` its `.git/config` is `EROFS`. |
| `~/proj6` without `.git` or `.envrc` | A session that only writes ordinary files prints nothing at exit. One that writes `.envrc` and runs `git init` and `git init sub` gets a line each for `.envrc`, `.git` and `sub/.git`. A new `.github` with only a workflow gets none. A new `late/.git` is reported also when `timeout -s TERM` ends the session. The next session finds them protected and reports nothing. |
| `agent-open` (`protectHostExecuted = [ ]`) | a new hook, `.envrc` and `git config --local` are written to the host |
| `cd ~/proj/notes` (a link to `~/.ssh`) and `flatnix-shell ~/proj/notes` | Exit 125. A link inside the project is accepted. |
| `cd /tmp`, `cd /var/tmp`, `flatnix-shell /tmp`, `flatnix-shell /var` | Exit 125 (a directory every user can write, or one that holds such a directory). A directory of alice's own below `/tmp` is accepted. |
| `~/other-repo`, `~/.ssh`, `~/secret.txt`, `~/.var/app`, other `~/.var/cli/*`, `/etc/nixos` | invisible |
| writes to the real home path, `/etc`, `/nix/store`, `/` | They fail or vanish (tmpfs). The host is unchanged. |
| `$HOME` | `/home/alice/.var/cli/agent`. `getpwuid` agrees. Run 2 reads a configuration file written by run 1. |
| `/etc/hostname` | the host's name, equal to `uname -n` inside |
| `system.build.flatnixReport` | a `cli sandboxes` section with one line per entry and its grants (`network`, binds with their `readOnly` paths, `CHECK` lines) in `report.txt` and `report.json` |
| `git config user.name` | `Alice Test`. `git config --global x.y z` fails. |
| `http://127.0.0.1:<port>` | reachable for `agent`, unreachable for `agent-offline` (only `lo`) |
| a host abstract Unix socket that the host reaches | `EPERM` for `agent` (Landlock IPC scoping, `landlock = "auto"`, §5.12) while loopback TCP works |
| session bus, system bus, a11y, Wayland, X11, PulseAudio, nix-daemon, ssh-agent, gpg-agent sockets | They are unreachable. `DBUS_SESSION_BUS_ADDRESS`, `SSH_AUTH_SOCK`, `DISPLAY`, `WAYLAND_DISPLAY` and `NIX_REMOTE` are absent. |
| environment | The keys are within the architecture.md §6.6 allowlist plus the terminal allowlist plus `envPassthrough`. A host `FOO_SECRET` is absent. A listed `MY_PASSTHROUGH` is present. `env` values are set. |
| `/nix/store` | closure only (package, `extraPackages`, shell, sh/env providers) |
| seccomp, NoNewPrivs, capabilities, `unshare(CLONE_NEWUSER)` | as `check_common_sandbox`, and `EPERM` for `unshare` |
| run from `~/plain` (no marker above) | the working directory, with a notice |
| run from a directory whose marker root is `~` (a `.git` planted in alice's home) | exit 125 naming `projectRootMarkers` |
| `flatnix-shell ~/proj -- sh -c 'pwd'` | `~/proj`. `flatnix-shell /` and `flatnix-shell ~` exit 125. |
| the `--print-bwrap-args` output | passes the existing bwrap option parser and `check_bwrap_argv` (I3 to I6), with the cli-specific allowances |

### 8.2 Terminal, signals and exit codes (in `vm-cli`, with `vm-process` helpers)

Under `script` on a pty, `agent tty` sees a terminal, is in the foreground
group, reads `hello` and gets the window size. `TIOCSTI` fails. The shell
has the terminal back afterwards. `agent exit 42` gives 42, and `agent
signal TERM` gives 143. SIGINT to the launcher reaches the agent's handler.
^Z stops and `SIGCONT` resumes. Nothing of the sandbox outlives the
launcher. `agent leave 5` starts a process in a session of its own that
ignores SIGTERM, and exits. The launcher returns 5 within seconds and names
the process. A test package installs a `$TERM` entry that exists only in the
system profile's terminfo. A TUI under that `$TERM` loads the entry through
the rewritten `TERMINFO_DIRS`.

### 8.3 `vm-cli-grants`

| Entry | Check |
|---|---|
| `allowSshAgent` | `ssh-add -l` lists the VM agent's key. `~/.ssh` is still invisible. |
| `allowNixDaemon` (alice is in `trusted-users`), trust | `nix store info --json` reports `"trusted": false` (the untrusted proxy), and no trusted-user warning is printed. No proxy process is left after the launch. The module warning is in the evaluation output (eval check). |
| the same entry, use | `nix path-info` of a store path works. `nix-store --add` of a file succeeds and the path is visible. A trivial derivation whose builder is a store path in the VM builds. The whole store is listed. |
| the same entry, configuration | `/etc/nix/nix.conf` (a link into `/etc/static` on the host) is the host's file and not a link. `nix config show` reports the host's `experimental-features` and substituters. A `/etc/nix/netrc` of mode 0600 and `/etc/static` are not visible. |
| the same entry, search path | A `NIX_PATH` with a link in the home directory that leads into the store and an entry for a private file: the first arrives as the store path, and `nix-instantiate --find-file` finds it. The second is absent. |
| `allowNixDaemon`, `nixDaemonTrust = "inherit"` | `nix store info --json` reports `"trusted": true`, and the launch prints the trusted-user warning |
| `allowUserNamespaces` | `unshare -U true` works. A nested `bwrap --ro-bind / / --dev /dev true` (bwrap from the closure) succeeds, and so does the same with `--proc /proc` (§3.3). `clone3` is still `ENOSYS`, `setns` still `EPERM`. The outer mounts cannot be made writable from the nested namespace. |
| `homePerProject` | Two projects get two homes. State written in one is not visible in the other. |
| `inheritPath` | From a `nix shell`-style `PATH` with a VM store path, that program runs inside. A `/run/current-system/sw/bin` entry is dropped. |
| `projectReadOnly = [ ".envrc" "missing-dir" "conf/run.sh" ]` | Writing them fails, and a missing one cannot be created. `conf` and `.envrc` cannot be renamed. `conf/other` is writable. A `.envrc` that is a symbolic link refuses the launch (125). |
| `binds = [ { src = "~/.config/vmtool"; mode = "rw"; readOnly = [ "hooks" "settings.json" "plugins" ]; } ]` | A new file in the bind reaches the host. `settings.json`, an existing and a new hook are `EROFS`. The missing `plugins` cannot be created (an empty directory on the host). `hooks` and `settings.json` cannot be renamed. The host files are unchanged. |
| the same entry, refusals | `hooks` as a symbolic link refuses the launch (125). So does starting the tool in `src` or in its parent, because the project root is read-write and would hold the `readOnly` paths (125). |
| `binds = [ { src = "/etc/vmtool"; } ]` | The rules, a link into `/etc/static` on the host, are readable inside. A key of mode 0600 beside them is not there. The tool cannot change them, add a file or rename the directory. |
| `binds` of `~/.local` read-write with `readOnly = [ "share/keep" ]` | Flatpak's user directory and the override directory are empty in it. Writes there do not reach the host. They and the directories above them cannot be renamed. `share/keep` is `EROFS`. |
| `binds` of `~/tree` read-write at its own path and in the private home, or `permissions = [ "--filesystem=~/tree" ]`, started in `~/tree/group/proj` | Other files there and in the project are writable. The project's `.git/config`, hooks and `.envrc` are `EROFS` in both places. `.git`, `proj` and `group` cannot be renamed. The host files are unchanged. |

`portals` has no VM test, because the test VM runs no portal stack (§9.7).

### 8.4 Build and evaluation checks

`launcher` (cargo test) covers:

* The root search: markers, symlinked components, planted links that lead
  out of their directory.
* Every C1 refusal, with shared directories by their mode and a root
  swapped after it was opened. The root is bound from its fd.
* The `projectReadOnly` walk: ancestors, masks, links refused.
* The if-present walk of `protectHostExecuted`: missing paths get no mount
  and are listed, links are refused.
* The directories directly below the root:
  * `a/.git/{config,hooks}` and `b/.envrc` are read-only with `a` and `b`
    writable.
  * A `.git` file is handled.
  * A link, an unsearchable directory and a root that cannot be listed are
    refused.
  * A non-UTF-8 name is in the notice.
  * The cap is 32. The notice names every directory left unprotected,
    whatever the root has.
* Names are escaped in notices and refusals.
* The check at exit:
  * It reports a new `commondir`, `.envrc`, `.git` file, dangling link and
    repository below the root.
  * It reports a path that can no longer be checked, and a `.git` directory
    replaced by a file.
  * It names a root that cannot be listed first.
  * It does not look into the root's own `.git`.
  * It does not report changed existing paths or a link directly below the
    root.
* The environment build and terminfo farm walking.
* `--project` is refused for GUI profiles, and removed options are unknown
  profile keys.
* The Nix daemon handshake against a fake daemon: trusted, untrusted,
  unknown and malformed answers, read up to the daemon's end of the
  handshake before hanging up.
* The untrusted proxy's lifecycle. It is started in its own process group
  and refused unless it answers "not trusted". It is killed on stop, when
  its handle is dropped, by the launcher's cleanup and when its launcher is
  killed.
* `cli_networked_without_landlock_warns` in
  `launcher/src/run/landlock.rs`: the launch warning for a networked cli
  profile without the abstract-socket scope and with a local `DISPLAY`.
  There is none without the network, with a remote display, with X11
  granted, or with `landlock = "off"`.

`launcher-tests` (`run::cli`) checks that the bind sources below are
refused on the resolved path, before `create` makes a missing one.

`seccomp-filters` and `seccomp-behaviour` check that the 16 Flatpak
variants are unchanged byte for byte. Each `userns` variant allows exactly
the listed syscalls and keeps every other rule. Each `nsnomount` variant
allows only `unshare`, `chroot` and `clone(CLONE_NEWUSER)`. `mount`,
`umount2` and `pivot_root` in a new namespace stay `EPERM`.

`lib-tests` covers:

* A CLI sandbox wrapper's profile passes `--check-profile`.
* `programs` selection works, and completions are not exported.
* No `lib/data` or Flathub database file is read (the spec has no such
  paths).
* The builder adds no path of its own. There is no `git` in a profile
  built without `protectHostExecuted`. The module's default list reaches
  `readOnlyIfPresent` unchanged.
* The pinned Nix passes the build check of the untrusted daemon proxy.
  `nixDaemonProxy` is in the profile, and absent with `nixDaemonTrust =
  "inherit"`. `unit-lib` tests the check itself against fake `nix`
  programs.

`lib-tests` also has `CliWrapper` in `lib/tests/test_mkprofile.py`:

* The report's `CHECK` lines from the generic classifiers: writable home
  binds, host-escape, runtime-directory and user-namespace identity
  grants, also for absolute home paths. A default entry has none.
* The ssh-agent and `landlock = "off"` `CHECK`s from the merged grants
  (`permissions` included), and `flatnix-mkprofile cli-report`.
* An invalid `landlock` value is refused.
* Bind sources are refused in or above the runtime directory, in `/nix`,
  and at, under or above an `extraBinds` refused path.

`eval-cli` covers:

* Option types, the name regex, the `protectHostExecuted` default and
  `hiPrio`.
* The daemon warnings: the daemon, the daemon without network, the sandbox
  setting of `nix.extraOptions` and its `include` lines.
* The trusted-users warning, for `nixDaemonTrust = "inherit"` only. It is
  read from `trusted-users` and `extra-trusted-users` in `nix.settings` and
  `nix.extraOptions`. There is none for the default trust and none in Home
  Manager.
* No warning for `protectHostExecuted` at its default or `[ ]`.
* The Home Manager module equivalent, and that the GUI hook leaves the
  wrappers alone.
* `cli.<name>.landlock` reaches the profile (`null` gives the global
  value).
* The report builder gets the entry's `landlock`, `network`,
  `allowSshAgent`, permissions and binds.
* Bind sources are refused like `extraBinds` sources, plus `/`, `~/` and
  `~/.var`.

`vm-landlock` and `vm-landlock-unavailable` run networked cli entries. With
Landlock the X server's abstract socket is refused and nothing warns.
Without it the entry reaches the socket and warns once per launch. It does
not warn without `DISPLAY`, without the network or with `off`. `require`
refuses to start, and the report marks `off` with the network.

---------------------------------------------------------------------------
## 9. Implementation notes

### 9.1 Where the code is

`flatnix-mkprofile wrap-cli` (`lib/mkprofile/flatnix_mkprofile/wrapcli.py`)
builds the profile. It is separate from `wrap`, so the GUI builder's
classification and app-ID code is never involved. `lib.wrapCli` and
`lib.mkCliShell` (`lib/wrapCli.nix`) build the wrapper and
`flatnix-shell`. `lib.cliReport` builds the report section with
`flatnix-mkprofile cli-report`, which reuses the GUI report's classifiers
(`wrapcli.py`, `report_checks`). `modules/cli.nix` connects them to the
options. The untrusted Nix daemon proxy and the daemon handshake are in
`launcher/src/run/nixdaemon.rs`. The files of the host's `/etc`, for `binds`
and for `/etc/nix`, are in `launcher/src/run/etcfiles.rs`.

The NixOS module adds `system.build.flatnixCliReport`. Home Manager has no
separate CLI report, only the section in `home.flatnixReport` (§6.1).

### 9.2 Repositories whose git directory is outside the project

A linked worktree or submodule whose git directory is outside the project
works inside only with a `binds` entry for that directory, which you
choose. Nothing then protects that directory's configuration.

### 9.3 What `protectHostExecuted` leaves out

The default list (§2, §5.4) is plain paths in one Nix file
(`lib/cli-host-executed.nix`), passed to the launcher as
`project.readOnlyIfPresent`.

The launcher does not follow `.git` files, `commondir` or submodule git
directories. The default protects the `.git` file itself, and a git
directory outside the project is invisible. `.git/commondir` is read-only
when it exists and reported when it appears.

These are not on the list:

* The `commondir` files in `.git/worktrees/*` and the submodules' git
  directories inside a superproject (§4.3).
* `.gitattributes`, `.git/info/attributes` and `.gitmodules`. Attributes
  only select drivers that a configuration defines. Git ignores `update =
  !command` and refuses `ext::` URLs from `.gitmodules`.
* `.vscode/` and other editor files. Editors ask before they trust a
  workspace. Some come with that question turned off, such as [Grok Build's
  desktop app](https://docs.grok.com/build/agents-window/agent/security). Turn
  it on there, or add `.vscode/tasks.json` to `projectReadOnly`.
* What [Project files of coding agents](#project-files-of-coding-agents) names
  as staying out, such as scripts that a hook names.
* `.tool-versions`. It holds versions and no commands.
* Files of less common tools that run project configuration, such as mise
  and other version-control systems. Add them to `projectReadOnly`.
* Mercurial's `.hg/hgrc` (see below).

`hg init` creates no hgrc, so an entry for `.hg/hgrc` would be skipped and
the tool could write one. In any repository, hg also reads
`.hg/hgrc-not-shared`. With `shared` in `.hg/requires` it reads the hgrc of
the repository that `.hg/sharedpath` names. The tool can add all these
files. With Mercurial 7.2.2 each of them ran a hook on the next `hg
status`.

Covering them would need masks for missing paths whose parent exists. That
is a second kind of entry, which git's `config.worktree` must not get. A
directory there breaks git on the host once `extensions.worktreeConfig` is
on. A read-only hgrc alone would suggest a protection that is not there.

For a Mercurial project, list `.hg/hgrc`, `.hg/hgrc-not-shared` and
`.hg/requires` in `projectReadOnly`, where they are masked when missing.
hg 7.2.2 accepts an empty directory in place of either hgrc. In a project
without `.hg` the mask is an empty `.hg` directory, so do this only for
entries whose projects all use Mercurial.

The module does not warn about a shortened list. The report flags dropped
defaults.

### 9.4 Mount points on the host

Masking a missing `projectReadOnly` path makes bwrap create an empty
directory at that path in the project on the host. The launcher does not
remove it when the sandbox exits. On Linux, removing a directory that is a
mount point in another mount namespace detaches that mount there. The
cleanup would lift the mask of another sandbox still running on the same
project. The check at exit (§5.4) does not report these directories.

A bind to a path below the private home needs a mount point there too. If it
is missing, the launcher creates it: an empty file with mode 0600 or an empty
directory. You can add a file bind, remove it later and the tool can write its
own file at that path. The same holds for an app's `extraBinds` below
`~/.var/app/<appId>`.

The launcher notes what it created in `$XDG_STATE_HOME/flatnix/mount-points/`
(by default `~/.local/state`). The first launch that no longer needs a mount
point removes it if all of this is true:
- It is the file or directory that the launcher created, unchanged since then.
  The inode and its change time tell.
- It is empty.
- No other sandbox of the same tool or app runs.

Everything else stays. That includes files that were there before the bind and
mount points in the project or in a host directory you bound read-write, where
the launcher creates a missing file with mode 0600 as well.

Versions up to 0.3.7 left this file to bwrap, which gives it mode 0444, so the
tool could not write it after the bind was gone. flatnix cannot tell for certain
who made such a file, so it does not remove it. If the bind is still
configured, the next launch gives the file mode 0600. To find the others:

```sh
find ~/.var/cli ~/.var/app -type f -empty -perm 0444
```

Stop the tool before you delete one of them.

### 9.5 Protection is per sandbox

The read-only binds and mount points exist in the sandbox that set them
up. Another sandbox on the same project whose entry does not list the
same paths can change, remove or rename them. That also detaches the binds
in the first one (§9.4). Give every entry you use on a project the same
`projectReadOnly` and `protectHostExecuted`.

### 9.6 Masks and swapped links

A missing path is masked with `--tmpfs` at its path, and bwrap resolves
that destination. Another running sandbox of the same project could swap in
a link at that moment. bwrap refuses symbolic-link destinations, so the
launch then fails and nothing escapes.

### 9.7 Not covered by a VM test

* `portals` (implemented as the filtered session-bus proxy plus the
  document portal). The test VM runs no portal stack.
* The C3 tmpfs on `~/.var/cli` in GUI sandboxes that can see the home
  directory.

The Landlock scopes are covered. `vm-cli` checks that the `agent` entry
(with `network`) gets `EPERM` for a host abstract socket that the host
reaches.

---------------------------------------------------------------------------
## 10. Not implemented

* `networkMode` (§5.7) forwards no port, so a browser login with a callback
  on `127.0.0.1` does not work under it. Filtering by destination name is
  not implemented either.
* CLI sandboxes cannot start sub-sandboxes through the Spawn portal. That
  would work without user namespaces, but only for tools that use the
  portal, and command-line tools do not today.
* There are no Landlock filesystem rules that mirror the bind set (§5.12).
