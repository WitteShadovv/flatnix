# SPDX-License-Identifier: GPL-3.0-or-later
#
# The copy-paste examples (examples/) and the Home Manager flake template
# (templates/home-manager) keep evaluating (imported by
# tests/home-manager.nix, which has the `home-manager` input). Evaluation
# only: nothing is built.
#
#   examples                 examples/nixos, examples/one-app,
#                            examples/narrowing and
#                            examples/cli-sandbox as NixOS modules (on this
#                            flake's package set, ./shared-pkgs.nix; the
#                            last two with a portal added, as their comments
#                            ask) give a toplevel without warnings or failed
#                            assertions, with the apps they name handed to
#                            the builder and foot (a built-in exclude) left
#                            alone, the
#                            narrowing entry in the editor's spec and both
#                            cli sandboxes; examples/home-manager/home.nix in
#                            a standalone Home Manager configuration, with
#                            its desktop entry vouched for; and
#                            examples/flake/flake.nix with flatnix as its
#                            input: its system and its Home Manager
#                            configuration.
#   template-home-manager    `nix flake init -t .#home-manager`: the
#                            template's flake has the one configuration, and
#                            its home.nix with flatnix's module gives an
#                            activation package without warnings, with the
#                            sample app wrapped.
{
  pkgs,
  self,
  nixpkgs,
  home-manager,
  evalCheck,
}:
let
  inherit (pkgs) lib;
  root = ../..;
  sharedPkgs = import ../shared-pkgs.nix pkgs;

  # one example module as a minimal (container) NixOS system
  nixosWith =
    file:
    nixpkgs.lib.nixosSystem {
      modules = [
        sharedPkgs
        self.nixosModules.default
        {
          boot.isContainer = true;
          networking.hostName = "flatnix-example";
          system.stateVersion = "26.05";
        }
        (root + "/examples/${file}")
      ];
    };
  # the narrowing and cli examples have no portal of their own
  withPortal =
    sys:
    sys.extendModules {
      modules = [
        {
          xdg.portal = {
            enable = true;
            extraPortals = [ pkgs.xdg-desktop-portal-gtk ];
            config.common.default = "gtk";
          };
        }
      ];
    };
  hmWith =
    modules:
    home-manager.lib.homeManagerConfiguration {
      inherit pkgs;
      modules = [
        self.homeManagerModules.default
        # nixpkgs and Home Manager are locked independently (see
        # tests/home-manager.nix)
        { home.enableNixpkgsReleaseCheck = false; }
      ]
      ++ modules;
    };

  failed = cfg: map (a: a.message) (lib.filter (a: !a.assertion) cfg.assertions);
  clean =
    what: cfg:
    assert lib.assertMsg (cfg.warnings == [ ]) "examples: ${what}: warnings: ${toString cfg.warnings}";
    assert lib.assertMsg (
      failed cfg == [ ]
    ) "examples: ${what}: failed assertions: ${toString (failed cfg)}";
    true;
  byName = list: n: lib.findFirst (x: (x.pname or (lib.getName x)) == n) null list;
  wrapped =
    what: list: names:
    lib.all (
      n: lib.assertMsg ((byName list n).flatnixWrapped or false) "examples: ${what}: ${n} is not wrapped"
    ) names;
  unwrapped =
    what: list: names:
    lib.all (
      n:
      let
        x = byName list n;
      in
      lib.assertMsg (
        x != null && !(x.flatnixWrapped or false)
      ) "examples: ${what}: ${n} is wrapped or missing"
    ) names;

  nixos = nixosWith "nixos/configuration.nix";
  oneApp = nixosWith "one-app/configuration.nix";
  narrowing = withPortal (nixosWith "narrowing/configuration.nix");
  cli = withPortal (nixosWith "cli-sandbox/configuration.nix");
  editor = byName narrowing.config.environment.systemPackages "gnome-text-editor";
  cliNames = map (x: x.flatnixCli.name) (
    lib.filter (x: x ? flatnixCli) cli.config.environment.systemPackages
  );

  hm = hmWith [
    (root + "/examples/home-manager/home.nix")
    {
      home = {
        username = "alice";
        homeDirectory = "/home/alice";
        stateVersion = "26.05";
      };
    }
  ];
  # the desktop entry is recognised as the configuration's
  # (modules/home-manager.nix desktopEntries)
  launcher = lib.findFirst (
    x: lib.hasPrefix "calculator-advanced" (x.name or "")
  ) null hm.config.home.packages;

  flake =
    let
      f = (import (root + "/examples/flake/flake.nix")).outputs {
        inherit nixpkgs home-manager;
        flatnix = self;
        self = f;
      };
    in
    f;
  flakeSys = flake.nixosConfigurations.my-machine;
  flakeHm = flake.homeConfigurations.me.extendModules {
    modules = [ { home.enableNixpkgsReleaseCheck = false; } ];
  };

  template =
    let
      t = (import (root + "/templates/home-manager/flake.nix")).outputs {
        inherit nixpkgs home-manager;
        flatnix = self;
        self = t;
      };
    in
    t;
  templateHm = hmWith [ (root + "/templates/home-manager/home.nix") ];
in
{
  examples =
    assert clean "nixos" nixos.config;
    assert wrapped "nixos" nixos.config.environment.systemPackages [
      "gnome-calculator"
      "loupe"
    ];
    # (htop goes through the builder, which passes it through: the report
    # says so, evaluation cannot)
    assert unwrapped "nixos" nixos.config.environment.systemPackages [ "foot" ];
    assert clean "one-app" oneApp.config;
    assert wrapped "one-app" oneApp.config.environment.systemPackages [ "firefox" ];
    assert unwrapped "one-app" oneApp.config.environment.systemPackages [ "gnome-calculator" ];
    assert clean "narrowing" narrowing.config;
    assert wrapped "narrowing" narrowing.config.environment.systemPackages [ "gnome-text-editor" ];
    assert lib.assertMsg (lib.all
      (p: lib.elem p (editor.flatnixSpec.overrides.gnome-text-editor.permissions or [ ]))
      [
        "--nofilesystem=host"
        "--filesystem=xdg-documents"
      ]
    ) "examples: narrowing: the permissions are not in the editor's spec";
    assert clean "cli-sandbox" cli.config;
    assert lib.assertMsg (
      lib.sort lib.lessThan cliNames == [
        "agent"
        "dev"
      ]
    ) "examples: cli-sandbox: cli wrappers: ${toString cliNames}";
    assert clean "home-manager" hm.config;
    assert wrapped "home-manager" hm.config.home.packages [ "gnome-calculator" ];
    assert lib.assertMsg (
      launcher != null
      && (launcher.flatnixWrapped or false)
      &&
        (launcher.flatnixSpec.package.userLauncher.via or null) == "xdg.desktopEntries.calculator-advanced"
    ) "examples: home-manager: the xdg.desktopEntries launcher is not wrapped as the configuration's";
    assert lib.assertMsg (
      builtins.attrNames flake.nixosConfigurations == [ "my-machine" ]
      && builtins.attrNames flake.homeConfigurations == [ "me" ]
    ) "examples: flake: outputs";
    assert clean "flake (NixOS)" flakeSys.config;
    assert wrapped "flake (NixOS)" flakeSys.config.environment.systemPackages [ "gnome-calculator" ];
    assert clean "flake (Home Manager)" flakeHm.config;
    assert wrapped "flake (Home Manager)" flakeHm.config.home.packages [ "gnome-calculator" ];
    evalCheck "examples" (
      lib.concatMapStringsSep " " (s: s.config.system.build.toplevel.drvPath) [
        nixos
        oneApp
        narrowing
        cli
        flakeSys
      ]
      + " "
      + hm.activationPackage.drvPath
      + " "
      + flakeHm.activationPackage.drvPath
    );

  template-home-manager =
    assert lib.assertMsg (
      builtins.attrNames template.homeConfigurations == [ "me" ]
    ) "template-home-manager: the template's flake has no configuration me";
    assert clean "template-home-manager" templateHm.config;
    assert wrapped "template-home-manager" templateHm.config.home.packages [ "gnome-calculator" ];
    evalCheck "template-home-manager" templateHm.activationPackage.drvPath;
}
