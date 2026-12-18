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
      [ "hostTheming" ]
      true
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
      "unsandboxed"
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
      [ "hostTheming" ]
      false
      "hostTheming"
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
    evalCheck "eval-option-plumbing" (json all.options);
}
