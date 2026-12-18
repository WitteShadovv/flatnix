# SPDX-License-Identifier: GPL-3.0-or-later
#
# `security.flatnix.cli.*` (docs/cli-sandbox.md): sandboxes for command-line
# tools. Used by the NixOS and the Home Manager module. Every behaviour comes
# from the entry's options; nothing here knows any tool.
{
  lib,
  cli, # security.flatnix.cli
  defaultShell ? null, # security.flatnix.cliShell.default
  glue, # ./wrap.nix
  nixPackage,
  # NixOS: nix.settings.trusted-users; null (Home Manager) = unknown
  trustedUsers ? null,
  # NixOS: nix.settings.sandbox; null (Home Manager) = unknown
  nixSandbox ? null,
}:
let
  entries = lib.filterAttrs (_: e: e.enable) cli;
  validName = n: builtins.match "[A-Za-z_][A-Za-z0-9_-]{0,63}" n != null;
  badNames = lib.filter (n: !validName n) (builtins.attrNames cli);

  wrapped = lib.mapAttrs (
    name: e:
    glue.flatnixLib.wrapCli {
      inherit name nixPackage;
      inherit (e)
        package
        programs
        extraPackages
        shell
        projectDir
        projectRootMarkers
        projectReadOnly
        protectHostExecuted
        homePerProject
        network
        portals
        env
        envPassthrough
        inheritPath
        nixStore
        allowNixDaemon
        allowSshAgent
        allowUserNamespaces
        permissions
        ;
      binds = map (b: {
        inherit (b)
          src
          dest
          mode
          optional
          create
          readOnly
          ;
      }) e.binds;
      inherit (glue.wrapCfg) hostClosures tools;
      options = {
        inherit (glue.wrapCfg.options) systemdScope;
        landlock = landlockOf e;
        # the entry's value over the global hardening.ioUring
        ioUring = if e.ioUring != null then e.ioUring else glue.wrapCfg.options.ioUring;
      };
    }
  ) (lib.filterAttrs (n: _: validName n) entries);

  # cli.<name>.landlock, else security.flatnix.landlock
  landlockOf = e: if e.landlock == null then glue.wrapCfg.options.landlock else e.landlock;

  shell = glue.flatnixLib.mkCliShell {
    entries = wrapped;
    default = defaultShell;
  };

  # Default host-executed paths an entry no longer protects (dropped from
  # protectHostExecuted and not in projectReadOnly): flagged in the report.
  hostExecutedDefault = import ../lib/cli-host-executed.nix;
  unprotectedOf =
    e: lib.subtractLists (e.protectHostExecuted ++ e.projectReadOnly) hostExecutedDefault;

  daemonEntries = lib.attrNames (lib.filterAttrs (_: e: e.allowNixDaemon) entries);
  offlineDaemon = lib.attrNames (lib.filterAttrs (_: e: e.allowNixDaemon && !e.network) entries);
  nonRootTrusted = if trustedUsers == null then [ ] else lib.filter (u: u != "root") trustedUsers;

  grantsOf =
    n: e:
    lib.optional e.network "network"
    ++ lib.optional e.portals "portals"
    ++ lib.optional e.allowSshAgent "CHECK: ssh-agent (every key in it can authenticate and sign, e.g. git commits and tags)"
    ++
      lib.optional (e.network && landlockOf e == "off")
        "CHECK: landlock = off with the network (host abstract sockets, the X server's among them, are reachable)"
    ++ lib.optional e.allowNixDaemon "CHECK: nix-daemon"
    ++ lib.optional e.allowUserNamespaces "CHECK: user namespaces"
    ++ lib.optional (
      (if e.ioUring != null then e.ioUring else glue.wrapCfg.options.ioUring) == "deny"
    ) "NOTE: io_uring denied"
    ++ lib.optional (e.nixStore == "all" || e.allowNixDaemon) "CHECK: whole /nix/store"
    ++ lib.optional (
      unprotectedOf e != [ ]
    ) "CHECK: host-executed paths writable: ${lib.concatStringsSep " " (unprotectedOf e)}"
    ++ lib.optional e.inheritPath "inherit PATH"
    ++ lib.optional e.homePerProject "home per project"
    ++ lib.optional (e.permissions != [ ]) "permissions ${lib.concatStringsSep " " e.permissions}"
    ++ map bindLine e.binds
    ++ [ "home ~/.var/cli/${n}" ];

  # A bind as the report shows it: the host path, where it is inside when
  # elsewhere, the mode, and the paths kept read-only inside it.
  bindLine =
    b:
    "bind ${b.src}${lib.optionalString (b.dest != null && b.dest != b.src) " -> ${b.dest}"} ${b.mode}"
    + lib.optionalString (
      b.readOnly != [ ]
    ) " (read-only inside: ${lib.concatStringsSep " " b.readOnly})";

  packageOf = e: if e.package == null then "(shell only)" else e.package.name or "?";

  # The grants known here, then the CHECKs that the generic classifiers of
  # the GUI report (lib/mkprofile context.py) give for the entry's
  # permissions and binds, at build time.
  reportDrv = glue.flatnixLib.cliReport (
    map (
      n:
      let
        e = entries.${n};
      in
      {
        name = n;
        appId = "org.flatnix.cli.${n}";
        package = packageOf e;
        grants = grantsOf n e;
        spec = {
          name = n;
          inherit (e) permissions allowUserNamespaces;
          cli.binds = map (b: { inherit (b) src mode; }) e.binds;
        };
      }
    ) (builtins.attrNames entries)
  );
in
{
  packages = lib.optionals (wrapped != { }) (lib.attrValues wrapped ++ [ shell ]);

  inherit wrapped shell;

  # The entries and their grants, one line each (CHECK lines need a look).
  report = reportDrv.txt;
  # The same as a section of the main report (report.txt, report.json;
  # docs/cli-sandbox.md 6.1): [ ] without entries.
  reportSections = lib.optional (entries != { }) {
    label = "cli sandboxes (security.flatnix.cli)";
    report = reportDrv;
  };

  assertions =
    map (n: {
      assertion = false;
      message = "security.flatnix.cli.\"${n}\": the name must match [A-Za-z_][A-Za-z0-9_-]{0,63}.";
    }) badNames
    ++ lib.optional (defaultShell != null && !(entries ? ${defaultShell})) {
      assertion = false;
      message = "security.flatnix.cliShell.default = \"${defaultShell}\" names no enabled cli entry.";
    }
    ++ lib.concatLists (
      lib.mapAttrsToList (
        n: e:
        lib.optional (e.package == null && e.programs != null) {
          assertion = false;
          message = "security.flatnix.cli.${n}: `programs` needs a `package`.";
        }
      ) entries
    );

  warnings =
    lib.optional (daemonEntries != [ ]) ''
      security.flatnix.cli: ${lib.concatStringsSep ", " daemonEntries} can use the Nix
      daemon (allowNixDaemon): the tool can build and realise arbitrary derivations
      through it, see the whole /nix/store, and fill the disk.
    ''
    ++ lib.optional (offlineDaemon != [ ]) ''
      security.flatnix.cli: ${lib.concatStringsSep ", " offlineDaemon} have
      allowNixDaemon without network: the daemon still downloads (substituters,
      fixed-output derivations) on the tool's behalf, so data can leave through it.
      Fixed-output builds also run in the host's network namespace: the tool can
      reach services on the host's loopback and abstract sockets and read their
      answers in the build log (docs/cli-sandbox.md 5.9).
    ''
    ++ lib.optional (daemonEntries != [ ] && nixSandbox != null && nixSandbox != true) ''
      security.flatnix.cli: ${lib.concatStringsSep ", " daemonEntries} can use the Nix
      daemon, and nix.settings.sandbox is ${builtins.toJSON nixSandbox}: the tool can
      build without Nix's build sandbox (with "relaxed", any client may use
      __noChroot), i.e. run code as a build user that reads world-readable host
      files and reaches host sockets. Set nix.settings.sandbox = true.
    ''
    ++ lib.optional (daemonEntries != [ ] && (trustedUsers == null || nonRootTrusted != [ ])) ''
      security.flatnix.cli: with allowNixDaemon, a user listed in
      nix.settings.trusted-users${
        lib.optionalString (nonRootTrusted != [ ]) " (here: ${lib.concatStringsSep ", " nonRootTrusted})"
      } gives the tool root-equivalent access (a trusted client can turn off the build
      sandbox and add substituters). Run such tools as a user that is not trusted.
    '';
}
