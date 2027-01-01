# SPDX-License-Identifier: GPL-3.0-or-later
#
# Checks with the real Home Manager inside NixOS (imported by
# tests/home-manager.nix):
#
#   eval-home-manager-inherit   every scalar flatnix option set to a
#                               non-default value in NixOS reaches the
#                               injected Home Manager module, and its
#                               wrappers get the same profile defaults;
#                               collections: an HM `apps` entry replaces
#                               the NixOS one of the same key, NixOS
#                               `exclude` and `extraPackagesToWrap` apply to
#                               home.packages; importing the module again in
#                               a user's `imports` is harmless.
#   eval-home-manager-guards    the setuid-bwrap guard per user, and the
#                               warnings about unsandboxed programs:
#                               homeManager.enable = false, no portal, an
#                               HM user unit started by store path; a NixOS
#                               `apps` key matching only home.packages is
#                               not reported as unmatched; a Home Manager
#                               user's Landlock counts for the lsm= warning.
{
  pkgs,
  self,
  nixpkgs,
  home-manager,
  evalCheck,
}:
let
  inherit (pkgs) lib;

  calc = pkgs.gnome-calculator;
  hmUser = {
    home = {
      stateVersion = "26.05";
      enableNixpkgsReleaseCheck = false;
      packages = [
        calc
        pkgs.swayimg
        pkgs.gnome-boxes
        pkgs.ripgrep
      ];
    };
  };
  nixosWith =
    extra:
    nixpkgs.lib.nixosSystem {
      modules = [
        (import ../shared-pkgs.nix pkgs)
        self.nixosModules.default
        home-manager.nixosModules.home-manager
        {
          boot.isContainer = true;
          networking.hostName = "flatnix-hm-eval";
          system.stateVersion = "26.05";
          xdg.portal = {
            enable = true;
            extraPortals = [ pkgs.xdg-desktop-portal-gtk ];
            config.common.default = "gtk";
          };
          users.users.alice.isNormalUser = true;
          home-manager = {
            useUserPackages = true;
            useGlobalPkgs = true;
            users.alice = hmUser;
          };
        }
        extra
      ];
    };
  alice = sys: sys.config.home-manager.users.alice;
  byName = list: n: lib.findFirst (x: lib.getName x == n) null list;
  isWrapped = x: x != null && (x.flatnixWrapped or false);
  failedMessages = cfg: map (a: a.message) (lib.filter (a: !a.assertion) cfg.assertions);
  count = infix: ws: builtins.length (lib.filter (lib.hasInfix infix) ws);
  json = builtins.toJSON;

  # ------------------------------------------------------------- inherit
  # [ option path, non-default value ]
  scalars = [
    [
      [ "defaultPolicy" ]
      "unsandboxed"
    ]
    [
      [ "desktopComponents" ]
      "unsandboxed"
    ]
    [
      [ "warnBroadGrants" ]
      true
    ]
    [
      [ "warnIgnoredConfig" ]
      false
    ]
    [
      [ "broadGrantsCheck" ]
      "error"
    ]
    [
      [ "strictness" ]
      "narrowed"
    ]
    [
      [ "permissionOrigins" ]
      true
    ]
    [
      [ "databaseMaxAgeDays" ]
      30
    ]
    [
      [
        "permissionChanges"
        "onActivation"
      ]
      false
    ]
    [
      [
        "permissionChanges"
        "baselineCheck"
      ]
      "error"
    ]
    [
      [ "useBuiltinExcludes" ]
      false
    ]
    [
      [
        "fhs"
        "enable"
      ]
      false
    ]
    [
      [
        "hardening"
        "readOnlyRoot"
      ]
      false
    ]
    [
      [
        "hardening"
        "ioUring"
      ]
      "deny"
    ]
    [
      [
        "wayland"
        "securityContext"
      ]
      "require"
    ]
    [
      [ "x11" ]
      "deny"
    ]
    [
      [ "landlock" ]
      "require"
    ]
    [
      [ "systemdScope" ]
      false
    ]
    [
      [ "documentPortal" ]
      false
    ]
    [
      [ "a11yBus" ]
      false
    ]
    [
      [ "runtimeOverrides" ]
      true
    ]
    [
      [
        "dconf"
        "enable"
      ]
      true
    ]
    [
      [ "hostTheming" ]
      false
    ]
    [
      [ "notifyBlocked" ]
      true
    ]
    [
      [ "hostClosureFallback" ]
      "none"
    ]
    [
      [
        "flatpakShim"
        "enable"
      ]
      false
    ]
    [
      [
        "cves"
        "enable"
      ]
      true
    ]
    [
      [
        "spawn"
        "enable"
      ]
      false
    ]
    [
      [
        "spawn"
        "interceptFlatpakPortal"
      ]
      true
    ]
    [
      [
        "spawn"
        "defaultAccess"
      ]
      "sandbox"
    ]
    [
      [
        "spawn"
        "maxInstances"
      ]
      16
    ]
    [
      [
        "spawn"
        "realFlatpak"
      ]
      "/opt/flatpak/bin/flatpak"
    ]
    [
      [
        "chromiumSandbox"
        "browsers"
      ]
      "disabled"
    ]
    [
      [
        "chromiumSandbox"
        "electron"
      ]
      "unsandboxed-app"
    ]
  ];
  nonDefault = nixosWith {
    security.flatnix = lib.foldl' lib.recursiveUpdate { enable = true; } (
      map (s: lib.setAttrByPath (builtins.head s) (builtins.elemAt s 1)) scalars
    );
  };
  nd = nonDefault.config;
  get = cfg: path: lib.getAttrFromPath path cfg.security.flatnix;
  defaultOf = path: (lib.getAttrFromPath path nonDefault.options.security.flatnix).default;
  # the NixOS value is the one set here, not its default (the test sets
  # what it means to), and Home Manager has the same
  notSet = lib.filter (s: get nd (builtins.head s) != builtins.elemAt s 1) scalars;
  notInherited = lib.filter (
    s: get (alice nonDefault) (builtins.head s) != get nd (builtins.head s)
  ) scalars;
  wasDefault = lib.filter (s: defaultOf (builtins.head s) == builtins.elemAt s 1) scalars;
  hmSway = byName (alice nonDefault).home.packages "swayimg";
  nixosSway = (nd.security.flatnix.wrapPackage pkgs.swayimg).flatnixSpec;

  collections = nixosWith {
    security.flatnix = {
      enable = true;
      apps.swayimg.permissions = [ "--share=network" ];
      exclude = [ "ripgrep" ];
      extraPackagesToWrap = [ pkgs.gnome-boxes ];
    };
    home-manager.users.alice.security.flatnix = {
      apps.swayimg.environment.FOO = "bar";
      exclude = [ ];
    };
  };
  excluded = nixosWith {
    security.flatnix = {
      enable = true;
      exclude = [ "swayimg" ];
    };
    home-manager.users.alice.security.flatnix.exclude = [ ];
  };
  hmCol = (alice collections).home.packages;
  hmSwayOverride = (byName hmCol "swayimg").flatnixSpec.overrides.swayimg;

  reimported = nixosWith {
    security.flatnix.enable = true;
    home-manager.users.alice.imports = [ self.homeManagerModules.default ];
  };
  reimportOk =
    (builtins.tryEval (
      builtins.deepSeq (map (p: p.drvPath) (alice reimported).home.packages) (
        failedMessages (alice reimported) == [ ]
      )
    )).value or false;

  # -------------------------------------------------------------- guards
  setuidUser = nixosWith {
    security.flatnix.enable = true;
    home-manager.users.alice.security.flatnix.tools.bwrap = "/run/wrappers/bin/bwrap";
  };
  storeUser = nixosWith {
    security.flatnix.enable = true;
    home-manager.users.alice.security.flatnix.tools.bwrap = "${pkgs.bubblewrap}/bin/bwrap";
  };

  hmOff = nixosWith {
    security.flatnix = {
      enable = true;
      homeManager.enable = false;
    };
  };
  hmOn = nixosWith { security.flatnix.enable = true; };
  unhookedWarning = "Home Manager configurations of\nalice do not load";

  portalOff =
    portal:
    nixosWith {
      xdg.portal.enable = lib.mkForce portal;
      security.flatnix.enable = false;
      home-manager.users.alice.security.flatnix.enable = true;
    };
  portalWarning = "no xdg-desktop-portal is enabled";

  # NixOS `apps` entries for an app in home.packages and for two that
  # launchers there fetch (as in tests/eval/warnings.nix): vlc's starts it in
  # the wrapper of alice's settings, flameshot's without flatnix
  nixosAppForHm = nixosWith {
    security.flatnix = {
      enable = true;
      apps = lib.genAttrs [ "gnome-calculator" "vlc" "flameshot" ] (_: {
        permissions = [ "--share=network" ];
      });
    };
    home-manager.users.alice =
      { config, ... }:
      let
        launcher =
          package: passthru:
          pkgs.runCommand "deferred-${lib.getName package}" {
            passthru = {
              deferred = {
                name = lib.getName package;
                exe = lib.getName package;
                inherit package;
              };
            }
            // passthru;
          } "mkdir $out";
        wrapper = config.security.flatnix.wrapPackage pkgs.vlc;
        deferredFlatnixRecipe = pkgs.writeText "deferred-recipe" (json {
          wrapper = wrapper.drvAttrs;
        });
      in
      {
        home.packages = [
          (launcher pkgs.vlc { inherit deferredFlatnixRecipe; })
          # another program of the same app
          (launcher pkgs.vlc {
            inherit deferredFlatnixRecipe;
            deferred = {
              name = "vlc-terminal";
              exe = "cvlc";
              package = pkgs.vlc;
            };
          })
          (launcher pkgs.flameshot { })
        ];
        security.flatnix.exclude = [ "deferred-vlc" ];
      };
  };

  rawUnit =
    exec:
    nixosWith {
      security.flatnix.enable = true;
      home-manager.users.alice = {
        # a likely GUI app at evaluation time (Flathub org.flameshot.Flameshot)
        home.packages = [ pkgs.flameshot ];
        systemd.user.services.x.Service.ExecStart = exec;
      };
    };
  rawWarning = "systemd.user.services.x.Service.ExecStart -> flameshot";

  # docs/security-tradeoffs.md 5.5: a compositor configuration in
  # xdg.configFile that starts an app by store path, the app installed by
  # Home Manager or by NixOS (sandboxed) or not at all
  inherit (pkgs) flameshot;
  swayConfig = "bindsym Mod4+p exec ${flameshot}/bin/flameshot";
  rawConfig =
    extra:
    nixosWith {
      imports = [ extra ];
      security.flatnix.enable = true;
      home-manager.users.alice.xdg.configFile."sway/config".text = swayConfig;
    };
  rawConfigWarning = ''sway/config" -> flameshot'';
  rawConfigWarnings = sys: lib.filter (lib.hasInfix rawConfigWarning) (alice sys).warnings;

  # docs/security-tradeoffs.md 8.4: copies of a cli tool next to its wrapper
  cliTool = pkgs.writeShellScriptBin "flatnix-hm-evaltool" "echo tool";
  cliShadows =
    extra:
    lib.filter (lib.hasInfix "comes first on PATH")
      (nixosWith {
        imports = [ extra ];
        security.flatnix.enable = true;
      }).config.warnings;

  # docs/security-tradeoffs.md 1.2: a real host whose lsm= leaves out
  # Landlock, flatnix only in Home Manager (the NixOS side off)
  hmLandlock =
    extra:
    nixosWith (
      { lib, ... }:
      {
        imports = [ extra ];
        boot.isContainer = lib.mkForce false;
        boot.loader.grub.enable = false;
        fileSystems."/" = {
          device = "/dev/vda";
          fsType = "ext4";
        };
        security.lsm = lib.mkForce [ "yama" ];
        security.flatnix.enable = false;
        home-manager.users.alice.security.flatnix.enable = true;
      }
    );
  lsmWarning = "security.flatnix: the configured kernel";
in
{
  eval-home-manager-inherit =
    assert lib.assertMsg (notSet == [ ] && wasDefault == [ ])
      "eval-home-manager-inherit: the test does not set non-default values: ${json (notSet ++ wasDefault)}";
    assert lib.assertMsg (notInherited == [ ])
      "eval-home-manager-inherit: not inherited by Home Manager: ${json (map builtins.head notInherited)}";
    assert lib.assertMsg (
      isWrapped hmSway && hmSway.flatnixSpec.profileDefaults == nixosSway.profileDefaults
    ) "eval-home-manager-inherit: Home Manager wrappers get other profile defaults";
    assert lib.assertMsg (
      hmSway.flatnixSpec.policy == "unsandboxed" && hmSway.flatnixSpec.desktopComponents == "unsandboxed"
    ) "eval-home-manager-inherit: policy or desktopComponents not inherited";
    # `apps`: the Home Manager entry replaces the NixOS one (`//`), it is
    # not merged with it
    assert lib.assertMsg (
      hmSwayOverride.permissions == [ ] && hmSwayOverride.environment == { FOO = "bar"; }
    ) "eval-home-manager-inherit: apps.swayimg of Home Manager ${json hmSwayOverride}";
    assert lib.assertMsg (isWrapped (
      byName hmCol "gnome-boxes"
    )) "eval-home-manager-inherit: NixOS extraPackagesToWrap does not reach home.packages";
    assert lib.assertMsg (
      !isWrapped (byName hmCol "ripgrep") && isWrapped (byName hmCol "gnome-calculator")
    ) "eval-home-manager-inherit: NixOS exclude does not reach home.packages";
    assert lib.assertMsg (
      !isWrapped (byName (alice excluded).home.packages "swayimg")
    ) "eval-home-manager-inherit: HM exclude = [ ] wraps an app NixOS excludes";
    assert lib.assertMsg reimportOk
      "eval-home-manager-inherit: importing homeManagerModules.default in a user's imports fails";
    evalCheck "eval-home-manager-inherit" (json (map builtins.head scalars));

  eval-home-manager-guards =
    assert lib.assertMsg (lib.any (lib.hasInfix "I4") (
      failedMessages (alice setuidUser)
    )) "eval-home-manager-guards: a user's setuid tools.bwrap passes";
    assert lib.assertMsg (
      !(builtins.tryEval (byName (alice setuidUser).home.packages "swayimg").drvPath).success
    ) "eval-home-manager-guards: a user's setuid tools.bwrap builds wrappers";
    # Home Manager's NixOS module turns them into system assertions
    assert lib.assertMsg (lib.any (m: lib.hasInfix "alice profile" m && lib.hasInfix "I4" m) (
      failedMessages setuidUser.config
    )) "eval-home-manager-guards: a user's setuid tools.bwrap passes NixOS";
    assert lib.assertMsg
      (failedMessages (alice storeUser) == [ ] && failedMessages storeUser.config == [ ])
      "eval-home-manager-guards: a user's store bwrap fails: ${toString (failedMessages storeUser.config)}";
    assert lib.assertMsg (
      count unhookedWarning hmOff.config.warnings == 1 && count unhookedWarning hmOn.config.warnings == 0
    ) "eval-home-manager-guards: homeManager.enable = false: ${toString hmOff.config.warnings}";
    assert lib.assertMsg (
      let
        c = byName (alice hmOff).home.packages "gnome-calculator";
      in
      c != null && !isWrapped c
    ) "eval-home-manager-guards: homeManager.enable = false still wraps home.packages";
    assert lib.assertMsg (
      count portalWarning (alice (portalOff false)).warnings == 1
      && count portalWarning (alice (portalOff true)).warnings == 0
    ) "eval-home-manager-guards: no portal: ${toString (alice (portalOff false)).warnings}";
    assert lib.assertMsg (
      count "match no installed package" nixosAppForHm.config.warnings == 0
    ) "eval-home-manager-guards: a NixOS apps key for a home.packages app is reported unmatched";
    assert lib.assertMsg
      (
        count ''apps."vlc"'' nixosAppForHm.config.warnings == 0
        && count ''apps."flameshot" (installed: "deferred-flameshot")'' nixosAppForHm.config.warnings == 1
      )
      "eval-home-manager-guards: a NixOS apps key for an app that a launcher in home.packages fetches: ${toString nixosAppForHm.config.warnings}";
    assert lib.assertMsg
      (
        let
          file = nixosAppForHm.config.environment.etc."flatnix/deferred-apps.json".source;
          list = builtins.fromJSON (builtins.unsafeDiscardStringContext file.text);
          vlc = {
            name = "vlc";
            package = {
              inherit (pkgs.vlc) name;
              pname = "vlc";
            };
            program = "vlc";
            # by alice's settings, and the same for both programs
            sandbox = builtins.unsafeDiscardStringContext "${(alice nixosAppForHm).security.flatnix.wrapPackage pkgs.vlc}";
            appId = "org.videolan.VLC";
          };
        in
        list.apps == [ ]
        &&
          map (e: removeAttrs e [ "recipe" ]) list.users.alice == [
            vlc
            (
              vlc
              // {
                name = "vlc-terminal";
                program = "cvlc";
              }
            )
          ]
      )
      "eval-home-manager-guards: flatnix-migrate does not get the apps that launchers in home.packages fetch";
    assert lib.assertMsg
      (
        count rawWarning (alice (rawUnit "${pkgs.flameshot}/bin/flameshot")).warnings == 1
        && count rawWarning (alice (rawUnit "/run/current-system/sw/bin/true")).warnings == 0
      )
      "eval-home-manager-guards: an HM user unit started by store path: ${toString (alice (rawUnit "${pkgs.flameshot}/bin/flameshot")).warnings}";
    assert lib.assertMsg
      (
        builtins.length (
          rawConfigWarnings (rawConfig {
            home-manager.users.alice.home.packages = [ flameshot ];
          })
        ) == 1
        &&
          builtins.length (
            rawConfigWarnings (rawConfig {
              environment.systemPackages = [ flameshot ];
            })
          ) == 1
        && builtins.length (rawConfigWarnings (rawConfig { })) == 0
      )
      "eval-home-manager-guards: a compositor configuration in xdg.configFile: ${
        toString
          (alice (rawConfig {
            environment.systemPackages = [ flameshot ];
          })).warnings
      }";
    assert lib.assertMsg (
      count "not\ninstalled in this configuration" (alice (rawConfig { })).warnings == 0
      &&
        count "not\ninstalled in this configuration"
          (alice (nixosWith {
            security.flatnix.enable = true;
            home-manager.users.alice.xdg.configFile."sway/config".text =
              "bindsym Mod4+v exec ${pkgs.vlc}/bin/vlc";
          })).warnings == 1
    ) "eval-home-manager-guards: a GUI app referenced by store path and installed nowhere";
    # installed for the user by users.users.<n>.packages: sandboxed, not
    # "not installed"
    assert lib.assertMsg (
      let
        ws =
          (alice (nixosWith {
            security.flatnix.enable = true;
            users.users.alice.packages = [ pkgs.vlc ];
            home-manager.users.alice.xdg.configFile."sway/config".text =
              "bindsym Mod4+v exec ${pkgs.vlc}/bin/vlc";
          })).warnings;
      in
      count "not\ninstalled in this configuration" ws == 0 && count ''sway/config" -> vlc'' ws == 1
    ) "eval-home-manager-guards: an app in users.users.alice.packages counted as not installed";
    # NixOS counts a Home Manager user's home.packages as installed
    assert lib.assertMsg (
      let
        etcVlc =
          extra:
          (nixosWith {
            imports = [ extra ];
            security.flatnix.enable = true;
            environment.etc."sway/config".text = "bindsym Mod4+v exec ${pkgs.vlc}/bin/vlc";
          }).config.warnings;
      in
      count "not\ninstalled in this configuration" (etcVlc { }) == 1
      &&
        count "not\ninstalled in this configuration" (etcVlc {
          home-manager.users.alice.home.packages = [ pkgs.vlc ];
        }) == 0
    ) "eval-home-manager-guards: a Home Manager user's home.packages not counted as installed by NixOS";
    assert lib.assertMsg (
      let
        w = cliShadows {
          security.flatnix.cli.t.package = cliTool;
          home-manager.users.alice.home.packages = [ cliTool ];
        };
      in
      builtins.length w == 1
      && lib.hasInfix "in home-manager.users.alice.home.packages (user alice)" (builtins.head w)
    ) "eval-home-manager-guards: a copy of a NixOS cli tool in home.packages";
    assert lib.assertMsg (
      let
        w = cliShadows {
          home-manager.users.alice.security.flatnix.cli.t.package = cliTool;
          users.users.alice.packages = [ cliTool ];
        };
      in
      builtins.length w == 1 && lib.hasInfix "next to Home Manager's cli wrapper" (builtins.head w)
    ) "eval-home-manager-guards: a copy of a Home Manager cli tool in users.users.alice.packages";
    # Home Manager's own cli entry and home.packages: one profile, hiPrio wins
    assert lib.assertMsg (
      cliShadows {
        home-manager.users.alice = {
          security.flatnix.cli.t.package = cliTool;
          home.packages = [ cliTool ];
        };
      } == [ ]
    ) "eval-home-manager-guards: a Home Manager cli tool in its own home.packages warns";
    assert lib.assertMsg
      (
        count lsmWarning (hmLandlock { }).config.warnings == 1
        &&
          count lsmWarning
            (hmLandlock { home-manager.users.alice.security.flatnix.landlock = "off"; }).config.warnings == 0
        # a user's cli entry with its own landlock = require counts
        &&
          count lsmWarning
            (hmLandlock {
              home-manager.users.alice.security.flatnix = {
                landlock = "off";
                cli.tool = {
                  package = pkgs.writeShellScriptBin "flatnix-hm-lsm-tool" "echo tool";
                  network = true;
                  landlock = "require";
                };
              };
            }).config.warnings == 1
      )
      "eval-home-manager-guards: Home Manager Landlock and lsm=: ${
        toString (hmLandlock { }).config.warnings
      }";
    evalCheck "eval-home-manager-guards" (toString hmOff.config.warnings);
}
