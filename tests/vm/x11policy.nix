# SPDX-License-Identifier: GPL-3.0-or-later
#
# vm-x11-policy: security.flatnix.x11 (docs/wayland-only.md 2) with the
# default `wayland-preferred`, the per-app key and `deny`, against a
# standalone Xwayland :5 (cookie authentication) under headless sway.
# Test apps built with replacePermissions:
#   * wx (wayland + x11): the profile and /.flatpak-info say
#     fallback-x11;wayland; inside, no DISPLAY, an empty /tmp/.X11-unix,
#     xdpyinfo fails; on a session without Wayland it gets X11 (fallback);
#     the report has the fallback CHECK for the user-granted x11;
#   * condwl (wayland only if:has-wayland + x11): a conditional Wayland grant
#     counts as Wayland, so its x11 becomes fallback-x11 too: on a Wayland
#     session it gets Wayland and no X11, without Wayland X11 only;
#   * xo (x11 only): keeps X11, xdpyinfo works, the report has the X11
#     NOTE (the same as under Flatpak);
#   * wxx (wayland + x11, its package ships a program that imports
#     XOpenDisplay and none with Wayland window code: X11-only evidence,
#     docs/wayland-only.md 2.6): keeps X11 as declared (profile
#     x11 = "flatpak"), xdpyinfo works on the Wayland session, the report
#     has the "X11 kept" NOTE naming the program and the symbol;
#   * wxnc (wayland + x11, a script only: neither Wayland window code nor
#     X11-only evidence): loses X11 like wx (fail-closed), the report says
#     "X11 removed". The apps that declare Wayland except wxx and wxnc ship
#     a small xdg-shell client (never run) in their own package, which makes
#     them Wayland clients for the detection. Every app's script names both
#     helpers in environment values, which does not count (only code the
#     app runs: exec targets and its own packages);
#   * flatpak (wx + apps.<n>.x11 = "flatpak"): raw X11 next to Wayland;
#   * fhs, fhs-wp (buildFHSEnv packages in FHS mode, wayland + x11, a
#     script only), with the global fhs.x11 = "declared"
#     (docs/security-tradeoffs.md 2.4): fhs keeps X11 as declared (profile
#     x11 = "flatpak", the report's "X11 kept (fhs.x11 = declared)" NOTE),
#     fhs-wp loses it through apps.<n>.x11 = "wayland-preferred" (the
#     per-app key wins); wxnc, the same shape outside FHS mode, still loses
#     X11, so the option changes nothing for non-FHS apps;
#   * deny-wx, deny-xo (apps.<n>.x11 = "deny"): no X11 on any session; the
#     X11-only one has no display at all and its report line says so;
#   * the launcher refuses a hand-edited profile that contradicts its
#     policy (--check-profile and a launch, exit 125); FLATNIX_DEBUG logs the
#     policy decision;
#   * a launch environment without the session's WAYLAND_DISPLAY (a name
#     with no socket, or unset while sway listens on wayland-1): wx
#     still gets X11 (fallback), and the launcher warns that sway's socket
#     is live; no warning with WAYLAND_DISPLAY set, for x11 = "flatpak"
#     (its declared x11 is no fallback, so nothing is scanned) or with
#     XDG_SESSION_TYPE=x11 (a nested compositor: debug log only);
#   * XDG_SESSION_TYPE inside names the only display the sandbox has
#     (architecture.md 6.6 step 6): x11 for xo on the Wayland session, x11
#     for wx without Wayland (fallback), wayland for wx under a host session
#     type of tty or x11; with both displays (flatpak) or none (deny-xo) it
#     is the host's value. Chromium up to 156 picks its Ozone platform from
#     this variable alone (vm-electron starts such an app).
{
  pkgs,
  flatnixModule,
  common,
  preconditionsOnly ? false,
  ...
}:

let
  inherit (pkgs) lib;
  toolPath = lib.makeBinPath [
    pkgs.bash
    pkgs.coreutils
    pkgs.gnused
    pkgs.xdpyinfo
  ];
  # xdg-shell client code in a program (never run)
  wlWindow =
    pkgs.runCommandCC "flatnix-vmtest-xp-wlwindow"
      {
        nativeBuildInputs = [ pkgs.wayland-scanner ];
        buildInputs = [ pkgs.wayland ];
      }
      ''
        wayland-scanner private-code ${pkgs.wayland-protocols}/share/wayland-protocols/stable/xdg-shell/xdg-shell.xml p.c
        echo 'int main(void) { return 0; }' > m.c
        mkdir -p $out/bin
        $CC -o $out/bin/wlwindow m.c p.c -lwayland-client
      '';
  # an X11 client: imports XOpenDisplay (never run)
  x11Client = pkgs.runCommandCC "flatnix-vmtest-xp-x11client" { buildInputs = [ pkgs.libx11 ]; } ''
    cat > m.c <<'EOF'
    #include <X11/Xlib.h>
    int main(void) { Display *d = XOpenDisplay(0); if (d) XCloseDisplay(d); return 0; }
    EOF
    mkdir -p $out/bin
    $CC -o $out/bin/x11client m.c -lX11
  '';
  # client: "wayland" (ships wlwindow), "x11" (ships x11client) or null
  mkApp =
    pname: client:
    pkgs.runCommand "${pname}-1" { } ''
      mkdir -p $out/bin $out/share/applications
      cat > $out/bin/${pname} <<EOF
      #!${pkgs.bash}/bin/bash
      export PATH=${toolPath}
      export FLATNIX_VMTEST_WLWINDOW=${wlWindow}/bin/wlwindow
      export FLATNIX_VMTEST_X11CLIENT=${x11Client}/bin/x11client
      exec "\$@"
      EOF
      chmod 0755 $out/bin/${pname}
      ${lib.optionalString (
        client == "wayland"
      ) "install -Dm0755 ${wlWindow}/bin/wlwindow $out/libexec/wlwindow"}
      ${lib.optionalString (
        client == "x11"
      ) "install -Dm0755 ${x11Client}/bin/x11client $out/libexec/x11client"}
      cat > $out/share/applications/${pname}.desktop <<EOF
      [Desktop Entry]
      Type=Application
      Name=flatnix VM test (${pname})
      Exec=${pname}
      Terminal=false
      Categories=Utility;
      EOF
    '';
  apps =
    lib.genAttrs
      [
        "wx"
        "xo"
        "flatpak"
        "deny-wx"
        "deny-xo"
        "condwl"
        "deny-condwl"
        "wxx"
        "wxnc"
      ]
      (
        n:
        mkApp "flatnix-vmtest-xp-${n}" (
          {
            xo = null;
            wxx = "x11";
            wxnc = null;
          }
          .${n} or "wayland"
        )
      );
  # an FHS-mode app (buildFHSEnv): a script only, like wxnc
  mkFhsApp =
    name:
    pkgs.buildFHSEnv {
      inherit name;
      runScript = pkgs.writeShellScript "${name}-run" ''
        export PATH=${toolPath}
        exec "$@"
      '';
      extraInstallCommands = ''
        mkdir -p $out/share/applications
        printf '[Desktop Entry]\nType=Application\nName=${name}\nExec=${name} %%F\n' \
          > $out/share/applications/${name}.desktop
      '';
    };
  fhsApps = lib.genAttrs [ "fhs" "fhs-wp" ] (n: mkFhsApp "flatnix-vmtest-xp-${n}");
  wx = {
    replacePermissions = true;
    permissions = [
      "--share=ipc"
      "--socket=wayland"
      "--socket=x11"
    ];
  };
  condwl = {
    replacePermissions = true;
    permissions = [
      "--share=ipc"
      "--socket-if=wayland:has-wayland"
      "--socket=x11"
    ];
  };
  xo = {
    replacePermissions = true;
    permissions = [
      "--share=ipc"
      "--socket=x11"
    ];
  };
  report = nodes: nodes.machine.system.build.flatnixReport;
in
{
  name = "flatnix-x11-policy";

  nodes.machine =
    { ... }:
    {
      imports = [
        flatnixModule
        common.sessionModule
      ];
      security.flatnix = {
        enable = true;
        apps = {
          flatnix-vmtest-xp-wx = wx;
          flatnix-vmtest-xp-xo = xo;
          flatnix-vmtest-xp-flatpak = wx // {
            x11 = "flatpak";
          };
          flatnix-vmtest-xp-deny-wx = wx // {
            x11 = "deny";
          };
          flatnix-vmtest-xp-deny-xo = xo // {
            x11 = "deny";
          };
          flatnix-vmtest-xp-condwl = condwl;
          flatnix-vmtest-xp-deny-condwl = condwl // {
            x11 = "deny";
          };
          flatnix-vmtest-xp-wxx = wx;
          flatnix-vmtest-xp-wxnc = wx;
          flatnix-vmtest-xp-fhs = wx;
          flatnix-vmtest-xp-fhs-wp = wx // {
            x11 = "wayland-preferred";
          };
        };
        # docs/security-tradeoffs.md 2.4 (off by default)
        fhs.x11 = "declared";
      };
      environment.systemPackages = lib.attrValues apps ++ lib.attrValues fhsApps;
    };

  testScript =
    { nodes, ... }:
    common.prelude (
      {
        inherit preconditionsOnly;
        report = "${report nodes}";
      }
      // common.nodeCfg nodes
    )
    + ''
      SW = "/run/current-system/sw/bin"
      XWAYLAND = "${pkgs.xwayland}/bin/Xwayland"
      XAUTH = "${pkgs.xauth}/bin/xauth"
      XDPYINFO = "${pkgs.xdpyinfo}/bin/xdpyinfo"
      XA = f"{HOME}/.Xauthority-vmtest-xp"
      X11ENV = f"DISPLAY=:5 XAUTHORITY={XA}"
      NO_WL = "WAYLAND_DISPLAY=wayland-vmtest-none"
      PROBE = (
          'echo "DISPLAY=''${DISPLAY-unset}"; '
          'echo "X11DIR=$(ls -A /tmp/.X11-unix | tr "\\n" " ")"; '
          'echo "SOCKETS=$(sed -n "s/^sockets=//p" /.flatpak-info)"; '
          'echo "WL=$(test -S "$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY" && echo yes || echo no)"; '
          'echo "SESSION=''${XDG_SESSION_TYPE-unset}"; '
          "timeout 20 xdpyinfo -display :5 >/dev/null 2>&1; echo XDPY_RC=$?"
      )


      def app(n: str) -> str:
          return f"{SW}/flatnix-vmtest-xp-{n}"


      def inside(n: str, env: str = "") -> tuple[dict[str, str], str]:
          err = f"/tmp/xp-{n}.err"
          status, out = machine.execute(as_alice(f"{X11ENV} {env} {app(n)} bash -c {shlex.quote(PROBE)} 2>{err}"))  # noqa: F821
          err_text = machine.execute(f"cat {err}")[1]  # noqa: F821
          check(status == 0, f"{n}: exited {status}:\n{out}\n{err_text}")
          v = dict(ln.split("=", 1) for ln in out.splitlines() if re.fullmatch(r"[A-Z_0-9]+=.*", ln))
          machine.log(f"{n} ({env or 'wayland'}): {v}")  # noqa: F821
          return v, err_text


      def x11_ok(v: dict[str, str]) -> bool:
          return v.get("DISPLAY") == ":5" and v.get("X11DIR", "").split() == ["X5"] and v.get("XDPY_RC") == "0"


      def no_x11(v: dict[str, str]) -> bool:
          return v.get("DISPLAY") == "unset" and v.get("X11DIR", "").strip() == "" and v.get("XDPY_RC") != "0"


      with subtest("session preconditions (sway, portal, host services)"):
          start_session()

      if not CFG["preconditionsOnly"]:
          ALL = ("wx", "xo", "flatpak", "deny-wx", "deny-xo", "condwl", "deny-condwl", "wxx", "wxnc", "fhs", "fhs-wp")
          prof = {n: read_json(wrapper_script(app(n))[1]) for n in ALL}

          with subtest("profiles"):
              want = {
                  "wx": (["fallback-x11", "wayland"], "wayland-preferred", True),
                  "xo": (["x11"], "wayland-preferred", False),
                  "flatpak": (["wayland", "x11"], "flatpak", False),
                  "deny-wx": (["wayland"], "deny", True),
                  "deny-xo": ([], "deny", True),
                  # a conditional wayland grant is Wayland (it was kept as x11-only)
                  "condwl": (["fallback-x11", "if:wayland:has-wayland"], "wayland-preferred", True),
                  "deny-condwl": (["if:wayland:has-wayland"], "deny", True),
                  # X11-only evidence: X11 as declared (2.6)
                  "wxx": (["wayland", "x11"], "flatpak", False),
                  # neither Wayland window code nor X11-only evidence: fail-closed
                  "wxnc": (["fallback-x11", "wayland"], "wayland-preferred", True),
                  # fhs.x11 = "declared": X11 as declared in FHS mode (2.4) ...
                  "fhs": (["wayland", "x11"], "flatpak", False),
                  # ... unless the per-app key says otherwise
                  "fhs-wp": (["fallback-x11", "wayland"], "wayland-preferred", True),
              }
              for n, (socks, mode, layer) in want.items():
                  p = prof[n]
                  got = sorted(p["permissions"]["context"]["sockets"])
                  check(got == socks, f"{n}: sockets {got}, expected {socks}")
                  check(p["options"]["x11"] == mode, f"{n}: options.x11 {p['options']}")
                  layers = p["match"]["layers"]
                  check((f"policy:x11={mode}" in layers) == layer, f"{n}: layers {layers}")
              for n, fhs_mode in (("fhs", True), ("fhs-wp", True), ("wxnc", False)):
                  check(("rootfs" in prof[n]["fhs"]) == fhs_mode, f"{n}: fhs {prof[n]['fhs']}")

          with subtest("host: Xwayland :5"):
              sh("mkdir -p -m 1777 /tmp/.X11-unix")
              alice(f"rm -f {XA}; {XAUTH} -f {XA} add :5 MIT-MAGIC-COOKIE-1 {'f1' * 16}")
              alice(f"{XWAYLAND} :5 -auth {XA} -nolisten tcp >/tmp/vmtest-xwayland.log 2>&1 &")
              machine.wait_until_succeeds(as_alice(f"{X11ENV} {XDPYINFO} >/dev/null"), timeout=60)  # noqa: F821

          with subtest("Wayland session: X11 only for apps without Wayland, X11-only clients or x11 = flatpak"):
              for n, ok in (
                  ("wx", False),
                  ("xo", True),
                  ("flatpak", True),
                  ("deny-wx", False),
                  ("deny-xo", False),
                  ("condwl", False),
                  ("deny-condwl", False),
                  ("wxx", True),
                  ("wxnc", False),
                  ("fhs", True),
                  ("fhs-wp", False),
              ):
                  v, err = inside(n)
                  check(x11_ok(v) if ok else no_x11(v), f"{n}: X11 {'missing' if ok else 'present'}: {v}\n{err}")
                  # /.flatpak-info [Context] = the profile's context (a
                  # conditional grant also carries its bare name there)
                  fi = sorted(x for x in v.get("SOCKETS", "").split(";") if x)
                  socks = prof[n]["permissions"]["context"]["sockets"]
                  want = sorted(socks + [x.split(":")[1] for x in socks if x.startswith("if:")])
                  check(fi == want, f"{n}: /.flatpak-info sockets {fi}, expected {want}")
              for n in ("condwl", "deny-condwl", "wxx", "wxnc", "fhs", "fhs-wp"):
                  v, err = inside(n)
                  check(v.get("WL") == "yes", f"{n}: no Wayland socket inside: {v}\n{err}")

          with subtest("session without Wayland: fallback-x11 gets X11, deny does not"):
              for n, ok in (
                  ("wx", True),
                  ("xo", True),
                  ("deny-wx", False),
                  ("deny-xo", False),
                  ("condwl", True),
                  ("deny-condwl", False),
                  ("wxx", True),
                  ("wxnc", True),
                  ("fhs", True),
                  ("fhs-wp", True),
              ):
                  v, err = inside(n, NO_WL)
                  check(x11_ok(v) if ok else no_x11(v), f"{n} (no wayland): {v}\n{err}")

          with subtest("X11 through fallback-x11 while sway runs: kept and reported"):
              # sway's socket, from the session environment (not hardcoded)
              SWAY_WL = alice('printf %s "$WAYLAND_DISPLAY"').strip()
              check(re.fullmatch(r"wayland-[0-9]+", SWAY_WL) is not None, f"sway socket: {SWAY_WL!r}")
              WARN = "so the app gets X11 instead of Wayland"
              stale = f"WAYLAND_DISPLAY=wayland-vmtest-none names no socket, but {SWAY_WL} is live"
              # unset: has-wayland tests wayland-0, and sway's socket is not
              # wayland-0 (libwayland tries wayland-0 first, but sway, like
              # Hyprland, starts its own search at wayland-1)
              check(SWAY_WL != "wayland-0", "sway listens on wayland-0; the unset case would prove nothing")
              v, err = inside("wx", "env -u WAYLAND_DISPLAY")
              check(x11_ok(v), f"wx (unset WAYLAND_DISPLAY): X11 missing: {v}\n{err}")
              check(
                  f"warning: a Wayland compositor is running ({SWAY_WL}) but WAYLAND_DISPLAY is not set in this launch environment"
                  in err,
                  f"wx (unset): no warning:\n{err}",
              )
              check(err.count(WARN) == 1, f"wx (unset): {err.count(WARN)} warnings:\n{err}")
              # a name with no socket behind it
              v, err = inside("wx", NO_WL)
              check(x11_ok(v), f"wx (stale WAYLAND_DISPLAY): X11 missing: {v}\n{err}")
              check(f"warning: {stale}, so the app gets X11 instead of Wayland (x11 = wayland-preferred)" in err, f"wx (stale): no warning:\n{err}")
              check("systemctl --user import-environment WAYLAND_DISPLAY" in err, f"wx (stale): no advice:\n{err}")
              # negatives: the normal launch, x11 = flatpak, a nested compositor on X11
              # (xo: X11 declared, not through fallback-x11)
              for n, env, x11 in (
                  ("wx", "", False),
                  ("flatpak", NO_WL, True),
                  ("wx", f"{NO_WL} XDG_SESSION_TYPE=x11", True),
                  ("xo", NO_WL, True),
              ):
                  v, err = inside(n, env)
                  check(x11_ok(v) if x11 else no_x11(v), f"{n} ({env or 'wayland'}): {v}\n{err}")
                  check(f"warning: {stale}" not in err and WARN not in err, f"{n} ({env or 'wayland'}): unexpected warning:\n{err}")
              # x11 = flatpak keeps its declared x11: no fallback, nothing scanned
              _v, err = inside("flatpak", f"FLATNIX_DEBUG=1 {NO_WL}")
              check("x11: policy=flatpak has-wayland=false allowed=true live-wayland=unchecked" in err, f"flatpak debug:\n{err[-3000:]}")
              check(WARN not in err, f"flatpak debug:\n{err[-3000:]}")
              _v, err = inside("condwl", f"FLATNIX_DEBUG=1 {NO_WL} XDG_SESSION_TYPE=x11")
              check(f"x11 fallback: {stale}" in err and "warning: " + stale not in err, f"condwl (X11 session):\n{err}")
              check(f"live-wayland={SWAY_WL}" in err, f"condwl debug line:\n{err}")

          with subtest("XDG_SESSION_TYPE names the only display in the sandbox"):
              # the host session (as_alice) is wayland; NO_WL: no Wayland socket
              for n, env, want in (
                  # X11 only: the bug report (an Electron app picked Wayland)
                  ("xo", "", "x11"),
                  ("xo", "XDG_SESSION_TYPE=tty", "x11"),
                  ("wx", NO_WL, "x11"),
                  ("deny-xo", NO_WL, "wayland"),
                  # Wayland only: a compositor started from a console (tty),
                  # or a session type that describes another display
                  ("wx", "", "wayland"),
                  ("wx", "XDG_SESSION_TYPE=tty", "wayland"),
                  ("wx", "XDG_SESSION_TYPE=x11", "wayland"),
                  ("condwl", "XDG_SESSION_TYPE=tty", "wayland"),
                  # both displays or none: the host's value
                  ("flatpak", "", "wayland"),
                  ("flatpak", "XDG_SESSION_TYPE=x11", "x11"),
                  ("flatpak", "XDG_SESSION_TYPE=tty", "tty"),
                  ("deny-xo", "", "wayland"),
                  ("deny-xo", "XDG_SESSION_TYPE=tty", "tty"),
              ):
                  v, err = inside(n, env)
                  check(v.get("SESSION") == want, f"{n} ({env or 'wayland'}): XDG_SESSION_TYPE {v.get('SESSION')}, expected {want}: {v}")
              _v, err = inside("xo", "FLATNIX_DEBUG=1")
              check('session type: XDG_SESSION_TYPE="wayland" -> "x11"' in err, f"xo debug:\n{err[-3000:]}")

          with subtest("debug log of the decision"):
              _v, err = inside("wx", "FLATNIX_DEBUG=1")
              check(
                  "x11: policy=wayland-preferred has-wayland=true allowed=false live-wayland=unchecked" in err,
                  f"wx debug:\n{err[-3000:]}",
              )
              _v, err = inside("wx", f"FLATNIX_DEBUG=1 {NO_WL}")
              check("x11: policy=wayland-preferred has-wayland=false allowed=true live-wayland=wayland-" in err, f"wx debug:\n{err[-3000:]}")

          with subtest("report"):
              rep = sh(f"cat {CFG['report']}/report.txt")
              machine.log(rep)  # noqa: F821
              # the app ID as a whole word: ...-fhs is a prefix of ...-fhs-wp
              lines = {
                  n: next((ln for ln in report_entries(rep) if prof[n]["appId"] in ln.split() and "method=" in ln), "")
                  for n in prof
              }
              check("NOTE: X11 app: can read input of other X11 apps" in lines["xo"], f"xo: {lines['xo']}")
              # the x11 the user granted: a CHECK although Wayland client code was found
              check("CHECK: x11 -> fallback-x11 (wayland-preferred)" in lines["wx"], f"wx: {lines['wx']}")
              check("x11 -> fallback-x11 (wayland-preferred)" in lines["condwl"], f"condwl: {lines['condwl']}")
              check("X11 app" not in lines["condwl"], f"condwl: {lines['condwl']}")
              check("NOTE: X11 denied" in lines["deny-condwl"], f"deny-condwl: {lines['deny-condwl']}")
              check("will not start" not in lines["deny-condwl"], f"deny-condwl: {lines['deny-condwl']}")
              # the concrete apps.<key>, never the placeholder
              check(
                  "the x11 granted in apps." in lines["wx"] and "apps.<name>" not in lines["wx"],
                  f"wx (user-granted): {lines['wx']}",
              )
              check("will not start" in lines["deny-xo"], f"deny-xo: {lines['deny-xo']}")
              check("X11" not in lines["flatpak"], f"flatpak: {lines['flatpak']}")
              check(
                  "NOTE: X11 kept: libexec/x11client uses X11 (imports XOpenDisplay) and has no Wayland client code"
                  in lines["wxx"],
                  f"wxx: {lines['wxx']}",
              )
              check("fallback-x11" not in lines["wxx"], f"wxx: {lines['wxx']}")
              check(
                  "CHECK: X11 removed (wayland-preferred): no Wayland window code found, but no X11-only evidence"
                  in lines["wxnc"],
                  f"wxnc: {lines['wxnc']}",
              )
              check("X11 kept" not in lines["wxnc"], f"wxnc: {lines['wxnc']}")
              check("NOTE: X11 kept (fhs.x11 = declared)" in lines["fhs"], f"fhs: {lines['fhs']}")
              check("fallback-x11" not in lines["fhs"], f"fhs: {lines['fhs']}")
              check("X11 kept" not in lines["fhs-wp"], f"fhs-wp: {lines['fhs-wp']}")
              # found in its own package, not through the environment value
              check(
                  "Wayland client support: flatnix-vmtest-xp-wx-1/libexec/wlwindow" in lines["wx"],
                  f"wx: {lines['wx']}",
              )

          with subtest("a profile that contradicts its policy is refused"):
              run, path, orig = wrapper_script(app("wx"))
              sh(
                  f"{CFG['python']} -I -c 'import json,sys; p=json.load(open(sys.argv[1])); "
                  "p[\"permissions\"][\"context\"][\"sockets\"]=[\"wayland\",\"x11\"]; "
                  f"json.dump(p,open(sys.argv[2],\"w\"))' {path} /tmp/xp-bad.json && chmod 0644 /tmp/xp-bad.json"
              )
              rc, out = machine.execute(as_alice(f"{run} --check-profile /tmp/xp-bad.json 2>&1"))  # noqa: F821
              check(rc == 125 and "wayland-preferred" in out, f"--check-profile: {rc}\n{out}")
              rc, out = machine.execute(as_alice(f"{run} --profile /tmp/xp-bad.json -- {orig} true 2>&1"))  # noqa: F821
              check(rc == 125, f"launch with the bad profile: {rc}\n{out}")
              rc, out = machine.execute(as_alice(f"{run} --check-profile {path} 2>&1"))  # noqa: F821
              check(rc == 0, f"--check-profile of the real profile: {rc}\n{out}")
    '';
}
