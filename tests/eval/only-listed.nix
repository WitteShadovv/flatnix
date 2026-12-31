# SPDX-License-Identifier: GPL-3.0-or-later
#
# eval-only-listed: `security.flatnix.onlyListedApps` (docs/configuration.md,
# "Sandbox only some apps"), in NixOS and in Home Manager inside NixOS
# (imported by tests/home-manager.nix).
#
#   untouched  every package list holds the derivations of the same system
#              without flatnix, but for the listed app and flatnix' own tools
#              (standalone Home Manager too)
#   quiet      packages that nobody listed and wrappers made with
#              `wrapPackage` cause no warning
#   loud       a listed app that would run without a sandbox is named
{
  pkgs,
  self,
  nixpkgs,
  home-manager,
  evalCheck,
}:
let
  inherit (pkgs) lib;

  app = pkgs.flameshot;
  appExec = "${app}/bin/flameshot";
  # an app by the curated data, listed only where a case says so
  other = pkgs.vlc;
  optOut = pkgs.runCommand "flatnix-eval-optout-1.0" { passthru.flatnixSkip = true; } "mkdir $out";
  # made with the library, not with this configuration's wrapPackage
  libWrapper = self.lib.wrapPackage {
    inherit pkgs;
    package = pkgs.swayimg;
  };
  launcher =
    name: exec:
    pkgs.makeDesktopItem {
      inherit name exec;
      desktopName = name;
    };

  system =
    modules:
    nixpkgs.lib.nixosSystem {
      modules = [
        (import ../shared-pkgs.nix pkgs)
        home-manager.nixosModules.home-manager
        {
          boot.isContainer = true;
          networking.hostName = "flatnix-only-listed";
          system.stateVersion = "26.05";
          xdg.portal = {
            enable = true;
            extraPortals = [ pkgs.xdg-desktop-portal-gtk ];
            config.common.default = "gtk";
          };
          # apps that flatnix would sandbox, leave out with a warning
          # (built-in exclude, opt-out) or name (raw store path)
          environment.systemPackages = [
            app
            pkgs.gnome-calculator
            pkgs.gnome-boxes
            pkgs.htop
            optOut
            libWrapper
            (launcher "other" "${other}/bin/vlc")
          ];
          services.dbus.packages = [
            app
            pkgs.gnome-calculator
          ];
          systemd.packages = [
            app
            pkgs.gnome-calculator
          ];
          systemd.user.services.other.serviceConfig.ExecStart = "${other}/bin/vlc";
          users.users.alice = {
            isNormalUser = true;
            packages = [ pkgs.loupe ];
          };
          home-manager = {
            useGlobalPkgs = true;
            users.alice = {
              home = {
                stateVersion = "26.05";
                enableNixpkgsReleaseCheck = false;
                packages = [
                  app
                  pkgs.gnome-calculator
                  pkgs.gnome-boxes
                  optOut
                ];
              };
              systemd.user.services.other.Service.ExecStart = "${other}/bin/vlc";
            };
          };
        }
      ]
      ++ modules;
    };
  plain = system [ ];
  off = system [ self.nixosModules.default ];
  listed = off.extendModules {
    modules = [
      {
        security.flatnix = {
          enable = true;
          onlyListedApps = true;
          apps.flameshot.enable = true;
        };
      }
    ];
  };
  with' = sys: module: sys.extendModules { modules = [ module ]; };
  alice = sys: sys.config.home-manager.users.alice;

  drv = p: builtins.unsafeDiscardStringContext p.drvPath;
  lists = sys: {
    system = sys.config.environment.systemPackages;
    user = sys.config.users.users.alice.packages;
    home = (alice sys).home.packages;
    # `system-path` is the list above
    dbus = lib.filter (p: p.name != "system-path") sys.config.services.dbus.packages;
    systemd = sys.config.systemd.packages;
  };
  # the names of the packages of `a` that `b` does not have, by derivation
  minus = a: b: lib.unique (map lib.getName (lib.filter (p: !(lib.elem (drv p) (map drv b))) a));
  change = before: after: {
    gone = minus before after;
    new = lib.sort lib.lessThan (minus after before);
  };
  changes = sys: lib.mapAttrs (n: ps: change ps (lists sys).${n}) (lists plain);
  onlyApp = {
    gone = [ "flameshot" ];
    new = [ "flameshot" ];
  };
  # and what flatnix installs itself
  appAndTools = {
    gone = [ "flameshot" ];
    new = [
      "flameshot"
      "flatnix-command"
      "flatnix-flatpak-shim"
      "flatnix-migrate"
      "flatnix-permissions-diff"
    ];
  };
  none = {
    gone = [ ];
    new = [ ];
  };

  byName = list: n: lib.findFirst (p: lib.getName p == n) null list;
  isWrapped = p: p != null && (p.flatnixWrapped or false);
  allWrapped =
    sys: n:
    lib.all (list: isWrapped (byName list n)) [
      (lists sys).system
      (lists sys).home
      (lists sys).dbus
      (lists sys).systemd
    ];

  # standalone Home Manager
  home =
    modules:
    (home-manager.lib.homeManagerConfiguration {
      inherit pkgs;
      modules = [
        {
          home = {
            username = "alice";
            homeDirectory = "/home/alice";
            stateVersion = "26.05";
            enableNixpkgsReleaseCheck = false;
            packages = [
              app
              pkgs.gnome-calculator
              pkgs.gnome-boxes
              optOut
            ];
          };
        }
      ]
      ++ modules;
    }).config;
  homeListed = home [
    self.homeManagerModules.default
    {
      security.flatnix = {
        enable = true;
        onlyListedApps = true;
        apps.flameshot.enable = true;
      };
    }
  ];

  homeChanges = change (home [ ]).home.packages homeListed.home.packages;

  # a wrapper that the user makes, with settings under its app ID
  byHand = with' listed (
    { config, ... }:
    {
      environment.systemPackages = [ (config.security.flatnix.wrapPackage pkgs.evince) ];
      security.flatnix.apps = {
        "org.gnome.Evince".permissions = [ "--share=network" ];
        # an app ID next to the package name, and one that only switches off
        "org.flameshot.Flameshot".permissions = [ "--share=network" ];
        "org.gnome.Loupe".enable = false;
      };
      home-manager.users.alice =
        { config, ... }:
        {
          home.packages = [ (config.security.flatnix.wrapPackage pkgs.loupe) ];
        };
    }
  );

  # the warnings of `sys` that hold `infix`
  count = infix: ws: builtins.length (lib.filter (lib.hasInfix infix) ws);
  missing = ws: lib.filter (infix: count infix ws != 1);

  loud = with' listed {
    environment.systemPackages = [
      pkgs.foot
      (launcher "app-full" "${appExec} full")
      (pkgs.writeShellScriptBin "app-gui" "exec ${appExec} gui")
      (pkgs.symlinkJoin {
        name = "app-work";
        paths = [ app ];
      })
      # its name is no app ID, though it has a dot
      (launcher "app-listed" "flameshot gui")
    ];
    systemd.user.services.app.serviceConfig.ExecStart = appExec;
    security.flatnix.apps = {
      # not installed, but started by a unit
      vlc = { };
      gnome-calculatr = { };
      "org.gnome.Loupe" = { };
      "org.example.Nothing" = { };
      "app-listed.desktop" = { };
      # a terminal: the default mode says nothing about its category
      foot = { };
      "org.codeberg.dnkl.foot" = { };
      flatnix-eval-optout = { };
    };
    home-manager.users.alice = {
      # flatnix leaves it alone in the NixOS lists: only alice lists it
      security.flatnix.apps.gnome-calculator = { };
      security.flatnix.apps."org.gnome.Boxes" = { };
      xdg.desktopEntries.app-full = {
        name = "Full";
        exec = "${appExec} full";
      };
    };
  };
  # NixOS repeats the warnings of its Home Manager users
  loudMissing =
    missing (lib.filter (w: !(lib.hasPrefix "alice profile: " w)) loud.config.warnings) [
      "systemd.user.services.app.ExecStart -> flameshot"
      "package app-full.desktop -> flameshot"
      "package app-gui -> flameshot"
      "package app-work -> flameshot"
      "systemd.user.services.other.ExecStart -> vlc"
      ''apps."gnome-calculatr" (did you mean "gnome-calculator"?)''
      ''apps."org.gnome.Loupe" (add apps.loupe.enable = true)''
      ''apps."org.example.Nothing"''
      "  foot\n"
      "  flatnix-eval-optout\n"
    ]
    ++ missing (alice loud).warnings [
      ''apps."org.gnome.Boxes" (add apps.gnome-boxes.enable = true)''
      "package app-full.desktop -> flameshot"
      "NixOS installs a copy of them that is not sandboxed:\n  gnome-calculator\n"
    ];
  # none of the warnings above names what the user did not list
  loudNoise = lib.filter (
    w:
    lib.any (n: lib.hasInfix n w) [
      "app-listed.desktop"
      "org.codeberg.dnkl.foot"
      "htop"
      "swayimg"
    ]
  ) (loud.config.warnings ++ (alice loud).warnings);

  # a user without the Home Manager module: worth a word only for a listed app
  unhooked =
    app:
    count "do not load the flatnix Home Manager"
      (with' off {
        security.flatnix = {
          enable = true;
          onlyListedApps = true;
          homeManager.enable = false;
          apps.${app} = { };
        };
      }).config.warnings;

  # another version keeps the name and is listed, a variant with another
  # name is not and gets a hint
  version = app.overrideAttrs { version = "0"; };
  variant = app.overrideAttrs { pname = "flameshot-nightly"; };
  variants =
    package:
    with' listed {
      environment.systemPackages = lib.mkForce [ package ];
      home-manager.users.alice.home.packages = lib.mkForce [ ];
      services.dbus.packages = lib.mkForce [ ];
      systemd.packages = lib.mkForce [ ];
    };

  report = sys: sys.config.system.build.flatnixReport.flatnix;
  rows = r: lib.sort lib.lessThan (map (e: e.pname) r.report);
  json = builtins.toJSON;
in
{
  eval-only-listed =
    assert lib.assertMsg (
      lib.mapAttrs (_: map drv) (lists off) == lib.mapAttrs (_: map drv) (lists plain)
    ) "eval-only-listed: the module changes a package list with enable = false";
    assert lib.assertMsg (
      changes listed == {
        system = appAndTools;
        user = none;
        home = onlyApp;
        dbus = {
          gone = [ "flameshot" ];
          # flatnix' portal for flatnix apps
          new = [
            "flameshot"
            "org.freedesktop.portal.Flatpak.service"
          ];
        };
        systemd = onlyApp;
      }
    ) "eval-only-listed: other changes than the listed app: ${json (changes listed)}";
    assert lib.assertMsg
      (
        homeListed.warnings == [ ]
        && homeChanges == appAndTools
        && isWrapped (byName homeListed.home.packages "flameshot")
      )
      "eval-only-listed: standalone Home Manager: ${
        json [
          homeChanges
          homeListed.warnings
        ]
      }";
    assert lib.assertMsg (allWrapped listed "flameshot")
      "eval-only-listed: the listed app is not wrapped everywhere";
    assert lib.assertMsg (
      drv (byName (lists listed).system "flameshot")
      == drv (listed.config.security.flatnix.wrapPackage app)
    ) "eval-only-listed: the hook and wrapPackage make different wrappers";
    assert lib.assertMsg (isWrapped (
      byName
        (lists (
          with' off {
            security.flatnix = {
              enable = true;
              onlyListedApps = true;
              extraPackagesToWrap = [ pkgs.gnome-boxes ];
            };
          }
        )).system
        "gnome-boxes"
    )) "eval-only-listed: extraPackagesToWrap does not list a package";

    # the module's defaults and one listed app: no warning at all
    assert lib.assertMsg (
      listed.config.warnings ++ (alice listed).warnings == [ ]
    ) "eval-only-listed: warnings: ${json (listed.config.warnings ++ (alice listed).warnings)}";
    assert lib.assertMsg (
      isWrapped (byName (lists byHand).system "evince") && isWrapped (byName (lists byHand).home "loupe")
    ) "eval-only-listed: a wrapper made with wrapPackage is lost";
    assert lib.assertMsg (byHand.config.warnings ++ (alice byHand).warnings == [ ])
      "eval-only-listed: wrapPackage: warnings: ${
        json (byHand.config.warnings ++ (alice byHand).warnings)
      }";

    assert lib.assertMsg (loudMissing == [ ])
      "eval-only-listed: not said once: ${json loudMissing} in ${
        json (loud.config.warnings ++ (alice loud).warnings)
      }";
    assert lib.assertMsg (loudNoise == [ ]) "eval-only-listed: noise: ${json loudNoise}";
    assert lib.assertMsg (
      unhooked "gnome-boxes" == 1 && unhooked "loupe" == 0
    ) "eval-only-listed: a user without the Home Manager module";
    assert lib.assertMsg (isWrapped (
      byName (lists (variants version)).system "flameshot"
    )) "eval-only-listed: another version of the listed app is not wrapped";
    assert lib.assertMsg (
      count ''apps."flameshot" (did you mean "flameshot-nightly"?)'' (variants variant).config.warnings
      == 1
    ) "eval-only-listed: a variant with another name: ${json (variants variant).config.warnings}";

    # the report: the listed app and the wrappers, and how many are left
    assert lib.assertMsg (
      rows (report listed) == [ "flameshot" ]
      &&
        rows (report byHand) == [
          "evince"
          "flameshot"
        ]
      && (report listed).onlyListedApps.leftAlone > 5
      && (report off).onlyListedApps or null == null
    ) "eval-only-listed: the report: ${json (rows (report byHand))}";
    evalCheck "eval-only-listed" (json (changes listed));
}
