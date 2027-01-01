# SPDX-License-Identifier: GPL-3.0-or-later
#
# Glue between the module options and the Nix library (lib/default.nix,
# docs/interfaces.md section 4). Used by both modules.
#
# Everything here depends only on `security.flatnix.*` option values (and the
# few explicit arguments), never on `environment.systemPackages`,
# `system.path` or `environment.etc`; that is what keeps the `apply` hooks
# free of infinite recursion.
{
  lib,
  pkgs,
  cfg, # security.flatnix (NixOS or HM)
  apps ? cfg.apps,
  exclude ? cfg.exclude,
  extraPackagesToWrap ? cfg.extraPackagesToWrap,
  hostClosures,
  tools ? { },
  # Launchers the configuration wrote (lib/wrapPackage.nix userLauncherOf):
  # the store paths of `userLaunchers`, and (Home Manager) what each
  # `xdg.desktopEntries.<key>` says, by derivation name ("<key>.desktop").
  userLaunchers ? cfg.userLaunchers,
  desktopEntries ? { },
  # Host facts for the report only (`{ landlockOldKernel; }`, modules/nixos.nix),
  # or null. Like `spawn` below, they never change a wrapper.
  reportHost ? null,
  # The module's cli sandbox wrappers (modules/cli.nix): left alone by the
  # hooks, compared by store path (security-tradeoffs.md 5.6).
  cliWrappers ? [ ],
  # Wrap functions of another configuration whose wrappers the hooks leave
  # alone (lib/wrapPackage.nix genuineWrapper): Home Manager inside NixOS
  # passes the NixOS module's `security.flatnix.wrapPackage`, the NixOS
  # module those of its Home Manager users.
  knownWrapFns ? [ ],
  # The store paths of Home Manager's environments (`home.path` of every
  # user) that the hooks leave alone, or null: the exact name
  # `home-manager-path` (lib/wrapPackage.nix isHomeManagerPath).
  homeManagerPaths ? null,
  # flatnix's own packages that the module installs (the `flatpak` shim,
  # flatnix-migrate, the `flatnix` command), which opt out of wrapping
  # through passthru.flatnixSkip: no warning and no report CHECK for them.
  # Read by the diagnostics and the report only, never on the apply path.
  ownPackages ? [ ],
}:
let
  common = import ./common-options.nix { inherit lib pkgs; };

  # extraBinds are validated here as well as by the module assertions, so
  # that `security.flatnix.wrapPackage` (usable with enable = false) can
  # never build a profile with a forbidden bind.
  bindErrors = common.appBindErrors apps;
  # Same for the setuid-bwrap guard (tools.*): a setuid bwrap silently
  # drops `--unshare-user --disable-userns` (invariant I4).
  toolErrors = common.toolErrors (lib.filterAttrs (_: v: v != null) cfg.tools);
  checkedTools =
    if toolErrors == [ ] then
      # Module-provided defaults (e.g. standalone HM's nix-store) only fill
      # in what the user did not set.
      tools // lib.filterAttrs (_: v: v != null) cfg.tools
    else
      throw "security.flatnix: refused tools:\n  ${lib.concatStringsSep "\n  " toolErrors}";
  flatnixLib = import ../lib {
    inherit pkgs lib;
    flatnix-run = cfg.package;
    seccomp-filters = cfg.seccompFilters;
    inherit (cfg) database;
  };

  toOverride =
    _name: a:
    a
    // {
      extraBinds = map (b: {
        inherit (b)
          src
          mode
          optional
          create
          ;
        dest = if b.dest == null then b.src else b.dest;
      }) a.extraBinds;
    };

  # The automatic chromiumSandbox values (docs/spawn.md 6.4). With Spawn,
  # browsers and Electron apps keep Chromium's sandbox through zypak
  # (`vm-zypak` tests it); without Spawn, browsers are not wrapped and
  # Electron apps run with their sandbox off.
  zypakByDefault = true;
  autoChromiumSandbox = {
    browsers = if zypakByDefault && cfg.spawn.available then "zypak" else "unsandboxed-app";
    electron = if zypakByDefault && cfg.spawn.available then "zypak" else "disabled";
  };
  chromiumSandbox = lib.mapAttrs (
    k: auto: if cfg.chromiumSandbox.${k} != null then cfg.chromiumSandbox.${k} else auto
  ) autoChromiumSandbox;
  # Settings that ask for zypak (global or per app), for the assertion that
  # Spawn is wired (never a silent downgrade).
  zypakRequests =
    lib.mapAttrsToList (k: _: "chromiumSandbox.${k}") (
      lib.filterAttrs (_: v: v == "zypak") chromiumSandbox
    )
    ++ lib.mapAttrsToList (n: _: "apps.${n}.chromiumSandbox") (
      lib.filterAttrs (_: a: (a.chromiumSandbox or null) == "zypak") apps
    );

  wrapCfg = {
    # build errors and the report name per-app settings by this option
    origin.apps = "security.flatnix.apps";
    inherit chromiumSandbox;
    zypak = cfg.zypakPackage;
    overrides =
      if bindErrors == [ ] then
        lib.mapAttrs toOverride apps
      else
        throw "security.flatnix: refused extraBinds:\n  ${lib.concatStringsSep "\n  " bindErrors}";
    # who lists an app wants it sandboxed, also if Flathub does not have it
    policy = if cfg.onlyListedApps then "strict" else cfg.defaultPolicy;
    # "report-only" is the deprecated name of "sandboxed": the wrappers get
    # the new one
    desktopComponents =
      if cfg.desktopComponents == "report-only" then "sandboxed" else cfg.desktopComponents;
    inherit (cfg)
      broadGrantsCheck
      strictness
      permissionOrigins
      ;
    userLaunchers = {
      paths = map (p: builtins.unsafeDiscardStringContext (toString p)) userLaunchers;
      inherit desktopEntries;
    };
    exclude = lib.unique (map (e: if lib.isString e then e else lib.getName e) exclude);
    inherit (cfg) useBuiltinExcludes;
    inherit extraPackagesToWrap hostClosures;
    knownWrappers = map outPathOf cliWrappers;
    inherit knownWrapFns;
    fhs = { inherit (cfg.fhs) enable x11; };
    options = {
      inherit (cfg.hardening) readOnlyRoot ioUring;
      waylandSecurityContext = cfg.wayland.securityContext;
      inherit (cfg)
        systemdScope
        documentPortal
        a11yBus
        runtimeOverrides
        hostTheming
        x11
        landlock
        ;
      spawn = cfg.spawn.defaultAccess;
      # absent from the profiles unless on (lib/mkprofile wrap.py)
      dconf = cfg.dconf.enable;
    }
    # opt-in, and absent when off so that no wrapper changes
    // lib.optionalAttrs cfg.notifyBlocked { notifyBlocked = true; };
    tools = checkedTools;
  }
  // lib.optionalAttrs (homeManagerPaths != null) { inherit homeManagerPaths; };

  outPathOf = p: builtins.unsafeDiscardStringContext (toString p);

  # Output-specified elements (`pkgs.libressl.nc`) come back as the same
  # output of the wrapper (lib/wrapPackage.nix), so no re-selection here.
  wrap = flatnixLib.mkWrapFn wrapCfg;

  # Spawn availability and default access (`spawn.available`/`status`/
  # `defaultAccess`, docs/spawn.md 2.4, 5.1) and whether the `flatpak` shim
  # serves flatnix apps (`flatpakShim.active`, docs/security-tradeoffs.md
  # 3.1), for the report only; not part of wrapCfg's profile inputs, so they
  # never change a wrapper.
  reportCfg =
    wrapCfg
    // lib.optionalAttrs (cfg.spawn ? available) {
      spawn = {
        inherit (cfg.spawn) available status defaultAccess;
        # structured for `flatnix doctor`: Spawn given way to a system
        # Flatpak (modules/nixos.nix); never parsed from `status`
        yielded = cfg.spawn.yielded or false;
      };
    }
    // lib.optionalAttrs (reportHost != null) {
      host = reportHost;
    }
    // lib.optionalAttrs (cfg.flatpakShim ? active) {
      flatpakShim = {
        inherit (cfg.flatpakShim) active;
      };
    }
    # `flatnix cves` installed (docs/cves.md): the report only says so,
    # its findings stay out of the report (they change with the feed)
    // lib.optionalAttrs (cfg.cves.enable or false) {
      cves = {
        command = "flatnix cves";
      };
    }
    // {
      # docs/updates.md 1
      inherit databaseAge;
      # no self opt-out CHECK for flatnix's own packages
      ownPackages = map outPathOf (ownPackages ++ [ permissionsDiffTool ]);
    };

  # The original of a wrapper that these settings made; anything else
  # (nixpkgs wrappers that carry their own `passthru.unwrapped`, e.g.
  # mpv-with-scripts, and packages that only claim to be a flatnix wrapper)
  # is itself.
  isOwnWrapper = flatnixLib.genuineWrapper (wrapCfg // { knownWrapFns = [ ]; });
  # ... or one of `knownWrapFns` made (the NixOS module's, inside NixOS):
  # installed with its own profiles, but not these settings' to recompute.
  isKnownWrapper = flatnixLib.genuineWrapper wrapCfg;
  original = p: if isOwnWrapper p then p.unwrapped else p;
  # GUI wrappers; the module's cli sandbox wrappers (modules/cli.nix) are
  # neither candidates nor wrapped GUI apps for the diagnostics.
  cliPaths = map outPathOf cliWrappers;
  isCliWrapper = p: p ? flatnixCli && builtins.elem (outPathOf p) cliPaths;
  isGuiWrapper = p: lib.isDerivation p && !(isCliWrapper p) && isOwnWrapper p;

  # Candidate list for the report: the unwrapped originals.
  unwrapped =
    ps: lib.unique (map original (lib.filter (p: lib.isDerivation p && !(isCliWrapper p)) ps));

  # Whether the hooks may wrap a package of the name `n`: every one, or with
  # `onlyListedApps` those that the configuration lists. The hooks leave the
  # others alone, and no diagnostic is about them. `wrap` does not ask: who
  # calls wrapPackage has chosen the package.
  forcedNames = map lib.getName extraPackagesToWrap;
  listed = n: !cfg.onlyListedApps || apps.${n}.enable or false || builtins.elem n forcedNames;

  # Parsed once, not per package (the permissions DB is several MB).
  broadDb = cfg.database.permissions or (lib.importJSON ../db/flathub-permissions.json);
  # Flatpak arch name of the host (lib/wrapPackage.nix flatpakArch).
  broadArch =
    let
      host = pkgs.stdenv.hostPlatform;
    in
    if host.isx86_64 then
      "x86_64"
    else if host.isAarch64 then
      "aarch64"
    else if host.isx86_32 then
      "i386"
    else
      "arm";

  # What the package lists say about the configuration, and the checks
  # against the Flathub database. Both are part of the result of this file,
  # and no wrapper depends on them.
  findings = import ./findings.nix {
    inherit
      lib
      pkgs
      cfg
      common
      apps
      exclude
      extraPackagesToWrap
      flatnixLib
      wrapCfg
      reportCfg
      wrap
      isOwnWrapper
      isGuiWrapper
      forcedNames
      listed
      outPathOf
      broadDb
      broadArch
      ;
  };
  inherit (findings) deferredLauncher;
  updates = import ./updates.nix {
    inherit
      lib
      pkgs
      cfg
      broadDb
      broadArch
      ;
  };
  inherit (updates) databaseAge dbGenerated;

  # The command on PATH (passthru.flatnixSkip: never wrapped itself).
  permissionsDiffTool =
    pkgs.runCommand "flatnix-permissions-diff"
      {
        passthru.flatnixSkip = true;
        meta.mainProgram = "flatnix-permissions-diff";
        preferLocalBuild = true;
      }
      ''
        mkdir -p $out/bin
        ln -s ${cfg.package}/bin/flatnix-permissions-diff $out/bin/
      '';

  # ---------------------------------------------------------------------
  # `flatnix run` (security.flatnix.imperativeRun.enable,
  # lib/imperative-run.nix): the file the command evaluates. It holds the
  # store paths the builder needs and the global settings, never `apps`
  # entries, excludes or the package lists (wrapImperative applies none),
  # so it does not depend on what is installed.
  imperativeRunSource = builtins.path {
    name = "flatnix-imperative-run-source";
    path = ../.;
    filter =
      p: _:
      let
        rel = lib.removePrefix (toString ../. + "/") (toString p);
        under = d: rel == d || lib.hasPrefix "${d}/" rel;
      in
      (under "lib" && !(under "lib/tests"))
      || under "modules"
      # the names lib/wrapPackage.nix takes in `options`, `tools` and `hostClosures`
      || rel == "launcher"
      || rel == "launcher/profile.schema.json";
  };
  imperativeRunSettings = pkgs.writeText "flatnix-imperative-run.json" (
    builtins.toJSON {
      system = pkgs.stdenv.hostPlatform.system;
      # The tools of the configuration's wrappers (lib/wrapPackage.nix
      # closureRoots and defaultTools), so a run uses the same builds:
      # lib/imperative-run.nix imports nixpkgs only for build helpers.
      hostTools = {
        bash = "${pkgs.bash}";
        coreutils = "${pkgs.coreutils}";
        xdgUtils = "${pkgs.flatpak-xdg-utils}";
        bubblewrap = "${pkgs.bubblewrap}";
        xdgDbusProxy = "${pkgs.xdg-dbus-proxy}";
        inherit (pkgs) runtimeShell;
      };
      packages = {
        launcher = "${cfg.package}";
        seccompFilters = "${cfg.seccompFilters}";
        database = "${cfg.database}";
        mkprofile = "${flatnixLib.mkprofile}";
        buildCheck = "${flatnixLib.build-check}";
        zypak = "${cfg.zypakPackage}";
      };
      wrap = {
        inherit (wrapCfg)
          chromiumSandbox
          options
          tools
          hostClosures
          fhs
          ;
        inherit (cfg) broadGrantsCheck strictness;
      };
    }
  );
  # The settings file refers to store paths: its text has their context,
  # which fromJSON refuses. `flatnix run` evaluates the generated file in
  # pure mode, where a store path is readable only when fetched by its NAR
  # hash: the command passes the hashes of the file and its references
  # (`narHashes`, from `nix path-info`), so every path read here is a
  # direct reference, and lib/imperative-run.nix gives a path that is only
  # referred to its context back
  # (builtins.appendContext; builtins.storePath is not allowed).
  imperativeRunFile =
    pkgs.writeText "flatnix-wrap.nix" ''
      # Generated by flatnix (security.flatnix.imperativeRun.enable): the
      # function `flatnix run` evaluates (lib/imperative-run.nix), applied to
      # this configuration's settings.
      request: package:
      let
        read =
          p:
          (builtins.fetchTree {
            type = "path";
            path = p;
            narHash = request.narHashes.''${p};
          }).outPath;
      in
      import (read "${imperativeRunSource}" + "/lib/imperative-run.nix") {
        settings = builtins.fromJSON (
          builtins.unsafeDiscardStringContext (builtins.readFile (read "${imperativeRunSettings}"))
        );
        nixpkgs = read "${pkgs.path}";
      } request package
    ''
    # for the evaluation test (tests/eval/imperative-run.nix)
    // {
      source = imperativeRunSource;
      settings = imperativeRunSettings;
      globalSettings = lib.attrNames wrapCfg;
    };
in
findings
// updates
// {
  inherit imperativeRunFile;
  inherit
    flatnixLib
    isKnownWrapper
    unwrapped
    listed
    wrapCfg
    wrap
    bindErrors
    toolErrors
    chromiumSandbox
    zypakRequests
    zypakByDefault
    ;
  # next to the nix-store of the wrappers (lib/wrapPackage.nix defaultTools)
  nixInstantiate = "${dirOf (checkedTools.nixStore or "${pkgs.nix}/bin/nix-store")}/nix-instantiate";

  # The permission manifest of a generation (docs/updates.md 2): the
  # profiles of the flatnix wrappers among `packages` (the hooked lists),
  # written by flatnix-permissions-diff at build time. Only the outputs a
  # profile can be in (the installed ones) are read.
  permissionsManifest =
    packages:
    let
      wrappers = lib.filter (p: lib.isDerivation p && (isCliWrapper p || isKnownWrapper p)) packages;
      outs =
        p:
        let
          u = p.unwrapped or p;
        in
        if p.outputSpecified or false then
          [ p ]
        else
          map (o: p.${o} or p) (u.meta.outputsToInstall or [ (builtins.head (u.outputs or [ "out" ])) ]);
      roots = lib.unique (map toString (lib.concatMap outs wrappers));
      # Every installed package by name, with its outputs when it is a
      # flatnix wrapper: the tool records those with no profile as
      # `unsandboxed`, so that an app whose sandbox disappears (excluded, a
      # build-time passthrough) counts as a widening, not as uninstalled.
      # Names only for the others: they are never built for the manifest.
      installedLine =
        p:
        let
          isWrapper = isCliWrapper p || isKnownWrapper p;
          name = builtins.unsafeDiscardStringContext (
            lib.getName (if isWrapper then p.unwrapped or p else p)
          );
        in
        lib.concatStringsSep "\t" ([ name ] ++ lib.optionals isWrapper (map toString (outs p)));
      lines = map (p: {
        launcher = deferredLauncher p;
        line = installedLine p;
      }) (lib.filter lib.isDerivation packages);
      # An app that a launcher starts without flatnix (deferredLauncher) is
      # installed too, unless the list has the app itself: an app that was
      # sandboxed before is then no uninstalled one. With the outputs of the
      # launcher: what a sandboxed launcher starts is in that sandbox.
      names = lib.genAttrs (map (
        x: builtins.head (lib.splitString "\t" (builtins.unsafeDiscardStringContext x.line))
      ) lines) (_: true);
      launched = lib.filter (
        x: x.launcher != null && !x.launcher.usesFlatnix && !(names ? ${x.launcher.app})
      ) lines;
      installed = lib.unique (
        map (x: x.line) lines
        ++ map (
          x: lib.concatStringsSep "\t" ([ x.launcher.app ] ++ builtins.tail (lib.splitString "\t" x.line))
        ) launched
      );
    in
    pkgs.runCommand "flatnix-permissions.json"
      {
        roots = lib.concatStringsSep "\n" roots + "\n";
        installed = lib.concatStringsSep "\n" installed + "\n";
        passAsFile = [
          "roots"
          "installed"
        ];
        preferLocalBuild = true;
        allowSubstitutes = false;
      }
      ''
        ${cfg.package}/bin/flatnix-permissions-diff --write-manifest "$out" --roots "$rootsPath" --installed "$installedPath" \
          --db ${cfg.database}/share/flatnix/flathub-permissions.json --arch ${broadArch} \
          ${lib.optionalString (dbGenerated != null) "--db-generated ${lib.escapeShellArg dbGenerated}"}
      '';
  inherit permissionsDiffTool;

  # The function used by every `apply` hook. Identity when disabled, for
  # every element that is not a derivation (strings, paths, mkIf leftovers)
  # and for packages that are not `listed`.
  apply =
    ps:
    if cfg.enable then
      map (p: if lib.isDerivation p && listed (lib.getName p) then wrap p else p) ps
    else
      ps;

  # The report of the hooked list `packages`, with other reports appended
  # (`[ { label; report; } ]`). Of the packages that `onlyListedApps` leaves
  # alone it has only the number.
  reportWith =
    packages: sections:
    let
      split = lib.partition (p: listed (lib.getName p) || isKnownWrapper p) (
        lib.filter lib.isDerivation packages
      );
      leftAlone = builtins.length (unwrapped split.wrong);
    in
    flatnixLib.reportWithSections (
      reportCfg // lib.optionalAttrs cfg.onlyListedApps { onlyListedApps = { inherit leftAlone; }; }
    ) (unwrapped split.right) sections;
}
