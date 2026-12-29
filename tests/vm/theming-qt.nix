# SPDX-License-Identifier: GPL-3.0-or-later
#
# vm-theming-qt: host theming for Qt (security.flatnix.hostTheming,
# architecture.md 6.13). alice's profile has qt5ct and qt6ct, the system
# profile the Kvantum style plugins and, ahead of them, a qt6ct plugin whose
# metadata says it was built for another Qt 6 minor (it must be skipped).
#   * qt5ct: ~/.config/qt5ct/qt5ct.conf (a real file, as qt5ct writes it)
#     selects a colour scheme in ~/.config/qt5ct/colors (window #00ffff);
#     ~/.config/qt6ct/qt6ct.conf (a Home Manager-style link into the store)
#     selects a scheme in the store (window #ffff00);
#   * Kvantum: ~/.config/Kvantum/kvantum.kvconfig selects FlatnixKv, a user
#     theme in ~/.config/Kvantum (window #ff8000), then FlatnixKvProfile, a
#     theme in alice's profile (share/Kvantum; window #8000ff; Qt 6 only:
#     Kvantum's Qt 5 build in nixpkgs does not search $XDG_DATA_DIRS, on the
#     host either);
#   * pixels (grim screenshots of headless sway): a sandboxed Qt 5 and a
#     sandboxed Qt 6 app (PyQt) with QT_QPA_PLATFORMTHEME=qt5ct get the
#     qt5ct/qt6ct scheme, with QT_STYLE_OVERRIDE=kvantum the Kvantum theme;
#     with options.hostTheming = false the default palette; with no
#     platform theme, the Qt 6 app follows the Settings portal's
#     color-scheme (prefer-dark);
#     with style=kvantum in qt5ct.conf, the Qt 5 app gets the Kvantum style
#     (a value of the platform theme's configuration that is a style key);
#   * the plugins come from the profiles' store paths (never the profiles),
#     the mismatched plugin is skipped with a debug line, the dry run obeys
#     the common bwrap invariants with the plugins' closures added.
{
  pkgs,
  flatnixModule,
  common,
  preconditionsOnly ? false,
  ...
}:

let
  inherit (pkgs) lib;

  # A wrapped GUI app (desktop entry, strict profile): qtthemeapp.py with
  # PyQt; wrapQtApp puts the app's own Qt plugins (wayland) on
  # QT_PLUGIN_PATH.
  mkQtApp =
    {
      pname,
      qt,
      pyqt,
      major,
    }:
    let
      py = pkgs.python3.withPackages (_: [ pyqt ]);
    in
    pkgs.stdenv.mkDerivation {
      inherit pname;
      version = "1.0";
      dontUnpack = true;
      nativeBuildInputs = [ qt.wrapQtAppsHook ];
      buildInputs = [
        qt.qtbase
        qt.qtwayland
      ];
      installPhase = ''
        mkdir -p $out/bin $out/share/applications
        printf '#!%s\nexec %s -I %s %s "$@"\n' ${pkgs.runtimeShell} ${py}/bin/python3 ${./qtthemeapp.py} ${major} \
          > $out/bin/${pname}
        chmod +x $out/bin/${pname}
        printf '[Desktop Entry]\nType=Application\nName=%s\nExec=%s\n' ${pname} ${pname} \
          > $out/share/applications/${pname}.desktop
      '';
      postFixup = ''
        wrapQtApp $out/bin/${pname}
      '';
    };

  qt5App = mkQtApp {
    pname = "flatnix-vmtest-qt5";
    qt = pkgs.libsForQt5;
    pyqt = pkgs.python3Packages.pyqt5;
    major = "5";
  };
  qt6App = mkQtApp {
    pname = "flatnix-vmtest-qt6";
    qt = pkgs.qt6Packages;
    pyqt = pkgs.python3Packages.pyqt6;
    major = "6";
  };

  # qt5ct colour scheme (QPalette roles in order; Button, Base, Window and
  # AlternateBase set to `c`).
  scheme =
    c:
    let
      airy = [
        "#ff000000"
        "#ffdcdcdc"
        "#ffdcdcdc"
        "#ff5e5c5b"
        "#ff646464"
        "#ffe1e1e1"
        "#ff000000"
        "#ff0a0a0a"
        "#ff0a0a0a"
        "#ffc8c8c8"
        "#ffffffff"
        "#ffe7e4e0"
        "#ff0986d3"
        "#ff0a0a0a"
        "#ff0986d3"
        "#ffa70b06"
        "#ff5c5b5a"
        "#ffffffff"
        "#ff646464"
        "#ff050505"
        "#80000000"
      ];
      row = lib.concatStringsSep ", " (
        lib.imap0 (
          i: d:
          if
            lib.elem i [
              1
              9
              10
              16
            ]
          then
            "#ff${c}"
          else
            d
        ) airy
      );
    in
    ''
      [ColorScheme]
      active_colors=${row}
      disabled_colors=${row}
      inactive_colors=${row}
    '';
  qt5Window = "00ffff";
  qt6Window = "ffff00";
  kvWindow = "ff8000";
  qt5Scheme = pkgs.writeText "FlatnixVm.conf" (scheme qt5Window);
  qt6Scheme = pkgs.writeText "FlatnixVmStore.conf" (scheme qt6Window);
  qt6Conf = pkgs.writeText "hm_qt6ct.conf" ''
    [Appearance]
    color_scheme_path=${qt6Scheme}
    custom_palette=true
    style=Fusion
  '';

  kvantum6 = pkgs.qt6Packages.qtstyleplugin-kvantum;
  kvProfileWindow = "8000ff";
  # A Kvantum theme `name` (KvFlat with another window colour) in
  # share/Kvantum/<name>.
  mkKvTheme =
    name: colour:
    pkgs.runCommand "flatnix-vmtest-kvtheme-${name}" { } ''
      d=$out/share/Kvantum/${name}
      mkdir -p $d
      cp ${kvantum6}/share/Kvantum/KvFlat/KvFlat.svg $d/${name}.svg
      sed 's/^window.color=.*/window.color=#${colour}/' \
        ${kvantum6}/share/Kvantum/KvFlat/KvFlat.kvconfig > $d/${name}.kvconfig
      grep -q '^window.color=#${colour}$' $d/${name}.kvconfig
    '';
  kvUserTheme = mkKvTheme "FlatnixKv" kvWindow;
  kvTheme = mkKvTheme "FlatnixKvProfile" kvProfileWindow;

  # qt6ct's platform theme plugin with the Qt minor in its metadata changed:
  # a plugin built for another Qt 6 must be skipped, not loaded.
  qt6ct = pkgs.qt6Packages.qt6ct;
  qt6Minor = lib.toInt (lib.versions.minor pkgs.qt6Packages.qtbase.version);
  mismatched =
    pkgs.runCommand "flatnix-vmtest-qt6ct-mismatch" { nativeBuildInputs = [ pkgs.python3 ]; }
      ''
        d=$out/${pkgs.qt6Packages.qtbase.qtPluginPrefix}/platformthemes
        mkdir -p $d
        python3 - ${qt6ct}/${pkgs.qt6Packages.qtbase.qtPluginPrefix}/platformthemes/libqt6ct.so $d/libqt6ct.so <<'EOF'
        import sys
        d = bytearray(open(sys.argv[1], "rb").read())
        i = d.index(b"qt-project!\0") + 12
        assert d[i + 1] == 6 and d[i + 2] == ${toString qt6Minor}, d[i:i + 4]
        d[i + 2] = ${toString (qt6Minor - 1)}
        open(sys.argv[2], "wb").write(d)
        EOF
      '';

  apps = {
    flatnix-vmtest-qt5.environment.QT_QPA_PLATFORM = "wayland";
    flatnix-vmtest-qt6.environment.QT_QPA_PLATFORM = "wayland";
  };
in
{
  name = "flatnix-theming-qt";

  nodes.machine =
    { ... }:
    {
      imports = [
        flatnixModule
        common.sessionModule
      ];
      virtualisation.memorySize = lib.mkForce 3072;
      security.flatnix = {
        enable = true;
        inherit apps;
      };
      environment.systemPackages = [
        qt5App
        qt6App
        pkgs.grim
        mismatched
        pkgs.libsForQt5.qtstyleplugin-kvantum
        kvantum6
      ];
      users.users.${common.user}.packages = [
        pkgs.libsForQt5.qt5ct
        qt6ct
        kvTheme
      ];
      # Kvantum themes of packages (Home Manager profiles link all of share/)
      environment.pathsToLink = [ "/share/Kvantum" ];
      programs.dconf.enable = true;
    };

  testScript =
    { nodes, ... }:
    common.prelude (
      {
        inherit
          preconditionsOnly
          qt5Window
          qt6Window
          kvWindow
          kvProfileWindow
          ;
        kvUserTheme = "${kvUserTheme}";
        qt5Scheme = "${qt5Scheme}";
        qt6Scheme = "${qt6Scheme}";
        qt6Conf = "${qt6Conf}";
        qt5ct = "${pkgs.libsForQt5.qt5ct}";
        qt6ct = "${qt6ct}";
        kvantum5 = "${pkgs.libsForQt5.qtstyleplugin-kvantum}";
        kvantum6 = "${kvantum6}";
        mismatched = "${mismatched}";
        grim = "${pkgs.grim}/bin/grim";
        swaymsg = "${pkgs.sway}/bin/swaymsg";
        pixels = "${./pixels.py}";
        nixStore = "${pkgs.nix}/bin/nix-store";
        dconf = "${pkgs.dconf}/bin/dconf";
      }
      // common.nodeCfg nodes
    )
    + ''
      SW = "/run/current-system/sw/bin"
      QT5_BIN = f"{SW}/flatnix-vmtest-qt5"
      QT6_BIN = f"{SW}/flatnix-vmtest-qt6"
      CFGDIR = f"{HOME}/.config"


      def close(c: list[int], want: tuple[int, int, int], tol: int = 3) -> bool:
          return all(abs(a - b) <= tol for a, b in zip(c, want))


      def hexcolor(s: str) -> tuple[int, int, int]:
          s = s.lstrip("#")
          return (int(s[0:2], 16), int(s[2:4], 16), int(s[4:6], 16))


      def variant(prof_path: str, name: str, on: bool) -> str:
          out = f"/tmp/theming-{name}.profile.json"
          sh(
              f"{CFG['python']} -I -c 'import json,sys; p=json.load(open(sys.argv[1])); "
              f"p[\"options\"][\"hostTheming\"]={on}; json.dump(p,open(sys.argv[2],\"w\"))' "
              f"{prof_path} {out} && chmod 0644 {out}"
          )
          return out


      def find_view(title: str) -> dict[str, Any] | None:
          tree = json.loads(alice(f"{CFG['swaymsg']} -t get_tree -r"))
          stack = [tree]
          while stack:
              n = stack.pop()
              if n.get("pid") and n.get("name") == title:
                  return n
              stack.extend(n.get("nodes", []) + n.get("floating_nodes", []))
          return None


      def window_colour(cmd: str, title: str, label: str) -> dict[str, Any]:
          """Start `cmd` (a window titled `title`), screenshot it, return the
          most frequent colour of a band in the lower part of its window
          (the widget background: the palette's Window colour) and the
          app's JSON report."""
          machine.succeed(as_alice(f"FLATNIX_DEBUG=1 {cmd} >/tmp/{label}.log 2>/tmp/{label}.err &"))  # noqa: F821
          try:
              machine.wait_until_succeeds(  # noqa: F821
                  as_alice(f"{CFG['swaymsg']} -t get_tree -r | grep -q '\"name\": \"{title}\"'"), timeout=120
              )
          except Exception:
              machine.log(sh(f"cat /tmp/{label}.err"))  # noqa: F821
              raise
          machine.wait_until_succeeds(f"grep -q '^{{' /tmp/{label}.log", timeout=60)  # noqa: F821
          # grab every 0.5 s until two grabs in a row agree on the band's
          # colour and place (the window has settled), at most 30 s
          import time

          deadline = time.monotonic() + 30
          prev = None
          while True:
              v = find_view(title)
              check(v is not None, f"no view {title}")
              assert v is not None
              r, w = v["rect"], v["window_rect"]
              x0, y0, width, height = r["x"] + w["x"], r["y"] + w["y"], w["width"], w["height"]
              shot = f"/tmp/{label}.ppm"
              alice(f"{CFG['grim']} -t ppm {shot}")
              res = json.loads(
                  sh(f"{CFG['python']} -I {CFG['pixels']} {shot} {x0 + width // 12} {y0 + (height * 3) // 4} {width // 3} 24")
              )
              key = (res["hex"], x0, y0, width, height)
              if key == prev or time.monotonic() >= deadline:
                  break
              prev = key
              time.sleep(0.5)  # sleep-ok: the poll interval between two screenshots
          res["app"] = json.loads(next(ln for ln in sh(f"cat /tmp/{label}.log").splitlines() if ln.startswith("{")))
          res["err"] = sh(f"cat /tmp/{label}.err")
          machine.copy_from_machine(shot, "")  # noqa: F821
          sh("pkill -f '[q]tthemeapp[.]py' || true")
          machine.wait_until_succeeds(  # noqa: F821
              as_alice(no_match(f"{CFG['swaymsg']} -t get_tree -r", f'"name": "{title}"', fixed=True)), timeout=30
          )
          a = res["app"]
          machine.log(  # noqa: F821
              f"{label}: window {res['hex']} ({res['share']:.0%} of the band), top {res['top'][:2]}; "
              f"Qt {a['qt']} style {a['style']} palette {a['palette']} scheme {a.get('colorScheme')} "
              f"plugins {a['plugins']} QT_PLUGIN_PATH {a['env']['QT_PLUGIN_PATH']}"
          )
          return res


      with subtest("session preconditions (sway, portal, host services)"):
          start_session()

      if not CFG["preconditionsOnly"]:
          run5, prof5_path, orig5 = wrapper_script(QT5_BIN)
          run6, prof6_path, orig6 = wrapper_script(QT6_BIN)
          prof5, prof6 = read_json(prof5_path), read_json(prof6_path)
          APP5, APP6 = prof5["appId"], prof6["appId"]
          check(prof5["options"]["hostTheming"] is True and prof6["options"]["hostTheming"] is True, "hostTheming not on by default")

          with subtest("host configuration (qt5ct, qt6ct, Kvantum)"):
              alice(
                  f"mkdir -p {CFGDIR}/qt5ct/colors {CFGDIR}/qt6ct {CFGDIR}/Kvantum && "
                  f"cp {CFG['qt5Scheme']} {CFGDIR}/qt5ct/colors/FlatnixVm.conf && "
                  f"printf '[Appearance]\\ncolor_scheme_path={CFGDIR}/qt5ct/colors/FlatnixVm.conf\\ncustom_palette=true\\nstyle=Fusion\\n' "
                  f"> {CFGDIR}/qt5ct/qt5ct.conf && "
                  f"ln -sfn {CFG['qt6Conf']} {CFGDIR}/qt6ct/qt6ct.conf && "
                  f"cp -r {CFG['kvUserTheme']}/share/Kvantum/FlatnixKv {CFGDIR}/Kvantum/ && chmod -R u+w {CFGDIR}/Kvantum && "
                  f"printf '[General]\\ntheme=FlatnixKv\\n' > {CFGDIR}/Kvantum/kvantum.kvconfig"
              )
              prof = sh(f"readlink -f /etc/profiles/per-user/{CFG['user']}").strip()
              check(sh(f"ls {prof}/share/Kvantum").split() == ["FlatnixKvProfile"], "FlatnixKvProfile not in alice's profile")
              sh("ls /run/current-system/sw/lib/qt-6/plugins/platformthemes/libqt6ct.so")

          with subtest("qt5ct / qt6ct colour schemes (QT_QPA_PLATFORMTHEME=qt5ct)"):
              r5 = window_colour(f"QT_QPA_PLATFORMTHEME=qt5ct {QT5_BIN}", "flatnix-theming-qt5", "qt5-qt5ct")
              a5 = r5["app"]
              check(any(p.startswith(CFG["qt5ct"]) and "platformthemes/libqt5ct.so" in p for p in a5["plugins"]), f"qt5ct plugin not loaded: {a5['plugins']}")
              check(a5["palette"]["window"] == f"#{CFG['qt5Window']}", f"Qt 5 palette {a5['palette']}")
              check(close(r5["mode"], hexcolor(CFG["qt5Window"])), f"Qt 5 window {r5['hex']}, expected #{CFG['qt5Window']}: {r5}")
              conf = a5["conf"]["qt5ct"] or ""
              check(f"color_scheme_path={HOME}/.var/app/{APP5}/config/qt5ct/colors/FlatnixVm.conf" in conf, f"qt5ct.conf not rewritten: {conf}")

              r6 = window_colour(f"QT_QPA_PLATFORMTHEME=qt5ct {QT6_BIN}", "flatnix-theming-qt6", "qt6-qt5ct")
              a6 = r6["app"]
              check(any(p.startswith(CFG["qt6ct"]) and "platformthemes/libqt6ct.so" in p for p in a6["plugins"]), f"qt6ct plugin not loaded: {a6['plugins']}")
              check(not any(p.startswith(CFG["mismatched"]) for p in a6["plugins"]), "the mismatched plugin was loaded")
              check(a6["palette"]["window"] == f"#{CFG['qt6Window']}", f"Qt 6 palette {a6['palette']}")
              check(close(r6["mode"], hexcolor(CFG["qt6Window"])), f"Qt 6 window {r6['hex']}, expected #{CFG['qt6Window']}: {r6}")
              check("skipped: built for Qt 6." in r6["err"] and CFG["mismatched"] in r6["err"], f"no debug line for the mismatched plugin:\n{r6['err'][-3000:]}")
              check(a6["env"]["QT_PLUGIN_PATH"].split(":")[-1] == "/run/host/qt-plugins/6", f"QT_PLUGIN_PATH {a6['env']['QT_PLUGIN_PATH']}")

          with subtest("Kvantum (QT_STYLE_OVERRIDE=kvantum): a theme in ~/.config/Kvantum"):
              for bin_, title, major, kv in ((QT5_BIN, "flatnix-theming-qt5", "5", CFG["kvantum5"]), (QT6_BIN, "flatnix-theming-qt6", "6", CFG["kvantum6"])):
                  r = window_colour(f"QT_STYLE_OVERRIDE=kvantum {bin_}", title, f"qt{major}-kvantum")
                  a = r["app"]
                  check(a["style"].lower() == "kvantum", f"Qt {major} style {a['style']}")
                  check(any(p.startswith(kv) for p in a["plugins"]), f"Kvantum plugin not loaded: {a['plugins']}")
                  check(
                      a["palette"]["window"] == f"#{CFG['kvWindow']}",
                      f"Qt {major} Kvantum palette {a['palette']}; Kvantum {a['kvantum']}; XDG_DATA_DIRS {a['env']['XDG_DATA_DIRS']}\n{r['err'][-4000:]}",
                  )
                  check(close(r["mode"], hexcolor(CFG["kvWindow"])), f"Qt {major} Kvantum window {r['hex']}, expected #{CFG['kvWindow']}: {r}")

          with subtest("Kvantum: a theme of the user's profile (share/Kvantum, Qt 6)"):
              alice(f"printf '[General]\\ntheme=FlatnixKvProfile\\n' > {CFGDIR}/Kvantum/kvantum.kvconfig")
              r = window_colour(f"QT_STYLE_OVERRIDE=kvantum {QT6_BIN}", "flatnix-theming-qt6", "qt6-kvantum-profile")
              a = r["app"]
              check(re.search(r"/run/host/profile-share/\d+$", " ".join(d for d, t in a["kvantum"]["themes"].items() if "FlatnixKvProfile" in t)) is not None, f"profile theme not on XDG_DATA_DIRS: {a['kvantum']}")
              check(a["palette"]["window"] == f"#{CFG['kvProfileWindow']}", f"Qt 6 Kvantum palette {a['palette']}; Kvantum {a['kvantum']}")
              check(close(r["mode"], hexcolor(CFG["kvProfileWindow"])), f"Qt 6 Kvantum window {r['hex']}, expected #{CFG['kvProfileWindow']}: {r}")
              alice(f"printf '[General]\\ntheme=FlatnixKv\\n' > {CFGDIR}/Kvantum/kvantum.kvconfig")

          with subtest("a style named by the platform theme's configuration (qt5ct.conf style=kvantum)"):
              conf5 = f"{CFGDIR}/qt5ct/qt5ct.conf"
              alice(f"cp {conf5} {conf5}.orig && sed -i 's/^style=.*/style=kvantum/; s/^custom_palette=.*/custom_palette=false/' {conf5}")
              r = window_colour(f"QT_QPA_PLATFORMTHEME=qt5ct {QT5_BIN}", "flatnix-theming-qt5", "qt5-qt5ct-kvantum")
              a = r["app"]
              check(any(p.startswith(CFG["kvantum5"]) for p in a["plugins"]), f"Kvantum plugin not loaded via qt5ct.conf: {a['plugins']}")
              # qt5ct's proxy style wraps the style it names: the app reports the
              # proxy, the palette and the pixels are Kvantum's
              check(a["palette"]["window"] == f"#{CFG['kvWindow']}", f"Qt 5 palette {a['palette']} with qt5ct.conf style=kvantum")
              check(close(r["mode"], hexcolor(CFG["kvWindow"])), f"Qt 5 window {r['hex']} with qt5ct.conf style=kvantum: {r}")
              alice(f"mv {conf5}.orig {conf5}")

          with subtest("hostTheming = false: the default palette"):
              for run, prof_path, orig, title, major, want in (
                  (run5, prof5_path, orig5, "flatnix-theming-qt5", "5", CFG["qt5Window"]),
                  (run6, prof6_path, orig6, "flatnix-theming-qt6", "6", CFG["qt6Window"]),
              ):
                  off = variant(prof_path, f"qt{major}-off", False)
                  r = window_colour(f"QT_QPA_PLATFORMTHEME=qt5ct {run} --profile {off} -- {orig}", title, f"qt{major}-off")
                  a = r["app"]
                  check(a["plugins"] == [] or not any("ct.so" in p for p in a["plugins"]), f"qtct loaded with hostTheming off: {a['plugins']}")
                  check(not close(r["mode"], hexcolor(want), 40), f"Qt {major} window has the scheme colour with hostTheming off: {r}")
                  check(min(r["mode"]) >= 0xD0, f"Qt {major} window with hostTheming off is not the light default: {r}")
                  check(a["env"]["QT_PLUGIN_PATH"] is None or "/run/host/qt-plugins" not in a["env"]["QT_PLUGIN_PATH"], f"QT_PLUGIN_PATH {a['env']['QT_PLUGIN_PATH']}")

          with subtest("dry run: bwrap invariants with the plugins' closures"):
              file_roots = set(sh(
                  f"{CFG['hostcheck']} store-roots /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/ca-bundle.crt "
                  "/etc/pki/tls/certs/ca-bundle.crt /etc/zoneinfo /etc/fonts /etc/asound.conf /etc/alsa/conf.d"
              ).split())
              # paths in a plugin's configuration that lead
              # to the system, its profile or /etc tree bring none of them in
              alice(
                  f"printf '[Paths]\\nsystem=/run/current-system/nixos-version\\nsw=/run/current-system/sw/share\\n"
                  f"etc=/etc/static/xdg\\nprofile=/etc/profiles/per-user/alice/share\\n' > {CFGDIR}/qt5ct/flatnix-f3.conf"
              )
              argv = alice(f"QT_QPA_PLATFORMTHEME=qt5ct QT_STYLE_OVERRIDE=kvantum {run6} --profile {prof6_path} --print-bwrap-args").splitlines()[1:]
              alice(f"rm {CFGDIR}/qt5ct/flatnix-f3.conf")
              # the scheme is only referenced by the test script: not registered in
              # the VM's store database, the launcher binds it alone
              plugin_closures = set(sh(f"{CFG['nixStore']} -qR {CFG['qt6ct']} {CFG['kvantum6']}").split()) | {CFG["qt6Scheme"]}
              check_bwrap_argv(argv, APP6, allowed_store_paths(prof6) | plugin_closures, file_roots, forbidden_store_roots(), prof6["permissions"]["context"])
              ops, _ = parse_bwrap_argv(argv)
              links = {a[1]: a[0] for o, a in ops if o == "--symlink" and a[1].startswith("/run/host/qt-plugins/")}
              machine.log(f"Qt plugin links: {links}")  # noqa: F821
              check(links.get("/run/host/qt-plugins/6/platformthemes/libqt6ct.so", "").startswith(CFG["qt6ct"]), f"qt6ct link {links}")
              check(links.get("/run/host/qt-plugins/6/styles/libqt6ct-style.so", "").startswith(CFG["qt6ct"]), f"qt6ct style link {links}")
              check(links.get("/run/host/qt-plugins/6/styles/libkvantum.so", "").startswith(CFG["kvantum6"]), f"kvantum link {links}")
              check(not any(t.startswith(CFG["mismatched"]) for t in links.values()), f"mismatched plugin linked: {links}")
              check(not any("/qt-plugins/5/" in d for d in links), f"Qt 5 plugins for a Qt 6 app: {links}")
              binds = {a[0] for o, a in ops if o == "--ro-bind" and a[0] == a[1] and a[0].startswith("/nix/store/")}
              check(store_root(CFG["qt6ct"]) in binds and store_root(CFG["qt6Scheme"]) in binds, "plugin / scheme store path not bound")
              check(not (forbidden_store_roots() & {store_root(b) for b in binds}), "a profile is bound under /nix/store")
              check(
                  any(o == "--ro-bind-fd" and a[1].endswith("/config/qt5ct/flatnix-f3.conf") for o, a in ops),
                  "the F3 configuration file is not in the sandbox (bound by fd)",
              )
              system_root = store_root(sh("readlink -f /run/current-system").strip())
              check(system_root not in {store_root(b) for b in binds}, "the system toplevel is bound")

          with subtest("the app's own environment selects no plugin and no directory"):
              # keys only the app's [Environment] names
              # (its metadata) select nothing; only the host's selection counts
              alice(f"mkdir -p {CFGDIR}/flatnixsecret && echo token > {CFGDIR}/flatnixsecret/hosts.yml")
              envp = "/tmp/theming-appenv.profile.json"
              sh(
                  f"{CFG['python']} -I -c 'import json,sys; p=json.load(open(sys.argv[1])); "
                  "p[\"permissions\"][\"environment\"]={\"QT_STYLE_OVERRIDE\": \"flatnixsecret;kvantum\", \"QT_QPA_PLATFORMTHEME\": \"flatnixsecret\"}; "
                  f"json.dump(p,open(sys.argv[2],\"w\"))' {prof6_path} {envp} && chmod 0644 {envp}"
              )
              argv = alice(f"env -u QT_QPA_PLATFORMTHEME -u QT_STYLE_OVERRIDE {run6} --profile {envp} --print-bwrap-args").splitlines()[1:]
              ops, _ = parse_bwrap_argv(argv)
              envs = {a[0]: a[1] for o, a in ops if o == "--setenv"}
              check(envs.get("QT_STYLE_OVERRIDE") == "flatnixsecret;kvantum", f"the app's own value not set: {envs.get('QT_STYLE_OVERRIDE')}")
              mounts = [(o, a) for o, a in ops if o != "--setenv" and any("flatnixsecret" in x for x in a)]
              check(mounts == [], f"~/.config/flatnixsecret mounted for the app's own QT_STYLE_OVERRIDE: {mounts}")
              links = [a for o, a in ops if o == "--symlink" and a[1].startswith("/run/host/qt-plugins/")]
              check(links == [], f"plugins selected by the app's own environment: {links}")
              # the host's selection, narrowed by the app's: kvantum stays
              argv = alice(f"env -u QT_QPA_PLATFORMTHEME QT_STYLE_OVERRIDE=kvantum {run6} --profile {envp} --print-bwrap-args").splitlines()[1:]
              ops, _ = parse_bwrap_argv(argv)
              links = {a[1] for o, a in ops if o == "--symlink" and a[1].startswith("/run/host/qt-plugins/")}
              check("/run/host/qt-plugins/6/styles/libkvantum.so" in links, f"host kvantum not kept: {links}")
              check(not any(o != "--setenv" and any("flatnixsecret" in x for x in a) for o, a in ops), "flatnixsecret mounted")

          with subtest("dark mode: a Qt 6 app without a platform theme follows the portal"):
              alice(f"{CFG['dconf']} write /org/gnome/desktop/interface/color-scheme \"'prefer-dark'\"")
              got = alice(
                  f"{CFG['gdbus']} call --session --dest org.freedesktop.portal.Desktop "
                  "--object-path /org/freedesktop/portal/desktop "
                  "--method org.freedesktop.portal.Settings.ReadOne org.freedesktop.appearance color-scheme"
              )
              machine.log(f"portal color-scheme: {got.strip()}")  # noqa: F821
              r = window_colour(QT6_BIN, "flatnix-theming-qt6", "qt6-dark")
              a = r["app"]
              check("Dark" in str(a.get("colorScheme")), f"Qt 6 colour scheme {a.get('colorScheme')}")
              check(max(r["mode"]) <= 0x60, f"Qt 6 window not dark with color-scheme prefer-dark: {r}")
              alice(f"{CFG['dconf']} reset /org/gnome/desktop/interface/color-scheme")
    '';
}
