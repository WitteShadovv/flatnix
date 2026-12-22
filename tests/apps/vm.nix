# SPDX-License-Identifier: GPL-3.0-or-later
#
# The app matrix (docs/app-matrix.md): one fixed NixOS VM image, the flatnix
# module and the headless sway session of tests/vm/common.nix, with no app
# installed. Apps are wrapped on the host with the module's own wrap
# function (security.flatnix.wrapPackage) and reach the running guest
# through the shared /nix/store.
#
#   check      checks.<system>.vm-app-matrix: the harness's self-test, the
#              fixture apps below with the verdict each must get
#   appMatrix  legacyPackages.<system>.appMatrix (not evaluated by
#              `nix flake check`):
#                driver   the test driver of `check`, which runs a script
#                         given with --test-script
#                script   the driver script that runs one job of the
#                         matrix (matrix_main() in ./matrix.py)
#                wrap     per Flathub ID of ./apps.json: the app wrapped
#                         with the image's security.flatnix.wrapPackage
#                plan     per Flathub ID: what scripts/app-matrix plan reads
#                         (derivations, licence, platforms, evaluation errors)
#                flathubDb  the Flathub database the wrappers are built with
#                info     revisions, database date, flatnix's own packages
#                reportFor  a function from Flathub IDs to the report
#                         (system.build.flatnixReport) of the image's
#                         configuration with only those apps installed, for
#                         scripts/app-matrix confinement (docs/confinement.md)
#   appMatrixNarrowed  legacyPackages.<system>.appMatrixNarrowed: the same,
#              with the apps wrapped under security.flatnix.strictness =
#              "narrowed" (docs/security-tradeoffs.md 4.14); the driver,
#              its script and the image are appMatrix's
{
  pkgs,
  self,
  packages,
  flatnixModule ? self.nixosModules.flatnix,
}:

let
  inherit (pkgs) lib;
  common = import ../vm/common.nix {
    inherit pkgs;
    inherit (packages) probe;
  };

  database = "${packages.flathub-db}/share/flatnix/flathub-permissions.json";

  # The apps under test come from this package set: the same nixpkgs with
  # unfree packages allowed. scripts/app-matrix plan tests an unfree app
  # only when its row in ./apps.json says `unfree: true`. The VM image is
  # built from `pkgs` and contains nothing unfree.
  appPkgs = import pkgs.path {
    inherit (pkgs.stdenv.hostPlatform) system;
    config.allowUnfree = true;
  };

  # the appmatrix Python package (./appmatrix), for the driver
  pyLib = pkgs.runCommand "flatnix-app-matrix-py" { } ''
    mkdir -p $out
    cp -r ${./appmatrix} $out/appmatrix
  '';

  # ---- the self-test's fixture apps (./fixtures/amfixture.py)
  py = pkgs.python3.withPackages (ps: [ ps.pygobject3 ]);
  # The Flathub entry each fixture is matched to, so that the mapping and
  # Flathub comparison steps run as for a real app. A fixture is matched as
  # a real package is (lib/mkprofile appid.py, metainfo step): it ships
  # <id>.metainfo.xml and <id>.desktop, and a program named after the
  # entry's command corroborates the ID. No `apps.<name>` configuration.
  #   org.gnome.Calculator  gnome-calculator; shared=network;ipc,
  #                         sockets=wayland;fallback-x11, devices=dri
  #   com.daidouji.oneko    oneko; shared=ipc, sockets=x11 (no Wayland: the
  #                         X11 policy leaves its X11 alone)
  wayland = {
    appId = "org.gnome.Calculator";
    command = "gnome-calculator";
  };
  x11 = {
    appId = "com.daidouji.oneko";
    command = "oneko";
  };
  # mode -> the verdict the matrix must give (`retry`: also run the fixture's
  # second attempt in a freshly booted VM, as every FAIL gets in a real run)
  fixtureModes = {
    good.expect = {
      status = "pass";
      shell = "xdg_shell";
    };
    # writes more than a test VM's default disk holds; the next fixtures
    # must not inherit its data
    bigdata.expect = {
      status = "pass";
      shell = "xdg_shell";
    };
    x11 = {
      flathub = x11;
      expect = {
        status = "pass";
        shell = "xwayland";
      };
    };
    noisy.expect = {
      status = "warn";
      warnings = [
        "python-traceback"
        "gtk-critical"
      ];
    };
    dbus.expect = {
      status = "warn";
      warnings = [ "dbus-denials" ];
      denied = [ "org.flatnix.HostSecret" ];
    };
    crash = {
      retry = true;
      expect = {
        status = "fail";
        category = "crashed";
        cause = "environment";
        attempts = 2;
      };
    };
    exit.expect = {
      status = "fail";
      category = "launch";
      cause = "environment";
    };
    nowindow = {
      hints.windowTimeout = 10;
      expect = {
        status = "fail";
        category = "window";
        cause = "environment";
      };
    };
    blank.expect = {
      status = "fail";
      category = "blank";
      cause = "environment";
    };
    # its only window is a message box (app_id zenity): no window of its own
    dialog = {
      hints.windowTimeout = 10;
      expect = {
        status = "fail";
        category = "window";
        cause = "environment";
      };
    };
    x11only.expect = {
      status = "fail";
      category = "launch";
      cause = "flatnix";
    };
  };
  mkFixture =
    mode: f:
    let
      inherit (f.flathub or wayland) appId command;
    in
    pkgs.stdenv.mkDerivation {
      pname = "flatnix-amtest-${mode}";
      version = "1";
      dontUnpack = true;
      nativeBuildInputs = [
        pkgs.wrapGAppsHook4
        pkgs.gobject-introspection
      ];
      buildInputs = [ pkgs.gtk4 ];
      installPhase = ''
        mkdir -p $out/bin $out/share/applications $out/share/metainfo
        printf '#!%s\nexec %s -I %s %s "$@"\n' ${pkgs.runtimeShell} ${py}/bin/python3 \
          ${./fixtures/amfixture.py} ${mode} > $out/bin/${command}
        chmod +x $out/bin/${command}
        printf '[Desktop Entry]\nType=Application\nName=amtest %s\nExec=%s\n' \
          ${mode} ${command} > $out/share/applications/${appId}.desktop
        printf '<?xml version="1.0"?>\n<component type="desktop-application">\n  <id>%s</id>\n  <launchable type="desktop-id">%s.desktop</launchable>\n</component>\n' \
          ${appId} ${appId} > $out/share/metainfo/${appId}.metainfo.xml
      '';
      meta.mainProgram = command;
    };
  fixtures = lib.mapAttrs mkFixture fixtureModes;
  appIdOf = f: (f.flathub or wayland).appId;

  machine =
    { lib, ... }:
    {
      imports = [
        flatnixModule
        common.sessionModule
      ];
      security.flatnix.enable = true;
      # heavier apps than the other VM tests; QEMU never opens a window
      virtualisation = {
        memorySize = lib.mkForce 4096;
        cores = lib.mkForce 4;
        graphics = false;
        # The default (1 GiB) holds /home, /tmp and /var of the test VM,
        # less than one browser or Electron app writes to its cache and
        # configuration. The image is a sparse qcow2: the host's disk only
        # holds what the guest writes, and the driver resets the home
        # between apps and starts every boot on a new image (matrix.py).
        diskSize = 8192;
      };
      # A crash is logged (coredumpctl lists it, which the D step reads) but
      # no core is written or processed: an Electron app's core takes
      # hundreds of MiB and keeps the dying process alive while it is read.
      systemd.coredump.settings.Coredump = {
        Storage = "none";
        ProcessSizeMax = 0;
      };
      # Mesa (llvmpipe, lavapipe) for apps that insist on GL or Vulkan
      hardware.graphics.enable = true;
      services = {
        # sound: PipeWire with its null sink, so audio apps find a server
        pipewire = {
          enable = true;
          pulse.enable = true;
        };
        # the Secret portal answers instead of timing out
        gnome.gnome-keyring.enable = true;
        # the accessibility bus, as on a desktop: without it every GTK app
        # asks the session bus for org.a11y.Bus, which its proxy hides
        gnome.at-spi2-core.enable = true;
      };
      fonts.enableDefaultPackages = true;
      environment.systemPackages = [
        pkgs.grim
        pkgs.sway # swaymsg
        pkgs.adwaita-icon-theme
        pkgs.hicolor-icon-theme
      ];
    };

  # Values for the driver script (CFG in tests/vm/helpers.py).
  extraCfg = {
    swaymsg = "${pkgs.sway}/bin/swaymsg";
    grim = "${pkgs.grim}/bin/grim";
    signatures = "${./signatures.json}";
    appcheck = "${./appcheck.py}";
    flathubDb = database;
  };
  scriptHead =
    nodes:
    common.prelude (common.nodeCfg nodes // extraCfg)
    + ''
      import sys
      sys.path.insert(0, "${pyLib}")
    ''
    + builtins.readFile ./matrix.py;

  check = pkgs.testers.runNixOSTest {
    name = "vm-app-matrix";
    nodes.machine = machine;
    # the script imports the appmatrix package from the store, which the
    # driver's type checker cannot see (tests/apps/test_appmatrix.py and
    # ruff cover that code)
    skipTypeCheck = true;
    globalTimeout = 1800;
    testScript =
      { nodes, ... }:
      let
        specs = lib.mapAttrsToList (mode: f: {
          name = mode;
          appId = appIdOf f;
          wrapper = "${nodes.machine.security.flatnix.wrapPackage fixtures.${mode}}";
          hints = f.hints or { };
          retry = f.retry or false;
          inherit (f) expect;
        }) fixtureModes;
      in
      scriptHead nodes
      + ''
        selftest(json.loads(r"""${builtins.toJSON specs}"""))
      '';
  };

  # ---- the apps of ./apps.json (rows with an attribute, not dropped)
  rows = lib.filterAttrs (_: r: r ? attr && !(r.dropped or false)) (lib.importJSON ./apps.json).apps;
  inherit (lib.importJSON ../../lib/data/excludes.json) excludes;
  pkgOf = r: lib.attrByPath (lib.splitString "." r.attr) null appPkgs;
  wrapFn = check.nodes.machine.security.flatnix.wrapPackage;
  # strictness = "narrowed": only the wrappers differ, the image does not
  # depend on the apps
  narrowedModule = {
    nodes.machine.security.flatnix.strictness = "narrowed";
  };
  wrapFnNarrowed =
    (check.extend {
      modules = [ narrowedModule ];
    }).nodes.machine.security.flatnix.wrapPackage;
  # The report of the image's configuration (extended by `modules`) with
  # only these apps of ./apps.json as its packages: the image's own
  # packages are left out, so every row is one of the apps. Only for the
  # report: the machine it belongs to is never built.
  reportWith =
    modules: ids:
    (check.extend {
      modules = modules ++ [
        { nodes.machine.environment.systemPackages = lib.mkForce (map (id: pkgOf rows.${id}) ids); }
      ];
    }).nodes.machine.system.build.flatnixReport;
  wrapsWith = fn: lib.mapAttrs (_: r: fn (pkgOf r)) rows;
  wrap = wrapsWith wrapFn;
  planOf =
    wraps: id: r:
    let
      p = pkgOf r;
      meta = p.meta or { };
      licenses = lib.toList (meta.license or [ ]);
      # a throw (broken, insecure, unsupported, a wrapper that does not
      # evaluate) becomes the planner's SKIP attr-error
      ev = builtins.tryEval (
        builtins.deepSeq [
          p.drvPath
          p.outPath
          wraps.${id}.drvPath
        ] true
      );
    in
    if p == null then
      { error = "nixpkgs has no attribute ${r.attr}"; }
    else if !(lib.isDerivation p) then
      { error = "${r.attr} is not a package"; }
    else
      {
        pname = p.pname or (lib.getName p);
        version = p.version or (lib.getVersion p);
        mainProgram = meta.mainProgram or null;
        free = lib.all (l: !(builtins.isAttrs l) || (l.free or true)) licenses;
        broken = meta.broken or false;
        available = lib.meta.availableOn appPkgs.stdenv.hostPlatform p;
        outputs = meta.outputsToInstall or [ (builtins.head (p.outputs or [ "out" ])) ];
        # false: the wrap function returned the package unchanged (flatnix's
        # builtin excludes): the app is not sandboxed, nothing to test
        wrapped = wraps.${id}.flatnixWrapped or false;
        excludedBecause = excludes.${lib.getName p} or null;
      }
      // (
        if ev.success then
          {
            inherit (p) drvPath;
            # not `outPath`: builtins.toJSON would print the whole entry as it
            appOutPath = p.outPath;
            wrapperDrv = wraps.${id}.drvPath;
          }
        else
          {
            error = "does not evaluate (broken, insecure, or not supported on ${pkgs.stdenv.hostPlatform.system})";
          }
      );
  appMatrix = {
    inherit (check) driver;
    inherit wrap;
    plan = lib.mapAttrs (planOf wrap) rows;
    flathubDb = packages.flathub-db;
    reportFor = reportWith [ ];
    script = pkgs.writeText "app-matrix-driver.py" (
      scriptHead check.nodes
      + ''
        matrix_main()
      ''
    );
    info = {
      inherit (pkgs.stdenv.hostPlatform) system;
      flatnix = self.rev or self.dirtyRev or "unknown";
      nixpkgs = lib.trivial.revisionWithDefault "unknown";
      nixpkgsVersion = lib.version;
      flathubDb = (lib.importJSON ../../db/flathub-permissions.meta.json).generated or null;
      # flatnix's own packages: the build gate does not count them (Cachix)
      ownNames = lib.unique (
        map lib.getName (lib.attrValues (lib.filterAttrs (_: lib.isDerivation) packages))
      );
    };
  };
  wrapNarrowed = wrapsWith wrapFnNarrowed;
in
{
  inherit check appMatrix;
  # scripts/app-matrix --strictness narrowed (docs/app-matrix.md 9)
  appMatrixNarrowed = appMatrix // {
    wrap = wrapNarrowed;
    plan = lib.mapAttrs (planOf wrapNarrowed) rows;
    reportFor = reportWith [ narrowedModule ];
    info = appMatrix.info // {
      strictness = "narrowed";
    };
  };
}
