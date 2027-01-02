# SPDX-License-Identifier: GPL-3.0-or-later
#
# One installed package per app ID, as in Flatpak (docs/architecture.md
# 6.15, docs/troubleshooting.md "Two packages with one app ID"). Imported
# by tests/flake-checks.nix.
#
#   eval-app-id-clashes   two packages with one explicit app ID
#                         (`apps.<name>.appId`) fail the evaluation in NixOS
#                         (system and per-user lists) and Home Manager, with
#                         the app ID, both packages and the `appId` line that
#                         separates them; distinct IDs, an ID whose
#                         `apps.<appId>.enable` is false, a package left
#                         unsandboxed and a launcher-only package that takes
#                         the app's identity do not. Two builds of one name
#                         are told apart by store path; without an app ID
#                         they fail the evaluation when the name is
#                         probably an app's. system-path and home-path
#                         depend on the app index.
#   app-id-clashes        the same for IDs resolved at build time: the app
#                         index of two packages that resolve to one app ID
#                         fails to build with that message (NixOS system and
#                         user sections, Home Manager), and builds with the
#                         suggested `appId` line; two builds of one name
#                         with their store paths; app-index.py's own cases.
{
  pkgs,
  mkSystem,
  hmStub,
  evalCheck,
}:
let
  inherit (pkgs) lib;

  failedMessages = cfg: map (a: a.message) (lib.filter (a: !a.assertion) cfg.assertions);
  clashMessages =
    cfg: lib.filter (lib.hasInfix "more than one installed package") (failedMessages cfg);
  showList = l: lib.concatStringsSep " | " l;

  # Two GUI apps that ship one desktop ID, so both resolve to the app ID
  # io.example.fakefox (own-id) at build time; at evaluation nothing knows
  # that. fakefox-esr is the "other build" the fix line names.
  fake =
    name: bin:
    pkgs.runCommand name { } ''
      mkdir -p $out/bin $out/share/applications
      printf '#!/bin/sh\necho ${bin}\n' > $out/bin/${bin}
      chmod +x $out/bin/${bin}
      printf '[Desktop Entry]\nType=Application\nName=fakefox\nExec=${bin}\n' \
        > $out/share/applications/io.example.fakefox.desktop
    '';
  fakefox = fake "fakefox-1.0" "fakefox";
  fakefoxEsr = fake "fakefox-esr-1.0" "fakefox-esr";
  # another build with the same package name (as pkgs.firefox-esr, whose
  # pname is firefox), and the same under a package name of its own
  fakefox2 = fake "fakefox-2.0" "fakefox2";
  fakefoxRenamed = fakefox2 // {
    pname = "fakefox-two";
  };
  # a launcher-only package (local-only trivial build, as makeDesktopItem)
  # whose entry starts fakefox
  launcher = pkgs.runCommandLocal "fakefox-private-launcher" { } ''
    mkdir -p $out/share/applications
    printf '[Desktop Entry]\nType=Application\nName=private\nExec=fakefox --private\n' \
      > $out/share/applications/fakefox-private.desktop
  '';

  explicit = {
    fakefox.appId = "io.example.fakefox";
    fakefox-esr.appId = "io.example.fakefox";
  };
  fixLine = ''security.flatnix.apps.fakefox-esr.appId = "io.example.fakefox.esr";'';
  fixed = {
    fakefox-esr.appId = "io.example.fakefox.esr";
  };

  sys =
    {
      apps ? { },
      packages ? [ ],
      user ? [ ],
    }:
    mkSystem {
      security.flatnix = {
        enable = true;
        inherit apps;
      };
      environment.systemPackages = packages;
      users.users.alice = {
        isNormalUser = true;
        packages = user;
      };
    };
  hm =
    {
      apps ? { },
      packages ? [ ],
    }:
    hmStub.extendModules {
      modules = [
        {
          security.flatnix.apps = apps;
          home.packages = packages;
        }
      ];
    };

  both = [
    fakefox
    fakefoxEsr
  ];
  sysClash = sys {
    apps = explicit;
    packages = both;
  };
  userClash = sys {
    apps = explicit;
    user = both;
  };
  hmClash = hm {
    apps = explicit;
    packages = both;
  };
  names = [
    "io.example.fakefox"
    "fakefox-1.0 (security.flatnix.apps.fakefox)"
    "fakefox-esr-1.0 (security.flatnix.apps.fakefox-esr)"
    fixLine
  ];
  hasAll =
    where: ms:
    builtins.length ms == 1 && lib.all (n: lib.hasInfix n (builtins.head ms)) (names ++ [ where ]);

  # not a clash
  notClashes = {
    distinct = sys {
      apps = explicit // fixed;
      packages = both;
    };
    "apps.<appId>.enable = false" = sys {
      apps = explicit // {
        "io.example.fakefox".enable = false;
      };
      packages = both;
    };
    "one left unsandboxed" = sys {
      apps = explicit // {
        fakefox-esr = explicit.fakefox-esr // {
          enable = false;
        };
      };
      packages = both;
    };
    "launcher-only package" = sys {
      apps = {
        fakefox.appId = "io.example.fakefox";
        fakefox-private-launcher.appId = "io.example.fakefox";
      };
      packages = [
        fakefox
        launcher
      ];
    };
    "renamed, with an app ID of its own" = sys {
      apps = {
        fakefox.appId = "io.example.fakefox";
        fakefox-two.appId = "io.example.fakefox.two";
      };
      packages = [
        fakefox
        fakefoxRenamed
      ];
    };
    # one list each: the system's and alice's are two installations
    "system and user" = sys {
      apps = explicit;
      packages = [ fakefox ];
      user = [ fakefoxEsr ];
    };
  };
  # one app listed twice: two store paths of one name
  fakefoxAgain = fake "fakefox-1.0" "fakefox-again";
  sameName = sys {
    apps.fakefox.appId = "io.example.fakefox";
    packages = [
      fakefox
      fakefoxAgain
    ];
  };
  path = p: builtins.unsafeDiscardStringContext (toString p);
  # the same without an app ID: a name that is probably an app (it has an
  # `apps` entry) fails the evaluation (findings.nix sameNameClashes); one that
  # is not is left to the app index, whose lines show the store paths
  sameNameGui = sys {
    apps.fakefox.permissions = [ "--share=network" ];
    packages = [
      fakefox
      fakefoxAgain
    ];
  };
  sameNameGuiMsgs = lib.filter (lib.hasInfix "more than one build of") (
    failedMessages sameNameGui.config
  );
  sameNameResolved = sys {
    packages = [
      fakefox
      fakefoxAgain
    ];
  };
  # an ID with a hyphen in its last component: no valid ID to suggest
  hyphen = sys {
    apps = {
      fakefox.appId = "io.example.fake-fox";
      fakefox-esr.appId = "io.example.fake-fox";
    };
    packages = both;
  };
  samePname = sys {
    apps.fakefox.appId = "io.example.fakefox";
    packages = [
      fakefox
      fakefox2
    ];
  };
  samePnameText = lib.concatStringsSep "\n" [
    "Keep one of them."
    "Packages with one package name (fakefox) share security.flatnix.apps.fakefox. To keep more than one, install the others under a package name of their own, e.g. (<package> // { pname = \"fakefox-<variant>\"; }), and set security.flatnix.apps.\"fakefox-<variant>\".appId = \"io.example.fakefox.<variant>\";"
  ];
  hmNotClash = hm {
    apps = explicit // fixed;
    packages = both;
  };

  indexOf = s: s.config.environment.etc."flatnix/apps.json".source;
  # resolved at build time: no `appId` anywhere
  sysResolved = sys { packages = both; };
  userResolved = sys { user = both; };
  sysFixed = sys {
    apps = fixed;
    packages = both;
  };
  hmResolved = hm { packages = both; };
  hmIndex =
    c:
    builtins.head
      (lib.findFirst (x: lib.getName x == "flatnix-migrate") null c.config.home.packages).indexes;
  fails = drv: pkgs.testers.testBuildFailure drv;
  # the Home Manager module's own index (the shim's and flatnix-migrate's),
  # rebuilt from its arguments: its packages before flatnix's own
  hmResolvedIndex = (import ../../modules/app-index.nix { inherit lib pkgs; }).index {
    apps = lib.filter (
      p: !(p ? indexes) && lib.getName p != "flatnix-flatpak-shim"
    ) hmResolved.config.home.packages;
    label = "home.packages";
  };
in
{
  eval-app-id-clashes =
    assert lib.assertMsg (hasAll "environment.systemPackages" (
      clashMessages sysClash.config
    )) "eval-app-id-clashes: system list: ${showList (clashMessages sysClash.config)}";
    assert lib.assertMsg (hasAll "the packages of user alice" (
      clashMessages userClash.config
    )) "eval-app-id-clashes: user list: ${showList (clashMessages userClash.config)}";
    assert lib.assertMsg (hasAll "home.packages" (
      clashMessages hmClash.config
    )) "eval-app-id-clashes: Home Manager: ${showList (clashMessages hmClash.config)}";
    assert lib.assertMsg (
      let
        ms = clashMessages samePname.config;
      in
      builtins.length ms == 1 && lib.hasInfix samePnameText (builtins.head ms)
    ) "eval-app-id-clashes: one package name: ${showList (clashMessages samePname.config)}";
    assert lib.assertMsg (
      let
        ms = clashMessages sameName.config;
      in
      builtins.length ms == 1 && lib.hasInfix "usually one app listed twice" (builtins.head ms)
    ) "eval-app-id-clashes: one name: ${showList (clashMessages sameName.config)}";
    # ... whose lines differ: each with its store path
    assert lib.assertMsg
      (
        let
          m = builtins.head (clashMessages sameName.config);
        in
        lib.hasInfix "  fakefox-1.0 (security.flatnix.apps.fakefox), ${path fakefox}\n" m
        && lib.hasInfix "  fakefox-1.0 (security.flatnix.apps.fakefox), ${path fakefoxAgain}\n" m
      )
      "eval-app-id-clashes: one name, lines without store paths: ${showList (clashMessages sameName.config)}";
    assert lib.assertMsg
      (
        builtins.length sameNameGuiMsgs == 1
        && lib.all (x: lib.hasInfix x (builtins.head sameNameGuiMsgs)) [
          "environment.systemPackages has more than one build of fakefox"
          "  fakefox-1.0 (security.flatnix.apps.fakefox), ${path fakefox}\n"
          "  fakefox-1.0 (security.flatnix.apps.fakefox), ${path fakefoxAgain}\n"
          "Keep one of them."
          "Two packages with one app ID"
        ]
        && clashMessages sameNameGui.config == [ ]
      )
      "eval-app-id-clashes: two builds of one app name: ${showList (failedMessages sameNameGui.config)}";
    assert lib.assertMsg (failedMessages sameNameResolved.config == [ ])
      "eval-app-id-clashes: two builds of a name that is not an app's: ${showList (failedMessages sameNameResolved.config)}";
    assert lib.assertMsg (
      let
        ms = clashMessages hyphen.config;
      in
      builtins.length ms == 1
      && lib.hasInfix "Keep one of them." (builtins.head ms)
      && !(lib.hasInfix ".appId = " (builtins.head ms))
    ) "eval-app-id-clashes: hyphen: ${showList (clashMessages hyphen.config)}";
    assert lib.assertMsg (
      !(builtins.tryEval sysClash.config.system.build.toplevel.drvPath).success
    ) "eval-app-id-clashes: the system with a clash evaluates";
    assert lib.assertMsg (lib.all (s: clashMessages s.config == [ ]) (builtins.attrValues notClashes))
      "eval-app-id-clashes: not a clash, but asserted: ${
        showList (lib.attrNames (lib.filterAttrs (_: s: clashMessages s.config != [ ]) notClashes))
      }";
    assert lib.assertMsg (
      clashMessages hmNotClash.config == [ ]
    ) "eval-app-id-clashes: Home Manager asserts with distinct app IDs";
    # the profiles depend on the index, so its message comes first
    assert lib.assertMsg
      (lib.hasInfix (builtins.unsafeDiscardStringContext "${indexOf sysResolved}") sysResolved.config.environment.extraSetup)
      "eval-app-id-clashes: environment.extraSetup does not refer to the app index";
    assert lib.assertMsg
      (lib.hasInfix (builtins.unsafeDiscardStringContext (hmIndex hmResolved)) hmResolved.config.home.extraProfileCommands)
      "eval-app-id-clashes: home.extraProfileCommands does not refer to the shim's app index";
    assert lib.assertMsg (
      "${hmResolvedIndex}" == hmIndex hmResolved
    ) "eval-app-id-clashes: the test's Home Manager index is not the module's";
    evalCheck "eval-app-id-clashes" notClashes.distinct.config.system.build.toplevel.drvPath;

  app-id-clashes =
    pkgs.runCommand "flatnix-app-id-clashes"
      {
        sysFail = fails (indexOf sysResolved);
        userFail = fails (indexOf userResolved);
        hmFail = fails hmResolvedIndex;
        sameNameFail = fails (indexOf sameNameResolved);
        fakefoxPath = fakefox;
        fakefoxAgainPath = fakefoxAgain;
        sysFixedIndex = indexOf sysFixed;
        nativeBuildInputs = [ pkgs.python3 ];
      }
      ''
        for f in "$sysFail" "$userFail"; do
          cat "$f/testBuildFailure.log"
          grep -qF 'error: flatnix: the app ID io.example.fakefox belongs to more than one installed package' "$f/testBuildFailure.log"
          grep -qF 'fakefox-1.0 (security.flatnix.apps.fakefox)' "$f/testBuildFailure.log"
          grep -qF 'fakefox-esr-1.0 (security.flatnix.apps.fakefox-esr)' "$f/testBuildFailure.log"
          grep -qF ${lib.escapeShellArg fixLine} "$f/testBuildFailure.log"
        done
        grep -qF 'in environment.systemPackages:' "$sysFail/testBuildFailure.log"
        grep -qF 'in the packages of user alice:' "$userFail/testBuildFailure.log"
        cat "$hmFail/testBuildFailure.log"
        grep -qF 'in home.packages:' "$hmFail/testBuildFailure.log"
        grep -qF ${lib.escapeShellArg fixLine} "$hmFail/testBuildFailure.log"
        # two builds of one name: each line with the package's store path
        cat "$sameNameFail/testBuildFailure.log"
        grep -qF "  fakefox-1.0 (security.flatnix.apps.fakefox), $fakefoxPath" "$sameNameFail/testBuildFailure.log"
        grep -qF "  fakefox-1.0 (security.flatnix.apps.fakefox), $fakefoxAgainPath" "$sameNameFail/testBuildFailure.log"
        grep -qF 'set programs.<name>.package to it instead of listing it' "$sameNameFail/testBuildFailure.log"
        python3 -I - "$sysFixedIndex" <<'PY'
        import json, sys
        apps = json.load(open(sys.argv[1]))["apps"]
        assert apps.get("io.example.fakefox") and apps.get("io.example.fakefox.esr"), apps
        PY
        # app-index.py's own cases: names from the store path when the
        # package list does not have them, a quoted attribute name, one
        # package name twice, launcher profiles and the same file twice
        python3 -I - ${../../modules/app-index.py} <<'PY'
        import importlib.util, json, os, subprocess, sys
        spec = importlib.util.spec_from_file_location("app_index", sys.argv[1])
        ai = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(ai)
        for app_id, pname, want in [
            ("org.mozilla.firefox", "firefox-esr", "org.mozilla.firefox.esr"),
            ("com.snes9x.Snes9x", "snes9x-gtk", "com.snes9x.Snes9x.gtk"),
            ("org.ppsspp.PPSSPP", "ppsspp-sdl-wayland", "org.ppsspp.PPSSPP.sdl_wayland"),
            ("org.example.App", "other", "org.example.App.other"),
            ("org.example.App", "7zip", "org.example.App._7zip"),
            ("org.example.App", "app", "org.example.App.app"),
            ("org.example." + "a" * 240, "other-app", None),
            # a hyphen only in the last component
            ("com.example.Foo-Bar", "other", None),
        ]:
            got = ai.suggested_app_id(app_id, pname)
            assert got == want, (app_id, pname, got)
        store = os.path.join(os.environ["TMPDIR"], "store")
        def out(name, files):
            d = os.path.join(store, name, "share/flatnix")
            os.makedirs(d)
            for f, app_id in files:
                json.dump({"appId": app_id}, open(os.path.join(d, f + ".profile.json"), "w"))
            return os.path.join(store, name)
        a = out("hash1-app-1.0", [("org.a.App", "org.a.App")])
        b = out("hash2-app-2.0", [("org.a.App", "org.a.App")])
        c = out("hash3-c.d-1.0", [("org.c.C", "org.c.C")])
        d = out("hash4-other-1.0", [("org.c.C", "org.c.C")])
        launcher = out("hash5-launcher", [("org.c.C@entry", "org.c.C")])
        link = os.path.join(store, "hash6-env/share/flatnix")
        os.makedirs(link)
        os.symlink(os.path.join(c, "share/flatnix/org.c.C.profile.json"), os.path.join(link, "org.c.C.profile.json"))
        def run(outs, packages=None):
            attrs = {"flatnix": {"storeDir": store, "apps": outs, "appsLabel": "the list", "packages": packages or {}}}
            json.dump(attrs, open("attrs.json", "w"))
            return subprocess.run([sys.executable, "-I", sys.argv[1], "attrs.json", "idx.json"], capture_output=True, text=True)
        # not a conflict: the app with a launcher entry for it, the same file
        # through an aggregate
        r = run([c, launcher, os.path.join(store, "hash6-env")])
        assert r.returncode == 0, r.stderr
        assert json.load(open("idx.json"))["apps"]["org.c.C"] == os.path.join(c, "share/flatnix/org.c.C.profile.json")
        # one package name twice: keep one, no appId line
        r = run([a, b], {a: {"name": "app-1.0", "pname": "app"}, b: {"name": "app-2.0", "pname": "app"}})
        assert r.returncode == 1, r
        assert "the app ID org.a.App belongs to more than one installed package in the list:" in r.stderr, r.stderr
        assert "  app-1.0 (security.flatnix.apps.app)\n  app-2.0 (security.flatnix.apps.app)" in r.stderr, r.stderr
        assert "Keep one of them.\nPackages with one package name (app) share security.flatnix.apps.app." in r.stderr, r.stderr
        assert '(<package> // { pname = "app-<variant>"; }), and set security.flatnix.apps."app-<variant>".appId = "org.a.App.<variant>";' in r.stderr, r.stderr
        # one name twice (one app listed twice), a keyword as a name
        r = run([a, b], {a: {"name": "app-1.0", "pname": "app"}, b: {"name": "app-1.0", "pname": "app"}})
        assert r.returncode == 1 and r.stderr.count("  app-1.0 (security.flatnix.apps.app)") == 2, r.stderr
        assert "usually one app listed twice" in r.stderr, r.stderr
        # ... told apart by store path: the original's when the list has
        # it, else the output's
        assert f"  app-1.0 (security.flatnix.apps.app), {a}\n" in r.stderr, r.stderr
        assert f"  app-1.0 (security.flatnix.apps.app), {b}\n" in r.stderr, r.stderr
        r = run([a, b], {a: {"name": "app-1.0", "pname": "app", "path": "/orig/a"}, b: {"name": "app-1.0", "pname": "app"}})
        assert "  app-1.0 (security.flatnix.apps.app), /orig/a\n" in r.stderr, r.stderr
        # distinct names: no paths
        assert "  app-1.0 (security.flatnix.apps.app)\n  app-2.0" in run([a, b], {a: {"name": "app-1.0", "pname": "app"}, b: {"name": "app-2.0", "pname": "app"}}).stderr
        r = run([c, d], {c: {"name": "with-1.0", "pname": "with"}, d: {"name": "other-1.0", "pname": "other"}})
        assert '  with-1.0 (security.flatnix.apps."with")' in r.stderr, r.stderr
        # every section's conflicts at once, each named by the package
        # that brought it (not an aggregate that links it too)
        json.dump({"flatnix": {"storeDir": store, "apps": [a, b], "users": {"u": [os.path.join(store, "hash6-env"), c, d]}, "packages": {}}}, open("attrs.json", "w"))
        r = subprocess.run([sys.executable, "-I", sys.argv[1], "attrs.json", "idx.json"], capture_output=True, text=True)
        assert r.returncode == 1 and "org.a.App belongs" in r.stderr and "org.c.C belongs" in r.stderr, r.stderr
        assert "  c.d-1.0\n" in r.stderr and "env" not in r.stderr, r.stderr
        # a name that needs quotes, one from the store path only (no appId
        # line without a package name)
        r = run([c, d], {c: {"name": "c.d-1.0", "pname": "c.d"}})
        assert r.returncode == 1, r
        assert '  c.d-1.0 (security.flatnix.apps."c.d")' in r.stderr and "  other-1.0\n" in r.stderr, r.stderr
        assert "Keep one of them, or give the others an app ID of their own (security.flatnix.apps.<name>.appId)." in r.stderr, r.stderr
        r = run([c, d], {c: {"name": "c.d-1.0", "pname": "c.d"}, d: {"name": "other-1.0", "pname": "other"}})
        assert 'security.flatnix.apps.other.appId = "org.c.C.other";' in r.stderr, r.stderr
        assert 'apps."c.d".appId' not in r.stderr, r.stderr
        PY
        touch $out
      '';
}
