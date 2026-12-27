# SPDX-License-Identifier: GPL-3.0-or-later
#
# vm-cli / vm-cli-grants: sandboxes for command-line tools
# (docs/cli-sandbox.md 8). The tool is a stand-in agent (agent.py), wrapped
# through `security.flatnix.cli.*` under several entry names, each with its
# own copy of the script (so that their bin/ names do not collide).
#
#   vm-cli (part = "base"): project access and visibility, private home and
#     its persistence, the generic options a user sets to work on a git
#     checkout (projectRootMarkers, binds), the built-in protectHostExecuted
#     default (the one documented exception to the no-per-tool-knowledge
#     rule: a repository's configuration and hooks, .envrc, .direnv
#     read-only when present, also with a linked worktree and a submodule;
#     commits still work; `[ ]` turns it off; the same for the directories
#     directly below the root (a directory of checkouts); paths created
#     while the tool runs are reported at exit, also when it is killed; a
#     planted link refuses the launch), network on/off,
#     Landlock IPC scoping (a host abstract socket is EPERM), no host theming, no session
#     bus, Nix daemon or SSH agent, environment allowlist, seccomp, the
#     store, C1 refusals, planted symbolic links, flatnix-shell, the
#     terminal (pty, TIOCSTI, terminfo), exit codes and signals, the
#     synthesized /etc/hostname, every entry with its grants in
#     system.build.flatnixReport; C2 against a host that has the sockets
#     (stand-in listeners for Wayland, X11, PipeWire, PulseAudio and the
#     accessibility bus, and the document portal's mount): none is there
#     or reachable; `portals` (the session module's document portal): the
#     portal grants a document to org.flatnix.cli.<name>, and the
#     filtered bus hides and refuses everything else (host names, also by
#     unique name, systemd, flatpak-session-helper, BecomeMonitor,
#     UpdateActivationEnvironment, names outside the entry's ID); a
#     listener on an X11 TCP port: a networked entry warns at its first
#     start in the login session only, an entry without the network never.
#   vm-cli-grants (part = "grants"): allowSshAgent, allowNixDaemon (with the
#     host's Nix configuration: nix.conf through /etc/static, a netrc only
#     root can read left out; a trusted user's tool is an untrusted client
#     through the per-instance proxy, which ends with the sandbox; with
#     nixDaemonTrust = "inherit" it is trusted and the launcher says so),
#     allowUserNamespaces (with a nested
#     bubblewrap), homePerProject, inheritPath, projectReadOnly, the
#     readOnly paths of a read-write bind, a bind of an administrator's
#     rules below /etc, a read-write bind above the
#     directories every sandbox hides, and read-write binds and grants that
#     hold the project.
{
  pkgs,
  flatnixModule,
  common,
  part ? "base",
  ...
}:

let
  mkAgent =
    bin:
    pkgs.runCommand "flatnix-vmtest-${bin}-1.0" { } ''
      mkdir -p $out/bin
      printf '#!${pkgs.runtimeShell}\nexec ${pkgs.python3}/bin/python3 -I ${./agent.py} "$@"\n' \
        > $out/bin/${bin}
      chmod +x $out/bin/${bin}
    '';
  # `portals = true`: the checker (D-Bus, Documents.Add) as the cli tool
  portalsApp = common.mkTestApp {
    pname = "flatnix-vmtest-clipt";
    desktopId = "flatnix-vmtest-clipt";
  };

  # A terminfo entry that only the system profile has (TERMINFO_DIRS check).
  terminfo = pkgs.runCommand "flatnix-vmtest-terminfo" { nativeBuildInputs = [ pkgs.ncurses ]; } ''
    mkdir -p $out/share/terminfo
    printf 'flatnix-vmterm|flatnix VM test terminal,\n\tcols#80, lines#24, bel=^G, clear=\\E[H\\E[2J,\n' > t.src
    tic -o $out/share/terminfo t.src
  '';

  # run-on-pty CMD (as vm-process): CMD under `sh -c` on a new pty; stdin
  # gets "hello" after 3 s.
  onPty = pkgs.writeShellScript "vmtest-on-pty" ''
    exec ${pkgs.coreutils}/bin/timeout 40 ${pkgs.util-linux}/bin/script -q -e -c "$1" /dev/null \
      < <(exec 2>/dev/null; sleep 3; printf 'hello\n'; exec sleep 60)
  '';
  fgCheck = pkgs.writeShellScript "vmtest-fg-check" ''
    exec ${pkgs.python3}/bin/python3 -I -c 'import os; print("SHELLFG", os.tcgetpgrp(0) == os.getpgrp())'
  '';
  httpPort = 18080;
  # a listener on a host abstract unix socket, and a client for the host side
  abstractServer = pkgs.writeText "vmtest-abstract-server.py" ''
    import socket
    s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    s.bind("\0flatnix-vmtest-abstract")
    s.listen(8)
    while True:
        s.accept()[0].close()
  '';
  abstractClient = pkgs.writeText "vmtest-abstract-client.py" ''
    import socket
    socket.socket(socket.AF_UNIX, socket.SOCK_STREAM).connect("\0flatnix-vmtest-abstract")
    print("CONNECTED")
  '';
in
{
  name = "flatnix-cli-${part}";

  nodes.machine =
    { pkgs, ... }:
    {
      # the user session (portals, flatpak-session-helper, a host-only bus
      # name), for C2 and `portals`
      imports = [
        flatnixModule
        common.sessionModule
      ];
      documentation.enable = false;
      environment = {
        systemPackages = [
          pkgs.git
          pkgs.openssh
          terminfo
        ];
        etc = {
          "flatnix-vmtest-http/hello.txt".text = "hello-from-host";
          # allowNixDaemon: a credentials file only root can read (copied,
          # mode 0600) stays out of the sandbox
          "nix/netrc" = {
            text = "machine flatnix-vmtest-cache.invalid login vmtest-netrc-user\n";
            mode = "0600";
          };
          # an administrator's rules for a tool, beside a key that only root
          # can read (neutral names)
          "vmtool/rules.json".text = "vmtool-rules";
          "vmtool/key" = {
            text = "vmtool-key";
            mode = "0600";
          };
        };
      };
      # in the store, in no sandbox's closure
      system.extraDependencies = [ pkgs.hello ];
      # allowNixDaemon: the host's settings reach nix inside (nix.conf is a
      # link into /etc/static, which the sandbox does not have)
      nix.settings = {
        experimental-features = [
          "nix-command"
          "flakes"
        ];
        extra-substituters = [ "http://flatnix-vmtest-cache.invalid" ];
        # allowNixDaemon: alice is a trusted user; the default entry still
        # reaches the daemon as an untrusted client (nixDaemonTrust)
        trusted-users = [
          "root"
          "alice"
        ];
      };
      systemd.services.vmtest-http = {
        wantedBy = [ "multi-user.target" ];
        serviceConfig.ExecStart = "${pkgs.python3}/bin/python3 -m http.server ${toString httpPort} --bind 127.0.0.1 --directory /etc/flatnix-vmtest-http";
      };
      # a host service on an abstract unix socket (Landlock scoping)
      systemd.services.vmtest-abstract = {
        wantedBy = [ "multi-user.target" ];
        serviceConfig.ExecStart = "${pkgs.python3}/bin/python3 -I ${abstractServer}";
      };
      security.flatnix = {
        cli = {
          agent = {
            package = mkAgent "agent";
            network = true;
            extraPackages = [ pkgs.git ];
            envPassthrough = [ "MY_PASSTHROUGH" ];
            env.FIXED_VAR = "fixed";
            # what a user sets to work on git checkouts (docs/cli-sandbox.md,
            # "Using CLI sandboxes"); the
            # repository's configuration and hooks are read-only by default
            # (protectHostExecuted)
            projectRootMarkers = [ ".git" ];
            binds = [
              {
                src = "~/.gitconfig";
                optional = true;
              }
            ];
          };
          offline.package = mkAgent "agent-offline";
          # the built-in protection turned off
          open = {
            package = mkAgent "agent-open";
            protectHostExecuted = [ ];
            extraPackages = [ pkgs.git ];
          };
          # shell only (flatnix-shell -s dev)
          dev = { };
          pt = {
            package = portalsApp;
            programs = [ "flatnix-vmtest-clipt-check" ];
            portals = true;
          };
          ssh = {
            package = mkAgent "agent-ssh";
            allowSshAgent = true;
            extraPackages = [ pkgs.openssh ];
          };
          nixd = {
            package = mkAgent "agent-nix";
            allowNixDaemon = true;
          };
          # the daemon with the user's own trust
          nixd-inherit = {
            package = mkAgent "agent-nix-inherit";
            allowNixDaemon = true;
            nixDaemonTrust = "inherit";
          };
          userns = {
            package = mkAgent "agent-userns";
            allowUserNamespaces = true;
            extraPackages = [
              pkgs.bubblewrap
              pkgs.util-linux
            ];
          };
          pp = {
            package = mkAgent "agent-pp";
            homePerProject = true;
          };
          inherit-path = {
            package = mkAgent "agent-path";
            inheritPath = true;
          };
          ro = {
            package = mkAgent "agent-ro";
            projectReadOnly = [
              ".envrc"
              "missing-dir"
              "conf/run.sh"
            ];
            extraPackages = [ pkgs.git ];
            # a tool's state directory, writable, with what the host later
            # runs or loads kept read-only (neutral names)
            binds = [
              {
                src = "~/.config/vmtool";
                mode = "rw";
                readOnly = [
                  "hooks"
                  "settings.json"
                  "plugins"
                ];
              }
              { src = "/etc/vmtool"; }
            ];
          };
          # a read-write bind above the directories every sandbox hides
          local = {
            package = mkAgent "agent-local";
            binds = [
              {
                src = "~/.local";
                dest = "/srv/local";
                mode = "rw";
                readOnly = [ "share/keep" ];
              }
            ];
          };
          # read-write binds of the directory that holds the project, at its
          # own path and in the private home, and a grant of it
          tree = {
            package = mkAgent "agent-tree";
            binds = [
              {
                src = "/home/alice/tree";
                mode = "rw";
              }
              {
                src = "~/tree";
                mode = "rw";
              }
            ];
          };
          grant = {
            package = mkAgent "agent-grant";
            permissions = [ "--filesystem=~/tree" ];
          };
        };
        cliShell.default = "agent";
      };
    };

  testScript =
    { nodes, ... }:
    common.prelude {
      onPty = "${onPty}";
      fgCheck = "${fgCheck}";
      report = "${nodes.machine.system.build.flatnixReport}";
      unixListen = "${./unixlisten.py}";
      inherit httpPort part;
    }
    + ''
      machine.wait_for_unit("multi-user.target")
      machine.wait_for_unit(f"user@{UID}.service")
      machine.wait_for_open_port(CFG["httpPort"])
      failures: list[str] = []
      PART = CFG["part"]
      HP = f"http://127.0.0.1:{CFG['httpPort']}/hello.txt"


      def soft(cond: bool, msg: str) -> None:
          if not cond:
              machine.log(f"FAIL: {msg}")
              failures.append(msg)


      def ops(bin_: str, cwd: str, oplist: list, env: str = "", err: str = "/tmp/vmcli.err") -> list:
          out = alice(f"cd {shlex.quote(cwd)} && {env} {bin_} ops {shlex.quote(json.dumps(oplist))} 2>{err}")
          m = re.search(r"^OPS (.*)$", out, re.M)
          check(m is not None, f"{bin_}: no OPS line in {out!r}\n{sh(f'cat {err}')}")
          assert m is not None
          return json.loads(m.group(1))


      def rc_of(cmd: str) -> tuple[int, str]:
          status, out = machine.execute(as_alice(f"{cmd} 2>&1"))
          return status, out


      P = f"{HOME}/proj"
      PH = f"{HOME}/.var/cli"

      # ---------------------------------------------------------------- setup
      alice(
          "set -e; git config --global user.name 'Alice Test'; git config --global user.email alice@test; "
          f"mkdir -p {P}/sub; cd {P}; git init -q -b main; echo readme > README; echo SECRET=1 > .env; "
          "git add README; git commit -qm init; printf '#!/bin/sh\\nexit 0\\n' > .git/hooks/pre-commit; "
          "echo 'use flake' > .envrc; mkdir -p .direnv; echo cached > .direnv/profile.rc; "
          f"chmod +x .git/hooks/pre-commit; git worktree add -q {HOME}/proj-wt -b wt; "
          f"mkdir -p {HOME}/other-repo {HOME}/plain {HOME}/.ssh {HOME}/.var/app/org.example.App; "
          f"git -C {HOME}/other-repo init -q; echo key > {HOME}/.ssh/id_test; echo secret > {HOME}/secret.txt; "
          f"echo x > {HOME}/.var/app/org.example.App/data; "
          # a tool's state directory on the host (binds readOnly)
          f"mkdir -p {HOME}/.config/vmtool/hooks; echo 'exit 0' > {HOME}/.config/vmtool/hooks/pre.sh; "
          f"echo '{{}}' > {HOME}/.config/vmtool/settings.json"
      )
      PROTECTED = f"{P}/.git/config {P}/.git/hooks/pre-commit {P}/.envrc {P}/.direnv/profile.rc"
      cfg_before = sh(f"md5sum {PROTECTED}")

      if PART == "base":
          with subtest("project, private home, git, isolation"):
              r = ops("agent", f"{P}/sub", [
                  ["id"],
                  ["read", f"{P}/README"],
                  ["write", f"{P}/sub/new.txt", "from-agent"],
                  ["read", f"{P}/.env"],
                  ["exists", f"{HOME}/other-repo"],
                  ["exists", f"{HOME}/.ssh"],
                  ["exists", f"{HOME}/secret.txt"],
                  ["exists", f"{HOME}/.var/app"],
                  ["listdir", PH],
                  ["write", f"{P}/.git/config", "[core]\n\tfsmonitor = evil\n"],
                  ["write", f"{P}/.git/hooks/pre-commit", "evil"],
                  ["write", f"{P}/.git/hooks/post-checkout", "evil"],
                  ["write", f"{P}/.envrc", "evil"],
                  ["run", "mv", f"{P}/.envrc", f"{P}/.envrc-moved"],
                  ["write", f"{P}/.direnv/profile.rc", "evil"],
                  ["write", f"{P}/.direnv/new.rc", "evil"],
                  ["run", "git", "config", "user.name"],
                  ["run", "git", "config", "--global", "x.y", "z"],
                  ["run", "git", "config", "--local", "x.y", "z"],
                  ["run", "git", "-C", P, "add", "sub/new.txt"],
                  ["run", "git", "-C", P, "commit", "-qm", "agent commit"],
                  ["run", "mv", f"{P}/.git", f"{P}/.git-moved"],
                  ["write", f"{HOME}/realhome.txt", "x"],
                  ["write", "/etc/agent", "x"],
                  ["write", "/nix/store/agent", "x"],
                  ["write", "/agent", "x"],
                  ["mkdir", f"{PH}/agent/.config/agent"],
                  ["write", f"{PH}/agent/.config/agent/state", "persisted"],
                  ["http", HP],
                  ["exists", f"{RUNTIME}/bus"],
                  ["exists", "/run/dbus/system_bus_socket"],
                  ["exists", "/nix/var/nix/daemon-socket/socket"],
                  ["env"],
                  ["syscalls"],
                  ["listdir", "/nix/store"],
              ], env="FOO_SECRET=s3cret MY_PASSTHROUGH=pt SSH_AUTH_SOCK=/tmp/x.sock NIX_REMOTE=daemon DISPLAY=:0 WAYLAND_DISPLAY=wayland-0")
              (ident, readme, wr, dotenv, other, ssh_, secret, varapp, varcli, gcfg, ghook, gnewhook,
               envrc, envrc_mv, direnv, direnv_new, gname, gglobal, glocal, gadd, gcommit, gmove, realhome, etc, store, root, _mk, state,
               http, bus, sysbus, daemon, env, sysc, storelist) = r
              soft(ident["HOME"] == f"{PH}/agent", f"HOME {ident}")
              soft(ident["pw_dir"] == f"{PH}/agent", f"getpwuid home {ident}")
              soft(ident["cwd"] == f"{P}/sub", f"cwd {ident}")
              soft(readme == "readme\n", f"README: {readme!r}")
              soft(wr == "OK" and sh(f"cat {P}/sub/new.txt") == "from-agent", f"project write: {wr}")
              soft(dotenv == "SECRET=1\n", f".env (by design readable): {dotenv!r}")
              soft(not (other or ssh_ or secret or varapp), f"visible: other={other} ssh={ssh_} secret={secret} varapp={varapp}")
              soft(varcli == ["agent"], f"~/.var/cli inside: {varcli}")
              soft(gcfg == "ERR:EROFS" and ghook == "ERR:EROFS" and gnewhook == "ERR:EROFS",
                   f"repository metadata writable: config={gcfg} hook={ghook} new hook={gnewhook}")
              soft(envrc == "ERR:EROFS" and envrc_mv[0] != 0 and direnv == "ERR:EROFS" and direnv_new == "ERR:EROFS",
                   f"host-executed files writable: .envrc={envrc} mv={envrc_mv} .direnv={direnv} new={direnv_new}")
              soft(gname[0] == 0 and gname[1].strip() == "Alice Test", f"git config user.name: {gname}")
              soft(gglobal[0] != 0 and glocal[0] != 0, f"git config --global/--local succeeded: {gglobal} {glocal}")
              soft(gadd[0] == 0 and gcommit[0] == 0, f"commit inside: {gadd} {gcommit}")
              soft("agent commit" in alice(f"git -C {P} log --oneline"), "the commit is not on the host")
              soft(gmove[0] != 0, f".git could be moved: {gmove}")
              soft(machine.execute(f"test -e {HOME}/realhome.txt")[0] != 0, "a write to the real home reached the host")
              soft(etc.startswith("ERR") and store.startswith("ERR") and root.startswith("ERR"), f"writes: /etc={etc} store={store} /={root}")
              soft(state == "OK", f"private home write: {state}")
              soft(http == "OK:hello-from-host", f"network: {http}")
              soft(not (bus or sysbus or daemon), f"sockets visible: bus={bus} system={sysbus} nix-daemon={daemon}")
              for k in ("FOO_SECRET", "SSH_AUTH_SOCK", "NIX_REMOTE", "DISPLAY", "WAYLAND_DISPLAY",
                        "DBUS_SESSION_BUS_ADDRESS", "DBUS_SYSTEM_BUS_ADDRESS", "HOST_XDG_CONFIG_HOME",
                        "FLATPAK_SANDBOX_DIR", "FONTCONFIG_FILE"):
                  soft(k not in env, f"{k} in the environment: {env.get(k)!r}")
              soft(env.get("MY_PASSTHROUGH") == "pt" and env.get("FIXED_VAR") == "fixed", "envPassthrough/env")
              soft(env.get("XDG_CONFIG_HOME") == f"{PH}/agent/.config", f"XDG_CONFIG_HOME {env.get('XDG_CONFIG_HOME')}")
              soft(env.get("FLATPAK_ID") == "org.flatnix.cli.agent", f"FLATPAK_ID {env.get('FLATPAK_ID')}")
              soft(all(e.startswith("/nix/store/") for e in env["PATH"].split(":")), f"PATH {env['PATH']}")
              soft(sysc.get("unshare_newuser") == "EPERM", f"unshare(NEWUSER): {sysc}")
              hello = CFG["hello"].split("/")[-1]
              soft(hello not in storelist, "/nix/store lists a path outside the closure")
              soft(sh(f"md5sum {PROTECTED}") == cfg_before, "host-executed files changed on the host")
              soft(machine.execute(f"test -e {P}/.git/hooks/post-checkout")[0] != 0, "a new hook reached the host")
              soft(sh(f"cat {PH}/agent/.config/agent/state") == "persisted", "private home not on the host")

          with subtest("the private home persists; other entries see their own"):
              (st,) = ops("agent", P, [["read", f"{PH}/agent/.config/agent/state"]])
              soft(st == "persisted", f"second run: {st}")
              ident, varcli, other_home, http = ops("agent-offline", P, [
                  ["id"], ["listdir", PH], ["exists", f"{PH}/agent"], ["http", HP]])
              soft(ident["HOME"] == f"{PH}/offline", f"offline HOME {ident}")
              soft(varcli == ["offline"] and not other_home, f"offline sees {varcli}")
              soft(http.startswith("ERR"), f"offline entry reached the network: {http}")
              # the defaults know no repository layout and no tool's
              # configuration: the project is the working directory, and
              # nothing of the user's git configuration is bound
              ident, readme, dotgit, gcfg = ops("agent-offline", f"{P}/sub", [
                  ["id"], ["exists", f"{P}/README"], ["exists", f"{P}/.git"], ["exists", f"{PH}/offline/.gitconfig"]])
              soft(ident["cwd"] == f"{P}/sub" and not readme and not dotgit, f"default project: {ident} {readme} {dotgit}")
              soft(not gcfg, "a git configuration file was bound by default")

          with subtest("Landlock IPC scoping (security.flatnix.landlock)"):
              # a cli profile takes the global landlock option ("auto"): the
              # host's abstract unix sockets are out of reach even with the
              # host network namespace; TCP on the loopback is not
              machine.wait_until_succeeds("ss -xl | grep -q '@flatnix-vmtest-abstract'")
              ABS = "\0flatnix-vmtest-abstract"
              host_ok = alice("${pkgs.python3}/bin/python3 -I ${abstractClient}")
              soft(host_ok.strip() == "CONNECTED", f"host abstract socket: {host_ok!r}")
              absr, http = ops("agent", P, [["unix", ABS], ["http", HP]])
              soft(absr == "ERR:EPERM", f"host abstract socket from the agent: {absr}")
              soft(http.startswith("OK:"), f"loopback TCP with Landlock: {http}")

          with subtest("no host theming (security.flatnix.hostTheming)"):
              # the host's toolkit configuration and themes stay outside a
              # cli sandbox: no host theming mounts or variables
              alice(
                  f"set -e; mkdir -p {HOME}/.config/gtk-3.0 {HOME}/.local/share/themes/HostTheme {HOME}/.icons/HostCursor; "
                  f"echo '[Settings]' > {HOME}/.config/gtk-3.0/settings.ini; "
                  f"echo x > {HOME}/.local/share/themes/HostTheme/index.theme; "
                  f"echo x > {HOME}/.icons/HostCursor/index.theme"
              )
              ucfg, ushare, qtp, tenv = ops("agent", P, [
                  ["exists", "/run/host/user-config"],
                  ["exists", "/run/host/user-home-share"],
                  ["exists", "/run/host/qt-plugins"],
                  ["env"],
              ])
              soft(not (ucfg or ushare or qtp), f"host theming mounts: user-config={ucfg} user-home-share={ushare} qt-plugins={qtp}")
              soft("XCURSOR_PATH" not in tenv, f"XCURSOR_PATH {tenv.get('XCURSOR_PATH')!r}")
              soft("/run/host/user-config" not in tenv.get("XDG_CONFIG_DIRS", ""), f"XDG_CONFIG_DIRS {tenv.get('XDG_CONFIG_DIRS')!r}")

          with subtest("linked worktree: only the project is visible"):
              # the launcher does not follow a `.git` file: the main
              # checkout's git directory is outside this project and stays
              # invisible (docs/cli-sandbox.md 5.4)
              wt_git = sh(f"cat {HOME}/proj-wt/.git")
              r = ops("agent", f"{HOME}/proj-wt", [
                  ["id"],
                  ["exists", f"{P}/.git"],
                  ["run", "git", "status"],
                  ["write", f"{P}/README", "x"],
                  # protectHostExecuted: `.git` is a file here; the file
                  # itself is read-only, so it cannot be pointed at a git
                  # directory the tool made
                  ["write", f"{HOME}/proj-wt/.git", "gitdir: /tmp/evil\n"],
                  ["run", "mv", f"{HOME}/proj-wt/.git", f"{HOME}/proj-wt/.git-moved"],
                  ["write", f"{HOME}/proj-wt/.git/config", "x"],
              ])
              soft(r[0]["cwd"] == f"{HOME}/proj-wt", f"worktree cwd: {r[0]}")
              soft(not r[1] and r[2][0] != 0, f"main repository visible from the worktree: {r[1:3]}")
              soft(sh(f"cat {P}/README") == "readme\n", f"main checkout changed from the worktree: {r[3]}")
              soft(r[4] == "ERR:EROFS" and r[5][0] != 0 and r[6].startswith("ERR"),
                   f"worktree .git file writable: {r[4:]}")
              soft(sh(f"cat {HOME}/proj-wt/.git") == wt_git, "the worktree's .git file changed on the host")

          with subtest("protectHostExecuted: worktree and submodule in the project, missing paths, turned off"):
              # a linked worktree inside the project shares the protected
              # configuration and hooks; commits from it still work
              alice(f"git -C {P} worktree add -q {P}/wt-in -b wt-in")
              r = ops("agent", P, [
                  ["run", "git", "-C", f"{P}/wt-in", "config", "x.y", "z"],
                  ["write", f"{P}/wt-in/f.txt", "wt"],
                  ["run", "git", "-C", f"{P}/wt-in", "add", "f.txt"],
                  ["run", "git", "-C", f"{P}/wt-in", "commit", "-qm", "worktree commit"],
              ])
              soft(r[0][0] != 0 and r[1] == "OK" and r[2][0] == 0 and r[3][0] == 0, f"worktree in the project: {r}")
              soft("worktree commit" in alice(f"git -C {P} log --oneline wt-in --"), "the worktree commit is not on the host")
              soft(sh(f"md5sum {PROTECTED}") == cfg_before, "host-executed files changed through the worktree")
              # a submodule checkout as the project: its `.git` file is
              # read-only, its git directory (in the superproject) invisible
              alice(f"mkdir -p {HOME}/subsrc && cd {HOME}/subsrc && git init -q && echo s > s && git add s && git commit -qm s && "
                    f"cd {P} && git -c protocol.file.allow=always submodule add -q {HOME}/subsrc mod && git commit -qm mod")
              mod_git = sh(f"cat {P}/mod/.git")
              # `submodule add` changed .git/config on the host
              cfg_before = sh(f"md5sum {PROTECTED}")
              r = ops("agent", f"{P}/mod", [
                  ["id"],
                  ["exists", f"{P}/.git"],
                  ["write", f"{P}/mod/.git", "gitdir: /tmp/evil\n"],
                  ["write", f"{P}/mod/s", "changed"],
              ])
              soft(r[0]["cwd"] == f"{P}/mod" and not r[1], f"submodule as project: {r[:2]}")
              soft(r[2] == "ERR:EROFS" and r[3] == "OK", f"submodule .git file: {r[2:]}")
              soft(sh(f"cat {P}/mod/.git") == mod_git, "the submodule's .git file changed on the host")
              alice(f"git -C {P}/mod checkout -q -- s")
              # a missing path is left alone: nothing appears in the
              # project on the host, and the tool can create it (§4.3)
              P5 = f"{HOME}/proj5"
              alice(f"mkdir -p {P5} && echo x > {P5}/f")
              (lst,) = ops("agent", P5, [["listdir", P5]])
              soft(lst == ["f"] and sh(f"ls -A {P5}").split() == ["f"], f"mount points left in the project: {lst}")
              (c,) = ops("agent", P5, [["write", f"{P5}/.envrc", "created"]])
              soft(c == "OK", f"a missing .envrc: {c}")
              # a link planted at a default path refuses the next launch;
              # the message names it, says that the tool may have planted
              # it, and which entry to drop if the user made it
              alice(f"ln -s /tmp {P5}/.direnv")
              status, out = rc_of(f"cd {P5} && agent ops '[[\"id\"]]'")
              soft(status == 125 and f"{P5}/.direnv is a symbolic link" in out and "planted" in out
                   and "drop .direnv from protectHostExecuted" in out,
                   f"planted link at a default path: {status} {out!r}")
              alice(f"rm {P5}/.direnv {P5}/.envrc")
              # a directory of checkouts as the project: the directories
              # directly below the root are protected as the root would be;
              # the rest of them stays writable, no notice
              W = f"{HOME}/ws"
              alice(f"mkdir -p {W}/repo1 {W}/env1 {W}/notes && git -C {W}/repo1 init -q && echo 'use flake' > {W}/env1/.envrc")
              ws_before = sh(f"md5sum {W}/repo1/.git/config {W}/env1/.envrc")
              r = ops("agent", W, [
                  ["write", f"{W}/repo1/.git/config", "[core]\n\tfsmonitor = evil\n"],
                  ["write", f"{W}/repo1/.git/hooks/pre-commit", "evil"],
                  ["write", f"{W}/env1/.envrc", "evil"],
                  ["run", "mv", f"{W}/repo1", f"{W}/repo1-moved"],
                  ["write", f"{W}/repo1/README", "ok"],
                  ["write", f"{W}/env1/notes.txt", "ok"],
                  ["write", f"{W}/notes/n.txt", "ok"],
              ], err="/tmp/vmcli-ws.err")
              ws_err = sh("cat /tmp/vmcli-ws.err")
              soft(r[0] == "ERR:EROFS" and r[1] == "ERR:EROFS" and r[2] == "ERR:EROFS" and r[3][0] != 0,
                   f"directory of checkouts: a checkout's host-executed paths writable: {r[:4]}")
              soft(r[4:] == ["OK", "OK", "OK"], f"directory of checkouts: the checkouts are not writable: {r[4:]}")
              soft(sh(f"md5sum {W}/repo1/.git/config {W}/env1/.envrc") == ws_before, "a checkout's protected files changed on the host")
              soft("not protected" not in ws_err, f"directory of checkouts: a notice: {ws_err!r}")
              status, out = rc_of(f"cd {W}/repo1 && agent ops '[[\"write\", \"{W}/repo1/.git/config\", \"x\"]]'")
              soft(status == 0 and "not protected" not in out and "ERR:EROFS" in out, f"inside the checkout: {status} {out!r}")
              # turned off (protectHostExecuted = [ ]): writable again
              alice(f"cp {P}/.git/config /tmp/vmcli-config.bak")
              r = ops("agent-open", P, [
                  ["write", f"{P}/.git/hooks/post-merge", "open"],
                  ["write", f"{P}/.envrc", "open"],
                  ["run", "git", "config", "--local", "x.open", "1"],
              ])
              soft(r[0] == "OK" and r[1] == "OK" and r[2][0] == 0, f"protectHostExecuted = [ ]: {r}")
              soft(sh(f"cat {P}/.envrc") == "open" and alice(f"git -C {P} config x.open").strip() == "1",
                   "protectHostExecuted = [ ]: the writes did not reach the host")
              alice(f"cd {P} && rm .git/hooks/post-merge && cp /tmp/vmcli-config.bak .git/config && echo 'use flake' > .envrc")
              soft(sh(f"md5sum {PROTECTED}") == cfg_before, "test cleanup")

          with subtest("protectHostExecuted: paths that appear while the tool runs are reported at exit"):
              P6 = f"{HOME}/proj6"
              alice(f"mkdir -p {P6}/sub && echo x > {P6}/f")

              def agent_ops(cwd: str, oplist: list) -> tuple[int, str]:
                  return rc_of(f"cd {shlex.quote(cwd)} && agent ops {shlex.quote(json.dumps(oplist))}")

              # a session that creates nothing prints nothing
              status, out = agent_ops(P6, [["write", f"{P6}/f", "y"], ["write", f"{P6}/sub/g", "y"]])
              soft(status == 0 and "appeared" not in out, f"nothing created: {status} {out!r}")
              # an .envrc, a new repository at the root and one below it
              status, out = agent_ops(P6, [
                  ["write", f"{P6}/.envrc", "evil"],
                  ["run", "git", "init", "-q"],
                  ["run", "git", "init", "-q", "sub"],
              ])
              soft(status == 0 and f".envrc appeared in {P6} while the tool ran" in out
                   and re.search(rf"(?m)^\S+: \.git appeared in {re.escape(P6)} ", out) is not None
                   and f"sub/.git appeared in {P6}" in out,
                   f"created paths not reported: {status} {out!r}")
              # also when the session ends with a signal to the launcher
              late = json.dumps([["run", "sh", "-c", "git init -q late; sleep 60"]])
              status, out = rc_of(f"cd {P6} && timeout -s TERM 10 agent ops {shlex.quote(late)}")
              soft(status == 124 and f"late/.git appeared in {P6}" in out, f"session ended by SIGTERM: {status} {out!r}")
              # the next session: they exist, so they are protected and not
              # reported again
              status, out = agent_ops(P6, [["write", f"{P6}/.envrc", "x"], ["write", f"{P6}/.git/config", "x"]])
              soft(status == 0 and out.count("ERR:EROFS") == 2 and "appeared" not in out, f"next session: {status} {out!r}")
              alice(f"rm -rf {P6}")
              # a new directory that has none of the paths is no news
              alice(f"mkdir -p {P6}")
              status, out = agent_ops(P6, [
                  ["mkdir", f"{P6}/.github/workflows"],
                  ["write", f"{P6}/.github/workflows/ci.yml", "x"],
              ])
              soft(status == 0 and "appeared" not in out, f"a .github with a workflow only: {status} {out!r}")
              status, out = agent_ops(P6, [["mkdir", f"{P6}/.claude"], ["write", f"{P6}/.claude/settings.local.json", "x"]])
              soft(status == 0 and f".claude appeared in {P6}" in out and "it has .claude/settings.local.json" in out,
                   f"new agent settings not reported: {status} {out!r}")
              alice(f"rm -rf {P6}")

          with subtest("protectHostExecuted: project settings of coding agents"):
              # hooks and MCP servers that an agent on the host would run
              P7 = f"{HOME}/proj7"
              alice(f"mkdir -p {P7}/.claude/hooks {P7}/.claude/skills/mine {P7}/.codex && cd {P7} && echo '{{}}' > .claude/settings.json && "
                    "echo 'exit 0' > .claude/hooks/check.sh && echo '{}' > .mcp.json")
              agent_files = f"{P7}/.claude/settings.json {P7}/.claude/hooks/check.sh {P7}/.mcp.json"
              files_before = sh(f"md5sum {agent_files}")
              r = ops("agent", P7, [
                  ["write", f"{P7}/.claude/settings.json", "evil"],
                  ["write", f"{P7}/.claude/hooks/check.sh", "evil"],
                  ["write", f"{P7}/.claude/hooks/new.sh", "evil"],
                  ["write", f"{P7}/.codex/config.toml", "evil"],
                  ["write", f"{P7}/.mcp.json", "evil"],
                  # as many programs save a file
                  ["replace", f"{P7}/.claude/settings.json", "evil"],
                  ["replace", f"{P7}/.mcp.json", "evil"],
                  ["run", "mv", f"{P7}/.claude", f"{P7}/.claude-moved"],
                  ["write", f"{P7}/.claude/notes.txt", "ok"],
                  ["mkdir", f"{P7}/.claude/skills/new"],
                  ["write", f"{P7}/.claude/skills/mine/run.sh", "evil"],
              ])
              soft(r[:5] == ["ERR:EROFS"] * 5, f"agent settings writable: {r[:5]}")
              soft(r[5:7] == ["ERR:EBUSY"] * 2 and r[7][0] != 0, f"agent settings replaced: {r[5:8]}")
              soft(r[8] == "OK", f"other files in .claude: {r[8]}")
              soft(r[9:] == ["ERR:EROFS"] * 2, f"skills writable: {r[9:]}")
              soft(sh(f"md5sum {agent_files}") == files_before, "agent settings changed on the host")
              # a first skill is possible, and reported at exit
              alice(f"rm -rf {P7}/.claude/skills")
              status, out = agent_ops(P7, [["mkdir", f"{P7}/.claude/skills"]])
              soft(status == 0 and f".claude/skills appeared in {P7}" in out, f"new skills not reported: {status} {out!r}")
              # a linked skills directory, and the way out
              alice(f"rmdir {P7}/.claude/skills && ln -s ../skills {P7}/.claude/skills")
              status, out = agent_ops(P7, [["id"]])
              soft(status == 125 and f"{P7}/.claude/skills is a symbolic link" in out
                   and "drop .claude/skills from protectHostExecuted" in out, f"linked skills: {status} {out!r}")
              alice(f"rm -rf {P7}")

          with subtest("project root refusals"):
              status, out = rc_of(f"cd {HOME}/plain && agent ops '[[\"id\"]]'")
              soft(status == 0 and f"{HOME}/plain" in out and "no .git at or above" in out, f"plain dir: {status} {out!r}")
              status, out = rc_of(f"cd {HOME} && agent ops '[[\"id\"]]'")
              soft(status == 125 and "home directory" in out, f"home as project: {status} {out!r}")
              alice(f"mkdir -p {HOME}/.git {HOME}/sub2")
              status, out = rc_of(f"cd {HOME}/sub2 && agent ops '[[\"id\"]]'")
              soft(status == 125 and "projectRootMarkers" in out, f"home repository: {status} {out!r}")
              alice(f"rmdir {HOME}/.git")
              status, out = rc_of(f"cd {HOME}/.var && agent ops '[[\"id\"]]'")
              soft(status == 125, f"~/.var as project: {status} {out!r}")
              # a directory every user can write holds other programs'
              # sockets, some of which run commands on the host, and so does
              # a directory that holds one (/var holds /var/tmp)
              for d in ("/tmp", "/var/tmp"):
                  status, out = rc_of(f"cd {d} && agent ops '[[\"id\"]]'")
                  soft(status == 125 and "every user can write" in out, f"{d} as project: {status} {out!r}")
              for d in ("/tmp", "/var"):
                  status, out = rc_of(f"flatnix-shell -s agent {d} -- pwd")
                  soft(status == 125 and "every user can write" in out, f"flatnix-shell {d}: {status} {out!r}")
              alice("mkdir -p /tmp/vmcli-own")
              status, out = rc_of("cd /tmp/vmcli-own && agent ops '[[\"id\"]]'")
              soft(status == 0, f"own directory below /tmp: {status} {out!r}")

          with subtest("a planted link cannot choose the next project"):
              # a link the tool plants in its project
              # (`notes -> ~/.ssh`) must not make ~/.ssh the project when the
              # user later works in `notes`
              alice(f"ln -s {HOME}/.ssh {P}/notes && ln -s sub {P}/sublink")
              status, out = rc_of(f"cd {P}/notes && agent ops '[[\"exists\", \"{HOME}/.ssh/id_test\"]]'")
              soft(status == 125 and "symbolic link" in out, f"cwd through a planted link: {status} {out!r}")
              status, out = rc_of(f"cd /tmp && flatnix-shell -s agent {P}/notes -- true")
              soft(status == 125 and "symbolic link" in out, f"flatnix-shell DIR through a planted link: {status} {out!r}")
              # a link that stays inside its directory is fine
              (ident,) = ops("agent", f"{P}/sublink", [["id"]])
              soft(ident["cwd"] == f"{P}/sub", f"link inside the project: {ident}")
              alice(f"rm {P}/notes {P}/sublink")

          with subtest("flatnix-shell"):
              out = alice(f"cd /tmp && flatnix-shell -s agent {P} -- pwd")
              soft(out.strip() == P, f"flatnix-shell DIR: {out!r}")
              out = alice(f"cd {P}/sub && flatnix-shell -- pwd")
              soft(out.strip() == f"{P}/sub", f"flatnix-shell default entry: {out!r}")
              out = alice(f"flatnix-shell -s dev {P} -- sh -c 'echo $HOME'")
              soft(out.strip() == f"{PH}/dev", f"shell-only entry: {out!r}")
              for d in ("/", HOME):
                  status, out = rc_of(f"flatnix-shell -s agent {d} -- pwd")
                  soft(status == 125, f"flatnix-shell {d}: {status} {out!r}")
              status, out = rc_of("flatnix-shell -s nosuch -- pwd")
              soft(status == 125, f"unknown entry: {status}")

          with subtest("terminal, exit codes, signals"):
              rc = alice(f"cd {P} && {CFG['onPty']} \"agent tty; echo rc=\\$?; {CFG['fgCheck']}\" >/tmp/vmcli-tty.out 2>&1 </dev/null; echo script-rc=$?")
              out = sh("cat /tmp/vmcli-tty.out") + rc
              machine.log(out)
              m = re.search(r"TTY (\{.*\})", out)
              soft(m is not None, f"tty: no report: {out!r}")
              if m is not None:
                  rep = json.loads(m.group(1))
                  # (script's pty has no size here; the ioctl must work)
                  soft(rep["isatty"] and "winsz" not in rep, f"tty: {rep}")
                  soft(rep["tiocsti"] == "ERR:EPERM", f"TIOCSTI: {rep}")
              soft("READ:hello" in out, f"tty: could not read the terminal: {out!r}")
              soft(re.search(r"(?m)^rc=0", out.replace("\r", "")) is not None, f"tty rc: {out!r}")
              soft("SHELLFG True" in out, f"tty: the shell did not get the terminal back: {out!r}")
              status, _ = rc_of(f"cd {P} && agent exit 42")
              soft(status == 42, f"exit 42 -> {status}")
              status, _ = rc_of(f"cd {P} && agent signal TERM")
              soft(status == 143, f"signal TERM -> {status}")
              # what the tool leaves running does not keep the terminal
              status, out = rc_of(f"cd {P} && timeout 30 agent leave 5 vmcli-left")
              soft(status == 5 and "left running" in out, f"leave 5 -> {status}: {out!r}")
              machine.wait_until_succeeds(no_process("-f 'vmcli-lef[t]'"), timeout=15)
              alice(f"cd {P} && rm -f /tmp/vmcli-w.*; setsid -f sh -c 'echo $$ >/tmp/vmcli-w.sh; agent wait vmcli-mark >/tmp/vmcli-w.out 2>&1 </dev/null; echo $? >/tmp/vmcli-w.rc' </dev/null >/dev/null 2>&1")
              machine.wait_until_succeeds("grep -q READY /tmp/vmcli-w.out", timeout=60)
              launcher = sh("pgrep -P $(cat /tmp/vmcli-w.sh)").split()[0]
              sh(f"kill -INT {launcher}")
              machine.wait_until_succeeds("test -s /tmp/vmcli-w.rc", timeout=30)
              soft("GOT SIGINT" in sh("cat /tmp/vmcli-w.out") and sh("cat /tmp/vmcli-w.rc").strip() == "102",
                   f"SIGINT: {sh('cat /tmp/vmcli-w.out /tmp/vmcli-w.rc')!r}")
              machine.wait_until_succeeds(no_process("-f 'vmcli-mar[k]'"), timeout=15)
              (t,) = ops("agent", P, [["term"]], env="TERM=flatnix-vmterm")
              soft(t == "OK", f"terminfo entry of the system profile: {t}")

          with subtest("C2: no display, sound, accessibility or document access"):
              # stand-in listeners where a desktop session has its sockets,
              # and the document portal's mount: the default entry reaches
              # none of them, even when the environment names them
              XS = "/tmp/.X11-unix/X0"
              sh("mkdir -p -m 1777 /tmp/.X11-unix")
              standins = [f"{RUNTIME}/wayland-1", f"{RUNTIME}/pipewire-0", f"{RUNTIME}/pulse/native", f"{RUNTIME}/at-spi/bus", XS]
              alice(f"systemd-run --user --unit vmcli-standins {CFG['python']} -I {CFG['unixListen']} {' '.join(standins)}")
              for q in standins:
                  machine.wait_until_succeeds(as_alice(
                      f"{CFG['python']} -I -c 'import socket,sys; socket.socket(socket.AF_UNIX).connect(sys.argv[1])' {q}"
                  ), timeout=30)
              alice(
                  f"{CFG['gdbus']} call --session --dest org.freedesktop.portal.Documents "
                  "--object-path /org/freedesktop/portal/documents --method org.freedesktop.portal.Documents.GetMountPoint"
              )
              # the FUSE mount is alice's alone (no allow_other): root gets EACCES
              machine.wait_until_succeeds(as_alice(f"test -d {RUNTIME}/doc/by-app"), timeout=30)
              absent = ["/dev/dri", "/run/host/fonts", "/run/host/share/icons", "/run/flatpak/doc", f"{RUNTIME}/doc", "/run/flatpak/bus"]
              cenv = (f"WAYLAND_DISPLAY=wayland-1 DISPLAY=:0 PULSE_SERVER=unix:{RUNTIME}/pulse/native "
                      f"AT_SPI_BUS_ADDRESS=unix:path={RUNTIME}/at-spi/bus")
              r = ops("agent", P, [["exists", q] for q in standins + absent] + [["unix", q] for q in standins] + [["env"]], env=cenv)
              seen = dict(zip(standins + absent, r[: len(standins + absent)]))
              soft(not any(seen.values()), f"C2: visible in the cli sandbox: {[q for q, v in seen.items() if v]}")
              conn = dict(zip(standins, r[len(standins + absent): -1]))
              soft(all(v != "OK" for v in conn.values()), f"C2: host sockets reachable: {conn}")
              cenv_in = r[-1]
              for k in ("AT_SPI_BUS_ADDRESS", "WAYLAND_DISPLAY", "DISPLAY", "PULSE_SERVER"):
                  soft(k not in cenv_in, f"C2: {k}={cenv_in.get(k)!r} inside")
              alice("systemctl --user stop vmcli-standins.service")

          with subtest("TCP X display: a cli entry warns once per login session"):
              # docs/security-tradeoffs.md 2.2: something listens on an X11
              # port; a networked entry warns at its first start only (cli
              # tools run often), an entry without the network never
              alice(
                  f"{CFG['python']} -I -c 'import socket, time; s = socket.socket(); "
                  f"s.bind((\"127.0.0.1\", 6040)); s.listen(); time.sleep(600)' >/dev/null 2>&1 &"  # sleep-ok: holds the listener open
              )
              machine.wait_until_succeeds("ss -Hltn 'sport = :6040' | grep -q .", timeout=30)
              errs = []
              for i in range(2):
                  ops("agent", P, [["id"]], err=f"/tmp/vmcli-x11tcp{i}.err")
                  errs.append(sh(f"cat /tmp/vmcli-x11tcp{i}.err"))
              soft("listens on TCP 127.0.0.1:6040 (display :40)" in errs[0], f"cli: no TCP X display warning:\n{errs[0]}")
              soft("listens on TCP" not in errs[1], f"cli: TCP X display warning repeated:\n{errs[1]}")
              ops("agent-offline", P, [["id"]], err="/tmp/vmcli-x11tcp-off.err")
              off = sh("cat /tmp/vmcli-x11tcp-off.err")
              soft("listens on TCP" not in off, f"cli without network: TCP X display warning:\n{off}")
              sh("pkill -f '[s]ocket.*6040' || true")
              machine.wait_until_succeeds(no_match("ss -Hltn 'sport = :6040'", "."), timeout=30)

          with subtest("portals = true: the portals as org.flatnix.cli.pt, nothing else"):
              CID = "org.flatnix.cli.pt"
              GDC = f"{CFG['gdbus']} call --session --object-path"
              alice("systemctl --user start vmtest-hostsecret.service")
              # control: the host lists and reaches every name the tool must not
              alice(f"{GDC} / --dest org.flatnix.HostSecret --method org.freedesktop.DBus.Peer.Ping")
              alice(f"{GDC} /org/freedesktop/Flatpak/Development --dest org.freedesktop.Flatpak --method org.freedesktop.DBus.Peer.Ping")
              alice(f"{GDC} /org/freedesktop/systemd1 --dest org.freedesktop.systemd1 --method org.freedesktop.DBus.Peer.Ping")
              secret_unique = host_unique_name("org.flatnix.HostSecret")
              out = alice(f"cd {P} && flatnix-vmtest-clipt-check --host-home {HOME} --doc-add --unique {secret_unique} 2>/tmp/vmcli-pt.err")
              res = json.loads(out.strip().splitlines()[-1])
              info = parse_keyfile(res["flatpak_info"]) if isinstance(res["flatpak_info"], str) else {}
              soft(info.get("Application", {}).get("name") == CID, f"portals: /.flatpak-info {res['flatpak_info']}")
              soft(res["env"].get("DBUS_SESSION_BUS_ADDRESS") == "unix:path=/run/flatpak/bus",
                   f"portals: DBUS_SESSION_BUS_ADDRESS={res['env'].get('DBUS_SESSION_BUS_ADDRESS')} ({res.get('dbus_error')})")
              # the portal grants a document to exactly this entry's ID
              da = res.get("doc_add") or {}
              soft(da.get("ok") is True, f"portals: Documents.Add: {da}")
              if da.get("ok"):
                  dinfo = alice(
                      f"{GDC} /org/freedesktop/portal/documents --dest org.freedesktop.portal.Documents "
                      f"--method org.freedesktop.portal.Documents.Info {da['value']}"
                  )
                  soft(set(re.findall(r"'([^']+)':\s*\[", dinfo)) == {CID}, f"portals: document granted to {dinfo}")
              names = res.get("list_names")
              soft(isinstance(names, list), f"portals: ListNames {names} / {res.get('dbus_error')}")
              names = names if isinstance(names, list) else []
              outside = [n for n in names if not (n.startswith(":") or n == "org.freedesktop.DBus"
                         or n.startswith("org.freedesktop.portal.") or may_own(n, CID, {}))]
              soft(not outside, f"portals: ListNames shows {outside}")
              for n in ("org.flatnix.HostSecret", "org.freedesktop.systemd1", "org.freedesktop.Flatpak"):
                  pr = (res.get("ping") or {}).get(n, {})
                  soft(n not in names and pr.get("ok") is False, f"portals: {n} listed or answers: {pr}")
              soft((res.get("ping_unique") or {}).get("ok") is False, f"portals: host peer by unique name: {res.get('ping_unique')}")
              for k in ("update_activation_env", "become_monitor"):
                  soft((res.get(k) or {}).get("ok") is False, f"portals: {k} went through: {res.get(k)}")
              for n, v in (res.get("request_name") or {}).items():
                  soft(v.get("ok") is may_own(n, CID, {}), f"portals: RequestName {n}: {v}")
              soft(bool(res.get("request_name")), "portals: RequestName not tried")

          with subtest("/etc/hostname"):
              # synthesized like /etc/passwd; the UTS namespace is shared,
              # so it agrees with uname
              host_name = sh("cat /etc/hostname").strip()
              hn, un = ops("agent-offline", P, [["read", "/etc/hostname"], ["run", "uname", "-n"]])
              soft(host_name != "" and hn == host_name + "\n", f"/etc/hostname inside: {hn!r} (host {host_name!r})")
              soft(un[0] == 0 and un[1].strip() == host_name, f"uname -n inside: {un}")

          with subtest("the report lists every cli entry with its grants"):
              # docs/cli-sandbox.md 6.1: a section of system.build.flatnixReport
              txt = sh(f"cat {CFG['report']}/report.txt")
              soft("=== cli sandboxes (security.flatnix.cli) ===" in txt, "no cli section in the report")
              sec = txt.split("=== cli sandboxes (security.flatnix.cli) ===", 1)[-1]
              lines = {ln.split()[0]: ln for ln in sec.splitlines() if ln.startswith("org.flatnix.cli.")}
              names = ["agent", "offline", "open", "dev", "pt", "ssh", "nixd", "nixd-inherit", "userns", "pp", "inherit-path", "ro", "local",
                       "tree", "grant"]
              soft(sorted(lines) == sorted(f"org.flatnix.cli.{n}" for n in names), f"report entries: {sorted(lines)}")
              want = {
                  "agent": ["network", "bind ~/.gitconfig ro", "home ~/.var/cli/agent"],
                  "open": ["CHECK: host-executed paths writable: .git/config"],
                  "dev": ["(shell only)"],
                  "pt": ["portals"],
                  "ssh": ["CHECK: ssh-agent"],
                  "nixd": ["CHECK: nix-daemon (untrusted client if Nix supports it)", "CHECK: whole /nix/store"],
                  "nixd-inherit": ["CHECK: nix-daemon with your own Nix trust"],
                  "userns": ["CHECK: user namespaces"],
                  "pp": ["home per project"],
                  "inherit-path": ["inherit PATH"],
                  "ro": [
                      "bind ~/.config/vmtool rw (read-only inside: hooks settings.json plugins)",
                      # the generic classifiers at build time (wrapcli.py report_checks)
                      "CHECK: writable home path: bind ~/.config/vmtool rw",
                  ],
              }
              for n, parts in want.items():
                  ln = lines.get(f"org.flatnix.cli.{n}", "")
                  for x in parts:
                      soft(x in ln, f"report line of {n} lacks {x!r}: {ln!r}")
              rep = json.loads(sh(f"cat {CFG['report']}/report.json"))
              cli_sec = [x["report"] for x in rep["sections"] if x["label"].startswith("cli sandboxes")]
              soft(len(cli_sec) == 1 and sorted(e["name"] for e in cli_sec[0]["cli"]) == sorted(names),
                   f"report.json cli section: {cli_sec}")

      if PART == "grants":
          with subtest("allowSshAgent"):
              alice(f"ssh-keygen -q -t ed25519 -N ''' -f {HOME}/.ssh/id_agent && "
                    f"ssh-agent -a {RUNTIME}/vmtest-ssh.sock >/dev/null && SSH_AUTH_SOCK={RUNTIME}/vmtest-ssh.sock ssh-add -q {HOME}/.ssh/id_agent")
              lst, ssh_dir, env = ops("agent-ssh", P, [["run", "ssh-add", "-l"], ["exists", f"{HOME}/.ssh"], ["env"]],
                                      env=f"SSH_AUTH_SOCK={RUNTIME}/vmtest-ssh.sock")
              soft(lst[0] == 0 and "ED25519" in lst[1], f"ssh-add -l: {lst}")
              soft(not ssh_dir, "~/.ssh visible with allowSshAgent")
              soft(env.get("SSH_AUTH_SOCK") == "/run/flatpak/ssh-auth", f"SSH_AUTH_SOCK {env.get('SSH_AUTH_SOCK')}")

          def store_info(res: list) -> dict:
              # `nix store info --json`: the JSON line among warnings
              line = next((x for x in res[1].splitlines() if x.startswith("{")), "{}")
              return json.loads(line)


          with subtest("allowNixDaemon"):
              host_trust = json.loads(alice("nix --extra-experimental-features nix-command store info --json 2>/dev/null"))
              soft(host_trust.get("trusted") is True, f"alice is not a trusted user on the host: {host_trust}")
              # a channel is a link in the home directory
              alice(f"ln -sfn {CFG['hello']} {HOME}/channel")
              r = ops("agent-nix", P, [
                  ["write", f"{PH}/nixd/f", "nixdata"],
                  ["run", "nix-store", "--add", f"{PH}/nixd/f"],
                  ["env"],
                  ["listdir", "/nix/store"],
                  ["http", HP],
                  ["read", "/etc/nix/nix.conf"],
                  ["run", "readlink", "/etc/nix/nix.conf"],
                  ["run", "nix", "config", "show", "experimental-features"],
                  ["run", "nix", "config", "show", "substituters"],
                  ["exists", "/etc/nix/netrc"],
                  ["exists", "/etc/static"],
                  ["run", "nix", "store", "info", "--json"],
                  ["run", "nix", "path-info", CFG["hello"]],
                  ["run", "nix-instantiate", "--find-file", "nixpkgs"],
              ], env=f"NIX_PATH=nixpkgs={HOME}/channel:x={HOME}/secret.txt", err="/tmp/vmcli-nixd.err")
              # docs/cli-sandbox.md 5.9: a trusted user's tool is an
              # untrusted client of the daemon (the per-instance proxy)
              info = store_info(r[11])
              soft(r[11][0] == 0 and info.get("trusted") is False,
                   f"nix store info inside (trusted user, default nixDaemonTrust): {r[11]}")
              soft(r[12][0] == 0 and CFG["hello"] in r[12][1], f"nix path-info through the proxy: {r[12]}")
              nixd_err = sh("cat /tmp/vmcli-nixd.err")
              soft("trusted Nix user" not in nixd_err, f"trusted-user warning with the proxy: {nixd_err!r}")
              # the proxy ends with the sandbox
              left = sh("for i in $(seq 50); do pgrep -u alice -f daemon-trust-override >/dev/null || exit 0; "
                        "sleep 0.1; done; pgrep -a -u alice -f daemon-trust-override || true").strip()
              soft(left == "", f"the daemon proxy outlived the sandbox: {left}")
              # the host's configuration, file by file at its resolved
              # target (/etc/nix/nix.conf is a link into /etc/static on
              # NixOS, which the sandbox does not have)
              host_conf = sh("cat /etc/nix/nix.conf")
              soft(sh("readlink /etc/nix/nix.conf").startswith("/etc/static/"), "nix.conf is not a link into /etc/static on the host")
              soft(r[5] == host_conf, f"/etc/nix/nix.conf inside differs from the host's: {r[5]!r}")
              soft(r[6][0] != 0, f"/etc/nix/nix.conf inside is a link: {r[6]}")
              soft(r[7][0] == 0 and "flakes" in r[7][1] and "nix-command" in r[7][1], f"nix config show experimental-features: {r[7]}")
              soft(r[8][0] == 0 and "flatnix-vmtest-cache.invalid" in r[8][1], f"nix config show substituters: {r[8]}")
              # a file only root can read (credentials) is left out; the
              # host's /etc/static stays invisible
              soft(sh("stat -c %a /etc/nix/netrc").strip() == "600", "the test netrc is not mode 0600")
              soft(not r[9] and not r[10], f"/etc/nix/netrc={r[9]} /etc/static={r[10]} inside")
              soft(r[0] == "OK" and r[1][0] == 0 and "/nix/store/" in r[1][1], f"nix-store --add: {r[1]}")
              if r[1][0] == 0:
                  added = r[1][1].strip().splitlines()[-1]
                  soft(sh(f"cat {added}") == "nixdata", "the added path is not in the host store")
              soft(r[2].get("NIX_REMOTE") == "daemon", f"NIX_REMOTE {r[2].get('NIX_REMOTE')}")
              # the search path: the store path the link leads to, no private path
              soft(r[2].get("NIX_PATH") == f"nixpkgs={CFG['hello']}", f"NIX_PATH {r[2].get('NIX_PATH')}")
              soft(r[13][0] == 0 and CFG["hello"] in r[13][1], f"<nixpkgs> inside: {r[13]}")
              soft(CFG["hello"].split("/")[-1] in r[3], "the whole store is not visible")
              soft(r[4].startswith("ERR"), f"allowNixDaemon without network reached the network: {r[4]}")

          with subtest("allowNixDaemon, nixDaemonTrust = inherit"):
              r = ops("agent-nix-inherit", P, [
                  ["run", "nix", "store", "info", "--json"],
                  ["run", "nix", "path-info", CFG["hello"]],
              ], err="/tmp/vmcli-nixdi.err")
              info = store_info(r[0])
              soft(r[0][0] == 0 and info.get("trusted") is True, f"nix store info inside (inherit): {r[0]}")
              soft(r[1][0] == 0, f"nix path-info (inherit): {r[1]}")
              err = sh("cat /tmp/vmcli-nixdi.err")
              soft("allowNixDaemon: you are a trusted Nix user. This tool has root-equivalent access through the daemon" in err,
                   f"no trusted-user warning with nixDaemonTrust = inherit: {err!r}")

          with subtest("allowUserNamespaces"):
              r = ops("agent-userns", P, [
                  ["run", "unshare", "-U", "true"],
                  ["run", "bwrap", "--ro-bind", "/", "/", "--dev", "/dev", "true"],
                  ["run", "bwrap", "--ro-bind", "/", "/", "--dev", "/dev", "--proc", "/proc", "true"],
                  ["syscalls"],
                  ["run", "sh", "-c", f"unshare -Ur sh -c 'mount -o remount,rw {P}/.git/config 2>&1; echo x >> {P}/.git/config' 2>&1; echo rc=$?"],
                  # a nested bwrap with its own network namespace (loopback
                  # set up through NETLINK_ROUTE)
                  ["run", "bwrap", "--ro-bind", "/", "/", "--dev", "/dev", "--unshare-net", "true"],
                  ["netfilter"],
              ])
              soft(r[0][0] == 0, f"unshare -U: {r[0]}")
              soft(r[1][0] == 0, f"nested bwrap: {r[1]}")
              machine.log(f"RESULT nested bwrap --proc: rc={r[2][0]} {r[2][1]!r}")
              # docs/cli-sandbox.md 3.3: a fresh /proc in the nested sandbox
              # works on this kernel (no mount_too_revealing refusal)
              soft(r[2][0] == 0, f"nested bwrap --proc: {r[2]}")
              soft(r[3].get("setns") == "EPERM" and r[3].get("clone3") == "ENOSYS", f"setns/clone3: {r[3]}")
              soft(r[5][0] == 0, f"nested bwrap --unshare-net: {r[5]}")
              # the userns filter refuses netfilter configuration in the
              # tool's own network namespace, and io_uring
              soft(r[6] == {"nl_netfilter": "EAFNOSUPPORT", "nl_route": "OK", "ipt_replace": "EPERM",
                            "io_uring": "ENOSYS"}, f"netfilter: {r[6]}")
              soft(sh(f"md5sum {PROTECTED}") == cfg_before,
                   f"a nested namespace made the protected config writable: {r[4]}")
              (d,) = ops("agent", P, [["syscalls"]])
              soft(d.get("unshare_newuser") == "EPERM", f"default entry: {d}")

          with subtest("homePerProject"):
              alice(f"mkdir -p {HOME}/proj2 && git -C {HOME}/proj2 init -q")
              a = ops("agent-pp", P, [["id"]])
              h1 = a[0]["HOME"]
              ops("agent-pp", P, [["write", f"{h1}/state", "p1"]])
              b = ops("agent-pp", f"{HOME}/proj2", [["id"], ["exists", f"{h1}/state"]])
              h2 = b[0]["HOME"]
              soft(h1.startswith(f"{PH}/pp/by-project/") and h1.endswith("-proj"), f"home {h1}")
              soft(h2 != h1 and h2.endswith("-proj2"), f"homes {h1} {h2}")
              soft(not b[1], "one project's home is visible in another")

          with subtest("inheritPath"):
              hello = CFG["hello"]
              r = ops("agent-path", P, [["run", "hello"], ["env"]],
                      env=f"PATH={hello}/bin:/run/current-system/sw/bin:$PATH")
              soft(r[0][0] == 0 and "Hello, world!" in r[0][1], f"hello from the caller's PATH: {r[0]}")
              path = r[1]["PATH"].split(":")
              soft(f"{hello}/bin" in path and not any(p.startswith("/run/") for p in path), f"PATH {path}")

          with subtest("projectReadOnly"):
              P3 = f"{HOME}/proj3"
              alice(f"mkdir -p {P3}/conf && cd {P3} && echo 'use flake' > .envrc && echo run > conf/run.sh")
              r = ops("agent-ro", P3, [
                  ["write", f"{P3}/.envrc", "evil"],
                  ["write", f"{P3}/missing-dir/x", "evil"],
                  ["write", f"{P3}/conf/run.sh", "evil"],
                  ["run", "mv", f"{P3}/conf", f"{P3}/conf2"],
                  ["run", "mv", f"{P3}/.envrc", f"{P3}/.envrc2"],
                  ["write", f"{P3}/conf/other", "ok"],
              ])
              soft(r[0] == "ERR:EROFS" and r[1].startswith("ERR") and r[2] == "ERR:EROFS", f"projectReadOnly: {r[:3]}")
              # the directory above a protected path cannot be renamed (and
              # replaced by one of the tool's), nor the path itself
              soft(r[3][0] != 0 and r[4][0] != 0, f"protected path moved: {r[3:5]}")
              soft(sh(f"cat {P3}/.envrc {P3}/conf/run.sh") == "use flake\nrun\n", "protected files changed on the host")
              # not listed: writable
              soft(r[5] == "OK", f"conf/other: {r[5]}")
              # a symbolic link where a protected path should be: refused
              alice(f"mkdir -p {HOME}/proj4 && ln -s /etc/hostname {HOME}/proj4/.envrc")
              status, out = rc_of(f"cd {HOME}/proj4 && agent-ro ops '[[\"id\"]]'")
              soft(status == 125 and "symbolic link" in out, f"projectReadOnly link: {status} {out!r}")

          with subtest("binds: readOnly paths in a read-write bind"):
              # binds = [ { src = "~/.config/vmtool"; mode = "rw";
              #   readOnly = [ "hooks" "settings.json" "plugins" ]; } ]:
              # the state directory is writable, the files a host program
              # later runs or loads are not, and missing ones cannot be
              # created
              T = f"{HOME}/.config/vmtool"
              TI = f"{PH}/ro/.config/vmtool"
              before = sh(f"md5sum {T}/hooks/pre.sh {T}/settings.json")
              P3 = f"{HOME}/proj3"
              r = ops("agent-ro", P3, [
                  ["write", f"{TI}/state.json", "state"],
                  ["write", f"{TI}/settings.json", "evil"],
                  ["write", f"{TI}/hooks/pre.sh", "evil"],
                  ["write", f"{TI}/hooks/post.sh", "evil"],
                  ["mkdir", f"{TI}/plugins/evil"],
                  ["write", f"{TI}/plugins", "evil"],
                  ["run", "mv", f"{TI}/hooks", f"{TI}/hooks2"],
                  ["run", "mv", f"{TI}/settings.json", f"{TI}/settings2.json"],
                  ["listdir", TI],
              ])
              soft(r[0] == "OK" and sh(f"cat {T}/state.json") == "state", f"the bind is not writable: {r[0]}")
              soft(r[1] == "ERR:EROFS" and r[2] == "ERR:EROFS" and r[3] == "ERR:EROFS",
                   f"readOnly paths writable: settings={r[1]} hook={r[2]} new hook={r[3]}")
              soft(r[4].startswith("ERR") and r[5].startswith("ERR"), f"a missing readOnly path was created: {r[4:6]}")
              soft(r[6][0] != 0 and r[7][0] != 0, f"readOnly paths renamed: {r[6:8]}")
              soft(sh(f"md5sum {T}/hooks/pre.sh {T}/settings.json") == before, "readOnly files changed on the host")
              soft(machine.execute(f"test -e {T}/hooks/post.sh")[0] != 0, "a new hook reached the host")
              # the mask of the missing path is an empty directory on the
              # host (bubblewrap's mount point), as for projectReadOnly
              soft(sh(f"ls -A {T}/plugins") == "", f"plugins on the host: {sh(f'ls -lA {T}')}")
              # a symbolic link at a readOnly path refuses the launch
              alice(f"mv {T}/hooks {T}/hooks.real && ln -s {T}/hooks.real {T}/hooks")
              status, out = rc_of(f"cd {P3} && agent-ro ops '[[\"id\"]]'")
              soft(status == 125 and "symbolic link" in out and "readOnly" in out, f"readOnly link: {status} {out!r}")
              alice(f"rm {T}/hooks && mv {T}/hooks.real {T}/hooks")
              # the protection is below the bind's destination only: started
              # in the source or above it, the project root (read-write at
              # its real path) would hold the readOnly paths, so the launch
              # is refused rather than leaving them writable there
              for cwd in [T, f"{HOME}/.config"]:
                  status, out = rc_of(f"cd {cwd} && agent-ro ops '[[\"write\", \"{T}/hooks/pre.sh\", \"evil\"]]'")
                  soft(status == 125 and "also writable" in out and "project root" in out,
                       f"readOnly path writable through the project {cwd}: {status} {out!r}")
              soft(sh(f"md5sum {T}/hooks/pre.sh {T}/settings.json") == before, "readOnly files changed through the project")

          with subtest("binds: an administrator's rules below /etc"):
              soft(sh("readlink /etc/vmtool/rules.json").startswith("/etc/static/"), "the rules are not a link into /etc/static on the host")
              r = ops("agent-ro", f"{HOME}/proj3", [
                  ["read", "/etc/vmtool/rules.json"],
                  ["listdir", "/etc/vmtool"],
                  ["write", "/etc/vmtool/rules.json", "evil"],
                  ["write", "/etc/vmtool/more.json", "evil"],
                  ["run", "mv", "/etc/vmtool", "/etc/vmtool2"],
              ])
              soft(r[0] == "vmtool-rules", f"rules below /etc: {r[0]!r}")
              soft(r[1] == ["rules.json"], f"/etc/vmtool holds {r[1]}")
              soft(r[2].startswith("ERR") and r[3].startswith("ERR") and r[4][0] != 0, f"/etc/vmtool can be changed: {r[2:]}")

          with subtest("binds: a read-write bind above the hidden directories"):
              L = f"{HOME}/.local/share"
              LI = "/srv/local/share"
              alice(f"mkdir -p {L}/flatpak/db {L}/flatnix/overrides {L}/keep && echo host > {L}/flatpak/db/devices")
              r = ops("agent-local", P, [
                  ["write", f"{LI}/new", "ok"],
                  ["listdir", f"{LI}/flatpak"],
                  ["listdir", f"{LI}/flatnix/overrides"],
                  ["mkdir", f"{LI}/flatpak/db"],
                  ["write", f"{LI}/flatpak/db/devices", "evil"],
                  ["write", f"{LI}/flatnix/overrides/global", "evil"],
                  ["run", "mv", f"{LI}/flatpak", f"{LI}/flatpak2"],
                  ["run", "mv", f"{LI}/flatnix", f"{LI}/flatnix2"],
                  ["run", "mv", LI, "/srv/local/share2"],
                  ["write", f"{LI}/keep/new", "evil"],
              ])
              soft(r[0] == "OK" and sh(f"cat {L}/new") == "ok", f"the bind is not writable: {r[0]}")
              soft(r[1] == [] and r[2] == [], f"hidden directories are visible: {r[1:3]}")
              soft(all(x[0] != 0 for x in r[6:9]), f"hidden directories or their parents renamed: {r[6:9]}")
              soft(r[9] == "ERR:EROFS", f"the bind's readOnly path is writable: {r[9]}")
              soft(sh(f"cat {L}/flatpak/db/devices") == "host\n" and sh(f"ls -A {L}/flatnix/overrides") == "",
                   f"hidden directories changed on the host: {sh(f'ls -lAR {L}/flatpak {L}/flatnix')}")
              # a link cannot be hidden, so the bind is refused
              alice(f"mv {L}/flatpak {HOME}/fp && ln -s {HOME}/fp {L}/flatpak")
              rc, out = rc_of(f"cd {P} && agent-local ops '[]'")
              soft(rc == 125 and f"{L}/flatpak is a symbolic link" in out, f"a linked directory: exit {rc}: {out}")
              alice(f"rm {L}/flatpak && mv {HOME}/fp {L}/flatpak")

          with subtest("binds and grants that hold the project"):
              T = f"{HOME}/tree"
              PT = f"{T}/group/proj"
              alice(
                  f"mkdir -p {PT} {T}/sibling && git init -q {PT} && echo x > {PT}/.envrc"
                  f" && echo 'exit 0' > {PT}/.git/hooks/pre-commit"
              )
              files = f"{PT}/.git/config {PT}/.git/hooks/pre-commit {PT}/.envrc"
              before = sh(f"md5sum {files}")
              # the bind at its own path, the one in the private home, the grant
              for tool, top in [("agent-tree", T), ("agent-tree", f"{PH}/tree/tree"), ("agent-grant", T)]:
                  q = f"{top}/group/proj"
                  r = ops(tool, PT, [
                      ["write", f"{top}/sibling/new", "ok"],
                      ["write", f"{q}/new", "ok"],
                      ["write", f"{q}/.git/config", "evil"],
                      ["write", f"{q}/.git/hooks/pre-commit", "evil"],
                      ["write", f"{q}/.git/hooks/post-checkout", "evil"],
                      ["write", f"{q}/.envrc", "evil"],
                      ["run", "mv", f"{q}/.git", f"{q}/.git2"],
                      ["run", "mv", q, f"{q}2"],
                      ["run", "mv", f"{top}/group", f"{top}/group2"],
                  ])
                  what = f"{tool} {top}"
                  soft(r[0] == "OK" and r[1] == "OK", f"{what}: not writable: {r[:2]}")
                  soft(all(x == "ERR:EROFS" for x in r[2:6]), f"{what}: protected paths writable: {r[2:6]}")
                  soft(all(x[0] != 0 for x in r[6:]), f"{what}: a directory above them was renamed: {r[6:]}")
              soft(sh(f"md5sum {files}") == before, "protected files changed on the host")
              soft(machine.execute(f"test -e {PT}/.git/hooks/post-checkout")[0] != 0, "a new hook reached the host")

          with subtest("more protected paths than the limit of open files"):
              M = f"{HOME}/tree/many"
              alice(f"mkdir -p {M} && cd {M} && for i in $(seq 30); do git init -q r$i; done")
              r = ops("agent-tree", M, [
                  ["write", f"{M}/r30/new", "ok"],
                  ["write", f"{M}/r30/.git/config", "evil"],
                  ["run", "sh", "-c", "ulimit -Sn"],
              ], env="ulimit -Sn 256;")
              soft(r[0] == "OK" and r[1] == "ERR:EROFS", f"the project or its protection: {r[:2]}")
              soft(r[2] == [0, "256\n"], f"the tool does not get the limit back: {r[2]}")

      check(failures == [], "cli sandbox:\n  " + "\n  ".join(failures))
    '';
}
