# 8. CLI sandboxes

Part of [Security trade-offs](../security-tradeoffs.md), which explains the
fields of each entry.

CLI sandboxes are opt-in sandboxes for command-line tools and coding agents
(`security.flatnix.cli.<name>`). The design and threat model are in
[cli-sandbox.md](../cli-sandbox.md), the decisions in its
[§7](../cli-sandbox.md#7-decisions-and-trade-offs).

## 8.1 The project is writable: `protectHostExecuted`

- **What.** The project directory is read-write. Some host programs run or obey
  project files by themselves. git reads the repository configuration, hooks
  and `commondir`, and direnv reads `.envrc` and `.direnv`. Coding agents run
  the hooks, MCP servers and plugins in their project files.
  `protectHostExecuted` makes the well-known ones read-only when they exist at
  launch, at the project root and in up to 32 directories directly below it.
  When the sandbox exits, the launcher reports the ones that were missing at
  launch and appeared while the tool ran.
- **Why.** flatnix contains no knowledge of specific tools, and this built-in
  list is the one exception. These files are conventions of security-critical
  programs on the host, which the sandbox exists to protect. They do not
  configure the sandboxed tool. Missing paths are not masked. A mask leaves a
  mount point in the project on the host, such as an empty `.git` or `.envrc`.
  That changes how git and direnv see it.
- **Risk.** This is an extra layer, not a boundary. It does not protect:
  - **Paths missing at launch.** The tool can create `.envrc`, a whole new
    `.git`, or `.git/commondir`, which makes git load the configuration and
    hooks of a directory the tool made. They are reported at exit, but a host
    program can run them before, such as a git-aware prompt in another
    terminal. A launcher killed with `SIGKILL` reports nothing.
    The same goes for the settings of a coding agent, such as
    `.claude/settings.json`.
  - **Files that a protected file names**, such as a script elsewhere in the
    project that a hook calls, or a plugin marketplace in the project.
  - **Lists of what an agent may do without asking**, such as
    `.cursor/permissions.json`, the skills of other agents than Claude Code,
    and the instructions an agent reads.
  - **Other files the tool adds.** Examples are a `config.worktree` (when
    `extensions.worktreeConfig` is on), a half-finished rebase with `exec`
    lines, and a nested repository recorded as a gitlink in the index. A plain
    `git status` then runs git in the nested repository, with its
    configuration.
  - **The existing `commondir` of a linked worktree**,
    `.git/worktrees/<name>/commondir`. A worktree outside the project then runs
    the configuration of a directory the tool made.
  - **Submodules' git directories** (`.git/modules/*`) and their `.git` files
    inside a superproject.
  - **Repositories two or more levels below the root**, and agents' project
    files there, such as `apps/web/.claude/skills`. If more than 32
    directories below the root have something to protect, none of them is
    covered, and the launcher prints a notice.
  - **A directory below the root that the tool turns into a bare repository**
    (`HEAD`, `objects`, `refs`, `config`, no `.git`). It is neither protected
    nor reported at exit, because the launcher looks only for the names on the
    list.
  - **Git directories inside the project that a `.git` file points to.**

  The tool can read every project file, including untracked secrets, and with
  `network` send it anywhere.

  A tool can create more than 32 directories with `.git` or `.envrc` below the
  root, so that later sessions cover none of them. The launcher then names them
  at every launch. It does not report changes to their existing files at exit,
  because the check covers paths that appear.

  What stops working inside the sandbox:
  - Commands that change the repository's configuration fail, at the root and
    in the repositories directly below it. Setting an upstream fails quietly.
  - Saving an approval in `.claude/settings.local.json` ("Yes, and don't ask
    again"), once the file exists. The same goes for an MCP server that the
    tool wants to add to the project.
  - Writing skills, subagents and commands of Claude Code in a project that
    already has some (`.claude/skills`, `.claude/agents`, `.claude/commands`).
    In a project without them the tool can create them, and the launcher
    reports it at exit.
  - `git switch` to a branch with another version of a protected tracked file.
    Git prints an error, exits 0 and leaves the old version, which then shows up
    as modified.
  - The covered directories directly below the root are mount points, so the
    tool can't rename or delete them. Renaming a file between two of them, or
    between one of them and the rest of the project, fails with `EXDEV`. `git
    mv web/x api/x` fails, while `mv` copies instead.
  - A symbolic link at one of the paths refuses the launch, at the root and one
    level down (`svc/.envrc -> ../.envrc`). A `.claude` directory that is a link
    does too, and so does a linked `.claude/skills`, which is common. The
    message names the link and the entries to drop if you made it.
  - A project root that can't be listed refuses the launch. A tool can cause
    this with `chmod`. At exit the launcher says that it could not list the
    root.
- **Default.** `.git/config`, `.git/config.worktree`, `.git/hooks`,
  `.git/commondir`, `.envrc` and `.direnv`. For coding agents
  `.claude/settings.json`, `.claude/settings.local.json`, `.claude/hooks`,
  `.claude/skills`, `.claude/agents`, `.claude/commands`,
  `.claude/launch.json`, `.mcp.json`, `.codex`, `.gemini`,
  `.cursor/hooks.json`, `.cursor/hooks`, `.cursor/mcp.json`,
  `.cursor/worktrees.json`, `.grok`, `.github/hooks`, `.github/copilot`,
  `.github/mcp.json`, `.github/lsp.json`, `.github/agents`, `opencode.json`,
  `opencode.jsonc` and `.opencode`. They apply at the root and in up to 32
  directories directly below it that have one of them. The check at exit is
  always on while the list is not empty. Mercurial is not on the list.
- **Who is affected.** Every CLI sandbox.
  - Tools started in a directory of checkouts can't change those checkouts' git
    configuration.
  - Tools started in a monorepo whose top-level directories have one of the
    paths can't move files between those directories with `git
    mv`.
  - The sandbox does not start in a monorepo whose top-level directories link
    their `.envrc` to the root's, or in a project that links its agent settings
    or skills.
  - An agent that changes its own project settings or skills. It gets an error
    and the file stays as it was.
- **How to decide.**
  - Add every file your host runs or loads from your projects to
    `projectReadOnly`. A missing `projectReadOnly` path is masked, and
    bubblewrap leaves an empty directory at that path in the project on the
    host. List only paths that you want the projects to carry.
  - Start the tool inside the repository you work on, not in a directory of
    checkouts.
  - Do you run agents only in the sandbox, never on the host? Then the agents'
    entries protect little, and you can drop the ones that are in your way. If
    you want Claude Code to save approvals, drop `.claude/settings.local.json`
    and look at that file before you run Claude Code on the host:

    ```nix
    security.flatnix.cli.my-agent.protectHostExecuted =
      lib.remove ".claude/settings.local.json"
        (import "${inputs.flatnix}/lib/cli-host-executed.nix");
    ```
  - Should an agent write skills, or are they a link in your project? Drop
    `.claude/skills` in the same way. Then review the directory before you
    start an agent on the host, because a folder in it can be a plugin with
    hooks.
  - `git mv` across top-level directories or `.envrc` links in them may matter
    more to you than their protection. Then start the tool in the directory you
    work on. Or set `protectHostExecuted = [ ]` for that entry and list the
    root's paths in `projectReadOnly`.
  - Do not let direnv's whitelist (`prefix` or `exact` in `direnv.toml`) cover
    directories where sandboxed tools run. A new `.envrc` there runs on the
    next `cd` without `direnv allow`.
- **Recommended.** Keep the default list and add `projectReadOnly` entries for
  your own hooks and tools. Read the lines the launcher prints at exit. Before
  you run git on the host after a session, run it in a separate review entry
  without network. Its home is per project, so code planted in one project
  can't persist there:

  ```nix
  security.flatnix.cli.review = {
    extraPackages = [ pkgs.git ];
    homePerProject = true;
  };
  ```

  Then run `flatnix-shell -s review -- git status` in the project. Do not use
  the tool's own entry for this. It usually has network and shares the tool's
  home.
- **Evidence.** [Files your host runs by
  itself](../cli-sandbox.md#files-your-host-runs-by-itself-protecthostexecuted)
  and [cli-sandbox.md §4.3, §5.4, §9](../cli-sandbox.md). The list and its
  reasons are in `lib/cli-host-executed.nix`.
  - Unit tests in `launcher/src/run/cli.rs`: `below_root_protection`,
    `below_root_cap`, `below_root_cap_root_has_all`,
    `below_root_cap_counts_what_exists`, `session_watch_ordinary_directory`,
    `below_root_non_utf8_root_repository`, `unprotected_below_notice`,
    `unreadable_root_refuses`, `refusal_messages_escape_names`,
    `notices_escape_names`, `session_watch`, `session_watch_fails_closed`,
    `session_watch_unreadable_root`, `session_watch_replaced_directory`.
  - `vm-cli`, subtests "protectHostExecuted: worktree and submodule in the
    project, missing paths, turned off", "protectHostExecuted: paths that
    appear while the tool runs are reported at exit" and "a planted link cannot
    choose the next project".
  - `vm-cli`, subtest "protectHostExecuted: project settings of coding agents".
  - `vm-cli-grants`, subtest "projectReadOnly".
  - What each agent runs and asks is taken from its vendor's documentation, not
    from a test ([Project files of coding
    agents](../cli-sandbox.md#project-files-of-coding-agents)).

## 8.2 `allowNixDaemon`

- **What.** Binds a Nix daemon socket, the host's readable Nix configuration
  and the whole `/nix/store`, and puts Nix on `PATH`. It sets `NIX_PATH` from
  the host's value, so that `nix-shell -p` finds nixpkgs.

  By default (`nixDaemonTrust = "untrusted"`) the socket belongs to a proxy
  that the launcher starts for each launch. The proxy is `nix daemon
  --force-untrusted` from the entry's Nix package. It runs in a bubblewrap
  sandbox of its own with a clean environment and only the host's Nix
  configuration, never the user's. It treats the tool as an untrusted client
  and forwards its requests to the host's daemon.

  With `nixDaemonTrust = "inherit"` the sandbox gets the host daemon's socket
  directly, and the tool has your own trust.
- **Why.** Some tools must run `nix`. The option is off by default because of
  the risks below. The proxy exists because many users are in `trusted-users`,
  for remote deployment or extra caches. A tool that connects with their trust
  is equivalent to root.
- **Risk.** The tool can build and realise arbitrary derivations, read the
  whole store and fill the disk. Without `network`, the daemon still downloads
  on its behalf.

  Through the proxy, the tool can't do the following, even if you are a trusted
  user:
  - pass restricted settings (`sandbox`, `builders`, substituters other than
    the host's `substituters` and `trusted-substituters`, and others)
  - import paths without a trusted signature
  - build input-addressed derivations directly

  Two risks stay with the proxy:
  - With `nix.settings.sandbox = "relaxed"`, the daemon honours `__noChroot`
    for any client, untrusted ones included. With `false` it builds everything
    unsandboxed.
  - Fixed-output builds run in the host's network namespace. The tool reaches
    loopback services and abstract sockets and reads their answers in the build
    log.

  `NIX_PATH` tells the tool the names of your search path entries and which
  store paths and flake names they lead to. Other paths and URLs are left out,
  because they can name private directories or hold a token. It grants nothing:
  the tool sees the whole store anyway, and only its own evaluator reads the
  value.

  With `"inherit"`, or when the proxy is unavailable, a trusted user gives the
  tool root-equivalent access.

  The proxy is one more process per launch. It parses the tool's requests
  outside the tool's sandbox, but runs the same daemon code that already parses
  them as root. Its sandbox has only the store, the host's readable Nix
  configuration, the host daemon's socket and its own socket, and can't create
  further user namespaces. It has no seccomp filter of its own. It passes the
  settings of `/etc/nix` to the daemon as a trusted client. This assumes that
  the daemon runs with that configuration, as on NixOS.

  "Readable" means that every user can read the file and search each directory
  above it. A `nix.conf` in a home directory of mode 0700, linked from
  `/etc/nix`, is left out, and so is a credentials file kept that way. The
  launcher warns when `nix.conf` is left out although you can read it.

  The proxy needs Nix's experimental feature `daemon-trust-override`, which may
  change between Nix versions and which other implementations may lack. The
  wrapper build runs the handshake against `nix daemon --stdio
  --force-untrusted` and expects the answer "not trusted".
  - If that Nix refuses the command or answers otherwise, the sandbox gets the
    host's socket directly and the build log says so. The report is made from
    the configuration and still reads "untrusted client if Nix supports it" for
    such an entry.
  - A check that hangs, crashes or can't run the Nix package on the build
    machine fails the build.
  - At launch, a proxy that does not start, or that answers anything other than
    "not trusted", stops the launch.
- **Default.** Off. When on, `nixDaemonTrust = "untrusted"`, and `NIX_PATH` is
  the filtered host value with `nixpkgs=flake:nixpkgs` as a last resort. Set
  `env.NIX_PATH` for another value, or to `null` for none.
  - The module warns for every entry. It also warns for an entry without
    `network` and for a Nix sandbox setting other than `true`. If an entry uses
    `"inherit"`, it warns for a non-root trusted user.
  - The NixOS module reads `trusted-users`, `extra-trusted-users` and `sandbox`
    (with its other names `build-use-sandbox` and `build-use-chroot`) from
    `nix.settings` and `nix.extraOptions`. It names the `include` lines it
    can't read.
  - When the sandbox uses the host's socket directly, the launcher asks the
    daemon at each launch whether you are trusted. If so, it prints
    `allowNixDaemon: you are a trusted Nix user. This tool has root-equivalent
    access through the daemon`. This covers Home Manager and hosts other than
    NixOS, whose daemon settings the module can't see.
  - The report marks the entry `CHECK`.
- **Who is affected.** CLI sandboxes with `allowNixDaemon = true`. Tools that
  need a trusted client inside the sandbox stop working with the default. They
  copy unsigned paths into the store or use `--option substituters`, `builders`
  and other trusted settings. Commands that build from a derivation file,
  realise or substitute still work.

  The most common case is a flake whose `nixConfig` sets `extra-substituters`
  and `extra-trusted-public-keys` (a Cachix cache, accepted with
  `accept-flake-config`). Through the proxy the daemon ignores them, and Nix
  builds from source what it would have downloaded. Add such caches to the
  host's `nix.settings.substituters` (or `trusted-substituters`) and
  `trusted-public-keys` instead.
- **How to decide.** Turn the option on only for tools that must run `nix`.
  Keep the default trust unless the tool needs one of the trusted operations
  above. Use `"inherit"` only when you are not a trusted user, or when you
  accept that the tool is equivalent to root.
- **Recommended.** Keep `nixDaemonTrust = "untrusted"` (the default) and set
  `nix.settings.sandbox = true`. Run no unauthenticated services on loopback.
  Use a Nix package that passes the build check. The launch then shows no
  trusted-user warning.

  ```nix
  nix.settings.sandbox = true;
  security.flatnix.cli.agent = {
    package = pkgs.my-agent;
    allowNixDaemon = true;
    # nixDaemonTrust = "untrusted";  # the default
  };
  ```
- **Evidence.** [cli-sandbox.md §5.9](../cli-sandbox.md).
  - `launcher/src/run/nixdaemon.rs` and its unit tests: the proxy, the
    handshake and the choice between proxy and host socket.
  - `launcher/tests/run_refusals_cli.rs`: the dry run binds the proxy's socket
    directory, not the host's.
  - The build check in `lib/mkprofile/flatnix_mkprofile/wrapcli.py`:
    `NixDaemonTrust` unit tests, and `lib-tests` with the pinned Nix.
  - `NIX_PATH`: the unit tests `nix_path_entries` and
    `nix_conf_with_a_search_path` in `launcher/src/run/cli.rs`,
    `nix_daemon_sets_the_search_path` in `launcher/tests/run_refusals_cli.rs`,
    and `vm-cli-grants`, "allowNixDaemon".
  - The warnings in `modules/cli.nix` and `modules/nixos.nix`: `eval-cli`.
  - `vm-cli-grants`, "allowNixDaemon": a trusted user's tool reports `trusted:
    false` in `nix store info`, and the proxy ends with the sandbox.
    "allowNixDaemon, nixDaemonTrust = inherit": `trusted: true` and the launch
    warning.

## 8.3 Other cli grants

| Grant | Default | Risk |
|---|---|---|
| `network` | off | The host network namespace. The tool reaches everything the host does, loopback services included ([6.6](06-host-exposure.md#66-apps-with-the-network-reach-services-on-the-hosts-loopback)). `networkMode` narrows it ([6.5](06-host-exposure.md#65-network-control-a-private-namespace-through-pasta)). See below for hosts without Landlock |
| `landlock` | `null`: the global `landlock` | `"off"` leaves a networked entry with the host's abstract sockets, without a launch warning. The report marks it `CHECK` (1.2) |
| `allowSshAgent` | off | The tool can use every key in your agent, for any host, while it runs. It can authenticate and sign, for example git commits and tags. The report marks it `CHECK` |
| `portals` | off | A session bus filtered to the desktop portals |
| `allowUserNamespaces` | off | The flatnix-only `userns` seccomp variant allows namespaces, `chroot` and the mount calls a nested bubblewrap needs. This is more kernel attack surface than the GUI option (1.1). Prefer turning the tool's own sandbox off |
| `binds`, `inheritPath`, `permissions` | none | What you grant. The main risk is code the host later runs from a read-write bind |

**`network` without Landlock.** The tool then also reaches the host's abstract
sockets, the X server's among them. If the X server accepts local clients
without a cookie, that is X11 access to your desktop without any X11 grant. The
launcher warns at each such launch (1.2). On a host whose kernel has Landlock,
set `cli.<name>.landlock = "require"` for networked agents.

**`allowUserNamespaces`.** Packet filter configuration stays refused
(`NETLINK_NETFILTER`, the x_tables socket options), except with `multiarch`. A
tool that sets up a firewall in its own network namespace fails at that step.
io_uring is refused too (`ENOSYS`), so a tool that needs it fails.

**`binds`, `inheritPath` and `permissions`.** Some host programs run or load
files from a read-write bind, such as hooks, plugins or a settings file that
defines commands. They run what the tool wrote ([cli-sandbox.md
§4.3](../cli-sandbox.md#43-residual-host-escape-code-you-run-later)).
`readOnly` covers only the paths it names. The tool can read a bound
configuration file with any token in it.

**An administrator's rules in `/etc`.** The sandbox has its own `/etc`. A tool
that reads rules for all users from `/etc/<tool>` does not see them, so it runs
without them and without a message.
- **Risk.** The tool may do what the administrator forbade, inside the sandbox.
  With the bind, it can read those rules, but nothing that not every user can
  read.
- **Default.** Nothing of the kind is bound, because flatnix knows no tools.
- **How to change it.** `binds = [ { src = "/etc/<tool>"; } ]` for each tool
  that has such rules. The launch is refused if somebody other than root can
  change one of the files, for example because a group can write the directory.
  A user of a Home Manager entry decides about the bind themselves, so it
  enforces nothing against them.
- **Recommended.** Add the bind next to the option that writes the rules
  ([Rules of an administrator](../cli-sandbox.md#rules-of-an-administrator)).

**Mount points of removed binds.** A bind to a path below the private home
needs an empty file or directory there. The launcher creates it and removes it
again once no bind needs it.
- **Risk.** Removing a file in a tool's home could delete something of yours.
  The launcher therefore removes only an empty file or directory that it
  created itself and that has not changed since, and only while no other
  sandbox of the tool runs. Its notes are in
  `$XDG_STATE_HOME/flatnix/mount-points/`. A program that can write there can
  at most have empty files and directories in that home removed.
- **Default.** On, also for an app's `extraBinds` below `~/.var/app/<appId>`.
  Mount points in the project or in a directory bound read-write stay.
- **How to change it.** There is no option. To keep an empty file, create it
  yourself before you add the bind.
- **Recommended.** Nothing to do. Empty files that versions up to 0.3.7 left
  behind stay ([cli-sandbox.md
  §9.4](../cli-sandbox.md#94-mount-points-on-the-host) shows how to find them).

These binds are refused:
- The runtime directory, a path in it or a directory above it (`/run`,
  `/run/user`).
- `/nix`.
- Paths at, under or above the ones `extraBinds` refuses (`/run/dbus`,
  `/run/systemd`, `/run/flatpak`, `/proc`, `/nix/var`, `/tmp/.X11-unix`). This
  includes `/tmp`.
- Your home or a directory above it, and `~/.var`.
- At a destination in `/etc`: a read-write one, one that somebody other than
  root can change, and the names flatnix or the system's secrets use
  ([cli-sandbox.md §5.5](../cli-sandbox.md#etc)).

The report marks each of these with a `CHECK`:
- The SSH agent socket, and the network with `landlock = "off"`, whether an
  option or `permissions` grants them.
- Read-write binds into a home directory.
- Host-escape grants, in `permissions` or as binds.
- Runtime-directory grants and writable home grants in `permissions`, also as
  absolute paths such as `/home/<user>/…`.
- User namespaces together with a socket of a service that identifies its
  clients by `/.flatpak-info`.

The `CHECK` lines for `binds` and `permissions` come from the same generic
classifiers as the GUI report's (4.3, 6.3). They name the grant, not a tool.
Review each one. Keep binds into your home read-only where the tool only reads.
Drop a host-escape grant unless the tool needs to run code on the host.

Evidence: [Using CLI sandboxes](../cli-sandbox.md#using-cli-sandboxes) and [the
report](../cli-sandbox.md#report).
- `vm-cli-grants` with `allowUserNamespaces`: a nested bubblewrap runs, also
  with `--unshare-net`. `NETLINK_NETFILTER` and `IPT_SO_SET_REPLACE` are
  refused in the tool's own network namespace, and `io_uring_setup` fails with
  `ENOSYS`.
- `seccomp-behaviour`: the filters.
- `vm-cli`: the report's `CHECK` for a read-write bind and for the SSH agent.
- `lib/tests/test_mkprofile.py`: `test_report_checks`, `test_cli_report`,
  `test_bind_source_above_runtime_dir`,
  `test_bind_source_refused_like_extra_binds` and
  `test_report_checks_from_merged_grants`.
- `launcher/src/run/cli.rs`: `user_binds`,
  `bind_sources_refused_like_extra_binds` and
  `user_bind_refuses_before_create`. The refused binds are refused before
  `create`. `eval-cli` checks the same at evaluation.
- Binds below `/etc`: the tests in `launcher/src/run/etcfiles.rs`,
  `a_bind_below_etc_shows_what_its_links_lead_to` in `refusal_tests.rs`,
  `cli_binds_below_etc_refused` in `launcher/tests/run_refusals_cli.rs`, and
  `vm-cli-grants`, subtest "binds: an administrator's rules below /etc".
- Mount points: the tests in `launcher/src/run/mountpoints.rs` and
  `the_file_below_a_bind_goes_with_it` in
  `launcher/tests/run_refusals_cli.rs`.
- For `network` without Landlock, the checks in 1.2.

## 8.4 An unsandboxed copy earlier on `PATH`

- **What.** NixOS installs `cli.<name>` wrappers into the system profile with
  high priority, which wins only inside that profile. Home Manager installs its
  `cli.<name>` wrappers into `home.packages` the same way.
- **Why.** A package's priority only orders packages within one profile. The
  session sets the order of profiles on `PATH`, not flatnix.
- **Risk.** A copy of the same tool that comes first on `PATH` runs
  unsandboxed. It can come from:
  - A per-user profile (`users.users.<name>.packages`, Home Manager's
    `home.packages`) or `~/.nix-profile` (`nix profile install`). Both come
    before the system profile.
  - `~/.local/bin`.
  - `nix run`, `nix shell` and dev shells (`nix develop`, `devShells`), which
    put the unwrapped tool first on `PATH`.
  - `users.users.<name>.packages` next to a Home Manager cli wrapper, with Home
    Manager's `useUserPackages`. Both are merged into one per-user profile at
    the same priority, and either can win.

  A copy bundled elsewhere, such as an editor extension that ships its own
  binary of the tool, runs unsandboxed whatever `PATH` says.
- **Default.** The NixOS module warns at evaluation time in these cases:
  - `users.users.<name>.packages` holds a copy of a cli entry's package. With
    the Home Manager NixOS module this includes
    `home-manager.users.<name>.home.packages`.
  - With `useUserPackages`, `users.users.<name>.packages` holds a copy of a
    Home Manager cli entry's package.

  A copy matches by `lib.getName` or `meta.mainProgram`, or by a name in the
  entry's `programs`. The warning names the entry, the copy, the profile and
  the user. A copy in the wrapper's own profile does not warn, because the
  wrapper's priority wins there. `flatnix check` reports a copy earlier on
  `PATH` for the user who runs it, which covers `~/.nix-profile`,
  `~/.local/bin` and the shell it runs in.
- **Who is affected.** Users who also have the tool installed outside the CLI
  sandbox entry, or who start it from a dev shell or an editor.
- **How to decide.** Check where else the tool is installed for each user, and
  how your editor and dev shells start it.
- **Recommended.** Install the tool only through the CLI sandbox entry, or use
  the Home Manager `cli` option for that user. Remove the copies the warning or
  `flatnix check` names. Do not add the tool to a dev shell's packages.
- **Evidence.** [An unsandboxed copy earlier on
  `PATH`](../cli-sandbox.md#an-unsandboxed-copy-earlier-on-path) in the CLI
  sandbox guide.
  - `lib/tests/default.nix` ("cli: not a hiPrio wrapper"): the high priority.
  - `eval-cli`: a copy in `users.users.alice.packages` warns, also when it
    matches only by `meta.mainProgram` or by the entry's `programs`. A copy in
    the system profile, a copy next to the cli wrapper in the same list,
    another package and no copy do not.
  - `eval-home-manager-guards`: a NixOS entry with a copy in Home Manager's
    `home.packages` and a Home Manager entry with a copy in
    `users.users.alice.packages` warn. A Home Manager entry with the copy in
    its own `home.packages` does not.
  - `launcher/tests/flatnix_check_cli.rs`.

  `nix run`, `nix shell`, dev shells and bundled copies are not visible at
  evaluation time and are not covered.
