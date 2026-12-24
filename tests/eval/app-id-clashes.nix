# SPDX-License-Identifier: GPL-3.0-or-later
#
# One installed package per app ID, as in Flatpak (docs/architecture.md
# 6.15, docs/troubleshooting.md "Two packages with one app ID"): warnings
# in 0.3.x, errors from 0.4 on. Imported by tests/flake-checks.nix.
#
#   eval-app-id-clashes   two packages with one explicit app ID
#                         (`apps.<name>.appId`) get one warning in NixOS
#                         (system and per-user lists) and Home Manager, with
#                         the app ID, both packages, the `appId` line that
#                         separates them and the 0.4 note, and still
#                         evaluate; distinct IDs, an ID whose
#                         `apps.<appId>.enable` is false, a package left
#                         unsandboxed and a launcher-only package that takes
#                         the app's identity get none. The activation
#                         scripts print the app index's warnings.
#   app-id-clashes        the same for IDs resolved at build time: the app
#                         index of two packages that resolve to one app ID
#                         builds, records the ID as null and has that
#                         warning in its `warnings` output (NixOS system and
#                         user sections, Home Manager); none with the
#                         suggested `appId` line; app-index.py's own cases.
{
  pkgs,
  mkSystem,
  hmStub,
  evalCheck,
}:
let
  inherit (pkgs) lib;

  failedMessages = cfg: map (a: a.message) (lib.filter (a: !a.assertion) cfg.assertions);
  clashMessages = cfg: lib.filter (lib.hasInfix "more than one installed package") cfg.warnings;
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
    "flatnix 0.4 refuses this: the configuration will not build."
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
  sameName = sys {
    apps.fakefox.appId = "io.example.fakefox";
    packages = [
      fakefox
      (fake "fakefox-1.0" "fakefox-again")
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
    assert lib.assertMsg (
      let
        ms = clashMessages hyphen.config;
      in
      builtins.length ms == 1
      && lib.hasInfix "Keep one of them." (builtins.head ms)
      && !(lib.hasInfix ".appId = " (builtins.head ms))
    ) "eval-app-id-clashes: hyphen: ${showList (clashMessages hyphen.config)}";
    # a warning, not an error, in 0.3.x
    assert lib.assertMsg (
      failedMessages sysClash.config == [ ]
      && (builtins.tryEval sysClash.config.system.build.toplevel.drvPath).success
    ) "eval-app-id-clashes: the system with a clash does not evaluate";
    assert lib.assertMsg (lib.all (s: clashMessages s.config == [ ]) (builtins.attrValues notClashes))
      "eval-app-id-clashes: not a clash, but warned: ${
        showList (lib.attrNames (lib.filterAttrs (_: s: clashMessages s.config != [ ]) notClashes))
      }";
    assert lib.assertMsg (
      clashMessages hmNotClash.config == [ ]
    ) "eval-app-id-clashes: Home Manager warns with distinct app IDs";
    # activation prints the index's warnings
    assert lib.assertMsg
      (lib.hasInfix (builtins.unsafeDiscardStringContext "${(indexOf sysResolved).warnings}") sysResolved.config.system.activationScripts.flatnixAppIds.text)
      "eval-app-id-clashes: the activation script does not print the app index's warnings";
    assert lib.assertMsg
      (lib.hasInfix (builtins.unsafeDiscardStringContext "${hmResolvedIndex.warnings}") hmResolved.config.home.activation.flatnixAppIds.data)
      "eval-app-id-clashes: Home Manager's activation does not print the shim's app index's warnings";
    assert lib.assertMsg (
      "${hmResolvedIndex}" == hmIndex hmResolved
    ) "eval-app-id-clashes: the test's Home Manager index is not the module's";
    evalCheck "eval-app-id-clashes" notClashes.distinct.config.system.build.toplevel.drvPath;

  app-id-clashes =
    pkgs.runCommand "flatnix-app-id-clashes"
      {
        sysIndex = indexOf sysResolved;
        sysWarnings = (indexOf sysResolved).warnings;
        userIndex = indexOf userResolved;
        userWarnings = (indexOf userResolved).warnings;
        hmIndex = hmResolvedIndex;
        hmWarnings = hmResolvedIndex.warnings;
        sysFixedIndex = indexOf sysFixed;
        sysFixedWarnings = (indexOf sysFixed).warnings;
        nativeBuildInputs = [ pkgs.python3 ];
      }
      ''
        for f in "$sysWarnings" "$userWarnings" "$hmWarnings"; do
          cat "$f"
          grep -qF 'warning: flatnix: the app ID io.example.fakefox belongs to more than one installed package' "$f"
          grep -qF 'fakefox-1.0 (security.flatnix.apps.fakefox)' "$f"
          grep -qF 'fakefox-esr-1.0 (security.flatnix.apps.fakefox-esr)' "$f"
          grep -qF ${lib.escapeShellArg fixLine} "$f"
          grep -qF 'flatnix 0.4 refuses this: the configuration will not build.' "$f"
        done
        grep -qF 'in environment.systemPackages:' "$sysWarnings"
        grep -qF 'in the packages of user alice:' "$userWarnings"
        grep -qF 'in home.packages:' "$hmWarnings"
        test ! -s "$sysFixedWarnings"
        python3 -I - "$sysIndex" "$userIndex" "$hmIndex" <<'PY'
        import json, sys
        s, u, h = (json.load(open(f)) for f in sys.argv[1:])
        assert "io.example.fakefox" in s["apps"] and s["apps"]["io.example.fakefox"] is None, s
        assert u["users"]["alice"]["io.example.fakefox"] is None, u
        assert h["apps"]["io.example.fakefox"] is None, h
        PY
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
            return subprocess.run([sys.executable, "-I", sys.argv[1], "attrs.json", "idx.json", "w.txt"], capture_output=True, text=True)
        # not a conflict: the app with a launcher entry for it, the same file
        # through an aggregate
        r = run([c, launcher, os.path.join(store, "hash6-env")])
        assert r.returncode == 0, r.stderr
        assert json.load(open("idx.json"))["apps"]["org.c.C"] == os.path.join(c, "share/flatnix/org.c.C.profile.json")
        # one package name twice: keep one, no appId line
        r = run([a, b], {a: {"name": "app-1.0", "pname": "app"}, b: {"name": "app-2.0", "pname": "app"}})
        # a warning in 0.3.x: the index builds, the app ID is null, the
        # warnings file holds what stderr says
        assert r.returncode == 0, r
        assert json.load(open("idx.json"))["apps"] == {"org.a.App": None}, open("idx.json").read()
        assert open("w.txt").read() == r.stderr and r.stderr.startswith("warning: flatnix: "), r.stderr
        assert "the app ID org.a.App belongs to more than one installed package in the list:" in r.stderr, r.stderr
        assert "  app-1.0 (security.flatnix.apps.app)\n  app-2.0 (security.flatnix.apps.app)" in r.stderr, r.stderr
        assert "Keep one of them.\nPackages with one package name (app) share security.flatnix.apps.app." in r.stderr, r.stderr
        assert '(<package> // { pname = "app-<variant>"; }), and set security.flatnix.apps."app-<variant>".appId = "org.a.App.<variant>";' in r.stderr, r.stderr
        # one name twice (one app listed twice), a keyword as a name
        r = run([a, b], {a: {"name": "app-1.0", "pname": "app"}, b: {"name": "app-1.0", "pname": "app"}})
        assert r.returncode == 0 and r.stderr.count("  app-1.0 (security.flatnix.apps.app)") == 2, r.stderr
        assert "usually one app listed twice" in r.stderr, r.stderr
        r = run([c, d], {c: {"name": "with-1.0", "pname": "with"}, d: {"name": "other-1.0", "pname": "other"}})
        assert '  with-1.0 (security.flatnix.apps."with")' in r.stderr, r.stderr
        # every section's conflicts at once, each named by the package
        # that brought it (not an aggregate that links it too)
        json.dump({"flatnix": {"storeDir": store, "apps": [a, b], "users": {"u": [os.path.join(store, "hash6-env"), c, d]}, "packages": {}}}, open("attrs.json", "w"))
        r = subprocess.run([sys.executable, "-I", sys.argv[1], "attrs.json", "idx.json"], capture_output=True, text=True)
        assert r.returncode == 0 and "org.a.App belongs" in r.stderr and "org.c.C belongs" in r.stderr, r.stderr
        assert "  c.d-1.0\n" in r.stderr and "env" not in r.stderr, r.stderr
        # a name that needs quotes, one from the store path only (no appId
        # line without a package name)
        r = run([c, d], {c: {"name": "c.d-1.0", "pname": "c.d"}})
        assert r.returncode == 0, r
        assert '  c.d-1.0 (security.flatnix.apps."c.d")' in r.stderr and "  other-1.0\n" in r.stderr, r.stderr
        assert "Keep one of them, or give the others an app ID of their own (security.flatnix.apps.<name>.appId)." in r.stderr, r.stderr
        r = run([c, d], {c: {"name": "c.d-1.0", "pname": "c.d"}, d: {"name": "other-1.0", "pname": "other"}})
        assert 'security.flatnix.apps.other.appId = "org.c.C.other";' in r.stderr, r.stderr
        assert 'apps."c.d".appId' not in r.stderr, r.stderr
        PY
        touch $out
      '';
}
