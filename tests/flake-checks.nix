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

  # compare.py, its tests and the captures (no Markdown: see `hygiene`)
  probeCompareSrc = lib.fileset.toSource {
    root = root + "/tests/probe";
    fileset = lib.fileset.unions [
      (root + "/tests/probe/compare.py")
      (root + "/tests/probe/scrub.py")
      (root + "/tests/probe/test_scrub.py")
      (root + "/tests/probe/parity-allow.json")
      (root + "/tests/probe/parity-allow-vm.json")
      (lib.fileset.fileFilter (f: f.hasExt "json") (root + "/tests/probe/reference"))
    ];
  };

  # launcher_stamp.py's age check: the stamp and VERSION, at their paths
  probeStampSrc = lib.fileset.toSource {
    inherit root;
    fileset = lib.fileset.unions [
      (root + "/VERSION")
      (root + "/tests/probe/launcher_stamp.py")
      (root + "/tests/probe/test_launcher_stamp.py")
      (root + "/tests/probe/reference/launcher-src.sha256")
    ];
  };

  # Evaluation-only check: forces `value` (a string, typically a drvPath)
  # while evaluating the check and records it without depending on it.
  evalCheck =
    name: value:
    pkgs.runCommand "flatnix-${name}" { value = builtins.unsafeDiscardStringContext value; } ''
      printf '%s\n' "$value" > $out
    '';

  # The flake's package set for every test system (./shared-pkgs.nix).
  sharedPkgs = import ./shared-pkgs.nix pkgs;

  # A minimal NixOS system (container: no kernel, no bootloader) that imports
  # the flake's module exactly as an external consumer would.
  mkSystem =
    extra:
    nixpkgs.lib.nixosSystem {
      modules = [
        sharedPkgs
        self.nixosModules.default
        (
          { pkgs, ... }:
          {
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
      sharedPkgs
      (
        { pkgs, ... }:
        {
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
  # The stub options are shared with eval-cli.
  hmStubOptions =
    { lib, ... }:
    {
      options = {
        home = {
          packages = lib.mkOption {
            type = lib.types.listOf lib.types.package;
            default = [ ];
          };
          # Home Manager's own home.file entry, as far as the module reads
          # it: `target` defaults to the attribute name and `text` becomes
          # `source` (pkgs.writeTextFile), so that a test without `target`
          # behaves as it does with the real Home Manager
          file = lib.mkOption {
            type = lib.types.attrsOf (
              lib.types.submodule (
                { name, config, ... }:
                {
                  freeformType = lib.types.attrsOf lib.types.anything;
                  options = {
                    enable = lib.mkOption {
                      type = lib.types.bool;
                      default = true;
                    };
                    target = lib.mkOption {
                      type = lib.types.str;
                      default = name;
                    };
                    text = lib.mkOption {
                      type = lib.types.nullOr lib.types.lines;
                      default = null;
                    };
                    source = lib.mkOption { type = lib.types.path; };
                  };
                  config.source = lib.mkIf (config.text != null) (
                    lib.mkDefault (
                      pkgs.writeTextFile {
                        name = "hm-stub-" + lib.strings.sanitizeDerivationName name;
                        inherit (config) text;
                      }
                    )
                  );
                }
              )
            );
            default = { };
          };
          sessionVariables = lib.mkOption {
            type = lib.types.attrsOf lib.types.anything;
            default = { };
          };
          # the permission manifest (docs/updates.md 2)
          extraBuilderCommands = lib.mkOption {
            type = lib.types.lines;
            default = "";
          };
          # home-path's dependency on the app index (one package per app ID)
          extraProfileCommands = lib.mkOption {
            type = lib.types.lines;
            default = "";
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
    };
  hmStub = lib.evalModules {
    specialArgs = { inherit pkgs; };
    modules = [
      self.homeManagerModules.default
      hmStubOptions
      {
        security.flatnix.enable = true;
        home.packages = [
          pkgs.gnome-calculator
          pkgs.ripgrep
        ];
      }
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
  # The launcher's fixed portal allow-list (PORTAL_INTERFACES in
  # launcher/src/run/proxy.rs) lists every portal interface of nixpkgs'
  # xdg-desktop-portal but DynamicLauncher. At launch the launcher adds the
  # host's newer ones (host_portal_interfaces); the fixed list is what a
  # host without interface files gets, and this fails when a nixpkgs bump
  # brings a portal interface the list misses.
  portal-interfaces = pkgs.runCommand "flatnix-portal-interfaces" { } ''
    # only the PORTAL_INTERFACES block: other lists in proxy.rs name
    # portal interfaces too
    sed -n '/^pub const PORTAL_INTERFACES/,/^];/p' ${root + "/launcher/src/run/proxy.rs"} > list
    [ -s list ] || { echo "PORTAL_INTERFACES not found in proxy.rs"; exit 1; }
    missing=0
    for f in ${pkgs.xdg-desktop-portal}/share/dbus-1/interfaces/org.freedesktop.portal.*.xml; do
      i=$(basename "$f" .xml)
      [ "$i" = org.freedesktop.portal.DynamicLauncher ] && continue
      if ! grep -qF "\"$i\"," list; then
        echo "PORTAL_INTERFACES misses $i (xdg-desktop-portal ${pkgs.xdg-desktop-portal.version})"
        missing=1
      fi
    done
    [ "$missing" = 0 ]
    echo ok > $out
  '';
  launcher-probe = p.flatnix-run-probe;
  inherit (p) mkprofile; # the build imports the CLI once
  inherit (p) options-doc;
  # Every component has the project version (docs/releasing.md 1.1): the
  # packages read VERSION, and the launcher's Cargo.toml, whose copy cargo
  # needs, matches it (`just hygiene` checks the other copies,
  # scripts/version.py).
  eval-versions =
    let
      version = lib.fileContents (root + "/VERSION");
      got = {
        "flatnix-run" = p.flatnix-run.version;
        "flatnix-run-probe" = p.flatnix-run-probe.version;
        "flatnix-mkprofile" = lib.getVersion p.mkprofile;
        "flatnix-migrate" = lib.getVersion p.flatnix-migrate;
        "flatnix-seccomp-gen" = lib.head (lib.splitString "-flatpak." p.seccomp-gen.version);
        "launcher/Cargo.toml" = (lib.importTOML (root + "/launcher/Cargo.toml")).package.version;
      };
      wrong = lib.filterAttrs (_: v: v != version) got;
    in
    assert lib.assertMsg (
      wrong == { }
    ) "eval-versions: VERSION is ${version}, but: ${builtins.toJSON wrong}";
    evalCheck "eval-versions" version;

  # ------------------------------------------------------------- seccomp
  # The 48 filters (16 Flatpak, 16 flatnix-only userns, 16 flatnix-only nsnomount), then tests/run.sh's behavioural checks of every filter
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
        ${lib.optionalString (system == "x86_64-linux") ''
          # the i386 ABI of the multiarch filters (seccomp/tests/probe32.nix)
          export FLATNIX_SECCOMP_PROBE32=${
            pkgs.pkgsi686Linux.callPackage (root + "/seccomp/tests/probe32.nix") { }
          }/bin/flatnix-seccomp-probe32
        ''}
        bash ${root + "/seccomp/tests"}/run.sh ${p.seccomp-filters} | tee $out
      '';
  # The generator under ASan and UBSan (seccomp/sanitizers.nix); built by
  # the weekly fuzz workflow, not by every CI run.
  seccomp-sanitizers = pkgs.callPackage (root + "/seccomp/sanitizers.nix") {
    flatnix-seccomp-gen = p.seccomp-gen;
    flatnix-seccomp-filters = p.seccomp-filters;
  };

  # --------------------------------------------------------------- probe
  # compare.py's own tests, and every checked-in flatnix capture held to
  # its Flatpak capture: nothing more permissive than what PARITY.md
  # explains (parity-allow.json). vm-sandbox holds a fresh capture to the
  # same rules.
  # The captures are compared with each other, so they only mean something
  # while they are recent: captures from before the previous release line
  # fail (tests/probe/launcher_stamp.py --check-age, tests/probe/README.md).
  probe-compare = pkgs.runCommand "flatnix-probe-compare" { nativeBuildInputs = [ pkgs.python3 ]; } ''
    d=${probeCompareSrc}
    s=${probeStampSrc}
    python3 -I -B $d/test_scrub.py 2>&1 | tee $out
    python3 -I -B $s/tests/probe/test_launcher_stamp.py 2>&1 | tee -a $out
    python3 -I -B $s/tests/probe/launcher_stamp.py --check-age | tee -a $out
    for app in org.gnome.Calculator org.gnome.TextEditor de.haeckerfelix.Fragments org.videolan.VLC; do
      python3 -I -B $d/compare.py --host $d/reference/host.json --allow $d/parity-allow.json \
        --fail-on-more-permissive $d/reference/flatpak-$app.json $d/reference/flatnix-$app.json | tee -a $out
    done
  '';

  # ------------------------------------------------------------------ db
  inherit (p) flathub-db;
  db-units =
    pkgs.runCommand "flatnix-db-units"
      {
        nativeBuildInputs = [
          (pkgs.python3.withPackages (ps: [ ps.pygobject3 ]))
          # test_provenance.py: throwaway keys (gpg) and the scraper's gpgv
          pkgs.gnupg
        ];
      }
      ''
        cp -r ${
          lib.fileset.toSource {
            inherit root;
            fileset = lib.fileset.unions [
              (root + "/db/scrape.py")
              (root + "/db/gvariant.py")
              (root + "/db/check_aliases.py")
              (root + "/db/changes.py")
              (root + "/db/update.sh")
              (root + "/db/flathub.gpg")
              (root + "/db/tests/test_units.py")
              (root + "/db/tests/test_provenance.py")
              (root + "/db/tests/validate.py")
              (root + "/db/tests/check_glib.py")
              (root + "/db/tests/fixtures")
              (root + "/db/tests/test_check_aliases.py")
              # check_aliases.py --fix-renames checks IDs with these
              (lib.fileset.fileFilter (f: f.hasExt "py") (root + "/lib/mkprofile/flatnix_mkprofile"))
              (root + "/lib/data/escape-bus-names.json")
              (root + "/lib/data/host-exec-locations.json")
            ];
          }
        }/. .
        chmod -R u+w .
        # GLib (PyGObject) is the oracle: the keyfile differential and the
        # GVariant fuzz of the committed fixtures (offline).
        python3 -I -B db/tests/test_units.py --require-glib | tee $out
        # db/check_aliases.py (lib/data/aliases.json against Flathub and
        # nixpkgs), with fixtures and no network
        python3 -I -B db/tests/test_check_aliases.py 2>&1 | tee -a $out
        # the summary's signature (throwaway keys and Flathub's pinned one),
        # the change set and update.sh --validate (offline)
        python3 -I -B db/tests/test_provenance.py 2>&1 | tee -a $out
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

  # The builder's (Python) and the launcher's (Rust) ports of Flatpak's
  # permission parser agree with each other and with `flatpak override`
  # (in a temporary home and installation) on every Flathub app's
  # finish-args, the shared vectors and a mutated corpus
  # (tests/context-parity.py).
  context-parity =
    pkgs.runCommand "flatnix-context-parity" { nativeBuildInputs = [ pkgs.python3 ]; }
      ''
        python3 -I -B ${root + "/tests/context-parity.py"} ${p.mkprofile}/lib/flatnix-mkprofile \
          ${p.flatnix-run}/bin/flatnix-profile-tool ${pkgs.flatpak}/bin/flatpak \
          ${p.flathub-db}/share/flatnix/flathub-permissions.json \
          ${root + "/tests/fixtures/flatpak-vectors.json"} | tee $out
      '';

  # ------------------------------------------------------------------ dbus
  # D-Bus proxy parity with Flatpak (tests/proxy_parity.py): for every app of
  # the Flathub database, the launcher's xdg-dbus-proxy rules are Flatpak's
  # but for the documented differences, and the real proxy answers a sample
  # of apps' bus-name requests as it does under Flatpak's rules. The tray
  # case: an app (com.protonvpn.www) whose tray item name lies outside its
  # Flathub grants, from a real wrapper, without and with an --own-name
  # grant for that name.
  proxy-parity =
    let
      fl = self.lib.${system};
      trayApp = pkgs.runCommand "flatnix-parity-tray-1" { } ''
        mkdir -p $out/bin $out/share/applications
        printf '#!/bin/sh\n' > $out/bin/parity-tray
        chmod +x $out/bin/parity-tray
        printf '[Desktop Entry]\nType=Application\nName=tray\nExec=parity-tray\n' \
          > $out/share/applications/parity-tray.desktop
      '';
      wrapTray =
        permissions:
        fl.wrapPackage {
          package = trayApp;
          appId = "com.protonvpn.www";
          inherit permissions;
        };
      profileOf = w: "${w}/share/flatnix/com.protonvpn.www.profile.json";
      py = pkgs.python3.withPackages (ps: [
        ps.dbus-python
        ps.pygobject3
      ]);
    in
    pkgs.runCommand "flatnix-proxy-parity" { nativeBuildInputs = [ py ]; } ''
      python3 -I -B ${root + "/tests/proxy_parity.py"} \
        --mkprofile ${p.mkprofile}/lib/flatnix-mkprofile \
        --db ${p.flathub-db}/share/flatnix \
        --launcher ${p.flatnix-run}/bin/flatnix-run \
        --profile ${profileOf (wrapTray [ ])} \
        --granted-profile ${
          profileOf (wrapTray [ "--own-name=org.kde.StatusNotifierItem-proton.vpn.app.*" ])
        } \
        --dbus-daemon ${pkgs.dbus}/bin/dbus-daemon | tee $out
    '';

  # -------------------------------------------------------------- modules
  override-precedence = import ./eval/precedence.nix { inherit pkgs mkSystem; };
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

  # security.flatnix.desktopComponents reaches every wrapper's spec; the
  # default is "sandboxed" (detected components are sandboxed), and the
  # old default "unsandboxed" still leaves them unwrapped.
  eval-desktop-components =
    let
      ro = mkSystem {
        security.flatnix = {
          enable = true;
          desktopComponents = "sandboxed";
        };
      };
      unsb = mkSystem {
        security.flatnix = {
          enable = true;
          desktopComponents = "unsandboxed";
        };
      };
      # the deprecated name of "sandboxed": it works, and the wrappers get
      # the new name (its warning: eval-warnings)
      old = mkSystem {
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
      enabled.config.security.flatnix.desktopComponents == "sandboxed"
      && (specOf enabled).desktopComponents == "sandboxed"
    ) "eval-desktop-components: default is not sandboxed";
    assert lib.assertMsg (
      (specOf unsb).desktopComponents == "unsandboxed"
    ) "eval-desktop-components: unsandboxed is not passed to the wrappers";
    assert lib.assertMsg (
      (specOf old).desktopComponents == "sandboxed"
    ) "eval-desktop-components: report-only is not passed on as sandboxed";
    assert lib.assertMsg (
      (specOf ro).desktopComponents == "sandboxed"
    ) "eval-desktop-components: sandboxed is not passed to the wrappers";
    assert lib.assertMsg (
      !(builtins.tryEval bad.config.security.flatnix.desktopComponents).success
    ) "eval-desktop-components: an invalid value is accepted";
    assert lib.assertMsg (
      enabled.config.system.build.flatnixReport.flatnix.sections == [ ]
    ) "eval-desktop-components: report sections without Home Manager";
    evalCheck "eval-desktop-components" (specOf unsb).desktopComponents;

  # The eval-time check of apps.<name>.permissions (interfaces.md 5.3): the
  # options the build-time parser accepts, and no others.
  eval-finish-arg-type =
    let
      inherit
        (import ../modules/common-options.nix {
          inherit lib pkgs;
          variant = "nixos";
        })
        finishArgType
        ;
      good = [
        "--share-if=network:has-wayland"
        "--socket-if=wayland:true"
        "--device-if=usb:has-usb-device"
        "--allow-if=bluetooth:false"
        "--usb-list=vnd:0fd9;!all;"
        "--usb-list=# devices\ncls:0e:*\n"
        "--no-desktop"
      ];
      bad = [
        "--env-fd=3"
        "--usb-list-file=/x"
        "--require-version=1.0"
        "--no-desktop=1"
        "--share"
        "--share-if"
      ];
      wrong = lib.filter (s: !finishArgType.check s) good ++ lib.filter finishArgType.check bad;
    in
    assert lib.assertMsg (wrong == [ ]) "eval-finish-arg-type: misjudged ${toString wrong}";
    evalCheck "eval-finish-arg-type" (toString good);

  # The aggregated informational warning (eval-time app IDs only).
  eval-broad-grants =
    let
      base = broad { };
      on = broadWarnings base;
      revokedSys = broad {
        security.flatnix.apps.gimp.permissions = [ "--nofilesystem=host" ];
      };
      revoked = broadWarnings revokedSys;
      replaced = broadWarnings (broad {
        security.flatnix.apps."org.gimp.GIMP".replacePermissions = true;
      });
      # broadGrantsCheck (docs/security-tradeoffs.md 4.2; the build-time
      # check itself is lib-tests broad-grants-check): the default adds
      # nothing to a wrapper's spec, and the option and the app-ID-keyed
      # acknowledgement reach every wrapper's spec, since app IDs are
      # resolved at build time
      specOf = sys: n: (byName sys n).flatnixSpec;
      offSys = broad { security.flatnix.broadGrantsCheck = "off"; };
      checked = broad {
        security.flatnix = {
          broadGrantsCheck = "error";
          apps."org.gimp.GIMP".acknowledgedBroadGrants = [ "host" ];
        };
      };
      # the library's function forms (docs/interfaces.md 4) take both as
      # arguments
      fl = self.lib.${system};
      fnArgs = {
        package = pkgs.gimp;
        broadGrantsCheck = "error";
        acknowledgedBroadGrants = [ "host" ];
      };
      fnSpecs = {
        wrapPackage = (fl.wrapPackage fnArgs).flatnixSpec;
        mkProfile = (fl.mkProfile fnArgs).flatnix;
      };
      fnDefaults = {
        wrapPackage = (fl.wrapPackage { package = pkgs.gimp; }).flatnixSpec;
        mkProfile = (fl.mkProfile { package = pkgs.gimp; }).flatnix;
      };
      fnWrong = lib.attrNames (
        lib.filterAttrs (
          _: spec:
          spec.broadGrantsCheck or null != "error"
          || spec.overrides.gimp.acknowledgedBroadGrants or null != [ "host" ]
        ) fnSpecs
      );
      fnDefaultWrong = lib.attrNames (
        lib.filterAttrs (
          _: spec: spec ? broadGrantsCheck || (spec.overrides.gimp or { }) ? acknowledgedBroadGrants
        ) fnDefaults
      );
    in
    assert lib.assertMsg (fnWrong == [ ])
      "eval-broad-grants: broadGrantsCheck or acknowledgedBroadGrants does not reach the spec of ${toString fnWrong}";
    assert lib.assertMsg (
      fnDefaultWrong == [ ]
    ) "eval-broad-grants: the default changes the spec of ${toString fnDefaultWrong}";
    assert lib.assertMsg (
      !((specOf base "gimp") ? broadGrantsCheck)
      && !((specOf revokedSys "gimp").overrides.gimp ? acknowledgedBroadGrants)
    ) "eval-broad-grants: the default changes the wrapper spec";
    assert lib.assertMsg (
      (byName offSys "gimp").drvPath == (byName base "gimp").drvPath
    ) "eval-broad-grants: broadGrantsCheck = \"off\" rebuilds the wrapper";
    assert lib.assertMsg (
      (specOf checked "gimp").broadGrantsCheck == "error"
      && (specOf checked "swayimg").broadGrantsCheck == "error"
    ) "eval-broad-grants: broadGrantsCheck does not reach the spec";
    assert lib.assertMsg (
      (specOf checked "swayimg").overrides."org.gimp.GIMP".acknowledgedBroadGrants == [ "host" ]
    ) "eval-broad-grants: acknowledgedBroadGrants does not reach the spec";
    # an acknowledged grant is not warned about either
    assert lib.assertMsg (
      broadWarnings checked == [ ]
    ) "eval-broad-grants: acknowledged grant still warned: ${toString (broadWarnings checked)}";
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

  # strictness = "narrowed" (docs/security-tradeoffs.md 4.14; the builder
  # side is the Narrowing unit tests): the default adds nothing to a
  # wrapper's spec and rebuilds nothing; the global option, the per-app one
  # and the library's function arguments reach the spec.
  eval-narrowing =
    let
      base = broad { };
      specOf = sys: n: (byName sys n).flatnixSpec;
      explicit = broad { security.flatnix.strictness = "flathub"; };
      global = broad { security.flatnix.strictness = "narrowed"; };
      perApp = broad {
        security.flatnix.apps = {
          gimp.strictness = "narrowed";
          "org.example.Other".strictness = "flathub";
        };
      };
      fl = self.lib.${system};
      fnSpecs = {
        wrapPackage =
          (fl.wrapPackage {
            package = pkgs.gimp;
            strictness = "narrowed";
          }).flatnixSpec;
        mkProfile =
          (fl.mkProfile {
            package = pkgs.gimp;
            strictness = "narrowed";
          }).flatnix;
      };
      fnDefaults = {
        wrapPackage = (fl.wrapPackage { package = pkgs.gimp; }).flatnixSpec;
        mkProfile = (fl.mkProfile { package = pkgs.gimp; }).flatnix;
      };
      hasStrictness =
        spec: spec ? strictness || lib.any (e: e ? strictness) (lib.attrValues (spec.overrides or { }));
      fnWrong = lib.attrNames (
        lib.filterAttrs (_: spec: spec.overrides.gimp.strictness or null != "narrowed") fnSpecs
      );
      fnDefaultWrong = lib.attrNames (lib.filterAttrs (_: hasStrictness) fnDefaults);
    in
    assert lib.assertMsg (
      !(hasStrictness (specOf base "gimp")) && !(hasStrictness (specOf base "swayimg"))
    ) "eval-narrowing: the default changes the wrapper spec";
    assert lib.assertMsg (
      (byName explicit "gimp").drvPath == (byName base "gimp").drvPath
    ) "eval-narrowing: strictness = \"flathub\" rebuilds the wrapper";
    assert lib.assertMsg (
      (specOf global "gimp").strictness or null == "narrowed"
      && (specOf global "swayimg").strictness or null == "narrowed"
    ) "eval-narrowing: the global strictness does not reach the spec";
    assert lib.assertMsg (
      (specOf perApp "gimp").overrides.gimp.strictness or null == "narrowed"
      && !((specOf perApp "gimp") ? strictness)
    ) "eval-narrowing: apps.<name>.strictness does not reach the spec";
    assert lib.assertMsg (
      (specOf perApp "swayimg").overrides."org.example.Other".strictness or null == "flathub"
    ) "eval-narrowing: an app-ID-keyed strictness does not reach every spec";
    assert lib.assertMsg (
      fnWrong == [ ]
    ) "eval-narrowing: strictness does not reach the spec of ${toString fnWrong}";
    assert lib.assertMsg (
      fnDefaultWrong == [ ]
    ) "eval-narrowing: the default changes the spec of ${toString fnDefaultWrong}";
    evalCheck "eval-narrowing" "ok";

  # Host options that make X11 reachable over TCP warn
  # (docs/security-tradeoffs.md 2.2); the ones that open no listener on this
  # host do not. The default configuration has no warnings (eval-nixos).
  eval-host-x11-tcp =
    let
      x11Warnings =
        extra:
        lib.filter (lib.hasInfix "X11 is reachable over TCP")
          (mkSystem {
            imports = [ extra ];
            security.flatnix.enable = true;
          }).config.warnings;
      sshd = {
        services.openssh = {
          enable = true;
          settings.X11Forwarding = true;
        };
      };
      xorg = args: {
        services.xserver = {
          enable = true;
          displayManager.xserverArgs = args;
        };
      };
      # Xorg applies -listen and -nolisten in order, the last one wins. The
      # user's xserverArgs come before NixOS's own "-nolisten tcp", which
      # enableTCP = true drops.
      xorgTcp = args: {
        imports = [ (xorg args) ];
        services.xserver.enableTCP = true;
      };
      ssh = x11Warnings sshd;
      listen = x11Warnings (xorgTcp [ "-listen tcp" ]);
      # after NixOS's "-nolisten tcp"
      listenAfter = x11Warnings {
        imports = [ (xorg [ ]) ];
        services.xserver.displayManager.xserverArgs = lib.mkAfter [ "-listen tcp" ];
      };
      # two list elements, and the inet transport
      listenSplit = x11Warnings (xorgTcp [
        "-listen"
        "inet6"
      ]);
      both = x11Warnings {
        imports = [
          sshd
          (xorgTcp [ "-listen tcp" ])
        ];
      };
      # "tcp" is inet and inet6: inet stays on
      listenInet = x11Warnings (xorgTcp [
        "-nolisten tcp"
        "-listen inet"
      ]);
      # cli sandboxes alone (enable = false) share the network too
      cliOnly =
        lib.filter (lib.hasInfix "X11 is reachable over TCP")
          (mkSystem {
            imports = [ sshd ];
            security.flatnix.cli.tool = {
              package = pkgs.writeShellScriptBin "flatnix-evaltool" "echo tool";
              network = true;
            };
          }).config.warnings;
      quiet = {
        # Xorg without -listen ("-nolisten tcp" is the NixOS default)
        xorgDefault = x11Warnings (xorg [ ]);
        # enableTCP only drops "-nolisten tcp": no listener on current Xorg
        enableTCP = x11Warnings {
          imports = [ (xorg [ ]) ];
          services.xserver.enableTCP = true;
        };
        # -listen for another transport
        listenUnix = x11Warnings (xorg [ "-listen unix" ]);
        # NixOS's later "-nolisten tcp" wins: Xorg does not listen
        listenOnly = x11Warnings (xorg [ "-listen tcp" ]);
        # a later -nolisten wins
        listenThenNolisten = x11Warnings (xorgTcp [
          "-listen tcp"
          "-nolisten tcp"
        ]);
        # xserverArgs without services.xserver.enable start no X server
        xorgOff = x11Warnings {
          services.xserver.displayManager.xserverArgs = [ "-listen tcp" ];
        };
        # X11Forwarding without sshd
        sshdOff = x11Warnings {
          services.openssh.settings.X11Forwarding = true;
        };
        # an ssh -X client opens no listener on this host
        sshClient = x11Warnings { programs.ssh.forwardX11 = true; };
        silenced = x11Warnings {
          imports = [ sshd ];
          security.flatnix.warnHostX11Exposure = false;
        };
        # the warning is about flatnix's sandboxes: none without them
        disabled =
          lib.filter (lib.hasInfix "X11 is reachable over TCP")
            (mkSystem {
              imports = [ sshd ];
              security.flatnix.enable = false;
            }).config.warnings;
      };
      noisy = lib.filterAttrs (_: w: w != [ ]) quiet;
    in
    assert lib.assertMsg (
      builtins.length ssh == 1
      && lib.hasInfix "services.openssh.settings.X11Forwarding = true" (builtins.head ssh)
      && lib.hasInfix "127.0.0.1:6010" (builtins.head ssh)
      && lib.hasInfix "warnHostX11Exposure = false" (builtins.head ssh)
      # the build cannot see the running host: point at the launch-time check
      && lib.hasInfix "The launcher warns at start" (builtins.head ssh)
      && !(lib.hasInfix "xserverArgs" (builtins.head ssh))
    ) "eval-host-x11-tcp: X11Forwarding: ${toString ssh}";
    assert lib.assertMsg (
      builtins.length listen == 1
      && lib.hasInfix "services.xserver.displayManager.xserverArgs" (builtins.head listen)
      && !(lib.hasInfix "X11Forwarding" (builtins.head listen))
    ) "eval-host-x11-tcp: -listen tcp: ${toString listen}";
    assert lib.assertMsg (
      builtins.length listenSplit == 1
    ) "eval-host-x11-tcp: [ \"-listen\" \"inet6\" ]: ${toString listenSplit}";
    assert lib.assertMsg (
      builtins.length listenAfter == 1
    ) "eval-host-x11-tcp: mkAfter [ \"-listen tcp\" ]: ${toString listenAfter}";
    assert lib.assertMsg (
      builtins.length listenInet == 1
    ) "eval-host-x11-tcp: [ \"-nolisten tcp\" \"-listen inet\" ]: ${toString listenInet}";
    assert lib.assertMsg (
      builtins.length cliOnly == 1
    ) "eval-host-x11-tcp: cli sandboxes only: ${toString cliOnly}";
    assert lib.assertMsg (
      builtins.length both == 1
      && lib.hasInfix "X11Forwarding = true" (builtins.head both)
      && lib.hasInfix "xserverArgs" (builtins.head both)
    ) "eval-host-x11-tcp: both options: ${toString both}";
    assert lib.assertMsg (noisy == { })
      "eval-host-x11-tcp: unexpected warnings: ${
        lib.concatStringsSep "; " (lib.mapAttrsToList (n: w: "${n}: ${toString w}") noisy)
      }";
    evalCheck "eval-host-x11-tcp" (builtins.head ssh);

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

  # flatnix refuses a host without unprivileged user namespaces (bwrap needs
  # them). docs/security-tradeoffs.md 1.1 relies on this: on every flatnix
  # host an unsandboxed process of the user already reaches that kernel
  # surface, so apps.<name>.allowUserNamespaces only decides whether a
  # sandboxed app gets it back.
  eval-host-userns =
    let
      failedWith =
        extra:
        map (a: a.message) (
          lib.filter (a: !a.assertion)
            (mkSystem (
              lib.recursiveUpdate {
                security.flatnix.enable = true;
              } extra
            )).config.assertions
        );
      # the module's own message for that setting, not just any failure
      refuses =
        what: extra:
        lib.assertMsg (lib.any (
          m: lib.hasPrefix "security.flatnix: " m && lib.hasInfix (lib.head (lib.splitString " =" what)) m
        ) (failedWith extra)) "eval-host-userns: ${what} is accepted";
      noUserns = failedWith { security.allowUserNamespaces = false; };
    in
    assert refuses "security.allowUserNamespaces = false" { security.allowUserNamespaces = false; };
    assert refuses "user.max_user_namespaces = 0" {
      boot.kernel.sysctl."user.max_user_namespaces" = 0;
    };
    assert refuses "kernel.unprivileged_userns_clone = 0" {
      boot.kernel.sysctl."kernel.unprivileged_userns_clone" = 0;
    };
    assert refuses "kernel.unprivileged_userns_clone = false" {
      boot.kernel.sysctl."kernel.unprivileged_userns_clone" = false;
    };
    # legitimate hosts: the default, and explicit non-zero values
    assert lib.assertMsg (
      failedWith { } == [ ]
    ) "eval-host-userns: the default host fails: ${toString (failedWith { })}";
    assert lib.assertMsg (
      failedWith {
        boot.kernel.sysctl = {
          "user.max_user_namespaces" = 31231;
          "kernel.unprivileged_userns_clone" = 1;
        };
      } == [ ]
    ) "eval-host-userns: non-zero sysctls are refused";
    # without flatnix nothing is asserted
    assert lib.assertMsg (lib.all (a: a.assertion || !(lib.hasInfix "security.flatnix" a.message))
      (mkSystem {
        security.flatnix.enable = false;
        security.allowUserNamespaces = false;
      }).config.assertions
    ) "eval-host-userns: asserted with enable = false";
    evalCheck "eval-host-userns" (builtins.head noUserns);

  # docs/security-tradeoffs.md 1.2: the configured kernel and Landlock. A
  # warning only for a provable misconfiguration (a 6.12 or later kernel
  # whose effective, that is last, lsm= lacks landlock); a configured kernel
  # older than 6.12 only sets the report flag, which no wrapper depends on.
  eval-landlock-kernel =
    let
      # a real (non-container) host
      host =
        extra:
        mkSystem (
          { lib, ... }:
          {
            imports = [ extra ];
            boot.isContainer = lib.mkForce false;
            boot.loader.grub.enable = false;
            fileSystems."/" = {
              device = "/dev/vda";
              fsType = "ext4";
            };
            security.flatnix.enable = true;
          }
        );
      warned =
        sys: lib.filter (lib.hasPrefix "security.flatnix: the configured kernel") sys.config.warnings;
      oldKernel = sys: sys.config.system.build.flatnixReport.flatnix.host.landlockOldKernel or null;
      warns =
        what: sys:
        lib.assertMsg (
          lib.length (warned sys) == 1 && lib.hasInfix "landlock" (lib.head (warned sys))
        ) "eval-landlock-kernel: ${what}: want one warning, got ${toString (warned sys)}";
      quiet =
        what: sys:
        lib.assertMsg (warned sys == [ ] && oldKernel sys == null)
          "eval-landlock-kernel: ${what}: unexpected ${toString (warned sys)} / ${toString (oldKernel sys)}";
      default = host { };
      noLandlock = host ({ lib, ... }: { security.lsm = lib.mkForce [ "yama" ]; });
      # the user's lsm= comes last: it is the one the kernel keeps
      lastLsm = host (
        { lib, ... }:
        {
          boot.kernelParams = lib.mkAfter [ "lsm=yama,bpf" ];
        }
      );
      ownLsmOnly = host (
        { lib, ... }:
        {
          security.lsm = lib.mkForce [ ];
          boot.kernelParams = [ "lsm=yama,apparmor" ];
        }
      );
      # the user's lsm= first, the module's (with landlock) last
      userLsmFirst = host { boot.kernelParams = [ "lsm=yama,bpf" ]; };
      # no lsm= at all: the kernel's built-in CONFIG_LSM decides
      noLsm = host ({ lib, ... }: { security.lsm = lib.mkForce [ ]; });
      allOff = host (
        { lib, ... }:
        {
          security = {
            lsm = lib.mkForce [ "yama" ];
            flatnix.landlock = "off";
          };
        }
      );
      # one app still uses Landlock
      oneApp = host (
        { lib, ... }:
        {
          security = {
            lsm = lib.mkForce [ "yama" ];
            flatnix.landlock = "off";
            flatnix.apps.swayimg.landlock = "require";
          };
        }
      );
      # global off, and the one apps entry off as well
      appOff = host (
        { lib, ... }:
        {
          security = {
            lsm = lib.mkForce [ "yama" ];
            flatnix.landlock = "off";
            flatnix.apps.swayimg.landlock = "off";
          };
        }
      );
      # cli sandboxes only (enable = false) use Landlock too
      cliOnly = host (
        { lib, pkgs, ... }:
        {
          security = {
            lsm = lib.mkForce [ "yama" ];
            flatnix.enable = lib.mkForce false;
            flatnix.cli.tool.package = pkgs.writeShellScriptBin "flatnix-lsm-tool" "echo tool";
          };
        }
      );
      # global off, one cli entry still uses Landlock
      oneCli = host (
        { lib, pkgs, ... }:
        {
          security = {
            lsm = lib.mkForce [ "yama" ];
            flatnix.landlock = "off";
            flatnix.cli.tool = {
              package = pkgs.writeShellScriptBin "flatnix-lsm-tool" "echo tool";
              network = true;
              landlock = "require";
            };
          };
        }
      );
      # cli sandboxes only, every one with landlock = off: the global
      # `auto` reaches no sandbox
      cliAllOff = host (
        { lib, pkgs, ... }:
        {
          security = {
            lsm = lib.mkForce [ "yama" ];
            flatnix = {
              enable = lib.mkForce false;
              cli.tool = {
                package = pkgs.writeShellScriptBin "flatnix-lsm-tool" "echo tool";
                landlock = "off";
              };
              # a disabled entry does not count
              cli.unused = {
                enable = false;
                package = pkgs.writeShellScriptBin "flatnix-lsm-unused" "echo unused";
              };
            };
          };
        }
      );
      # the kernel strips quotes around a parameter's value
      quoted =
        list:
        host (
          { lib, ... }:
          {
            boot.kernelParams = lib.mkAfter [ "lsm=\"${list}\"" ];
          }
        );
      lts = host ({ pkgs, ... }: { boot.kernelPackages = pkgs.linuxPackages_6_6; });
      # 6.6 has no IPC scopes to lose: no warning about lsm=, the report
      # flag only
      ltsNoLandlock = host (
        { lib, pkgs, ... }:
        {
          boot.kernelPackages = pkgs.linuxPackages_6_6;
          security.lsm = lib.mkForce [ "yama" ];
        }
      );
      # no kernel of its own (systemd-like containers)
      noKernel = host (
        { lib, pkgs, ... }:
        {
          boot = {
            kernel.enable = false;
            initrd.enable = false;
            kernelPackages = pkgs.linuxPackages_6_6;
          };
          security.lsm = lib.mkForce [ "yama" ];
        }
      );
      ltsOff = host (
        { pkgs, ... }:
        {
          boot.kernelPackages = pkgs.linuxPackages_6_6;
          security.flatnix.landlock = "off";
        }
      );
      container = mkSystem (
        { pkgs, ... }:
        {
          boot.kernelPackages = pkgs.linuxPackages_6_6;
          security = {
            flatnix.enable = true;
            lsm = lib.mkForce [ "yama" ];
          };
        }
      );
      ltsVersion = lts.config.boot.kernelPackages.kernel.version;
      calc = sys: (byName sys "gnome-calculator").drvPath;
    in
    assert lib.assertMsg (lib.versionAtLeast default.config.boot.kernelPackages.kernel.version "6.12")
      "eval-landlock-kernel: the default kernel is older than 6.12";
    assert quiet "the default host" default;
    assert warns "security.lsm without landlock" noLandlock;
    assert lib.assertMsg (lib.hasInfix "lsm=yama" (
      lib.head (warned noLandlock)
    )) "eval-landlock-kernel: the warning does not name the lsm= list";
    assert warns "a last user lsm= without landlock" lastLsm;
    assert warns "security.lsm = [ ] and a user lsm= without landlock" ownLsmOnly;
    assert quiet "a user lsm= followed by the module's lsm= with landlock" userLsmFirst;
    assert quiet "security.lsm = mkForce [ ]" noLsm;
    assert quiet "landlock = off everywhere" allOff;
    assert warns "one app with landlock = require" oneApp;
    assert quiet "landlock = off and apps.swayimg.landlock = off" appOff;
    assert warns "cli sandboxes only" cliOnly;
    assert warns "global landlock = off, one cli entry with landlock = require" oneCli;
    assert quiet "cli sandboxes only, each with landlock = off" cliAllOff;
    assert warns "a quoted lsm= without landlock" (quoted "yama,bpf");
    assert quiet "a quoted lsm= with landlock" (quoted "yama,landlock");
    assert lib.assertMsg (lib.versionOlder ltsVersion "6.12")
      "eval-landlock-kernel: linuxPackages_6_6 is ${ltsVersion}";
    assert lib.assertMsg (
      warned lts == [ ]
    ) "eval-landlock-kernel: 6.6 warns: ${toString (warned lts)}";
    assert lib.assertMsg (
      oldKernel lts == ltsVersion
    ) "eval-landlock-kernel: 6.6: report flag ${toString (oldKernel lts)}";
    assert quiet "6.6 with landlock = off" ltsOff;
    assert lib.assertMsg (warned ltsNoLandlock == [ ] && oldKernel ltsNoLandlock == ltsVersion)
      "eval-landlock-kernel: 6.6 with security.lsm without landlock: ${toString (warned ltsNoLandlock)} / ${toString (oldKernel ltsNoLandlock)}";
    assert quiet "boot.kernel.enable = false" noKernel;
    assert quiet "a container" container;
    # report-only: the kernel never changes a wrapper
    assert lib.assertMsg (
      calc lts == calc default
    ) "eval-landlock-kernel: the kernel changes the gnome-calculator wrapper";
    evalCheck "eval-landlock-kernel" (
      builtins.toJSON {
        lts = oldKernel lts;
        warning = lib.head (warned noLandlock);
      }
    );

  # One wrapper, as `flatnix.lib.wrapPackage` builds it with the defaults
  # (gnome-calculator: matched to Flathub, a small closure).
  # scripts/check-reproducible builds it a second time and fails if the two
  # outputs differ (docs/releasing.md, "Reproducibility").
  reproducible-wrapper = self.lib.${system}.wrapPackage { package = pkgs.gnome-calculator; };

  # Renamed, deprecated and removed options (modules/deprecated-options.nix,
  # CONTRIBUTING.md "Deprecating options"): every entry of
  # modules/deprecated-options.json, and a fixture with one entry of each
  # kind that tests the mechanism even while that list is empty. In NixOS
  # and in Home Manager (the stub), setting the old option to the entry's
  # `testValue` must: (renamed) still evaluate, warn with both names and set
  # the new option to that value; (deprecated) evaluate and warn with its
  # name; (removed) fail with an assertion that names it. That nothing
  # warns while no old option is set is eval-nixos and
  # eval-home-manager-stub.
  eval-deprecated-options =
    let
      listed = lib.importJSON ../modules/deprecated-options.json;
      fixture = {
        renamed = [
          {
            from = [
              "security"
              "flatnix"
              "deprecationTestOldName"
            ];
            to = [
              "security"
              "flatnix"
              "warnBroadGrants"
            ];
            since = "unreleased";
            testValue = true;
          }
        ];
        deprecated = [
          {
            option = [
              "security"
              "flatnix"
              "deprecationTestNoEffect"
            ];
            since = "unreleased";
            message = "Test entry (eval-deprecated-options).";
            testValue = 1;
          }
        ];
        removed = [
          {
            option = [
              "security"
              "flatnix"
              "deprecationTestRemoved"
            ];
            since = "unreleased";
            message = "Test entry (eval-deprecated-options).";
            testValue = "x";
          }
        ];
      };
      bases = {
        nixos = enabled;
        home-manager = hmStub;
      };
      # the configuration with the old option set (and the fixture's
      # modules imported, for a fixture entry)
      evalWith =
        variant: entries: path: value:
        (bases.${variant}.extendModules {
          modules =
            lib.optionals (entries == fixture) (
              import ../modules/deprecated-options.nix { inherit lib variant entries; }
            )
            ++ [ (lib.setAttrByPath path value) ];
        }).config;
      quoted = path: "`${lib.showOption path}'";
      failures =
        variant: entries:
        let
          mine =
            kind:
            lib.filter (
              e:
              builtins.elem variant (
                e.modules or [
                  "nixos"
                  "home-manager"
                ]
              )
            ) (entries.${kind} or [ ]);
          renamed = map (
            e:
            let
              c = evalWith variant entries e.from e.testValue;
            in
            lib.optional
              (
                !(lib.any (w: lib.hasInfix (quoted e.from) w && lib.hasInfix (quoted e.to) w) c.warnings)
                || lib.getAttrFromPath e.to c != e.testValue
                # else the value reaching the new option proves nothing
                || lib.getAttrFromPath e.to bases.${variant}.config == e.testValue
              )
              "${variant}: renamed ${lib.showOption e.from}: no warning, its value does not reach ${lib.showOption e.to}, or testValue equals the value ${lib.showOption e.to} has without it"
          ) (mine "renamed");
          deprecated = map (
            e:
            lib.optional (
              !(lib.any (lib.hasInfix (quoted e.option)) (evalWith variant entries e.option e.testValue).warnings)
            ) "${variant}: deprecated ${lib.showOption e.option}: no warning"
          ) (mine "deprecated");
          removed = map (
            e:
            lib.optional (
              !(lib.any (a: !a.assertion && lib.hasInfix (quoted e.option) a.message)
                (evalWith variant entries e.option e.testValue).assertions
              )
            ) "${variant}: removed ${lib.showOption e.option}: no failed assertion"
          ) (mine "removed");
        in
        lib.concatLists (renamed ++ deprecated ++ removed);
      failed = lib.concatMap (v: failures v listed ++ failures v fixture) [
        "nixos"
        "home-manager"
      ];
      # malformed lists the module must refuse with its own message rather
      # than ignore or leave to a raw "declared multiple times" error
      oldOpt = [
        "security"
        "flatnix"
        "deprecationTestOld"
      ];
      malformed = {
        "a typo in modules" = {
          deprecated = [
            {
              option = oldOpt;
              since = "unreleased";
              message = "m";
              testValue = 1;
              modules = [ "homemanager" ];
            }
          ];
        };
        "an option in two lists" = {
          renamed = [
            {
              from = oldOpt;
              to = [
                "security"
                "flatnix"
                "warnBroadGrants"
              ];
              since = "unreleased";
              testValue = true;
            }
          ];
          removed = [
            {
              option = oldOpt;
              since = "unreleased";
              message = "m";
              testValue = 1;
            }
          ];
        };
        "a missing field" = {
          removed = [
            {
              option = oldOpt;
              since = "unreleased";
              testValue = 1;
            }
          ];
        };
        # `since` is "unreleased" or a release version (docs/releasing.md,
        # section 1): the deprecation window is counted from it
        "a since that is not a version" = {
          deprecated = [
            {
              option = oldOpt;
              since = "v0.1";
              message = "m";
              testValue = 1;
            }
          ];
        };
      };
      accepted = lib.attrNames (
        lib.filterAttrs (
          _: entries:
          (builtins.tryEval (
            builtins.deepSeq (map (m: builtins.isFunction m || builtins.isAttrs m) (
              import ../modules/deprecated-options.nix {
                inherit lib entries;
                variant = "nixos";
              }
            )) true
          )).success
        ) malformed
      );
    in
    assert lib.assertMsg (failed == [ ]) "eval-deprecated-options: ${lib.concatStringsSep "; " failed}";
    assert lib.assertMsg (
      accepted == [ ]
    ) "eval-deprecated-options: the module accepts ${lib.concatStringsSep ", " accepted}";
    evalCheck "eval-deprecated-options" (builtins.toJSON listed);

  # enable = false must not change the system at all.
  eval-nixos-disabled =
    assert lib.assertMsg (
      disabled.config.system.build.toplevel.drvPath == baseline.config.system.build.toplevel.drvPath
    ) "eval-nixos-disabled: enable = false changes the system";
    evalCheck "eval-nixos-disabled" disabled.config.system.build.toplevel.drvPath;

  # NixOS modules that put their package into environment.systemPackages
  # are wrapped like any other package: programs.firefox (its finalPackage,
  # with a custom package and native messaging hosts) and
  # programs.thunderbird. Each list element is a flatnix wrapper of exactly
  # the module's package, whose name the curated aliases match to the
  # Flathub ID; the unwrapped package is not in the list. (vm-compat runs
  # the firefox and checks the app ID; Home Manager's programs.firefox is
  # in tests/home-manager.nix.)
  eval-programs-modules =
    let
      aliases = (lib.importJSON (root + "/lib/data/aliases.json")).byPname;
      nmh = pkgs.writeTextDir "lib/mozilla/native-messaging-hosts/org.flatnix.eval.json" (
        builtins.toJSON {
          name = "org.flatnix.eval";
          path = "/bin/true";
          type = "stdio";
          allowed_extensions = [ "eval@flatnix.invalid" ];
        }
      );
      sys = mkSystem (
        { pkgs, ... }:
        {
          security.flatnix.enable = true;
          programs.firefox = {
            enable = true;
            package = pkgs.firefox-esr;
            nativeMessagingHosts.packages = [ nmh ];
            policies.DisableTelemetry = true;
          };
          programs.thunderbird.enable = true;
        }
      );
      cfg = sys.config;
      sp = cfg.environment.systemPackages;
      # the wrapper of `p` in the list, or null
      wrapperOf =
        p: lib.findFirst (x: (x.flatnixWrapped or false) && x.unwrapped.drvPath == p.drvPath) null sp;
      unwrappedIn = p: lib.any (x: x.drvPath == p.drvPath) sp;
      matches =
        id: p:
        let
          w = wrapperOf p;
        in
        w != null && !(unwrappedIn p) && (aliases.${toString w.flatnixSpec.package.pname} or null) == id;
      ff = cfg.programs.firefox.finalPackage;
      tb = cfg.programs.thunderbird.package;
    in
    # the one warning: the policies in /etc, which the sandboxed apps do
    # not read (docs/security-tradeoffs.md 4.20)
    assert lib.assertMsg (
      map (
        w:
        lib.hasInfix "firefox: /etc/firefox/policies/policies.json" w
        && lib.hasInfix "thunderbird: /etc/thunderbird/policies/policies.json" w
      ) cfg.warnings == [ true ]
    ) "eval-programs-modules: unexpected warnings: ${toString cfg.warnings}";
    # the module's own package, not the plain one
    assert lib.assertMsg (
      ff.drvPath != pkgs.firefox-esr.drvPath
    ) "eval-programs-modules: programs.firefox.finalPackage is the plain package";
    assert lib.assertMsg (matches "org.mozilla.firefox" ff)
      "eval-programs-modules: programs.firefox.finalPackage is not a flatnix wrapper matched to org.mozilla.firefox";
    assert lib.assertMsg (matches "org.mozilla.thunderbird" tb)
      "eval-programs-modules: programs.thunderbird.package is not a flatnix wrapper matched to org.mozilla.thunderbird";
    # the policies stay a host /etc file (vm-compat: not in the sandbox
    # without an extraBinds entry)
    assert lib.assertMsg (
      cfg.environment.etc ? "firefox/policies/policies.json"
    ) "eval-programs-modules: no /etc/firefox/policies/policies.json";
    evalCheck "eval-programs-modules" (
      (wrapperOf ff).drvPath + " " + (wrapperOf tb).drvPath + " " + cfg.system.build.toplevel.drvPath
    );

  # The library without the module (docs/configuration.md, "Using the
  # library without the modules"): a flatnix.lib.wrapPackage wrapper in
  # environment.systemPackages, with the module imported but disabled and
  # without the module. The list holds that very wrapper; the disabled
  # module adds nothing to the system and warns about what it would add,
  # the system without it has no warning. Nor has a wrapper that the disabled
  # module's own wrapPackage made: the user knows the module. Settings that
  # the module refuses do not matter while it is off.
  # vm-compat-lib-* run the wrapper.
  eval-library-without-module =
    let
      wrapped = self.lib.wrapPackage {
        inherit pkgs;
        package = pkgs.swayimg;
      };
      app = {
        environment.systemPackages = [ wrapped ];
      };
      off = mkSystem {
        imports = [ app ];
        security.flatnix.enable = false;
      };
      none = baseline.extendModules { modules = [ app ]; };
      own = mkSystem (
        { config, ... }:
        {
          environment.systemPackages = [ (config.security.flatnix.wrapPackage pkgs.vlc) ];
        }
      );
      held = sys: lib.filter (x: x.drvPath == wrapped.drvPath) sys.config.environment.systemPackages;
      madeWarning = sys: lib.filter (lib.hasInfix "flatnix wrappers made") sys.config.warnings;
      offWarn = madeWarning off;
      refused =
        lib.filter (settings: madeWarning (off.extendModules { modules = [ settings ]; }) != offWarn)
          [
            { security.flatnix.apps.x.extraBinds = [ { src = "/run/user/1000/bus"; } ]; }
            { security.flatnix.tools.bwrap = "/run/wrappers/bin/bwrap"; }
          ];
    in
    assert lib.assertMsg (
      wrapped.flatnixWrapped && held off == [ wrapped ] && held none == [ wrapped ]
    ) "eval-library-without-module: the wrapper is not in environment.systemPackages as it is";
    assert lib.assertMsg (
      !(off.config.environment.etc ? "flatnix/host.json")
    ) "eval-library-without-module: the disabled module adds /etc/flatnix/host.json";
    assert lib.assertMsg
      (
        builtins.length offWarn == 1
        && lib.all (t: lib.hasInfix t (builtins.head offWarn)) [
          "(swayimg)"
          "/etc/flatnix/host.json"
          "Spawn for flatnix apps"
          "security.flatnix.enable = true"
          "security.flatnix.onlyListedApps = true"
        ]
      )
      "eval-library-without-module: the disabled module does not say what it would add: ${toString off.config.warnings}";
    assert lib.assertMsg (lib.length off.config.warnings == 1 && none.config.warnings == [ ])
      "eval-library-without-module: other warnings: ${
        toString (off.config.warnings ++ none.config.warnings)
      }";
    assert lib.assertMsg (isWrapped (byName own "vlc") && own.config.warnings == [ ])
      "eval-library-without-module: a wrapper of the module's wrapPackage: ${toString own.config.warnings}";
    assert lib.assertMsg (refused == [ ])
      "eval-library-without-module: the warning changes with refused settings: ${builtins.toJSON refused}";
    evalCheck "eval-library-without-module" (
      off.config.system.build.toplevel.drvPath + " " + none.config.system.build.toplevel.drvPath
    );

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
            # the default: the tool is an untrusted client (a proxy), so a
            # trusted user is no warning
            dev = {
              allowNixDaemon = true;
            };
            # the daemon with the user's own trust
            devi = {
              allowNixDaemon = true;
              nixDaemonTrust = "inherit";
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
      devWrapper = lib.findFirst (
        x: (x.flatnixCli.name or null) == "dev"
      ) null c.environment.systemPackages;
      deviWrapper = lib.findFirst (
        x: (x.flatnixCli.name or null) == "devi"
      ) null c.environment.systemPackages;
      # allowNixDaemon with nixDaemonTrust = "inherit": who is trusted, from
      # every setting the module can read (nix.settings and nix.extraOptions)
      trustWarnings =
        nixCfg:
        lib.filter (lib.hasInfix "trusted")
          (mkSystem {
            security.flatnix = {
              enable = true;
              cli.d = {
                allowNixDaemon = true;
                nixDaemonTrust = "inherit";
              };
            };
            nix = nixCfg;
          }).config.warnings;
      # the same with the default trust: never a trusted-user warning
      untrustedWarnings =
        nixCfg:
        lib.filter (lib.hasInfix "trusted-users")
          (mkSystem {
            security.flatnix = {
              enable = true;
              cli.d.allowNixDaemon = true;
            };
            nix = nixCfg;
          }).config.warnings;
      extraOptionWarnings =
        text:
        lib.filter (lib.hasPrefix "security.flatnix.cli")
          (mkSystem {
            security.flatnix = {
              enable = true;
              cli.d.allowNixDaemon = true;
            };
            nix.extraOptions = text;
          }).config.warnings;
      hmDaemon = lib.evalModules {
        specialArgs = { inherit pkgs; };
        modules = [
          self.homeManagerModules.default
          hmStubOptions
          { security.flatnix.cli.d.allowNixDaemon = true; }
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
          hmStubOptions
          { security.flatnix.cli.tool.package = tool; }
        ];
      };
      hmNames = map lib.getName hmCli.config.home.packages;
      # with the hooks on, the module's own cli wrapper is left alone
      # (compared by store path, security-tradeoffs.md 5.6)
      hmCliOn = hmCli.extendModules { modules = [ { security.flatnix.enable = true; } ]; };
      cliLabel = "cli sandboxes (security.flatnix.cli)";
      # security.flatnix.cliShell.default must name an enabled entry
      shellFailed =
        cli: dflt:
        map (a: a.message) (
          lib.filter (a: !a.assertion)
            (mkSystem {
              security.flatnix = {
                enable = true;
                inherit cli;
                cliShell.default = dflt;
              };
            }).config.assertions
        );
      shellMsg = n: "security.flatnix.cliShell.default = \"${n}\" names no enabled cli entry.";
      # allowNixDaemon with Nix's build sandbox off or relaxed: a warning
      sandboxWarnings =
        v:
        lib.filter (lib.hasInfix "nix.settings.sandbox is")
          (mkSystem {
            security.flatnix = {
              enable = true;
              cli.d.allowNixDaemon = true;
            };
            nix.settings.sandbox = v;
          }).config.warnings;
      # docs/security-tradeoffs.md 8.4: a copy of the tool in a per-user
      # profile comes before the system profile on PATH. GUI wrapping is on,
      # so the copy is a (pass-through) GUI wrapper.
      shadowWarnings =
        extra:
        lib.filter (lib.hasInfix "comes first on PATH")
          (mkSystem {
            imports = [ extra ];
            security.flatnix = {
              enable = true;
              cli.tool.package = tool;
            };
            users.users.alice.isNormalUser = true;
          }).config.warnings;
      # the report's entries as the module hands them to its builder
      reportEntries = s: s.config.system.build.flatnixCliReport.flatnix.entries;
      grantsIn = s: n: (lib.findFirst (x: x.name == n) { grants = [ ]; } (reportEntries s)).grants;
      # cli.<name>.networkMode (docs/cli-sandbox.md 5.7): the wrapper's
      # spec carries it and pasta, the report names the mode; without
      # network = true it is an assertion
      netSys =
        extra:
        mkSystem {
          security.flatnix = {
            enable = true;
            cli.agent = {
              package = tool;
              networkMode = "no-lan";
            }
            // extra;
          };
        };
      netWrapper =
        lib.findFirst (x: (x.flatnixCli.name or null) == "agent") null
          (netSys { network = true; }).config.environment.systemPackages;
      netAssertions =
        lib.filter (a: !a.assertion && lib.hasInfix "networkMode" a.message)
          (netSys { }).config.assertions;
      # nixStore = "all" alone (no daemon) is flagged in the report
      storeAllReport = lib.concatStringsSep ", " (
        grantsIn (mkSystem {
          security.flatnix = {
            enable = true;
            cli.s = {
              package = tool;
              nixStore = "all";
            };
          };
        }) "s"
      );
      # cli.<name>.landlock (null: the global value) reaches the wrapper's
      # profile options and the report builder, which marks ssh-agent and
      # landlock = "off" with the network from the merged grants and hands
      # permissions and binds to the classifiers (lib/mkprofile wrapcli.py
      # report_checks; test_report_checks_from_merged_grants)
      llSys =
        global:
        mkSystem {
          security.flatnix = {
            enable = true;
            landlock = global;
            cli = {
              req = {
                package = tool;
                network = true;
                landlock = "require";
                allowSshAgent = true;
              };
              dflt = {
                package = tool;
                network = true;
              };
              offnet = {
                package = tool;
                network = true;
                landlock = "off";
                permissions = [ "--filesystem=xdg-run/pipewire-0" ];
                binds = [
                  {
                    src = "~/x";
                    mode = "rw";
                  }
                ];
              };
              offlocal = {
                package = tool;
                landlock = "off";
              };
              userns = {
                package = tool;
                allowUserNamespaces = true;
                permissions = [ "--socket=pulseaudio" ];
              };
            };
          };
        };
      llOf =
        s: n:
        (lib.findFirst (x: (x.flatnixCli.name or null) == n) null s.config.environment.systemPackages)
        .flatnix.profileDefaults.options.landlock;
      llAuto = llSys "auto";
      llOff = llSys "off";
      specOf = s: n: (lib.findFirst (x: x.name == n) null (reportEntries s)).spec;
      # a bind source the module refuses: the runtime directory, in it or
      # above it, /nix (above Nix's state), the extraBinds sysSecret paths
      # at, under or above them, /, the whole home and ~/.var
      srcRefused =
        src:
        !(builtins.tryEval (
          builtins.deepSeq
            (mkSystem {
              security.flatnix.cli.x = {
                package = tool;
                binds = [
                  {
                    inherit src;
                    dest = "/hostrun";
                  }
                ];
              };
            }).config.security.flatnix.cli.x.binds
            true
        )).success;
    in
    assert lib.assertMsg (
      wrapper != null && wrapper.flatnixWrapped && wrapper.meta.priority < 5
    ) "eval-cli: no hiPrio wrapper for cli.tool";
    assert lib.assertMsg (lib.any (
      x: (x.flatnixCli.name or null) == "tool"
    ) hmCliOn.config.home.packages) "eval-cli: Home Manager wraps its cli.tool wrapper again";
    assert lib.assertMsg (shell != null) "eval-cli: flatnix-shell is not installed";
    assert lib.assertMsg (builtins.length cliWarnings == 3)
      "eval-cli: want 3 cli warnings (daemon, offline daemon, trusted users), got ${toString cliWarnings}";
    # docs/cli-sandbox.md 5.9: the trusted-user warning names the entries
    # with nixDaemonTrust = "inherit" only; the default entry goes through
    # the untrusted proxy
    assert lib.assertMsg
      (
        let
          w = lib.filter (lib.hasInfix "trusted-users") cliWarnings;
        in
        builtins.length w == 1
        && lib.hasInfix "devi" (builtins.head w)
        && !(lib.hasInfix "dev," (builtins.head w))
      )
      "eval-cli: the trusted-user warning does not name exactly the inherit entry: ${toString cliWarnings}";
    assert lib.assertMsg (
      devWrapper.flatnix.cli.nixDaemonTrust == "untrusted"
      && lib.hasSuffix "/bin/nix" devWrapper.flatnix.cli.nixDaemonNix
      && deviWrapper.flatnix.cli.nixDaemonTrust == "inherit"
    ) "eval-cli: the wrappers do not carry nixDaemonTrust and the Nix of the proxy";
    assert lib.assertMsg (
      trustWarnings { settings.extra-trusted-users = [ "bob" ]; } != [ ]
      && lib.hasInfix "bob" (
        builtins.head (trustWarnings {
          settings.extra-trusted-users = [ "bob" ];
        })
      )
    ) "eval-cli: nix.settings.extra-trusted-users is not inspected";
    assert lib.assertMsg (
      lib.hasInfix "carol" (
        toString (trustWarnings {
          extraOptions = "trusted-users = root carol # x";
        })
      )
      && lib.hasInfix "dave" (
        toString (trustWarnings {
          extraOptions = "  extra-trusted-users =  dave\n";
        })
      )
    ) "eval-cli: trusted users in nix.extraOptions are not inspected";
    assert lib.assertMsg (
      trustWarnings { } == [ ] && trustWarnings { extraOptions = "trusted-users = root"; } == [ ]
    ) "eval-cli: a trusted-user warning without a trusted user";
    # a trusted-users line in nix.extraOptions replaces the list, as in Nix
    assert lib.assertMsg (
      trustWarnings {
        settings.trusted-users = [ "alice" ];
        extraOptions = "trusted-users = root";
      } == [ ]
    ) "eval-cli: a trusted-users line in nix.extraOptions does not replace nix.settings.trusted-users";
    assert lib.assertMsg (
      untrustedWarnings {
        settings.trusted-users = [
          "root"
          "alice"
        ];
      } == [ ]
      && untrustedWarnings { extraOptions = "extra-trusted-users = alice"; } == [ ]
    ) "eval-cli: the default (untrusted) trust warns about trusted users";
    assert lib.assertMsg (lib.any (lib.hasInfix "nix.settings.sandbox is false") (
      extraOptionWarnings "sandbox = false"
    )) "eval-cli: sandbox = false in nix.extraOptions does not warn";
    # Nix's other names of `sandbox`
    assert lib.assertMsg (
      lib.any (lib.hasInfix "nix.settings.sandbox is false") (
        extraOptionWarnings "build-use-sandbox = false"
      )
      && lib.any (lib.hasInfix ''nix.settings.sandbox is "relaxed"'') (
        extraOptionWarnings "build-use-chroot = relaxed"
      )
      && extraOptionWarnings "build-use-sandbox = false\nsandbox = true" == extraOptionWarnings ""
    ) "eval-cli: build-use-sandbox or build-use-chroot in nix.extraOptions is not read as sandbox";
    assert lib.assertMsg (lib.any (lib.hasInfix "not inspected") (
      extraOptionWarnings "!include /etc/nix/extra.conf"
    )) "eval-cli: an include in nix.extraOptions is not reported as not inspected";
    assert lib.assertMsg (
      extraOptionWarnings "sandbox = true\nkeep-outputs = true" == extraOptionWarnings ""
    ) "eval-cli: harmless nix.extraOptions warn";
    # Home Manager cannot see the daemon's settings: the launcher asks the
    # daemon at each launch instead of an unconditional warning
    assert lib.assertMsg (
      !(lib.any (lib.hasInfix "trusted-users") hmDaemon.config.warnings)
    ) "eval-cli: Home Manager still warns about trusted users unconditionally";
    # protectHostExecuted: the documented default, not a warning
    assert lib.assertMsg
      (
        c.security.flatnix.cli.tool.protectHostExecuted == import ../lib/cli-host-executed.nix
        && lib.all (p: builtins.elem p c.security.flatnix.cli.tool.protectHostExecuted) [
          ".git/config"
          ".git/config.worktree"
          ".git/hooks"
          ".git/commondir"
          ".envrc"
          ".direnv"
          # what coding agents on the host run without asking each time
          ".claude/settings.json"
          ".claude/settings.local.json"
          ".claude/hooks"
          # a folder in it can be a plugin, whose hooks run at the start
          ".claude/skills"
          ".claude/agents"
          ".claude/commands"
          ".claude/launch.json"
          ".mcp.json"
          ".codex"
          ".gemini"
          ".cursor/hooks.json"
          ".cursor/hooks"
          ".cursor/mcp.json"
          ".cursor/worktrees.json"
          ".grok"
          ".github/hooks"
          ".github/copilot"
          ".github/mcp.json"
          ".github/lsp.json"
          ".github/agents"
          "opencode.json"
          "opencode.jsonc"
          ".opencode"
        ]
        # they also hold files that tools write while they work
        && !(lib.any (p: builtins.elem p c.security.flatnix.cli.tool.protectHostExecuted) [
          ".claude"
          ".cursor"
          ".github"
          ".vscode"
        ])
      )
      "eval-cli: protectHostExecuted does not default to lib/cli-host-executed.nix with its documented entries";
    assert lib.assertMsg (
      c.security.flatnix.cli.open.protectHostExecuted == [ ]
    ) "eval-cli: protectHostExecuted = [ ] is not honoured";
    assert lib.assertMsg (lib.any (lib.hasInfix "alice") cliWarnings)
      "eval-cli: trusted user not named";
    assert lib.assertMsg (bad { "bad name" = { }; } != [ ]) "eval-cli: an invalid name is accepted";
    assert lib.assertMsg (builtins.elem (shellMsg "nope") (
      shellFailed { t.package = tool; } "nope"
    )) "eval-cli: cliShell.default naming no entry is accepted";
    assert lib.assertMsg (builtins.elem (shellMsg "off") (
      shellFailed {
        t.package = tool;
        off = {
          package = tool;
          enable = false;
        };
      } "off"
    )) "eval-cli: cliShell.default naming a disabled entry is accepted";
    assert lib.assertMsg (
      shellFailed { t.package = tool; } "t" == [ ]
    ) "eval-cli: cliShell.default naming an enabled entry fails";
    assert lib.assertMsg (
      builtins.length (sandboxWarnings false) == 1
      && lib.hasInfix "nix.settings.sandbox is false" (builtins.head (sandboxWarnings false))
    ) "eval-cli: allowNixDaemon with nix.settings.sandbox = false does not warn";
    assert lib.assertMsg (
      builtins.length (sandboxWarnings "relaxed") == 1
      && lib.hasInfix ''nix.settings.sandbox is "relaxed"'' (builtins.head (sandboxWarnings "relaxed"))
    ) "eval-cli: allowNixDaemon with nix.settings.sandbox = \"relaxed\" does not warn";
    assert lib.assertMsg (
      sandboxWarnings true == [ ]
    ) "eval-cli: allowNixDaemon with nix.settings.sandbox = true warns";
    assert lib.assertMsg
      (
        let
          w = shadowWarnings { users.users.alice.packages = [ tool ]; };
        in
        builtins.length w == 1
        && lib.hasInfix "cli.tool: flatnix-evaltool in users.users.alice.packages (user alice)" (
          builtins.head w
        )
      )
      "eval-cli: a copy of cli.tool in users.users.alice.packages: ${
        toString (shadowWarnings {
          users.users.alice.packages = [ tool ];
        })
      }";
    # the same profile (hiPrio wins), another package, no copy: quiet
    assert lib.assertMsg (
      shadowWarnings { environment.systemPackages = [ tool ]; } == [ ]
      && shadowWarnings { users.users.alice.packages = [ pkgs.hello ]; } == [ ]
      && shadowWarnings { } == [ ]
    ) "eval-cli: a cli shadowing warning without a copy before the wrapper on PATH";
    # a copy matched by meta.mainProgram or by the entry's `programs`
    assert lib.assertMsg (
      let
        bundle = pkgs.symlinkJoin {
          name = "evaltool-bundle";
          paths = [ tool ];
          meta.mainProgram = "flatnix-evaltool";
        };
        byMain = shadowWarnings { users.users.alice.packages = [ bundle ]; };
        byPrograms = shadowWarnings {
          security.flatnix.cli.tool.programs = [
            "flatnix-evaltool"
            "evaltool-alias"
          ];
          users.users.alice.packages = [ (pkgs.writeShellScriptBin "evaltool-alias" "echo alias") ];
        };
      in
      builtins.length byMain == 1
      && lib.hasInfix "cli.tool: evaltool-bundle in users.users.alice.packages" (builtins.head byMain)
      && builtins.length byPrograms == 1
      && lib.hasInfix "cli.tool: evaltool-alias in users.users.alice.packages" (builtins.head byPrograms)
    ) "eval-cli: a copy of cli.tool matched by mainProgram or programs is not reported";
    # the cli wrapper in the same list as the copy wins inside that profile
    assert lib.assertMsg (
      shadowWarnings (
        { config, ... }:
        {
          users.users.alice.packages = [
            tool
          ]
          ++ lib.filter (p: p ? flatnixCli) config.environment.systemPackages;
        }
      ) == [ ]
    ) "eval-cli: a copy next to its cli wrapper in the same list warns";
    # the report does not promise the proxy: the build falls back to the
    # direct socket when the entry's Nix cannot run it
    assert lib.assertMsg
      (
        lib.elem "CHECK: nix-daemon (untrusted client if Nix supports it)" (grantsIn sys "dev")
        && lib.elem "CHECK: nix-daemon with your own Nix trust" (grantsIn sys "devi")
      )
      "eval-cli: the report's nix-daemon labels: dev ${builtins.toJSON (grantsIn sys "dev")}, devi ${builtins.toJSON (grantsIn sys "devi")}";
    assert lib.assertMsg (
      netWrapper.flatnix.networkMode == "no-lan"
      && lib.hasSuffix "/bin/pasta" netWrapper.flatnix.profileDefaults.tools.pasta
      && lib.elem "network (no-lan)" (grantsIn (netSys { network = true; }) "agent")
      && !(wrapper.flatnix.profileDefaults.tools ? pasta)
    ) "eval-cli: cli.<name>.networkMode does not reach the wrapper, pasta or the report";
    assert lib.assertMsg (
      builtins.length netAssertions == 1
    ) "eval-cli: networkMode without network = true is not an assertion";
    assert lib.assertMsg (lib.hasInfix "CHECK: whole /nix/store" storeAllReport)
      "eval-cli: nixStore = \"all\" without the daemon is not flagged in the report: ${storeAllReport}";
    assert lib.assertMsg (
      map (llOf llAuto) [
        "req"
        "dflt"
        "offnet"
      ] == [
        "require"
        "auto"
        "off"
      ]
      && llOf llOff "dflt" == "off"
      && llOf llOff "req" == "require"
    ) "eval-cli: cli.<name>.landlock does not reach the profile (or null is not the global value)";
    assert lib.assertMsg
      (
        map (n: (specOf llAuto n).options.landlock) [
          "req"
          "dflt"
          "offnet"
          "offlocal"
        ] == [
          "require"
          "auto"
          "off"
          "off"
        ]
        && (specOf llOff "dflt").options.landlock == "off"
        && (specOf llAuto "dflt").network
        && !(specOf llAuto "offlocal").network
      )
      "eval-cli: the report builder does not get the entry's landlock (null: the global value) and network";
    assert lib.assertMsg (
      (specOf llAuto "req").allowSshAgent && !(specOf llAuto "dflt").allowSshAgent
    ) "eval-cli: the report builder does not get allowSshAgent";
    assert lib.assertMsg (
      specOf llAuto "offnet" == {
        name = "offnet";
        permissions = [ "--filesystem=xdg-run/pipewire-0" ];
        network = true;
        networkMode = null;
        allowSshAgent = false;
        allowUserNamespaces = false;
        options.landlock = "off";
        cli.binds = [
          {
            src = "~/x";
            mode = "rw";
          }
        ];
      }
    ) "eval-cli: the report builder does not get the entry's permissions and binds";
    assert lib.assertMsg (specOf llAuto "userns").allowUserNamespaces
      "eval-cli: the report builder does not get allowUserNamespaces";
    assert lib.assertMsg (lib.all srcRefused [
      "/run"
      "/run/user"
      "/var/run"
      "/var/run/user"
      "/run/user/1000"
      "/run/user/1000/bus"
      "$XDG_RUNTIME_DIR/bus"
      "/nix"
    ]) "eval-cli: a bind of the runtime directory, above it or of /nix is accepted";
    assert lib.assertMsg
      (lib.all srcRefused [
        "/"
        "~/"
        "~/.var"
        "~/.var/cli/other"
        "/run/dbus"
        "/var/run/dbus/system_bus_socket"
        "/run/systemd/private"
        "/run/flatpak"
        "/proc"
        "/nix/var"
        "/nix/var/nix/daemon-socket/socket"
        "/tmp"
        "/tmp/.X11-unix"
        "/tmp/.X11-unix/X0"
      ])
      "eval-cli: a cli bind source that extraBinds refuses (sysSecret), /, the home or ~/.var is accepted";
    assert lib.assertMsg (
      !(lib.any srcRefused [
        "/run/media"
        "/srv/run"
        "/nix/store"
        "/tmp/work"
        "/srv/proc"
        "~/.varx"
        "~/x"
      ])
    ) "eval-cli: a bind source next to a refused one is refused";
    assert lib.assertMsg (
      bad { x.programs = [ "a" ]; } != [ ]
    ) "eval-cli: programs without a package is accepted";
    assert lib.assertMsg (
      builtins.elem "flatnix-cli-tool" hmNames && builtins.elem "flatnix-shell" hmNames
    ) "eval-cli: Home Manager module does not install the cli wrapper (${toString hmNames})";
    # docs/cli-sandbox.md 6.1: the report lists every cli entry with its
    # grants, in the NixOS and in the Home Manager report
    assert lib.assertMsg (
      map (s: s.label) c.system.build.flatnixReport.flatnix.sections == [ cliLabel ]
      && lib.hasPrefix "/nix/store/" (builtins.head c.system.build.flatnixReport.flatnix.sections).path
    ) "eval-cli: the NixOS report has no cli section";
    assert lib.assertMsg (
      map (s: s.label) hmCli.config.home.flatnixReport.flatnix.sections == [ cliLabel ]
    ) "eval-cli: the Home Manager report has no cli section";
    assert lib.assertMsg (
      (mkSystem { security.flatnix.enable = true; }).config.system.build.flatnixReport.flatnix.sections
      == [ ]
    ) "eval-cli: a cli section without cli entries";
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
        "flatnix apps that start processes through Spawn"
        "home.flatnixReport still say"
        "security.flatnix.spawn.interceptFlatpakPortal = true;"
        "security.flatnix.spawn.realFlatpak"
        "security.flatnix.spawn.enable = false;"
      ]
    ) "eval-home-manager-stub: the default host-portal check does not warn";
    # apps built in zypak mode (the default with Spawn) fail without it
    assert lib.assertMsg
      (lib.hasInfix "in zypak mode" (hmActivation hmStub).flatnixSpawnHostPortal.data)
      "eval-home-manager-stub: the host-portal warning does not name the apps in zypak mode";
    assert lib.assertMsg (
      !(lib.hasInfix "in zypak mode"
        (hmStub.extendModules {
          modules = [
            {
              security.flatnix.chromiumSandbox = {
                browsers = "unsandboxed-app";
                electron = "disabled";
              };
            }
          ];
        }).config.home.activation.flatnixSpawnHostPortal.data
      )
    ) "eval-home-manager-stub: the host-portal warning names zypak mode without any";
    # an `&` in the path found is not expanded by bash 5.2's patsub_replacement
    assert lib.assertMsg
      (lib.hasInfix ''//@FOUND@/"$flatnixForeignPortal"}'' (hmActivation hmStub)
      .flatnixSpawnHostPortal.data)
      "eval-home-manager-stub: the found path is not quoted in the replacement";
    # flatnix's portal still running from before is stopped
    assert lib.assertMsg
      (lib.hasInfix "systemctl --user stop flatnix-flatpak-portal.service" (hmActivation hmStub)
      .flatnixSpawnHostPortalRemove.data)
      "eval-home-manager-stub: a running flatnix portal is not stopped when a host portal is found";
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
      # (the flatpak shim, and the permission diff of docs/updates.md 2)
      builtins.attrNames (hmIntercept "/usr/bin/flatpak").config.home.activation == [
        "flatnixFlatpakShim"
        "flatnixPermissions"
      ]
    ) "eval-home-manager-stub: host-portal check with interceptFlatpakPortal";
    assert lib.assertMsg (
      lib.filter (a: !a.assertion) (hmIntercept "/usr/bin/flatpak").config.assertions == [ ]
    ) "eval-home-manager-stub: interceptFlatpakPortal with realFlatpak fails an assertion";
    # interceptFlatpakPortal without realFlatpak: ignored with a warning,
    # the default (activation check) applies
    assert lib.assertMsg
      (
        lib.filter (a: !a.assertion) (hmIntercept null).config.assertions == [ ]
        && (hmActivation (hmIntercept null)) ? flatnixSpawnHostPortal
        && lib.any (lib.hasInfix "interceptFlatpakPortal = true is ignored") (hmIntercept null)
        .config.warnings
        && !(lib.hasInfix "also for real Flatpak apps" (hmIntercept null)
        .config.security.flatnix.spawn.status)
      )
      "eval-home-manager-stub: interceptFlatpakPortal without realFlatpak is not ignored with a warning";
    # realFlatpak without interceptFlatpakPortal: ignored with a warning
    assert lib.assertMsg
      (
        let
          hm = hmStub.extendModules {
            modules = [ { security.flatnix.spawn.realFlatpak = "/usr/bin/flatpak"; } ];
          };
        in
        lib.filter (a: !a.assertion) hm.config.assertions == [ ]
        && lib.any (lib.hasInfix "realFlatpak is ignored") hm.config.warnings
        && (hmActivation hm) ? flatnixSpawnHostPortal
      )
      "eval-home-manager-stub: realFlatpak without interceptFlatpakPortal is not ignored with a warning";
    # spawn.defaultAccess = "all": the same warning as on NixOS, naming
    # home.flatnixReport; nothing for "sandbox"
    assert lib.assertMsg (
      let
        access =
          v: (hmStub.extendModules { modules = [ { security.flatnix.spawn.defaultAccess = v; } ]; }).config;
        w = c: lib.filter (lib.hasInfix "spawn.defaultAccess = \"all\"") c.warnings;
      in
      lib.length (w (access "all")) == 1
      && lib.hasInfix "home.flatnixReport" (lib.concatStrings (w (access "all")))
      && w (access "sandbox") == [ ]
    ) "eval-home-manager-stub: spawn.defaultAccess = \"all\" does not warn once, or \"sandbox\" warns";
    evalCheck "eval-home-manager-stub" (toString (map (x: x.drvPath) hmPkgs));

  # flatnix-migrate and the app index (docs/configuration.md, "Moving existing
  # app data"): installed with /etc/flatnix/apps.json on NixOS (system and
  # per-user sections, keyed by account name), with a baked index plus
  # /etc/flatnix/apps.json in standalone Home Manager, absent when disabled.
  # The NixOS index is built and read by flatnix-migrate itself (--list, a dry
  # run by package name). So is the list of the apps that a launcher fetches
  # at their first start, with the real nix-instantiate: one that has its
  # wrapper, and one whose app is not in the store.
  inherit (p) flatnix-migrate;
  app-index =
    let
      # A launcher as deferred-apps makes them, with `launchNix` in its recipe
      launcher =
        {
          package,
          exe,
          wrapper,
          launchNix,
        }:
        pkgs.runCommand "launcher-${lib.getName package}" {
          passthru = {
            deferred = {
              name = lib.getName package;
              inherit package exe;
            };
            deferredFlatnixRecipe = pkgs.runCommand "recipe-${lib.getName package}" {
              # no dependency on the app
              recipe = builtins.unsafeDiscardStringContext (builtins.toJSON { wrapper = wrapper.drvAttrs; });
              inherit launchNix;
              passAsFile = [
                "recipe"
                "launchNix"
              ];
            } "mkdir $out; cp $recipePath $out/recipe.json; cp $launchNixPath $out/launch.nix";
          };
        } "mkdir $out";
      sys = mkSystem (
        { config, ... }:
        let
          inherit (config.security.flatnix) wrapPackage;
          calculator = wrapPackage pkgs.gnome-calculator;
        in
        {
          security.flatnix = {
            enable = true;
            exclude = [
              "launcher-gnome-calculator"
              "launcher-vlc"
              "launcher-flameshot"
            ];
            apps.flameshot.appId = "org.example.Shot";
          };
          users.users = {
            alice = {
              isNormalUser = true;
              packages = [ pkgs.swayimg ];
            };
            bob = {
              isNormalUser = true;
              packages = [
                (launcher {
                  package = pkgs.gnome-calculator;
                  exe = "gnome-calculator";
                  wrapper = calculator;
                  # the wrapper is there, as after the first start
                  launchNix = ''
                    {
                      outPath = "${pkgs.runCommand "launch" { } "mkdir $out; echo org.gnome.Calculator > $out/app-id"}";
                      wrapperOutputs = [ ${
                        lib.concatMapStringsSep " " (o: "\"${calculator.${o}}\"") calculator.outputs
                      } ];
                    }
                  '';
                })
                (launcher {
                  package = pkgs.vlc;
                  exe = "vlc";
                  wrapper = wrapPackage pkgs.vlc;
                  # as lib/flatnix-launch.nix of deferred-apps: a path of the
                  # store that is not there
                  launchNix = ''
                    let
                      app = builtins.storePath "${builtins.unsafeDiscardStringContext "${pkgs.vlc}"}";
                      wrapper = derivation {
                        name = "vlc";
                        system = "${system}";
                        builder = "/bin/sh";
                        inherit app;
                      };
                    in
                    derivation {
                      name = "launch-vlc";
                      system = "${system}";
                      builder = "/bin/sh";
                      wrapperOutputs = [ wrapper.out ];
                    }
                  '';
                })
                (launcher {
                  package = pkgs.flameshot;
                  exe = "flameshot";
                  wrapper = wrapPackage pkgs.flameshot;
                  launchNix = "throw \"flatnix: no such launch\"";
                })
              ];
            };
          };
        }
      );
      migrateOf = lib.findFirst (x: lib.getName x == "flatnix-migrate") null;
      sysMigrate = migrateOf sys.config.environment.systemPackages;
      hmMigrate = migrateOf hmPkgs;
      index = sys.config.environment.etc."flatnix/apps.json".source;
      deferred = sys.config.environment.etc."flatnix/deferred-apps.json".source;
      # bob's list for every user, as the user of the build reads it
      deferredForAll = pkgs.runCommand "deferred-for-all.json" {
        inherit deferred;
      } "${pkgs.jq}/bin/jq '.apps = .users.bob' $deferred > $out";
      commandOf = lib.findFirst (x: lib.getName x == "flatnix-command") null;
      shimConfigOf =
        ps:
        builtins.fromJSON (
          builtins.unsafeDiscardStringContext
            (lib.findFirst (x: lib.getName x == "flatnix-flatpak-shim") null ps).config
        );
      plain = map builtins.unsafeDiscardStringContext;
    in
    assert lib.assertMsg (
      sysMigrate != null && sysMigrate.indexes == [ "/etc/flatnix/apps.json" ]
    ) "app-index: NixOS does not install flatnix-migrate reading /etc/flatnix/apps.json";
    assert lib.assertMsg (
      sysMigrate.deferred == [ "/etc/flatnix/deferred-apps.json" ]
      && builtins.length hmMigrate.deferred == 2
      && lib.last hmMigrate.deferred == "/etc/flatnix/deferred-apps.json"
    ) "app-index: flatnix-migrate does not read the lists of deferred apps";
    # the `flatnix` command and the shim read the same lists
    assert lib.assertMsg (lib.all
      (
        x:
        (commandOf x.ps).deferred == x.lists
        && (shimConfigOf x.ps).deferred == plain x.lists
        && lib.all (c: lib.hasSuffix "/bin/nix-instantiate" c.nixInstantiate) [
          (builtins.fromJSON (builtins.unsafeDiscardStringContext (commandOf x.ps).config))
          (shimConfigOf x.ps)
        ]
      )
      [
        {
          ps = sys.config.environment.systemPackages;
          lists = sysMigrate.deferred;
        }
        {
          ps = hmPkgs;
          lists = hmMigrate.deferred;
        }
      ]
    ) "app-index: the flatnix command or the shim does not read the lists of deferred apps";
    assert lib.assertMsg (
      migrateOf disabled.config.environment.systemPackages == null
      && !(disabled.config.environment.etc ? "flatnix/apps.json")
    ) "app-index: installed with security.flatnix.enable = false";
    assert lib.assertMsg (
      hmMigrate != null
      && builtins.length hmMigrate.indexes == 2
      && lib.last hmMigrate.indexes == "/etc/flatnix/apps.json"
    ) "app-index: standalone Home Manager does not install flatnix-migrate with its own index";
    pkgs.runCommand "flatnix-app-index-test"
      {
        nativeBuildInputs = [ pkgs.python3 ];
        cfg = builtins.toJSON {
          indexes = [ "${index}" ];
          deferred = [ "${deferred}" ];
          nixInstantiate = "${pkgs.nix}/bin/nix-instantiate";
          inherit (builtins) storeDir;
        };
        commandCfg = builtins.toJSON {
          schemaVersion = 1;
          indexes = [ ];
          deferred = [ "${deferredForAll}" ];
          nixInstantiate = "${pkgs.nix}/bin/nix-instantiate";
          inherit (builtins) storeDir;
        };
        hmIndex = builtins.head hmMigrate.indexes;
        hmDeferred = builtins.head hmMigrate.deferred;
        inherit deferred;
      }
      ''
        python3 -I - ${index} "$hmIndex" <<'PY'
        import json, os, sys
        idx = json.load(open(sys.argv[1]))
        assert idx["schemaVersion"] == 1, idx
        calc = idx["apps"].get("org.gnome.Calculator")
        assert calc and calc.startswith("${builtins.storeDir}/") and os.path.isfile(calc), idx
        assert "org.flatnix.swayimg" in idx["apps"], idx
        assert "org.flatnix.swayimg" in idx["users"]["alice"], idx
        assert "org.gnome.Calculator" not in idx["users"]["alice"], idx
        hm = json.load(open(sys.argv[2]))
        assert "org.gnome.Calculator" in hm["apps"], hm
        PY
        # launcher entries' profiles (<appId>@<desktop ID>.profile.json,
        # docs/architecture.md 5.1.2): only for an app without a profile of
        # its own, and one alone; never under another app ID
        python3 -I - ${root + "/modules/app-index.py"} <<'PY'
        import json, os, subprocess, sys
        store = os.path.join(os.environ["TMPDIR"], "store")
        def out(name, files):
            d = os.path.join(store, name, "share/flatnix")
            os.makedirs(d)
            for f, app_id in files:
                json.dump({"appId": app_id}, open(os.path.join(d, f + ".profile.json"), "w"))
            return os.path.join(store, name)
        app = out("a-app", [("org.a.A", "org.a.A")])
        l1 = out("l1", [("org.a.A@one", "org.a.A"), ("org.b.B@one", "org.b.B"), ("org.c.C@x", "org.c.C")])
        l2 = out("l2", [("org.b.B@two", "org.b.B"), ("org.d.D@", "org.d.D"), ("org.e.E@x", "org.x.X")])
        # entries that differ only in their own command: one sandbox
        for n in ("l3", "l4"):
            d = os.path.join(store, n, "share/flatnix")
            os.makedirs(d)
            open(os.path.join(d, "c"), "w").write("/x\n" if n == "l3" else "/x\n")
            json.dump({"appId": "org.f.F", "command": {"default": [n]}, "storeClosure": os.path.join(d, "c"), "match": {"desktopFiles": [n]}}, open(os.path.join(d, "org.f.F@" + n + ".profile.json"), "w"))
        # the same, but another closure: two sandboxes
        for n, c in (("l5", "/x\n"), ("l6", "/y\n")):
            d = os.path.join(store, n, "share/flatnix")
            os.makedirs(d)
            open(os.path.join(d, "c"), "w").write(c)
            json.dump({"appId": "org.g.G", "storeClosure": os.path.join(d, "c")}, open(os.path.join(d, "org.g.G@" + n + ".profile.json"), "w"))
        outs = [app, l1, l2] + [os.path.join(store, n) for n in ("l3", "l4", "l5", "l6")]
        json.dump({"flatnix": {"storeDir": store, "apps": outs}}, open("attrs.json", "w"))
        subprocess.run([sys.executable, "-I", sys.argv[1], "attrs.json", "idx.json"], check=True)
        apps = json.load(open("idx.json"))["apps"]
        assert apps == {
            "org.a.A": os.path.join(app, "share/flatnix/org.a.A.profile.json"),
            "org.b.B": os.path.join(l1, "share/flatnix/org.b.B@one.profile.json"),
            "org.c.C": os.path.join(l1, "share/flatnix/org.c.C@x.profile.json"),
            "org.f.F": os.path.join(store, "l3/share/flatnix/org.f.F@l3.profile.json"),
            "org.g.G": None,
        }, apps
        PY
        echo "$cfg" > cfg.json
        export HOME=$TMPDIR/home
        mkdir -p $HOME/.config/gnome-calculator
        echo x > $HOME/.config/gnome-calculator/settings
        migrate=${sysMigrate}/bin/flatnix-migrate
        $migrate --config cfg.json --list | tee $out
        grep -E '^org.gnome.Calculator +.*gnome-calculator' $out
        $migrate --config cfg.json -n gnome-calculator $HOME/.config/gnome-calculator | tee -a $out
        grep -F -- '-> ~/.var/app/org.gnome.Calculator/config/gnome-calculator' $out
        test ! -e $HOME/.var
        # apps that a launcher fetches: the same as their user, with Nix
        # evaluating the recipes and nothing else
        python3 -I - "$deferred" "$hmDeferred" <<'PY'
        import json, sys
        d, hm = (json.load(open(p)) for p in sys.argv[1:])
        assert hm == {"schemaVersion": 1, "apps": [], "users": {}}, hm
        assert d["apps"] == [] and list(d["users"]) == ["bob"], d
        d["apps"] = d["users"].pop("bob")
        assert [(e["name"], e["program"], e["appId"]) for e in d["apps"]] == [
            ("gnome-calculator", "gnome-calculator", None),  # no alias
            ("vlc", "vlc", "org.videolan.VLC"),
            ("flameshot", "flameshot", "org.example.Shot"),
        ], d
        assert len({e["sandbox"] for e in d["apps"]}) == 3, d
        json.dump(d, open("deferred.json", "w"))
        PY
        cat > run.py <<'PY'
        import sys
        sys.path.insert(0, sys.argv[1])
        import flatnix_migrate as M
        # the build cannot add a file to the store: only the list is read
        # from elsewhere
        load = M.load_store_json
        def read(path, store, what):
            if what == "list of deferred apps":
                return M.json.load(open("deferred.json"))
            return {"apps": {}} if what == "app index" else load(path, store, what)
        M.load_store_json = read
        sys.exit(M.main(["--config", "cfg.json", *sys.argv[2:]]))
        PY
        deferred() { NIX_REMOTE=dummy:// python3 -I run.py ${sysMigrate}/lib/flatnix-migrate "$@"; }
        deferred --list 2> err | tee list
        grep -E '^org.gnome.Calculator +.*gnome-calculator' list
        grep -E '^org.videolan.VLC +vlc .*[(]not started yet[)]$' list
        grep -E '^org.example.Shot +flameshot .*[(]not found[)]$' list
        grep -F 'flatnix: no such launch' err
        for name in org.gnome.Calculator gnome-calculator; do
          deferred -n $name $HOME/.config/gnome-calculator > plan
          grep -F -- '-> ~/.var/app/org.gnome.Calculator/config/gnome-calculator' plan
        done
        for name in org.videolan.VLC vlc; do
          ! deferred -n $name $HOME/.config/gnome-calculator 2> err
          grep -F 'vlc has no flatnix sandbox on this machine yet' err
        done
        test ! -e $HOME/.var
        # the same in the `flatnix` command
        echo "$commandCfg" > command.json
        export XDG_RUNTIME_DIR=$TMPDIR/rt
        flatnix() {
          NIX_REMOTE=dummy:// ${sys.config.security.flatnix.package}/bin/flatnix \
            --flatnix-config=$PWD/command.json -- "$@"
        }
        flatnix list --columns=application,installation 2> err | tee list
        printf '%s\t%s\n' org.gnome.Calculator flatnix org.example.Shot unknown \
          org.videolan.VLC not-started | cmp - list
        grep -F 'flatnix: no such launch' err
        flatnix info gnome-calculator | grep -E '^ +ID: org.gnome.Calculator$'
        flatnix info vlc | grep -E '^ +ID: org.videolan.VLC [(]expected[)]$'
      '';

  # The `flatnix` command (flatnix list/info/report): on PATH with the app
  # indexes and the reports, never wrapped itself (and reported as not
  # wrapped); /etc/flatnix/report.{txt,json} linked on NixOS, the data
  # directory in standalone Home Manager. The binary is run on the real
  # index and report of a small system.
  inspect-command =
    let
      sys = enabled;
      commandOf = lib.findFirst (x: lib.getName x == "flatnix-command") null;
      cmd = commandOf sys.config.environment.systemPackages;
      hmCmd = commandOf hmPkgs;
      etc = sys.config.environment.etc;
      report = sys.config.system.build.flatnixReport;
    in
    assert lib.assertMsg (
      cmd != null
      && cmd.flatnixSkip
      && !isWrapped cmd
      && cmd.indexes == [ "/etc/flatnix/apps.json" ]
      && cmd.reportDirs == [ "/etc/flatnix" ]
      && cmd.meta.mainProgram == "flatnix"
    ) "inspect-command: NixOS does not install the flatnix command (unwrapped, reading /etc/flatnix)";
    assert lib.assertMsg (
      etc."flatnix/report.txt".source == "${report}/report.txt"
      && etc."flatnix/report.json".source == "${report}/report.json"
    ) "inspect-command: the report is not linked into /etc/flatnix";
    assert lib.assertMsg (
      commandOf disabled.config.environment.systemPackages == null
      && !(disabled.config.environment.etc ? "flatnix/report.txt")
    ) "inspect-command: installed with security.flatnix.enable = false";
    assert lib.assertMsg
      (
        hmCmd != null
        && hmCmd.flatnixSkip
        && !isWrapped hmCmd
        && builtins.length hmCmd.indexes == 2
        && lib.last hmCmd.indexes == "/etc/flatnix/apps.json"
        &&
          hmCmd.reportDirs == [
            "/home/stub/.local/share/flatnix"
            "/etc/flatnix"
          ]
        &&
          hmStub.config.xdg.dataFile."flatnix/report.txt".source
          == "${hmStub.config.home.flatnixReport}/report.txt"
      )
      "inspect-command: standalone Home Manager does not install the flatnix command with its index and report";
    pkgs.runCommand "flatnix-inspect-command-test"
      {
        nativeBuildInputs = [ pkgs.python3 ];
        cfg = builtins.toJSON {
          schemaVersion = 1;
          indexes = [ "${etc."flatnix/apps.json".source}" ];
          reportDirs = [ "${report}" ];
          inherit (builtins) storeDir;
        };
        passAsFile = [ "cfg" ];
      }
      ''
        export HOME=$TMPDIR/home XDG_RUNTIME_DIR=$TMPDIR/rt
        mkdir -p $HOME $XDG_RUNTIME_DIR
        # the command itself is in the report, not wrapped
        python3 -I - ${report}/report.json <<'PY'
        import json, sys
        rows = [r for r in json.load(open(sys.argv[1]))["packages"] if r["pname"] == "flatnix-command"]
        assert [r["decision"] for r in rows] == ["not-wrapped"], rows
        PY
        flatnix() { ${cmd}/bin/flatnix "$@"; }
        raw() { ${sys.config.security.flatnix.package}/bin/flatnix --flatnix-config="$cfgPath" -- "$@"; }
        flatnix --version | grep -E '^flatnix [0-9]'
        raw list --columns=application | tee $out
        grep -Fx org.gnome.Calculator $out
        raw info org.gnome.Calculator | tee -a $out
        grep -E '^ +ID: org.gnome.Calculator$' $out
        raw info --show-permissions org.gnome.Calculator | tee -a $out
        grep -Fx '[Context]' $out
        raw info --file-access /etc/shadow org.gnome.Calculator | tee -a $out
        raw report > report.txt
        cmp report.txt ${report}/report.txt
        raw report --json > report.json
        cmp report.json ${report}/report.json
        # an app that is not installed, and a bad command line
        raw info --show-permissions org.example.Missing && exit 1
        raw info --show-metadata org.gnome.Calculator && exit 1
        true
      '';

  # `flatnix cves` (docs/cves.md): off by default (the command's
  # configuration has no vulnix, the report no CVE line); with
  # cves.enable the configuration names vulnix and the report says the
  # command exists. Then the real vulnix runs through the real `flatnix`
  # command on two fixture apps, offline, with its cache in the runtime
  # directory's .flatnix: the fixture NVD feed
  # (tests/fixtures/cves-nvd-feed.json) is served on the loopback and the
  # fixture derivations are registered in a store database of the build's
  # own. The vulnerable app's closure has libcvefixture-1.2.3: one CVE
  # matches by version, one is left out because the derivation's patch is
  # named after it, one is for older versions; the clean app's package
  # has a newer version than its CVE.
  cves-command =
    let
      commandOf = lib.findFirst (x: lib.getName x == "flatnix-command") null;
      on = enabled.extendModules { modules = [ { security.flatnix.cves.enable = true; } ]; };
      cmdOff = commandOf enabled.config.environment.systemPackages;
      cmdOn = commandOf on.config.environment.systemPackages;
      hmOn = hmStub.extendModules { modules = [ { security.flatnix.cves.enable = true; } ]; };
      hmCmdOn = commandOf hmOn.config.home.packages;
      launcher = enabled.config.security.flatnix.package;
      # fixture packages: no stdenv, so the whole derivation closure is a
      # few files that can be registered in the build's own store database
      fixtureDrv =
        name: script: extra:
        builtins.derivation (
          {
            inherit name system;
            builder = "/bin/sh";
            args = [
              "-c"
              script
            ];
          }
          // extra
        );
      lib' = fixtureDrv "libcvefixture-1.2.3" "echo lib > $out" {
        patches = [ (builtins.toFile "CVE-2099-0002.patch" "fixture\n") ];
      };
      vulnApp = fixtureDrv "cvefixture-app-1.0" "echo ${lib'} > $out" { };
      cleanApp = fixtureDrv "cleanfixture-2.0" "echo clean > $out" { };
      fixtures = [
        lib'
        vulnApp
        cleanApp
      ];
      drvOf = d: builtins.unsafeDiscardOutputDependency d.drvPath;
      registration = pkgs.closureInfo { rootPaths = fixtures ++ map drvOf fixtures; };
      # the index and profiles of the two fixture apps: the gnome-calculator
      # profile of `enabled` with the app ID, package and grants replaced
      apps =
        pkgs.runCommand "flatnix-cves-fixture-apps"
          {
            nativeBuildInputs = [ pkgs.python3 ];
            index = enabled.config.environment.etc."flatnix/apps.json".source;
            vuln = "${vulnApp}";
            clean = "${cleanApp}";
          }
          ''
            python3 -I - <<'PY'
            import json, os
            out = os.environ["out"]
            idx = json.load(open(os.environ["index"]))
            base = json.load(open(idx["apps"]["org.gnome.Calculator"]))
            apps = {}
            for app_id, name, path, fs in (
                ("org.flatnix.CveFixture", "cvefixture-app-1.0", os.environ["vuln"], ["home", "xdg-download"]),
                ("org.flatnix.CleanFixture", "cleanfixture-2.0", os.environ["clean"], []),
            ):
                p = json.loads(json.dumps(base))
                p["appId"] = app_id
                p["match"]["package"] = {"name": name, "outputs": {"out": path}}
                p["permissions"]["context"]["filesystems"] = fs
                p["permissions"]["context"]["shared"] = ["ipc"]
                apps[app_id] = f"{out}/{app_id}.profile.json"
                os.makedirs(out, exist_ok=True)
                json.dump(p, open(apps[app_id], "w"))
            json.dump({"schemaVersion": 1, "apps": apps}, open(f"{out}/apps.json", "w"))
            PY
          '';
    in
    assert lib.assertMsg (
      cmdOff != null && cmdOff.vulnix == null && !enabled.config.security.flatnix.cves.enable
    ) "cves-command: flatnix cves is on by default";
    assert lib.assertMsg (
      cmdOn != null && cmdOn.vulnix != null && cmdOn.vulnix.drvPath == pkgs.vulnix.drvPath
    ) "cves-command: cves.enable does not put vulnix into the flatnix command's configuration";
    assert lib.assertMsg (
      hmCmdOn != null && hmCmdOn.vulnix != null && (commandOf hmPkgs).vulnix == null
    ) "cves-command: standalone Home Manager's flatnix command does not follow cves.enable";
    pkgs.runCommand "flatnix-cves-command-test"
      {
        nativeBuildInputs = [
          pkgs.python3
          pkgs.nix
        ];
        cfg = builtins.toJSON {
          schemaVersion = 1;
          indexes = [ "${apps}/apps.json" ];
          reportDirs = [ ];
          inherit (builtins) storeDir;
          vulnix = lib.getExe pkgs.vulnix;
        };
        passAsFile = [ "cfg" ];
        feed = ../tests/fixtures/cves-nvd-feed.json;
        cmdOff = "${cmdOff}";
        cmdOn = "${cmdOn}";
        reportOff = "${enabled.config.system.build.flatnixReport}";
        reportOn = "${on.config.system.build.flatnixReport}";
        broad = builtins.toFile "broad.py" ''
          import ast, re, sys
          py = open(sys.argv[1]).read()
          want = ast.literal_eval(re.search(r"^BROAD_FILESYSTEMS = (\([^)]*\))", py, re.M).group(1))
          rs = open(sys.argv[2]).read()
          body = re.search(r"pub const BROAD_FILESYSTEMS: &\[&str\] = &\[(.*?)\];", rs, re.S).group(1)
          got = tuple(re.findall(r'"([^"]*)"', body))
          assert got == want, (got, want)
        '';
      }
      ''
        export HOME=$TMPDIR/home XDG_RUNTIME_DIR=$TMPDIR/rt
        mkdir -p $HOME $XDG_RUNTIME_DIR
        # cves.rs mirrors context.py's broad filesystems
        python3 -I $broad ${../lib/mkprofile/flatnix_mkprofile/context.py} ${../launcher/src/cves.rs}
        # off: the command says how to turn it on; the report has no line
        if $cmdOff/bin/flatnix cves > off.txt 2> off.err; then exit 1; fi
        grep -F 'security.flatnix.cves.enable = true' off.err
        ! grep -F 'flatnix cves' $reportOff/report.txt
        python3 -I -c 'import json, sys; assert json.load(open(sys.argv[1]))["cves"] is None' $reportOff/report.json
        # on: one report line, no findings in the report
        grep -E '^CVEs: `flatnix cves` lists known vulnerabilities per app' $reportOn/report.txt
        python3 -I -c 'import json, sys; assert json.load(open(sys.argv[1]))["cves"] == {"command": "flatnix cves"}' $reportOn/report.json
        grep -F '"vulnix":' $cmdOn/share/flatnix-command/config.json

        # the fixture feed, as every yearly and the modified archive
        mkdir feed
        python3 -I - "$feed" feed <<'PY'
        import datetime, gzip, sys
        data = open(sys.argv[1], "rb").read()
        y = datetime.date.today().year
        for name in [str(n) for n in range(y - 7, y + 2)] + ["modified"]:
            with gzip.open(f"{sys.argv[2]}/nvdcve-2.0-{name}.json.gz", "wb") as f:
                f.write(data)
        PY
        python3 -I - feed > port <<'PY' &
        import functools, http.server, sys
        h = functools.partial(http.server.SimpleHTTPRequestHandler, directory=sys.argv[1])
        s = http.server.HTTPServer(("127.0.0.1", 0), h)
        print(s.server_address[1], flush=True)
        s.serve_forever()
        PY
        server=$!
        for _ in $(seq 100); do [ -s port ] && break; sleep 0.1; done
        mirror="http://127.0.0.1:$(cat port)/"

        # a store database of the build's own, with the fixture outputs
        # and their derivations (vulnix --closure asks Nix for both)
        export NIX_REMOTE="local?store=${builtins.storeDir}&state=$TMPDIR/state&log=$TMPDIR/log"
        nix-store --load-db < ${registration}/registration

        raw() { ${launcher}/bin/flatnix --flatnix-config="$cfgPath" -- "$@"; }
        set +e
        raw cves --mirror "$mirror" > cves.txt 2> cves.err
        code=$?
        raw cves --json --mirror "$mirror" org.flatnix.CleanFixture > clean.json 2> clean.err
        clean=$?
        set -e
        kill $server
        cat cves.txt cves.err clean.json clean.err
        [ "$code" = 2 ]
        [ "$clean" = 0 ]
        # vulnix's cache is in the runtime directory's .flatnix (out of every
        # sandbox's reach; the fixture app with `home` could write ~/.cache),
        # 0700, kept for the next run; nothing is put below the home
        [ "$(stat -c %a $XDG_RUNTIME_DIR/.flatnix/vulnix)" = 700 ]
        [ -n "$(ls -A $XDG_RUNTIME_DIR/.flatnix/vulnix)" ]
        [ ! -e $HOME/.cache ]
        ! grep -F warning cves.err clean.err
        python3 -I - cves.txt clean.json <<'PY'
        import json, sys
        text = open(sys.argv[1]).read()
        want = (
            "org.flatnix.CveFixture  cvefixture-app-1.0\n"
            "    grants: filesystem=home\n"
            "    1 known CVE in 1 package:\n"
            "      libcvefixture-1.2.3  CVE-2099-0001 (9.8)\n"
            "    NOTE: known CVEs and broad grants\n"
            "org.flatnix.CleanFixture  cleanfixture-2.0\n"
            "    grants: no broad grants\n"
            "    no known CVEs\n"
            "\n"
            "2 apps scanned: 1 with known CVEs (1 of them with broad grants), 0 failed\n"
        )
        assert text.startswith(want), text
        for cve in ("CVE-2099-0002", "CVE-2099-0003", "CVE-2099-0004"):
            assert cve not in text, (cve, text)
        j = json.load(open(sys.argv[2]))
        assert [a["appId"] for a in j["apps"]] == ["org.flatnix.CleanFixture"], j
        assert j["apps"][0]["findings"] == [] and j["apps"][0]["error"] is None, j
        PY
        cp cves.txt $out
      '';

  # Unmatched `exclude` strings (typos, app IDs) are warned about, with
  # hints, as unmatched `apps.<name>` keys are; matching entries and
  # packages are not.
  eval-exclude-typos =
    let
      sys = mkSystem (
        { pkgs, ... }:
        {
          security.flatnix = {
            enable = true;
            exclude = [
              "htop"
              "swayimgg"
              "org.gnome.Calculator"
              pkgs.hello
            ];
          };
        }
      );
      excludeWarnings = w: lib.filter (lib.hasInfix "`exclude` entries match no") w;
      hm = hmStub.extendModules {
        modules = [ { security.flatnix.exclude = [ "ripgreb" ]; } ];
      };
      one = w: builtins.length (excludeWarnings w) == 1;
      text = w: builtins.head (excludeWarnings w);
    in
    assert lib.assertMsg (
      one sys.config.warnings
      && lib.hasInfix ''"swayimgg" (did you mean "swayimg"'' (text sys.config.warnings)
      && lib.hasInfix ''"org.gnome.Calculator" (an app ID?'' (text sys.config.warnings)
      && !(lib.hasInfix ''"htop"'' (text sys.config.warnings))
    ) "eval-exclude-typos: NixOS: ${toString sys.config.warnings}";
    assert lib.assertMsg (
      one hm.config.warnings
      && lib.hasInfix ''"ripgreb" (did you mean "ripgrep"'' (text hm.config.warnings)
    ) "eval-exclude-typos: Home Manager: ${toString hm.config.warnings}";
    # the modules declare their class: the Home Manager module is refused
    # in a NixOS evaluation (and accepted without a class, as hmStub is)
    assert lib.assertMsg (
      let
        asNixOS = lib.evalModules {
          class = "nixos";
          specialArgs = { inherit pkgs; };
          modules = [
            self.homeManagerModules.default
            hmStubOptions
          ];
        };
      in
      !(builtins.tryEval asNixOS.config.warnings).success
    ) "eval-exclude-typos: the Home Manager module is accepted in a NixOS evaluation";
    evalCheck "eval-exclude-typos" (
      sys.config.system.build.toplevel.drvPath + hm.config.home.flatnixReport.drvPath
    );

  # docs/spawn.md 6.4: the chromiumSandbox defaults and the zypak assertion
  # (evaluation only; Chromium is never built). `spec` is the wrapper's
  # flatnix spec for nixpkgs' chromium and element-desktop. The defaults
  # follow `spawn.available`, not `spawn.enable`: with services.flatpak.enable
  # and no interceptFlatpakPortal Spawn is off (2.4), so browsers are left
  # unwrapped and Electron apps run with their own sandbox off, without an
  # error; an explicit zypak there is one.
  eval-chromium-sandbox =
    let
      specOf = sys: p: (sys.config.security.flatnix.wrapPackage p).flatnixSpec;
      failed = sys: map (a: a.message) (lib.filter (a: !a.assertion) sys.config.assertions);
      # Spawn is on by default on NixOS: zypak for both kinds
      dflt = specOf enabled pkgs.chromium;
      withFlatpak = extra: mkSystem (lib.recursiveUpdate { services.flatpak.enable = true; } extra);
      fp = withFlatpak { security.flatnix.enable = true; };
      fpspec = specOf fp pkgs.chromium;
      fpIntercept = withFlatpak {
        security.flatnix = {
          enable = true;
          spawn.interceptFlatpakPortal = true;
        };
      };
      fpZypak = withFlatpak {
        security.flatnix = {
          enable = true;
          chromiumSandbox.browsers = "zypak";
        };
      };
      noSpawn = mkSystem {
        security.flatnix = {
          enable = true;
          spawn.enable = false;
        };
      };
      nspec = specOf noSpawn pkgs.element-desktop;
      zypakNoSpawn = mkSystem {
        security.flatnix = {
          enable = true;
          spawn.enable = false;
          apps.element-desktop.chromiumSandbox = "zypak";
        };
      };
      explicit = mkSystem {
        security.flatnix = {
          enable = true;
          chromiumSandbox.browsers = "disabled";
        };
      };
      espec = specOf explicit pkgs.chromium;
    in
    assert lib.assertMsg (
      dflt.chromiumSandbox == {
        browsers = "zypak";
        electron = "zypak";
      }
    ) "eval-chromium-sandbox: default ${builtins.toJSON dflt.chromiumSandbox}";
    assert lib.assertMsg (
      dflt.zypak != null && lib.hasSuffix "/bin/flatnix-zypak-launch" dflt.zypak.launch
    ) "eval-chromium-sandbox: no zypak in the default spec";
    assert lib.assertMsg (failed enabled == [ ]) "eval-chromium-sandbox: default assertions fail";
    # Flatpak enabled without the opt-in: Spawn unavailable, no zypak
    assert lib.assertMsg
      (
        !fp.config.security.flatnix.spawn.available
        &&
          fpspec.chromiumSandbox == {
            browsers = "unsandboxed-app";
            electron = "disabled";
          }
        && fpspec.zypak == null
      )
      "eval-chromium-sandbox: Flatpak without interceptFlatpakPortal ${builtins.toJSON fpspec.chromiumSandbox}";
    assert lib.assertMsg (
      failed fp == [ ]
    ) "eval-chromium-sandbox: Flatpak without the opt-in fails: ${toString (failed fp)}";
    assert lib.assertMsg (lib.any (lib.hasInfix "Spawn for flatnix apps is OFF") fp.config.warnings)
      "eval-chromium-sandbox: Flatpak without the opt-in does not warn";
    assert lib.assertMsg (lib.any
      (m: lib.hasInfix "chromiumSandbox.browsers" m && lib.hasInfix "interceptFlatpakPortal = true" m)
      (failed fpZypak)
    ) "eval-chromium-sandbox: zypak with Flatpak and without the opt-in is not an error";
    assert lib.assertMsg (
      (specOf fpIntercept pkgs.chromium).chromiumSandbox == {
        browsers = "zypak";
        electron = "zypak";
      }
      && failed fpIntercept == [ ]
    ) "eval-chromium-sandbox: Flatpak with interceptFlatpakPortal is not zypak";
    assert lib.assertMsg (
      nspec.chromiumSandbox == {
        browsers = "unsandboxed-app";
        electron = "disabled";
      }
      && nspec.zypak == null
    ) "eval-chromium-sandbox: spawn.enable = false ${builtins.toJSON nspec.chromiumSandbox}";
    assert lib.assertMsg (failed noSpawn == [ ]) "eval-chromium-sandbox: spawn.enable = false fails";
    assert lib.assertMsg (lib.any (lib.hasInfix "apps.element-desktop.chromiumSandbox") (
      failed zypakNoSpawn
    )) "eval-chromium-sandbox: zypak with spawn.enable = false is not an error";
    assert lib.assertMsg (
      espec.chromiumSandbox == {
        browsers = "disabled";
        electron = "zypak";
      }
    ) "eval-chromium-sandbox: explicit browsers = disabled ${builtins.toJSON espec.chromiumSandbox}";
    evalCheck "eval-chromium-sandbox" (builtins.toJSON dflt.chromiumSandbox);

  # apps.<name>.allowUserNamespaces (docs/apps.md, "Firefox-based browsers";
  # opt-in only): the option reaches only that app's wrapper spec, every other
  # wrapper (also another Gecko browser, firefox next to librewolf) has it
  # off, it is false by default, and the module adds no warning or assertion
  # for it (evaluation only: nothing is built).
  eval-allow-userns =
    let
      specOf = sys: p: (sys.config.security.flatnix.wrapPackage p).flatnixSpec;
      withBrowsers =
        apps:
        mkSystem (
          { pkgs, ... }:
          {
            security.flatnix = {
              enable = true;
              inherit apps;
            };
            environment.systemPackages = [
              pkgs.librewolf
              pkgs.firefox
            ];
          }
        );
      on = withBrowsers { librewolf.allowUserNamespaces = true; };
      off = withBrowsers { };
      failed = map (a: a.message) (lib.filter (a: !a.assertion) on.config.assertions);
      ov = spec: lib.mapAttrs (_: e: e.allowUserNamespaces) spec.overrides;
      lw = specOf on pkgs.librewolf;
      others = map ov [
        (specOf on pkgs.firefox)
        (specOf on pkgs.gnome-calculator)
        (specOf off pkgs.librewolf)
        (specOf off pkgs.firefox)
      ];
      appOpts = enabled.options.security.flatnix.apps.type.getSubOptions [ ];
    in
    assert lib.assertMsg (
      appOpts.allowUserNamespaces.default == false
    ) "eval-allow-userns: apps.<name>.allowUserNamespaces is not false by default";
    assert lib.assertMsg (
      ov lw == { librewolf = true; }
    ) "eval-allow-userns: librewolf overrides ${builtins.toJSON (ov lw)}";
    assert lib.assertMsg (lib.all (
      o: lib.all (v: v == false) (lib.attrValues o)
    ) others) "eval-allow-userns: set for another app: ${builtins.toJSON others}";
    assert lib.assertMsg (failed == [ ]) "eval-allow-userns: assertions fail: ${toString failed}";
    assert lib.assertMsg (
      on.config.warnings == off.config.warnings
    ) "eval-allow-userns: new warnings: ${toString on.config.warnings}";
    evalCheck "eval-allow-userns" (builtins.toJSON (ov lw));

  # The standalone Home Manager host-portal check, run: a foreign
  # org.freedesktop.portal.Flatpak.service in $XDG_DATA_DIRS is found, the
  # warning names its path verbatim (an `&` in it is not expanded by bash
  # 5.2's patsub_replacement) and flatnixSpawnOff is set; flatnix's own
  # file is skipped.
  spawn-host-portal-check =
    pkgs.runCommand "flatnix-spawn-host-portal-check"
      {
        check = (hmActivation hmStub).flatnixSpawnHostPortal.data;
        passAsFile = [ "check" ];
      }
      ''
        set -euo pipefail
        warnEcho() { printf '%s\n' "$*" >> warn.txt; }
        own="$PWD/own/share"
        host="$PWD/a&b/share"
        mkdir -p "$own/dbus-1/services" "$host/dbus-1/services"
        printf '%s\n' '[D-BUS Service]' 'Name=org.freedesktop.portal.Flatpak' \
          'SystemdService=flatnix-flatpak-portal.service' > "$own/dbus-1/services/org.freedesktop.portal.Flatpak.service"
        export XDG_DATA_DIRS="$own"
        source "$checkPath"
        [ -z "$flatnixSpawnOff" ] && [ ! -e warn.txt ] || { echo "flatnix's own file counted as a host portal"; exit 1; }
        printf '%s\n' '[D-BUS Service]' 'Name=org.freedesktop.portal.Flatpak' \
          'SystemdService=flatpak-portal.service' > "$host/dbus-1/services/org.freedesktop.portal.Flatpak.service"
        export XDG_DATA_DIRS="$own:$host"
        source "$checkPath"
        cat warn.txt
        [ "$flatnixSpawnOff" = 1 ] || { echo "flatnixSpawnOff not set"; exit 1; }
        grep -qF "($host/dbus-1/services/org.freedesktop.portal.Flatpak.service)" warn.txt \
          || { echo "the warning does not name the host's file verbatim"; exit 1; }
        touch $out
      '';

  # Spawn modes (docs/spawn.md 2.2, 2.4). Default: flatnix's own portal
  # unit, the system Flatpak's flatpak-portal.service gets no drop-in. With
  # services.flatpak.enable and no choice (D2a, flatnix gives way): no
  # error, nothing wired, Spawn unavailable, one warning that names
  # what it affects and both settings. An explicit spawn.enable = true
  # (mkDefault included) there is an evaluation error.
  # interceptFlatpakPortal: the drop-in, no own unit; without
  # services.flatpak.enable it is ignored with a warning (mode A), and
  # realFlatpak where it is not used is ignored with a warning.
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
      fpMkDefault = withFlatpak {
        security.flatnix = {
          enable = true;
          spawn.enable = lib.mkDefault true;
        };
      };
      fpRealFlatpak = withFlatpak {
        security.flatnix = {
          enable = true;
          spawn.realFlatpak = "/run/current-system/sw/bin/flatpak";
        };
      };
      noFpRealFlatpak = mkSystem {
        security.flatnix = {
          enable = true;
          spawn.realFlatpak = "/run/current-system/sw/bin/flatpak";
        };
      };
      hasWarning = t: sys: lib.any (lib.hasInfix t) sys.config.warnings;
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
      "flatnix apps that start processes through Spawn"
      "The flatnix report marks each app that sets"
      "Real Flatpak apps are"
      "security.flatnix.spawn.interceptFlatpakPortal = true;"
      "passes the Spawn calls of real Flatpak apps on to"
      "security.flatnix.spawn.enable = false;"
    ]) "eval-spawn-modes: the Spawn warning lacks a part:\n${fpWarning}";
    # zypak (docs/spawn.md 6.4): with chromiumSandbox automatic, browsers
    # are left unwrapped and Electron apps lose Chromium's sandbox; one
    # bullet each, and none for a kind the configuration sets
    assert lib.assertMsg (lib.all (t: lib.hasInfix t fpWarning) [
      "Chromium-family browsers are not wrapped"
      "Electron apps run with Chromium's own sandbox off"
      "zypak needs Spawn"
    ]) "eval-spawn-modes: the Spawn warning lacks the Chromium/Electron bullets:\n${fpWarning}";
    assert lib.assertMsg (
      let
        w = lib.concatStrings (
          spawnWarnings (withFlatpak {
            security.flatnix = {
              enable = true;
              chromiumSandbox.browsers = "disabled";
            };
          })
        );
      in
      !(lib.hasInfix "Chromium-family browsers are not wrapped" w)
      && lib.hasInfix "Electron apps run with Chromium's own sandbox off" w
    ) "eval-spawn-modes: the browser bullet appears for an explicit chromiumSandbox.browsers";
    # standalone Home Manager (docs/spawn.md 2.4, 6.4): the activation
    # warning about a host portal suggests "disabled" for both kinds first
    # (the apps stay wrapped), names "unsandboxed-app" only as the choice
    # that unwraps browsers, and says that spawn.enable = false makes
    # automatic browsers "unsandboxed-app"
    assert lib.assertMsg
      (
        let
          w = (hmActivation hmStub).flatnixSpawnHostPortal.data or "";
          idx = t: lib.stringLength (lib.head (lib.splitString t w));
        in
        lib.all (t: lib.hasInfix t w) [
          ''security.flatnix.chromiumSandbox.browsers = "disabled";''
          ''security.flatnix.chromiumSandbox.electron = "disabled";''
          "keep them wrapped"
          "leaves them unwrapped"
          "any package can forge"
          "With security.flatnix.spawn.enable = false"
        ]
        && idx ''browsers = "disabled"'' < idx ''"unsandboxed-app"''
      )
      "eval-spawn-modes: the Home Manager host-portal warning does not put \"disabled\" first:\n${
        (hmActivation hmStub).flatnixSpawnHostPortal.data or ""
      }";
    assert lib.assertMsg (
      !(lib.hasInfix "will not start" fpWarning)
    ) "eval-spawn-modes: the Spawn warning names effects Spawn off does not have:\n${fpWarning}";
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
      // {
        defaultAccess = "none";
        yielded = true;
      }
    ) "eval-spawn-modes: the report does not get the Spawn status, default access and yielded";
    # spawn.yielded (read by flatnix doctor instead of the status text):
    # true only when the module gave way to services.flatpak
    assert lib.assertMsg (
      fpDefault.config.security.flatnix.spawn.yielded
      && !enabled.config.security.flatnix.spawn.yielded
      && !fpIntercept.config.security.flatnix.spawn.yielded
      && !fpOff.config.security.flatnix.spawn.yielded
      && !fpExplicit.config.security.flatnix.spawn.yielded
      && !enabled.config.system.build.flatnixReport.flatnix.spawn.yielded
    ) "eval-spawn-modes: spawn.yielded is not true exactly when Spawn gave way to a system Flatpak";
    # spawn.defaultAccess (security-tradeoffs.md 3.3, docs/spawn.md 5.1):
    # exactly one warning for "all", none for "none" (the default) and
    # "sandbox" (narrower than the caller by construction); the report's
    # header gets the level either way
    assert lib.assertMsg (
      let
        access =
          v:
          mkSystem {
            security.flatnix = {
              enable = true;
              spawn.defaultAccess = v;
            };
          };
        w = sys: lib.filter (lib.hasInfix "spawn.defaultAccess = \"all\"") sys.config.warnings;
        all = access "all";
        text = lib.concatStrings (w all);
      in
      lib.length (w all) == 1
      && lib.all (t: lib.hasInfix t text) [
        "every app without its own"
        "relaunch itself through Spawn"
        "unconfined copy"
        "apps.<name>.spawn = \"all\""
        "system.build.flatnixReport"
      ]
      && w enabled == [ ]
      && w (access "none") == [ ]
      && w (access "sandbox") == [ ]
      && all.config.system.build.flatnixReport.flatnix.spawn.defaultAccess == "all"
    ) "eval-spawn-modes: spawn.defaultAccess = \"all\" does not warn once, or another level warns";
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
    # removing services.flatpak.enable from an interception setup does not
    # break it: ignored with a warning, flatnix's own portal (mode A)
    assert lib.assertMsg (failed noFpIntercept == [ ])
      "eval-spawn-modes: interceptFlatpakPortal without services.flatpak.enable fails: ${
        toString (map (a: a.message) (failed noFpIntercept))
      }";
    assert lib.assertMsg (
      ownUnit noFpIntercept
      && ownDbus noFpIntercept
      && flatpakFLATPAK noFpIntercept == null
      &&
        (svcs noFpIntercept).flatnix-flatpak-portal.environment.FLATPAK == (svcs enabled)
        .flatnix-flatpak-portal.environment.FLATPAK
    ) "eval-spawn-modes: interceptFlatpakPortal without services.flatpak.enable is not mode A";
    assert lib.assertMsg (
      hasWarning "interceptFlatpakPortal = true is ignored" noFpIntercept
      && spawnWarnings noFpIntercept == [ ]
    ) "eval-spawn-modes: interceptFlatpakPortal without services.flatpak.enable: no warning";
    assert lib.assertMsg
      (
        spawnOf noFpIntercept == {
          available = true;
          status = "on (flatnix-flatpak-portal.service, interceptFlatpakPortal ignored: no services.flatpak.enable)";
        }
      )
      "eval-spawn-modes: interceptFlatpakPortal without Flatpak: spawn.available/status ${builtins.toJSON (spawnOf noFpIntercept)}";
    # "explicit" includes mkDefault
    assert lib.assertMsg (lib.any (a: lib.hasInfix "spawn.enable = true is set explicitly" a.message) (
      failed fpMkDefault
    )) "eval-spawn-modes: spawn.enable = mkDefault true next to services.flatpak.enable evaluates";
    # realFlatpak where it is not used: ignored with a warning
    assert lib.assertMsg (
      failed fpRealFlatpak == [ ]
      && !(ownUnit fpRealFlatpak)
      && flatpakFLATPAK fpRealFlatpak == null
      && lib.length (spawnWarnings fpRealFlatpak) == 1
      && hasWarning "realFlatpak is ignored" fpRealFlatpak
    ) "eval-spawn-modes: Flatpak + realFlatpak without interception does not give way with a warning";
    assert lib.assertMsg (
      failed noFpRealFlatpak == [ ]
      && ownUnit noFpRealFlatpak
      &&
        (svcs noFpRealFlatpak).flatnix-flatpak-portal.environment.FLATPAK == (svcs enabled)
        .flatnix-flatpak-portal.environment.FLATPAK
      && hasWarning "realFlatpak is ignored" noFpRealFlatpak
    ) "eval-spawn-modes: realFlatpak without Flatpak is not ignored with a warning";
    assert lib.assertMsg (
      !(hasWarning "is ignored" enabled)
      && !(hasWarning "is ignored" fpIntercept)
      && !(hasWarning "is ignored" fpDefault)
    ) "eval-spawn-modes: an 'is ignored' warning without the setting";
    evalCheck "eval-spawn-modes" fpIntercept.config.systemd.user.services.flatpak-portal.environment.FLATPAK;

  # The report with Spawn given way to a system Flatpak (docs/spawn.md
  # 2.4): one top-level line, and a CHECK on each app whose profile asks
  # for Spawn (swayimg: apps.swayimg.spawn = "sandbox"), none on the others.
  # With Spawn on (security-tradeoffs.md 3.3, docs/spawn.md 5.1): the
  # default access on the top line, the `all` NOTE only on the app that
  # sets it (swayimg), and the allowUserNamespaces CHECK on it as well.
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
      on =
        (mkSystem {
          security.flatnix = {
            enable = true;
            spawn.defaultAccess = "sandbox";
            apps.swayimg = {
              spawn = "all";
              allowUserNamespaces = true;
            };
          };
        }).config.system.build.flatnixReport;
    in
    pkgs.runCommand "flatnix-spawn-report-test" { } ''
      cat ${r}/report.txt
      awk -f ${../lib/tests/report-entries.awk} ${r}/report.txt > entries.txt
      # the summary, the apps likely not to start, then the Spawn line
      head -n 1 entries.txt | grep -q '^Summary: '
      sed -n 3p entries.txt | grep -qx 'Spawn (apps starting sandboxed helper processes): off (Flatpak enabled, see warning)'
      [ "$(grep -c 'CHECK: Spawn access' entries.txt)" = 1 ]
      grep 'CHECK: Spawn access sandbox but Spawn is off (Flatpak enabled, see warning)' entries.txt | grep -q swayimg
      grep -q '"available": false' ${r}/report.json
      (! grep -q 'CHECK: Spawn with allowUserNamespaces' entries.txt)

      cat ${on}/report.txt
      awk -f ${../lib/tests/report-entries.awk} ${on}/report.txt > on.txt
      sed -n 3p on.txt | grep -qx 'Spawn (apps starting sandboxed helper processes): on (flatnix-flatpak-portal.service), default access sandbox (every app without apps.<name>.spawn)'
      # relaunching through Spawn is the same under Flatpak: a NOTE
      [ "$(grep -c 'NOTE: Spawn access all (apps.swayimg.spawn)' on.txt)" = 1 ]
      grep 'NOTE: Spawn access all (apps.swayimg.spawn)' on.txt | grep -q swayimg
      [ "$(grep -c 'CHECK: Spawn with allowUserNamespaces' on.txt)" = 1 ]
      grep 'CHECK: Spawn with allowUserNamespaces' on.txt | grep -q swayimg
      (! grep -q 'but Spawn is' on.txt)
      grep -q '"defaultAccess": "sandbox"' ${on}/report.json
      touch $out
    '';

  # A stock system (documentation on, no extra packages) with flatnix
  # enabled: the report keeps its layout (summary, header, sections), the
  # only header line it drops is the database age, which depends on the
  # nixpkgs date, and it has no CHECK at all: NixOS's own `nixos-help`
  # (a script that opens the manual through the URL opener) gets a NOTE,
  # not the unknown app's CHECK (docs/troubleshooting.md, "What the report
  # looks like").
  report-stock-system =
    let
      sys = nixpkgs.lib.nixosSystem {
        modules = [
          sharedPkgs
          self.nixosModules.default
          {
            boot.loader.grub.enable = false;
            fileSystems."/" = {
              device = "none";
              fsType = "tmpfs";
            };
            system.stateVersion = "26.05";
            security.flatnix.enable = true;
          }
        ];
      };
      r = sys.config.system.build.flatnixReport;
    in
    pkgs.runCommand "flatnix-report-stock-system-test" { } ''
      cat ${r}/report.txt
      awk -f ${../lib/tests/report-entries.awk} ${r}/report.txt > entries.txt
      head -n 1 entries.txt | grep -Eqx 'Summary: sandboxed [0-9]+, not sandboxed [0-9]+, skipped [0-9]+ \(no GUI entry\)'
      sed -n 2p entries.txt | grep -qx 'Likely not to start: none'
      # Header: everything before the legend, minus the database line and
      # its own age CHECK, has no CHECK or NOTE.
      sed -n '1,/^Legend:/p' entries.txt \
        | grep -v '^Flathub database' | grep -v '^ *(CHECK: older than' > header.txt
      if grep -E 'CHECK|NOTE' header.txt; then
        echo "a stock system's report header has CHECK or NOTE lines" >&2
        exit 1
      fi
      # no CHECK in the packages and sections below the legend: a clean
      # system needs no decision
      if sed -n '/^=== /,$p' entries.txt | grep 'CHECK'; then
        echo "a stock system's report has CHECK lines" >&2
        exit 1
      fi
      # the app ID depends on the nixpkgs (nixos-help, nixos-manual_desktop)
      grep -Eq 'org\.flatnix\.nixos-[a-z_-]+ .*NOTE: unknown app on the strict profile, but it only hands links and files to your other apps' entries.txt
      touch $out
    '';

  # The report with the `flatpak` shim off (docs/security-tradeoffs.md
  # 3.1): the DynamicLauncher CHECK of an app that opts in says that its
  # launchers do not start, report.json records the shim's state; with the
  # shim on the line is the plain one. One line each: vm-background counts
  # the lines that name the portal.
  flatpak-shim-report =
    let
      report =
        shim:
        (mkSystem {
          security.flatnix = {
            enable = true;
            flatpakShim.enable = shim;
            apps.swayimg.dynamicLauncher = true;
          };
        }).config.system.build.flatnixReport;
      off = report false;
      on = report true;
    in
    pkgs.runCommand "flatnix-flatpak-shim-report-test" { nativeBuildInputs = [ pkgs.python3 ]; } ''
      cat ${off}/report.txt
      awk -f ${../lib/tests/report-entries.awk} ${off}/report.txt > off.txt
      [ "$(grep -c 'DynamicLauncher' off.txt)" = 1 ]
      grep 'CHECK: DynamicLauncher portal reachable (apps.swayimg.dynamicLauncher)' off.txt \
        | grep 'The flatpak shim is off: the launchers it installs do not start' | grep -q swayimg
      cat ${on}/report.txt
      awk -f ${../lib/tests/report-entries.awk} ${on}/report.txt > on.txt
      [ "$(grep -c 'DynamicLauncher' on.txt)" = 1 ]
      # every Flatpak app reaches the portal: a NOTE while the shim is on
      grep 'NOTE: DynamicLauncher portal reachable (apps.swayimg.dynamicLauncher)' on.txt \
        | grep -q swayimg
      (! grep -q 'flatpak shim is off' on.txt)
      python3 -I - ${off}/report.json ${on}/report.json <<'PY'
      import json, sys
      off, on = (json.load(open(p)) for p in sys.argv[1:])
      assert off["flatpakShim"] == {"active": False}, off["flatpakShim"]
      assert on["flatpakShim"] == {"active": True}, on["flatpakShim"]
      PY
      touch $out
    '';

  # A writable home grant from apps.<name>.permissions is a report CHECK
  # (docs/configuration.md, "Sharing data with unsandboxed programs"),
  # absolute /home/... spellings and rw extraBinds included; a read-only one,
  # one outside the home directory and Flathub's own grants are not. A
  # runtime-directory grant (host sockets) is a CHECK of its own, read-only
  # too: connect() works through a read-only bind. host-root:ro carries the
  # runtime directory under /run/host/root (security-tradeoffs.md 6.2, 6.3):
  # it is listed as one, and its row gets the host CHECK in place of the
  # runtime-directory line. A compositor IPC socket gets its own CHECK.
  report-user-home-grants =
    let
      sys = mkSystem {
        security.flatnix = {
          enable = true;
          apps.swayimg = {
            permissions = [
              "--filesystem=~/.local/share/example:create"
              "--filesystem=xdg-pictures:ro"
              "--filesystem=/srv/example"
              "--filesystem=xdg-run/example:ro"
              "--filesystem=/home/alice/.local/bin"
              "--filesystem=/homework"
              "--filesystem=/home/alice/notes:ro"
              "--filesystem=host-root:ro"
              "--filesystem=xdg-run/hypr"
            ];
            extraBinds = [
              {
                src = "/home/alice/x";
                mode = "rw";
              }
              {
                src = "/home/alice/y";
                mode = "ro";
              }
            ];
          };
        };
      };
      r = sys.config.system.build.flatnixReport;
    in
    pkgs.runCommand "flatnix-report-user-home-grants-test" { nativeBuildInputs = [ pkgs.python3 ]; } ''
      cat ${r}/report.txt
      awk -f ${../lib/tests/report-entries.awk} ${r}/report.txt > entries.txt
      [ "$(grep -c 'NOTE: writable home grant' entries.txt)" = 1 ]
      grep 'NOTE: writable home grant added by security.flatnix.apps.swayimg.extraBinds (/home/alice/x); security.flatnix.apps.swayimg.permissions (~/.local/share/example:create /home/alice/.local/bin)' \
        entries.txt | grep -q org.flatnix.swayimg
      [ "$(grep -c 'NOTE: runtime-directory grant' entries.txt)" = 1 ]
      grep 'NOTE: runtime-directory grant added by security.flatnix.apps.swayimg.permissions (xdg-run/example:ro)' \
        entries.txt | grep -q org.flatnix.swayimg
      [ "$(grep -c 'NOTE: compositor IPC socket: runs programs outside any sandbox' entries.txt)" = 1 ]
      grep 'NOTE: compositor IPC socket: runs programs outside any sandbox. Added by security.flatnix.apps.swayimg.permissions (xdg-run/hypr)' \
        entries.txt | grep -q org.flatnix.swayimg
      [ "$(grep -c 'CHECK: not meaningfully sandboxed' entries.txt)" = 1 ]
      grep 'CHECK: not meaningfully sandboxed: host-root:ro reaches the raw session bus' \
        entries.txt | grep -q org.flatnix.swayimg
      python3 -I - ${r}/report.json <<'PY'
      import json, sys
      rep = json.load(open(sys.argv[1]))
      opt = "security.flatnix.apps.swayimg.permissions"
      u = rep["userHomeGrants"]
      assert [x["appId"] for x in u] == ["org.flatnix.swayimg"], u
      assert u[0]["grants"] == [
          {"grant": "~/.local/share/example:create", "option": opt},
          {"grant": "/home/alice/.local/bin", "option": opt},
          {"grant": "/home/alice/x", "option": "security.flatnix.apps.swayimg.extraBinds"},
      ], u
      d = rep["runtimeDirGrants"]
      assert [x["appId"] for x in d] == ["org.flatnix.swayimg"], d
      assert d[0]["grants"] == [
          {"grant": "xdg-run/example:ro", "option": opt},
          {"grant": "host-root:ro", "option": opt},
          {"grant": "xdg-run/hypr", "option": opt},
      ], d
      g = [g for p in rep["packages"] for g in p.get("groups") or []]
      assert [x.get("hostGrants") for x in g if x.get("appId") == "org.flatnix.swayimg"] == [
          ["host-root:ro"]
      ], g
      PY
      touch $out
    '';

  # runtimeOverrides on (security-tradeoffs.md 4.7): the report starts with
  # a NOTE and lists the apps whose writable grants reach the user override
  # directory; off, neither (report-user-home-grants has it off).
  report-runtime-overrides =
    let
      sys = mkSystem {
        security.flatnix = {
          enable = true;
          runtimeOverrides = true;
          apps.swayimg.permissions = [ "--filesystem=xdg-data" ];
        };
      };
      r = sys.config.system.build.flatnixReport;
      off = (mkSystem { security.flatnix.enable = true; }).config.system.build.flatnixReport;
    in
    pkgs.runCommand "flatnix-report-runtime-overrides-test" { } ''
      cat ${r}/report.txt
      [ "$(grep -c '^NOTE: runtimeOverrides is on:' ${r}/report.txt)" = 1 ]
      awk -f ${../lib/tests/report-entries.awk} ${r}/report.txt > entries.txt
      grep -A1 '^NOTE: these apps can write ~/.local/share/flatnix/overrides' entries.txt \
        | grep 'org.flatnix.swayimg' | grep -q 'xdg-data$'
      grep -q '"runtimeOverrides": true' ${r}/report.json
      (! grep -q 'runtimeOverrides is on' ${off}/report.txt)
      grep -q '"runtimeOverrides": false' ${off}/report.json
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

  # The host-side tools a profile runs (`tools.nixStore` for the host
  # closure fallback, `tools.gpgconf` for the gpg-agent socket) are paths
  # that exist where the configuration is used: /run/current-system/sw on
  # NixOS (kept as before), store paths in standalone Home Manager, whose
  # host has no /run/current-system (lib/wrapPackage.nix defaultTools).
  eval-host-tools =
    let
      toolsOf =
        pkgsList:
        (lib.findFirst (x: lib.getName x == "gnome-calculator") null pkgsList)
        .flatnixSpec.profileDefaults.tools;
      hm = toolsOf hmPkgs;
      hmGpg =
        toolsOf
          (hmStub.extendModules {
            modules = [
              {
                options.programs.gpg = {
                  enable = lib.mkOption { default = false; };
                  package = lib.mkOption { default = pkgs.gnupg; };
                };
                config.programs.gpg.enable = true;
              }
            ];
          }).config.home.packages;
      nixos =
        toolsOf
          (mkSystem {
            security.flatnix.enable = true;
            environment.systemPackages = [ pkgs.gnome-calculator ];
          }).config.environment.systemPackages;
      inStore = v: lib.hasPrefix "${builtins.storeDir}/" v;
    in
    assert lib.assertMsg (
      inStore hm.nixStore && lib.hasSuffix "/bin/nix-store" hm.nixStore
    ) "eval-host-tools: standalone Home Manager nixStore: ${hm.nixStore}";
    assert lib.assertMsg (
      inStore hm.gpgconf && lib.hasSuffix "/bin/gpgconf" hm.gpgconf
    ) "eval-host-tools: standalone Home Manager gpgconf: ${hm.gpgconf}";
    assert lib.assertMsg (
      hmGpg.gpgconf == "${pkgs.gnupg}/bin/gpgconf"
    ) "eval-host-tools: programs.gpg.package is not used: ${hmGpg.gpgconf}";
    assert lib.assertMsg (
      nixos.nixStore == "/run/current-system/sw/bin/nix-store"
      && nixos.gpgconf == "/run/current-system/sw/bin/gpgconf"
    ) "eval-host-tools: NixOS tools changed: ${builtins.toJSON nixos}";
    evalCheck "eval-host-tools" (hm.nixStore + " " + hm.gpgconf);

  # Pure evaluation must not depend on the host or the clock: no module or
  # library file reads the time, the environment or the evaluating system
  # (a pure and an impure evaluation of a configuration give the same
  # result).
  eval-no-impure-builtins =
    let
      files =
        lib.filter (f: lib.hasSuffix ".nix" (toString f) && !(lib.hasInfix "/lib/tests/" (toString f)))
          (
            lib.filesystem.listFilesRecursive (root + "/lib")
            ++ lib.filesystem.listFilesRecursive (root + "/modules")
          );
      banned = [
        "currentTime"
        "getEnv"
        "currentSystem"
      ];
      hits = lib.concatMap (
        f:
        let
          text = builtins.readFile f;
        in
        map (b: "${lib.removePrefix (toString root + "/") (toString f)}: ${b}") (
          # builtins.split searches; lib.hasInfix (a `.*x.*` match)
          # overflows the regex engine's stack on a large file
          lib.filter (b: builtins.length (builtins.split b text) > 1) banned
        )
      ) files;
    in
    assert lib.assertMsg (hits == [ ]) "eval-no-impure-builtins: ${lib.concatStringsSep ", " hits}";
    evalCheck "eval-no-impure-builtins" (toString (builtins.length files));

  # docs/updates.md 1, 2 (evaluation only): the database age warning and
  # the permissionChanges.baseline check, and the date arithmetic behind
  # the age.
  eval-updates =
    let
      glue = import (root + "/modules/wrap.nix") {
        inherit lib pkgs;
        cfg = enabled.config.security.flatnix;
        hostClosures = { };
      };
      inherit (glue) daysOf dateOf;
      withDb =
        generated: extra:
        mkSystem {
          imports = [ extra ];
          security.flatnix = {
            enable = true;
            database = p.flathub-db // {
              meta' = p.flathub-db.meta' // {
                inherit generated;
              };
            };
          };
        };
      ageWarnings = sys: lib.filter (lib.hasInfix "databaseMaxAgeDays") sys.config.warnings;
      old = withDb "2001-01-01T00:00:00Z" { };
      oldOff = withDb "2001-01-01T00:00:00Z" { security.flatnix.databaseMaxAgeDays = null; };
      # A checked-in baseline (a store path from builtins.toFile is not
      # readable under `nix flake check --no-build`) against database
      # entries the test adds, so a database refresh does not change it.
      baseline = ./fixtures/permissions-baseline.json;
      baselineDb = p.flathub-db // {
        permissions = p.flathub-db.permissions // {
          "org.example.Unchanged" = {
            context.shared = [ "network" ];
            sessionBus = { };
            systemBus = { };
          };
          # recorded without the network: the DB now grants it
          "org.example.Widened" = {
            context.shared = [
              "ipc"
              "network"
            ];
            sessionBus = { };
            systemBus = { };
          };
        };
      };
      withBaseline =
        check:
        mkSystem {
          security.flatnix = {
            enable = true;
            database = baselineDb;
            permissionChanges = {
              inherit baseline;
              baselineCheck = check;
            };
          };
        };
      warned = withBaseline "warn";
      failed = withBaseline "error";
      baselineWarnings = sys: lib.filter (lib.hasInfix "permissionChanges.baseline") sys.config.warnings;
      failedAssertions = lib.filter (a: !a.assertion) failed.config.assertions;
      text = lib.concatStringsSep "\n" (baselineWarnings warned);
    in
    assert lib.assertMsg (daysOf "1970-01-01" == 0) "eval-updates: daysOf epoch";
    assert lib.assertMsg (daysOf "2000-03-01T00:00:00Z" == 11017) "eval-updates: daysOf 2000-03-01";
    assert lib.assertMsg (daysOf "20261209" == daysOf "2026-12-09") "eval-updates: compact dates";
    assert lib.assertMsg (daysOf "nope" == null) "eval-updates: daysOf garbage";
    assert lib.assertMsg (lib.all (d: dateOf (daysOf d) == d) [
      "1999-12-31"
      "2000-02-29"
      "2024-03-01"
      "2026-12-14"
    ]) "eval-updates: dateOf . daysOf is not the identity";
    assert lib.assertMsg (
      lib.length (ageWarnings old) == 1
    ) "eval-updates: no age warning for a 2001 database: ${toString old.config.warnings}";
    assert lib.assertMsg (ageWarnings oldOff == [ ]) "eval-updates: databaseMaxAgeDays = null warns";
    # the vendored database is never older than the nixpkgs it is tested with
    assert lib.assertMsg (ageWarnings enabled == [ ]) "eval-updates: the current database warns";
    assert lib.assertMsg (
      lib.length (baselineWarnings warned) == 1
    ) "eval-updates: baseline warnings: ${toString warned.config.warnings}";
    assert lib.assertMsg (lib.hasInfix "org.example.Widened: +shared=network" text)
      "eval-updates: ${text}";
    assert lib.assertMsg (lib.hasInfix "org.example.Gone: no longer in the Flathub database" text)
      "eval-updates: ${text}";
    assert lib.assertMsg (
      !(lib.hasInfix "org.example.Unchanged" text)
    ) "eval-updates: an unchanged app is listed: ${text}";
    assert lib.assertMsg (!(lib.hasInfix "swayimg" text)) "eval-updates: strict app checked";
    assert lib.assertMsg (
      lib.length failedAssertions == 1 && baselineWarnings failed == [ ]
    ) "eval-updates: baselineCheck = error does not fail exactly one assertion";
    assert lib.assertMsg (
      enabled.config.system.activationScripts ? flatnixPermissions
    ) "eval-updates: no activation script";
    assert lib.assertMsg (
      enabled.config.environment.etc ? "flatnix/permissions.json"
    ) "eval-updates: no /etc/flatnix/permissions.json";
    evalCheck "eval-updates" enabled.config.system.build.flatnixPermissions.drvPath;

  # docs/updates.md 2 (builds the wrappers of `consumer`): the manifest of
  # a system and what flatnix-permissions-diff says when an update widens
  # one app's sandbox and narrows another's.
  permission-changes =
    let
      wider = mkSystem {
        security.flatnix = {
          enable = true;
          apps.swayimg.permissions = [ "--share=network" ];
          apps.gnome-calculator.permissions = [ "--unshare=network" ];
        };
      };
      # swayimg still installed, but excluded: its sandbox is gone
      bare = mkSystem {
        security.flatnix = {
          enable = true;
          exclude = [ "swayimg" ];
        };
      };
      m1 = enabled.config.system.build.flatnixPermissions;
      m2 = wider.config.system.build.flatnixPermissions;
      m3 = bare.config.system.build.flatnixPermissions;
      tool = "${enabled.config.security.flatnix.package}/bin/flatnix-permissions-diff";
    in
    pkgs.runCommand "flatnix-permission-changes-test" { nativeBuildInputs = [ pkgs.jq ]; } ''
      jq -e '.kind == "flatnix-permissions" and .schemaVersion == 1' ${m1}
      jq -e '.apps["org.gnome.Calculator"].source == "flathub"' ${m1}
      jq -e '.apps["org.gnome.Calculator"].flathub.context.shared | index("network")' ${m1}
      jq -e '[.apps[] | select(.package | startswith("swayimg"))][0].source == "strict"' ${m1}
      # no store path is left in the manifest
      (! grep -E '/nix/store/[0-9a-z]{32}-' ${m1})
      ${tool} ${m1} ${m2} | tee diff.txt
      grep -E '^  org\.flatnix\..*swayimg.*: WIDENED$' diff.txt
      grep -A3 'swayimg' diff.txt | grep -F '+ shared=network'
      grep -E '^  org\.gnome\.Calculator .*: narrowed$' diff.txt
      grep -F '1 widened, 1 narrowed, 0 other changes, 0 new, 0 removed' diff.txt
      (! ${tool} --exit-code ${m1} ${m2} >/dev/null)
      ${tool} --exit-code ${m2} ${m2}
      ${tool} --json ${m1} ${m2} | jq -e 'map(.status) | sort == ["narrowed", "widened"]'
      # a sandbox that disappears while the package stays installed: the
      # widest change, not a removal
      jq -e '.unsandboxed | index("swayimg")' ${m3}
      (! jq -e '.unsandboxed | index("swayimg")' ${m1})
      ${tool} ${m1} ${m3} | tee bare.txt
      grep -E '^  org\.flatnix\..*swayimg.*: SANDBOX REMOVED$' bare.txt
      (! ${tool} --exit-code ${m1} ${m3} >/dev/null)
      ${tool} --json ${m1} ${m3} | jq -e 'map(.status) == ["unsandboxed"]'
      touch $out
    '';

  # The `flatpak` shim (docs/architecture.md 6.15): on by default
  # without a system Flatpak (no warning); with
  # services.flatpak.enable off unless chosen, with one warning that names
  # what it costs and both settings; `true` puts it in front of the
  # system's flatpak (meta.priority) with that flatpak as its real one;
  # `false` is silent. Standalone Home Manager: installed, yielding to a
  # host flatpak with an activation warning (`null`), dispatching (`true`)
  # or not at all (`false`); inside NixOS it is the NixOS module's.
  eval-flatpak-shim =
    let
      flatpakSys =
        shim:
        mkSystem {
          security.flatnix = {
            enable = true;
            spawn.enable = false;
          }
          // lib.optionalAttrs (shim != null) { flatpakShim.enable = shim; };
          services.flatpak.enable = true;
        };
      shimOf = ps: lib.findFirst (x: lib.getName x == "flatnix-flatpak-shim") null ps;
      configOf = s: builtins.fromJSON (builtins.unsafeDiscardStringContext s.config);
      shimWarnings =
        sys: lib.filter (lib.hasInfix "`flatpak` shim for flatnix apps is OFF") sys.config.warnings;
      on = shimOf enabled.config.environment.systemPackages;
      fpNull = flatpakSys null;
      fpTrue = flatpakSys true;
      fpFalse = flatpakSys false;
      fpShim = shimOf fpTrue.config.environment.systemPackages;
      hmShim = hm: shimOf hm.config.home.packages;
      hmTrue = hmStub.extendModules { modules = [ { security.flatnix.flatpakShim.enable = true; } ]; };
      hmFalse = hmStub.extendModules { modules = [ { security.flatnix.flatpakShim.enable = false; } ]; };
      hmCheck = (hmActivation hmStub).flatnixFlatpakShim.data or "";
      # docs/security-tradeoffs.md 3.1, 3.5: apps that opt into
      # DynamicLauncher while the shim does not serve flatnix apps are
      # named in a warning (their launchers do not start, or start a
      # same-ID Flatpak); a disabled entry is not.
      dlModule = {
        security.flatnix.apps = {
          gnome-calculator.dynamicLauncher = true;
          "org.example.Web".dynamicLauncher = true;
          swayimg = {
            enable = false;
            dynamicLauncher = true;
          };
        };
      };
      withDl = sys: sys.extendModules { modules = [ dlModule ]; };
      dlNames = [
        "apps.gnome-calculator"
        "apps.\"org.example.Web\""
      ];
      namesDl = w: lib.all (n: lib.hasInfix n w) dlNames && !(lib.hasInfix "apps.swayimg" w);
      dlWarnings =
        sys:
        lib.filter (lib.hasInfix "DynamicLauncher launchers of flatnix apps cannot start") sys.config.warnings;
      mentionsDl = sys: lib.filter (lib.hasInfix "apps.gnome-calculator") sys.config.warnings;
      fpNullDl = withDl fpNull;
      fpTrueDl = withDl fpTrue;
      fpFalseDl = withDl fpFalse;
      noFpNullDl = withDl enabled;
      noFpFalseDl = withDl (
        enabled.extendModules { modules = [ { security.flatnix.flatpakShim.enable = false; } ]; }
      );
      hmNullDl = withDl hmStub;
      hmTrueDl = withDl hmTrue;
      hmFalseDl = withDl hmFalse;
      hmNullDlCheck = (hmActivation hmNullDl).flatnixFlatpakShim.data or "";
      # Home Manager inside NixOS: the NixOS shim serves its apps, if on
      hmInsideWith =
        os: hmModules:
        lib.evalModules {
          specialArgs = {
            inherit pkgs;
            osConfig = os.config;
          };
          modules = [
            self.homeManagerModules.default
            hmStubOptions
            {
              security.flatnix.enable = true;
              home.packages = [ pkgs.gnome-calculator ];
            }
          ]
          ++ hmModules;
        };
      hmInside = os: hmInsideWith os [ dlModule ];
      # the opt-ins set only in the NixOS configuration, whose apps Home
      # Manager inherits: named by Home Manager when NixOS has flatnix off
      # (no NixOS warning then), by NixOS alone when it has it on
      osOffDl = withDl (mkSystem { });
      hmInsideOsOffDl = hmInsideWith osOffDl [ ];
      hmInsideOsShimOffDl = hmInsideWith fpFalseDl [ ];
      # an account whose name is not its attribute name
      renamed =
        (enabled.extendModules {
          modules = [
            (
              { pkgs, ... }:
              {
                users.users.attrname = {
                  isNormalUser = true;
                  name = "account";
                  packages = [ pkgs.hello ];
                };
              }
            )
          ];
        }).config.environment.etc."flatnix/apps.json".source.flatnix.users;
    in
    # NixOS without Flatpak: on, first in PATH, never wrapped, with its index
    assert lib.assertMsg (
      on != null
      && on.meta.priority < 5
      && on.flatnixSkip
      && enabled.config.security.flatnix.flatpakShim.active
    ) "eval-flatpak-shim: no shim with priority in a system without Flatpak";
    assert lib.assertMsg (
      enabled.config.environment.etc ? "flatnix/apps.json"
      &&
        configOf on == {
          schemaVersion = 1;
          flatnixRun = "${enabled.config.security.flatnix.package}/bin/flatnix-run";
          realFlatpak = null;
          indexes = [ "/etc/flatnix/apps.json" ];
          deferred = [ "/etc/flatnix/deferred-apps.json" ];
          inherit (configOf on) nixInstantiate; # checked in app-index
          inherit (builtins) storeDir;
          hostFlatpak = "dispatch";
        }
    ) "eval-flatpak-shim: wrong configuration without Flatpak: ${on.config}";
    # the index's user sections are keyed by the account name (getpwuid)
    assert lib.assertMsg (renamed ? account && !(renamed ? attrname))
      "eval-flatpak-shim: index user sections keyed by attribute name: ${toString (lib.attrNames renamed)}";
    # services.flatpak.enable, no choice: off with one warning (the app
    # index /etc/flatnix/apps.json stays, for flatnix-migrate)
    assert lib.assertMsg (
      shimOf fpNull.config.environment.systemPackages == null
      && !fpNull.config.security.flatnix.flatpakShim.active
    ) "eval-flatpak-shim: the shim is on next to Flatpak without a choice";
    assert lib.assertMsg (
      builtins.length (shimWarnings fpNull) == 1
      && lib.all (t: lib.hasInfix t (builtins.head (shimWarnings fpNull))) [
        "services.flatpak.enable is on"
        "Background portal"
        "DynamicLauncher portal"
        "security.flatnix.flatpakShim.enable = true;"
        "security.flatnix.flatpakShim.enable = false;"
        "without the shim's checks"
      ]
    ) "eval-flatpak-shim: no (or a wrong) warning next to Flatpak: ${toString fpNull.config.warnings}";
    # ahead of every profile in PATH (a flatpak in a user's profile must
    # not come first), only when on
    assert lib.assertMsg
      (
        builtins.head enabled.config.environment.profiles == "${on}"
        && builtins.head fpTrue.config.environment.profiles == "${fpShim}"
        &&
          lib.hasPrefix "PATH=\"/run/wrappers/bin:${on}/bin:"
            enabled.config.environment.etc."environment.d/50-systemd-path.conf".text
        && !(lib.any (lib.hasInfix "flatnix-flatpak-shim") fpNull.config.environment.profiles)
      )
      "eval-flatpak-shim: the shim's profile is not first: ${toString enabled.config.environment.profiles}";
    # opt-in: in front of the system's flatpak, which gets every other call
    assert lib.assertMsg (
      fpShim != null
      &&
        fpShim.meta.priority
        < (lib.findFirst (x: lib.getName x == "flatpak") null fpTrue.config.environment.systemPackages)
        .meta.priority or 5
      && (configOf fpShim).realFlatpak == "${fpTrue.config.services.flatpak.package}/bin/flatpak"
      && shimWarnings fpTrue == [ ]
      && fpTrue.config.security.flatnix.flatpakShim.active
    ) "eval-flatpak-shim: flatpakShim.enable = true next to Flatpak is not wired";
    assert lib.assertMsg (
      shimOf fpFalse.config.environment.systemPackages == null && shimWarnings fpFalse == [ ]
    ) "eval-flatpak-shim: flatpakShim.enable = false";
    # standalone Home Manager
    assert lib.assertMsg (
      hmShim hmStub != null
      && (configOf (hmShim hmStub)).hostFlatpak == "yield"
      && (configOf (hmShim hmStub)).realFlatpak == null
      && lib.hasPrefix builtins.storeDir (builtins.head (configOf (hmShim hmStub)).indexes)
      && lib.all (t: lib.hasInfix t hmCheck) [
        "share/flatnix-shim/config.json"
        "warnEcho"
        "a host flatpak is installed"
        "security.flatnix.flatpakShim.enable = true;"
        "systemd user manager's PATH"
      ]
    ) "eval-flatpak-shim: standalone Home Manager default";
    assert lib.assertMsg (
      (configOf (hmShim hmTrue)).hostFlatpak == "dispatch"
      && lib.hasInfix "systemd user manager's PATH" (hmActivation hmTrue).flatnixFlatpakShim.data
      && !(lib.hasInfix "a host flatpak is installed" (hmActivation hmTrue).flatnixFlatpakShim.data)
    ) "eval-flatpak-shim: standalone Home Manager with flatpakShim.enable = true";
    assert lib.assertMsg (
      hmShim hmFalse == null && !hmFalse.config.security.flatnix.flatpakShim.active
    ) "eval-flatpak-shim: standalone Home Manager with flatpakShim.enable = false";
    # DynamicLauncher opt-ins next to Flatpak without a choice: the one
    # shim-off warning names them (no second warning)
    assert lib.assertMsg
      (
        builtins.length (shimWarnings fpNullDl) == 1
        && namesDl (builtins.head (shimWarnings fpNullDl))
        && lib.hasInfix "same ID with that app's permissions" (builtins.head (shimWarnings fpNullDl))
        && dlWarnings fpNullDl == [ ]
        && builtins.length (mentionsDl fpNullDl) == 1
      )
      "eval-flatpak-shim: DynamicLauncher apps not named in the shim-off warning: ${toString fpNullDl.config.warnings}";
    # ... and without them the warning does not name any
    assert lib.assertMsg (
      !(lib.hasInfix "dynamicLauncher = true" (builtins.head (shimWarnings fpNull)))
    ) "eval-flatpak-shim: the shim-off warning names DynamicLauncher apps without any";
    # an explicit `false` (with Flatpak or without): one warning of its own
    assert lib.assertMsg
      (lib.all
        (
          sys:
          shimWarnings sys == [ ]
          && builtins.length (dlWarnings sys) == 1
          && builtins.length (mentionsDl sys) == 1
          && lib.all (t: lib.hasInfix t (builtins.head (dlWarnings sys))) [
            "security.flatnix.flatpakShim.enable = false"
            "security.flatnix.flatpakShim.enable = true;"
            "same ID with that app's permissions"
            "or remove dynamicLauncher"
          ]
          && namesDl (builtins.head (dlWarnings sys))
        )
        [
          fpFalseDl
          noFpFalseDl
        ]
      )
      "eval-flatpak-shim: no DynamicLauncher warning with flatpakShim.enable = false: ${toString fpFalseDl.config.warnings} / ${toString noFpFalseDl.config.warnings}";
    # the shim serves the launchers: no warning names the apps, and the
    # opt-in still reaches the profiles
    assert lib.assertMsg
      (
        lib.all (sys: mentionsDl sys == [ ] && dlWarnings sys == [ ]) [
          fpTrueDl
          noFpNullDl
        ]
        && fpTrueDl.config.security.flatnix.flatpakShim.active
        && noFpNullDl.config.security.flatnix.flatpakShim.active
      )
      "eval-flatpak-shim: DynamicLauncher warning while the shim is on: ${toString fpTrueDl.config.warnings}";
    # standalone Home Manager: `false` warns at evaluation; `null` (yield)
    # only at activation, when a host flatpak is found; `true` not at all
    assert lib.assertMsg
      (
        builtins.length (dlWarnings hmFalseDl) == 1
        && namesDl (builtins.head (dlWarnings hmFalseDl))
        && dlWarnings hmNullDl == [ ]
        && mentionsDl hmNullDl == [ ]
        && namesDl hmNullDlCheck
        && lib.hasInfix "a host flatpak is installed" hmNullDlCheck
        && !(lib.hasInfix "apps.gnome-calculator" hmCheck)
        && mentionsDl hmTrueDl == [ ]
        && !(lib.hasInfix "apps.gnome-calculator" ((hmActivation hmTrueDl).flatnixFlatpakShim.data or ""))
      )
      "eval-flatpak-shim: standalone Home Manager DynamicLauncher warnings: ${toString hmFalseDl.config.warnings}";
    # Home Manager inside NixOS: warns only while the NixOS shim is inactive
    assert lib.assertMsg
      (
        builtins.length (dlWarnings (hmInside fpNull)) == 1
        && lib.hasInfix "the NixOS configuration does not install it" (
          builtins.head (dlWarnings (hmInside fpNull))
        )
        && namesDl (builtins.head (dlWarnings (hmInside fpNull)))
        && dlWarnings (hmInside enabled) == [ ]
        && dlWarnings (hmInside fpTrue) == [ ]
      )
      "eval-flatpak-shim: Home Manager inside NixOS DynamicLauncher warnings: ${toString (hmInside fpNull).config.warnings}";
    # ... including opt-ins it inherits from the NixOS configuration: named
    # once, by Home Manager when NixOS has flatnix off, by NixOS otherwise
    assert lib.assertMsg
      (
        mentionsDl osOffDl == [ ]
        && builtins.length (dlWarnings hmInsideOsOffDl) == 1
        && namesDl (builtins.head (dlWarnings hmInsideOsOffDl))
        && dlWarnings hmInsideOsShimOffDl == [ ]
        && mentionsDl hmInsideOsShimOffDl == [ ]
      )
      "eval-flatpak-shim: Home Manager inside NixOS does not name the NixOS DynamicLauncher opt-ins: ${toString hmInsideOsOffDl.config.warnings} / ${toString hmInsideOsShimOffDl.config.warnings}";
    # the report gets the shim's state (report-only: the wrappers do not
    # change), as `flatpakShim.active` says it
    assert lib.assertMsg (
      let
        sysShim = sys: sys.config.system.build.flatnixReport.flatnix.flatpakShim or null;
        hmShimR = hm: hm.config.home.flatnixReport.flatnix.flatpakShim or null;
      in
      lib.all (sys: sysShim sys == { active = false; }) [
        fpFalseDl
        fpNullDl
        noFpFalseDl
      ]
      && lib.all (sys: sysShim sys == { active = true; }) [
        fpTrueDl
        noFpNullDl
      ]
      && lib.all (hm: hmShimR hm == { active = false; }) [
        (hmInside fpNull)
        hmFalseDl
      ]
      && lib.all (hm: hmShimR hm == { active = true; }) [
        (hmInside enabled)
        hmNullDl
      ]
    ) "eval-flatpak-shim: the report does not get flatpakShim.active";
    evalCheck "eval-flatpak-shim" (
      on.drvPath
      + " "
      + fpShim.drvPath
      + " "
      + (hmShim hmStub).drvPath
      + " "
      + fpTrue.config.system.build.toplevel.drvPath
    );

  # The shim's app index, built: store profiles are indexed by app id (a
  # system and a per-user section), an app id that only launcher entries
  # with different sandboxes hold is null (refused), and profiles of
  # command-line sandboxes, with a wrong appId, an invalid name or outside
  # the store are not indexed. Two packages whose own profiles claim one
  # app id fail the index build (one package per app ID). The shim runs
  # against it: the null id is refused, an unknown id reaches the real
  # flatpak (none here: 127), nothing runs flatnix-run.
  flatpak-shim-index =
    let
      wiring = import ../modules/flatpak-shim.nix {
        inherit lib pkgs;
        cfg.package = p.flatnix-run;
      };
      example = lib.importJSON ../docs/examples/org.gnome.TextEditor.profile.json;
      mkApp =
        name: profiles:
        pkgs.runCommand name { } (
          ''
            mkdir -p $out/share/flatnix
          ''
          + lib.concatStrings (
            lib.mapAttrsToList (file: v: ''
              cat > $out/share/flatnix/${file}.profile.json <<'EOF'
              ${builtins.toJSON v}
              EOF
            '') profiles
          )
        );
      a = mkApp "flatnix-index-a" {
        "org.example.A" = example // {
          appId = "org.example.A";
        };
        "org.example.Dup@one" = example // {
          appId = "org.example.Dup";
        };
        "org.example.Wrong" = example // {
          appId = "org.example.Other";
        };
        "not-an-id" = example // {
          appId = "not-an-id";
        };
        "org.flatnix.cli.x" = example // {
          appId = "org.flatnix.cli.x";
          cli = { };
        };
      };
      b = mkApp "flatnix-index-b" {
        "org.example.Dup@two" = example // {
          appId = "org.example.Dup";
          storeClosure = "${builtins.storeDir}/00000000000000000000000000000000-other";
        };
        "org.example.B" = example // {
          appId = "org.example.B";
        };
      };
      outside = pkgs.runCommand "flatnix-index-outside" { } ''
        mkdir -p $out/share/flatnix
        ln -s /tmp/planted.profile.json $out/share/flatnix/org.example.Planted.profile.json
      '';
      # the app index the modules install (modules/app-index.nix)
      index = (import ../modules/app-index.nix { inherit lib pkgs; }).index {
        apps = [
          a
          b
          outside
        ];
        users.alice = [ b ];
      };
      # two packages with their own profile of one app id
      own =
        n:
        mkApp n {
          "org.example.Own" = example // {
            appId = "org.example.Own";
          };
        };
      clash = pkgs.testers.testBuildFailure (
        (import ../modules/app-index.nix { inherit lib pkgs; }).index {
          apps = [
            (own "flatnix-index-own-1")
            (own "flatnix-index-own-2")
          ];
        }
      );
      shim = wiring.package {
        realFlatpak = null;
        indexes = [ "${index}" ];
        deferred = [ ];
        nixInstantiate = "";
      };
    in
    pkgs.runCommand "flatnix-flatpak-shim-index" { nativeBuildInputs = [ pkgs.jq ]; } ''
      set -euo pipefail
      grep -qF 'error: flatnix: the app ID org.example.Own belongs to more than one installed package' ${clash}/testBuildFailure.log
      cat ${index}
      jq -e '.apps == {
        "org.example.A": "${a}/share/flatnix/org.example.A.profile.json",
        "org.example.B": "${b}/share/flatnix/org.example.B.profile.json",
        "org.example.Dup": null
      }' ${index}
      jq -e '.users == { "alice": {
        "org.example.B": "${b}/share/flatnix/org.example.B.profile.json",
        "org.example.Dup": "${b}/share/flatnix/org.example.Dup@two.profile.json"
      } }' ${index}
      rc=0; PATH=/nonexistent ${shim}/bin/flatpak run org.example.Dup 2>err || rc=$?
      [ "$rc" = 125 ] && grep -q 'more than one' err || { cat err; echo "duplicate not refused ($rc)"; exit 1; }
      rc=0; PATH=/nonexistent ${shim}/bin/flatpak run org.example.Nope 2>err || rc=$?
      [ "$rc" = 127 ] && grep -q 'no real flatpak' err || { cat err; echo "unknown id ($rc)"; exit 1; }
      rc=0; PATH=/nonexistent ${shim}/bin/flatpak run --filesystem=host org.example.A 2>err || rc=$?
      [ "$rc" = 125 ] || { cat err; echo "--filesystem accepted ($rc)"; exit 1; }
      touch $out
    '';

  # The flake template (templates/default) evaluates: its flake has the one
  # system, and that system's configuration.nix (on this flake's package set,
  # ./shared-pkgs.nix: the template's flake.nix only adds the platform) gives
  # the toplevel and the VM without warnings, with the sample app wrapped.
  template-default =
    let
      t = (import (root + "/templates/default/flake.nix")).outputs {
        inherit nixpkgs;
        flatnix = self;
        self = t;
      };
      sys = nixpkgs.lib.nixosSystem {
        modules = [
          sharedPkgs
          self.nixosModules.default
          (root + "/templates/default/configuration.nix")
        ];
      };
    in
    assert lib.assertMsg (
      builtins.attrNames t.nixosConfigurations == [ "flatnix-demo" ]
    ) "template-default: the template's flake has no system flatnix-demo";
    assert lib.assertMsg (
      sys.config.warnings == [ ]
    ) "template-default: warnings: ${toString sys.config.warnings}";
    assert lib.assertMsg (isWrapped (
      byName sys "gnome-calculator"
    )) "template-default: the sample app is not wrapped";
    evalCheck "template-default" (
      sys.config.system.build.toplevel.drvPath + " " + sys.config.system.build.vm.drvPath
    );

  # A consumer system builds: the toplevel of the minimal system above,
  # including the wrappers of its GUI packages and /etc/flatnix/host.json.
  consumer = enabled.config.system.build.toplevel;
}
// lib.optionalAttrs pkgs.stdenv.hostPlatform.isx86_64 {
  # The 16 Flatpak filters keep their golden hashes (seccomp/tests/golden.nix; x86_64: the arch Flatpak's were compared on).
  seccomp-golden = pkgs.callPackage (root + "/seccomp/tests/golden.nix") {
    filters = p.seccomp-filters;
    golden = root + "/seccomp/tests/golden-x86_64.json";
  };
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
// lib.optionalAttrs (pkgs.stdenv.hostPlatform.isx86_64 || pkgs.stdenv.hostPlatform.isAarch64) {
  # The 16 Flatpak filters are byte-identical to what nixpkgs' `flatpak run`
  # hands to bwrap, with the same libseccomp (seccomp/tests/flatpak-parity.nix).
  seccomp-flatpak-parity = pkgs.callPackage (root + "/seccomp/tests/flatpak-parity.nix") {
    filters = p.seccomp-filters;
    generator = p.seccomp-gen;
  };
  # The Flatpak side of proxy-parity gives the proxy rules of nixpkgs'
  # `flatpak run` (tests/proxy-oracle.nix).
  proxy-flatpak-oracle = pkgs.callPackage ./proxy-oracle.nix {
    db = p.flathub-db;
    flatpakArch = if pkgs.stdenv.hostPlatform.isx86_64 then "x86_64" else "aarch64";
  };
}
// import ./eval/extra-binds.nix {
  inherit
    pkgs
    mkSystem
    hmStub
    evalCheck
    ;
}
// import ./eval/assertions.nix {
  inherit
    pkgs
    mkSystem
    hmStub
    evalCheck
    ;
}
// import ./eval/previous-release.nix {
  inherit
    pkgs
    self
    nixpkgs
    evalCheck
    ;
}
// import ./eval/app-id-clashes.nix {
  inherit
    pkgs
    mkSystem
    hmStub
    evalCheck
    ;
}
// import ./eval/warnings.nix {
  inherit
    pkgs
    mkSystem
    enabled
    hmStub
    evalCheck
    ;
}
// import ./eval/systemd-packages.nix { inherit pkgs mkSystem evalCheck; }
// import ./eval/plumbing.nix {
  inherit
    pkgs
    mkSystem
    enabled
    evalCheck
    ;
}
// import ./eval/imperative-run.nix {
  inherit
    pkgs
    mkSystem
    enabled
    evalCheck
    ;
}
// import ./eval/spawn-portal.nix {
  inherit
    pkgs
    mkSystem
    hmStub
    evalCheck
    ;
}
