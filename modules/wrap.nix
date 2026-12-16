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

  toOverride = _name: a: {
    inherit (a)
      appId
      enable
      permissions
      replacePermissions
      environment
      envPassthrough
      spawn
      chromiumSandbox
      hostTheming
      x11
      landlock
      dynamicLauncher
      allowUserNamespaces
      ;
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

  # docs/spawn.md 6.4: the automatic chromiumSandbox values (owner
  # decision). `zypakByDefault` was flipped to true once vm-zypak passed:
  # with Spawn, browsers and Electron apps keep Chromium's sandbox through
  # zypak; without Spawn, browsers are not wrapped and Electron apps run
  # with their sandbox off.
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
    inherit chromiumSandbox;
    zypak = cfg.zypakPackage;
    overrides =
      if bindErrors == [ ] then
        lib.mapAttrs toOverride apps
      else
        throw "security.flatnix: refused extraBinds:\n  ${lib.concatStringsSep "\n  " bindErrors}";
    policy = cfg.defaultPolicy;
    inherit (cfg) desktopComponents;
    userLaunchers = {
      paths = map (p: builtins.unsafeDiscardStringContext (toString p)) userLaunchers;
      inherit desktopEntries;
    };
    exclude = lib.unique (map (e: if lib.isString e then e else lib.getName e) exclude);
    inherit (cfg) useBuiltinExcludes;
    inherit extraPackagesToWrap hostClosures;
    fhs = { inherit (cfg.fhs) enable; };
    options = {
      inherit (cfg.hardening) readOnlyRoot;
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
    };
    tools = checkedTools;
  };

  # Output-specified elements (`pkgs.libressl.nc`) come back as the same
  # output of the wrapper (lib/wrapPackage.nix), so no re-selection here.
  wrap = flatnixLib.mkWrapFn wrapCfg;

  # Spawn availability for the report only (`spawn.available`/`status`,
  # docs/spawn.md 2.4); not part of wrapCfg's profile inputs, so it never
  # changes a wrapper.
  reportCfg =
    wrapCfg
    // lib.optionalAttrs (cfg.spawn ? available) {
      spawn = {
        inherit (cfg.spawn) available status;
      };
    };

  # The original of a wrapper; anything else (including nixpkgs wrappers that
  # carry their own `passthru.unwrapped`, e.g. mpv-with-scripts) is itself.
  original = p: if p.flatnixWrapped or false then p.unwrapped else p;
  # GUI wrappers; cli sandbox wrappers (`flatnixCli`, modules/cli.nix) are
  # neither candidates nor wrapped GUI apps for the diagnostics.
  isCliWrapper = p: p ? flatnixCli;
  isGuiWrapper = p: lib.isDerivation p && (p.flatnixWrapped or false) && !(isCliWrapper p);

  # ---------------------------------------------------------------------
  # Eval-time diagnostics. Used only by `warnings`, never on the apply path,
  # so they may read the (already hooked) package lists.

  excludeNames = map (e: if lib.isString e then e else lib.getName e) exclude;
  forcedNames = map lib.getName extraPackagesToWrap;
  isSkipped = p: p.flatnixSkip or (p.passthru.flatnixSkip or false);

  # Whether a package name is probably a graphical app. Whether a package
  # has desktop entries is only known at build time, so this uses eval-time
  # data: the curated pname aliases, the last component of every Flathub app
  # ID (org.flameshot.Flameshot -> flameshot) and the `apps` keys.
  guiNames =
    let
      db = cfg.database.permissions or (lib.importJSON ../db/flathub-permissions.json);
      aliases = (lib.importJSON ../lib/data/aliases.json).byPname or { };
    in
    lib.genAttrs (map (id: lib.toLower (lib.last (lib.splitString "." id))) (builtins.attrNames db)) (
      _: true
    )
    // lib.mapAttrs (_: _: true) aliases;
  stripSuffixes =
    n:
    builtins.foldl' (acc: suf: lib.removeSuffix suf acc) n [
      "-bin"
      "-wrapped"
      "-unwrapped"
      "-with-scripts"
    ];
  likelyGui =
    n: apps ? ${n} || guiNames ? ${lib.toLower n} || guiNames ? ${lib.toLower (stripSuffixes n)};

  # Broad filesystem grants of the Flathub entry (informational; the
  # builder's report has the authoritative list, see cli.py cmd_report).
  # Only app IDs fixed at evaluation time are known here: the `apps.<pname>`
  # appId override, else the curated pname alias.
  # Mirrors context.py BROAD_FILESYSTEMS.
  broadFilesystems = [
    "host"
    "host-os"
    "host-root"
    "home"
    "xdg-config"
    "xdg-data"
    "~/.config"
    "~/.local"
    "~/.local/share"
  ];
  # "host:ro" -> "host", "~" -> "home" (context.py parse_filesystem)
  fsKey =
    f:
    let
      k = builtins.head (lib.splitString ":" f);
    in
    if k == "~" then "home" else k;
  # Filesystems revoked by finish-args (`--nofilesystem=host:reset`
  # revokes every filesystem grant). apps.*.permissions only accepts the
  # "--opt=value" form (permissionType).
  revoked =
    args:
    let
      nofs = map (a: fsKey (lib.removePrefix "--nofilesystem=" a)) (
        lib.filter (lib.hasPrefix "--nofilesystem=") args
      );
    in
    if lib.any (a: a == "--nofilesystem=host:reset") args then broadFilesystems else nofs;
  # Parsed once, not per package (the permissions DB is several MB).
  broadDb = cfg.database.permissions or (lib.importJSON ../db/flathub-permissions.json);
  broadAliases = (lib.importJSON ../lib/data/aliases.json).byPname or { };
  broadNixOverrides = lib.importJSON ../lib/data/nix-overrides.json;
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
  # filesystems of a DB entry after archOverrides.<arch> (context.py
  # entry_for_arch: an override key replaces the whole value, null drops it)
  entryFilesystems =
    e:
    let
      ov = (e.archOverrides or { }).${broadArch} or null;
      context = if ov != null && ov ? context then ov.context else e.context or null;
    in
    if context == null then [ ] else context.filesystems or [ ];
  broadGrantsOf =
    p:
    let
      n = lib.getName p;
      db = broadDb;
      aliases = broadAliases;
      nixOverrides = broadNixOverrides;
      byName = apps.${n} or null;
      appId = if byName != null && byName.appId != null then byName.appId else aliases.${n} or null;
      byId = if appId == null then null else apps.${appId} or null;
      entries = lib.filter (e: e != null) [
        byId
        byName
      ];
      grants = lib.unique (
        lib.filter (f: builtins.elem (fsKey f) broadFilesystems && !(lib.hasPrefix "!" f)) (
          entryFilesystems db.${appId}
        )
      );
      gone = revoked ((nixOverrides.${appId} or [ ]) ++ lib.concatMap (e: e.permissions) entries);
      kept = lib.filter (f: !(builtins.elem (fsKey f) gone)) grants;
    in
    if
      appId == null || !(db ? ${appId}) || lib.any (e: e.replacePermissions) entries || kept == [ ]
    then
      null
    else
      "${n} (${appId}): ${lib.concatStringsSep " " kept}";

  # Store-path references in a value (string, list, path, null), as the
  # derivation paths of its string context. Errors count as no reference.
  contextDrvs =
    v:
    let
      r = builtins.tryEval (
        let
          ks = builtins.attrNames (builtins.getContext (toString v));
        in
        builtins.deepSeq ks ks
      );
    in
    if r.success then r.value else [ ];

  # Editors, FHS launchers and admin tools are excluded by default but are
  # sandboxed on Flathub; these members of those categories are CLI-only or
  # not apps, so they are not worth a warning.
  excludesData = (lib.importJSON ../lib/data/excludes.json).excludes;
  warnExcludeCategories = [
    "editor/IDE"
    "FHS environment launcher"
    "system administration tool"
  ];
  quietExcludes = [
    "neovim"
    "vim"
    "helix"
    "kakoune"
    "emacs-nox"
    "qemu"
    "wireshark-cli"
    "cups"
    "fwupd"
    "hplip"
    "distrobox"
    "toolbox"
    "steam-run"
    "appimage-run"
    "buildFHSEnv"
    "gnome-keyring"
    "polkit-gnome"
    "polkit_gnome"
    "mate-polkit"
    "hyprpolkitagent"
    "usbguard-notifier"
    # installed by default with GNOME / Plasma; they need the system bus or
    # devices and would not work sandboxed anyway
    "gnome-logs"
    "gnome-system-monitor"
    "seahorse"
    "gnome-disk-utility"
    "kwalletmanager"
    "discover"
    "plasma-systemmonitor"
    "ksystemlog"
  ];
in
{
  inherit
    flatnixLib
    wrapCfg
    wrap
    bindErrors
    toolErrors
    chromiumSandbox
    zypakRequests
    zypakByDefault
    ;

  # The function used by every `apply` hook. Identity when disabled, and for
  # every element that is not a derivation (strings, paths, mkIf leftovers).
  apply = ps: if cfg.enable then map (p: if lib.isDerivation p then wrap p else p) ps else ps;

  # Candidate list for the report: the unwrapped originals.
  unwrapped =
    ps: lib.unique (map original (lib.filter (p: lib.isDerivation p && !(isCliWrapper p)) ps));

  report = ps: flatnixLib.report reportCfg ps;
  # The same with other reports appended (`[ { label; report; } ]`).
  reportWith = ps: sections: flatnixLib.reportWithSections reportCfg ps sections;

  # Non-dotted `apps` keys (package names) among `keys` that match no
  # `lib.getName` of `candidates` (originals). [ { key; hints = [names]; } ]
  unmatchedAppKeys =
    keys: candidates:
    let
      names = lib.unique (
        map lib.getName (lib.filter lib.isDerivation (candidates ++ extraPackagesToWrap))
      );
    in
    map (
      k:
      let
        lk = lib.toLower k;
      in
      {
        key = k;
        # substrings ("clocks" -> "gnome-clocks") and typos ("vlcc" -> "vlc")
        hints = lib.take 5 (
          lib.filter (
            n:
            let
              ln = lib.toLower n;
            in
            lib.hasInfix lk ln || lib.strings.levenshteinAtMost 2 lk ln
          ) names
        );
      }
    ) (lib.filter (k: !(lib.hasInfix "." k) && !(builtins.elem k names)) keys);

  # Names among `candidates` (originals) that stay unwrapped only because of
  # the built-in excludes, in categories Flathub normally sandboxes.
  builtinExcludedApps =
    candidates:
    if !cfg.useBuiltinExcludes then
      [ ]
    else
      lib.unique (
        lib.filter (
          n:
          excludesData ? ${n}
          && lib.any (c: lib.hasPrefix c excludesData.${n}) warnExcludeCategories
          && !(builtins.elem n quietExcludes)
          && !(builtins.elem n excludeNames)
          && !(builtins.elem n forcedNames)
        ) (map lib.getName (lib.filter (p: lib.isDerivation p && !(isSkipped p)) candidates))
      );

  # Wrapped packages (of the hooked list `packages`) that keep a broad
  # Flathub filesystem grant: [ "pname (appId): host home:ro" ].
  broadGrants =
    packages:
    lib.unique (
      lib.filter (x: x != null) (map (p: broadGrantsOf p.unwrapped) (lib.filter isGuiWrapper packages))
    );

  # Raw (unsandboxed) uses of wrapped GUI packages: `sources` is an attrset
  # label -> value (unit ExecStart, script, autostart entry, ...); `packages`
  # the hooked package list. Returns [ "label: name" ].
  rawReferences =
    packages: sources:
    let
      originals = lib.listToAttrs (
        map (
          p:
          lib.nameValuePair (builtins.unsafeDiscardStringContext p.unwrapped.drvPath) (
            lib.getName p.unwrapped
          )
        ) (lib.filter (p: isGuiWrapper p && likelyGui (lib.getName p.unwrapped)) packages)
      );
    in
    lib.optionals (originals != { }) (
      lib.concatLists (
        lib.mapAttrsToList (
          label: v:
          lib.unique (
            map (d: "${label} -> ${originals.${d}}") (lib.filter (d: originals ? ${d}) (contextDrvs v))
          )
        ) sources
      )
    );
}
