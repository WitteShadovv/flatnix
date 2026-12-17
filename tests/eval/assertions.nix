# SPDX-License-Identifier: GPL-3.0-or-later
#
# Negative evaluation checks for the module assertions. Imported by
# tests/flake-checks.nix.
#
#   eval-userns-assertions  user namespaces switched off (allowUserNamespaces,
#                           the two sysctls in every spelling) fail with a
#                           message naming the option; nothing when flatnix
#                           is off; a non-zero limit passes.
#   eval-tools-guard        tools.bwrap / tools.xdgDbusProxy outside a
#                           lexically clean store path (a setuid bwrap breaks
#                           invariant I4) fail, in NixOS and Home Manager,
#                           and `wrapPackage` throws with enable = false.
#   eval-app-option-types   bad values in an `apps.<name>` entry that no
#                           package uses, and in `cli.<name>`, fail the
#                           evaluation (the deepSeq assertion forces them).
{
  pkgs,
  mkSystem,
  hmStub,
  evalCheck,
}:
let
  inherit (pkgs) lib;

  failedMessages = cfg: map (a: a.message) (lib.filter (a: !a.assertion) cfg.assertions);
  flatnixFailed = cfg: lib.filter (lib.hasInfix "security.flatnix") (failedMessages cfg);
  showList = l: lib.concatStringsSep " | " l;
  drvOk = sys: (builtins.tryEval sys.config.system.build.toplevel.drvPath).success;
  # Home Manager has no toplevel: its assertions and packages instead
  hmOk =
    hm:
    (builtins.tryEval (
      builtins.deepSeq (map (a: a.assertion) hm.config.assertions) (
        builtins.deepSeq (map (p: p.drvPath) hm.config.home.packages) true
      )
    )).success
    && failedMessages hm.config == [ ];

  # ------------------------------------------------------------- userns
  # [ name, module, infix of the message ]
  usernsOff = [
    [
      "allowUserNamespaces = false"
      { security.allowUserNamespaces = false; }
      "security.allowUserNamespaces = false"
    ]
    [
      "user.max_user_namespaces = 0"
      { boot.kernel.sysctl."user.max_user_namespaces" = 0; }
      "user.max_user_namespaces"
    ]
    [
      "user.max_user_namespaces = \"0\""
      { boot.kernel.sysctl."user.max_user_namespaces" = "0"; }
      "user.max_user_namespaces"
    ]
    [
      "user.max_user_namespaces = false"
      { boot.kernel.sysctl."user.max_user_namespaces" = false; }
      "user.max_user_namespaces"
    ]
    [
      "kernel.unprivileged_userns_clone = 0"
      { boot.kernel.sysctl."kernel.unprivileged_userns_clone" = 0; }
      "kernel.unprivileged_userns_clone"
    ]
  ];
  usernsSys =
    enable: m:
    mkSystem {
      imports = [ m ];
      security.flatnix.enable = enable;
    };
  usernsMissed = lib.filter (
    c:
    !(lib.any (lib.hasInfix (builtins.elemAt c 2)) (
      flatnixFailed (usernsSys true (builtins.elemAt c 1)).config
    ))
  ) usernsOff;
  usernsWhenOff = lib.concatMap (
    c: flatnixFailed (usernsSys false (builtins.elemAt c 1)).config
  ) usernsOff;
  usernsLimit =
    flatnixFailed
      (usernsSys true { boot.kernel.sysctl."user.max_user_namespaces" = 100; }).config;

  # -------------------------------------------------------------- tools
  badTools = [
    { bwrap = "/run/wrappers/bin/bwrap"; }
    { bwrap = "/nix/store/abc/../../run/wrappers/bin/bwrap"; }
    { bwrap = "/nix/store/x/./bin/bwrap"; }
    { bwrap = "bwrap"; }
    { xdgDbusProxy = "/usr/bin/xdg-dbus-proxy"; }
  ];
  goodTools = {
    bwrap = "${pkgs.bubblewrap}/bin/bwrap";
  };
  i4 = msgs: lib.any (lib.hasInfix "I4") msgs;
  toolsSys =
    enable: tools:
    mkSystem {
      security.flatnix = {
        inherit enable tools;
      };
    };
  toolsHm =
    tools:
    hmStub.extendModules {
      modules = [ { security.flatnix = { inherit tools; }; } ];
    };
  wrapOk = cfg: (builtins.tryEval (cfg.security.flatnix.wrapPackage pkgs.swayimg).drvPath).success;
  toolsMissedNixos = lib.filter (t: !(i4 (failedMessages (toolsSys true t).config))) badTools;
  toolsMissedHm = lib.filter (t: !(i4 (failedMessages (toolsHm t).config))) badTools;
  toolsWrapOff = lib.filter (t: wrapOk (toolsSys false t).config) badTools;
  toolsWrapHm = lib.filter (t: wrapOk (toolsHm t).config) badTools;

  # -------------------------------------------------------- app options
  long = lib.concatStrings (lib.genList (_: "a") 250);
  badApps = [
    { permissions = [ "--env-fd=3" ]; }
    { appId = "org.x"; }
    { appId = "1org.x.y"; }
    { appId = "org.example.${long}"; }
    { environment."A=B" = "x"; }
    { environment."A\nB" = "x"; }
    { envPassthrough = [ "1BAD" ]; }
    { extraBinds = [ { src = "relative"; } ]; }
    {
      extraBinds = [
        {
          src = "/x";
          mode = "rwx";
        }
      ];
    }
  ];
  goodApp = {
    appId = "org.example.Valid";
    permissions = [ "--share=network" ];
    environment.A = "x";
    envPassthrough = [ "GOOD_1" ];
    extraBinds = [
      {
        src = "/run/media";
        mode = "ro";
      }
    ];
  };
  tool = pkgs.writeShellScriptBin "flatnix-evaltool" "echo tool";
  badCli = [
    { env."A=B" = "x"; }
    { env."A\nB" = "x"; }
    { envPassthrough = [ "1BAD" ]; }
    {
      package = tool;
      programs = [ ".hidden" ];
    }
  ];
  goodCli = {
    package = tool;
    programs = [ "flatnix-evaltool" ];
    env.A = "x";
    envPassthrough = [ "GOOD_1" ];
  };
  appSys =
    entry:
    mkSystem {
      security.flatnix = {
        enable = true;
        apps.nothere = entry;
      };
    };
  appHm = entry: hmStub.extendModules { modules = [ { security.flatnix.apps.nothere = entry; } ]; };
  cliSys =
    entry:
    mkSystem {
      security.flatnix = {
        enable = true;
        cli.nothere = entry;
      };
    };
  cliHm = entry: hmStub.extendModules { modules = [ { security.flatnix.cli.nothere = entry; } ]; };
  appsAcceptedNixos = lib.filter (e: drvOk (appSys e)) badApps;
  appsAcceptedHm = lib.filter (e: hmOk (appHm e)) badApps;
  cliAcceptedNixos = lib.filter (e: drvOk (cliSys e)) badCli;
  cliAcceptedHm = lib.filter (e: hmOk (cliHm e)) badCli;
  json = builtins.toJSON;
in
{
  eval-userns-assertions =
    assert lib.assertMsg (usernsMissed == [ ])
      "eval-userns-assertions: no assertion naming the option for: ${showList (map builtins.head usernsMissed)}";
    assert lib.assertMsg (
      usernsWhenOff == [ ]
    ) "eval-userns-assertions: flatnix assertions with enable = false: ${showList usernsWhenOff}";
    assert lib.assertMsg (
      usernsLimit == [ ]
    ) "eval-userns-assertions: max_user_namespaces = 100 fails: ${showList usernsLimit}";
    evalCheck "eval-userns-assertions" (json (map builtins.head usernsOff));

  eval-tools-guard =
    assert lib.assertMsg (
      toolsMissedNixos == [ ]
    ) "eval-tools-guard: NixOS accepts ${json toolsMissedNixos}";
    assert lib.assertMsg (
      toolsMissedHm == [ ]
    ) "eval-tools-guard: Home Manager accepts ${json toolsMissedHm}";
    assert lib.assertMsg (
      toolsWrapOff == [ ]
    ) "eval-tools-guard: wrapPackage with enable = false builds with ${json toolsWrapOff}";
    assert lib.assertMsg (
      toolsWrapHm == [ ]
    ) "eval-tools-guard: Home Manager wrapPackage builds with ${json toolsWrapHm}";
    assert lib.assertMsg (failedMessages (toolsSys true goodTools).config == [ ])
      "eval-tools-guard: a store bwrap fails: ${showList (failedMessages (toolsSys true goodTools).config)}";
    assert lib.assertMsg (
      failedMessages (toolsHm goodTools).config == [ ]
    ) "eval-tools-guard: a store bwrap fails in Home Manager";
    assert lib.assertMsg (wrapOk (toolsSys false goodTools)
      .config) "eval-tools-guard: wrapPackage with a store bwrap fails";
    evalCheck "eval-tools-guard" (json badTools);

  eval-app-option-types =
    assert lib.assertMsg (
      appsAcceptedNixos == [ ]
    ) "eval-app-option-types: NixOS accepts apps.nothere = ${json appsAcceptedNixos}";
    assert lib.assertMsg (
      appsAcceptedHm == [ ]
    ) "eval-app-option-types: Home Manager accepts apps.nothere = ${json appsAcceptedHm}";
    assert lib.assertMsg (
      cliAcceptedNixos == [ ]
    ) "eval-app-option-types: NixOS accepts cli.nothere = ${json cliAcceptedNixos}";
    assert lib.assertMsg (
      cliAcceptedHm == [ ]
    ) "eval-app-option-types: Home Manager accepts cli.nothere = ${json cliAcceptedHm}";
    assert lib.assertMsg (drvOk (appSys goodApp)) "eval-app-option-types: a valid apps entry fails";
    assert lib.assertMsg (hmOk (
      appHm goodApp
    )) "eval-app-option-types: a valid apps entry fails in Home Manager";
    assert lib.assertMsg (drvOk (cliSys goodCli)) "eval-app-option-types: a valid cli entry fails";
    assert lib.assertMsg (hmOk (
      cliHm goodCli
    )) "eval-app-option-types: a valid cli entry fails in Home Manager";
    evalCheck "eval-app-option-types" (json (map builtins.attrNames badApps));
}
