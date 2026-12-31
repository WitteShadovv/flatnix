# SPDX-License-Identifier: GPL-3.0-or-later
#
# The per-package wrapper derivation (docs/architecture.md section 5,
# docs/interfaces.md section 4). Everything that depends on package contents
# (desktop files, metainfo, closure) is decided inside the builder
# (`flatnix-mkprofile wrap`); evaluation only looks at attributes, so there is
# no import-from-derivation.
{
  lib,
  pkgs,
  mkprofile,
  build-check,
  flatnix-run,
  seccomp-filters,
  database,
  zypak,
}:
let
  data = {
    aliases = ./data/aliases.json;
    excludes = ./data/excludes.json;
    nixOverrides = ./data/nix-overrides.json;
  };

  # What a finding of the check of a finished wrapper does
  # (docs/security-core.md, section 3.10): "warning" goes to the build log,
  # "error" stops the build.
  buildCheckFindings = "warning";

  builtinExcludes = builtins.attrNames (lib.importJSON data.excludes).excludes;

  host = pkgs.stdenv.hostPlatform;
  flatpakArch =
    seccomp-filters.flatpakArch or (
      if host.isx86_64 then
        "x86_64"
      else if host.isAarch64 then
        "aarch64"
      else if host.isx86_32 then
        "i386"
      else if host.isAarch32 then
        "arm"
      else
        throw "flatnix: unsupported architecture ${host.system}"
    );

  # Providers of /bin/sh, /usr/bin/env and xdg-open inside the sandbox
  # (architecture.md 5.8). They are part of every group closure.
  inherit (pkgs) bash;
  inherit (pkgs) coreutils;
  xdgUtils = pkgs.flatpak-xdg-utils;
  closureRoots = [
    bash
    coreutils
    xdgUtils
  ];

  # Host-side tools the launcher runs: store paths from `pkgs`, so they
  # exist wherever the wrapper does (also on a host without NixOS, where
  # /run/current-system is absent). The NixOS module and Home Manager
  # inside NixOS pass the system's own (modules/common-options.nix
  # nixosTools), as before. Never a PATH lookup: the launcher runs them on
  # the host, outside the sandbox.
  defaultTools = {
    bwrap = "${pkgs.bubblewrap}/bin/bwrap";
    xdgDbusProxy = "${pkgs.xdg-dbus-proxy}/bin/xdg-dbus-proxy";
    nixStore = "${pkgs.nix}/bin/nix-store";
    gpgconf = "${pkgs.gnupg}/bin/gpgconf";
  };

  defaultOptions = {
    readOnlyRoot = true;
    waylandSecurityContext = "auto";
    systemdScope = true;
    documentPortal = true;
    a11yBus = true;
    runtimeOverrides = false;
    hostTheming = true;
    x11 = "wayland-preferred";
    landlock = "auto";
    # docs/security-tradeoffs.md 1.5: Flatpak's filter alone
    ioUring = "allow";
    extraEnvPassthrough = [ ];
  };

  defaultHostClosures = {
    index = [ "/etc/flatnix/host.json" ];
    fallback = "nix-store";
  };

  emptyEntry = {
    appId = null;
    enable = true;
    permissions = [ ];
    replacePermissions = false;
    extraBinds = [ ];
    environment = { };
    envPassthrough = [ ];
    spawn = null;
    chromiumSandbox = null;
    # null: the global options.hostTheming
    hostTheming = null;
    x11 = null;
    landlock = null;
    # null: the global options.ioUring
    ioUring = null;
    # opt-in only: any entry that sets it (architecture.md 6.7)
    dynamicLauncher = false;
    # docs/apps.md, "Firefox-based browsers": opt-in only, never set by flatnix
    allowUserNamespaces = false;
    # docs/security-tradeoffs.md 4.2 (in the spec only when not empty,
    # see specEntry)
    acknowledgedBroadGrants = [ ];
    # docs/security-tradeoffs.md 4.14: null is the global strictness (in
    # the spec only when set, see specEntry)
    strictness = null;
    # docs/configuration.md, "Ephemeral runs" and "Resource limits": opt-in
    # only, in the spec only when set (see specEntry)
    ephemeral = false;
    limits = { };
    # docs/configuration.md, "Network control": null (the host's network
    # namespace) or a mode; in the spec only when set (see specEntry)
    network = null;
    # docs/configuration.md, "Audio: playback only": null (the profile's
    # sound access, as in Flatpak) or a mode; in the spec only when set
    # (see specEntry)
    audio = null;
    # null: the global options.notifyBlocked (in the spec only when set,
    # see specEntry)
    notifyBlocked = null;
  };

  # docs/spawn.md 6.4: what happens to Chromium's own sandbox. Defaults for
  # library users (the modules pass their own, see modules/wrap.nix).
  defaultChromiumSandbox = {
    browsers = "unsandboxed-app";
    electron = "disabled";
  };

  # Normalize one apps.<name> entry (module submodule or plain attrset).
  normEntry =
    e:
    let
      e' = emptyEntry // lib.filterAttrs (_: v: v != null) (e // { appId = e.appId or null; });
    in
    e'
    // {
      appId = e.appId or null;
      # the fields that are set (the module's submodule has every one)
      limits = lib.filterAttrs (_: v: v != null) (e'.limits or { });
      extraBinds = map (b: {
        inherit (b) src;
        dest = if (b.dest or null) == null then b.src else b.dest;
        mode = b.mode or "ro";
        optional = b.optional or false;
        create = b.create or false;
      }) (e'.extraBinds or [ ]);
    };

  # Combine the module entry with direct wrapPackage arguments (direct last).
  mergeEntry = a: b: {
    appId = if b.appId != null then b.appId else a.appId;
    enable = a.enable && b.enable;
    permissions = a.permissions ++ b.permissions;
    replacePermissions = a.replacePermissions || b.replacePermissions;
    extraBinds = a.extraBinds ++ b.extraBinds;
    environment = a.environment // b.environment;
    envPassthrough = lib.unique (a.envPassthrough ++ b.envPassthrough);
    spawn = if b.spawn != null then b.spawn else a.spawn;
    chromiumSandbox = if b.chromiumSandbox != null then b.chromiumSandbox else a.chromiumSandbox;
    hostTheming = if b.hostTheming != null then b.hostTheming else a.hostTheming;
    x11 = if b.x11 != null then b.x11 else a.x11;
    landlock = if b.landlock != null then b.landlock else a.landlock;
    ioUring = if b.ioUring != null then b.ioUring else a.ioUring;
    dynamicLauncher = a.dynamicLauncher || b.dynamicLauncher;
    allowUserNamespaces = a.allowUserNamespaces || b.allowUserNamespaces;
    acknowledgedBroadGrants = lib.unique (a.acknowledgedBroadGrants ++ b.acknowledgedBroadGrants);
    strictness = if b.strictness != null then b.strictness else a.strictness;
    ephemeral = a.ephemeral || b.ephemeral;
    limits = a.limits // b.limits;
    network = if b.network != null then b.network else a.network;
    audio = if b.audio != null then b.audio else a.audio;
    notifyBlocked = if b.notifyBlocked != null then b.notifyBlocked else a.notifyBlocked;
  };

  # An entry as the spec carries it: without an empty
  # acknowledgedBroadGrants, a null strictness, ephemeral = false, empty
  # limits, network = null, audio = null or notifyBlocked = null, so that
  # the defaults leave every wrapper's spec as it was.
  specEntry =
    e:
    builtins.removeAttrs e (
      lib.optional (e.acknowledgedBroadGrants or [ ] == [ ]) "acknowledgedBroadGrants"
      ++ lib.optional (e.strictness or null == null) "strictness"
      ++ lib.optional (!(e.ephemeral or false)) "ephemeral"
      ++ lib.optional (e.limits or { } == { }) "limits"
      ++ lib.optional ((e.network or null) == null) "network"
      ++ lib.optional ((e.audio or null) == null) "audio"
      ++ lib.optional ((e.notifyBlocked or null) == null) "notifyBlocked"
    );

  nameOf = p: if builtins.isString p then p else lib.getName p;

  # The extraBinds refusal rules of the modules (architecture.md 6.11): the
  # library refuses the same binds, so that `wrapPackage { extraBinds = ...; }`
  # and `mkWrapFn { overrides = ...; }` cannot mount what `apps.<name>.extraBinds`
  # may not (the raw session bus, the nix-daemon socket, ...).
  inherit (import ../modules/common-options.nix { inherit lib pkgs; }) bindErrors;
  # `entries` (normalised, by key), or a throw listing every refused bind.
  checkBinds =
    what: entries:
    let
      errors = lib.concatLists (
        lib.mapAttrsToList (
          key: e:
          lib.concatLists (
            lib.imap0 (
              i: b:
              map (
                err:
                "overrides.\"${key}\".extraBinds[${toString i}] (src = \"${b.src}\", dest = \"${b.dest}\", mode = ${b.mode}): ${err}"
              ) (bindErrors b)
            ) e.extraBinds
          )
        ) entries
      );
    in
    if errors == [ ] then
      entries
    else
      throw "flatnix: refused extraBinds (${what}):\n  ${lib.concatStringsSep "\n  " errors}";

  # ---------------------------------------------------------------------
  # Eval-time identity rules (architecture.md 5.1). Returns null when the
  # package should be wrapped, else a reason string.
  #
  # A package's own attributes never make it a wrapper or Home Manager's
  # environment (security-tradeoffs.md 5.6): any package can set
  # `flatnixWrapped`, `unwrapped` or its name. `passthru.flatnixSkip` is
  # still honoured, and the report and the modules flag it (selfOptOut).

  outPathOf = p: builtins.unsafeDiscardStringContext (toString p);

  # A wrapper this `cfg` itself makes: the result of wrapping its
  # `unwrapped` is this very derivation, by drvPath and by outPath (what is
  # installed). `cfg.knownWrappers` (store paths) are wrappers made
  # elsewhere that the caller vouches for (the modules' cli sandboxes).
  # `cfg.knownWrapFns` are other configurations' wrap functions that the
  # caller vouches for (Home Manager inside NixOS: the NixOS module's
  # `security.flatnix.wrapPackage`; NixOS: its Home Manager users'): a
  # wrapper one of them makes of its
  # `unwrapped` is known too, by the same drvPath and outPath test.
  # A passthru variant of a wrapper with another name (anki-with-addons,
  # made by `withAddons` of a wrapper of anki) carries the entries of the
  # names it was made from (`flatnixVariant`, see mkWrapper): it is known
  # when wrapping its `unwrapped` with those entries gives this very
  # derivation. `flatnixVariant` is a claim like any other attribute; only
  # the drvPath and outPath test decides, so a package that only says it
  # is a variant is not known.
  # Any other element marked flatnixWrapped is wrapped like every package.
  # The builder cannot tell a wrapper made elsewhere from a package that
  # only has the shape of one: it passes both through (already-wrapped)
  # and marks them in the report (foreignWrappers, security-tradeoffs.md
  # 5.6).
  genuineWrapper =
    cfg: p:
    (p.flatnixWrapped or false)
    && (
      builtins.elem (outPathOf p) (cfg.knownWrappers or [ ])
      || (
        let
          u = p.unwrapped or null;
          # the wrap function that would make `p` as the variant it says it
          # is, or null when the claim names no entry these settings have
          variant = p.flatnixVariant or null;
          variantWrap =
            let
              of = variant.of or null;
              force = variant.force or null;
              hasEntry =
                o:
                builtins.isString o && (cfg.overrides or { }) ? ${o} && normEntry cfg.overrides.${o} != emptyEntry;
            in
            if
              builtins.isAttrs variant
              && builtins.isList of
              && of != [ ]
              && builtins.length of <= maxVariantDepth
              && builtins.isBool force
              && lib.all hasEntry of
              # rewrapVariant adds a name only for a variant with another
              # name than the one added
              && lib.isDerivation u
              && lib.last of != lib.getName u
            then
              x:
              mkWrapper cfg (mkWrapFn cfg) {
                package = x;
                inherit force;
                direct = variantDirect cfg of;
                variantOf = of;
              }
            else
              null;
          # `wrap` made a wrapper of `u`, and it is `p`. Not when `wrap`
          # leaves `u` as it is (a skipped or excluded package): passthru
          # does not change a drvPath, so a package that only names a
          # skipped package as its `unwrapped` would match it.
          madeBy =
            wrap:
            let
              w = wrap u;
            in
            (w.flatnixWrapped or false)
            && w.drvPath != u.drvPath
            && p.drvPath == w.drvPath
            && outPathOf p == outPathOf w;
        in
        lib.isDerivation u
        # At most one wrapper below: wrapping `u` asks the same of
        # u.unwrapped, so a package that names itself, or a cycle, as its
        # `unwrapped` would never finish evaluating.
        && !((u.flatnixWrapped or false) && (u.unwrapped.flatnixWrapped or false))
        && (
          madeBy (mkWrapFn cfg)
          || (variantWrap != null && madeBy variantWrap)
          # Another configuration's wrap function is never asked about a
          # package named like Home Manager's environment: the NixOS
          # module's answer needs every user's home.path, which depends on
          # the list being hooked here (infinite recursion).
          || ((u.name or "") != "home-manager-path" && lib.any madeBy (cfg.knownWrapFns or [ ]))
        )
      )
    );

  # The `direct` entry of a passthru variant made from the names `of`, the
  # first one the original's (mkWrapper rewrapVariant): each name's entry,
  # merged under the entry before it.
  variantDirect =
    cfg: of:
    builtins.foldl' (
      d: o: mergeEntry (normEntry ((cfg.overrides or { }).${o} or emptyEntry)) (normEntry d)
    ) emptyEntry of;
  # Variants of variants that genuineWrapper follows: a bound on the work a
  # package's claim can ask for.
  maxVariantDepth = 8;

  # Home Manager's aggregate environment (its members are wrapped by the
  # Home Manager module). `cfg.homeManagerPaths`: the store paths of the
  # environments (the NixOS module passes every user's `home.path`);
  # without it, the exact name.
  isHomeManagerPath =
    cfg: p:
    (p.name or "") == "home-manager-path"
    && (if cfg ? homeManagerPaths then builtins.elem (outPathOf p) cfg.homeManagerPaths else true);

  evalSkipReason =
    cfg: p:
    let
      n = lib.getName p;
      forced = builtins.elem n (map nameOf (cfg.extraPackagesToWrap or [ ]));
      userExcludes = map nameOf (cfg.exclude or [ ]);
      builtin = if cfg.useBuiltinExcludes or true then builtinExcludes else [ ];
    in
    if !lib.isDerivation p then
      "not-a-derivation"
    else if p.flatnixSkip or (p.passthru.flatnixSkip or false) && !forced then
      "flatnixSkip"
    else if genuineWrapper cfg p then
      "already-wrapped"
    else if isHomeManagerPath cfg p then
      "home-manager-path"
    else if builtins.elem n userExcludes then
      "excluded"
    else if builtins.elem n builtin && !forced then
      "builtin-exclude"
    else if ((cfg.overrides or { }).${n}.enable or true) == false then
      "disabled"
    else
      null;

  isForced = cfg: p: builtins.elem (lib.getName p) (map nameOf (cfg.extraPackagesToWrap or [ ]));

  # A package that says it is a flatnix wrapper (flatnixWrapped) that
  # `cfg` did not make, and that the hooks send to the builder (not listed
  # in `exclude` or `extraPackagesToWrap`). The builder passes it through
  # unchanged when its files have the shape of a wrapper: its own files
  # then decide its sandbox (security-tradeoffs.md 5.6).
  isClaimedWrapper =
    cfg: p:
    lib.isDerivation p
    && (p.flatnixWrapped or false)
    && evalSkipReason cfg p == null
    && !(isForced cfg p);

  # A package that stays unsandboxed only because it says so
  # (passthru.flatnixSkip), and that the configuration does not list in
  # `exclude`. `cfg.ownPackages` (store paths): flatnix's own packages
  # that the modules install (the `flatpak` shim, flatnix-migrate, ...).
  isSelfOptOut =
    cfg: p:
    evalSkipReason cfg p == "flatnixSkip"
    && !(builtins.elem (lib.getName p) (map nameOf (cfg.exclude or [ ])))
    && !(builtins.elem (outPathOf p) (cfg.ownPackages or [ ]));

  # The overrides a wrapper sees (architecture.md 5.9): the pname entry plus
  # every entry whose key looks like an app ID.
  selectOverrides =
    cfg: pname:
    lib.mapAttrs (_: normEntry) (
      lib.filterAttrs (k: _: k == pname || lib.hasInfix "." k) (cfg.overrides or { })
    );

  # A trivial-builder output (makeDesktopItem, writeTextFile,
  # runCommandLocal, ...): built locally, never substituted. Package-declared,
  # so never a reason to trust anything (see userLauncherOf).
  isLocalOnly = p: (p.preferLocalBuild or false) && (p.allowSubstitutes or true) == false;

  # cfg.userLaunchers = {
  #   paths = [ outPath ];
  #   desktopEntries."<key>.desktop" = { exec; name; icon; path; actions.<a> = exec; };
  #   via;
  # }
  # A Home Manager entry is recognised by its derivation name (a package
  # can take it too), and trusted only if the entry says what the
  # configuration wrote (`expect`, checked by wrap.py entry_differs).
  userLauncherOf =
    cfg: p:
    let
      ul = cfg.userLaunchers or { };
      out = builtins.unsafeDiscardStringContext (toString p);
      entries = ul.desktopEntries or { };
      name = p.name or "";
    in
    if builtins.elem out (ul.paths or [ ]) then
      {
        desktopIds = null;
        via = ul.via or "security.flatnix.userLaunchers";
        expect = null;
      }
    else if isLocalOnly p && entries ? ${name} then
      {
        desktopIds = [ name ];
        via = "xdg.desktopEntries.${lib.removeSuffix ".desktop" name}";
        expect = entries.${name};
      }
    else
      null;

  outputsOf = p: p.outputs or [ "out" ];
  outputsToInstallOf =
    p:
    if p.outputSpecified or false then
      [ p.outputName ]
    else
      let
        oti = p.meta.outputsToInstall or [ (builtins.head (outputsOf p)) ];
      in
      builtins.filter (o: builtins.elem o (outputsOf p)) oti;

  # The outputs the wrapper builds: the first output (it is what "${pkg}"
  # means) and outputsToInstall. Only these are inputs of the wrapper, so
  # wrapping never realises dev/devdoc/debug outputs; the other outputs of
  # the result are the original package's (see mkResult).
  builtOutputsOf = p: lib.unique ([ (builtins.head (outputsOf p)) ] ++ outputsToInstallOf p);

  # The short names of meta.sourceProvenance (lib.sourceTypes: fromSource,
  # binaryNativeCode, binaryBytecode, binaryFirmware), or null when the
  # package does not set it. Metadata of the package's maintainers, not
  # verified (docs/security-tradeoffs.md 4.13). The package controls this
  # text and nixpkgs only checks its type with config.checkMeta, so only
  # the names of lib.sourceTypes are kept: anything else becomes an empty
  # string, which the report counts as unknown, and never reaches the
  # report or the permissions diff as text.
  sourceProvenanceOf =
    p:
    let
      v = p.meta.sourceProvenance or null;
      known = builtins.attrNames lib.sourceTypes;
      raw = t: if builtins.isAttrs t then t.shortName or null else t;
      name = t: if builtins.elem (raw t) known then raw t else "";
    in
    if v == null then null else map name (lib.toList v);

  homepageOf =
    p:
    let
      h = p.meta.homepage or null;
    in
    if builtins.isList h then (if h == [ ] then null else builtins.head h) else h;

  # ---------------------------------------------------------------------
  # FHS mode (architecture.md 5.10, 6.14). A buildFHSEnv package
  # (nixpkgs build-fhsenv-bubblewrap: passthru `fhsenv` and `args`) is a
  # script that execs its own bubblewrap, which cannot run inside flatnix
  # (no user namespaces). flatnix builds the FHS root in its own single
  # bwrap instead. Each launcher (bubblewrap script) of the package becomes
  # a script that sources flatnix's init (replaces nixpkgs' container-init)
  # and then runs the launcher's own /init (from its bubblewrap command:
  # source the root's /etc/profile, exec that launcher's runScript).
  # Which launcher runs which /init is found at build time by
  # `mkFhsLaunchers` (flatnix-mkprofile fhs-launchers, mkprofile/fhs.py).
  # `passthru.flatnixFhs` (rootfs, runScript, multiArch, extraBwrapArgs)
  # lets other FHS builders opt in: their one runScript applies while the
  # package has one bubblewrap script. Evaluation only reads attributes
  # (no IFD).
  isFhsPackage =
    p:
    (p ? flatnixFhs)
    || (p ? fhsenv && p ? args && lib.isDerivation p.fhsenv && builtins.isAttrs p.args);

  mkFhsInit =
    name:
    pkgs.writeShellScript "${name}-flatnix-fhs-init" ''
      # flatnix FHS mode (architecture.md 6.14): sourced first by each launcher
      # script (mkprofile/fhs.py) inside the flatnix sandbox, in place of
      # nixpkgs' container-init.
      # ld.so.cache for the FHS library directories (/etc/ld.so.conf), on the
      # sandbox's writable /run/flatnix/fhs. The FHS root's ldconfig is the
      # 32-bit one for multi-arch roots (as in nixpkgs); without the multiarch
      # seccomp filter it cannot run, then the 64-bit one builds the cache.
      { /bin/ldconfig -f /etc/ld.so.conf -C /run/flatnix/fhs/ld.so.cache ||
        ${pkgs.glibc.bin}/bin/ldconfig -f /etc/ld.so.conf -C /run/flatnix/fhs/ld.so.cache
      } >/dev/null 2>&1 </dev/null
    '';

  # passthru.flatnixFhs: the /init nixpkgs would build for its runScript
  mkFhsGivenInit =
    name: runScript:
    pkgs.writeShellScript "${name}-flatnix-fhs-run" ''
      source /etc/profile
      exec ${runScript} "$@"
    '';

  # One init script per launcher of `p` and launchers.json (mkprofile/fhs.py).
  # Unidentifiable launchers are listed there; the wrapper build fails.
  mkFhsLaunchers =
    p: rootfs: init: givenInit:
    pkgs.runCommand "${p.name}-flatnix-fhs-launchers" { preferLocalBuild = true; } ''
      ${mkprofile}/bin/flatnix-mkprofile fhs-launchers \
        --rootfs ${rootfs} --init ${init} --shell ${pkgs.runtimeShell} --out "$out" \
        ${lib.optionalString (givenInit != null) "--given-init ${givenInit}"} \
        -- ${lib.escapeShellArgs (map (o: "${p.${o}}") (outputsToInstallOf p))}
    '';

  fhsInfo =
    cfg: p:
    if !isFhsPackage p then
      null
    else if !(cfg.fhs.enable or true) then
      { disabled = true; }
    else
      let
        given = p.flatnixFhs or null;
        a = p.args or { };
        rootfs = if given != null then given.rootfs else "${p.fhsenv}";
        init = mkFhsInit p.name;
        givenInit = if given != null then mkFhsGivenInit p.name given.runScript else null;
      in
      {
        disabled = false;
        inherit rootfs;
        init = "${init}";
        launchers = "${mkFhsLaunchers p rootfs init givenInit}";
        multiArch =
          if given != null then given.multiArch or false else p.fhsenv.isMultiBuild or (a.multiArch or false);
        # translated or dropped by the builder, never applied verbatim
        # (architecture.md 5.10)
        extraBwrapArgs = map toString (
          if given != null then given.extraBwrapArgs or [ ] else a.extraBwrapArgs or [ ]
        );
        extraPreBwrapCmds = if given != null then "" else toString (a.extraPreBwrapCmds or "");
        # multiarch triplet of the /etc/ld.so.conf entries (x86_64-linux-gnu,
        # aarch64-linux-gnu, ...)
        triplet =
          let
            pl = pkgs.stdenv.hostPlatform.parsed;
          in
          "${pl.cpu.name}-${pl.kernel.name}-${pl.abi.name}";
      }
      # fhs.x11 (docs/security-tradeoffs.md 2.4): in the spec only when it
      # is not the default, so that no wrapper is rebuilt without it
      // lib.optionalAttrs (fhsX11 cfg != "policy") { x11 = fhsX11 cfg; };

  fhsX11 =
    cfg:
    let
      v = cfg.fhs.x11 or "policy";
    in
    if
      builtins.elem v [
        "policy"
        "declared"
      ]
    then
      v
    else
      throw "flatnix: fhs.x11 = ${builtins.toJSON v} is not one of \"policy\", \"declared\"";

  # Extra exportReferencesGraph roots of an FHS package: the root, the init
  # and the launchers' init scripts (and through them each launcher's /init
  # and runScript).
  fhsRoots =
    cfg: p:
    let
      f = fhsInfo cfg p;
    in
    if f == null || f.disabled then
      [ ]
    else
      [
        f.rootfs
        f.init
        f.launchers
      ];

  # ---------------------------------------------------------------------
  # spec.json (the `flatnix` structured attribute)
  mkSpec =
    cfg:
    {
      package,
      direct ? emptyEntry,
      force ? false,
      mode ? "wrap",
      propagated ? [ ],
    }:
    let
      pname = lib.getName package;
      sel = selectOverrides cfg pname;
      pnameEntry = mergeEntry (sel.${pname} or emptyEntry) (normEntry direct);
      overrides = checkBinds package.name (
        lib.mapAttrs (_: specEntry) (
          sel // lib.optionalAttrs (pnameEntry != emptyEntry) { ${pname} = pnameEntry; }
        )
      );
      outs = outputsOf package;
      built = builtOutputsOf package;
      chromiumSandbox = defaultChromiumSandbox // (cfg.chromiumSandbox or { });
      # The zypak package is an input only when some app may use it.
      usesZypak =
        builtins.elem "zypak" (builtins.attrValues chromiumSandbox)
        || lib.any (e: (e.chromiumSandbox or null) == "zypak") (builtins.attrValues overrides);
      zypakPkg = cfg.zypak or zypak;
      # pasta (passt) is an input only when an entry sets `network`
      # (docs/configuration.md, "Network control")
      # (also an entry a launcher-only package takes, see launcherOverrides)
      usesNetwork = lib.any (e: (e.network or null) != null) (
        builtins.attrValues overrides
        ++ lib.optionals (isLocalOnly package || userLauncherOf cfg package != null) (
          builtins.attrValues (cfg.overrides or { })
        )
      );
    in
    {
      specVersion = 1;
      inherit mode;
      package = {
        inherit (package) name;
        pname = package.pname or null;
        version = package.version or null;
        mainProgram = package.meta.mainProgram or null;
        homepage = homepageOf package;
        outputs = lib.genAttrs built (o: "${package.${o}}");
        # paths only (no string context: never built or fetched), used to
        # recognise the package's own files
        otherOutputs = lib.genAttrs (lib.subtractLists built outs) (
          o: builtins.unsafeDiscardStringContext "${package.${o}}"
        );
        outputsToInstall = outputsToInstallOf package;
        # A launcher package that the configuration itself wrote, or null
        # (architecture.md 5.1.2). Anchored in the configuration: listed in
        # `userLaunchers` (by store path), or (Home Manager) named like the
        # makeDesktopItem of an `xdg.desktopEntries.<key>` (`<key>.desktop`)
        # AND saying what that entry configures (`expect`: commands, Name,
        # Icon, Path); the name and the local-only attributes alone are the
        # package's own and vouch for nothing.
        userLauncher = userLauncherOf cfg package;
      }
      # meta.sourceProvenance (docs/security-tradeoffs.md 4.13), only when
      # the package sets it, so that the spec of every other package stays
      # as it was
      // lib.optionalAttrs (sourceProvenanceOf package != null) {
        sourceProvenance = sourceProvenanceOf package;
      };
      # `apps.<pname>` entries of other packages: a launcher-only package
      # takes the identity of the app its entries start, and that app's
      # entry applies. Only for local-only packages (trivial builders such
      # as makeDesktopItem, what launchers are made with) and user
      # launchers, so that other wrappers do not depend on every `apps`
      # entry.
      launcherOverrides = lib.optionalAttrs (isLocalOnly package || userLauncherOf cfg package != null) (
        checkBinds package.name (
          lib.mapAttrs (_: e: specEntry (normEntry e)) (
            lib.filterAttrs (k: _: k != pname && !lib.hasInfix "." k) (cfg.overrides or { })
          )
        )
      );
      db = {
        permissions = "${database}/share/flatnix/flathub-permissions.json";
        runtimes = "${database}/share/flatnix/flathub-runtimes.json";
        desktopIndex = "${database}/share/flatnix/desktop-id-index.json";
        meta = "${database}/share/flatnix/flathub-permissions.meta.json";
      };
      data = {
        aliases = "${data.aliases}";
        excludes = "${data.excludes}";
        nixOverrides = "${data.nixOverrides}";
      };
      policy = cfg.policy or "strict";
    }
    # docs/configuration.md, "Network control": only when an entry sets
    # `network`, so that the default leaves every wrapper's spec as it was
    // lib.optionalAttrs usesNetwork {
      pasta = "${pkgs.passt}/bin/pasta";
    }
    # docs/security-tradeoffs.md 4.2: only when on, so that the default
    # leaves every wrapper's spec as it was
    // lib.optionalAttrs ((cfg.broadGrantsCheck or "off") != "off") {
      inherit (cfg) broadGrantsCheck;
    }
    # `flatnix run` (wrapImperative): only there, so that every other
    # wrapper's spec stays as it was
    // lib.optionalAttrs (cfg.imperativeRun or false) {
      imperativeRun = true;
    }
    # docs/security-tradeoffs.md 4.14: likewise only when not the default
    // lib.optionalAttrs ((cfg.strictness or "flathub") != "flathub") {
      inherit (cfg) strictness;
    }
    # `flatnix permissions` (docs/configuration.md, "Where a permission
    # comes from"): only when on, so that the default leaves every
    # wrapper's spec as it was
    // lib.optionalAttrs (cfg.permissionOrigins or false) {
      permissionOrigins = true;
    }
    // {
      # architecture.md 5.1.1: "sandboxed" (sandboxed, the default) or
      # "unsandboxed"
      desktopComponents = cfg.desktopComponents or "sandboxed";
      force = force || (cfg.force or false);
      useBuiltinExcludes = cfg.useBuiltinExcludes or true;
      appIdOverride = pnameEntry.appId;
      inherit overrides;
      # How build errors and the report name an entry's settings (wrap.py
      # option_name): the modules' `apps` option, else the lib function's
      # `overrides`; the function's own arguments (`direct`) by their name.
      origin = {
        apps = cfg.origin.apps or "overrides";
        direct =
          if normEntry direct == emptyEntry then
            null
          else
            {
              key = pname;
              via = cfg.origin.direct or "flatnix.lib.wrapPackage";
              alsoOverride = sel ? ${pname};
            };
      };
      exclude = map nameOf (cfg.exclude or [ ]);
      launcher = "${flatnix-run}/bin/flatnix-run";
      shell = pkgs.runtimeShell;
      fhs = {
        binSh = "${bash}/bin/sh";
        usrBinEnv = "${coreutils}/bin/env";
      };
      # FHS mode (buildFHSEnv packages); null for every other package
      fhsEnv = fhsInfo cfg package;
      extraPath = [
        "${xdgUtils}/bin"
        "${coreutils}/bin"
        "${bash}/bin"
      ];
      closureRoots = map toString closureRoots;
      inherit chromiumSandbox;
      zypak =
        if usesZypak then
          {
            package = "${zypakPkg}";
            launch = "${zypakPkg}/bin/flatnix-zypak-launch";
          }
        else
          null;
      inherit propagated;
      profileDefaults = {
        hostClosures = defaultHostClosures // (cfg.hostClosures or { });
        seccomp.filtersDir = "${seccomp-filters}";
        tools = defaultTools // (cfg.tools or { }) // { waylandSecurityContext = "builtin"; };
        flatpakInfo = {
          runtime = "runtime/org.flatnix.Platform/${flatpakArch}/${lib.trivial.release}";
          branch = "stable";
          arch = flatpakArch;
          flatpakVersion = pkgs.flatpak.version;
        };
        options = defaultOptions // (cfg.options or { });
      };
    };

  # Trees of an output that no host program runs or loads by itself:
  # documentation, headers and build metadata, debug symbols.
  inertTrees = [
    "share/man"
    "share/info"
    "share/doc"
    "share/gtk-doc"
    "share/devhelp"
    "share/licenses"
    "include"
    "lib/pkgconfig"
    "share/pkgconfig"
    "lib/cmake"
    "share/aclocal"
    "lib/debug"
  ];

  # An output the wrapper does not build (doc, info, dev, debug, ...), as
  # buildEnv's extraOutputsToInstall links it: only its inertTrees, as
  # links into the original. NixOS adds "doc" and "info" to
  # environment.extraOutputsToInstall by default, and the original output
  # could carry anything (bin/, etc/xdg/autostart, share/dbus-1,
  # share/systemd, share/applications) unwrapped into the system profile
  # (architecture.md 5.7). Built only when a profile selects the output, so
  # wrapping still never realises it.
  inertOutput =
    package: o:
    let
      src = package.${o};
    in
    pkgs.runCommandLocal "${package.name or "package"}-${o}-flatnix" { } ''
      mkdir -p $out
      for t in ${lib.escapeShellArgs inertTrees}; do
        if [ -e "${src}/$t" ]; then
          mkdir -p "$out/$(dirname "$t")"
          ln -s "${src}/$t" "$out/$t"
        fi
      done
    '';

  # Like lib.extendDerivation, but the result has *all* outputs of the
  # package: the built ones are the wrapper's, the others (dev, devdoc,
  # debug, ...) are inert mirrors of the original outputs (inertOutput), so
  # buildEnv's extraOutputsToInstall still finds their documentation,
  # headers and debug symbols, without the wrapper depending on them.
  mkResult =
    package: built: drv: passthru:
    let
      outs = outputsOf package;
      commonAttrs =
        drv
        // builtins.listToAttrs outputsList
        // {
          outputs = outs;
          all = map (x: x.value) outputsList;
        }
        // passthru;
      outAttr =
        o:
        if builtins.elem o built then
          commonAttrs
          // {
            inherit (drv.${o})
              type
              outputName
              drvPath
              outPath
              ;
            outputSpecified = true;
          }
        else
          inertOutput package o;
      outputsList = map (o: {
        name = o;
        value = outAttr o;
      }) outs;
    in
    commonAttrs
    // {
      inherit (drv) drvPath outPath;
    };

  # ---------------------------------------------------------------------
  # The wrapper derivation. `wrapFn` wraps propagated user-env packages.
  mkWrapper =
    cfg: wrapFn:
    {
      package,
      direct ? emptyEntry,
      force ? false,
      # the names whose entries `direct` holds when this is a passthru
      # variant with another name (rewrapVariant): its `flatnixVariant`
      variantOf ? [ ],
    }:
    let
      # `override`, `overrideAttrs` and `overrideDerivation` of the wrapper
      # (docs/configuration.md, "Packages from other options"): modules
      # such as Home Manager's and NixOS's programs.firefox call
      # `cfg.package.override`. Each overrides the original package and
      # wraps the result again, with the same settings, so a wrapper never
      # turns into the plain package. Never through `wrapFn`: what the
      # overridden package says about itself (flatnixSkip, its name) does
      # not unwrap it. `override` keeps the original's argument names
      # (lib.functionArgs), which modules read to choose what to pass.
      rewrap =
        p:
        mkWrapper cfg wrapFn {
          inherit direct force variantOf;
          package =
            if
              (package.outputSpecified or false) && !(p.outputSpecified or false) && p ? ${package.outputName}
            then
              p.${package.outputName}
            else
              p;
        };
      overriders =
        lib.optionalAttrs (package ? override) {
          override = lib.mirrorFunctionArgs package.override (a: rewrap (package.override a));
        }
        // lib.optionalAttrs (package ? overrideAttrs) {
          overrideAttrs = f: rewrap (package.overrideAttrs f);
        }
        // lib.optionalAttrs (package ? overrideDerivation) {
          overrideDerivation = f: rewrap (package.overrideDerivation f);
        };
      # The package's own passthru functions that make a variant of it
      # (`withAddons`, `withPackages`, ...: Home Manager's programs.anki
      # calls `cfg.package.withAddons`): a derivation they return is
      # wrapped the same way. Anything else they return is left as is.
      # Curried functions are followed to their last argument. Each value
      # is looked at only when it is used: a passthru attribute that throws
      # (a deprecated alias) does not break the wrapper.
      rewrapResults =
        f:
        lib.mirrorFunctionArgs f (
          a:
          let
            r = f a;
          in
          if lib.isDerivation r then
            rewrapVariant r
          else if lib.isFunction r then
            rewrapResults r
          else
            r
        );
      # A variant with another name (anki-with-addons) keeps the entry of
      # the original's name (apps.anki): otherwise its settings, narrowing
      # ones too, would not apply to it. It says which names' entries it
      # holds (`flatnixVariant`), so that genuineWrapper can make it again
      # and know it as this configuration's own. variantDirect makes the
      # same `direct` from those names: the two must stay in step.
      origEntry = normEntry ((cfg.overrides or { }).${lib.getName package} or emptyEntry);
      rewrapVariant =
        p:
        if lib.getName p == lib.getName package || origEntry == emptyEntry then
          rewrap p
        else
          mkWrapper cfg wrapFn {
            inherit force;
            package = p;
            direct = mergeEntry origEntry (normEntry direct);
            variantOf = variantOf ++ [ (lib.getName package) ];
          };
      passthruFns = lib.mapAttrs (_: v: if lib.isFunction v then rewrapResults v else v) (
        package.passthru or { }
      );
      oti = outputsToInstallOf package;
      built = builtOutputsOf package;
      propagated = map (p: {
        original = "${p}";
        wrapped = "${wrapFn p}";
      }) (builtins.filter lib.isDerivation (package.propagatedUserEnvPkgs or [ ]));
      spec = mkSpec cfg {
        inherit
          package
          direct
          force
          propagated
          ;
      };
      drv = derivation (
        {
          inherit (package) name;
          system = pkgs.stdenv.buildPlatform.system;
          # runs `flatnix-mkprofile wrap`, then the check of what it wrote
          builder = "${build-check}/bin/flatnix-checked-wrap";
          args = [
            "${mkprofile}/bin/flatnix-mkprofile"
            buildCheckFindings
          ];
          outputs = built;
          __structuredAttrs = true;
          allowSubstitutes = false;
          preferLocalBuild = true;
          exportReferencesGraph.closure =
            map (o: "${package.${o}}") oti
            ++ map toString closureRoots
            ++ fhsRoots cfg package
            ++ lib.optional (spec.zypak != null) spec.zypak.package;
          flatnix = spec;
        }
        // lib.optionalAttrs (package ? pname) { inherit (package) pname; }
        // lib.optionalAttrs (package ? version) { inherit (package) version; }
      );
      passthru =
        (package.passthru or { })
        // passthruFns
        // {
          unwrapped = package;
          flatnixWrapped = true;
          flatnixSpec = spec;
          # never the package's own (genuineWrapper)
          flatnixVariant =
            if variantOf == [ ] then
              null
            else
              {
                of = variantOf;
                inherit force;
              };
          meta = package.meta or { };
        }
        // overriders;
      wrapped = mkResult package built drv passthru;
    in
    if package.outputSpecified or false then wrapped.${package.outputName} else wrapped;

  # Single-argument wrap function for `apply = map (mkWrapFn cfg)`.
  mkWrapFn =
    cfg:
    let
      wrap =
        p:
        if evalSkipReason cfg p != null then
          p
        else
          mkWrapper cfg wrap {
            package = p;
            force = isForced cfg p;
          };
    in
    wrap;

  # `userLauncher = true` in the lib functions: the package is a launcher the
  # caller vouches for (as security.flatnix.userLaunchers does).
  userLauncherCfg =
    args:
    lib.optionalAttrs (args.userLauncher or false) {
      userLaunchers = {
        paths = [ (builtins.unsafeDiscardStringContext (toString args.package)) ];
        via = "userLauncher = true";
      };
    };

  # wrapPackage { package; appId; permissions; ... } (interfaces.md 4)
  wrapPackage =
    {
      package,
      appId ? null,
      permissions ? [ ],
      replacePermissions ? false,
      extraBinds ? [ ],
      environment ? { },
      envPassthrough ? [ ],
      spawn ? null,
      chromiumSandbox ? null,
      hostTheming ? null,
      x11 ? null,
      landlock ? null,
      ioUring ? null,
      dynamicLauncher ? false,
      allowUserNamespaces ? false,
      acknowledgedBroadGrants ? [ ],
      strictness ? null,
      ephemeral ? false,
      limits ? { },
      network ? null,
      audio ? null,
      notifyBlocked ? null,
      policy ? "strict",
      desktopComponents ? "sandboxed",
      force ? false,
      userLauncher ? false,
      overrides ? { },
      options ? { },
      hostClosures ? defaultHostClosures,
      tools ? { },
      chromiumSandboxDefaults ? { },
      fhs ? { },
      broadGrantsCheck ? "off",
      permissionOrigins ? false,
    }:
    let
      cfg = {
        inherit
          overrides
          policy
          desktopComponents
          options
          hostClosures
          tools
          fhs
          broadGrantsCheck
          permissionOrigins
          ;
        chromiumSandbox = chromiumSandboxDefaults;
      }
      // userLauncherCfg { inherit package userLauncher; };
    in
    mkWrapper cfg (mkWrapFn cfg) {
      inherit package force;
      direct = {
        inherit
          appId
          permissions
          replacePermissions
          extraBinds
          environment
          envPassthrough
          spawn
          chromiumSandbox
          hostTheming
          x11
          landlock
          ioUring
          dynamicLauncher
          allowUserNamespaces
          acknowledgedBroadGrants
          strictness
          ephemeral
          limits
          network
          audio
          notifyBlocked
          ;
        enable = true;
      };
    };

  # `flatnix run <installable>` (docs/security-tradeoffs/05, 5.7): a package
  # that a user runs imperatively, wrapped with the configuration's global
  # `settings` (lib/imperative-run.nix passes them) and nothing the package
  # controls:
  #   * every program is sandboxed (force): no exclude, desktop-component
  #     or system-component pass-through, the strict profile for what has
  #     no entry;
  #   * no `apps.<name>` entry applies (it would be chosen by the package's
  #     own pname);
  #   * the app ID is org.flatnix.run.<pname> (wrap.py imperative_run):
  #     never a Flathub match, alias or own ID from the package's files.
  #     `appId` (the user's --app-id) is an override, as apps.<name>.appId:
  #     with a Flathub entry its permissions apply.
  wrapImperative =
    {
      package,
      appId ? null,
      settings ? { },
    }:
    let
      cfg =
        builtins.intersectAttrs {
          chromiumSandbox = null;
          options = null;
          tools = null;
          hostClosures = null;
          fhs = null;
          broadGrantsCheck = null;
          strictness = null;
        } settings
        // {
          policy = "strict";
          overrides = { };
          useBuiltinExcludes = false;
          imperativeRun = true;
          origin.direct = "flatnix run --app-id";
        };
    in
    mkWrapper cfg (mkWrapFn cfg) {
      inherit package;
      force = true;
      direct = emptyEntry // {
        inherit appId;
      };
    };

  # Profile(s) only: $out/<appId>.profile.json, <appId>.closure, manifest.json.
  mkProfile =
    args@{ package, ... }:
    let
      cfg = {
        overrides = args.overrides or { };
        policy = args.policy or "strict";
        options = args.options or { };
        hostClosures = args.hostClosures or defaultHostClosures;
        tools = args.tools or { };
        desktopComponents = args.desktopComponents or "sandboxed";
        chromiumSandbox = args.chromiumSandboxDefaults or { };
        fhs = args.fhs or { };
        broadGrantsCheck = args.broadGrantsCheck or "off";
        permissionOrigins = args.permissionOrigins or false;
        origin.direct = "flatnix.lib.mkProfile";
      }
      // userLauncherCfg args;
      oti = outputsToInstallOf package;
      direct = {
        appId = args.appId or null;
        permissions = args.permissions or [ ];
        replacePermissions = args.replacePermissions or false;
        extraBinds = args.extraBinds or [ ];
        environment = args.environment or { };
        envPassthrough = args.envPassthrough or [ ];
        spawn = args.spawn or null;
        chromiumSandbox = args.chromiumSandbox or null;
        hostTheming = args.hostTheming or null;
        x11 = args.x11 or null;
        landlock = args.landlock or null;
        ioUring = args.ioUring or null;
        dynamicLauncher = args.dynamicLauncher or false;
        allowUserNamespaces = args.allowUserNamespaces or false;
        acknowledgedBroadGrants = args.acknowledgedBroadGrants or [ ];
        strictness = args.strictness or null;
        ephemeral = args.ephemeral or false;
        limits = args.limits or { };
        network = args.network or null;
        audio = args.audio or null;
        notifyBlocked = args.notifyBlocked or null;
        enable = true;
      };
      spec = mkSpec cfg {
        inherit package direct;
        force = args.force or false;
        mode = "profile";
      };
    in
    derivation {
      name = "flatnix-profile-${package.name}";
      system = pkgs.stdenv.buildPlatform.system;
      builder = "${mkprofile}/bin/flatnix-mkprofile";
      args = [ "wrap" ];
      __structuredAttrs = true;
      preferLocalBuild = true;
      allowSubstitutes = false;
      exportReferencesGraph.closure =
        map (o: "${package.${o}}") oti
        ++ map toString closureRoots
        ++ fhsRoots cfg package
        ++ lib.optional (spec.zypak != null) spec.zypak.package;
      flatnix = spec;
    };

  # Classification only (architecture.md 5.1/5.2): JSON with decision,
  # groups, app IDs and match methods. No outputs are wrapped.
  resolveAppId =
    args@{ package, ... }:
    let
      cfg = {
        overrides = args.overrides or { };
        policy = args.policy or "strict";
        desktopComponents = args.desktopComponents or "sandboxed";
        origin.direct = "flatnix.lib.resolveAppId";
      }
      // userLauncherCfg args;
    in
    pkgs.runCommand "flatnix-classify-${package.name}.json"
      {
        __structuredAttrs = true;
        preferLocalBuild = true;
        allowSubstitutes = false;
        flatnix = mkSpec cfg {
          inherit package;
          direct = emptyEntry // {
            appId = args.appId or null;
          };
          force = args.force or false;
          mode = "classify";
        };
      }
      ''
        ${mkprofile}/bin/flatnix-mkprofile classify > "$out"
      '';

  # Validate finish-args strings and return the parsed context layer (JSON).
  parseFinishArgs =
    args:
    pkgs.runCommand "flatnix-finish-args.json" { preferLocalBuild = true; } ''
      ${mkprofile}/bin/flatnix-mkprofile parse-finish-args -- ${lib.escapeShellArgs args} > "$out"
    '';

  # Report over a package list (module's system.build.flatnixReport).
  # `sections`: [ { label; report = <another report derivation>; } ], whose
  # report.txt and report.json are appended (the Home Manager users' reports
  # in the NixOS report).
  reportWithSections =
    cfg: packages: sections:
    let
      entry =
        p:
        let
          skip = evalSkipReason cfg p;
        in
        {
          name = p.name or (toString p);
          pname = if lib.isDerivation p then lib.getName p else null;
          evalReason = skip;
          # report CHECK (security-tradeoffs.md 5.6)
          selfOptOut = skip == "flatnixSkip" && isSelfOptOut cfg p;
          spec =
            if skip != null then
              null
            else
              mkSpec cfg {
                package = p;
                force = isForced cfg p;
                mode = "classify";
              };
        };
    in
    derivation {
      name = "flatnix-report";
      system = pkgs.stdenv.buildPlatform.system;
      builder = "${mkprofile}/bin/flatnix-mkprofile";
      args = [ "report" ];
      __structuredAttrs = true;
      preferLocalBuild = true;
      allowSubstitutes = false;
      # the references of the classified packages, for the checks that need
      # them (the session services of the packages an app links)
      exportReferencesGraph.closure = lib.concatMap (
        p: if (entry p).spec == null then [ ] else map (o: "${p.${o}}") (outputsToInstallOf p)
      ) packages;
      flatnix = {
        report = map entry packages;
        # { available; status; defaultAccess; } of the module (docs/spawn.md
        # 2.4, 5.1), or null
        spawn = cfg.spawn or null;
        # { landlockOldKernel; } of the NixOS module (modules/nixos.nix,
        # security-tradeoffs.md 1.2), or null
        host = cfg.host or null;
        # { active; } of the module's `flatpak` shim
        # (docs/security-tradeoffs.md 3.1), or null
        flatpakShim = cfg.flatpakShim or null;
        # { command; } when `flatnix cves` is installed (docs/cves.md), or
        # null: one report line, never the findings
        cves = cfg.cves or null;
        # options.runtimeOverrides (security-tradeoffs.md 4.7): a report NOTE
        inherit (defaultOptions // (cfg.options or { })) runtimeOverrides;
        # docs/updates.md 1: when the DB was generated; with the modules,
        # its age against the nixpkgs date (modules/wrap.nix databaseAge)
        database = {
          meta = "${database}/share/flatnix/flathub-permissions.meta.json";
          age = cfg.databaseAge or null;
        };
        sections = map (s: {
          inherit (s) label;
          path = "${s.report}";
        }) sections;
      }
      # { leftAlone; } with the modules' `onlyListedApps`: how many packages
      # are neither sandboxed nor in `packages`
      // lib.optionalAttrs (cfg ? onlyListedApps) { inherit (cfg) onlyListedApps; };
    };
  report = cfg: packages: reportWithSections cfg packages [ ];
in
{
  inherit
    wrapPackage
    wrapImperative
    mkWrapFn
    mkProfile
    resolveAppId
    parseFinishArgs
    report
    reportWithSections
    builtinExcludes
    evalSkipReason
    genuineWrapper
    isClaimedWrapper
    isSelfOptOut
    mkSpec
    defaultChromiumSandbox
    ;
  wrapPackages = cfg: map (mkWrapFn cfg);
  # Shared with ./wrapCli.nix (cli sandboxes).
  cliShared = {
    inherit
      defaultTools
      defaultHostClosures
      defaultOptions
      closureRoots
      flatpakArch
      bash
      coreutils
      xdgUtils
      ;
  };
}
