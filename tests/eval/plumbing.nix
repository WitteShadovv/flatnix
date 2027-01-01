# SPDX-License-Identifier: GPL-3.0-or-later
#
# eval-option-plumbing: the security defaults of the module options (a
# snapshot: changing one must be a deliberate edit here), and each global
# option reaching the field of the wrapper spec it is meant for
# (modules/wrap.nix maps them by hand). Every option is flipped on its own,
# so two fields swapped in the mapping (documentPortal/a11yBus) fail.
# Imported by tests/flake-checks.nix.
{
  pkgs,
  mkSystem,
  enabled,
  evalCheck,
}:
let
  inherit (pkgs) lib;

  opts = enabled.options.security.flatnix;
  defaultOf = path: (lib.getAttrFromPath path opts).default;
  # [ option path, its security default ]
  defaults = [
    [
      [ "enable" ]
      false
    ]
    [
      [ "onlyListedApps" ]
      false
    ]
    [
      [
        "hardening"
        "readOnlyRoot"
      ]
      true
    ]
    [
      [
        "hardening"
        "ioUring"
      ]
      "allow"
    ]
    [
      [
        "wayland"
        "securityContext"
      ]
      "auto"
    ]
    [
      [ "x11" ]
      "wayland-preferred"
    ]
    [
      [ "landlock" ]
      "auto"
    ]
    [
      [ "systemdScope" ]
      true
    ]
    [
      [ "a11yBus" ]
      true
    ]
    [
      [ "documentPortal" ]
      true
    ]
    [
      [ "runtimeOverrides" ]
      false
    ]
    [
      [
        "dconf"
        "enable"
      ]
      false
    ]
    [
      [ "hostTheming" ]
      true
    ]
    [
      [ "notifyBlocked" ]
      false
    ]
    [
      [ "hostClosureFallback" ]
      "nix-store"
    ]
    [
      [
        "spawn"
        "defaultAccess"
      ]
      "none"
    ]
    [
      [
        "spawn"
        "interceptFlatpakPortal"
      ]
      false
    ]
    [
      [
        "spawn"
        "realFlatpak"
      ]
      null
    ]
    [
      [ "defaultPolicy" ]
      "strict"
    ]
    [
      [ "desktopComponents" ]
      "sandboxed"
    ]
    [
      [ "useBuiltinExcludes" ]
      true
    ]
    [
      [
        "fhs"
        "enable"
      ]
      true
    ]
    [
      [
        "fhs"
        "x11"
      ]
      "policy"
    ]
    [
      [ "wrapServicePackages" ]
      true
    ]
    [
      [ "wrapSystemdPackages" ]
      true
    ]
    [
      [
        "chromiumSandbox"
        "browsers"
      ]
      null
    ]
    [
      [
        "chromiumSandbox"
        "electron"
      ]
      null
    ]
    [
      [ "broadGrantsCheck" ]
      "off"
    ]
    [
      [ "strictness" ]
      "flathub"
    ]
    [
      [ "permissionOrigins" ]
      false
    ]
    [
      [ "exclude" ]
      [ ]
    ]
    [
      [ "extraPackagesToWrap" ]
      [ ]
    ]
    [
      [ "apps" ]
      { }
    ]
  ];
  badDefaults = lib.filter (d: defaultOf (builtins.head d) != builtins.elemAt d 1) defaults;

  appOpts = opts.apps.type.getSubOptions [ ];
  appDefaults = {
    appId = null;
    enable = true;
    permissions = [ ];
    replacePermissions = false;
    extraBinds = [ ];
    environment = { };
    envPassthrough = [ ];
    spawn = null;
    chromiumSandbox = null;
    hostTheming = null;
    x11 = null;
    landlock = null;
    ioUring = null;
    dynamicLauncher = false;
    allowUserNamespaces = false;
    acknowledgedBroadGrants = [ ];
    strictness = null;
    ephemeral = false;
    limits = { };
    network = null;
    audio = null;
    notifyBlocked = null;
  };
  badAppDefaults = lib.filterAttrs (n: v: appOpts.${n}.default != v) appDefaults;
  bindOpts = appOpts.extraBinds.type.nestedTypes.elemType.getSubOptions [ ];
  bindDefaults = {
    dest = null;
    mode = "ro";
    optional = false;
    create = false;
  };
  badBindDefaults = lib.filterAttrs (n: v: bindOpts.${n}.default != v) bindDefaults;

  # ------------------------------------------- the tables of the options
  # An option of an entry stands in the module, in lib/app-options.nix, in
  # the arguments of wrapPackage and in the builder's APP_OPTIONS. All of
  # them must have it.
  appOptions = import ../../lib/app-options.nix { inherit lib; };
  flatnixLib = import ../../lib { inherit pkgs; };
  # APP_OPTIONS (wrap.py, read as text without its comments): the text of
  # each row by name
  builderRows =
    let
      parts = lib.pipe ../../lib/mkprofile/flatnix_mkprofile/wrap.py [
        builtins.readFile
        (lib.splitString "\nAPP_OPTIONS = {\n")
        lib.last
        (lib.splitString "\n}\n")
        builtins.head
        (lib.splitString "\n")
        (lib.filter (line: builtins.match " *#.*" line == null))
        (lib.concatMapStrings (line: "\n" + line))
        (builtins.split "\n    \"([A-Za-z0-9]+)\": AppOption")
      ];
      names = lib.concatLists (lib.filter builtins.isList parts);
      rows = builtins.tail (lib.filter builtins.isString parts);
    in
    lib.listToAttrs (lib.zipListsWith lib.nameValuePair names rows);
  appOptionNames = {
    library = lib.attrNames appOptions;
    wrapPackage = lib.intersectLists (
      [ "enable" ] ++ lib.attrNames (lib.functionArgs flatnixLib.wrapPackage)
    ) (lib.attrNames appOptions);
    builder = lib.attrNames builderRows;
    # below, with another value than the default
    entry1 = lib.attrNames (
      lib.filterAttrs (n: v: n == "enable" || v != appOptions.${n}.default or null) (
        entry1 // { enable = true; }
      )
    );
    entry2 = lib.attrNames (entry2 // { enable = true; });
  };
  moduleNames = lib.attrNames (removeAttrs appOpts [ "_module" ]);
  otherNames = lib.filterAttrs (_: names: names != moduleNames) appOptionNames;
  otherDefaults = lib.filter (n: appOpts.${n}.default != appOptions.${n}.default) moduleNames;
  # Options that the module also has for all apps, by the same name: the
  # builder's row must read that value, and `flips` below must show that
  # modules/wrap.nix passes it on. Else setting it does nothing.
  globalNames = map (o: lib.last o.loc) (lib.collect lib.isOption (removeAttrs opts [ "apps" ]));
  lostGlobals = lib.filter (
    n:
    let
      has = text: lib.hasInfix text builderRows.${n};
    in
    !(
      has "method="
      || has "for_all=\"spec\""
      || has "for_all=\"options\"" && lib.any (f: builtins.elemAt f 2 == n) flips
    )
  ) (lib.intersectLists moduleNames globalNames);

  # How the library merges the configuration's entry with its arguments, and
  # what the builder gets of an entry
  entryOf =
    entry: args:
    (flatnixLib.wrapPackage (
      {
        package = pkgs.swayimg;
        overrides.swayimg = entry;
      }
      // args
    )).flatnixSpec.overrides.swayimg;
  bind = src: {
    inherit src;
    dest = src;
    mode = "ro";
    optional = false;
    create = false;
  };
  entry1 = {
    appId = "org.example.One";
    permissions = [ "--share=network" ];
    replacePermissions = true;
    extraBinds = [ (bind "/srv/1") ];
    environment = {
      A = "1";
      B = "1";
    };
    envPassthrough = [
      "A"
      "B"
    ];
    spawn = "all";
    chromiumSandbox = "disabled";
    hostTheming = true;
    x11 = "deny";
    landlock = "off";
    ioUring = "deny";
    dynamicLauncher = true;
    allowUserNamespaces = true;
    acknowledgedBroadGrants = [ "home" ];
    strictness = "narrowed";
    ephemeral = true;
    limits = {
      memoryMax = "1G";
      tasksMax = 1;
    };
    network = "no-lan";
    audio = "playback-only";
    notifyBlocked = true;
  };
  entry2 = {
    appId = "org.example.Two";
    permissions = [ "--socket=x11" ];
    replacePermissions = false;
    extraBinds = [ (bind "/srv/2") ];
    environment.B = "2";
    envPassthrough = [
      "B"
      "C"
    ];
    spawn = "none";
    chromiumSandbox = "zypak";
    hostTheming = false;
    x11 = "flatpak";
    landlock = "auto";
    ioUring = "allow";
    dynamicLauncher = false;
    allowUserNamespaces = false;
    acknowledgedBroadGrants = [
      "home"
      "host"
    ];
    strictness = "flathub";
    ephemeral = false;
    limits.tasksMax = 2;
    network = "host";
    audio = "full";
    notifyBlocked = false;
  };
  mergedEntries = entry2 // {
    enable = true;
    permissions = entry1.permissions ++ entry2.permissions;
    replacePermissions = true;
    extraBinds = entry1.extraBinds ++ entry2.extraBinds;
    environment = {
      A = "1";
      B = "2";
    };
    envPassthrough = [
      "A"
      "B"
      "C"
    ];
    dynamicLauncher = true;
    allowUserNamespaces = true;
    ephemeral = true;
    limits = {
      memoryMax = "1G";
      tasksMax = 2;
    };
  };
  # `enable = false` in one of two entries stays
  enabledBy = appOptions.enable.merge;
  enableMerges =
    enabledBy true true && !(enabledBy true false || enabledBy false true || enabledBy false false);
  # What every entry carries. A newer option is there only when it is set,
  # or each new option would rebuild every wrapper that has an entry.
  smallEntry = {
    appId = null;
    enable = true;
    permissions = [ ];
    replacePermissions = false;
    extraBinds = [ ];
    environment = { };
    envPassthrough = [ ];
    spawn = null;
    chromiumSandbox = null;
    hostTheming = null;
    x11 = "deny";
    landlock = null;
    ioUring = null;
    dynamicLauncher = false;
    allowUserNamespaces = false;
  };

  # ------------------------------------------------------------ plumbing
  specOf = sys: (sys.config.security.flatnix.wrapPackage pkgs.swayimg).flatnixSpec.profileDefaults;
  base = (specOf enabled).options;
  expectedBase = {
    readOnlyRoot = true;
    waylandSecurityContext = "auto";
    systemdScope = true;
    documentPortal = true;
    a11yBus = true;
    runtimeOverrides = false;
    hostTheming = true;
    x11 = "wayland-preferred";
    landlock = "auto";
    ioUring = "allow";
    spawn = "none";
    dconf = false;
    extraEnvPassthrough = [ ];
  };
  # [ option path, non-default value, field of profileDefaults.options ]
  flips = [
    [
      [
        "hardening"
        "readOnlyRoot"
      ]
      false
      "readOnlyRoot"
    ]
    [
      [
        "wayland"
        "securityContext"
      ]
      "require"
      "waylandSecurityContext"
    ]
    [
      [ "systemdScope" ]
      false
      "systemdScope"
    ]
    [
      [ "documentPortal" ]
      false
      "documentPortal"
    ]
    [
      [ "a11yBus" ]
      false
      "a11yBus"
    ]
    [
      [ "runtimeOverrides" ]
      true
      "runtimeOverrides"
    ]
    [
      [
        "dconf"
        "enable"
      ]
      true
      "dconf"
    ]
    [
      [ "hostTheming" ]
      false
      "hostTheming"
    ]
    # absent from the default options (no wrapper changes); on only when set
    [
      [ "notifyBlocked" ]
      true
      "notifyBlocked"
    ]
    [
      [ "x11" ]
      "deny"
      "x11"
    ]
    [
      [ "landlock" ]
      "require"
      "landlock"
    ]
    [
      [
        "hardening"
        "ioUring"
      ]
      "deny"
      "ioUring"
    ]
    [
      [
        "spawn"
        "defaultAccess"
      ]
      "sandbox"
      "spawn"
    ]
  ];
  sysWith =
    settings:
    mkSystem {
      security.flatnix = lib.foldl' lib.recursiveUpdate { enable = true; } settings;
    };
  setting = f: lib.setAttrByPath (builtins.head f) (builtins.elemAt f 1);
  flipped = f: (specOf (sysWith [ (setting f) ])).options;
  wrongFlips = lib.filter (
    f: flipped f != base // { ${builtins.elemAt f 2} = builtins.elemAt f 1; }
  ) flips;
  all = specOf (sysWith (map setting flips ++ [ { hostClosureFallback = "none"; } ]));
  expectedAll =
    expectedBase
    // lib.listToAttrs (map (f: lib.nameValuePair (builtins.elemAt f 2) (builtins.elemAt f 1)) flips);
  json = builtins.toJSON;

  # apps.<name>.ephemeral and apps.<name>.limits (docs/configuration.md):
  # absent from the spec by default (no wrapper is rebuilt), and only the
  # fields that are set reach the app's spec entry
  specFull = sys: (sys.config.security.flatnix.wrapPackage pkgs.swayimg).flatnixSpec;
  defaultEntry = (specFull enabled).overrides.swayimg or { };
  limitedSys = sysWith [
    {
      apps.swayimg = {
        ephemeral = true;
        limits = {
          memoryMax = "2G";
          tasksMax = 256;
        };
      };
    }
  ];
  limitedEntry = (specFull limitedSys).overrides.swayimg;
  # an entry that sets something else does not carry them either
  otherEntry = (specFull (sysWith [ { apps.swayimg.x11 = "deny"; } ])).overrides.swayimg;

  # fhs.x11 (docs/security-tradeoffs.md 2.4) reaches an FHS package's
  # fhsEnv, and only when it is not the default (no wrapper is rebuilt)
  fhsPlumb = pkgs.buildFHSEnv {
    name = "flatnix-plumbing-fhs";
    runScript = "true";
  };
  fhsEnvOf = sys: (sys.config.security.flatnix.wrapPackage fhsPlumb).flatnixSpec.fhsEnv;
  fhsDefault = fhsEnvOf enabled;
  fhsDeclared = fhsEnvOf (sysWith [ { fhs.x11 = "declared"; } ]);
  # apps.<name>.network (docs/configuration.md, "Network control"): neither
  # the entry nor pasta in a default spec; both once an entry sets it
  networkSpec = specFull (sysWith [ { apps.swayimg.network = "no-lan"; } ]);
  # apps.<name>.audio (docs/configuration.md, "Audio: playback only"):
  # neither the entry nor the playback-only server by default; both once an
  # entry sets "playback-only"
  audioSys = sysWith [ { apps.swayimg.audio = "playback-only"; } ];
  audioSpec = specFull audioSys;
  playbackServer =
    sys:
    let
      c = sys.config;
    in
    {
      service = c.systemd.user.services ? flatnix-pulse-playback;
      socket = c.systemd.user.sockets ? flatnix-pulse-playback;
      wireplumber = c.services.pipewire.wireplumber.extraConfig ? "90-flatnix-playback-only";
    };
  # permissionOrigins (docs/configuration.md, "Where a permission comes
  # from"): absent from the spec by default (no wrapper is rebuilt)
  originsSpec = specFull (sysWith [ { permissionOrigins = true; } ]);
  # apps.<name>.notifyBlocked (docs/configuration.md, "Notifications for
  # refused D-Bus names"): absent while null
  notifySys = sysWith [ { apps.swayimg.notifyBlocked = true; } ];
  notifyEntry = (specFull notifySys).overrides.swayimg;
in
{
  eval-option-plumbing =
    assert lib.assertMsg (badDefaults == [ ])
      "eval-option-plumbing: security defaults changed: ${
        json (
          map (d: [
            (builtins.head d)
            (defaultOf (builtins.head d))
          ]) badDefaults
        )
      }";
    assert lib.assertMsg (
      badAppDefaults == { }
    ) "eval-option-plumbing: apps.<name> defaults changed: ${json (builtins.attrNames badAppDefaults)}";
    assert lib.assertMsg (otherNames == { })
      "eval-option-plumbing: options of apps.<name> that one of the places lacks or has alone: ${
        json (
          lib.mapAttrs (_: names: {
            missing = lib.subtractLists names moduleNames;
            unknown = lib.subtractLists moduleNames names;
          }) otherNames
        )
      } (CONTRIBUTING.md, \"Adding a per-app option\")";
    assert lib.assertMsg (lostGlobals == [ ])
      "eval-option-plumbing: options for all apps that the builder does not read (for_all in APP_OPTIONS) or that `flips` lacks: ${json lostGlobals} (CONTRIBUTING.md, \"Adding a per-app option\")";
    assert lib.assertMsg (
      otherDefaults == [ ]
    ) "eval-option-plumbing: other defaults in lib/app-options.nix: ${json otherDefaults}";
    assert lib.assertMsg (
      entryOf entry1 entry2 == mergedEntries
    ) "eval-option-plumbing: an entry with wrapPackage arguments: ${json (entryOf entry1 entry2)}";
    assert lib.assertMsg enableMerges
      "eval-option-plumbing: enable = false in one of two entries is lost";
    assert lib.assertMsg (
      entryOf entry1 { } == entry1 // { enable = true; }
    ) "eval-option-plumbing: an entry without arguments: ${json (entryOf entry1 { })}";
    assert lib.assertMsg (
      entryOf { } { x11 = "deny"; } == smallEntry
    ) "eval-option-plumbing: a new option in every entry: ${json (entryOf { } { x11 = "deny"; })}";
    assert lib.assertMsg (
      badBindDefaults == { }
    ) "eval-option-plumbing: extraBinds defaults changed: ${json (builtins.attrNames badBindDefaults)}";
    assert lib.assertMsg (
      base == expectedBase
    ) "eval-option-plumbing: default spec options ${json base}";
    assert lib.assertMsg (wrongFlips == [ ])
      "eval-option-plumbing: options that do not reach their own field: ${
        lib.concatMapStringsSep "; " (f: "${json (builtins.head f)} -> ${json (flipped f)}") wrongFlips
      }";
    assert lib.assertMsg (
      all.options == expectedAll
    ) "eval-option-plumbing: all options flipped: ${json all.options}";
    assert lib.assertMsg (
      all.hostClosures == {
        index = [ "/etc/flatnix/host.json" ];
        fallback = "none";
      }
    ) "eval-option-plumbing: hostClosures ${json all.hostClosures}";
    assert lib.assertMsg (
      (specOf enabled).hostClosures.fallback == "nix-store"
    ) "eval-option-plumbing: default hostClosures.fallback";
    assert lib.assertMsg (
      !(defaultEntry ? ephemeral || defaultEntry ? limits)
      && !(otherEntry ? ephemeral || otherEntry ? limits)
    ) "eval-option-plumbing: ephemeral or limits in a default spec entry: ${json otherEntry}";
    assert lib.assertMsg (
      limitedEntry.ephemeral or null == true
      &&
        limitedEntry.limits or null == {
          memoryMax = "2G";
          tasksMax = 256;
        }
    ) "eval-option-plumbing: ephemeral or limits do not reach the spec: ${json limitedEntry}";
    assert lib.assertMsg (
      (specFull enabled).profileDefaults.options == (specFull limitedSys).profileDefaults.options
    ) "eval-option-plumbing: per-app ephemeral or limits changed the global options";
    assert lib.assertMsg (!(fhsDefault ? x11) && fhsDeclared.x11 or null == "declared")
      "eval-option-plumbing: fhs.x11 does not reach fhsEnv: ${json (fhsDefault.x11 or null)} ${json (fhsDeclared.x11 or null)}";
    assert lib.assertMsg (
      !(defaultEntry ? network || otherEntry ? network)
      && !((specFull enabled) ? pasta)
      && !((specFull limitedSys) ? pasta)
    ) "eval-option-plumbing: network or pasta in a default spec: ${json otherEntry}";
    assert lib.assertMsg (
      networkSpec.overrides.swayimg.network or null == "no-lan"
      && lib.hasSuffix "/bin/pasta" (networkSpec.pasta or "")
    ) "eval-option-plumbing: network does not reach the spec: ${json networkSpec.overrides.swayimg}";
    assert lib.assertMsg (
      !(defaultEntry ? audio || otherEntry ? audio)
      &&
        playbackServer enabled == {
          service = false;
          socket = false;
          wireplumber = false;
        }
    ) "eval-option-plumbing: audio or the playback-only server in a default configuration";
    assert lib.assertMsg
      (
        audioSpec.overrides.swayimg.audio or null == "playback-only"
        && audioSpec.profileDefaults.options == (specFull enabled).profileDefaults.options
        &&
          playbackServer audioSys == {
            service = true;
            socket = true;
            wireplumber = true;
          }
      )
      "eval-option-plumbing: audio does not reach the spec or the server: ${json audioSpec.overrides.swayimg}";
    assert lib.assertMsg (
      !((specFull enabled) ? permissionOrigins) && originsSpec.permissionOrigins or null == true
    ) "eval-option-plumbing: permissionOrigins is in the default spec or does not reach it";
    assert lib.assertMsg (
      !(defaultEntry ? notifyBlocked || otherEntry ? notifyBlocked || base ? notifyBlocked)
    ) "eval-option-plumbing: notifyBlocked in a default spec: ${json otherEntry}";
    assert lib.assertMsg (
      notifyEntry.notifyBlocked or null == true
      && (specFull notifySys).profileDefaults.options == (specFull enabled).profileDefaults.options
    ) "eval-option-plumbing: apps.<name>.notifyBlocked does not reach the spec: ${json notifyEntry}";
    evalCheck "eval-option-plumbing" (json all.options);
}
