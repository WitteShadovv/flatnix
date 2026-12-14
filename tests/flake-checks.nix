# SPDX-License-Identifier: GPL-3.0-or-later
#
# Integration checks wired into `checks.<system>` by flake.nix (besides the
# NixOS VM tests from ./default.nix). Everything here is cheap except
# `lib-tests` (builds small wrappers of a few real apps) and `consumer`
# (builds the toplevel of a minimal container NixOS system).
#
#   import ./tests/flake-checks.nix { inherit pkgs self nixpkgs; packages = self.packages.${system}; }
{
  pkgs,
  self,
  nixpkgs,
  packages,
}:
let
  inherit (pkgs) lib;
  inherit (pkgs.stdenv.hostPlatform) system;
  p = packages;
  root = ../.;

  # Evaluation-only check: forces `value` (a string, typically a drvPath)
  # while evaluating the check and records it without depending on it.
  evalCheck =
    name: value:
    pkgs.runCommand "flatnix-${name}" { value = builtins.unsafeDiscardStringContext value; } ''
      printf '%s\n' "$value" > $out
    '';

  # A minimal NixOS system (container: no kernel, no bootloader) that imports
  # the flake's module exactly as an external consumer would.
  mkSystem =
    extra:
    nixpkgs.lib.nixosSystem {
      modules = [
        self.nixosModules.default
        (
          { pkgs, ... }:
          {
            nixpkgs.hostPlatform = system;
            boot.isContainer = true;
            networking.hostName = "flatnix-consumer";
            system.stateVersion = "26.05";
            xdg.portal = {
              enable = true;
              extraPortals = [ pkgs.xdg-desktop-portal-gtk ];
              config.common.default = "gtk";
            };
            environment.systemPackages = [
              pkgs.gnome-calculator # Flathub-matched (org.gnome.Calculator)
              pkgs.swayimg # unmatched -> strict profile
              pkgs.htop # terminal-only -> passthrough
            ];
          }
        )
        extra
      ];
    };

  enabled = mkSystem { security.flatnix.enable = true; };
  # warnBroadGrants: gimp (curated alias -> org.gimp.GIMP, filesystems=host)
  broad =
    extra:
    mkSystem (
      { pkgs, ... }:
      {
        imports = [ extra ];
        security.flatnix = {
          enable = true;
          warnBroadGrants = true;
        };
        environment.systemPackages = [ pkgs.gimp ];
      }
    );
  broadWarnings = sys: lib.filter (lib.hasInfix "home/host filesystem grant") sys.config.warnings;
  disabled = mkSystem { security.flatnix.enable = false; };
  baseline = nixpkgs.lib.nixosSystem {
    modules = [
      (
        { pkgs, ... }:
        {
          nixpkgs.hostPlatform = system;
          boot.isContainer = true;
          networking.hostName = "flatnix-consumer";
          system.stateVersion = "26.05";
          xdg.portal = {
            enable = true;
            extraPortals = [ pkgs.xdg-desktop-portal-gtk ];
            config.common.default = "gtk";
          };
          environment.systemPackages = [
            pkgs.gnome-calculator
            pkgs.swayimg
            pkgs.htop
          ];
        }
      )
    ];
  };

  byName =
    sys: n:
    lib.findFirst (x: (x.pname or (lib.getName x)) == n) null sys.config.environment.systemPackages;
  isWrapped = x: x != null && (x.flatnixWrapped or false);

  # Home Manager without Home Manager: the few options the flatnix HM module
  # reads, declared by a stub. Catches evaluation errors in the HM module
  # without the `home-manager` flake input; the checks with the real Home
  # Manager are tests/home-manager.nix and tests/vm/home-manager.nix.
  hmStub = lib.evalModules {
    specialArgs = { inherit pkgs; };
    modules = [
      self.homeManagerModules.default
      (
        { lib, ... }:
        {
          options = {
            home.packages = lib.mkOption {
              type = lib.types.listOf lib.types.package;
              default = [ ];
            };
            home.file = lib.mkOption {
              type = lib.types.attrsOf (lib.types.attrsOf lib.types.anything);
              default = { };
            };
            assertions = lib.mkOption {
              type = lib.types.listOf lib.types.unspecified;
              default = [ ];
            };
            warnings = lib.mkOption {
              type = lib.types.listOf lib.types.str;
              default = [ ];
            };
          };
          config = {
            security.flatnix.enable = true;
            home.packages = [
              pkgs.gnome-calculator
              pkgs.ripgrep
            ];
          };
        }
      )
    ];
  };
  hmPkgs = hmStub.config.home.packages;
  hmFailed = lib.filter (a: !a.assertion) hmStub.config.assertions;

in
{
  # ------------------------------------------------------------- packages
  launcher = p.flatnix-run; # cargo test runs in checkPhase
  launcher-probe = p.flatnix-run-probe;
  inherit (p) mkprofile; # the build imports the CLI once
  inherit (p) options-doc;

  # ------------------------------------------------------------- seccomp
  # The 32 filters (16 Flatpak, 16 flatnix-only userns), then tests/run.sh's behavioural checks of every filter
  # under bwrap inside the build sandbox (needs unprivileged userns in the
  # builder, which the Nix sandbox provides).
  inherit (p) seccomp-filters;
  seccomp-behaviour =
    pkgs.runCommand "flatnix-seccomp-behaviour"
      {
        nativeBuildInputs = [
          pkgs.bash
          pkgs.bubblewrap
          pkgs.python3
          pkgs.util-linux
          pkgs.coreutils
          pkgs.gnused
        ];
      }
      ''
        bash ${root + "/seccomp/tests"}/run.sh ${p.seccomp-filters} | tee $out
      '';

  # ------------------------------------------------------------------ db
  inherit (p) flathub-db;
  db-units =
    pkgs.runCommand "flatnix-db-units"
      { nativeBuildInputs = [ (pkgs.python3.withPackages (ps: [ ps.pygobject3 ])) ]; }
      ''
        cp -r ${
          lib.fileset.toSource {
            root = root + "/db";
            fileset = lib.fileset.unions [
              (root + "/db/scrape.py")
              (root + "/db/gvariant.py")
              (root + "/db/tests/test_units.py")
            ];
          }
        } db
        # A synthetic, valid summary.idx (one NUL byte: an empty
        # `(a{s(ayaaya{sv})}a{sv})`), so the tests run offline; the fuzz
        # mutates that.
        printf '\0' > summary.idx
        python3 -I -B db/tests/test_units.py --summary-idx summary.idx --fuzz 300 | tee $out
      '';
  # Cross-file consistency of the vendored DB and the curated lib/data.
  db-consistency =
    pkgs.runCommand "flatnix-db-consistency" { nativeBuildInputs = [ pkgs.python3 ]; }
      ''
        python3 -I - ${p.flathub-db}/share/flatnix ${root + "/lib/data"} <<'PY'
        import json, re, sys
        db, data = sys.argv[1], sys.argv[2]
        perms = json.load(open(f"{db}/flathub-permissions.json"))
        index = json.load(open(f"{db}/desktop-id-index.json"))
        runtimes = json.load(open(f"{db}/flathub-runtimes.json"))
        meta = json.load(open(f"{db}/flathub-permissions.meta.json"))
        bad = []
        # json.load keeps the last of duplicate keys silently; reject them.
        def unique_pairs(pairs, where):
            seen = set()
            for k, _ in pairs:
                if k in seen:
                    bad.append(f"{where}: duplicate key {k!r}")
                seen.add(k)
            return dict(pairs)
        aliases = json.load(
            open(f"{data}/aliases.json"),
            object_pairs_hook=lambda ps: unique_pairs(ps, "aliases.json"),
        )
        excludes = json.load(open(f"{data}/excludes.json"))
        overrides = json.load(open(f"{data}/nix-overrides.json"))
        idre = re.compile(r"^[A-Za-z_][A-Za-z0-9_]*(\.[A-Za-z_][A-Za-z0-9_]*)+\.[A-Za-z_-][A-Za-z0-9_-]*$")
        if meta["counts"]["apps"] != len(perms):
            bad.append(f"meta counts.apps {meta['counts']['apps']} != {len(perms)}")
        for k, e in perms.items():
            if not idre.match(k):
                bad.append(f"invalid app id {k!r}")
            if not isinstance(e.get("context", {}), dict):
                bad.append(f"{k}: context is not an object")
        # The AppStream-derived index also names non-app components (base
        # apps, runtime tools such as org.freedesktop.Platform.GlxInfo); the
        # builder only adopts IDs that are in the DB. Only count them.
        foreign = 0
        for table in ("byDesktopId", "byMetainfoId", "byBinary"):
            for k, v in index.get(table, {}).items():
                for a in (v if isinstance(v, list) else [v]):
                    if not isinstance(a, str) or not idre.match(a):
                        bad.append(f"desktop-id-index {table}[{k!r}] -> {a!r} is not an app id")
                    elif a not in perms:
                        foreign += 1
        nalias = 0
        for table, m in aliases.items():
            if not isinstance(m, dict):
                continue
            for k, a in m.items():
                nalias += 1
                if not isinstance(a, str) or a not in perms:
                    bad.append(f"aliases {table}[{k!r}] -> {a!r} not in DB")
        for a in overrides:
            if not a.startswith("_") and not idre.match(a):
                bad.append(f"nix-overrides key {a!r} is not an app id")
        if not isinstance(excludes.get("excludes"), dict):
            bad.append("excludes.json: no 'excludes' object")
        for b in bad[:50]:
            print("FAIL", b)
        print(f"# {len(perms)} apps, {len(runtimes)} runtimes, {nalias} aliases, {foreign} index entries for non-DB components, {len(bad)} problems")
        sys.exit(1 if bad else 0)
        PY
        touch $out
      '';

  # ----------------------------------------------------------------- lib
  # The full wrapper-builder suite (lib/tests), with the real launcher so
  # that `flatnix-run --check-profile` accepts every generated profile.
  lib-tests =
    (import (root + "/lib/tests") {
      inherit pkgs;
      inherit (p) flatnix-run seccomp-filters;
      database = p.flathub-db;
    }).all;

  # -------------------------------------------------------------- modules
  # Evaluation checks. Run `nix flake check --option allow-import-from-derivation false`
  # to also prove that evaluating them needs no IFD.
  eval-nixos =
    let
      cfg = enabled.config;
      calc = byName enabled "gnome-calculator";
      sway = byName enabled "swayimg";
      htop = byName enabled "htop";
    in
    assert lib.assertMsg (
      cfg.warnings == [ ]
    ) "eval-nixos: unexpected warnings: ${toString cfg.warnings}";
    assert lib.assertMsg (isWrapped calc) "eval-nixos: gnome-calculator is not wrapped";
    assert lib.assertMsg (isWrapped sway) "eval-nixos: swayimg is not wrapped";
    # htop is wrapped at eval time too; the builder passes it through.
    assert lib.assertMsg (htop != null) "eval-nixos: htop missing";
    assert lib.assertMsg (
      cfg.environment.etc ? "flatnix/host.json"
    ) "eval-nixos: /etc/flatnix/host.json missing";
    evalCheck "eval-nixos" cfg.system.build.toplevel.drvPath;

  # security.flatnix.desktopComponents reaches every wrapper's spec.
  eval-desktop-components =
    let
      ro = mkSystem {
        security.flatnix = {
          enable = true;
          desktopComponents = "report-only";
        };
      };
      bad = mkSystem {
        security.flatnix = {
          enable = true;
          desktopComponents = "sometimes";
        };
      };
      specOf = sys: (byName sys "swayimg").flatnixSpec;
      # security.flatnix.userLaunchers: trusted by store path, only that one
      ul = mkSystem (
        { pkgs, ... }:
        let
          mine = pkgs.makeDesktopItem {
            name = "flatnix-eval-mine";
            desktopName = "mine";
            exec = "true";
          };
          other = pkgs.makeDesktopItem {
            name = "flatnix-eval-other";
            desktopName = "other";
            exec = "true";
          };
        in
        {
          security.flatnix = {
            enable = true;
            userLaunchers = [ mine ];
          };
          environment.systemPackages = [
            mine
            other
          ];
        }
      );
      launcherSpec = n: (byName ul n).flatnixSpec.package.userLauncher;
    in
    assert lib.assertMsg (
      launcherSpec "flatnix-eval-mine.desktop" == {
        desktopIds = null;
        via = "security.flatnix.userLaunchers";
        expect = null;
      }
      && launcherSpec "flatnix-eval-other.desktop" == null
      # local-only: the other packages' apps.<pname> entries reach it
      && (byName ul "flatnix-eval-other.desktop").flatnixSpec ? launcherOverrides
    ) "eval-desktop-components: userLaunchers is not applied by store path";
    assert lib.assertMsg (
      enabled.config.security.flatnix.desktopComponents == "unsandboxed"
      && (specOf enabled).desktopComponents == "unsandboxed"
    ) "eval-desktop-components: default is not unsandboxed";
    assert lib.assertMsg (
      (specOf ro).desktopComponents == "report-only"
    ) "eval-desktop-components: report-only is not passed to the wrappers";
    assert lib.assertMsg (
      !(builtins.tryEval bad.config.security.flatnix.desktopComponents).success
    ) "eval-desktop-components: an invalid value is accepted";
    assert lib.assertMsg (
      enabled.config.system.build.flatnixReport.flatnix.sections == [ ]
    ) "eval-desktop-components: report sections without Home Manager";
    evalCheck "eval-desktop-components" (specOf ro).desktopComponents;

  # The aggregated informational warning (eval-time app IDs only).
  eval-broad-grants =
    let
      on = broadWarnings (broad { });
      revoked = broadWarnings (broad {
        security.flatnix.apps.gimp.permissions = [ "--nofilesystem=host" ];
      });
      replaced = broadWarnings (broad {
        security.flatnix.apps."org.gimp.GIMP".replacePermissions = true;
      });
    in
    assert lib.assertMsg (
      builtins.length on == 1
    ) "eval-broad-grants: expected one warning, got ${toString on}";
    assert lib.assertMsg (lib.hasInfix "gimp (org.gimp.GIMP): host" (
      builtins.head on
    )) "eval-broad-grants: gimp not listed: ${builtins.head on}";
    assert lib.assertMsg (
      !(lib.hasInfix "gnome-calculator" (builtins.head on))
    ) "eval-broad-grants: gnome-calculator listed";
    assert lib.assertMsg (revoked == [ ]) "eval-broad-grants: --nofilesystem=host not honoured";
    assert lib.assertMsg (replaced == [ ]) "eval-broad-grants: replacePermissions not honoured";
    # default false: no such warning (eval-nixos checks warnings == [ ])
    evalCheck "eval-broad-grants" (builtins.head on);

  # enable = false must not change the system at all.
  eval-nixos-disabled =
    assert lib.assertMsg (
      disabled.config.system.build.toplevel.drvPath == baseline.config.system.build.toplevel.drvPath
    ) "eval-nixos-disabled: enable = false changes the system";
    evalCheck "eval-nixos-disabled" disabled.config.system.build.toplevel.drvPath;

  # cli sandboxes (docs/cli-sandbox.md): options, warnings, wrappers with
  # priority over the original, flatnix-shell, the GUI hook leaves them
  # alone, and the Home Manager module offers the same.
  eval-cli =
    let
      tool = pkgs.writeShellScriptBin "flatnix-evaltool" "echo tool";
      sys = mkSystem {
        security.flatnix = {
          enable = true;
          cli = {
            tool = {
              package = tool;
              network = true;
            };
            dev = {
              allowNixDaemon = true;
            };
            # the built-in protection turned off: no warning (the report
            # flags it)
            open.protectHostExecuted = [ ];
          };
          cliShell.default = "tool";
        };
        nix.settings.trusted-users = [
          "root"
          "alice"
        ];
      };
      c = sys.config;
      wrapper = lib.findFirst (
        x: (x.flatnixCli.name or null) == "tool"
      ) null c.environment.systemPackages;
      shell = lib.findFirst (x: lib.getName x == "flatnix-shell") null c.environment.systemPackages;
      cliWarnings = lib.filter (lib.hasPrefix "security.flatnix.cli") c.warnings;
      bad =
        extra:
        let
          s = mkSystem { security.flatnix.cli = extra; };
        in
        lib.filter (a: !a.assertion) s.config.assertions;
      hmCli = lib.evalModules {
        specialArgs = { inherit pkgs; };
        modules = [
          self.homeManagerModules.default
          (
            { lib, ... }:
            {
              options = {
                home.packages = lib.mkOption {
                  type = lib.types.listOf lib.types.package;
                  default = [ ];
                };
                home.file = lib.mkOption {
                  type = lib.types.attrsOf (lib.types.attrsOf lib.types.anything);
                  default = { };
                };
                assertions = lib.mkOption {
                  type = lib.types.listOf lib.types.unspecified;
                  default = [ ];
                };
                warnings = lib.mkOption {
                  type = lib.types.listOf lib.types.str;
                  default = [ ];
                };
              };
              config.security.flatnix.cli.tool.package = tool;
            }
          )
        ];
      };
      hmNames = map lib.getName hmCli.config.home.packages;
    in
    assert lib.assertMsg (
      wrapper != null && wrapper.flatnixWrapped && wrapper.meta.priority < 5
    ) "eval-cli: no hiPrio wrapper for cli.tool";
    assert lib.assertMsg (shell != null) "eval-cli: flatnix-shell is not installed";
    assert lib.assertMsg (builtins.length cliWarnings == 3)
      "eval-cli: want 3 cli warnings (daemon, offline daemon, trusted users), got ${toString cliWarnings}";
    # protectHostExecuted: the documented default, not a warning
    assert lib.assertMsg (
      c.security.flatnix.cli.tool.protectHostExecuted == import ../lib/cli-host-executed.nix
      && builtins.elem ".git/hooks" c.security.flatnix.cli.tool.protectHostExecuted
      && builtins.elem ".envrc" c.security.flatnix.cli.tool.protectHostExecuted
    ) "eval-cli: protectHostExecuted does not default to lib/cli-host-executed.nix";
    assert lib.assertMsg (
      c.security.flatnix.cli.open.protectHostExecuted == [ ]
    ) "eval-cli: protectHostExecuted = [ ] is not honoured";
    assert lib.assertMsg (lib.any (lib.hasInfix "alice") cliWarnings)
      "eval-cli: trusted user not named";
    assert lib.assertMsg (bad { "bad name" = { }; } != [ ]) "eval-cli: an invalid name is accepted";
    assert lib.assertMsg (
      bad { x.programs = [ "a" ]; } != [ ]
    ) "eval-cli: programs without a package is accepted";
    assert lib.assertMsg (
      builtins.elem "flatnix-cli-tool" hmNames && builtins.elem "flatnix-shell" hmNames
    ) "eval-cli: Home Manager module does not install the cli wrapper (${toString hmNames})";
    evalCheck "eval-cli" (
      wrapper.drvPath + " " + shell.drvPath + " " + c.system.build.flatnixCliReport.drvPath
    );

  eval-home-manager-stub =
    assert lib.assertMsg (isWrapped (
      lib.findFirst (x: lib.getName x == "gnome-calculator") null hmPkgs
    )) "eval-home-manager-stub: gnome-calculator is not wrapped";
    assert lib.assertMsg (hmFailed == [ ])
      "eval-home-manager-stub: failed assertions: ${toString (map (a: a.message) hmFailed)}";
    assert lib.assertMsg (
      hmStub.config.warnings == [ ]
    ) "eval-home-manager-stub: warnings: ${toString hmStub.config.warnings}";
    evalCheck "eval-home-manager-stub" (toString (map (x: x.drvPath) hmPkgs));

  # A consumer system builds: the toplevel of the minimal system above,
  # including the wrappers of its GUI packages and /etc/flatnix/host.json.
  consumer = enabled.config.system.build.toplevel;
}
// lib.optionalAttrs pkgs.stdenv.hostPlatform.isx86_64 {
  # GPU host closures (architecture.md 6.4): with hardware.graphics the
  # roots of /run/opengl-driver and, with enable32Bit, /run/opengl-driver-32
  # (graphics-drivers-32bit) are keys of /etc/flatnix/host.json, exactly the
  # tmpfiles link targets; without enable32Bit there is no 32-bit key.
  # Evaluation only: the 32-bit Mesa closure is never built. x86_64 only:
  # enable32Bit needs the i686 package set, which other platforms lack.
  eval-graphics-32bit =
    let
      gfx =
        enable32Bit:
        mkSystem {
          security.flatnix.enable = true;
          hardware.graphics = {
            enable = true;
            inherit enable32Bit;
          };
        };
      keysOf =
        sys:
        builtins.attrNames
          (builtins.fromJSON (
            builtins.unsafeDiscardStringContext sys.config.environment.etc."flatnix/host.json".source.text
          )).closures;
      target =
        sys: p:
        builtins.unsafeDiscardStringContext
          sys.config.systemd.tmpfiles.settings.graphics-driver.${p}."L+".argument;
      on = gfx true;
      off = gfx false;
      onKeys = keysOf on;
      offKeys = keysOf off;
      is32 = lib.hasSuffix "-graphics-drivers-32bit";
      is64 = lib.hasSuffix "-graphics-drivers";
    in
    assert lib.assertMsg (lib.elem (target on "/run/opengl-driver") onKeys)
      "eval-graphics-32bit: /run/opengl-driver root not in host.json: ${toString onKeys}";
    assert lib.assertMsg (lib.elem (target on "/run/opengl-driver-32") onKeys)
      "eval-graphics-32bit: /run/opengl-driver-32 root not in host.json: ${toString onKeys}";
    assert lib.assertMsg (
      builtins.length (lib.filter is32 onKeys) == 1
    ) "eval-graphics-32bit: expected one graphics-drivers-32bit key: ${toString onKeys}";
    assert lib.assertMsg (
      lib.filter is32 offKeys == [ ] && builtins.length (lib.filter is64 offKeys) == 1
    ) "eval-graphics-32bit: without enable32Bit: ${toString offKeys}";
    assert lib.assertMsg (
      on.config.warnings == [ ]
    ) "eval-graphics-32bit: unexpected warnings: ${toString on.config.warnings}";
    evalCheck "eval-graphics-32bit" on.config.system.build.toplevel.drvPath;
}
