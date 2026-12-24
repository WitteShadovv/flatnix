# SPDX-License-Identifier: GPL-3.0-or-later
#
# Checks with the real Home Manager (imported by tests/home-manager.nix):
#
#   eval-app-id-programs   one package per app ID (docs/architecture.md 6.15,
#                          docs/troubleshooting.md "Two packages with one app
#                          ID") for the most common case: a `programs.<name>`
#                          option that installs a build of its own next to the
#                          plain package in the list. NixOS's programs.firefox
#                          with pkgs.firefox in environment.systemPackages,
#                          Home Manager's programs.chromium (with
#                          commandLineArgs) with pkgs.chromium in
#                          home.packages (inside NixOS, and standalone),
#                          and in a user's list inside NixOS (one in
#                          users.users.alice.packages) fail the evaluation: the
#                          message names both builds by store path, marks
#                          the one the option installs and names the option
#                          and its `package`. The option alone, an option
#                          that installs the plain package itself
#                          (programs.thunderbird), and an app left
#                          unsandboxed by its app ID do not.
{
  pkgs,
  self,
  nixpkgs,
  home-manager,
  evalCheck,
}:
let
  inherit (pkgs) lib;

  hmWith =
    extra:
    (home-manager.lib.homeManagerConfiguration {
      inherit pkgs;
      modules = [
        self.homeManagerModules.default
        {
          home = {
            username = "alice";
            homeDirectory = "/home/alice";
            stateVersion = "26.05";
            enableNixpkgsReleaseCheck = false;
          };
          security.flatnix.enable = true;
        }
        extra
      ];
    }).config;
  nixosWith =
    extra:
    (nixpkgs.lib.nixosSystem {
      modules = [
        (import ../shared-pkgs.nix pkgs)
        self.nixosModules.default
        home-manager.nixosModules.home-manager
        {
          boot.isContainer = true;
          networking.hostName = "flatnix-app-id-programs";
          system.stateVersion = "26.05";
          xdg.portal = {
            enable = true;
            extraPortals = [ pkgs.xdg-desktop-portal-gtk ];
            config.common.default = "gtk";
          };
          users.users.alice.isNormalUser = true;
          security.flatnix.enable = true;
          home-manager = {
            useUserPackages = true;
            useGlobalPkgs = true;
            users.alice.home = {
              stateVersion = "26.05";
              enableNixpkgsReleaseCheck = false;
            };
          };
        }
        extra
      ];
    }).config;

  failed = c: map (a: a.message) (lib.filter (a: !a.assertion) c.assertions);
  clashes = c: lib.filter (lib.hasInfix "more than one build of") (failed c);
  show = l: lib.concatStringsSep " | " l;
  # the one message, or "" without one
  one =
    c:
    let
      ms = clashes c;
    in
    assert lib.assertMsg (builtins.length ms <= 1) "more than one message: ${show ms}";
    if ms == [ ] then "" else builtins.head ms;
  path = p: builtins.unsafeDiscardStringContext (toString p);

  firefoxPolicies = {
    programs.firefox = {
      enable = true;
      policies.DisableTelemetry = true;
    };
  };
  firefoxTwice = nixosWith {
    imports = [ firefoxPolicies ];
    environment.systemPackages = [ pkgs.firefox ];
  };
  firefoxMsg = one firefoxTwice;
  firefoxFinal = firefoxTwice.programs.firefox.finalPackage;

  chromiumArgs = {
    programs.chromium = {
      enable = true;
      commandLineArgs = [ "--enable-features=WebUIDarkMode" ];
    };
  };
  # Home Manager's own list (home.packages), inside NixOS: a standalone
  # Home Manager throws on a failed assertion before its messages can be
  # read, NixOS lists them with the user's name
  chromiumTwice = nixosWith {
    home-manager.users.alice = {
      imports = [ chromiumArgs ];
      home.packages = [ pkgs.chromium ];
    };
  };
  chromiumMsg = one chromiumTwice;
  chromiumFinal = chromiumTwice.home-manager.users.alice.programs.chromium.finalPackage;
  # inside NixOS: Home Manager's build in home.packages, the plain one in
  # users.users.alice.packages (one list, as in the app index)
  chromiumUser = nixosWith {
    users.users.alice.packages = [ pkgs.chromium ];
    home-manager.users.alice = chromiumArgs;
  };
  # standalone: only that it fails
  chromiumStandalone =
    builtins.tryEval
      (hmWith {
        imports = [ chromiumArgs ];
        home.packages = [ pkgs.chromium ];
      }).home.packages;
  chromiumUserMsg = one chromiumUser;

  notClashes = {
    "programs.firefox alone" = nixosWith firefoxPolicies;
    "programs.thunderbird with pkgs.thunderbird (one build)" = nixosWith {
      programs.thunderbird.enable = true;
      environment.systemPackages = [ pkgs.thunderbird ];
    };
    "unsandboxed by app ID" = nixosWith {
      imports = [ firefoxPolicies ];
      environment.systemPackages = [ pkgs.firefox ];
      security.flatnix.apps."org.mozilla.firefox".enable = false;
    };
  };
  hmNotClash = hmWith chromiumArgs;
  hmNotClashNixos = nixosWith { home-manager.users.alice = chromiumArgs; };
in
{
  eval-app-id-programs =
    assert lib.assertMsg (
      lib.hasInfix "environment.systemPackages has more than one build of firefox" firefoxMsg
      && lib.hasInfix "${path pkgs.firefox}\n" firefoxMsg
      && lib.hasInfix "${path firefoxFinal}, installed by programs.firefox.enable" firefoxMsg
      && lib.hasInfix "set programs.firefox.package to that build" firefoxMsg
      && lib.hasInfix "remove firefox from environment.systemPackages" firefoxMsg
      && path pkgs.firefox != path firefoxFinal
    ) "eval-app-id-programs: programs.firefox and pkgs.firefox: ${firefoxMsg}";
    assert lib.assertMsg (
      !(builtins.tryEval firefoxTwice.system.build.toplevel.drvPath).success
    ) "eval-app-id-programs: the system with two builds of firefox evaluates";
    assert lib.assertMsg (
      lib.hasInfix "home.packages has more than one build of chromium" chromiumMsg
      && lib.hasInfix "${path pkgs.chromium}\n" chromiumMsg
      && lib.hasInfix "${path chromiumFinal}, installed by programs.chromium.enable" chromiumMsg
      && lib.hasInfix "set programs.chromium.package" chromiumMsg
    ) "eval-app-id-programs: Home Manager programs.chromium and pkgs.chromium: ${chromiumMsg}";
    assert lib.assertMsg (
      lib.hasInfix "the packages of user alice" chromiumUserMsg
      && lib.hasInfix "installed by home-manager.users.alice.programs.chromium.enable" chromiumUserMsg
    ) "eval-app-id-programs: a user's list inside NixOS: ${chromiumUserMsg}";
    assert lib.assertMsg (
      !chromiumStandalone.success
    ) "eval-app-id-programs: a standalone Home Manager with two builds of chromium evaluates";
    assert lib.assertMsg (lib.all (c: clashes c == [ ]) (builtins.attrValues notClashes))
      "eval-app-id-programs: not a clash, but asserted: ${
        show (lib.attrNames (lib.filterAttrs (_: c: clashes c != [ ]) notClashes))
      }";
    assert lib.assertMsg (
      clashes hmNotClash == [ ] && clashes hmNotClashNixos == [ ]
    ) "eval-app-id-programs: programs.chromium alone asserts: ${show (clashes hmNotClash)}";
    evalCheck "eval-app-id-programs" (firefoxMsg + chromiumMsg);
}
