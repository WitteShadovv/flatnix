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
            home = {
              packages = lib.mkOption {
                type = lib.types.listOf lib.types.package;
                default = [ ];
              };
              file = lib.mkOption {
                type = lib.types.attrsOf (lib.types.attrsOf lib.types.anything);
                default = { };
              };
              # the host-portal check of the default Spawn mode
              activation = lib.mkOption {
                type = lib.types.attrsOf (lib.types.attrsOf lib.types.anything);
                default = { };
              };
            };
            assertions = lib.mkOption {
              type = lib.types.listOf lib.types.unspecified;
              default = [ ];
            };
            warnings = lib.mkOption {
              type = lib.types.listOf lib.types.str;
              default = [ ];
            };
            # Spawn (standalone mode A wiring)
            systemd.user.services = lib.mkOption {
              type = lib.types.attrsOf (lib.types.attrsOf lib.types.anything);
              default = { };
            };
            xdg.dataFile = lib.mkOption {
              type = lib.types.attrsOf (lib.types.attrsOf lib.types.anything);
              default = { };
            };
            xdg.dataHome = lib.mkOption {
              type = lib.types.str;
              default = "/home/stub/.local/share";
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
  # the opt-in: flatnix's portal also serves real Flatpak apps
  hmActivation = hm: hm.config.home.activation;
  hmExplicit = hmStub.extendModules { modules = [ { security.flatnix.spawn.enable = true; } ]; };
  hmIntercept =
    realFlatpak:
    hmStub.extendModules {
      modules = [
        {
          security.flatnix.spawn = {
            interceptFlatpakPortal = true;
            inherit realFlatpak;
          };
        }
      ];
    };

in
{
  # ------------------------------------------------------------- packages
  launcher = p.flatnix-run; # cargo test runs in checkPhase
  # The Spawn unit and CLI tests (launcher/src/spawn, launcher/tests) are
  # part of the launcher's cargo test; named separately for docs/spawn.md 10.1.
  spawn-units = p.flatnix-run;
  launcher-probe = p.flatnix-run-probe;
  inherit (p) mkprofile; # the build imports the CLI once
  inherit (p) options-doc;

  # ------------------------------------------------------------- seccomp
  # The 16 filters, then tests/run.sh's behavioural checks of every filter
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

  # Spawn needs a flatpak-portal with the CVE-2026-133845 fix (each fd
  # handle used once; docs/spawn.md 9.4): flatnix-spawn hands every fd the
  # portal gives it to the payload. Older portals fail the assertion; the
  # pinned one passes.
  eval-spawn-portal-version =
    let
      wiring = import ../modules/spawn.nix {
        inherit lib pkgs;
        cfg = { };
        realFlatpak = null;
      };
      safe = [
        "1.18.6"
        "1.18.7"
        "1.19.4"
        "1.20.0"
        "2.0"
      ];
      unsafe = [
        "1.12.0"
        "1.16.6"
        "1.18.4"
        "1.19.0"
        "1.19.3"
      ];
      spawnSystem =
        portal:
        mkSystem {
          security.flatnix = {
            enable = true;
            spawn = {
              enable = true;
              flatpakPortalPackage = portal;
            };
          };
        };
      failedFor = portal: lib.filter (a: !a.assertion) (spawnSystem portal).config.assertions;
      old = failedFor (pkgs.flatpak // { version = "1.16.6"; });
      pinned = failedFor pkgs.flatpak;
    in
    assert lib.assertMsg (lib.all wiring.portalVersionSafe safe)
      "eval-spawn-portal-version: a fixed version is refused";
    assert lib.assertMsg (
      !(lib.any wiring.portalVersionSafe unsafe)
    ) "eval-spawn-portal-version: a vulnerable version is accepted";
    assert lib.assertMsg (lib.any (
      a: lib.hasInfix "CVE-2026-133845" a.message
    ) old) "eval-spawn-portal-version: flatpak-portal 1.16.6 passes the assertions";
    assert lib.assertMsg (pinned == [ ])
      "eval-spawn-portal-version: the pinned flatpak fails: ${toString (map (a: a.message) pinned)}";
    evalCheck "eval-spawn-portal-version" (lib.getVersion pkgs.flatpak);

  # enable = false must not change the system at all.
  eval-nixos-disabled =
    assert lib.assertMsg (
      disabled.config.system.build.toplevel.drvPath == baseline.config.system.build.toplevel.drvPath
    ) "eval-nixos-disabled: enable = false changes the system";
    evalCheck "eval-nixos-disabled" disabled.config.system.build.toplevel.drvPath;

  eval-home-manager-stub =
    assert lib.assertMsg (isWrapped (
      lib.findFirst (x: lib.getName x == "gnome-calculator") null hmPkgs
    )) "eval-home-manager-stub: gnome-calculator is not wrapped";
    assert lib.assertMsg (hmFailed == [ ])
      "eval-home-manager-stub: failed assertions: ${toString (map (a: a.message) hmFailed)}";
    assert lib.assertMsg (
      hmStub.config.warnings == [ ]
    ) "eval-home-manager-stub: warnings: ${toString hmStub.config.warnings}";
    assert lib.assertMsg (lib.hasSuffix "/bin/flatnix-spawn-program" (
      lib.findFirst (lib.hasPrefix "FLATPAK=") ""
        hmStub.config.systemd.user.services.flatnix-flatpak-portal.Service.Environment
    )) "eval-home-manager-stub: Spawn (on by default) does not wire flatpak-portal to flatnix-spawn";
    # default: flatnix apps only; a host Flatpak's portal found at
    # activation turns Spawn off with a warning (docs/spawn.md 2.4) and
    # flatnix's service file is taken out again after linkGeneration
    assert lib.assertMsg (lib.all
      (t: lib.hasInfix t (hmActivation hmStub).flatnixSpawnHostPortal.data or "")
      [
        "org.freedesktop.portal.Flatpak.service"
        "warnEcho"
        "Spawn for flatnix apps is OFF"
        "Chromium-family browsers are not wrapped by flatnix"
        "security.flatnix.spawn.interceptFlatpakPortal = true;"
        "security.flatnix.spawn.realFlatpak"
        "security.flatnix.spawn.enable = false;"
      ]
    ) "eval-home-manager-stub: the default host-portal check does not warn";
    assert lib.assertMsg (
      !(lib.hasInfix "exit 1" (hmActivation hmStub).flatnixSpawnHostPortal.data)
    ) "eval-home-manager-stub: the default host-portal check can fail the activation";
    assert lib.assertMsg (lib.hasInfix
      "/home/stub/.local/share/dbus-1/services/org.freedesktop.portal.Flatpak.service"
      ((hmActivation hmStub).flatnixSpawnHostPortalRemove.data or "")
    ) "eval-home-manager-stub: flatnix's service file is not taken out when a host portal is found";
    assert lib.assertMsg (
      (hmActivation hmStub).flatnixSpawnHostPortalRemove.after == [ "linkGeneration" ]
    ) "eval-home-manager-stub: the service file is taken out before it is linked";
    # an explicit spawn.enable = true: a host portal fails the activation
    assert lib.assertMsg (lib.hasInfix "exit 1" (
      (hmActivation hmExplicit).flatnixSpawnHostPortal.data or ""
    )) "eval-home-manager-stub: explicit spawn.enable = true does not fail on a host portal";
    assert lib.assertMsg (
      !((hmActivation hmExplicit) ? flatnixSpawnHostPortalRemove)
    ) "eval-home-manager-stub: explicit spawn.enable = true still removes the service file";
    assert lib.assertMsg (
      hmStub.config.security.flatnix.spawn.available
      && !(hmStub.extendModules { modules = [ { security.flatnix.spawn.enable = false; } ]; })
      .config.security.flatnix.spawn.available
    ) "eval-home-manager-stub: spawn.available is wrong";
    assert lib.assertMsg (
      (hmIntercept "/usr/bin/flatpak").config.home.activation == { }
    ) "eval-home-manager-stub: host-portal check with interceptFlatpakPortal";
    assert lib.assertMsg (
      lib.filter (a: !a.assertion) (hmIntercept "/usr/bin/flatpak").config.assertions == [ ]
    ) "eval-home-manager-stub: interceptFlatpakPortal with realFlatpak fails an assertion";
    assert lib.assertMsg (lib.any (a: !a.assertion && lib.hasInfix "needs" a.message)
      (hmIntercept null).config.assertions
    ) "eval-home-manager-stub: interceptFlatpakPortal without realFlatpak is accepted";
    evalCheck "eval-home-manager-stub" (toString (map (x: x.drvPath) hmPkgs));

  # Spawn modes (docs/spawn.md 2.2, 2.4). Default: flatnix's own portal
  # unit, the system Flatpak's flatpak-portal.service gets no drop-in. With
  # services.flatpak.enable and no choice (owner decision D2a, option B):
  # no error, nothing wired, Spawn unavailable, one warning that names
  # what it affects and both settings. An explicit spawn.enable = true
  # there is an evaluation error. interceptFlatpakPortal (needs
  # services.flatpak.enable): the drop-in, no own unit.
  eval-spawn-modes =
    let
      svcs = sys: sys.config.systemd.user.services;
      failed = sys: lib.filter (a: !a.assertion) sys.config.assertions;
      flatpakFLATPAK = sys: (svcs sys).flatpak-portal.environment.FLATPAK or null;
      ownUnit = sys: (svcs sys) ? flatnix-flatpak-portal;
      ownDbus =
        sys:
        lib.any (
          p: lib.hasPrefix "org.freedesktop.portal.Flatpak.service" (p.name or "")
        ) sys.config.services.dbus.packages;
      withFlatpak = extra: mkSystem (lib.recursiveUpdate { services.flatpak.enable = true; } extra);
      fpDefault = withFlatpak { security.flatnix.enable = true; };
      fpIntercept = withFlatpak {
        security.flatnix = {
          enable = true;
          spawn.interceptFlatpakPortal = true;
        };
      };
      fpOff = withFlatpak {
        security.flatnix = {
          enable = true;
          spawn.enable = false;
        };
      };
      fpExplicit = withFlatpak {
        security.flatnix = {
          enable = true;
          spawn.enable = true;
        };
      };
      spawnWarnings = sys: lib.filter (lib.hasInfix "Spawn for flatnix apps is OFF") sys.config.warnings;
      fpWarning = lib.concatStrings (spawnWarnings fpDefault);
      spawnOf = sys: {
        inherit (sys.config.security.flatnix.spawn) available status;
      };
      noFpIntercept = mkSystem {
        security.flatnix = {
          enable = true;
          spawn.interceptFlatpakPortal = true;
        };
      };
    in
    assert lib.assertMsg (
      ownUnit enabled && ownDbus enabled
    ) "eval-spawn-modes: default without Flatpak has no flatnix-flatpak-portal unit or D-Bus file";
    assert lib.assertMsg
      (lib.hasSuffix "/bin/flatnix-spawn-program" enabled.config.systemd.user.services.flatnix-flatpak-portal.environment.FLATPAK)
      "eval-spawn-modes: flatnix-flatpak-portal does not run flatnix-spawn";
    assert lib.assertMsg (
      flatpakFLATPAK enabled == null && flatpakFLATPAK fpDefault == null
    ) "eval-spawn-modes: default mode adds a drop-in to flatpak-portal.service";
    assert lib.assertMsg (
      !(ownUnit fpDefault) && !(ownDbus fpDefault)
    ) "eval-spawn-modes: default mode with Flatpak adds a competing portal";
    assert lib.assertMsg (failed fpDefault == [ ])
      "eval-spawn-modes: default with Flatpak fails: ${toString (map (a: a.message) (failed fpDefault))}";
    assert lib.assertMsg (lib.length (spawnWarnings fpDefault) == 1)
      "eval-spawn-modes: default with Flatpak: not exactly one Spawn warning: ${toString fpDefault.config.warnings}";
    assert lib.assertMsg (lib.all (t: lib.hasInfix t fpWarning) [
      "services.flatpak.enable is on"
      "flatnix-flatpak-portal) is not installed"
      "Chromium-family browsers are not wrapped by flatnix"
      "Electron apps run with their inner (Chromium) sandbox disabled"
      "pressure-vessel (Proton >= 5.13, the Steam"
      "real Flatpak apps are"
      "security.flatnix.spawn.interceptFlatpakPortal = true;"
      "passes the Spawn calls of real Flatpak apps on to"
      "security.flatnix.spawn.enable = false;"
    ]) "eval-spawn-modes: the Spawn warning lacks a part:\n${fpWarning}";
    assert lib.assertMsg
      (
        spawnOf fpDefault == {
          available = false;
          status = "off (Flatpak enabled, see warning)";
        }
      )
      "eval-spawn-modes: default with Flatpak: spawn.available/status ${builtins.toJSON (spawnOf fpDefault)}";
    assert lib.assertMsg (
      fpDefault.config.system.build.flatnixReport.flatnix.spawn == spawnOf fpDefault
    ) "eval-spawn-modes: the report does not get the Spawn status";
    assert lib.assertMsg
      ((spawnOf enabled).available && (spawnOf fpIntercept).available && !(spawnOf fpOff).available)
      "eval-spawn-modes: spawn.available is wrong without Flatpak, with interception or with spawn.enable = false";
    assert lib.assertMsg
      (spawnWarnings enabled == [ ] && spawnWarnings fpIntercept == [ ] && spawnWarnings fpOff == [ ])
      "eval-spawn-modes: a Spawn warning without a system Flatpak, with interception or with spawn.enable = false";
    assert lib.assertMsg (lib.any (a: lib.hasInfix "spawn.enable = true is set explicitly" a.message) (
      failed fpExplicit
    )) "eval-spawn-modes: an explicit spawn.enable = true next to services.flatpak.enable evaluates";
    assert lib.assertMsg (failed fpIntercept == [ ] && failed fpOff == [ ])
      "eval-spawn-modes: a valid choice fails: ${
        toString (map (a: a.message) (failed fpIntercept ++ failed fpOff))
      }";
    assert lib.assertMsg (lib.hasSuffix "/bin/flatnix-spawn-program" (
      toString (flatpakFLATPAK fpIntercept)
    )) "eval-spawn-modes: interceptFlatpakPortal adds no drop-in";
    assert lib.assertMsg (
      !(ownUnit fpIntercept) && !(ownDbus fpIntercept)
    ) "eval-spawn-modes: interceptFlatpakPortal also adds flatnix's own portal";
    assert lib.assertMsg (
      flatpakFLATPAK fpOff == null && !(ownUnit fpOff)
    ) "eval-spawn-modes: spawn.enable = false still wires a portal";
    assert lib.assertMsg (lib.any (a: lib.hasInfix "services.flatpak.enable: it changes" a.message) (
      failed noFpIntercept
    )) "eval-spawn-modes: interceptFlatpakPortal without services.flatpak.enable is accepted";
    evalCheck "eval-spawn-modes" fpIntercept.config.systemd.user.services.flatpak-portal.environment.FLATPAK;

  # The report with Spawn given way to a system Flatpak (docs/spawn.md
  # 2.4): one top-level line, and a CHECK on each app whose profile asks
  # for Spawn (swayimg: apps.swayimg.spawn = "sandbox"), none on the others.
  spawn-report =
    let
      sys = mkSystem {
        services.flatpak.enable = true;
        security.flatnix = {
          enable = true;
          apps.swayimg.spawn = "sandbox";
        };
      };
      r = sys.config.system.build.flatnixReport;
    in
    pkgs.runCommand "flatnix-spawn-report-test" { } ''
      cat ${r}/report.txt
      head -n 1 ${r}/report.txt | grep -qx 'Spawn: off (Flatpak enabled, see warning)'
      [ "$(grep -c 'CHECK: Spawn access' ${r}/report.txt)" = 1 ]
      grep 'CHECK: Spawn access sandbox but Spawn is off (Flatpak enabled, see warning)' ${r}/report.txt | grep -q swayimg
      grep -q '"available": false' ${r}/report.json
      touch $out
    '';

  # Default Spawn mode on NixOS, a Flatpak portal from a package without
  # services.flatpak.enable (docs/spawn.md 2.2, 12): the system's build-time
  # check fails with the choices, for a user's packages (built for real:
  # same system path as `consumer`) and for environment.systemPackages
  # (system.path is one of the checked packages); flatnix's own service file
  # and a system without such a package pass.
  spawn-portal-conflict =
    let
      checkOf =
        sys:
        lib.findFirst (c: lib.getName c == "flatnix-spawn-portal-conflict") null sys.config.system.checks;
      userFlatpak = mkSystem (
        { pkgs, ... }:
        {
          security.flatnix.enable = true;
          users.users.alice = {
            isNormalUser = true;
            packages = [ pkgs.flatpak ];
          };
        }
      );
      sysFlatpak = mkSystem (
        { pkgs, ... }:
        {
          security.flatnix.enable = true;
          environment.systemPackages = [ pkgs.flatpak ];
        }
      );
      fpIntercept = mkSystem {
        services.flatpak.enable = true;
        security.flatnix = {
          enable = true;
          spawn.interceptFlatpakPortal = true;
        };
      };
      userFailure = pkgs.testers.testBuildFailure (checkOf userFlatpak);
    in
    assert lib.assertMsg (checkOf enabled != null) "spawn-portal-conflict: no check in default mode";
    assert lib.assertMsg (
      checkOf fpIntercept == null
    ) "spawn-portal-conflict: check also runs with interceptFlatpakPortal";
    assert lib.assertMsg (lib.elem (toString sysFlatpak.config.system.path) (checkOf sysFlatpak)
    .packages) "spawn-portal-conflict: system.path is not checked";
    assert lib.assertMsg (lib.elem (toString pkgs.flatpak) (checkOf userFlatpak)
    .packages) "spawn-portal-conflict: users.users.*.packages are not checked";
    pkgs.runCommand "flatnix-spawn-portal-conflict-test"
      {
        passing = checkOf enabled;
      }
      ''
        grep -q 'org.freedesktop.portal.Flatpak.service' ${userFailure}/testBuildFailure.log
        grep -q 'interceptFlatpakPortal = true' ${userFailure}/testBuildFailure.log
        grep -q 'spawn.enable = false' ${userFailure}/testBuildFailure.log
        [ "$(cat ${userFailure}/testBuildFailure.exit)" = 1 ]
        touch $out
      '';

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
