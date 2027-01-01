# SPDX-License-Identifier: GPL-3.0-or-later
#
# Checks with the real Home Manager (the flake's checks-only `home-manager`
# input), merged into `checks.<system>` by tests/default.nix:
#
#   eval-home-manager-nixos       HM's NixOS module with useUserPackages and
#                                 useGlobalPkgs: the flatnix HM module is
#                                 injected through sharedModules, the user's
#                                 home.packages are wrapped one by one, and
#                                 the NixOS hook leaves the aggregate
#                                 `home-manager-path` alone (passthrough).
#   eval-home-manager-standalone  homeManagerConfiguration with the module:
#                                 wrapped packages, no warnings or failed
#                                 assertions, nix-store tool set.
#   home-manager-standalone       the standalone activationPackage builds, with
#                                 its permission manifest (docs/updates.md 2).
#   report-home-manager-nixos     system.build.flatnixReport has a section
#                                 with the user's own report, which lists the
#                                 user's cli sandboxes with their grants.
#   doctor-reads-report           `flatnix doctor` finds its answers in the
#                                 reports of two systems.
#   eval-home-manager-firefox     Home Manager's programs.firefox puts its
#                                 finalPackage into home.packages, where it is
#                                 wrapped and matched to org.mozilla.firefox.
#   activation-commands           every command in flatnix's Home Manager
#                                 and NixOS activation snippets is a
#                                 builtin, a function, a store path or on
#                                 the PATH that the pinned Home Manager and
#                                 nixpkgs give activation
#                                 (tests/activation-commands.py); the
#                                 scanner refuses the bare `systemctl` the
#                                 shim check once used.
#   eval-app-id-programs          tests/eval/app-id-programs.nix: a
#                                 `programs.<name>` option's build next to
#                                 the plain package fails the evaluation.
#   eval-ignored-config,          tests/eval/ignored-config.nix: config
#   eval-home-manager-shadowed-apps  files a sandboxed app does not read,
#                                 and NixOS `apps` settings a Home Manager
#                                 entry drops, are warned about.
#   eval-home-manager-wrappers    a wrapper as programs.<x>.package (HM's
#                                 firefox and vesktop, NixOS's firefox) gives
#                                 the same result as the plain package, a
#                                 passthru variant of one (HM's anki) is a
#                                 known wrapper with the original's entry, and a
#                                 wrapper of the NixOS module in home.packages
#                                 (and of the HM module in the system
#                                 packages) is a known wrapper, not a foreign
#                                 one.
#   eval-home-manager-inherit,    tests/eval/home-manager.nix: what the
#   eval-home-manager-guards      injected module inherits from NixOS, the
#                                 per-user setuid-bwrap guard and warnings.
#   eval-only-listed              tests/eval/only-listed.nix: onlyListedApps
#                                 leaves every other package as it is.
#
# The VM tests that run the wrapped apps are tests/vm/home-manager.nix.
{
  pkgs,
  self,
  nixpkgs,
  home-manager,
}:
let
  inherit (pkgs) lib;

  evalCheck =
    name: value:
    pkgs.runCommand "flatnix-${name}" { value = builtins.unsafeDiscardStringContext value; } ''
      printf '%s\n' "$value" > $out
    '';

  homePackages = [
    pkgs.gnome-calculator # Flathub-matched (org.gnome.Calculator)
    pkgs.swayimg # unmatched -> strict profile
    pkgs.ripgrep # terminal-only -> passthrough at build time
  ];

  hmUser = {
    # a cli sandbox (docs/cli-sandbox.md): listed with its grants in
    # home.flatnixReport
    security.flatnix.cli.hm-tool = {
      package = pkgs.writeShellScriptBin "flatnix-hm-tool" "echo tool";
      network = true;
      binds = [
        {
          src = "~/.config/hm-tool";
          mode = "rw";
          create = true;
          readOnly = [ "hooks" ];
        }
      ];
    };
    home = {
      stateVersion = "26.05";
      # nixpkgs and Home Manager are locked independently (both follow their
      # unstable branches); the check is about release names, not flatnix.
      enableNixpkgsReleaseCheck = false;
      packages = homePackages;
    };
    # A launcher-only package (makeDesktopItem) that starts an app by store
    # path with arguments of its own: the configuration wrote it, so it is
    # wrapped as that app.
    # Recognised only because the entry says what is configured here
    # (commands of the entry and its actions, Name, Icon).
    xdg.desktopEntries.calc-launcher = {
      name = "Calculator launcher";
      icon = "accessories-calculator";
      exec = "${pkgs.gnome-calculator}/bin/gnome-calculator --mode=advanced";
      actions.basic = {
        name = "Basic";
        exec = "${pkgs.gnome-calculator}/bin/gnome-calculator --mode=basic";
      };
    };
  };

  fakeHmPath = pkgs.runCommand "home-manager-path" { } "mkdir $out";

  nixos = nixpkgs.lib.nixosSystem {
    modules = [
      (import ./shared-pkgs.nix pkgs)
      self.nixosModules.default
      home-manager.nixosModules.home-manager
      {
        boot.isContainer = true;
        networking.hostName = "flatnix-hm";
        system.stateVersion = "26.05";
        xdg.portal = {
          enable = true;
          extraPortals = [ pkgs.xdg-desktop-portal-gtk ];
          config.common.default = "gtk";
        };
        users.users.alice.isNormalUser = true;
        # named like Home Manager's environment, but not home.path
        users.users.alice.packages = [ fakeHmPath ];
        security.flatnix.enable = true;
        # inherited by the Home Manager module
        security.flatnix.desktopComponents = "unsandboxed";
        home-manager = {
          useUserPackages = true;
          useGlobalPkgs = true;
          users.alice = hmUser;
        };
      }
    ];
  };

  standalone = home-manager.lib.homeManagerConfiguration {
    inherit pkgs;
    modules = [
      self.homeManagerModules.default
      hmUser
      {
        home.username = "alice";
        home.homeDirectory = "/home/alice";
        security.flatnix.enable = true;
      }
    ];
  };

  # `flatnix run` under standalone Home Manager (security.flatnix.imperativeRun)
  standaloneRun = home-manager.lib.homeManagerConfiguration {
    inherit pkgs;
    modules = [
      self.homeManagerModules.default
      hmUser
      {
        home.username = "alice";
        home.homeDirectory = "/home/alice";
        security.flatnix = {
          enable = true;
          imperativeRun.enable = true;
        };
      }
    ];
  };
  # the command's configuration names store paths (the app index)
  commandConfigOf =
    c:
    builtins.fromJSON (
      builtins.unsafeDiscardStringContext
        (lib.findFirst (
          p: lib.hasPrefix "flatnix-command-" (p.name or "")
        ) (throw "no flatnix command") c.home.packages).config
    );

  # Home Manager's programs.firefox (home.packages gets its finalPackage)
  firefoxHm = home-manager.lib.homeManagerConfiguration {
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
        programs.firefox = {
          enable = true;
          profiles.default.settings."flatnix.eval.marker" = true;
        };
      }
    ];
  };

  # Every branch of flatnix's activation snippets: the defaults (the shim
  # yields to a host flatpak, Spawn not set explicitly) and the opposite
  # choices (the shim dispatches, spawn.enable set explicitly).
  standaloneChoices = home-manager.lib.homeManagerConfiguration {
    inherit pkgs;
    modules = [
      self.homeManagerModules.default
      hmUser
      {
        home.username = "alice";
        home.homeDirectory = "/home/alice";
        security.flatnix = {
          enable = true;
          flatpakShim.enable = true;
          spawn.enable = true;
        };
      }
    ];
  };
  # a NixOS system with nothing but flatnix (its activation script is the
  # context: the PATH that nixpkgs gives `system.activationScripts`)
  nixosOnly = nixpkgs.lib.nixosSystem {
    modules = [
      (import ./shared-pkgs.nix pkgs)
      self.nixosModules.default
      {
        boot.isContainer = true;
        networking.hostName = "flatnix-activation";
        system.stateVersion = "26.05";
        security.flatnix.enable = true;
      }
    ];
  };
  notIgnoredConfig = lib.filter (w: !lib.hasInfix "most likely do not read them" w);
  flatnixOnly = lib.filterAttrs (n: _: lib.hasPrefix "flatnix" n);
  hmSnippets =
    prefix: c:
    lib.mapAttrs' (n: a: lib.nameValuePair "${prefix}${n}" a.data) (flatnixOnly c.home.activation);
  nixosSnippets = lib.mapAttrs (_: a: if builtins.isString a then a else a.text) (
    flatnixOnly (removeAttrs nixosOnly.config.system.activationScripts [ "script" ])
  );
  hmActivate = "${standalone.activationPackage}/activate";
  activationSpec =
    contexts: pkgs.writeText "flatnix-activation-commands.json" (builtins.toJSON contexts);

  byName = list: n: lib.findFirst (x: lib.getName x == n) null list;
  launcherOf = list: lib.findFirst (x: lib.hasPrefix "calc-launcher" (x.name or "")) null list;
  isWrapped = x: x != null && (x.flatnixWrapped or false);
  failed = cfg: map (a: a.message) (lib.filter (a: !a.assertion) cfg.assertions);

  # Each GUI package in `list` is its own wrapper (not one aggregate).
  checkWrapped =
    name: list:
    assert lib.assertMsg (isWrapped (
      byName list "gnome-calculator"
    )) "${name}: gnome-calculator is not wrapped";
    assert lib.assertMsg (isWrapped (byName list "swayimg")) "${name}: swayimg is not wrapped";
    assert lib.assertMsg (
      (byName list "gnome-calculator").drvPath != (byName list "swayimg").drvPath
    ) "${name}: gnome-calculator and swayimg share a wrapper";
    assert lib.assertMsg (byName list "ripgrep" != null) "${name}: ripgrep missing";
    true;
in
{
  eval-home-manager-nixos =
    let
      cfg = nixos.config;
      hm = cfg.home-manager.users.alice;
      userPkgs = cfg.users.users.alice.packages;
      named =
        w:
        lib.findFirst (
          p: lib.getName p == "home-manager-path" && (p.flatnixWrapped or false) == w
        ) null userPkgs;
      hmPath = named false;
      forgedHmPath = named true;
    in
    assert checkWrapped "eval-home-manager-nixos" hm.home.packages;
    # the injected module inherits the NixOS settings
    assert lib.assertMsg hm.security.flatnix.enable "eval-home-manager-nixos: HM module not enabled";
    # useUserPackages: the aggregate lands in users.users.alice.packages and
    # the NixOS hook passes it through untouched (it is home.path itself)
    assert lib.assertMsg (
      hmPath != null
    ) "eval-home-manager-nixos: no home-manager-path in users.users.alice.packages";
    assert lib.assertMsg (
      !(hmPath.flatnixWrapped or false)
    ) "eval-home-manager-nixos: home-manager-path was wrapped by the NixOS hook";
    assert lib.assertMsg (
      hmPath.drvPath == hm.home.path.drvPath
    ) "eval-home-manager-nixos: users.users.alice.packages holds a modified home-manager-path";
    # Home Manager's environment is recognised by store path, not by name
    assert lib.assertMsg (
      forgedHmPath != null && forgedHmPath.unwrapped.drvPath == fakeHmPath.drvPath
    ) "eval-home-manager-nixos: a package named home-manager-path is not wrapped";
    assert lib.assertMsg (
      # (the one for the non-default desktopComponents this test sets)
      lib.filter (w: !lib.hasInfix "`desktopComponents = \"unsandboxed\"`" w) cfg.warnings == [ ]
    ) "eval-home-manager-nixos: NixOS warnings: ${toString cfg.warnings}";
    assert lib.assertMsg (
      hm.warnings == [ ]
    ) "eval-home-manager-nixos: HM warnings: ${toString hm.warnings}";
    assert lib.assertMsg (
      failed hm == [ ]
    ) "eval-home-manager-nixos: failed HM assertions: ${toString (failed hm)}";
    # the per-user report only lists home.packages
    assert lib.assertMsg (
      hm.home ? flatnixReport
    ) "eval-home-manager-nixos: home.flatnixReport missing";
    # ... and the NixOS report appends it
    assert lib.assertMsg (
      map (s: s.label) cfg.system.build.flatnixReport.flatnix.sections == [
        "Home Manager user alice (home-manager.users.alice.home.flatnixReport)"
      ]
      &&
        (builtins.head cfg.system.build.flatnixReport.flatnix.sections).path == "${hm.home.flatnixReport}"
    ) "eval-home-manager-nixos: the NixOS report lacks the Home Manager section";
    assert lib.assertMsg (
      hm.security.flatnix.desktopComponents == "unsandboxed"
      && (byName hm.home.packages "swayimg").flatnixSpec.desktopComponents == "unsandboxed"
    ) "eval-home-manager-nixos: desktopComponents is not inherited";
    assert lib.assertMsg (
      launcherOf hm.home.packages != null
      && isWrapped (launcherOf hm.home.packages)
      &&
        (launcherOf hm.home.packages).flatnixSpec.package.userLauncher == {
          desktopIds = [ "calc-launcher.desktop" ];
          via = "xdg.desktopEntries.calc-launcher";
          expect = {
            exec = "${pkgs.gnome-calculator}/bin/gnome-calculator --mode=advanced";
            name = "Calculator launcher";
            icon = "accessories-calculator";
            path = null;
            actions.basic = "${pkgs.gnome-calculator}/bin/gnome-calculator --mode=basic";
          };
        }
    ) "eval-home-manager-nixos: the xdg.desktopEntries launcher is not trusted as the user's";
    # Spawn: inside NixOS the NixOS module wires it, and the HM module
    # reports the NixOS module's state (given way to a system Flatpak:
    # off), or that NixOS has flatnix off when only HM enables it.
    assert lib.assertMsg (
      let
        fp = nixos.extendModules { modules = [ { services.flatpak.enable = true; } ]; };
      in
      !fp.config.home-manager.users.alice.security.flatnix.spawn.available
      &&
        fp.config.home-manager.users.alice.security.flatnix.spawn.status
        == fp.config.security.flatnix.spawn.status
      && fp.config.security.flatnix.spawn.status == "off (Flatpak enabled, see warning)"
      && fp.config.home-manager.users.alice.security.flatnix.spawn.yielded
      && fp.config.security.flatnix.spawn.yielded
      && !hm.security.flatnix.spawn.yielded
      && hm.security.flatnix.spawn.available
      && hm.security.flatnix.spawn.status == cfg.security.flatnix.spawn.status
    ) "eval-home-manager-nixos: HM does not inherit spawn.available/status/yielded from NixOS";
    assert lib.assertMsg (
      let
        hmOnly = nixos.extendModules {
          modules = [
            {
              security.flatnix.enable = lib.mkForce false;
              home-manager.users.alice.security.flatnix.enable = true;
            }
          ];
        };
        s = hmOnly.config.home-manager.users.alice.security.flatnix.spawn;
        # the silent unsandboxed-app fallback warns
        w = hmOnly.config.home-manager.users.alice.warnings;
      in
      !s.available
      && lib.hasInfix "security.flatnix.enable is off in NixOS" s.status
      && lib.any (lib.hasInfix "Chromium-family browsers are not wrapped") w
    ) "eval-home-manager-nixos: flatnix enabled only in HM reports Spawn as disabled by HM and warns";
    # spawn.defaultAccess = "all" (security-tradeoffs.md 3.3): one warning
    # from the NixOS module; Home Manager inherits the value and does not
    # repeat it (HM's NixOS module forwards each user's warnings into the
    # NixOS ones), but warns for a value of its own
    assert lib.assertMsg (
      let
        w = lib.filter (lib.hasInfix "spawn.defaultAccess = \"all\"");
        inherited = nixos.extendModules {
          modules = [ { security.flatnix.spawn.defaultAccess = "all"; } ];
        };
        own = nixos.extendModules {
          modules = [ { home-manager.users.alice.security.flatnix.spawn.defaultAccess = "all"; } ];
        };
      in
      lib.length (w inherited.config.warnings) == 1
      && w inherited.config.home-manager.users.alice.warnings == [ ]
      && inherited.config.home-manager.users.alice.security.flatnix.spawn.defaultAccess == "all"
      && lib.length (w own.config.home-manager.users.alice.warnings) == 1
      && map (lib.hasPrefix "alice profile: ") (w own.config.warnings) == [ true ]
    ) "eval-home-manager-nixos: the spawn.defaultAccess = \"all\" warning is missing or repeated";
    # The `flatpak` shim (docs/architecture.md 6.15): the NixOS module
    # installs it and indexes home.packages under the user's name; the HM
    # module adds none of its own and reports the NixOS state.
    assert lib.assertMsg (
      let
        shimIn = list: lib.any (x: lib.getName x == "flatnix-flatpak-shim") list;
        users = cfg.environment.etc."flatnix/apps.json".source.flatnix.users;
      in
      shimIn cfg.environment.systemPackages
      && !(shimIn hm.home.packages)
      && hm.security.flatnix.flatpakShim.active
      && builtins.elem "${byName hm.home.packages "gnome-calculator"}" (users.alice or [ ])
    ) "eval-home-manager-nixos: the shim or its index of home.packages is wrong";
    evalCheck "eval-home-manager-nixos" cfg.system.build.toplevel.drvPath;

  eval-home-manager-standalone =
    let
      cfg = standalone.config;
    in
    assert checkWrapped "eval-home-manager-standalone" cfg.home.packages;
    assert lib.assertMsg (
      cfg.warnings == [ ]
    ) "eval-home-manager-standalone: warnings: ${toString cfg.warnings}";
    assert lib.assertMsg (
      failed cfg == [ ]
    ) "eval-home-manager-standalone: failed assertions: ${toString (failed cfg)}";
    # standalone: the shim is in home.packages (yielding to a host flatpak
    # by default) and activation looks for one
    assert lib.assertMsg (
      lib.any (x: lib.getName x == "flatnix-flatpak-shim") cfg.home.packages
      && cfg.home.activation ? flatnixFlatpakShim
    ) "eval-home-manager-standalone: no flatpak shim";
    assert lib.assertMsg (
      map (s: s.label) cfg.home.flatnixReport.flatnix.sections == [
        "cli sandboxes (security.flatnix.cli)"
      ]
    ) "eval-home-manager-standalone: home.flatnixReport has no cli section";
    # `flatnix run`: off by default; on, the file in the data directory and
    # its store path (not the user-writable link) in the command's
    # configuration
    assert lib.assertMsg (
      !(cfg.xdg.dataFile ? "flatnix/wrap.nix") && !((commandConfigOf cfg) ? imperativeRun)
    ) "eval-home-manager-standalone: flatnix run is set up by default";
    assert lib.assertMsg (
      standaloneRun.config.xdg.dataFile ? "flatnix/wrap.nix"
      &&
        (commandConfigOf standaloneRun.config).imperativeRun or null
        == builtins.unsafeDiscardStringContext "${standaloneRun.config.xdg.dataFile."flatnix/wrap.nix".source
        }"
    ) "eval-home-manager-standalone: imperativeRun does not install the file or name its store path";
    evalCheck "eval-home-manager-standalone" (
      standalone.activationPackage.drvPath + standaloneRun.activationPackage.drvPath
    );

  eval-home-manager-firefox =
    let
      cfg = firefoxHm.config;
      ff = cfg.programs.firefox.finalPackage;
      aliases = (lib.importJSON ../lib/data/aliases.json).byPname;
      w = lib.findFirst (
        x: (x.flatnixWrapped or false) && x.unwrapped.drvPath == ff.drvPath
      ) null cfg.home.packages;
    in
    assert lib.assertMsg (
      w != null && !(lib.any (x: x.drvPath == ff.drvPath) cfg.home.packages)
    ) "eval-home-manager-firefox: programs.firefox.finalPackage is not wrapped in home.packages";
    assert lib.assertMsg (
      (aliases.${toString w.flatnixSpec.package.pname} or null) == "org.mozilla.firefox"
    ) "eval-home-manager-firefox: the wrapper's name does not match org.mozilla.firefox";
    assert lib.assertMsg (
      failed cfg == [ ]
    ) "eval-home-manager-firefox: failed assertions: ${toString (failed cfg)}";
    evalCheck "eval-home-manager-firefox" w.drvPath;

  # Every command word of flatnix's activation snippets can be found when
  # the snippet runs (tests/activation-commands.py): standalone Home Manager
  # with the defaults and with the opposite choices, Home Manager inside
  # NixOS, and NixOS. Then the scanner's own test: the bare `systemctl`
  # that the shim's user-manager check once used (behind `command -v`, so
  # the warning never showed) is refused.
  activation-commands =
    let
      contexts = [
        {
          name = "home-manager standalone";
          kind = "home-manager";
          script = hmActivate;
          snippets =
            hmSnippets "defaults: " standalone.config
            // hmSnippets "choices: " standaloneChoices.config
            // hmSnippets "inside NixOS: " nixos.config.home-manager.users.alice;
        }
        {
          name = "nixos";
          kind = "nixos";
          script = pkgs.writeText "nixos-activation-script" nixosOnly.config.system.activationScripts.script;
          snippets = nixosSnippets;
        }
      ];
      bareSystemctl = [
        {
          name = "self-test";
          kind = "home-manager";
          script = hmActivate;
          snippets.flatnixFlatpakShim = ''
            if command -v systemctl >/dev/null \
              && p=$(systemctl --user show-environment 2>/dev/null | ${pkgs.gnused}/bin/sed -n 's/^PATH=//p'); then
              warnEcho "$p"
            fi
          '';
        }
      ];
    in
    pkgs.runCommand "flatnix-activation-commands"
      {
        nativeBuildInputs = [ pkgs.python3 ];
        SHFMT_BIN = "${pkgs.shfmt}/bin/shfmt";
        BASH_BIN = "${pkgs.bash}/bin/bash";
      }
      ''
        python3 ${./activation-commands.py} ${activationSpec contexts}
        if python3 ${./activation-commands.py} ${activationSpec bareSystemctl} 2> self-test; then
          echo "the scanner accepts a bare systemctl" >&2
          exit 1
        fi
        cat self-test
        grep -q '`systemctl` is not on the activation PATH' self-test
        touch $out
      '';
  # `programs.<x>.package = config.security.flatnix.wrapPackage pkgs.<x>`
  # (docs/configuration.md, "Packages from other options"): Home Manager's
  # programs.firefox and programs.vesktop, and NixOS's programs.firefox,
  # call `package.override`. A wrapper re-wraps the overridden original,
  # so the result is the one of the plain package: the module's settings
  # (Firefox policies) reach the inner package and the sandbox stays. A
  # wrapper of the NixOS module (osConfig.security.flatnix.wrapPackage) in
  # home.packages is passed through as a known wrapper: no claimedWrappers
  # warning, no report CHECK.
  eval-home-manager-wrappers =
    let
      programs =
        wrapped:
        nixos.extendModules {
          modules = [
            (
              { config, pkgs, ... }:
              let
                w = if wrapped then config.security.flatnix.wrapPackage else lib.id;
              in
              {
                programs.firefox = {
                  enable = true;
                  package = w pkgs.firefox-esr;
                  policies.DisableTelemetry = true;
                };
                # a wrapper of alice's Home Manager module in the system
                # packages: known, not a foreign one
                environment.systemPackages = lib.optional wrapped (
                  config.home-manager.users.alice.security.flatnix.wrapPackage pkgs.feh
                );
                home-manager.users.alice =
                  { config, osConfig, ... }:
                  let
                    w = if wrapped then config.security.flatnix.wrapPackage else lib.id;
                  in
                  {
                    programs = {
                      firefox = {
                        enable = true;
                        package = w pkgs.firefox;
                        policies.DisableAppUpdate = true;
                      };
                      vesktop = {
                        enable = true;
                        package = w pkgs.vesktop;
                        vencord.useSystem = true;
                      };
                      # a passthru variant with another name: programs.anki
                      # installs `package.withAddons [...]`
                      # (anki-with-addons), which keeps apps.anki
                      # (overnight review M2)
                      anki = {
                        enable = true;
                        package = w pkgs.anki;
                        addons = [ pkgs.ankiAddons.passfail2 ];
                      };
                    };
                    home.packages = lib.optional wrapped (osConfig.security.flatnix.wrapPackage pkgs.imv);
                    security.flatnix.apps = {
                      anki.permissions = [ "--nofilesystem=home" ];
                      # an app ID entry of the user's own: every wrapper the
                      # user's settings make differs from the system's
                      "org.flatnix.eval.Other".permissions = [ "--share=network" ];
                    };
                  };
              }
            )
          ];
        };
      a = (programs true).config;
      b = (programs false).config;
      hmA = a.home-manager.users.alice;
      hmB = b.home-manager.users.alice;
      inHome = cfg: n: lib.findFirst (x: lib.getName x == n) null cfg.home.packages;
      imv = inHome hmA "imv";
      reportEntry = lib.findFirst (e: e.pname == "imv") null hmA.home.flatnixReport.flatnix.report;
      inSystem = cfg: n: lib.findFirst (x: lib.getName x == n) null cfg.environment.systemPackages;
      feh = inSystem a "feh";
      sysReportEntry = lib.findFirst (
        e: e.pname == "feh"
      ) null a.system.build.flatnixReport.flatnix.report;
    in
    # HM programs.firefox: finalPackage is a wrapper of the overridden
    # firefox, the very package (policies included) of the plain case
    assert lib.assertMsg (hmA.programs.firefox.finalPackage.flatnixWrapped or false
    ) "eval-home-manager-wrappers: HM programs.firefox.finalPackage is not a wrapper";
    assert lib.assertMsg (
      hmB.programs.firefox.finalPackage.drvPath != pkgs.firefox.drvPath
    ) "eval-home-manager-wrappers: HM programs.firefox.policies do not change the package";
    assert lib.assertMsg (
      hmA.programs.firefox.finalPackage.unwrapped.drvPath == hmB.programs.firefox.finalPackage.drvPath
    ) "eval-home-manager-wrappers: HM programs.firefox drops its settings for a wrapper";
    assert lib.assertMsg ((inHome hmA "firefox").drvPath == (inHome hmB "firefox").drvPath)
      "eval-home-manager-wrappers: HM programs.firefox with a wrapper gives another home.packages element";
    # HM programs.vesktop: `package.override { withSystemVencord = ...; }`
    assert lib.assertMsg
      (
        isWrapped (inHome hmA "vesktop") && (inHome hmA "vesktop").drvPath == (inHome hmB "vesktop").drvPath
      )
      "eval-home-manager-wrappers: HM programs.vesktop with a wrapper gives another home.packages element";
    # HM programs.anki: the variant of the wrapper is this module's own
    # (not wrapped again; no claimedWrappers or unmatched apps.anki
    # warning, checked with the other warnings below), and its narrowing
    # stays
    assert lib.assertMsg
      (
        let
          v = inHome hmA "anki-with-addons";
          entry = lib.findFirst (e: e.pname == "anki-with-addons") null hmA.home.flatnixReport.flatnix.report;
        in
        isWrapped v
        && (v.flatnixVariant.of or null) == [ "anki" ]
        && !(v.unwrapped.flatnixWrapped or false)
        && v.unwrapped.drvPath == (inHome hmB "anki-with-addons").unwrapped.drvPath
        && builtins.elem "--nofilesystem=home" (v.flatnixSpec.overrides.anki-with-addons.permissions or [ ])
        # the report lists the original, wrapped (not a claimed wrapper)
        && entry != null
        && (entry.evalReason or null) == null
      )
      "eval-home-manager-wrappers: HM programs.anki with a wrapper: the anki-with-addons variant is not a known wrapper with apps.anki";
    # NixOS programs.firefox
    assert lib.assertMsg (
      (a.programs.firefox.finalPackage.flatnixWrapped or false)
      && a.programs.firefox.finalPackage.unwrapped.drvPath == b.programs.firefox.finalPackage.drvPath
    ) "eval-home-manager-wrappers: NixOS programs.firefox drops its settings for a wrapper";
    # the NixOS module's wrapper in home.packages: known, left as it is
    assert lib.assertMsg
      (
        isWrapped imv
        && imv.drvPath == (a.security.flatnix.wrapPackage pkgs.imv).drvPath
        && imv.drvPath != (hmA.security.flatnix.wrapPackage pkgs.imv).drvPath
        && reportEntry != null
        && reportEntry.evalReason == "already-wrapped"
      )
      "eval-home-manager-wrappers: the NixOS module's wrapper in home.packages is not passed through as known";
    # the reverse: a wrapper of Home Manager's module in the system
    # packages is known, left as it is
    assert lib.assertMsg
      (
        isWrapped feh
        && feh.drvPath == (hmA.security.flatnix.wrapPackage pkgs.feh).drvPath
        && feh.drvPath != (a.security.flatnix.wrapPackage pkgs.feh).drvPath
        && sysReportEntry != null
        && sysReportEntry.evalReason == "already-wrapped"
      )
      "eval-home-manager-wrappers: Home Manager's wrapper in environment.systemPackages is not passed through as known";
    # (the warning about the Firefox profiles and policies the sandboxed
    # Firefox does not read is eval-ignored-config's)
    assert lib.assertMsg (
      notIgnoredConfig hmA.warnings == [ ] && failed hmA == [ ]
    ) "eval-home-manager-wrappers: HM warnings: ${toString hmA.warnings} ${toString (failed hmA)}";
    assert lib.assertMsg (
      lib.filter (w: !lib.hasInfix "`desktopComponents = \"unsandboxed\"`" w) (
        notIgnoredConfig a.warnings
      ) == [ ]
    ) "eval-home-manager-wrappers: NixOS warnings: ${toString a.warnings}";
    evalCheck "eval-home-manager-wrappers" (
      hmA.programs.firefox.finalPackage.drvPath + " " + a.programs.firefox.finalPackage.drvPath
    );

  # The activation package builds, with the generation's permission
  # manifest and its comparison on activation (docs/updates.md 2).
  home-manager-standalone =
    let
      g = standalone.activationPackage;
    in
    pkgs.runCommand "flatnix-home-manager-standalone" { } ''
      grep -q '"org.gnome.Calculator"' ${g}/flatnix-permissions.json
      grep -qF 'flatnix-permissions-diff --activation "$oldGenPath" "$newGenPath"' ${g}/activate
      ln -s ${g} $out
    '';

  # The NixOS report with the Home Manager user's section: the launcher
  # entry is sandboxed as gnome-calculator (org.gnome.Calculator).
  report-home-manager-nixos =
    let
      r = nixos.config.system.build.flatnixReport;
    in
    pkgs.runCommand "flatnix-report-home-manager-nixos" { } ''
      cat ${r}/report.txt
      grep -q "^=== Home Manager user alice (home-manager.users.alice.home.flatnixReport) ===$" ${r}/report.txt
      sed -n '/^=== Home Manager user alice/,$p' ${r}/report.txt \
        | awk -f ${../lib/tests/report-entries.awk} > hm.txt
      grep -q "org.gnome.Calculator .*method=metainfo .*source=flathub provenance=unknown launcher: Exec starts gnome-calculator.*entry of xdg.desktopEntries.calc-launcher" hm.txt
      grep -q "org.flatnix.swayimg .*CHECK: unknown app" hm.txt
      # the user's cli sandboxes and their grants (docs/cli-sandbox.md 6.1)
      grep -q "^=== cli sandboxes (security.flatnix.cli) ===$" hm.txt
      # then the CHECKs of the generic classifiers: a read-write bind into
      # the home is marked, readOnly or not
      grep -q "^org.flatnix.cli.hm-tool  flatnix-hm-tool  network, bind ~/.config/hm-tool rw (read-only inside: hooks), home ~/.var/cli/hm-tool, CHECK: writable home path: bind ~/.config/hm-tool rw (" hm.txt
      touch $out
    '';

  # The launcher reads report.json by name. A renamed key would give `flatnix
  # doctor` an empty answer instead of an error, so each answer is checked.
  doctor-reads-report =
    let
      notifier = pkgs.runCommand "fake-notifier-1.0" { } ''
        mkdir -p $out/bin $out/share/applications $out/share/dbus-1/services
        printf '#!/bin/sh\n' > $out/bin/fake-notifier
        chmod +x $out/bin/fake-notifier
        printf '[D-BUS Service]\nName=org.freedesktop.Notifications\nExec=%s/bin/fake-notifier\n' $out \
          > $out/share/dbus-1/services/fake-notifier.service
        printf '[Desktop Entry]\nType=Application\nName=Notifier\nExec=fake-notifier\n' \
          > $out/share/applications/fake-notifier.desktop
      '';
      config =
        module:
        pkgs.writeText "command.json" (
          builtins.toJSON {
            schemaVersion = 1;
            indexes = [ ];
            reportDirs = [
              "${(nixos.extendModules { modules = [ module ]; }).config.system.build.flatnixReport}"
            ];
            inherit (builtins) storeDir;
          }
        );
      # Flatpak next to flatnix, the listed apps alone in the system, and a
      # user with a notification daemon
      listed = config {
        services.flatpak.enable = true;
        security.flatnix = {
          onlyListedApps = true;
          databaseMaxAgeDays = null;
          desktopComponents = lib.mkForce "sandboxed";
        };
        home-manager.users.alice = {
          security.flatnix.onlyListedApps = false;
          home.packages = [ notifier ];
        };
      };
      unsandboxed = config { home-manager.users.alice.home.packages = [ notifier ]; };
    in
    pkgs.runCommand "flatnix-doctor-reads-report" { } ''
      export HOME=$TMPDIR
      # the other items depend on the build's sandbox, and so does the exit status
      doctor() {
        ${nixos.config.security.flatnix.package}/bin/flatnix --flatnix-config=$1 -- doctor > doctor.txt || true
        cat doctor.txt
      }
      doctor ${listed}
      grep -Eq '^PASS  Flathub database: generated 20[0-9-]+ .*, no age limit' doctor.txt
      grep -q '^WARN  Spawn portal: Spawn: off (Flatpak enabled.*services.flatpak is enabled next to flatnix' doctor.txt
      grep -Eq '^PASS  listed apps: .* left alone: [1-9][0-9]*$' doctor.txt
      grep -q '^WARN  desktop components: sandboxed, they may not work: fake-notifier-1.0$' doctor.txt
      grep -qF 'exclude = [ "fake-notifier" ]' doctor.txt
      doctor ${unsandboxed}
      grep -q '^PASS  Spawn portal: Spawn: on ([^)]*)$' doctor.txt
      grep -q '^WARN  desktop components: UNSANDBOXED .*: fake-notifier-1.0$' doctor.txt
      touch $out
    '';
}
// import ./eval/home-manager.nix {
  inherit
    pkgs
    self
    nixpkgs
    home-manager
    evalCheck
    ;
}
// import ./eval/only-listed.nix {
  inherit
    pkgs
    self
    nixpkgs
    home-manager
    evalCheck
    ;
}
// import ./eval/app-id-programs.nix {
  inherit
    pkgs
    self
    nixpkgs
    home-manager
    evalCheck
    ;
}
// import ./eval/ignored-config.nix {
  inherit
    pkgs
    self
    nixpkgs
    home-manager
    evalCheck
    ;
}
// import ./eval/examples.nix {
  inherit
    pkgs
    self
    nixpkgs
    home-manager
    evalCheck
    ;
}
