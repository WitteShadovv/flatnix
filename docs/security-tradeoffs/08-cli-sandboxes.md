# 8. CLI sandboxes

Part of [Security trade-offs](../security-tradeoffs.md), which explains
the fields of each entry.

CLI sandboxes are opt-in sandboxes for command-line tools and coding
agents (`security.flatnix.cli.<name>`). The design and threat model are in
[cli-sandbox.md](../cli-sandbox.md), the decisions in its
[§7](../cli-sandbox.md#7-decisions-and-trade-offs).

## 8.1 The project is writable: `protectHostExecuted`

- **What.** The project directory is read-write. Some host programs run or
  obey project files by themselves: git's repository configuration,
  hooks and `commondir`, direnv's `.envrc` and `.direnv`.
  `protectHostExecuted` makes the well-known ones read-only when they exist
  at launch, at the project root and in up to 32 directories directly
  below it. When the sandbox exits, the launcher reports the ones that
  were missing at launch and appeared while the tool ran.
- **Why.** flatnix contains no knowledge of specific tools, and this
  built-in list is the one exception. It is allowed because these files
  are conventions of security-critical programs on the host, which the
  sandbox exists to protect, not configuration of the sandboxed tool.
  Missing paths are not masked: a mask leaves a mount point in the project
  on the host (an empty `.git` or `.envrc`), which changes how git and
  direnv see it.
- **Risk.** It is defence in depth, not a boundary. It does not protect:
  - paths missing at launch: the tool can create `.envrc`, a whole new
    `.git`, or `.git/commondir`, which makes git load the configuration
    and hooks of a directory the tool made. They are reported at exit, but
    a host program can run them before (a git-aware prompt in another
    terminal), and a launcher killed with `SIGKILL` reports nothing;
  - other files the tool adds: a nested repository recorded as a gitlink
    in the index (a plain `git status` then runs git in it, with its
    configuration), a `config.worktree` (when `extensions.worktreeConfig`
    is on), a half-finished rebase with `exec` lines;
  - the existing `commondir` of a linked worktree,
    `.git/worktrees/<name>/commondir`: a worktree outside the project then
    runs the configuration of a directory the tool made;
  - submodules' git directories (`.git/modules/*`) and their `.git` files
    inside a superproject;
  - repositories two or more levels below the root, and all of them when
    more than 32 directories below the root have something to protect
    (then the launcher prints a notice);
  - a directory below the root that the tool turns into a bare repository
    (`HEAD`, `objects`, `refs`, `config`, no `.git`): it is neither
    protected nor reported at exit, because the launcher looks for the
    names on the list only;
  - git directories inside the project that a `.git` file points to.

  The tool can read every project file, including untracked secrets, and
  with `network` send it anywhere. Commands that change the repository's
  configuration fail inside the sandbox, at the root and in the
  repositories directly below it, and setting an upstream fails quietly.
  The covered directories directly below the root are mount points: the
  tool cannot rename or delete them, and renaming a file between two of
  them, or between one of them and the rest of the project, fails with
  `EXDEV`. `git mv web/x api/x` fails inside the sandbox; `mv` copies
  instead. A symbolic link at one of the paths refuses the launch, at the
  root and one level down (`svc/.envrc -> ../.envrc`). A tool can create
  more than 32 directories with `.git` or `.envrc` below the root, so that
  later sessions cover none of them; the launcher then names them at every
  launch, and changes to their existing files are not reported at exit
  (the check covers paths that appear). A project root that cannot be
  listed (a tool can `chmod` it) refuses the launch, and at exit the
  launcher says that it could not list it.
- **Default.** `.git/config`, `.git/config.worktree`, `.git/hooks`,
  `.git/commondir`, `.envrc`, `.direnv`, at the root and in up to 32
  directories directly below it that have `.git`, `.envrc` or `.direnv`.
  The check at exit is always on while the list is not empty. Mercurial is
  not on the list.
- **Who is affected.** Every CLI sandbox. Tools started in a directory of
  checkouts cannot change those checkouts' git configuration. Tools
  started in a monorepo whose top-level directories have `.git`, `.envrc`
  or `.direnv` cannot move files between those directories with `git mv`,
  and a monorepo whose top-level directories link their `.envrc` to the
  root's does not start.
- **How to decide.** Add every file your host runs or loads from your
  projects to `projectReadOnly`. A missing `projectReadOnly` path is
  masked: bubblewrap leaves an empty directory at that path in the project
  on the host, so list only paths whose projects you want to carry it.
  Start the tool inside the repository you work on, not in a directory of
  checkouts. If `git mv` across top-level directories or `.envrc` links
  in them matter more than their protection, start the tool in the
  directory you work on, or set `protectHostExecuted = [ ]` for that entry
  and list the root's paths in `projectReadOnly`. If direnv's whitelist
  (`prefix` or `exact` in `direnv.toml`) covers a directory, a new
  `.envrc` there runs on the next `cd` without `direnv allow`: do not
  whitelist directories where sandboxed tools run.
- **Recommended.** Keep the default list and add `projectReadOnly` entries
  for your own hooks and tools. Read the lines the launcher prints at exit.
  Before you run git on the host after a session, run it inside a
  separate review entry without network, whose home is per project, so
  that code planted in one project cannot persist in that entry's home:

  ```nix
  security.flatnix.cli.review = {
    extraPackages = [ pkgs.git ];
    homePerProject = true;
  };
  ```

  Then run `flatnix-shell -s review -- git status` in the project. Do
  not use the tool's own entry for this: it usually has network and
  shares the tool's home.
- **Evidence.** [Files your host runs by itself](../cli-sandbox.md#files-your-host-runs-by-itself-protecthostexecuted);
  [cli-sandbox.md §4.3, §5.4, §9](../cli-sandbox.md); the list and its
  reasons in `lib/cli-host-executed.nix`. Checks: `launcher` unit tests
  `below_root_protection`, `below_root_cap`,
  `below_root_cap_root_has_all`, `below_root_non_utf8_root_repository`,
  `unprotected_below_notice`, `unreadable_root_refuses`,
  `refusal_messages_escape_names`, `notices_escape_names`,
  `session_watch`, `session_watch_fails_closed`,
  `session_watch_unreadable_root`, `session_watch_replaced_directory`
  (`launcher/src/run/cli.rs`); `vm-cli`
  ("protectHostExecuted: worktree and submodule in the project, missing
  paths, turned off", "protectHostExecuted: paths that appear while the
  tool runs are reported at exit", "a planted link cannot choose the next
  project"); `vm-cli-grants` ("projectReadOnly").

## 8.2 `allowNixDaemon`

- **What.** Binds a Nix daemon socket, the host's readable Nix
  configuration and the whole `/nix/store`, and puts Nix on `PATH`. By
  default (`nixDaemonTrust = "untrusted"`) the socket belongs to a proxy
  that the launcher starts for each launch: `nix daemon --force-untrusted`
  from the entry's Nix package, in a bubblewrap sandbox of its own, with a
  clean environment and the host's Nix configuration only (never the
  user's). The proxy treats the tool as
  an untrusted client and forwards its requests to the host's daemon. With
  `nixDaemonTrust = "inherit"` the sandbox gets the host daemon's socket
  directly, and the tool has your own trust.
- **Why.** Some tools must run `nix`. The option is off by default because
  of the risks below. The proxy exists because many users are in
  `trusted-users` (for remote deployment or extra caches), and a tool that
  connects with their trust is equivalent to root.
- **Risk.** The tool can build and realise arbitrary derivations, read the
  whole store and fill the disk. Without `network`, the daemon still
  downloads on its behalf. Through the proxy, the tool cannot pass
  restricted settings (`sandbox`, `builders`, substituters other than
  the host's `substituters` and `trusted-substituters`, and others),
  import paths without a trusted signature, or build input-addressed
  derivations directly, even if you are a trusted user. Two risks stay
  with the proxy:
  - with `nix.settings.sandbox = "relaxed"`, the daemon honours
    `__noChroot` for any client, untrusted ones included, and with
    `false` it builds everything unsandboxed;
  - fixed-output builds run in the host's network namespace, so the tool
    reaches loopback services and abstract sockets and reads their answers
    in the build log.

  With `"inherit"`, or when the proxy is unavailable, a trusted user gives
  the tool root-equivalent access. The proxy is one more process per
  launch. It parses the tool's requests outside the tool's sandbox, but
  runs the same daemon code that already parses them as root, inside a
  sandbox that has only the store, the host's readable Nix configuration,
  the host daemon's socket and its own socket, and that cannot create
  further user namespaces. It has no seccomp filter of its own. The
  proxy needs Nix's experimental feature
  `daemon-trust-override`, which may change between Nix versions and which
  other implementations may lack. The wrapper build checks it: it runs the
  handshake against `nix daemon --stdio --force-untrusted` and expects the
  answer "not trusted". If that Nix refuses the command or answers
  otherwise, the sandbox gets the host's socket directly and the build log
  says so; a check that hangs, crashes or cannot run the Nix package on
  the build machine fails the build instead. The
  report, made from the configuration, still reads "untrusted client if
  Nix supports it" for such an entry. A proxy that does not start, or that
  answers anything other than "not trusted", stops the launch instead.
  The proxy passes the settings of `/etc/nix` to the daemon as a trusted
  client: this assumes that the daemon runs with that configuration, as
  on NixOS.
- **Default.** Off. When on, `nixDaemonTrust = "untrusted"`. The module
  warns for every entry. It also warns for an entry without `network`,
  for a Nix sandbox setting other than `true`, and for a non-root trusted
  user when an entry uses `"inherit"`. The NixOS module reads
  `trusted-users`, `extra-trusted-users` and `sandbox` (with its other
  names `build-use-sandbox` and `build-use-chroot`) from `nix.settings`
  and `nix.extraOptions`, and names the `include` lines it cannot read.
  When the sandbox uses the host's socket directly, the launcher asks
  the daemon at each launch whether you are trusted and, if so, prints
  `allowNixDaemon: you are a trusted Nix user; this tool has
  root-equivalent access through the daemon`. This covers Home Manager
  and hosts other than NixOS, whose daemon settings the module cannot see.
  The report marks the entry `CHECK`.
- **Who is affected.** CLI sandboxes with `allowNixDaemon = true`. Tools
  that need a trusted client inside the sandbox stop working with the
  default: copying unsigned paths into the store, `--option substituters`
  or `builders`, and other trusted settings. The most common case is a
  flake whose `nixConfig` sets `extra-substituters` and
  `extra-trusted-public-keys` (a Cachix cache, accepted with
  `accept-flake-config`): through the proxy the daemon ignores them, and
  Nix builds from source what it would have downloaded. Add such caches
  to the host's `nix.settings.substituters` (or `trusted-substituters`)
  and `trusted-public-keys` instead. Commands that build from a
  derivation file, realise or substitute work as before.
- **How to decide.** Turn the option on only for tools that must run
  `nix`. Keep the default trust unless the tool needs one of the trusted
  operations above. Use `"inherit"` only when you are not a trusted user,
  or when you accept that the tool is equivalent to root.
- **Recommended.** `nixDaemonTrust = "untrusted"` (the default),
  `nix.settings.sandbox = true`, no unauthenticated services on loopback,
  and a Nix package that passes the build check (the launch then shows no
  trusted-user warning).

  ```nix
  nix.settings.sandbox = true;
  security.flatnix.cli.agent = {
    package = pkgs.my-agent;
    allowNixDaemon = true;
    # nixDaemonTrust = "untrusted";  # the default
  };
  ```
- **Evidence.** `launcher/src/run/nixdaemon.rs` (proxy, handshake, the
  choice between proxy and host socket, unit tests),
  `launcher/tests/run_refusals_cli.rs` (the dry run binds the proxy's
  socket directory, not the host's), the build check in
  `lib/mkprofile/flatnix_mkprofile/wrapcli.py`
  (`NixDaemonTrust` unit tests, and `lib-tests` with the pinned Nix),
  warnings in `modules/cli.nix` and `modules/nixos.nix` (`eval-cli`);
  [cli-sandbox.md §5.9](../cli-sandbox.md). Check: `vm-cli-grants`
  ("allowNixDaemon": a trusted user's tool reports `trusted: false` in
  `nix store info` and the proxy ends with the sandbox; "allowNixDaemon,
  nixDaemonTrust = inherit": `trusted: true` and the launch warning).

## 8.3 Other cli grants

| Grant | Default | Risk |
|---|---|---|
| `network` | off | the host network namespace: anything reachable, loopback services included, as for a GUI app with the network ([6.6](06-host-exposure.md#66-apps-with-the-network-reach-services-on-the-hosts-loopback)); `cli.<name>.networkMode` can give the tool a private network namespace instead ([6.5](06-host-exposure.md#65-network-control-a-private-namespace-through-pasta)). Where Landlock is not used, also the host's abstract sockets, the X server's among them: with an X server that accepts local clients without a cookie that is X11 access to your desktop without any X11 grant. The launcher warns at each launch then (1.2). On a host whose kernel has Landlock, set `cli.<name>.landlock = "require"` for networked agents |
| `landlock` | `null`: the global `landlock` | `"off"` leaves a networked entry with the host's abstract sockets, without a launch warning; the report marks it `CHECK` (1.2) |
| `allowSshAgent` | off | every key in your agent can be used, for any host, while the tool runs: to authenticate and to sign, for example git commits and tags. The report marks it `CHECK` |
| `portals` | off | a session bus filtered to the desktop portals |
| `allowUserNamespaces` | off | the flatnix-only `userns` seccomp variant: namespaces, `chroot` and the mount calls a nested bubblewrap needs; more kernel attack surface than the GUI option (1.1). Packet filter configuration stays refused (`NETLINK_NETFILTER`, the x_tables socket options; not with `multiarch`), and so does io_uring (`ENOSYS`), so a tool that sets up a firewall in its own network namespace fails at that step and one that needs io_uring fails. Prefer turning the tool's own sandbox off |
| `binds`, `inheritPath`, `permissions` | none | what you grant. The main risk is code the host later runs from a read-write bind: a host program that runs or loads files from it (hooks, plugins, a settings file that defines commands) runs what the tool wrote ([cli-sandbox.md §4.3](../cli-sandbox.md#43-residual-host-escape-code-you-run-later)); `readOnly` covers only the paths it names. A bound configuration file is readable with any token in it. Binds of the runtime directory, of a path in it or of a directory above it (`/run`, `/run/user`) and of `/nix` are refused, and so are binds at, under or above the paths `extraBinds` refuses (`/run/dbus`, `/run/systemd`, `/run/flatpak`, `/proc`, `/nix/var`, `/tmp/.X11-unix`; so also `/tmp`), of your home or above it, and of `~/.var`. The report marks the SSH agent socket and the network with `landlock = "off"`, whether an option or `permissions` grants them, and marks read-write binds into a home directory, host-escape grants (in `permissions` or as binds), runtime-directory grants in `permissions`, writable home grants in `permissions` (also as absolute paths such as `/home/<user>/…`), and user namespaces together with a socket of a service that identifies its clients by `/.flatpak-info`, each with a `CHECK` |

The report's `CHECK` lines for `binds` and `permissions` come from the
same generic classifiers as the GUI report's (4.3, 6.3); they name the
grant, not a tool. Review each one: keep binds into your home read-only
where the tool only reads, and drop a host-escape grant unless the tool
needs to run code on the host.

Evidence: [Using CLI sandboxes](../cli-sandbox.md#using-cli-sandboxes),
[the report](../cli-sandbox.md#report). Checks: `eval-cli`,
`vm-cli-grants` (with `allowUserNamespaces`: a nested bubblewrap, also
with `--unshare-net`, runs; `NETLINK_NETFILTER` and
`IPT_SO_SET_REPLACE` are refused in the tool's own network namespace, and
`io_uring_setup` fails with `ENOSYS`), `seccomp-behaviour`,
`vm-cli` (the report's `CHECK` for a read-write bind and for the SSH
agent), `test_report_checks`, `test_cli_report` and
`test_bind_source_above_runtime_dir`, `test_bind_source_refused_like_extra_binds`
and `test_report_checks_from_merged_grants` in `lib/tests/test_mkprofile.py`,
`user_binds`, `bind_sources_refused_like_extra_binds` and
`user_bind_refuses_before_create` in `launcher/src/run/cli.rs` (binds of
the runtime directory, above it, of `/nix` and of the `extraBinds`
refused paths refused, before `create`), `eval-cli` (the same at
evaluation), and for `network` without Landlock the checks in 1.2.

## 8.4 An unsandboxed copy earlier on `PATH`

- **What.** NixOS installs `cli.<name>` wrappers into the system profile
  with high priority, which wins only inside that profile. Home Manager
  installs its `cli.<name>` wrappers into `home.packages` the same way.
- **Why.** A package's priority only orders packages within one profile.
  The order of profiles on `PATH` is set by the session, not by flatnix.
- **Risk.** A copy of the same tool that comes first on `PATH` runs
  unsandboxed:
  - a per-user profile (`users.users.<name>.packages`, Home Manager's
    `home.packages`) or `~/.nix-profile` (`nix profile install`), which
    come before the system profile;
  - `~/.local/bin`;
  - `nix run`, `nix shell` and dev shells (`nix develop`, `devShells`),
    which put the unwrapped tool first on `PATH`;
  - with Home Manager's `useUserPackages`, `users.users.<name>.packages`
    next to a Home Manager cli wrapper: both are merged into one per-user
    profile at the same priority, and either can win.

  A copy bundled elsewhere, such as an editor extension that ships its own
  binary of the tool, runs unsandboxed whatever `PATH` says.
- **Default.** The NixOS module warns at evaluation time when
  `users.users.<name>.packages`, or `home-manager.users.<name>.home.packages`
  with the Home Manager NixOS module, holds a copy of a cli entry's
  package, and when with `useUserPackages` `users.users.<name>.packages`
  holds a copy of a Home Manager cli entry's package. A copy matches by
  `lib.getName` or `meta.mainProgram`, or by a name in the entry's
  `programs`. The warning names the entry, the copy, the profile and the
  user. A copy in the wrapper's own profile does not warn: there the
  wrapper's priority wins. `flatnix check` reports a copy earlier on `PATH`
  for the user who runs it, which covers `~/.nix-profile`, `~/.local/bin`
  and the shell it runs in.
- **Who is affected.** Users who also have the tool installed outside the
  CLI sandbox entry, or who start it from a dev shell or an editor.
- **How to decide.** Check where else the tool is installed for each user,
  and how your editor and dev shells start it.
- **Recommended.** Install the tool only through the CLI sandbox entry, or
  use the Home Manager `cli` option for that user, and remove the copies
  the warning or `flatnix check` names. Do not add the tool to a dev
  shell's packages.
- **Evidence.** [An unsandboxed copy earlier on `PATH`](../cli-sandbox.md#an-unsandboxed-copy-earlier-on-path)
  in the CLI sandbox guide. The high priority is asserted in
  `lib/tests/default.nix` ("cli: not a hiPrio wrapper"). `eval-cli` (a
  copy in `users.users.alice.packages` warns, also when it matches only
  by `meta.mainProgram` or by the entry's `programs`; a copy in the system
  profile, a copy next to the cli wrapper in the same list, another
  package and no copy do not),
  `eval-home-manager-guards` (a NixOS entry with a copy in Home Manager's
  `home.packages` and a Home Manager entry with a copy in
  `users.users.alice.packages` warn; a Home Manager entry with the copy in
  its own `home.packages` does not) and `launcher/tests/flatnix_check_cli.rs`.
  Not covered: `nix run`, `nix shell`, dev shells and bundled copies are
  not visible at evaluation time.
