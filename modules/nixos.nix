# SPDX-License-Identifier: GPL-3.0-or-later
#
# flatnix NixOS module (docs/architecture.md 4.4, docs/interfaces.md 5).
#
#   imports = [ flatnix.nixosModules.default ];
#   security.flatnix.enable = true;
#
# Mechanism: the package-list options are re-declared with ONLY an `apply`
# (plus `type` for the users.users submodule). nixpkgs declares no `apply`
# on any of them (checked against nixpkgs a349d4b: system-path.nix,
# users-groups.nix, dbus.nix, systemd.nix), so lib/modules.nix merges the
# declarations. A second module adding an `apply` to the same option makes
# evaluation throw "The option ... is already declared in ...".
#
# Recursion rule: the wrap function depends only on `security.flatnix.*`.
# Nothing here that feeds `apply` reads `environment.systemPackages`,
# `system.path` or `environment.etc`. `/etc/flatnix/host.json` does read a
# few `environment.etc` sources, but wrappers never depend on it (they
# reference the fixed path /etc/flatnix/host.json as a string). Likewise
# `/etc/flatnix/apps.json` (the app index) reads the hooked package lists,
# and flatnix-migrate and the `flatpak` shim name it only as a fixed path.
{
  config,
  options,
  lib,
  pkgs,
  ...
}:
let
  inherit (lib)
    mkOption
    mkIf
    mkMerge
    types
    ;

  cfg = config.security.flatnix;

  # Spawn wiring (docs/spawn.md 2.2). Default: flatnix's own portal unit,
  # flatnix callers only. Opt-in (`interceptFlatpakPortal`): the system
  # Flatpak's portal unit gets FLATPAK=<flatnix-spawn> (drop-in).
  flatpakEnabled = config.services.flatpak.enable or false;
  # Interception needs a system Flatpak to intercept. Without one the
  # setting is ignored with a warning and flatnix runs its own portal
  # (mode A): removing services.flatpak.enable must not break the build.
  interceptAsked = cfg.spawn.interceptFlatpakPortal;
  intercept = interceptAsked && flatpakEnabled;
  # spawn.realFlatpak is read only when intercepting; otherwise a warning
  # says it is ignored.
  realFlatpakIgnored = cfg.spawn.realFlatpak != null && !intercept;
  # Whether `spawn.enable` was set by the user (any definition above the
  # option default, mkDefault included).
  spawnExplicit =
    options.security.flatnix.spawn.enable.highestPrio < (lib.mkOptionDefault null).priority;
  # With a system Flatpak and no choice made, Spawn for flatnix apps is off
  # with a warning: flatnix gives way (docs/spawn.md 2.4, D2a).
  spawnYields = cfg.spawn.enable && flatpakEnabled && !intercept && !spawnExplicit;
  spawnWired = cfg.enable && cfg.spawn.enable && !spawnYields;
  spawnPortalPackage =
    if intercept then config.services.flatpak.package else cfg.spawn.flatpakPortalPackage;
  spawnWiring = import ./spawn.nix {
    inherit lib pkgs cfg;
    realFlatpak =
      if !intercept then
        null
      else if cfg.spawn.realFlatpak != null then
        cfg.spawn.realFlatpak
      else
        "${config.services.flatpak.package}/bin/flatpak";
  };

  common = import ./common-options.nix {
    inherit lib pkgs;
    variant = "nixos";
  };

  # apps.<name>.audio = "playback-only" (docs/configuration.md, "Audio:
  # playback only"): the per-user playback-only PulseAudio server
  audioPlayback = import ./audio-playback.nix { inherit pkgs; };
  playbackOnlyApps = lib.attrNames (
    lib.filterAttrs (_: a: (a.audio or null) == "playback-only") cfg.apps
  );
  playbackServerOn = cfg.audio.playbackOnlyServer.enable;

  # The `flatpak` shim (docs/architecture.md 6.15): on by default without a
  # system Flatpak. Next to one it is opt-in (`flatpakShim.enable = true`),
  # with a warning while no choice is made.
  shimAsked = cfg.flatpakShim.enable;
  shimOn = cfg.enable && (if shimAsked == null then !flatpakEnabled else shimAsked);
  shimWiring = import ./flatpak-shim.nix { inherit lib pkgs cfg; };
  shimPackage = shimWiring.package {
    realFlatpak = if flatpakEnabled then "${config.services.flatpak.package}/bin/flatpak" else null;
    indexes = [ "/etc/flatnix/apps.json" ];
    deferred = [ "/etc/flatnix/deferred-apps.json" ];
    inherit (glue) nixInstantiate;
  };
  # apps that opt into DynamicLauncher: their launchers need the shim
  # (docs/security-tradeoffs.md 3.1, 3.5)
  dlApps = shimWiring.dynamicLauncherApps cfg.apps;
  # flatnix-migrate and the `flatnix` command (below)
  migratePackage = appIndex.migrate {
    indexes = [ "/etc/flatnix/apps.json" ];
    deferred = [ "/etc/flatnix/deferred-apps.json" ];
    inherit (glue) nixInstantiate;
  };
  commandPackage = appIndex.command {
    launcher = cfg.package;
    indexes = [ "/etc/flatnix/apps.json" ];
    deferred = [ "/etc/flatnix/deferred-apps.json" ];
    inherit (glue) nixInstantiate;
    reportDirs = [ "/etc/flatnix" ];
    vulnix = if cfg.cves.enable then cfg.cves.package else null;
    # the file's own store path, not the /etc link: no indirection
    imperativeRun = if imperativeRunOn then "${glue.imperativeRunFile}" else null;
  };
  # `flatnix run` (security.flatnix.imperativeRun.enable)
  imperativeRunOn = cfg.enable && cfg.imperativeRun.enable;

  # ---------------------------------------------------------------------
  # Landlock and the configured kernel (docs/security-tradeoffs.md 1.2).
  # IPC scoping needs Landlock ABI 6 (Linux 6.12). Report and warnings
  # only: `auto` stays `auto` (the running kernel differs from the
  # configured one until the reboot, and older generations boot too).

  # Whether some sandbox uses Landlock: the global value (GUI apps), an
  # `apps.*` entry that is not "off", or an enabled `cli.*` entry whose own
  # `landlock`, else the global value, is not "off"; here or in a Home
  # Manager user that loads the flatnix HM module (its `apps` on top of
  # the NixOS ones, as modules/home-manager.nix merges them). An `apps`
  # entry counts without a matching installed package: app-ID keys are
  # only resolved at build time (a stray warning at worst).
  appsUseLandlock =
    apps: lib.any (a: (a.landlock or null) != null && a.landlock != "off") (lib.attrValues apps);
  cliUsesLandlock =
    global: cli:
    lib.any (
      e: (e.enable or true) && (if (e.landlock or null) == null then global else e.landlock) != "off"
    ) (lib.attrValues cli);
  hmLandlockUsed =
    u:
    let
      c = u.security.flatnix;
    in
    (c.enable && c.landlock != "off")
    || cliUsesLandlock c.landlock (c.cli or { })
    || (c.enable && appsUseLandlock (cfg.apps // c.apps));
  landlockUsed =
    (cfg.enable && cfg.landlock != "off")
    || cliUsesLandlock cfg.landlock cfg.cli
    || (cfg.enable && appsUseLandlock cfg.apps)
    || lib.any hmLandlockUsed (
      lib.attrValues (lib.filterAttrs (_: u: u ? security && u.security ? flatnix) hmUsers)
    );
  kernelVersion = config.boot.kernelPackages.kernel.version or null;
  # A container runs the host's kernel, which this configuration does not
  # set; neither does one with `boot.kernel.enable = false` (a container
  # that brings no kernel of its own).
  landlockKernelChecked =
    landlockUsed
    && !config.boot.isContainer
    && (config.boot.kernel.enable or true)
    && kernelVersion != null;
  landlockOldKernel = landlockKernelChecked && lib.versionOlder kernelVersion "6.12";
  # The kernel keeps the LAST lsm= on its command line, and NixOS renders
  # `security.lsm` as one more lsm= in `boot.kernelParams`. With no lsm=
  # at all, the kernel's built-in CONFIG_LSM list decides, which evaluation
  # cannot see: no warning then.
  lsmParams = lib.filter (lib.hasPrefix "lsm=") config.boot.kernelParams;
  lastLsm = if lsmParams == [ ] then null else lib.last lsmParams;
  landlockNotInLsm =
    landlockKernelChecked
    && !landlockOldKernel
    && lastLsm != null
    # the kernel takes `lsm="a,b"` as `a,b`
    && !(lib.elem "landlock" (
      lib.splitString "," (lib.replaceStrings [ "\"" ] [ "" ] (lib.removePrefix "lsm=" lastLsm))
    ));

  hmWrapFns = lib.mapAttrsToList (_: u: u.security.flatnix.wrapPackage) (
    lib.filterAttrs (
      _: u: u ? security && u.security ? flatnix && u.security.flatnix ? wrapPackage
    ) hmUsers
  );
  glue = import ./wrap.nix {
    inherit lib pkgs cfg;
    tools = common.nixosTools;
    hostClosures = {
      index = [ "/etc/flatnix/host.json" ];
      fallback = cfg.hostClosureFallback;
    };
    # report only (modules/wrap.nix reportCfg): no wrapper depends on it
    reportHost = if landlockOldKernel then { landlockOldKernel = kernelVersion; } else null;
    cliWrappers = lib.attrValues cliGlue.wrapped;
    # The Home Manager users' wrap functions: a wrapper one of them made
    # (`config.home-manager.users.<n>.security.flatnix.wrapPackage pkgs.x`
    # in environment.systemPackages) is that user's configuration's, not a
    # foreign one (lib/wrapPackage.nix genuineWrapper).
    knownWrapFns = hmWrapFns;
    # useUserPackages puts each user's `home.path` in users.users.<n>.packages
    homeManagerPaths = lib.mapAttrsToList (
      _: u: builtins.unsafeDiscardStringContext (toString u.home.path)
    ) hmUsers;
    ownPackages = lib.optional shimOn shimPackage ++ [
      migratePackage
      commandPackage
    ];
  };

  # The Nix daemon's trusted users and sandbox setting, for the warnings of
  # cli sandboxes with allowNixDaemon (docs/cli-sandbox.md 5.9): nix.conf is
  # nix.settings, then nix.extraOptions, whose lines win. A `trusted-users`
  # line there replaces the list, `extra-trusted-users` adds to it, the last
  # `sandbox` line decides (`build-use-sandbox` and `build-use-chroot` are
  # Nix's other names for it). Files that extraOptions includes are not read.
  nixSettings = config.nix.settings;
  nixExtraLines = lib.splitString "\n" (config.nix.extraOptions or "");
  nixLine =
    l:
    builtins.match "[[:space:]]*([A-Za-z-]+)[[:space:]]*=[[:space:]]*([^#]*[^#[:space:]])?[[:space:]]*(#.*)?" l;
  nixWords = v: lib.filter (w: w != "" && !lib.isList w) (builtins.split "[[:space:]]+" v);
  nixExtra = lib.filter (m: m != null) (map nixLine nixExtraLines);
  trustedUsers = lib.foldl' (
    acc: m:
    let
      key = builtins.elemAt m 0;
      words = nixWords (toString (builtins.elemAt m 1));
    in
    if key == "trusted-users" then
      words
    else if key == "extra-trusted-users" then
      acc ++ words
    else
      acc
  ) ((nixSettings.trusted-users or [ ]) ++ (nixSettings.extra-trusted-users or [ ])) nixExtra;
  nixSandbox = lib.foldl' (
    acc: m:
    let
      v = toString (builtins.elemAt m 1);
    in
    if
      !builtins.elem (builtins.elemAt m 0) [
        "sandbox"
        "build-use-sandbox"
        "build-use-chroot"
      ]
    then
      acc
    else if v == "true" then
      true
    else if v == "false" then
      false
    else
      v
  ) (nixSettings.sandbox or true) nixExtra;
  nixConfigUninspected = lib.filter (
    l: builtins.match "[[:space:]]*!?include[[:space:]].*" l != null
  ) nixExtraLines;

  # security.flatnix.cli.* (docs/cli-sandbox.md)
  cliGlue = import ./cli.nix {
    inherit lib glue;
    inherit (cfg) cli;
    defaultShell = cfg.cliShell.default;
    nixPackage = config.nix.package;
    inherit trustedUsers nixSandbox nixConfigUninspected;
  };
  cliEnabled = cliGlue.wrapped != { };

  # services.dbus.packages contains `config.system.path` (dbus.nix), whose
  # members are already wrapped by the systemPackages hook. Wrapping the
  # aggregate again would re-group every unwrapped member (e.g. excluded
  # apps) at build time, so the system profile is left alone here. It is
  # recognised by store path: any package can take its name.
  isSystemPath =
    p:
    lib.isDerivation p && (p.name or "") == "system-path" && toString p == toString config.system.path;
  applyIf =
    enabled: ps:
    if enabled then map (p: if isSystemPath p then p else builtins.head (glue.apply [ p ])) ps else ps;

  # ---------------------------------------------------------------------
  # /etc/flatnix/host.json (architecture.md 6.4)

  inherit (builtins) storeDir;

  # "/nix/store/<hash>-<name>/sub/path" -> "/nix/store/<hash>-<name>", with
  # the string context of the input kept (substring preserves context;
  # builtins.match is only used to measure the length).
  storeRoot =
    s:
    let
      str = toString s;
      m = builtins.match "(${lib.escapeRegex storeDir}/[^/]+).*" str;
    in
    if m == null then null else builtins.substring 0 (builtins.stringLength (builtins.head m)) str;

  graphicsDriver = config.systemd.tmpfiles.settings.graphics-driver or { };
  gpuRoots = lib.optionals (config.hardware.graphics.enable or false) [
    (graphicsDriver."/run/opengl-driver"."L+".argument or null)
    (graphicsDriver."/run/opengl-driver-32"."L+".argument or null)
  ];

  etc = config.environment.etc;
  # /etc/fonts -> fontconfig-etc (a buildEnv of fonts.fontconfig.confPackages).
  # With a single confPackage (the default) buildEnv collapses etc/fonts into
  # a symlink to that package, so realpath(/etc/fonts), which the launcher
  # looks up, is the confPackage (fontconfig-conf), not fontconfig-etc. Key
  # both.
  fontsEnabled = (config.fonts.fontconfig.enable or false) && etc ? fonts && etc.fonts.enable;
  fontRoots = lib.optionals fontsEnabled (
    [ etc.fonts.source ] ++ map toString (config.fonts.fontconfig.confPackages or [ ])
  );

  isAlsaEtc = name: name == "asound.conf" || name == "alsa" || lib.hasPrefix "alsa/" name;
  alsaRoots = lib.mapAttrsToList (_: e: e.source) (
    lib.filterAttrs (name: e: isAlsaEtc name && e.enable) etc
  );

  hostRoots =
    let
      all = map storeRoot (gpuRoots ++ fontRoots ++ alsaRoots ++ map toString cfg.extraHostClosureRoots);
      valid = lib.filter (r: r != null) all;
    in
    # dedup on the context-free string (listToAttrs keeps the first
    # occurrence; every root carries its context, so any one will do)
    lib.attrValues (
      lib.listToAttrs (map (r: lib.nameValuePair (builtins.unsafeDiscardStringContext r) r) valid)
    );

  hostJson = pkgs.writeText "flatnix-host.json" (
    builtins.toJSON {
      schemaVersion = 1;
      closures = lib.listToAttrs (
        map (
          r:
          lib.nameValuePair (builtins.unsafeDiscardStringContext r) "${
            pkgs.closureInfo { rootPaths = [ r ]; }
          }/store-paths"
        ) hostRoots
      );
    }
  );

  # ---------------------------------------------------------------------
  # checks

  sysctl = config.boot.kernel.sysctl;
  sysctlIsZero =
    k:
    let
      v = sysctl.${k} or null;
    in
    v == 0 || v == false || v == "0";

  # Files that declare environment.systemPackages besides nixpkgs and us.
  thisFile = toString ./nixos.nix;
  foreignSystemPackagesDecls = lib.filter (
    f:
    let
      s = toString f;
    in
    s != thisFile && !(lib.hasSuffix "/nixos/modules/config/system-path.nix" s)
  ) options.environment.systemPackages.declarations;

  hasHM = options ? home-manager && options.home-manager ? users;
  hmUsers = if hasHM then config.home-manager.users else { };
  # HM users whose `home.packages` are not hooked at all (the flatnix HM
  # module is neither injected nor imported by the user). With
  # `onlyListedApps` only those who have a listed app.
  hmUnhooked = lib.attrNames (
    lib.filterAttrs (
      _: u:
      !(u ? security && u.security ? flatnix)
      && (!cfg.onlyListedApps || lib.any (p: glue.listed (lib.getName p)) (u.home.packages or [ ]))
    ) hmUsers
  );
  # HM users with flatnix enabled (possibly while the NixOS side is off):
  # their wrappers point at /etc/flatnix/host.json, so it must exist.
  hmEnabled = lib.any (u: u.security.flatnix.enable or false) (lib.attrValues hmUsers);
  # The app index (/etc/flatnix/apps.json, modules/app-index.nix): the
  # system packages for everyone, each user's packages
  # (users.users.<n>.packages, Home Manager's home.packages) for that user,
  # keyed by the account name (`users.users.<n>.name`, what getpwuid gives).
  # The `flatpak` shim and flatnix-migrate read it. Built from the hooked
  # (wrapped) lists; nothing on the apply path reads it.
  appIndex = import ./app-index.nix { inherit lib pkgs; };
  packagesOfUsers = lib.zipAttrsWith (_: lib.concatLists) (
    lib.mapAttrsToList (n: u: {
      ${u.name} = u.packages ++ (hmUsers.${n}.home.packages or [ ]);
    }) config.users.users
  );
  appIndexFile = appIndex.index {
    apps = config.environment.systemPackages;
    label = "environment.systemPackages";
    users = packagesOfUsers;
  };
  # The apps in the same lists that a launcher fetches at their first start,
  # for the readers of the app index (/etc/flatnix/deferred-apps.json)
  deferredAppsFile =
    let
      of = glue.deferredApps ([ glue.wrap ] ++ hmWrapFns);
    in
    appIndex.deferred {
      apps = of config.environment.systemPackages;
      users = lib.mapAttrs (_: of) packagesOfUsers;
    };
  # Explicit app ID clashes per user (users.users.<n>.packages with Home
  # Manager's home.packages, one list as in the app index). Only those with
  # a package of users.users.<n>.packages: the Home Manager module asserts
  # on its own list.
  appIdUserClashes = lib.concatLists (
    lib.mapAttrsToList (
      n: u:
      let
        own = map (p: builtins.unsafeDiscardStringContext (p.unwrapped or p).name) (
          lib.filter lib.isDerivation u.packages
        );
        ownPaths = map (p: builtins.unsafeDiscardStringContext (toString (p.unwrapped or p))) (
          lib.filter lib.isDerivation u.packages
        );
      in
      map
        (c: {
          assertion = false;
          message = glue.appIdClashMessage "the packages of user ${u.name} (users.users.${n}.packages, home-manager.users.${n}.home.packages)" c;
        })
        (
          lib.filter (c: lib.any (h: builtins.elem h.name own) c.packages) (
            glue.explicitAppIdClashes (u.packages ++ (hmUsers.${n}.home.packages or [ ]))
          )
        )
      # two builds of one app (glue.sameNameClashes), named with the user's
      # Home Manager `programs.<name>` options that install one
      ++
        map
          (c: {
            assertion = false;
            message =
              glue.sameNameClashMessage
                "the packages of user ${u.name} (users.users.${n}.packages, home-manager.users.${n}.home.packages)"
                (glue.programsFor {
                  config = hmUsers.${n} or { };
                  prefix = "home-manager.users.${n}.";
                })
                c;
          })
          (
            lib.filter (c: lib.any (h: builtins.elem h.path ownPaths) c.packages) (
              glue.sameNameClashes (u.packages ++ (hmUsers.${n}.home.packages or [ ]))
            )
          )
    ) config.users.users
  );
  # Their reports, appended to system.build.flatnixReport (one section per
  # user that loads the flatnix Home Manager module).
  hmReports = lib.mapAttrsToList (n: u: {
    label = "Home Manager user ${n} (home-manager.users.${n}.home.flatnixReport)";
    report = u.home.flatnixReport;
  }) (lib.filterAttrs (_: u: u ? home && u.home ? flatnixReport) hmUsers);

  # cli entries shadowed on PATH (docs/security-tradeoffs.md 8.4). A cli
  # wrapper has priority only inside its own profile. A copy of the same
  # tool in a profile that comes before it on PATH (the per-user profile,
  # ~/.nix-profile) or that buildEnv merges with it at the same priority
  # (home-manager-path next to users.users.<n>.packages) runs without the
  # cli sandbox. Matched by package identity: lib.getName or
  # meta.mainProgram, and the entry's `programs`.
  cliIdsOf = p: [
    (lib.getName p)
    (p.meta.mainProgram or (lib.getName p))
  ];
  cliTargets =
    entries:
    lib.mapAttrsToList (n: e: {
      name = n;
      ids = lib.unique (cliIdsOf e.package ++ lib.optionals (e.programs != null) e.programs);
    }) (lib.filterAttrs (_: e: (e.enable or true) && (e.package or null) != null) entries);
  cliMatches = t: p: lib.any (i: builtins.elem i t.ids) (cliIdsOf p);
  # The copies in `ps` of the tool of target `t` (a GUI-wrapped copy of a
  # command-line tool keeps its programs unwrapped), unless `ps` holds a cli
  # wrapper for it: that one wins inside the profile.
  cliCopiesIn =
    t: ps:
    let
      drvs = lib.filter lib.isDerivation ps;
      covered = lib.any (p: p ? flatnixCli && cliMatches t p) drvs;
    in
    lib.optionals (!covered) (
      lib.unique (map lib.getName (lib.filter (p: !(p ? flatnixCli) && cliMatches t p) drvs))
    );
  nixosCliTargets = cliTargets cfg.cli;
  useUserPackages = config.home-manager.useUserPackages or false;
  cliShadows = lib.concatLists (
    lib.mapAttrsToList (
      n: u:
      let
        hmCli = cliTargets (hmUsers.${n}.security.flatnix.cli or { });
        line =
          where: t: copies:
          lib.optional (
            copies != [ ]
          ) "cli.${t.name}: ${lib.concatStringsSep ", " copies} in ${where} (user ${u.name})";
        check =
          where: targets: ps:
          lib.concatMap (t: line where t (cliCopiesIn t ps)) targets;
      in
      check "users.users.${n}.packages" nixosCliTargets u.packages
      ++ check "home-manager.users.${n}.home.packages" nixosCliTargets (hmUsers.${n}.home.packages or [ ])
      # The user's Home Manager cli wrappers are in home-manager-path, which
      # joins users.users.<n>.packages in one profile at the same priority.
      ++ lib.optionals useUserPackages (
        check "users.users.${n}.packages, next to Home Manager's cli wrapper" hmCli u.packages
      )
    ) config.users.users
  );

  # ---------------------------------------------------------------------
  # diagnostics (warnings only; see wrap.nix)

  hookedPackages =
    config.environment.systemPackages
    ++ lib.concatMap (u: u.packages) (lib.attrValues config.users.users);
  permissionsManifest = glue.permissionsManifest hookedPackages;
  candidates = glue.unwrapped hookedPackages;
  # NixOS `apps` entries also apply to every Home Manager user. Names only
  # (a wrapper has the name of its package): the Home Manager module's
  # wrappers are not this module's to unwrap.
  hmPackages = lib.concatMap (u: u.home.packages or [ ]) (lib.attrValues hmUsers);
  hmCandidates = lib.filter (p: lib.isDerivation p && !(p ? flatnixCli)) hmPackages;

  appKeys = glue.unmatchedAppKeys {
    keys = builtins.attrNames cfg.apps;
    candidates =
      candidates
      ++ serviceCandidates
      ++ hmCandidates
      ++ glue.variantOrigins false hookedPackages
      ++ glue.variantOrigins true hmCandidates;
    sources = rawSources;
    wrapFns = [ glue.wrap ] ++ hmWrapFns;
  };
  unlistedAppIds = glue.unlistedAppIds (builtins.attrNames cfg.apps) (hookedPackages ++ hmPackages);
  # NixOS `exclude` entries also apply to every Home Manager user.
  unmatchedExcludes = glue.unmatchedExcludes cfg.exclude (
    candidates ++ serviceCandidates ++ hmCandidates
  ) rawSources;
  excludedApps = glue.builtinExcludedApps candidates;
  # The packages of every list the hooks wrap, for the warnings about
  # packages that decide their own sandbox (security-tradeoffs.md 5.6):
  # the D-Bus service and unit packages too, when their hooks are on.
  servicePackages =
    lib.optionals cfg.wrapServicePackages dbusPackages
    ++ lib.optionals cfg.wrapSystemdPackages config.systemd.packages;
  dbusPackages = lib.filter (p: !(isSystemPath p)) config.services.dbus.packages;
  serviceCandidates = glue.unwrapped servicePackages;
  # `onlyListedApps`: every list, also with the hooks for services off
  allPackages = hookedPackages ++ dbusPackages ++ config.systemd.packages;
  listedUnwrapped = glue.listedUnwrapped allPackages;
  plainServices = (glue.listedUnwrapped dbusPackages).unhooked;
  plainUnits = (glue.listedUnwrapped config.systemd.packages).unhooked;
  plainCopies = glue.plainCopies allPackages [ ];
  selfOptOuts = glue.selfOptOuts (candidates ++ serviceCandidates);
  claimedWrappers = glue.claimedWrappers (candidates ++ serviceCandidates);
  fhsDisabledApps = glue.fhsDisabledApps hookedPackages;
  fhsSpawnNoneApps = glue.fhsSpawnNoneApps hookedPackages;
  broadGrantApps = lib.optionals cfg.warnBroadGrants (glue.broadGrants hookedPackages);
  # Wrapped multi-arch FHS packages (architecture.md 5.10): their 32-bit programs
  # need the 32-bit GPU driver tree (/run/opengl-driver-32).
  fhs32Apps = lib.unique (
    map lib.getName (
      lib.filter (
        p:
        (p.flatnixWrapped or false)
        && (p.flatnixSpec.fhsEnv.multiArch or false)
        && !(p.flatnixSpec.fhsEnv.disabled or true)
      ) hookedPackages
    )
  );

  # Host options that make X11 reachable over TCP (docs/security-tradeoffs.md
  # 2.2): sandboxed apps with the network reach it under every `x11` mode.
  # Xorg applies -listen and -nolisten in order, the last one per transport
  # wins, and "tcp" stands for inet and inet6. Without "-listen", Xorg 1.17
  # and later do not listen on TCP, so `services.xserver.enableTCP` (it only
  # drops "-nolisten tcp") opens no listener. xserver.nix puts that
  # "-nolisten tcp" after the user's arguments, so "-listen tcp" needs
  # enableTCP or lib.mkAfter. Not `programs.ssh.forwardX11`: an ssh client
  # opens no listener on this host.
  xserverListensTcp =
    let
      words = lib.filter (w: lib.isString w && w != "") (
        builtins.split "[[:space:]]+" (toString config.services.xserver.displayManager.xserverArgs)
      );
      step =
        st: i:
        let
          flag = builtins.elemAt words i;
          t = builtins.elemAt words (i + 1);
          ts =
            if t == "tcp" then
              [
                "inet"
                "inet6"
              ]
            else
              lib.optional (lib.elem t [
                "inet"
                "inet6"
              ]) t;
        in
        if
          lib.elem flag [
            "-listen"
            "-nolisten"
          ]
        then
          st // lib.genAttrs ts (_: flag == "-listen")
        else
          st;
      last = lib.foldl' step {
        inet = false;
        inet6 = false;
      } (lib.range 0 (builtins.length words - 2));
    in
    last.inet || last.inet6;
  hostX11Tcp =
    lib.optional (
      config.services.openssh.enable && config.services.openssh.settings.X11Forwarding == true
    ) "services.openssh.settings.X11Forwarding = true"
    ++ lib.optional (
      config.services.xserver.enable && xserverListensTcp
    ) "\"-listen tcp\" in services.xserver.displayManager.xserverArgs";
  sshForwardsX11 = lib.any (lib.hasPrefix "services.openssh") hostX11Tcp;

  # Places where NixOS modules start programs by store path (warnings only,
  # docs/security-tradeoffs.md 5.5): enabled user units (ExecStart, script
  # and XDG autostart entries count with any reference to a package; the
  # other sources only with a reference to its programs), every
  # environment.etc file, the session variables and the X session commands.
  # /etc/set-environment and /etc/pam/environment are made from the
  # variables, which are scanned under their own names.
  rawSources =
    let
      exec = value: { inherit value; };
      any = value: {
        inherit value;
        any = true;
      };
      unit =
        n: u:
        let
          l = "systemd.user.services.${n}";
          sc = u.serviceConfig or { };
        in
        {
          "${l}.ExecStart" = any (sc.ExecStart or null);
          "${l}.script" = any (u.script or null);
          "${l}.preStart" = exec (u.preStart or null);
          "${l}.postStart" = exec (u.postStart or null);
        }
        # ExecStartPre, ExecStartPost, ExecStop, ExecReload, ExecCondition,
        # ..., and Environment
        // lib.mapAttrs' (k: v: lib.nameValuePair "${l}.${k}" (exec v)) (
          lib.filterAttrs (k: _: (lib.hasPrefix "Exec" k && k != "ExecStart") || k == "Environment") sc
        )
        # `path` reaches the unit as environment.PATH
        // lib.mapAttrs' (k: v: lib.nameValuePair "${l}.environment.${k}" (exec v)) (u.environment or { });
      etcFile =
        n: e:
        lib.nameValuePair "environment.etc.\"${n}\"" {
          value = glue.fileValues e;
          any = lib.hasPrefix "xdg/autostart/" (e.target or n);
        };
      session = config.environment.sessionVariables or { };
    in
    lib.concatMapAttrs unit (lib.filterAttrs (_: u: u.enable or true) config.systemd.user.services)
    // lib.mapAttrs' etcFile (
      lib.filterAttrs (_: e: e.enable) (
        removeAttrs etc [
          "set-environment"
          "pam/environment"
        ]
      )
    )
    // lib.mapAttrs' (k: v: lib.nameValuePair "environment.sessionVariables.${k}" (exec v)) session
    # environment.variables holds the session variables as well
    // lib.mapAttrs' (k: v: lib.nameValuePair "environment.variables.${k}" (exec v)) (
      removeAttrs (config.environment.variables or { }) (builtins.attrNames session)
    )
    // {
      "services.xserver.displayManager.sessionCommands" = exec (
        config.services.xserver.displayManager.sessionCommands or null
      );
    }
    // glue.launcherSources allPackages;
  rawRefs = glue.rawReferences (
    hookedPackages
    ++ lib.concatMap (u: glue.packagesOf (u.security.flatnix or { }) (u.home.packages or [ ])) (
      lib.attrValues hmUsers
    )
  ) rawSources;
  # environment.etc files (NixOS `programs.*` policies too, such as
  # programs.chromium.extraOpts) for a sandboxed app, whose /etc is the
  # sandbox's own (wrap.nix ignoredConfigFiles, docs/security-tradeoffs.md
  # 4.20). flatnix's own files are never an app's.
  ignoredConfig = lib.optionals cfg.warnIgnoredConfig (
    glue.ignoredConfigFiles {
      packages = hookedPackages;
      etcFiles = lib.filter (t: !(lib.hasPrefix "flatnix/" t)) (
        lib.mapAttrsToList (n: e: e.target or n) (lib.filterAttrs (_: e: e.enable) etc)
      );
    }
  );

in
{
  _class = "nixos";

  # Renamed, deprecated and removed options (CONTRIBUTING.md, "Deprecating
  # options"; the list is modules/deprecated-options.json).
  imports = import ./deprecated-options.nix {
    inherit lib;
    variant = "nixos";
  };

  options = {
    security.flatnix = common.options // {
      wrapPackage = common.wrapPackageOption glue.wrap;
      audio.playbackOnlyServer.enable = mkOption {
        type = types.bool;
        default = cfg.enable && playbackOnlyApps != [ ];
        defaultText = lib.literalMD "`true` when an `apps.<name>.audio` is `\"playback-only\"`";
        example = true;
        description = ''
          Run the playback-only PulseAudio server for every user: a second
          `pipewire-pulse`, socket-activated at
          `$XDG_RUNTIME_DIR/flatnix-pulse-playback/native`, whose every
          client may play but not record, load modules or change what is
          not its own, and a WirePlumber fragment that hides sources and
          capture streams from those clients. Apps with
          `apps.<name>.audio = "playback-only"` get its socket in place of
          the session's PulseAudio socket. Needs `services.pipewire` with
          WirePlumber. On by default when an app of this configuration is
          set to `"playback-only"`. Set it for Home Manager users whose apps
          are. See docs/configuration.md, "Audio: playback only".
        '';
      };
    };

    # Hooks: only `apply` (+ `type` for the submodule), see file header.
    environment.systemPackages = mkOption { inherit (glue) apply; };

    users.users = mkOption {
      type = types.attrsOf (
        types.submodule {
          options.packages = mkOption { inherit (glue) apply; };
        }
      );
    };

    services.dbus.packages = mkOption { apply = applyIf cfg.wrapServicePackages; };

    systemd.packages = mkOption { apply = applyIf cfg.wrapSystemdPackages; };

    # man-db.nix computes `subtractLists skipPackages systemPackages`; the
    # system list now holds wrappers, so add their wrapped forms to the skip
    # list (nixpkgs declares no `apply` here either).
    documentation.man.man-db.skipPackages = mkOption {
      apply = ps: ps ++ glue.apply ps;
      # No description here (it would clash with man-db.nix's); hidden so
      # that the manual's split options build, which evaluates this module
      # without nixpkgs' declaration, does not require one.
      internal = true;
      visible = false;
    };
  };

  config = mkMerge [
    {
      # Always available (also with enable = false, as a preview): every
      # candidate package, its decision, reason, app ID, method and source,
      # followed by the cli sandboxes and each Home Manager user's report.
      system.build.flatnixReport = glue.reportWith hookedPackages (cliGlue.reportSections ++ hmReports);
      # The cli sandboxes and their grants (CHECK lines need a look).
      system.build.flatnixCliReport = cliGlue.report;
    }

    (mkIf (cfg.enable || hmEnabled || cliEnabled) {
      environment.etc."flatnix/host.json".source = hostJson;
      # The profiles of installed wrappers (share/flatnix/<appId>.profile.json)
      # in the system and per-user profiles, so that `flatnix info <appId>`
      # finds those the app indexes do not list through $XDG_DATA_DIRS, as
      # `flatnix-run --show-permissions <appId>` does (docs/architecture.md
      # 6.16). Home Manager's own profile links all of share already.
      environment.pathsToLink = [ "/share/flatnix" ];
    })

    # flatnix-migrate (docs/configuration.md, "Moving existing app data"), the
    # `flatnix` command (`flatnix list`, `flatnix info`, `flatnix report`)
    # and the app index both read, for the system's and every user's apps,
    # and the report of this configuration (system.build.flatnixReport,
    # text only) that `flatnix report` prints.
    (mkIf (cfg.enable || hmEnabled) {
      environment = {
        etc = {
          "flatnix/wrap.nix" = lib.mkIf imperativeRunOn { source = glue.imperativeRunFile; };
          "flatnix/apps.json".source = appIndexFile;
          "flatnix/deferred-apps.json".source = deferredAppsFile;
          "flatnix/report.txt".source = "${config.system.build.flatnixReport}/report.txt";
          "flatnix/report.json".source = "${config.system.build.flatnixReport}/report.json";
        };
        # One package per app ID (docs/architecture.md 6.15): the index
        # fails the build when two packages of one list share an app ID.
        # system-path refers to it, so that this message comes before
        # anything that builds from both packages.
        extraSetup = ''
          : flatnix app index ${appIndexFile}
        '';
        systemPackages = [
          migratePackage
          commandPackage
        ];
      };
    })

    # docs/security-tradeoffs.md 2.2: X11 over TCP opened by host options.
    # Also for Home Manager users' apps and cli sandboxes on this host.
    (mkIf ((cfg.enable || hmEnabled || cliEnabled) && cfg.warnHostX11Exposure && hostX11Tcp != [ ]) {
      warnings = [
        ''
          security.flatnix: X11 is reachable over TCP on this host:
            ${lib.concatStringsSep "\n  " hostX11Tcp}
          Sandboxed apps that share the network can connect to it, also under
          `x11 = "deny"`: the X11 policy and Landlock withhold only the local
          X11 sockets. The X server still checks its cookie, so an app gets
          full X11 access (it can read the screen and the keyboard and inject
          input) when it can also read ~/.Xauthority or $XAUTHORITY (home or
          host access). The report marks these apps
          `NOTE: X11 withheld, but network + home access`.
          The launcher warns at start when it finds a listener on TCP ports
          6000-6063.${lib.optionalString sshForwardsX11 ''

            With X11Forwarding, sshd listens on 127.0.0.1:6010 and up (on all
            addresses with X11UseLocalhost = no) while a forwarded session is
            open. The display behind it is the ssh client's, and its cookie
            is in ~/.Xauthority on this host.''}
          See docs/security-tradeoffs.md 2.2. Set
          `security.flatnix.warnHostX11Exposure = false` to silence this warning.
        ''
      ];
    })

    # cli sandboxes: independent of `enable` (which governs GUI wrapping).
    {
      environment.systemPackages = cliGlue.packages;
      inherit (cliGlue) assertions;
      warnings =
        cliGlue.warnings
        ++ lib.optional (cliShadows != [ ]) ''
          security.flatnix.cli: an unsandboxed copy of these tools is installed in a
          profile that comes first on PATH (or is merged with the cli wrapper's
          profile without priority), so that copy runs instead of the cli sandbox:
            ${lib.concatStringsSep "\n  " cliShadows}
          Remove the copy and install the tool only through its cli entry
          (docs/security-tradeoffs.md 8.4).
        '';
    }

    # Wrappers made with the library (flatnix.lib.wrapPackage) run sandboxed
    # without the module; say what the module would add (docs/configuration.md,
    # "Using the library without the modules"). Those of
    # `security.flatnix.wrapPackage` cause no warning: who uses it has the
    # module and has chosen to leave it off. Not on the `apply` path: reads
    # the final list.
    (mkIf (!cfg.enable) {
      warnings =
        let
          # settings that the module refuses (a bind, a tool) throw here
          known = p: (builtins.tryEval (glue.isKnownWrapper p)).value;
          libWrappers = lib.filter (
            p: lib.isDerivation p && (p.flatnixWrapped or false) && !(p ? flatnixCli) && !(known p)
          ) config.environment.systemPackages;
        in
        lib.optional (libWrappers != [ ]) (
          ''
            security.flatnix: environment.systemPackages holds flatnix wrappers made
            with the library (${lib.concatMapStringsSep ", " lib.getName libWrappers}), but
            `security.flatnix.enable` is false. They run sandboxed, without what the
            module adds:
          ''
          + lib.optionalString (!(hmEnabled || cliEnabled)) ''
            - /etc/flatnix/host.json (the launcher computes the host closures with
              nix-store at each user's first launch instead)
          ''
          + ''
            - Spawn for flatnix apps, the `flatpak` shim and flatnix-migrate
            - the permission changes on activation
            To get these and sandbox only the apps you list, install the plain
            packages and set
              security.flatnix.enable = true;
              security.flatnix.onlyListedApps = true;
              security.flatnix.apps.<package name>.enable = true;
            Without `onlyListedApps` flatnix sandboxes your other GUI packages too.
            To keep the module off without this warning, make the wrappers with
            `config.security.flatnix.wrapPackage`.
          ''
        );
    })

    (mkIf cfg.enable {
      environment.systemPackages = cfg.extraPackagesToWrap ++ [ glue.permissionsDiffTool ];

      # docs/updates.md 2: the permissions of this generation's sandboxes,
      # compared with the running system's on activation and by
      # flatnix-permissions-diff.
      environment.etc."flatnix/permissions.json".source = permissionsManifest;
      system.build.flatnixPermissions = permissionsManifest;
      system.activationScripts.flatnixPermissions = mkIf cfg.permissionChanges.onActivation {
        # read-only: also shows the changes of `nixos-rebuild dry-activate`
        supportsDryActivation = true;
        text = ''
          if [ -e /run/current-system ]; then
            ${cfg.package}/bin/flatnix-permissions-diff --activation /run/current-system "$systemConfig" || true
          fi
        '';
      };

      assertions = [
        # Forces type checking of every `apps.*` entry (option values are
        # lazy, so an unused entry would otherwise never be checked).
        {
          assertion = builtins.deepSeq (lib.mapAttrs (_: a: a) cfg.apps) true;
          message = "unreachable";
        }
        {
          # docs/spawn.md 6.4: zypak needs Spawn; never a silent downgrade
          assertion = glue.zypakRequests == [ ] || cfg.spawn.available;
          message = ''
            security.flatnix: ${lib.concatStringsSep ", " glue.zypakRequests} = "zypak" needs
            Spawn for flatnix apps, which is ${cfg.spawn.status} (zypak starts
            Chromium's child processes through the org.freedesktop.portal.Flatpak
            Spawn portal). With `services.flatpak.enable` Spawn needs
            `security.flatnix.spawn.interceptFlatpakPortal = true` (see "Mode A
            next to a system Flatpak" in docs/spawn.md).
          '';
        }
        {
          assertion = config.security.allowUserNamespaces;
          message = ''
            security.flatnix: bubblewrap needs unprivileged user namespaces, but
            `security.allowUserNamespaces = false`. Re-enable it or disable
            `security.flatnix.enable`.
          '';
        }
        {
          assertion = !(sysctlIsZero "user.max_user_namespaces");
          message = ''
            security.flatnix: `boot.kernel.sysctl."user.max_user_namespaces"` is 0, so
            bubblewrap cannot create its user namespace.
          '';
        }
        {
          assertion = !(sysctlIsZero "kernel.unprivileged_userns_clone");
          message = ''
            security.flatnix: `boot.kernel.sysctl."kernel.unprivileged_userns_clone"`
            is 0 (hardened kernel). Unprivileged bubblewrap cannot work.
            Set it to 1.
          '';
        }
      ]
      ++ map (message: {
        assertion = false;
        inherit message;
      }) (common.toolErrors cfg.tools)
      ++ map (e: {
        assertion = false;
        message = "security.flatnix: refused bind: ${e}";
      }) glue.bindErrors
      ++ glue.updateAssertions "/etc/flatnix/permissions.json"
      # One package per app ID (docs/architecture.md 6.15): the IDs set
      # explicitly; the app index checks the resolved ones at build time.
      ++ map (c: {
        assertion = false;
        message = glue.appIdClashMessage "environment.systemPackages" c;
      }) (glue.explicitAppIdClashes config.environment.systemPackages)
      # two builds of one app, the usual case a `programs.<name>.enable`
      # next to the package in the list
      ++ map (c: {
        assertion = false;
        message = glue.sameNameClashMessage "environment.systemPackages" (glue.programsFor {
          inherit config;
        }) c;
      }) (glue.sameNameClashes config.environment.systemPackages)
      ++ appIdUserClashes;

      warnings =
        glue.updateWarnings "/etc/flatnix/permissions.json"
        ++ lib.optional (!(config.xdg.portal.enable or false)) ''
          security.flatnix: `xdg.portal.enable` is false. Sandboxed apps reach
          files, URIs, screenshots, etc. only through xdg-desktop-portal. Under
          the strict default profile they cannot open or save any file outside
          ~/.var/app/<appId>. Enable `xdg.portal` with a backend (e.g.
          `xdg.portal.extraPortals = [ pkgs.xdg-desktop-portal-gtk ];`).
        ''
        ++ lib.optional (foreignSystemPackagesDecls != [ ]) ''
          security.flatnix: `environment.systemPackages` is also re-declared in
          ${lib.concatMapStringsSep ", " toString foreignSystemPackagesDecls}.
          flatnix hooks this option with `apply`. A second `apply` makes evaluation
          fail with "is already declared". If that module wraps or replaces
          packages, check that both transformations compose as intended.
        ''
        ++ lib.optional (hmUnhooked != [ ]) ''
          security.flatnix: the Home Manager configurations of
          ${lib.concatStringsSep ", " hmUnhooked} do not load the flatnix Home Manager
          module (`security.flatnix.homeManager.enable = false`). Their
          `home.packages` are NOT sandboxed, whether they end up in
          `home-manager-path` (useUserPackages) or in ~/.nix-profile. Import
          `flatnix.homeManagerModules.default` into those configurations or set
          `homeManager.enable = true`.
        ''
        ++ lib.optional (ignoredConfig != [ ]) (glue.ignoredConfigWarning ignoredConfig)
        ++ lib.optional (rawRefs.sandboxed != [ ]) (glue.rawRefsWarning rawRefs.sandboxed)
        ++ lib.optional (rawRefs.notInstalled != [ ]) ''
          security.flatnix: these graphical apps are started by store path and are not
          installed in this configuration, so nothing sandboxes them:
            ${lib.concatStringsSep "\n  " rawRefs.notInstalled}
          They run UNSANDBOXED. Use the wrapper instead, e.g.
          "''${config.security.flatnix.wrapPackage pkgs.<x>}/bin/<x>".
        ''
        ++ lib.optional (appKeys.unmatched != [ ]) ''
          security.flatnix: these `apps.<name>` entries match no installed package
          (keys without a dot are compared with `lib.getName` of each package):
            ${lib.concatMapStringsSep "\n  " (
              u:
              "apps.\"${u.key}\""
              +
                lib.optionalString (u.hints != [ ])
                  " (did you mean ${lib.concatMapStringsSep ", " (h: "\"${h}\"") u.hints}?)"
            ) appKeys.unmatched}
          ${glue.unmatchedAppsAdvice "system.build.flatnixReport"}''
        ++ lib.optional (appKeys.launcherApps != [ ]) (glue.launcherAppsWarning appKeys.launcherApps)
        ++ lib.optional (unlistedAppIds != [ ]) (glue.unlistedAppIdsWarning unlistedAppIds)
        ++ lib.optional (listedUnwrapped.skipped != [ ]) (
          glue.listedUnwrappedWarning listedUnwrapped.skipped
        )
        ++ lib.optional (plainServices != [ ]) ''
          security.flatnix: `services.dbus.packages` has a plain copy of these listed
          apps:
            ${lib.concatStringsSep "\n  " plainServices}
          If the app is also in `environment.systemPackages`, the bus prefers the
          sandboxed copy. Otherwise its service can start UNSANDBOXED. Set
          `security.flatnix.wrapServicePackages = true`.
        ''
        ++ lib.optional (plainUnits != [ ]) ''
          security.flatnix: `systemd.packages` has a plain copy of these listed apps,
          whose user units run UNSANDBOXED:
            ${lib.concatStringsSep "\n  " plainUnits}
          Set `security.flatnix.wrapSystemdPackages = true`.
        ''
        ++ lib.optional (plainCopies != [ ]) (glue.plainCopiesWarning plainCopies)
        ++ lib.optional (unmatchedExcludes != [ ]) ''
          security.flatnix: these `exclude` entries match no installed package
          (they are compared with `lib.getName` of each package):
            ${lib.concatMapStringsSep "\n  " (
              u:
              "\"${u.key}\""
              +
                lib.optionalString (u.hints != [ ])
                  " (did you mean ${lib.concatMapStringsSep ", " (h: "\"${h}\"") u.hints}?)"
              + lib.optionalString (
                u.hints == [ ] && lib.hasInfix "." u.key
              ) " (an app ID? `exclude` takes package names)"
            ) unmatchedExcludes}
          ${glue.unmatchedExcludesAdvice "system.build.flatnixReport"}''
        ++ lib.optional (excludedApps != [ ]) ''
          security.flatnix: these installed packages are left UNSANDBOXED by the
          built-in exclude list (editors/IDEs, FHS game launchers, system
          administration tools):
            ${lib.concatStringsSep ", " excludedApps}
          Flathub ships most such apps sandboxed. Editors and launchers can be
          sandboxed by adding them to `security.flatnix.extraPackagesToWrap`
          (administration tools usually need the system bus or devices and do
          not work sandboxed). Add them to
          `security.flatnix.exclude` to acknowledge and silence this warning.
        ''
        ++ lib.optional (selfOptOuts != [ ]) ''
          security.flatnix: these installed packages (system, user, D-Bus service
          or unit packages) opt themselves out of sandboxing
          (`passthru.flatnixSkip`) and run UNSANDBOXED:
            ${lib.concatStringsSep ", " selfOptOuts}
          The package decides this, not your configuration. Add them to
          `security.flatnix.exclude` to acknowledge and silence this warning, or
          to `security.flatnix.extraPackagesToWrap` to sandbox them.
        ''
        ++ lib.optional (claimedWrappers != [ ]) ''
          security.flatnix: these installed packages (system, user, D-Bus service
          or unit packages) say they are flatnix wrappers (`flatnixWrapped`) that
          this configuration did not make:
            ${lib.concatStringsSep ", " claimedWrappers}
          The build passes such a package through unchanged when its files have the
          shape of a wrapper. Its own files, not your configuration, then decide its
          sandbox, and the report marks it CHECK. Add them to
          `security.flatnix.exclude` to acknowledge and silence this warning, or to
          `security.flatnix.extraPackagesToWrap` to wrap them with your settings.
        ''
        ++ lib.optional (fhsDisabledApps != [ ]) (
          glue.fhsDisabledWarning "`environment.systemPackages` and `users.users.*.packages`" fhsDisabledApps
        )
        ++ lib.optional (broadGrantApps != [ ]) ''
          security.flatnix (informational): these sandboxed apps keep a
          home/host filesystem grant of their Flathub entry:
            ${lib.concatStringsSep "\n  " broadGrantApps}
          They are kept (Flatpak grants the same). Narrow one by revoking each
          grant listed and adding back what the app needs, e.g. for `home`
          `apps.<name>.permissions = [ "--nofilesystem=home" "--filesystem=xdg-documents" ];`
          (revoking `host` leaves a `home` grant in place), or accept it with
          `apps.<name>.acknowledgedBroadGrants = [ "home" ];`.
          Only app IDs known at evaluation time are listed. The `broadGrants`
          section of `system.build.flatnixReport` lists every app, and
          `security.flatnix.broadGrantsCheck = "error"` checks every app at
          build time. Set `security.flatnix.warnBroadGrants = false` to silence
          this.
        ''
        ++ lib.optional (fhs32Apps != [ ] && !(config.hardware.graphics.enable32Bit or false)) ''
          security.flatnix: these sandboxed FHS environments have 32-bit
          libraries, but `hardware.graphics.enable32Bit` is false, so their
          32-bit programs get no GPU driver (/run/opengl-driver-32):
            ${lib.concatStringsSep ", " fhs32Apps}
        ''
        ++ lib.optional (fhsSpawnNoneApps != [ ]) (glue.fhsSpawnNoneWarning fhsSpawnNoneApps)
        ++ lib.optional (cfg.defaultPolicy == "unsandboxed") ''
          security.flatnix: `defaultPolicy = "unsandboxed"`: graphical apps without
          a Flathub entry or an `apps.*` override run without any sandbox. See
          `system.build.flatnixReport` for which ones.
        ''
        ++ lib.optional (cfg.desktopComponents == "report-only") ''
          security.flatnix: `desktopComponents = "report-only"` is deprecated: it is
          now called "sandboxed", the default. Remove the setting or write
          `desktopComponents = "sandboxed"`. The old name works until a later
          release.
        ''
        ++ lib.optional (cfg.desktopComponents == "unsandboxed") ''
          security.flatnix: `desktopComponents = "unsandboxed"`: every package
          that carries desktop-component signals (which it declares itself)
          runs without any sandbox. To exempt only the components you trust,
          remove the setting and list them in `security.flatnix.exclude`. See
          `system.build.flatnixReport` for which ones.
        ''
        ++ spawnWiring.defaultAccessWarnings "system.build.flatnixReport";
    })

    # Spawn (docs/spawn.md 2.2). Default (mode A): flatnix runs its own
    # flatpak-portal for flatnix apps and leaves the system's Flatpak alone.
    # Opt-in (mode B, `interceptFlatpakPortal`): the system's Flatpak runs
    # flatpak-portal; only its FLATPAK is changed (drop-in). With
    # services.flatpak.enable and neither interceptFlatpakPortal nor an
    # explicit spawn.enable: nothing is wired and a warning explains it
    # (2.4). `spawn.available`/`spawn.status` say which of these applies.
    {
      security.flatnix.spawn = {
        available = spawnWired;
        yielded = cfg.enable && spawnYields;
        status =
          if !cfg.enable then
            "off (security.flatnix.enable = false)"
          else if !cfg.spawn.enable then
            "off (security.flatnix.spawn.enable = false)"
          else if spawnYields then
            "off (Flatpak enabled, see warning)"
          else if intercept then
            "on (the system Flatpak's flatpak-portal.service runs flatnix-spawn: interceptFlatpakPortal)"
          else if interceptAsked then
            "on (${spawnWiring.unitName}.service, interceptFlatpakPortal ignored: no services.flatpak.enable)"
          else
            "on (${spawnWiring.unitName}.service)";
      };
    }
    # docs/security-tradeoffs.md 1.2: only a provable misconfiguration
    # warns. A configured kernel older than 6.12 gets a report CHECK
    # instead (reportHost above): a warning there could only be silenced
    # with landlock = "off", which would outlive a later kernel upgrade.
    (mkIf landlockNotInLsm {
      warnings = [
        ''
          security.flatnix: the configured kernel ${kernelVersion} has Landlock IPC
          scoping (Linux 6.12+), but the last `lsm=` in `boot.kernelParams`
          (${lastLsm}) leaves out `landlock`, and the kernel uses only the last
          one. It boots without Landlock: sandboxes with landlock = "auto" lose
          the abstract-socket and signal scopes, so apps with the network reach
          the host's abstract unix sockets (X server, other sandboxes, legacy
          D-Bus or IBus). Sandboxes with landlock = "require", and apps with
          x11 = "deny" and the network, refuse to start. Add "landlock" to
          `security.lsm`, or to your own lsm= when it comes last
          (docs/security-tradeoffs.md 1.2).
        ''
      ];
    })

    (mkIf (cfg.enable && spawnYields) {
      warnings = [
        (spawnWiring.offWarning {
          why = "services.flatpak.enable is on.";
          affects =
            spawnWiring.offAffectsEvaluated
            ++ spawnWiring.offAffectsChromiumEvaluated (lib.mapAttrs (_: v: v == null) cfg.chromiumSandbox);
          enable = ''
              security.flatnix.spawn.interceptFlatpakPortal = true;
            The system's flatpak-portal then starts flatnix-spawn, which serves
            flatnix apps and passes the Spawn calls of real Flatpak apps on to
            flatpak unchanged.'';
        })
      ];
    })
    (mkIf (cfg.enable && cfg.spawn.enable) {
      warnings =
        lib.optional (interceptAsked && !flatpakEnabled) ''
          security.flatnix.spawn.interceptFlatpakPortal = true is ignored:
          services.flatpak.enable is off, so there is no system flatpak-portal
          to intercept. flatnix runs its own portal (flatnix-flatpak-portal)
          for flatnix apps instead. Remove the setting to silence this warning.
        ''
        ++ lib.optional realFlatpakIgnored ''
          security.flatnix.spawn.realFlatpak is ignored: it is used only with
          spawn.interceptFlatpakPortal = true next to services.flatpak.enable.
          ${
            if spawnYields then
              "Spawn for flatnix apps is off (see the other warning)."
            else
              "flatnix's own portal serves flatnix apps only and refuses every other caller."
          }
          Remove the setting to silence this warning.
        '';
    })
    (mkIf spawnWired (mkMerge [
      {
        assertions = [
          {
            assertion = spawnWiring.portalVersionSafe (lib.getVersion spawnPortalPackage);
            message = spawnWiring.portalVersionMessage (lib.getVersion spawnPortalPackage);
          }
          {
            assertion = intercept || !flatpakEnabled;
            message = spawnWiring.conflictMessage;
          }
        ];
      }
      (mkIf intercept {
        systemd.user.services.flatpak-portal.environment.FLATPAK = spawnWiring.flatpakProgram;
      })
      (mkIf (!intercept && !flatpakEnabled) {
        services.dbus.packages = [ spawnWiring.dbusService ];
        # A Flatpak portal from a package (no services.flatpak.enable) fails
        # the build: system/user packages and every D-Bus service package.
        system.checks = [
          (spawnWiring.portalConflictCheck (
            config.services.dbus.packages ++ lib.concatMap (u: u.packages) (lib.attrValues config.users.users)
          ))
        ];
        systemd.user.services.${spawnWiring.unitName} = {
          description = "flatpak portal (Spawn for flatnix apps)";
          partOf = [ "graphical-session.target" ];
          environment.FLATPAK = spawnWiring.flatpakProgram;
          serviceConfig = {
            Type = "dbus";
            BusName = "org.freedesktop.portal.Flatpak";
            ExecStart = spawnWiring.execStart;
          };
        };
      })
    ]))

    # apps.<name>.audio = "playback-only" (docs/configuration.md, "Audio:
    # playback only"; modules/audio-playback.nix)
    (mkIf playbackServerOn {
      assertions = [
        {
          assertion = config.services.pipewire.enable && config.services.pipewire.wireplumber.enable;
          message = ''
            security.flatnix.audio.playbackOnlyServer needs PipeWire with WirePlumber
            (services.pipewire.enable and services.pipewire.wireplumber.enable)${
              lib.optionalString (playbackOnlyApps != [ ]) ''
                ;
                apps with audio = "playback-only": ${lib.concatStringsSep ", " playbackOnlyApps}''
            }.
          '';
        }
      ];
      services.pipewire.wireplumber.extraConfig.${audioPlayback.wireplumberFragment} =
        audioPlayback.wireplumberConfig;
      systemd.user.sockets.${audioPlayback.unitName} = {
        description = "PipeWire PulseAudio, playback only (flatnix)";
        wantedBy = [ "sockets.target" ];
        unitConfig.ConditionUser = "!root";
        socketConfig = {
          Priority = 6;
          ListenStream = "%t/${audioPlayback.runtimeSubdir}/native";
          SocketMode = "0600";
          DirectoryMode = "0700";
        };
      };
      systemd.user.services.${audioPlayback.unitName} = {
        description = "PipeWire PulseAudio, playback only (flatnix)";
        requires = [ "${audioPlayback.unitName}.socket" ];
        wants = [
          "pipewire.service"
          "wireplumber.service"
        ];
        after = [
          "pipewire.service"
          "wireplumber.service"
        ];
        bindsTo = [ "pipewire.service" ];
        unitConfig.ConditionUser = "!root";
        environment = {
          PULSE_RUNTIME_PATH = "%t/${audioPlayback.runtimeSubdir}";
          # the session's PipeWire socket (modules/audio-playback.nix)
          PIPEWIRE_REMOTE = "pipewire-0";
        };
        serviceConfig = {
          ExecStart = audioPlayback.execStart config.services.pipewire.package;
          Type = "simple";
          Restart = "on-failure";
          Slice = "session.slice";
          LockPersonality = true;
          MemoryDenyWriteExecute = true;
          NoNewPrivileges = true;
          PrivateTmp = true;
          ProtectHome = "read-only";
          ProtectSystem = "strict";
          ReadWritePaths = [ "%t" ];
          RestrictAddressFamilies = [ "AF_UNIX" ];
          RestrictNamespaces = true;
          SystemCallArchitectures = "native";
          SystemCallFilter = "@system-service";
        };
      };
    })

    # The `flatpak` shim (docs/architecture.md 6.15): ahead of the system's
    # flatpak in the system profile (meta.priority), and its own profile
    # ahead of all others, so the session, the systemd user manager
    # (systemd-xdg-autostart-generator) and xdg-desktop-portal resolve
    # `flatpak` to it.
    {
      security.flatnix.flatpakShim.active = shimOn;
    }
    (mkIf shimOn {
      environment = {
        systemPackages = [ shimPackage ];
        # also ahead of every profile in PATH (the login shell's, and the
        # systemd user manager's through /etc/pam/environment and
        # environment.d): a `flatpak` in a user's profile
        # (users.users.*.packages, Home Manager, `nix profile install`)
        # would otherwise come first, and the portal-written lines would
        # reach it unbound
        # (/etc/flatnix/apps.json, the shim's index, is the app index above)
        profiles = lib.mkBefore [ "${shimPackage}" ];
      };
    })
    (mkIf (cfg.enable && flatpakEnabled && shimAsked == null) {
      warnings = [
        (shimWiring.offWarningWith {
          why = "services.flatpak.enable is on.";
          inherit dlApps;
        })
      ];
    })
    # an explicit `false` silences the warning above, but not for apps whose
    # launchers need the shim (with or without Flatpak)
    (mkIf (cfg.enable && shimAsked == false && dlApps != [ ]) {
      warnings = [
        (shimWiring.dynamicLauncherWarning {
          inherit dlApps;
          why = "security.flatnix.flatpakShim.enable = false";
          fix = "security.flatnix.flatpakShim.enable = true;";
        })
      ];
    })

    # Home Manager's NixOS module present: inject the HM module. It reads its
    # defaults from `osConfig.security.flatnix`. Injected whatever
    # `enable` says, so a user can enable it per-user inside HM.
    (lib.optionalAttrs hasHM {
      home-manager.sharedModules = mkIf cfg.homeManager.enable [ ./home-manager.nix ];
    })
  ];

  meta.maintainers = [ ];
}
