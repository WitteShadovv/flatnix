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
  # NixOS: the trusted users of nix.settings and nix.extraOptions; null
  # (Home Manager) = unknown
  trustedUsers ? null,
  # NixOS: the sandbox setting of nix.settings and nix.extraOptions; null
  # (Home Manager) = unknown
  nixSandbox ? null,
  # NixOS: what of the Nix configuration was not inspected (the include
  # lines of nix.extraOptions)
  nixConfigUninspected ? [ ],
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
        networkMode
        portals
        env
        envPassthrough
        inheritPath
        nixStore
        allowNixDaemon
        nixDaemonTrust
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
  # with the user's own trust (the others go through the untrusted proxy)
  inheritEntries = lib.attrNames (
    lib.filterAttrs (_: e: e.allowNixDaemon && e.nixDaemonTrust == "inherit") entries
  );
  offlineDaemon = lib.attrNames (lib.filterAttrs (_: e: e.allowNixDaemon && !e.network) entries);
  nonRootTrusted = if trustedUsers == null then [ ] else lib.filter (u: u != "root") trustedUsers;

  grantsOf =
    n: e:
    lib.optional e.network (
      if e.networkMode == null || e.networkMode == "host" then "network" else "network (${e.networkMode})"
    )
    ++ lib.optional e.portals "portals"
    ++ lib.optional e.allowNixDaemon (
      if e.nixDaemonTrust == "inherit" then
        "CHECK: nix-daemon with your own Nix trust"
      else
        # the build keeps the direct socket when the entry's Nix cannot
        # run the untrusted proxy (docs/cli-sandbox.md 5.9)
        "CHECK: nix-daemon (untrusted client if Nix supports it)"
    )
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

  # The grants known here, then the CHECKs that the builder (lib/mkprofile
  # wrapcli.py report_checks) gives for the grants the profile gets (the
  # options and permissions merged: ssh-agent, the network with landlock =
  # "off") and, through the generic classifiers of the GUI report
  # (context.py), for the entry's permissions and binds.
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
          inherit (e)
            permissions
            network
            networkMode
            allowSshAgent
            allowUserNamespaces
            ;
          options.landlock = landlockOf e;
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
        ++ lib.optional (!e.network && e.networkMode != null && e.networkMode != "host") {
          assertion = false;
          message = "security.flatnix.cli.${n}: networkMode = \"${e.networkMode}\" needs network = true.";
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
      answers in the build log (see "Nix daemon (`allowNixDaemon`)" in
      docs/cli-sandbox.md).
    ''
    ++ lib.optional (daemonEntries != [ ] && nixSandbox != null && nixSandbox != true) ''
      security.flatnix.cli: ${lib.concatStringsSep ", " daemonEntries} can use the Nix
      daemon, and nix.settings.sandbox is ${builtins.toJSON nixSandbox}: the tool can
      build without Nix's build sandbox (with "relaxed", any client may use
      __noChroot), i.e. run code as a build user that reads world-readable host
      files and reaches host sockets. Set nix.settings.sandbox = true.
    ''
    ++ lib.optional (inheritEntries != [ ] && nonRootTrusted != [ ]) ''
      security.flatnix.cli: ${lib.concatStringsSep ", " inheritEntries} use the Nix daemon
      with nixDaemonTrust = "inherit": a user in trusted-users
      (here: ${lib.concatStringsSep ", " nonRootTrusted}) gives the tool root-equivalent
      access (a trusted client can turn off the build sandbox and add substituters).
      Keep the default nixDaemonTrust = "untrusted", or run such tools as a user that
      is not trusted.
    ''
    ++ lib.optional (daemonEntries != [ ] && nixConfigUninspected != [ ]) ''
      security.flatnix.cli: ${lib.concatStringsSep ", " daemonEntries} can use the Nix
      daemon, and nix.extraOptions includes other files (${lib.concatStringsSep ", " nixConfigUninspected}),
      which are not inspected for trusted-users and sandbox. A sandbox setting there
      applies to every entry: check it yourself. trusted-users matters only where the
      tool reaches the host's socket directly (nixDaemonTrust = "inherit", or a Nix
      that cannot run the untrusted proxy); there the launcher asks the daemon at
      each launch whether the tool is a trusted client and warns if it is.
    '';
}
