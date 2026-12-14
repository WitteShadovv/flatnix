# SPDX-License-Identifier: GPL-3.0-or-later
#
# `security.flatnix.cli.*` (docs/cli-sandbox.md): sandboxes for command-line
# tools. Used by the NixOS and the Home Manager module. Every behaviour comes
# from the entry's options; nothing here knows any tool.
{
  lib,
  pkgs,
  cli, # security.flatnix.cli
  defaultShell ? null, # security.flatnix.cliShell.default
  glue, # ./wrap.nix
  nixPackage,
  # NixOS: nix.settings.trusted-users; null (Home Manager) = unknown
  trustedUsers ? null,
}:
let
  entries = lib.filterAttrs (_: e: e.enable) cli;
  validName = n: builtins.match "[A-Za-z_][A-Za-z0-9_-]{0,63}" n != null;
  badNames = lib.filter (n: !validName n) (builtins.attrNames cli);

  wrapped = lib.mapAttrs (
    name: e:
    glue.flatnixLib.wrapCli {
      inherit name nixPackage;
      projectReadOnly = if e.projectReadOnly == null then [ ] else e.projectReadOnly;
      inherit (e)
        package
        programs
        extraPackages
        shell
        projectDir
        projectRootMarkers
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
          ;
      }) e.binds;
      inherit (glue.wrapCfg) hostClosures tools;
      options = {
        inherit (glue.wrapCfg.options) systemdScope;
      };
    }
  ) (lib.filterAttrs (n: _: validName n) entries);

  shell = glue.flatnixLib.mkCliShell {
    entries = wrapped;
    default = defaultShell;
  };

  # Entries whose project has no read-only paths and whose user has not said
  # that this is intended (`projectReadOnly = [ ]`).
  unprotected = lib.attrNames (lib.filterAttrs (_: e: e.projectReadOnly == null) entries);

  daemonEntries = lib.attrNames (lib.filterAttrs (_: e: e.allowNixDaemon) entries);
  offlineDaemon = lib.attrNames (lib.filterAttrs (_: e: e.allowNixDaemon && !e.network) entries);
  nonRootTrusted = if trustedUsers == null then [ ] else lib.filter (u: u != "root") trustedUsers;

  grantsOf =
    n: e:
    lib.optional e.network "network"
    ++ lib.optional e.portals "portals"
    ++ lib.optional e.allowSshAgent "ssh-agent"
    ++ lib.optional e.allowNixDaemon "CHECK: nix-daemon"
    ++ lib.optional e.allowUserNamespaces "CHECK: user namespaces"
    ++ lib.optional (e.nixStore == "all" || e.allowNixDaemon) "CHECK: whole /nix/store"
    ++ lib.optional (e.projectReadOnly == null) "CHECK: no projectReadOnly"
    ++ lib.optional e.inheritPath "inherit PATH"
    ++ lib.optional e.homePerProject "home per project"
    ++ lib.optional (e.permissions != [ ]) "permissions ${lib.concatStringsSep " " e.permissions}"
    ++ [ "home ~/.var/cli/${n}" ];
in
{
  packages = lib.optionals (wrapped != { }) (lib.attrValues wrapped ++ [ shell ]);

  inherit wrapped shell;

  report = pkgs.writeText "flatnix-cli-report.txt" (
    lib.concatMapStrings (
      n:
      let
        e = entries.${n};
      in
      "org.flatnix.cli.${n}  ${
        if e.package == null then "(shell only)" else e.package.name or "?"
      }  ${lib.concatStringsSep ", " (grantsOf n e)}\n"
    ) (builtins.attrNames entries)
  );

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
    lib.optional (unprotected != [ ]) ''
      security.flatnix.cli: ${lib.concatStringsSep ", " unprotected} can write every
      file of the project, including files that programs on your host run or obey
      without asking (hook directories, a repository's configuration, files a shell
      extension loads on `cd`). Such a file runs outside the sandbox the next time
      that program runs in the project. List them in projectReadOnly, or set
      projectReadOnly = [ ] if nothing on your host does this (docs/cli-sandbox.md
      §4.3, §5.4).
    ''
    ++ lib.optional (daemonEntries != [ ]) ''
      security.flatnix.cli: ${lib.concatStringsSep ", " daemonEntries} can use the Nix
      daemon (allowNixDaemon): the tool can build and realise arbitrary derivations
      through it, see the whole /nix/store, and fill the disk.
    ''
    ++ lib.optional (offlineDaemon != [ ]) ''
      security.flatnix.cli: ${lib.concatStringsSep ", " offlineDaemon} have
      allowNixDaemon without network: the daemon still downloads (substituters,
      fixed-output derivations) on the tool's behalf, so data can leave through it.
    ''
    ++ lib.optional (daemonEntries != [ ] && (trustedUsers == null || nonRootTrusted != [ ])) ''
      security.flatnix.cli: with allowNixDaemon, a user listed in
      nix.settings.trusted-users${
        lib.optionalString (nonRootTrusted != [ ]) " (here: ${lib.concatStringsSep ", " nonRootTrusted})"
      } gives the tool root-equivalent access (a trusted client can turn off the build
      sandbox and add substituters). Run such tools as a user that is not trusted.
    '';
}
