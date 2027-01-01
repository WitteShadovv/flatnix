# SPDX-License-Identifier: GPL-3.0-or-later
#
# vm-theming: host theming (security.flatnix.hostTheming, architecture.md
# 6.13). alice's configuration is shaped like a Home Manager one: a GTK 3
# theme (adw-gtk3) in her per-user profile, selected in
# ~/.config/gtk-3.0/settings.ini (a link into the store) and in dconf;
# ~/.config/gtk-4.0/gtk.css (a link through a home-manager-files-style store
# tree) sets the libadwaita header bar and window colour to #ff00ff.
#   * pixels: a sandboxed libadwaita app's header bar is #ff00ff, a
#     sandboxed GTK 3 app's header bar has adw-gtk3-dark's
#     headerbar_bg_color (read from the theme's gtk.css); with the same
#     profiles and options.hostTheming = false both are the default
#     (light Adwaita) colours (grim screenshots of headless sway);
#   * what the sandbox sees: the profile's theme, a store-linked theme in
#     $XDG_DATA_HOME/themes, a real theme in ~/.themes, the cursor theme of
#     the profile and ~/.icons/default through XCURSOR_PATH, the host's
#     gtk-3.0/gtk-4.0 files over the app's own config dirs (read-only, no
#     bookmarks), kdeglobals through XDG_CONFIG_DIRS; never a link that
#     leads out of the store and the theme directories (~/.themes/Evil ->
#     ~/.ssh, gtk-4.0/colors.css -> ~/secret.txt); never qt5ct's directory,
#     since this app has no Qt, also with QT_QPA_PLATFORMTHEME=qt5ct;
#   * the host's ~/.var/app/<id> keeps the app's own files unchanged (only
#     the empty mount points are added);
#   * the dry run obeys the common bwrap invariants (theme binds are single
#     directories, never a profile);
#   * apps.<name>.hostTheming = false reaches the profile and the report.
{
  pkgs,
  flatnixModule,
  common,
  preconditionsOnly ? false,
  ...
}:

let
  py = pkgs.python3.withPackages (ps: [ ps.pygobject3 ]);

  # A wrapped GUI app (desktop entry, strict profile) running themeapp.py;
  # wrapGApps provides the typelibs.
  mkThemeApp =
    pname: modes:
    pkgs.stdenv.mkDerivation {
      inherit pname;
      version = "1.0";
      dontUnpack = true;
      nativeBuildInputs = [
        pkgs.wrapGAppsHook4
        pkgs.gobject-introspection
      ];
      buildInputs = [
        pkgs.gtk3
        pkgs.gtk4
        pkgs.libadwaita
      ];
      installPhase = ''
        mkdir -p $out/bin $out/share/applications
        ${lib.concatMapStrings (m: ''
          printf '#!%s\nexec %s -I %s %s "$@"\n' ${pkgs.runtimeShell} ${py}/bin/python3 ${./themeapp.py} ${m.mode} \
            > $out/bin/${m.bin}
          chmod +x $out/bin/${m.bin}
        '') modes}
        printf '[Desktop Entry]\nType=Application\nName=%s\nExec=%s\n' ${pname} ${pname} \
          > $out/share/applications/${pname}.desktop
      '';
    };
  inherit (pkgs) lib;

  gtk3App = mkThemeApp "flatnix-vmtest-gtk3" [
    {
      bin = "flatnix-vmtest-gtk3";
      mode = "gtk3";
    }
    {
      bin = "flatnix-vmtest-themecheck";
      mode = "check";
    }
  ];
  adwApp = mkThemeApp "flatnix-vmtest-adw" [
    {
      bin = "flatnix-vmtest-adw";
      mode = "adw";
    }
  ];

  # A cursor theme in the user's profile.
  cursorTheme = pkgs.runCommand "flatnix-vmtest-cursors" { } ''
    mkdir -p $out/share/icons/FlatnixVmCursors/cursors
    printf '[Icon Theme]\nName=FlatnixVmCursors\n' > $out/share/icons/FlatnixVmCursors/index.theme
    echo cursor > $out/share/icons/FlatnixVmCursors/cursors/left_ptr
  '';

  theme = "adw-gtk3-dark";
  gtk3Settings = pkgs.writeText "hm_gtk3settings.ini" ''
    [Settings]
    gtk-theme-name=${theme}
    gtk-cursor-theme-name=FlatnixVmCursors
  '';
  # libadwaita >= 1.6 reads the CSS variables, older versions and GTK 3
  # themes the named colours.
  gtk4Css = pkgs.writeText "hm_gtk4.css" ''
    @define-color headerbar_bg_color #ff00ff;
    @define-color window_bg_color #ff00ff;
    :root {
      --headerbar-bg-color: #ff00ff;
      --window-bg-color: #ff00ff;
    }
  '';
  # ~/.config/gtk-4.0/gtk.css -> <hm-files>/.config/gtk-4.0/gtk.css -> gtk4Css
  hmFiles = pkgs.runCommand "home-manager-files" { } ''
    mkdir -p $out/.config/gtk-4.0
    ln -s ${gtk4Css} $out/.config/gtk-4.0/gtk.css
  '';
  kdeglobals = pkgs.writeText "hm_kdeglobals" ''
    [General]
    ColorScheme=FlatnixVm
  '';

  apps = {
    flatnix-vmtest-adw.environment.GSK_RENDERER = "cairo";
    # the per-app switch (not used for pixels: its profile and the report)
    flatnix-vmtest-strict.hostTheming = false;
  };
in
{
  name = "flatnix-theming";

  nodes.machine =
    { ... }:
    {
      imports = [
        flatnixModule
        common.sessionModule
      ];
      security.flatnix = {
        enable = true;
        inherit apps;
      };
      environment.systemPackages = [
        gtk3App
        adwApp
        common.strictApp
        pkgs.grim
      ];
      users.users.${common.user}.packages = [
        pkgs.adw-gtk3
        cursorTheme
      ];
      # what Home Manager's gtk module also sets; GTK 3 on Wayland takes the
      # theme name from here (through the Settings portal in a sandbox)
      programs.dconf = {
        enable = true;
        profiles.user.databases = [
          {
            settings."org/gnome/desktop/interface" = {
              gtk-theme = theme;
              cursor-theme = "FlatnixVmCursors";
            };
          }
        ];
      };
    };

  testScript =
    { nodes, ... }:
    common.prelude (
      {
        inherit preconditionsOnly theme;
        adwGtk3 = "${pkgs.adw-gtk3}";
        cursorTheme = "${cursorTheme}";
        gtk3Settings = "${gtk3Settings}";
        gtk4Css = "${gtk4Css}";
        hmFiles = "${hmFiles}";
        kdeglobals = "${kdeglobals}";
        grim = "${pkgs.grim}/bin/grim";
        swaymsg = "${pkgs.sway}/bin/swaymsg";
        pixels = "${./pixels.py}";
        report = "${nodes.machine.system.build.flatnixReport}";
      }
      // common.nodeCfg nodes
    )
    + ''
      SW = "/run/current-system/sw/bin"
      GTK3_BIN = f"{SW}/flatnix-vmtest-gtk3"
      ADW_BIN = f"{SW}/flatnix-vmtest-adw"
      CHECK_BIN = f"{SW}/flatnix-vmtest-themecheck"
      CFGDIR = f"{HOME}/.config"
      MAGENTA = (0xFF, 0x00, 0xFF)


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


      def themecheck(cmd: str, label: str) -> dict[str, Any]:
          out = alice_run(cmd, f"/tmp/themecheck-{label}.err")
          return json.loads(out.strip().splitlines()[-1])


      def find_view(title: str) -> dict[str, Any] | None:
          tree = json.loads(alice(f"{CFG['swaymsg']} -t get_tree -r"))
          stack = [tree]
          while stack:
              n = stack.pop()
              if n.get("pid") and n.get("name") == title:
                  return n
              stack.extend(n.get("nodes", []) + n.get("floating_nodes", []))
          return None


      def header_colour(cmd: str, title: str, label: str) -> dict[str, Any]:
          """Start `cmd` (a window titled `title`), screenshot it, return the
          most frequent colour of a band at the top of its header bar."""
          machine.succeed(as_alice(f"{cmd} >/tmp/{label}.log 2>&1 &"))  # noqa: F821
          machine.wait_until_succeeds(  # noqa: F821
              as_alice(f"{CFG['swaymsg']} -t get_tree -r | grep -q '\"name\": \"{title}\"'"), timeout=90
          )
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
              x0, y0, width = r["x"] + w["x"], r["y"] + w["y"], w["width"]
              shot = f"/tmp/{label}.ppm"
              alice(f"{CFG['grim']} -t ppm {shot}")
              res = json.loads(
                  sh(f"{CFG['python']} -I {CFG['pixels']} {shot} {x0 + width // 12} {y0 + 6} {width // 4} 16")
              )
              key = (res["hex"], x0, y0, width)
              if key == prev or time.monotonic() >= deadline:
                  break
              prev = key
              time.sleep(0.5)  # sleep-ok: the poll interval between two screenshots
          res["view"] = {"rect": r, "window_rect": w, "focused": v.get("focused"), "app_id": v.get("app_id")}
          res["log"] = sh(f"cat /tmp/{label}.log")[-2000:]
          machine.copy_from_machine(shot, "")  # noqa: F821
          sh("pkill -f 'themeapp.py (gtk3|adw)' || true")
          machine.wait_until_succeeds(  # noqa: F821
              as_alice(no_match(f"{CFG['swaymsg']} -t get_tree -r", f'"name": "{title}"', fixed=True)), timeout=30
          )
          machine.log(f"{label}: header {res['hex']} ({res['share']:.0%} of the band), top {res['top']}; {res['view']}")  # noqa: F821
          return res


      with subtest("session preconditions (sway, portal, host services)"):
          start_session()

      if not CFG["preconditionsOnly"]:
          run, prof_path, orig = wrapper_script(GTK3_BIN)
          prof = read_json(prof_path)
          APP = prof["appId"]
          arun, aprof_path, aorig = wrapper_script(ADW_BIN)
          aprof = read_json(aprof_path)
          _, cprof_path, corig = wrapper_script(CHECK_BIN)
          check(cprof_path == prof_path, "themecheck is not in the GTK 3 app's group")
          app_dir = f"{HOME}/.var/app/{APP}"

          with subtest("profiles: hostTheming on by default, off per app"):
              check(prof["options"]["hostTheming"] is True, f"options {prof['options']}")
              check(aprof["options"]["hostTheming"] is True, f"options {aprof['options']}")
              _, sprof_path, _ = wrapper_script(f"{SW}/flatnix-vmtest-strict-check")
              sprof = read_json(sprof_path)
              check(sprof["options"]["hostTheming"] is False, f"apps.<n>.hostTheming = false not applied: {sprof['options']}")
              rep = sh(f"cat {CFG['report']}/report.txt")
              summary = report_entries(rep[rep.index("=== Host theming ==="):])
              on = next(ln for ln in summary if ln.strip().startswith("on:"))
              off = next(ln for ln in summary if ln.strip().startswith("off:"))
              check(APP in on and aprof["appId"] in on, f"report summary: {summary}")
              check(sprof["appId"] in off, f"report summary: {summary}")
              rj = json.loads(sh(f"cat {CFG['report']}/report.json"))
              flags = {g["appId"]: g.get("hostTheming") for p in rj["packages"] for g in p["groups"]}
              check(flags.get(sprof["appId"]) is False and flags.get(APP) is True, f"report.json hostTheming {flags}")

          with subtest("host configuration (Home Manager-like)"):
              alice(
                  f"mkdir -p {CFGDIR}/gtk-3.0 {CFGDIR}/gtk-4.0 {CFGDIR}/qt5ct {HOME}/.themes/FlatnixHomeTheme/gtk-3.0 "
                  f"{HOME}/.local/share/themes {HOME}/.icons/default && "
                  f"ln -sfn {CFG['gtk3Settings']} {CFGDIR}/gtk-3.0/settings.ini && "
                  f"echo 'file://{HOME}/private-bookmark' > {CFGDIR}/gtk-3.0/bookmarks && "
                  f"ln -sfn {CFG['hmFiles']}/.config/gtk-4.0/gtk.css {CFGDIR}/gtk-4.0/gtk.css && "
                  f"ln -sfn {HOME}/secret.txt {CFGDIR}/gtk-4.0/colors.css && "
                  f"ln -sfn {CFG['kdeglobals']} {CFGDIR}/kdeglobals && "
                  f"printf '[Appearance]\\nstyle=Fusion\\n' > {CFGDIR}/qt5ct/qt5ct.conf && "
                  f"echo '/* home theme */' > {HOME}/.themes/FlatnixHomeTheme/gtk-3.0/gtk.css && "
                  f"ln -sfn {HOME}/.ssh {HOME}/.themes/Evil && "
                  f"ln -sfn {CFG['adwGtk3']}/share/themes/adw-gtk3 {HOME}/.local/share/themes/StoreLinked && "
                  f"printf '[Icon Theme]\\nInherits=FlatnixVmCursors\\n' > {HOME}/.icons/default/index.theme && "
                  # the app's own GTK 3 settings, from before host theming
                  f"mkdir -p {app_dir}/config/gtk-3.0 && echo app-own > {app_dir}/config/gtk-3.0/settings.ini"
              )
              # GTK 3 on Wayland takes the theme name from the Settings portal
              got = alice(
                  f"{CFG['gdbus']} call --session --dest org.freedesktop.portal.Desktop "
                  "--object-path /org/freedesktop/portal/desktop "
                  "--method org.freedesktop.portal.Settings.ReadOne org.gnome.desktop.interface gtk-theme"
              )
              machine.log(f"portal gtk-theme: {got.strip()}")
              check(CFG["theme"] in got, f"the Settings portal does not report the theme: {got}")

          with subtest("what the sandbox sees (hostTheming on)"):
              res = themecheck(f"FLATNIX_DEBUG=1 {CHECK_BIN} --write", "on")
              machine.log(f"themes {res['themes']}; cursors {res['cursors']}; env {res['env']}")
              th = res["themes"]
              for n in (CFG["theme"], "StoreLinked", "FlatnixHomeTheme"):
                  check(n in th, f"theme {n} not found in the sandbox: {th}")
              check(res["theme_css"][CFG["theme"]] is True, "the profile theme has no gtk-3.0/gtk.css inside")
              check(th["FlatnixHomeTheme"].startswith("/run/host/user-home-share/themes/"), f"~/.themes at {th['FlatnixHomeTheme']}")
              check(th["StoreLinked"].startswith("/run/host/user-share/themes/"), f"$XDG_DATA_HOME/themes at {th['StoreLinked']}")
              check(re.match(r"/run/host/profile-share/\d+/themes/", th[CFG["theme"]]) is not None, f"profile theme at {th[CFG['theme']]}")
              check("Evil" not in th, "a ~/.themes link to ~/.ssh was mounted")
              check("FlatnixVmCursors" in res["cursors"], f"cursor theme not on XCURSOR_PATH: {res['cursors']}")
              check("Inherits=FlatnixVmCursors" in (res["cursor_default"] or ""), f"~/.icons/default: {res['cursor_default']}")
              g3, g4, qt = res["config"]["gtk-3.0"], res["config"]["gtk-4.0"], res["config"]["qt5ct"]
              check(g3["entries"] == ["settings.ini"], f"gtk-3.0 inside: {g3['entries']} (bookmarks must stay out)")
              check(f"gtk-theme-name={CFG['theme']}" in g3["files"]["settings.ini"], f"gtk-3.0/settings.ini inside: {g3['files']}")
              check(g4["entries"] == ["gtk.css"], f"gtk-4.0 inside: {g4['entries']} (colors.css -> ~/secret.txt must stay out)")
              check("#ff00ff" in g4["files"]["gtk.css"], f"gtk-4.0/gtk.css inside: {g4['files']}")
              check(g3["write"] == "EROFS" and g4["write"] == "EROFS", f"host config writable: {g3['write']} {g4['write']}")
              check(not qt["exists"], "qt5ct config mounted without QT_QPA_PLATFORMTHEME=qt5ct")
              check(res["kdeglobals"] is not None and "ColorScheme=FlatnixVm" in res["kdeglobals"], f"kdeglobals: {res['kdeglobals']}")
              check(res["env"]["XDG_CONFIG_DIRS"].split(":")[0] == "/run/host/user-config", f"XDG_CONFIG_DIRS {res['env']['XDG_CONFIG_DIRS']}")
              for s in (".ssh", "secret.txt", "private-bookmark", CFG["cursorTheme"] + "/share/icons "):
                  check(s not in res["mountinfo"], f"{s} in the sandbox's mountinfo")
              for leak in ("PRIVATE-KEY", "SECRET"):
                  check(leak not in json.dumps(res), f"{leak} visible in the sandbox")
              err = sh("cat /tmp/themecheck-on.err")
              check("host theming: on" in err, "no host theming debug line")
              check("not mounting" in err and "secret.txt" in err and ".ssh" in err, f"refusals not reported:\n{err[-3000:]}")

          with subtest("no Qt configuration for an app without Qt, whatever QT_QPA_PLATFORMTHEME says"):
              # directories are named by the keys of the Qt plugins chosen for
              # the app, never by a variable alone
              res = themecheck(f"QT_QPA_PLATFORMTHEME=qt5ct {CHECK_BIN}", "qt")
              qt = res["config"]["qt5ct"]
              check(not qt["exists"], f"qt5ct mounted for an app without Qt: {qt}")

          with subtest("the host's ~/.var/app is unchanged (only empty mount points)"):
              check(sh(f"cat {app_dir}/config/gtk-3.0/settings.ini").strip() == "app-own", "the app's own settings.ini changed")
              check(sh(f"ls -A {app_dir}/config/gtk-3.0").split() == ["settings.ini"], "files added to the app's gtk-3.0")
              check(sh(f"ls -A {app_dir}/config/gtk-4.0").strip() == "", "files added to the app's gtk-4.0")

          with subtest("what the sandbox sees (hostTheming off)"):
              off = variant(prof_path, "gtk3-off", False)
              res = themecheck(f"{run} --profile {off} -- {corig}", "off")
              th = res["themes"]
              for n in (CFG["theme"], "StoreLinked", "FlatnixHomeTheme"):
                  check(n not in th, f"theme {n} visible with hostTheming off: {th}")
              check(res["env"]["XCURSOR_PATH"] is None, "XCURSOR_PATH set with hostTheming off")
              g3 = res["config"]["gtk-3.0"]
              check(g3["files"].get("settings.ini", "").strip() == "app-own", f"the app's own gtk-3.0 not back: {g3}")
              check("gtk.css" not in res["config"]["gtk-4.0"].get("entries", []), "host gtk.css with hostTheming off")
              check(res["kdeglobals"] is None, "kdeglobals with hostTheming off")

          with subtest("dry run: bwrap invariants, single theme directories"):
              file_roots = set(sh(
                  f"{CFG['hostcheck']} store-roots /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/ca-bundle.crt "
                  "/etc/pki/tls/certs/ca-bundle.crt /etc/zoneinfo /etc/fonts /etc/asound.conf /etc/alsa/conf.d"
              ).split())
              argv = alice(f"{run} --profile {prof_path} --print-bwrap-args").splitlines()[1:]
              check_bwrap_argv(argv, APP, allowed_store_paths(prof), file_roots, forbidden_store_roots(), prof["permissions"]["context"])
              ops, _ = parse_bwrap_argv(argv)
              tb = [a for o, a in ops if o == "--ro-bind" and re.fullmatch(r"/run/host/profile-share/\d+/themes/[^/]+", a[1])]
              check(
                  any(a[0] == f"{CFG['adwGtk3']}/share/themes/{CFG['theme']}" for a in tb),
                  f"profile theme not bound from its package: {tb}",
              )
              cfg4 = [(o, a) for o, a in ops if any(x.endswith(f"/.var/app/{APP}/config/gtk-4.0") or f"/.var/app/{APP}/config/gtk-4.0/" in x for x in a)]
              check(
                  ("--ro-bind", [CFG["gtk4Css"], f"{app_dir}/config/gtk-4.0/gtk.css"]) in cfg4,
                  f"gtk.css not bound from its final store target: {cfg4}",
              )
              check(not any(CFG["hmFiles"] in x for _, a in ops for x in a), "the home-manager-files tree is bound")
              # theme and configuration entries from the
              # home are bound by fd (opened without following links), never
              # by a path bwrap would resolve again
              def theming_dest(d: str) -> bool:
                  return (
                      d.startswith(("/run/host/user-home-share/", "/run/host/user-config/", f"{app_dir}/config/gtk-"))
                      or re.fullmatch(r"/run/host/user-share/(?!icons$)[^/]+/.+", d) is not None
                  )
              by_path = [a for o, a in ops if o == "--ro-bind" and theming_dest(a[1]) and not a[0].startswith("/nix/store/")]
              check(by_path == [], f"theming entries bound by path: {by_path}")
              home_theme = f"{HOME}/.themes/FlatnixHomeTheme"
              check(
                  ("--ro-bind-fd", [f"{{fd:theme:{home_theme}}}", "/run/host/user-home-share/themes/FlatnixHomeTheme"]) in ops,
                  f"~/.themes entry not bound by fd: {[(o, a) for o, a in ops if o == '--ro-bind-fd']}",
              )
              argv_off = alice(f"{run} --profile {variant(prof_path, 'gtk3-off', False)} --print-bwrap-args").splitlines()[1:]
              ops_off, _ = parse_bwrap_argv(argv_off)
              bad = [(o, a) for o, a in ops_off if any("/themes/" in x or "/config/gtk-" in x or "user-config" in x for x in a)]
              check(bad == [], f"host theming mounts with hostTheming off: {bad}")

          with subtest("pixels: libadwaita header bar follows ~/.config/gtk-4.0/gtk.css"):
              on = header_colour(ADW_BIN, "flatnix-theming-adw", "adw-on")
              check(close(on["mode"], MAGENTA), f"libadwaita header {on['hex']}, expected #ff00ff: {on}")
              off = header_colour(f"{arun} --profile {variant(aprof_path, 'adw-off', False)} -- {aorig}", "flatnix-theming-adw", "adw-off")
              check(not close(off["mode"], MAGENTA, 40), f"libadwaita header magenta with hostTheming off: {off}")
              check(min(off["mode"]) >= 0xC0, f"libadwaita header with hostTheming off is not the light default: {off}")

          with subtest("pixels: GTK 3 header bar uses the profile's theme"):
              css = sh(f"cat {CFG['adwGtk3']}/share/themes/{CFG['theme']}/gtk-3.0/gtk.css")
              m = re.search(r"@define-color headerbar_bg_color (#[0-9a-fA-F]{6});", css)
              check(m is not None, "no headerbar_bg_color in the theme")
              assert m is not None
              want = hexcolor(m.group(1))
              on = header_colour(GTK3_BIN, "flatnix-theming-gtk3", "gtk3-on")
              check(f'"gtk-theme-name": "{CFG["theme"]}"' in on["log"], f"GTK 3 theme name: {on['log']}")
              check(close(on["mode"], want), f"GTK 3 header {on['hex']}, expected {m.group(1)} ({CFG['theme']}): {on}")
              off = header_colour(f"{run} --profile {variant(prof_path, 'gtk3-off', False)} -- {orig}", "flatnix-theming-gtk3", "gtk3-off")
              check(not close(off["mode"], want, 24), f"GTK 3 header has the theme colour with hostTheming off: {off}")
              check(min(off["mode"]) >= 0xB0, f"GTK 3 header with hostTheming off is not the light default: {off}")
    '';
}
