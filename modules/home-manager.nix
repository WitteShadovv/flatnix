# SPDX-License-Identifier: GPL-3.0-or-later
#
# flatnix Home Manager module (docs/architecture.md 4.5, docs/interfaces.md 5).
#
# Standalone:   imports = [ flatnix.homeManagerModules.default ];
#               security.flatnix.enable = true;
# Inside NixOS: injected through `home-manager.sharedModules` by the NixOS
#               module (security.flatnix.homeManager.enable); every option
#               defaults to the NixOS value.
#
# Hook: `home.packages` re-declared with ONLY `apply` (HM's
# modules/home-environment.nix declares it without one). It is hooked
# whatever `home-manager.useUserPackages` says, because with useUserPackages
# the NixOS side only sees the aggregate `home-manager-path`, which the NixOS
# hook does not wrap.
{
  config,
  options,
  lib,
  pkgs,
  ...
}@args:
let
  inherit (lib) mkOption;

  # `osConfig` is a specialArg of HM's NixOS/nix-darwin module only. Module
  # argument defaults are not honoured by lib.modules, so read it from the
  # raw argument set instead of declaring `osConfig ? null`.
  osConfig = args.osConfig or null;
  osCfg = if osConfig == null then null else osConfig.security.flatnix or null;
  insideNixOS = osCfg != null;
  playbackOnlyApps = lib.attrNames (
    lib.filterAttrs (_: a: (a.audio or null) == "playback-only") config.security.flatnix.apps
  );

  cfg = config.security.flatnix;

  # Standalone interception needs the host's flatpak to pass the calls of
  # real Flatpak apps to. Without spawn.realFlatpak the setting is ignored
  # with a warning and the default applies (the activation check below);
  # spawn.realFlatpak without interception is ignored with a warning too.
  intercept = cfg.spawn.interceptFlatpakPortal && cfg.spawn.realFlatpak != null;
  spawnWiring = import ./spawn.nix {
    inherit lib pkgs cfg;
    realFlatpak = if intercept then cfg.spawn.realFlatpak else null;
  };
  # Whether `spawn.enable` was set by the user (any definition above the
  # option default, mkDefault included). Without it a host Flatpak's portal
  # turns Spawn off with a warning (docs/spawn.md 2.4), with it activation
  # fails.
  spawnExplicit =
    options.security.flatnix.spawn.enable.highestPrio < (lib.mkOptionDefault null).priority;
  # flatnix's D-Bus service file, as linked by xdg.dataFile below.
  spawnServiceFile = "${
    config.xdg.dataHome or "${config.home.homeDirectory}/.local/share"
  }/dbus-1/services/org.freedesktop.portal.Flatpak.service";

  common = import ./common-options.nix {
    inherit lib pkgs osCfg;
    variant = "home-manager";
  };

  # Collections: NixOS values first, the HM ones on top.
  apps = (if insideNixOS then osCfg.apps else { }) // cfg.apps;
  exclude = (if insideNixOS then osCfg.exclude else [ ]) ++ cfg.exclude;
  extraPackagesToWrap =
    (if insideNixOS then osCfg.extraPackagesToWrap else [ ]) ++ cfg.extraPackagesToWrap;
  userLaunchers = (if insideNixOS then osCfg.userLaunchers else [ ]) ++ cfg.userLaunchers;
  # Home Manager builds each entry with makeDesktopItem { name = <key>; }:
  # a local-only derivation named "<key>.desktop" (architecture.md 5.1.2).
  # A package can take that name, so the entry must also say what the
  # configuration wrote: its commands (`settings` override the options, as
  # in makeDesktopItem's extraConfig), Name, Icon and Path.
  desktopEntries =
    let
      str = v: if v == null then null else builtins.unsafeDiscardStringContext "${v}";
    in
    lib.mapAttrs' (
      key: e:
      let
        s = e.settings or { };
      in
      lib.nameValuePair "${key}.desktop" {
        exec = str (s.Exec or e.exec or null);
        name = str (s.Name or e.name or null);
        icon = str (s.Icon or e.icon or null);
        path = str (s.Path or null);
        actions = lib.mapAttrs (_: a: str (a.exec or null)) (e.actions or { });
      }
    ) (config.xdg.desktopEntries or { });

  nixPackage = if (config.nix.package or null) != null then config.nix.package else pkgs.nix;

  glue = import ./wrap.nix {
    inherit
      lib
      pkgs
      cfg
      apps
      exclude
      extraPackagesToWrap
      userLaunchers
      desktopEntries
      ;
    hostClosures =
      if insideNixOS then
        {
          index = [ "/etc/flatnix/host.json" ];
          fallback = cfg.hostClosureFallback;
        }
      else
        {
          index = [ ];
          fallback = cfg.hostClosureFallback;
        };
    # Inside NixOS: the system's tools, as the NixOS module. Standalone HM:
    # there is no /run/current-system/sw to rely on, so store paths. These
    # are defaults only; `security.flatnix.tools.*` set by the user win.
    # gpgconf: HM's gnupg when programs.gpg is enabled, else the lib default
    # (pkgs.gnupg). Never a path in a user-writable profile (~/.nix-profile):
    # the launcher runs it on the host, and an app with home access could
    # redirect that symlink.
    tools =
      if insideNixOS then
        common.nixosTools
      else
        {
          nixStore = "${nixPackage}/bin/nix-store";
        }
        // lib.optionalAttrs (config.programs.gpg.enable or false) {
          gpgconf = "${config.programs.gpg.package}/bin/gpgconf";
        };
    cliWrappers = lib.attrValues cliGlue.wrapped;
    # Inside NixOS, the NixOS module's wrappers
    # (`osConfig.security.flatnix.wrapPackage pkgs.x` in home.packages) are
    # the system configuration's, not foreign ones.
    knownWrapFns = lib.optional (insideNixOS && osCfg ? wrapPackage) osCfg.wrapPackage;
    # home.packages never holds a Home Manager environment
    homeManagerPaths = [ ];
    # the packages `applyPackages` appends (the `flatpak` shim,
    # flatnix-migrate, the `flatnix` command): the last ones of the list
    ownPackages =
      let
        ps = config.home.packages;
      in
      lib.drop (builtins.length ps - builtins.length (ownFor [ ])) ps;
  };

  # Diagnostics (warnings only, see wrap.nix). Only this module's own `apps`
  # keys are checked; the NixOS module checks its keys against every user.
  candidates = glue.unwrapped config.home.packages;
  appKeys = glue.unmatchedAppKeys {
    keys = builtins.attrNames cfg.apps;
    candidates = candidates ++ glue.variantOrigins false config.home.packages;
    sources = rawSources;
  };
  unlistedAppIds = glue.unlistedAppIds (builtins.attrNames cfg.apps) config.home.packages;
  unmatchedExcludes = glue.unmatchedExcludes cfg.exclude candidates rawSources;
  excludedApps = glue.builtinExcludedApps candidates;
  selfOptOuts = glue.selfOptOuts candidates;
  claimedWrappers = glue.claimedWrappers candidates;
  fhsDisabledApps = glue.fhsDisabledApps config.home.packages;
  fhsSpawnNoneApps = glue.fhsSpawnNoneApps config.home.packages;
  broadGrantApps = lib.optionals cfg.warnBroadGrants (glue.broadGrants config.home.packages);

  # Programs started by store path (warnings only, see wrap.nix
  # rawReferences): user units, every home.file entry (xdg.configFile and
  # xdg.dataFile end up there) and the session variables. Unit ExecStart
  # and autostart entries count with any reference to a package, the other
  # sources only with a reference to its programs.
  rawSources =
    let
      exec = value: { inherit value; };
      unit =
        n: u:
        let
          l = "systemd.user.services.${n}.Service";
          sv = u.Service or { };
        in
        lib.mapAttrs' (
          k: v:
          lib.nameValuePair "${l}.${k}" {
            value = v;
            any = k == "ExecStart";
          }
        ) (lib.filterAttrs (k: _: lib.hasPrefix "Exec" k) sv)
        // lib.optionalAttrs (sv ? Environment) { "${l}.Environment" = exec sv.Environment; };
      homeFile =
        n: f:
        lib.nameValuePair "home.file.\"${n}\"" {
          value = glue.fileValues f;
          # xdg.autostart.entries: the target is the directory itself
          any = lib.hasInfix "autostart/" ((f.target or "") + "/");
        };
    in
    lib.concatMapAttrs unit (config.systemd.user.services or { })
    // lib.mapAttrs' homeFile (lib.filterAttrs (_: f: f.enable or true) (config.home.file or { }))
    // lib.mapAttrs' (k: v: lib.nameValuePair "home.sessionVariables.${k}" (exec v)) (
      config.home.sessionVariables or { }
    )
    // glue.launcherSources config.home.packages;
  # Inside NixOS the system packages and this user's users.users.<n>.packages
  # count as installed too.
  osPackages =
    (osConfig.environment.systemPackages or [ ])
    ++ lib.concatMap (u: lib.optionals ((u.name or null) == config.home.username) (u.packages or [ ])) (
      lib.attrValues (osConfig.users.users or { })
    );
  rawRefs = glue.rawReferences (
    config.home.packages ++ lib.optionals insideNixOS osPackages
  ) rawSources;
  # `onlyListedApps`: the apps listed here that NixOS installs too, as plain
  # packages because its configuration does not list them. (One that it lists
  # and leaves out has a warning there.)
  plainCopies = lib.optionals (insideNixOS && cfg.onlyListedApps) (
    lib.unique (
      lib.filter (
        n:
        glue.listed n
        && !(glue.excludedName n)
        && !((osCfg.enable or false) && osCfg.apps.${n}.enable or false)
      ) (map lib.getName (lib.filter (p: lib.isDerivation p && !(p.flatnixWrapped or false)) osPackages))
    )
  );

  # Files written by home.file (xdg.configFile, xdg.dataFile and most
  # `programs.*` end up there) into a sandboxed app's configuration
  # directories, which the app does not read (wrap.nix ignoredConfigFiles,
  # docs/security-tradeoffs.md 4.20). Targets are relative to the home.
  relHome =
    dir: fallback:
    let
      h = "${toString (config.home.homeDirectory or "")}/";
      d = toString dir;
    in
    if h != "/" && lib.hasPrefix h d then lib.removePrefix h d else fallback;
  ignoredConfig = lib.optionals cfg.warnIgnoredConfig (
    glue.ignoredConfigFiles {
      packages = config.home.packages;
      homeFiles = lib.mapAttrsToList (_: f: f.target) (
        lib.filterAttrs (_: f: f.enable or true) (config.home.file or { })
      );
      configDir = relHome (config.xdg.configHome or ".config") ".config";
      dataDir = relHome (config.xdg.dataHome or ".local/share") ".local/share";
    }
  );

  # Inside NixOS an `apps.<key>` entry of Home Manager replaces the NixOS
  # entry of the same key as a whole (`//` above). What the NixOS entry set
  # and the Home Manager entry drops, for each such key: list items and
  # attribute values of the NixOS entry that the Home Manager entry lacks,
  # and other values that differ from the default when the Home Manager
  # entry neither repeats nor sets them (docs/security-tradeoffs.md 4.21).
  appDefaults =
    options.security.flatnix.apps.type.nestedTypes.elemType.merge
      [ "security" "flatnix" "apps" "<default>" ]
      [
        {
          file = "<default>";
          value = { };
        }
      ];
  # The fields of `apps.<key>` that a Home Manager definition sets. Inside
  # mkIf (a true condition), mkMerge, mkOverride (mkForce, mkDefault) and
  # mkOrder; a field whose value is a false mkIf is not set. (An attribute
  # set is the entry's config: the submodule takes no `config` or
  # `imports` there.) Any other form (a function, an unknown `_type`)
  # counts as setting every field: the check cannot see what it sets.
  allFields = builtins.attrNames appDefaults;
  isSet =
    v:
    if !(builtins.isAttrs v && v ? _type) then
      true
    else if v._type == "if" then
      v.condition && isSet v.content
    else if v._type == "merge" then
      lib.any isSet v.contents
    else if v._type == "override" || v._type == "order" then
      isSet v.content
    else
      true;
  fieldsOf =
    e:
    if !(builtins.isAttrs e) then
      allFields
    else if e ? _type then
      if e._type == "if" then
        lib.optionals e.condition (fieldsOf e.content)
      else if e._type == "merge" then
        lib.concatMap fieldsOf e.contents
      else if e._type == "override" || e._type == "order" then
        fieldsOf e.content
      else
        allFields
    else
      builtins.attrNames (lib.filterAttrs (_: isSet) e);
  hmSetFields =
    key:
    lib.concatMap (
      d: lib.optionals (d ? ${key}) (fieldsOf d.${key})
    ) options.security.flatnix.apps.definitions;
  droppedOf =
    key:
    let
      o = osCfg.apps.${key};
      h = cfg.apps.${key};
      explicit = hmSetFields key;
      show = builtins.toJSON;
      field =
        f:
        let
          ov = o.${f};
          hv = h.${f};
          dv = appDefaults.${f};
        in
        if builtins.isList ov then
          map (x: "${f} ${show x}") (lib.filter (x: !(builtins.elem x hv)) ov)
        else if builtins.isAttrs ov then
          lib.mapAttrsToList (k: v: "${f}.${k} = ${show v}") (
            lib.filterAttrs (k: v: v != (dv.${k} or null) && (hv.${k} or null) != v) ov
          )
        else
          lib.optional (ov != dv && hv != ov && !(builtins.elem f explicit)) "${f} = ${show ov}";
    in
    lib.concatMap field (builtins.attrNames appDefaults);
  shadowedApps = lib.optionals insideNixOS (
    lib.concatLists (
      lib.mapAttrsToList (
        key: _:
        let
          d = droppedOf key;
        in
        lib.optional (osCfg.apps ? ${key} && d != [ ]) "apps.\"${key}\": ${lib.concatStringsSep "; " d}"
      ) cfg.apps
    )
  );

  # security.flatnix.cli.* (docs/cli-sandbox.md): this configuration's own
  # entries (NixOS installs its entries system-wide).
  cliGlue = import ./cli.nix {
    inherit
      lib
      glue
      nixPackage
      ;
    inherit (cfg) cli;
    defaultShell = cfg.cliShell.default;
  };

  # docs/updates.md 1, 2: the database age and baseline checks. Inside NixOS
  # with flatnix enabled the NixOS module makes them, unless this user has
  # its own database or baseline.
  ownUpdateChecks =
    !insideNixOS
    || !(osCfg.enable or false)
    || cfg.database != osCfg.database
    || cfg.databaseMaxAgeDays != osCfg.databaseMaxAgeDays
    || cfg.permissionChanges != osCfg.permissionChanges;
  hmManifestPath = "<generation>/flatnix-permissions.json (home-manager generations)";

  portalEnabled =
    (config.xdg.portal.enable or false) || (insideNixOS && (osConfig.xdg.portal.enable or false));

  # The app index of the standalone packages (modules/app-index.nix): the
  # `flatpak` shim and flatnix-migrate read it first, then the system index
  # of a NixOS host with flatnix. Built from the (wrapped) packages before
  # them, so nothing refers to itself.
  appIndex = import ./app-index.nix { inherit lib pkgs; };
  indexOf =
    wrapped:
    appIndex.index {
      apps = wrapped;
      label = "home.packages";
    };
  indexesFor = wrapped: [
    "${indexOf wrapped}"
    "/etc/flatnix/apps.json"
  ];
  # The lists of the apps that a launcher fetches at their first start, read
  # by the same programs in the same order.
  deferredFor = wrapped: [
    "${appIndex.deferred { apps = glue.deferredApps [ glue.wrap ] wrapped; }}"
    "/etc/flatnix/deferred-apps.json"
  ];
  # the index of this configuration's wrapped packages (those before
  # flatnix's own, as `applyPackages` passes them to indexesFor)
  ownIndex =
    let
      ps = config.home.packages;
    in
    indexOf (lib.take (builtins.length ps - builtins.length (ownFor [ ])) ps);

  # The `flatpak` shim (docs/architecture.md 6.15). Inside NixOS the NixOS
  # module installs it for every user and indexes home.packages. Standalone
  # it is added to home.packages by the `apply` below. With `null` it yields
  # to a host flatpak found at run time (next to Flatpak the shim is
  # opt-in), and activation warns when there is one. When it serves flatnix
  # apps, activation warns if the systemd user manager's PATH does not find
  # it first.
  shimAsked = cfg.flatpakShim.enable;
  shimOn = cfg.enable && !insideNixOS && shimAsked != false;
  shimWiring = import ./flatpak-shim.nix { inherit lib pkgs cfg; };
  # the apps this module wraps that opt into DynamicLauncher: their
  # launchers need the shim (docs/security-tradeoffs.md 3.1, 3.5). The
  # NixOS module warns about its own apps when it has flatnix on; with it
  # off, the apps inherited from it are named here.
  dlApps = shimWiring.dynamicLauncherApps (
    if insideNixOS && (osCfg.enable or false) then cfg.apps else apps
  );
  shimFor =
    wrapped:
    shimWiring.package {
      realFlatpak = null;
      indexes = indexesFor wrapped;
      deferred = deferredFor wrapped;
      inherit (glue) nixInstantiate;
      hostFlatpak = if shimAsked == true then "dispatch" else "yield";
    };

  # flatnix-migrate (docs/configuration.md, "Moving existing app data") and the
  # `flatnix` command. Inside NixOS the NixOS module installs them, and its
  # /etc/flatnix/apps.json indexes home.packages. Standalone they are added
  # by the `apply` below; the command shows this configuration's report
  # (linked into the data directory below), then a NixOS host's.
  migrateFor =
    wrapped:
    appIndex.migrate {
      indexes = indexesFor wrapped;
      deferred = deferredFor wrapped;
      inherit (glue) nixInstantiate;
    };
  reportDir = "${config.xdg.dataHome or "${config.home.homeDirectory}/.local/share"}/flatnix";
  commandFor =
    wrapped:
    appIndex.command {
      launcher = cfg.package;
      indexes = indexesFor wrapped;
      deferred = deferredFor wrapped;
      inherit (glue) nixInstantiate;
      reportDirs = [
        reportDir
        "/etc/flatnix"
      ];
      vulnix = if cfg.cves.enable then cfg.cves.package else null;
      # the file's own store path, not the link in the (user-writable)
      # data directory
      imperativeRun = if imperativeRunOn then "${glue.imperativeRunFile}" else null;
    };
  # `flatnix run` (security.flatnix.imperativeRun.enable), standalone only:
  # inside NixOS the system's command and settings serve it
  imperativeRunOn = cfg.enable && !insideNixOS && cfg.imperativeRun.enable;
  # flatnix's own packages for a list of wrapped packages
  ownFor =
    wrapped:
    lib.optional shimOn (shimFor wrapped)
    ++ lib.optionals (cfg.enable && !insideNixOS) [
      (migrateFor wrapped)
      (commandFor wrapped)
    ];
  applyPackages =
    ps:
    let
      wrapped = glue.apply ps;
    in
    wrapped ++ ownFor wrapped;
in
{
  _class = "homeManager";

  # Renamed, deprecated and removed options (CONTRIBUTING.md, "Deprecating
  # options"; the list is modules/deprecated-options.json).
  imports = import ./deprecated-options.nix {
    inherit lib;
    variant = "home-manager";
  };

  options = {
    security.flatnix = common.options // {
      wrapPackage = common.wrapPackageOption glue.wrap;
    };

    # Hook: only `apply` (wrapping, plus the standalone `flatpak` shim and
    # flatnix-migrate).
    home.packages = mkOption { apply = applyPackages; };

    home.flatnixReport = common.hmReportOption (
      glue.reportWith config.home.packages cliGlue.reportSections
    );
  };

  config = lib.mkMerge [
    {
      home.packages = cliGlue.packages;
      inherit (cliGlue) assertions warnings;
    }
    # Spawn availability (read-only options). Inside NixOS the NixOS module
    # wires Spawn; standalone it is the configuration, and activation may
    # still turn it off (hostPortalCheck below).
    {
      security.flatnix.spawn =
        if insideNixOS then
          {
            available = osCfg.spawn.available or false;
            yielded = (osCfg.enable or false) && (osCfg.spawn.yielded or false);
            status =
              if !(osCfg.enable or false) then
                "off (the NixOS module wires Spawn, and security.flatnix.enable is off in NixOS)"
              else
                osCfg.spawn.status or "off (NixOS module without Spawn)";
          }
        else
          {
            available = cfg.enable && cfg.spawn.enable;
            # only the NixOS module gives way to a system Flatpak at
            # evaluation time; activation's own check warns by itself
            yielded = false;
            status =
              if !cfg.enable then
                "off (security.flatnix.enable = false)"
              else if !cfg.spawn.enable then
                "off (security.flatnix.spawn.enable = false)"
              else if intercept then
                "on (${spawnWiring.unitName}.service, also for real Flatpak apps: interceptFlatpakPortal)"
              else
                "on (${spawnWiring.unitName}.service, off if activation finds a host Flatpak portal, see its warning)";
          };
    }
    {
      security.flatnix.flatpakShim.active =
        if insideNixOS then osCfg.flatpakShim.active or false else shimOn;
    }
    (lib.mkIf shimOn {
      home.activation.flatnixFlatpakShim = {
        after = [ "installPackages" ];
        before = [ ];
        data = shimWiring.hmActivationCheck {
          yieldWarning =
            if shimAsked == null then
              shimWiring.offWarningWith {
                why = ''
                  a host flatpak is installed
                    (@FOUND@).'';
                inherit dlApps;
              }
            else
              null;
        };
      };
    })
    # Inside NixOS the NixOS shim serves this module's apps too, if it is
    # on. Standalone with `false` it is not installed. (Standalone with
    # `null` it yields only to a host flatpak found at activation, so the
    # activation warning above names these apps.)
    (lib.mkIf
      (
        cfg.enable
        && dlApps != [ ]
        && (if insideNixOS then !(osCfg.flatpakShim.active or false) else shimAsked == false)
      )
      {
        warnings = [
          (shimWiring.dynamicLauncherWarning (
            {
              inherit dlApps;
            }
            // (
              if insideNixOS then
                {
                  why = "the NixOS configuration does not install it";
                  fix = ''
                    security.flatnix.flatpakShim.enable = true;
                    in the NixOS configuration (with security.flatnix.enable = true there)'';
                }
              else
                {
                  why = "security.flatnix.flatpakShim.enable = false";
                  fix = "security.flatnix.flatpakShim.enable = true;";
                }
            )
          ))
        ];
      }
    )
    (lib.mkIf cfg.enable (
      lib.mkMerge [
        {
          # The report `flatnix report` prints (standalone; inside NixOS the
          # system's /etc/flatnix/report.txt has this configuration's section).
          xdg.dataFile = lib.mkIf (!insideNixOS) {
            "flatnix/report.txt".source = "${config.home.flatnixReport}/report.txt";
            "flatnix/report.json".source = "${config.home.flatnixReport}/report.json";
            "flatnix/wrap.nix" = lib.mkIf imperativeRunOn { source = glue.imperativeRunFile; };
          };

          home = {
            # On NixOS the system module already installs the NixOS list.
            packages =
              cfg.extraPackagesToWrap
              # inside NixOS with flatnix on, the system installs it
              ++ lib.optional (!(insideNixOS && (osCfg.enable or false))) glue.permissionsDiffTool;

            # docs/updates.md 2: the permissions of this generation's
            # sandboxes, next to `home-files` in the generation, and the
            # comparison with the previous generation on activation.
            extraBuilderCommands = ''
              ln -s ${glue.permissionsManifest config.home.packages} $out/flatnix-permissions.json
            '';
            # One package per app ID (docs/architecture.md 6.15): the index
            # fails the build when two packages share an app ID. home-path
            # refers to it, so that this message comes before buildEnv's
            # collision on their files. The same index as the shim's.
            extraProfileCommands = ''
              : flatnix app index ${ownIndex}
            '';
            activation.flatnixPermissions = lib.mkIf cfg.permissionChanges.onActivation {
              after = [ "linkGeneration" ];
              before = [ ];
              data = ''
                if [ -n "''${oldGenPath:-}" ]; then
                  ${cfg.package}/bin/flatnix-permissions-diff --activation "$oldGenPath" "$newGenPath" || true
                fi
              '';
            };
          };

          # One package per app ID (docs/architecture.md 6.15): the IDs set
          # explicitly; the app index checks the resolved ones at build time.
          assertions =
            map (c: {
              assertion = false;
              message = glue.appIdClashMessage "home.packages" c;
            }) (glue.explicitAppIdClashes config.home.packages)
            # two builds of one app, the usual case a `programs.<name>.enable`
            # next to the package in home.packages
            ++ map (c: {
              assertion = false;
              message = glue.sameNameClashMessage "home.packages" (glue.programsFor { inherit config; }) c;
            }) (glue.sameNameClashes config.home.packages);
        }
        {
          # Forces type checking of every `apps.*` entry (values are lazy).
          assertions = [
            {
              assertion = builtins.deepSeq (lib.mapAttrs (_: a: a) cfg.apps) true;
              message = "unreachable";
            }
            {
              # docs/spawn.md 6.4: zypak needs Spawn; never a silent downgrade
              assertion = glue.zypakRequests == [ ] || cfg.spawn.available;
              message = ''
                security.flatnix: ${lib.concatStringsSep ", " glue.zypakRequests} = "zypak" needs
                Spawn for flatnix apps, which is off: ${cfg.spawn.status}
                (zypak starts Chromium's child processes through the
                org.freedesktop.portal.Flatpak Spawn portal. See "Mode A next
                to a system Flatpak" in docs/spawn.md).
              '';
            }
          ]
          # tools.* are inherited from NixOS but can be set per user: same
          # setuid guard as the NixOS module.
          ++ map (message: {
            assertion = false;
            inherit message;
          }) (common.toolErrors cfg.tools)
          ++ map (e: {
            assertion = false;
            message = "security.flatnix: refused bind: ${e}";
          }) glue.bindErrors
          ++ lib.optionals ownUpdateChecks (glue.updateAssertions hmManifestPath);

          warnings =
            lib.optionals ownUpdateChecks (glue.updateWarnings hmManifestPath)
            # apps.<name>.audio = "playback-only" (docs/configuration.md,
            # "Audio: playback only"): the server comes from the NixOS module
            ++
              lib.optional
                (playbackOnlyApps != [ ] && !(insideNixOS && (osCfg.audio.playbackOnlyServer.enable or false)))
                ''
                  security.flatnix: apps with audio = "playback-only" (${lib.concatStringsSep ", " playbackOnlyApps})
                  get the socket of flatnix's playback-only PulseAudio server, which
                  flatnix's NixOS module runs (security.flatnix.audio.playbackOnlyServer.enable
                  = true in the NixOS configuration). ${
                    if insideNixOS then "It is off there" else "Without NixOS it is not set up"
                  }: these apps start without sound.
                ''
            ++
              # Standalone HM cannot see the system portal configuration, and inside
              # NixOS with flatnix enabled the NixOS module already warns.
              lib.optional (insideNixOS && !osCfg.enable && !portalEnabled) ''
                security.flatnix: no xdg-desktop-portal is enabled (`xdg.portal.enable`
                in NixOS and in Home Manager). Sandboxed apps reach files only through
                the portal. Under the strict default profile they cannot open or save
                files outside ~/.var/app/<appId>.
              ''
            ++ lib.optional (rawRefs.sandboxed != [ ]) ''
              security.flatnix: these programs are started by store path, bypassing the
              sandbox wrapper of the package that is installed sandboxed:
                ${lib.concatStringsSep "\n  " rawRefs.sandboxed}
              They run UNSANDBOXED. Point the option at the wrapper, e.g.
              `services.<x>.package = config.security.flatnix.wrapPackage pkgs.<x>;` or
              "''${config.security.flatnix.wrapPackage pkgs.<x>}/bin/<x>", or remove it.
            ''
            ++ lib.optional (rawRefs.notInstalled != [ ]) ''
              security.flatnix: these graphical apps are started by store path and are not
              installed in this configuration, so nothing sandboxes them:
                ${lib.concatStringsSep "\n  " rawRefs.notInstalled}
              They run UNSANDBOXED. Use the wrapper instead, e.g.
              "''${config.security.flatnix.wrapPackage pkgs.<x>}/bin/<x>".
            ''
            ++ lib.optional (appKeys.unmatched != [ ]) ''
              security.flatnix: these `apps.<name>` entries match no package in
              `home.packages` (keys without a dot are compared with `lib.getName`):
                ${lib.concatMapStringsSep "\n  " (
                  u:
                  "apps.\"${u.key}\""
                  +
                    lib.optionalString (u.hints != [ ])
                      " (did you mean ${lib.concatMapStringsSep ", " (h: "\"${h}\"") u.hints}?)"
                ) appKeys.unmatched}
              ${glue.unmatchedAppsAdvice "home.flatnixReport"}''
            ++ lib.optional (appKeys.launcherApps != [ ]) (glue.launcherAppsWarning appKeys.launcherApps)
            ++ lib.optional (unlistedAppIds != [ ]) (glue.unlistedAppIdsWarning unlistedAppIds)
            ++ lib.optional (plainCopies != [ ]) ''
              security.flatnix: these apps are listed (`onlyListedApps`) for Home Manager,
              but NixOS installs a copy of them that is not sandboxed:
                ${lib.concatStringsSep ", " plainCopies}
              That copy runs UNSANDBOXED. Sandbox them in the NixOS configuration too (its
              `security.flatnix` settings apply to Home Manager as well), or remove it.
            ''
            ++ lib.optional (unmatchedExcludes != [ ]) ''
              security.flatnix: these `exclude` entries match no package in
              `home.packages` (they are compared with `lib.getName`):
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
              ${glue.unmatchedExcludesAdvice "home.flatnixReport"}''
            ++ lib.optional (excludedApps != [ ]) ''
              security.flatnix: these packages in `home.packages` are left UNSANDBOXED
              by the built-in exclude list (editors/IDEs, FHS game launchers, system
              administration tools):
                ${lib.concatStringsSep ", " excludedApps}
              Flathub ships most such apps sandboxed. Editors and launchers can be
              sandboxed by adding them to `security.flatnix.extraPackagesToWrap`
              (administration tools usually need the system bus or devices and do
              not work sandboxed). Add them to
              `security.flatnix.exclude` to acknowledge and silence this warning.
            ''
            ++ lib.optional (selfOptOuts != [ ]) ''
              security.flatnix: these packages in `home.packages` opt themselves out
              of sandboxing (`passthru.flatnixSkip`) and run UNSANDBOXED:
                ${lib.concatStringsSep ", " selfOptOuts}
              The package decides this, not your configuration. Add them to
              `security.flatnix.exclude` to acknowledge and silence this warning, or
              to `security.flatnix.extraPackagesToWrap` to sandbox them.
            ''
            ++ lib.optional (claimedWrappers != [ ]) ''
              security.flatnix: these packages in `home.packages` say they are flatnix
              wrappers (`flatnixWrapped`) that this configuration did not make:
                ${lib.concatStringsSep ", " claimedWrappers}
              The build passes such a package through unchanged when its files have the
              shape of a wrapper. Its own files, not your configuration, then decide its
              sandbox, and the report marks it CHECK. Add them to
              `security.flatnix.exclude` to acknowledge and silence this warning, or to
              `security.flatnix.extraPackagesToWrap` to wrap them with your settings.
            ''
            ++ lib.optional (ignoredConfig != [ ]) (glue.ignoredConfigWarning ignoredConfig)
            ++ lib.optional (shadowedApps != [ ]) ''
              security.flatnix: these Home Manager `apps` entries replace the NixOS entry
              of the same key as a whole, so what the NixOS entry sets below does not
              apply to this user's apps (a NixOS narrowing such as
              `--nofilesystem=home` or `network = "no-lan"` is lost, which widens the
              sandbox):
                ${lib.concatStringsSep "\n  " shadowedApps}
              Repeat these settings in the Home Manager entry, e.g.
              `apps.<key>.permissions = osConfig.security.flatnix.apps.<key>.permissions ++ [ ... ];`,
              or set a value of your own there (a scalar set there counts as this
              user's choice. List items and attributes are named until the entry
              repeats them). See docs/security-tradeoffs.md 4.21.
            ''
            ++ lib.optional (fhsDisabledApps != [ ]) (glue.fhsDisabledWarning "`home.packages`" fhsDisabledApps)
            ++ lib.optional (fhsSpawnNoneApps != [ ]) (glue.fhsSpawnNoneWarning fhsSpawnNoneApps)
            ++ lib.optional (broadGrantApps != [ ]) ''
              security.flatnix (informational): these sandboxed apps in `home.packages`
              keep a home/host filesystem grant of their Flathub entry:
                ${lib.concatStringsSep "\n  " broadGrantApps}
              They are kept (Flatpak grants the same). Narrow one by revoking each
              grant listed and adding back what the app needs, e.g. for `home`
              `apps.<name>.permissions = [ "--nofilesystem=home" "--filesystem=xdg-documents" ];`
              (revoking `host` leaves a `home` grant in place), or accept it with
              `apps.<name>.acknowledgedBroadGrants = [ "home" ];`.
              Only app IDs known at evaluation time are listed. The `broadGrants`
              section of `home.flatnixReport` lists every app, and
              `security.flatnix.broadGrantsCheck = "error"` checks every app at
              build time. Set `security.flatnix.warnBroadGrants = false` to silence
              this.
            ''
            # Inside NixOS with the NixOS module off, Spawn is unavailable
            # (the NixOS module wires it) and nothing else says what that
            # does to the automatic chromiumSandbox modes.
            ++
              lib.optional
                (
                  insideNixOS
                  && !(osCfg.enable or false)
                  && lib.any (v: v == null) (lib.attrValues cfg.chromiumSandbox)
                )
                ''
                  security.flatnix: Spawn for flatnix apps is OFF: the NixOS module wires
                  it, and security.flatnix.enable is off in NixOS. What this affects:
                  ${lib.concatMapStringsSep "\n" (
                    b: "  - " + lib.concatStringsSep "\n    " (lib.splitString "\n" b)
                  ) (spawnWiring.offAffectsChromiumEvaluated (lib.mapAttrs (_: v: v == null) cfg.chromiumSandbox))}
                  Enable security.flatnix in the NixOS configuration too, or set
                  security.flatnix.chromiumSandbox here to silence this warning.
                ''
            ++ lib.optional (cfg.defaultPolicy == "unsandboxed") ''
              security.flatnix: `defaultPolicy = "unsandboxed"`: graphical apps without a
              Flathub entry or an `apps.*` override run without any sandbox.
            ''
            # Inside NixOS an inherited value is the NixOS module's, which
            # already warns when it is enabled (both warnings below).
            ++
              lib.optional
                (
                  cfg.desktopComponents == "report-only"
                  && !(insideNixOS && (osCfg.enable or false) && (osCfg.desktopComponents or null) == "report-only")
                )
                ''
                  security.flatnix: `desktopComponents = "report-only"` is deprecated: it is
                  now called "sandboxed", the default. Remove the setting or write
                  `desktopComponents = "sandboxed"`. The old name works until a later
                  release.
                ''
            ++
              lib.optional
                (
                  cfg.desktopComponents == "unsandboxed"
                  && !(insideNixOS && (osCfg.enable or false) && (osCfg.desktopComponents or null) == "unsandboxed")
                )
                ''
                  security.flatnix: `desktopComponents = "unsandboxed"`: every package
                  that carries desktop-component signals (which it declares itself)
                  runs without any sandbox. To exempt only the components you trust,
                  remove the setting and list them in `security.flatnix.exclude`. See
                  `home.flatnixReport` for which ones.
                ''
            # Inside NixOS the value is inherited; the NixOS module already
            # warns when it is enabled and sets the same.
            ++ lib.optionals (
              !(insideNixOS && (osCfg.enable or false) && (osCfg.spawn.defaultAccess or null) == "all")
            ) (spawnWiring.defaultAccessWarnings "home.flatnixReport");
        }

        # Spawn, standalone only (inside NixOS the NixOS module wires the portal):
        # flatnix runs flatpak-portal as a user unit with its own D-Bus service
        # file (docs/spawn.md 2.2, mode A). HM cannot see a host Flatpak at
        # evaluation time, so activation checks for one before the service
        # file (which would shadow the host's) is linked.
        (lib.mkIf (!insideNixOS && cfg.spawn.enable) {
          systemd.user.services.${spawnWiring.unitName} = {
            Unit = {
              Description = "flatpak portal (Spawn for flatnix apps)";
              PartOf = [ "graphical-session.target" ];
              # Inert when activation took the service file out (a host
              # Flatpak owns the name).
              ConditionPathExists = spawnServiceFile;
            };
            Service = {
              Type = "dbus";
              BusName = "org.freedesktop.portal.Flatpak";
              ExecStart = spawnWiring.execStart;
              Environment = [ "FLATPAK=${spawnWiring.flatpakProgram}" ];
            };
          };
          xdg.dataFile."dbus-1/services/org.freedesktop.portal.Flatpak.service".text =
            spawnWiring.dbusServiceText;
          # A host Flatpak's portal: without an explicit spawn.enable, warn
          # before writeBoundary and take flatnix's service file out again
          # after linkGeneration; with one, fail before writeBoundary.
          home.activation = lib.mkIf (!intercept) (
            {
              flatnixSpawnHostPortal = {
                after = [ ];
                before = [ "writeBoundary" ];
                data = spawnWiring.hostPortalCheck {
                  explicit = spawnExplicit;
                  warning = spawnWiring.offWarning {
                    why = ''
                      a host Flatpak provides org.freedesktop.portal.Flatpak
                        (@FOUND@).'';
                    affects =
                      spawnWiring.offAffectsActivation ++ spawnWiring.offAffectsChromiumActivation glue.zypakRequests;
                    enable = ''
                        security.flatnix.spawn.interceptFlatpakPortal = true;
                        security.flatnix.spawn.realFlatpak = "<the host's flatpak, e.g. /usr/bin/flatpak>";
                      flatnix's own portal then serves flatnix apps and passes the Spawn
                      calls of real Flatpak apps on to that flatpak unchanged.'';
                  };
                };
              };
            }
            // lib.optionalAttrs (!spawnExplicit) {
              flatnixSpawnHostPortalRemove = {
                after = [ "linkGeneration" ];
                before = [ ];
                data = spawnWiring.hostPortalRemove spawnServiceFile;
              };
            }
          );
          assertions = [
            {
              assertion = spawnWiring.portalVersionOk;
              message = spawnWiring.portalVersionMessage (lib.getVersion cfg.spawn.flatpakPortalPackage);
            }
          ];
          warnings =
            lib.optional (cfg.spawn.interceptFlatpakPortal && cfg.spawn.realFlatpak == null) ''
              security.flatnix.spawn.interceptFlatpakPortal = true is ignored: it
              needs spawn.realFlatpak (the host's flatpak binary, e.g.
              /usr/bin/flatpak), to which flatnix's portal passes the Spawn calls
              of real Flatpak apps. Until it is set, flatnix's portal serves
              flatnix apps only, and activation checks for a host Flatpak's
              portal as it does without the setting.
            ''
            ++ lib.optional (cfg.spawn.realFlatpak != null && !cfg.spawn.interceptFlatpakPortal) ''
              security.flatnix.spawn.realFlatpak is ignored: it is used only with
              spawn.interceptFlatpakPortal = true. flatnix's own portal serves
              flatnix apps only and refuses every other caller. Remove the
              setting to silence this warning.
            '';
        })
      ]
    ))
  ];
}
