# SPDX-License-Identifier: GPL-3.0-or-later
#
# vm-xorg: X11 on a real Xorg server (docs/roadmap-v2.md 6.14). The VM logs
# alice in to an X11 session through lightdm (Xorg :0, IceWM, no Wayland
# compositor), as nixpkgs' own X11 tests do. The display manager writes
# the cookie to its own Xauthority file (not ~/.Xauthority) and exports
# DISPLAY and XAUTHORITY to the user manager; the test takes them from
# there. Test apps:
#   * x11 (sockets=x11): DISPLAY=:0, XAUTHORITY=/run/flatpak/Xauthority with
#     exactly the session's :0 cookie (the host file also holds cookies for
#     :7 and for another host's :0, which stay out), /tmp/.X11-unix with
#     only X0, and xdpyinfo reaches the server without a network;
#   * fb (wayland + x11, which x11 = "wayland-preferred" turns into
#     fallback-x11): with no Wayland compositor it gets X11 as above, and the
#     launcher's debug log says so;
#   * deny (x11 = "deny", sockets=x11 and the network): no DISPLAY, no X0,
#     xdpyinfo fails; Landlock refuses the X server's abstract socket
#     @/tmp/.X11-unix/X0 (EPERM), which the host reaches;
#   * denyoff (the same with landlock = "off"): the abstract socket is
#     reachable, as under Flatpak, and the launcher warns about it.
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
    pkgs.python3
    pkgs.xdpyinfo
    pkgs.xauth
  ];
  mkApp =
    pname:
    pkgs.runCommand "${pname}-1" { } ''
      mkdir -p $out/bin $out/libexec $out/share/applications
      cat > $out/libexec/llcheck <<EOF
      #!${pkgs.bash}/bin/bash
      exec ${pkgs.python3}/bin/python3 -I ${./llcheck.py} "\$@"
      EOF
      cat > $out/bin/${pname} <<EOF
      #!${pkgs.bash}/bin/bash
      export PATH=$out/libexec:${toolPath}
      exec "\$@"
      EOF
      chmod 0755 $out/bin/${pname} $out/libexec/llcheck
      cat > $out/share/applications/${pname}.desktop <<EOF
      [Desktop Entry]
      Type=Application
      Name=flatnix VM test (${pname})
      Exec=${pname}
      Terminal=false
      Categories=Utility;
      EOF
    '';
  apps = lib.genAttrs [ "x11" "fb" "deny" "denyoff" ] (n: mkApp "flatnix-vmtest-xorg-${n}");
  denyPerms = [
    "--share=ipc"
    "--share=network"
    "--socket=x11"
  ];
in
{
  name = "flatnix-xorg";

  nodes.machine =
    { ... }:
    {
      imports = [
        flatnixModule
        "${pkgs.path}/nixos/tests/common/x11.nix"
      ];
      users.users.${common.user} = {
        isNormalUser = true;
        inherit (common) uid;
      };
      test-support.displayManager.auto.user = common.user;
      virtualisation.memorySize = 1536;
      documentation.enable = lib.mkDefault false;

      security.flatnix = {
        enable = true;
        apps = {
          flatnix-vmtest-xorg-x11 = {
            replacePermissions = true;
            permissions = [
              "--share=ipc"
              "--socket=x11"
            ];
          };
          flatnix-vmtest-xorg-fb = {
            replacePermissions = true;
            permissions = [
              "--share=ipc"
              "--socket=wayland"
              "--socket=x11"
            ];
          };
          flatnix-vmtest-xorg-deny = {
            replacePermissions = true;
            permissions = denyPerms;
            x11 = "deny";
          };
          flatnix-vmtest-xorg-denyoff = {
            replacePermissions = true;
            permissions = denyPerms;
            x11 = "deny";
            landlock = "off";
          };
        };
      };
      environment.systemPackages = lib.attrValues apps ++ [
        pkgs.xauth
        pkgs.xdpyinfo
      ];
    };

  testScript =
    { nodes, ... }:
    common.prelude ({ inherit preconditionsOnly; } // common.nodeCfg nodes)
    + ''
      SW = "/run/current-system/sw/bin"
      PY = CFG["python"]
      LLCHECK = "${./llcheck.py}"
      WITHHELD = "withholds X11, but the sandbox shares the host network and Landlock is not used"
      PROBE = (
          'echo "DISPLAY=''${DISPLAY-unset}"; '
          'echo "XAUTHORITY=''${XAUTHORITY-unset}"; '
          'echo "X11DIR=$(ls -A /tmp/.X11-unix | tr "\\n" " ")"; '
          'echo "SOCKETS=$(sed -n "s/^sockets=//p" /.flatpak-info)"; '
          'if [ -n "''${XAUTHORITY-}" ]; then xauth -f "$XAUTHORITY" list | sed "s/^/XAUTH /"; fi; '
          "timeout 20 xdpyinfo >/dev/null 2>&1; echo XDPY_RC=$?"
      )


      def app(n: str) -> str:
          return f"{SW}/flatnix-vmtest-xorg-{n}"


      def inside(n: str, cmd: str, env: str = "") -> tuple[int, str, str]:
          err = f"/tmp/xorg-{n}.err"
          status, out = machine.execute(as_alice(f"{X11ENV} {env} {app(n)} bash -c {shlex.quote(cmd)} 2>{err}"))  # noqa: F821
          return status, out, machine.execute(f"cat {err}")[1]  # noqa: F821


      def probe(n: str, env: str = "") -> tuple[dict[str, str], list[list[str]], str]:
          status, out, err = inside(n, PROBE, env)
          check(status == 0, f"{n}: exited {status}:\n{out}\n{err[-3000:]}")
          v = dict(ln.split("=", 1) for ln in out.splitlines() if re.fullmatch(r"[A-Z_0-9]+=.*", ln))
          xa = [ln.split()[1:] for ln in out.splitlines() if ln.startswith("XAUTH ")]
          machine.log(f"{n}: {v} xauth {xa}")  # noqa: F821
          return v, xa, err


      def connect(n: str, name: str) -> str:
          status, out, err = inside(n, f"llcheck connect {shlex.quote(name)}")
          check(status == 0 and bool(out.strip()), f"{n}: llcheck exited {status}:\n{out}\n{err[-2000:]}")
          return json.loads(out.strip().splitlines()[-1])["result"]

      with subtest("X11 session: Xorg under lightdm, no Wayland"):
          machine.wait_for_unit("display-manager.service")
          machine.wait_for_x()
          machine.wait_for_unit(f"user@{UID}.service")
          # the display manager exports the display to the user manager
          machine.wait_until_succeeds(
              as_alice("systemctl --user show-environment | grep -q '^XAUTHORITY='"), timeout=120  # noqa: F821
          )
          senv = dict(ln.split("=", 1) for ln in alice("systemctl --user show-environment").splitlines() if "=" in ln)
          DISPLAY, XA = senv["DISPLAY"], senv["XAUTHORITY"]
          machine.log(f"session: DISPLAY={DISPLAY} XAUTHORITY={XA}")  # noqa: F821
          check(DISPLAY in (":0", ":0.0"), f"session DISPLAY {DISPLAY}")
          check(XA != f"{HOME}/.Xauthority", "the display manager wrote ~/.Xauthority (test expects its own file)")
          check("WAYLAND_DISPLAY" not in senv, f"a Wayland compositor in the session: {senv.get('WAYLAND_DISPLAY')}")
          X11ENV = f"DISPLAY={DISPLAY} XAUTHORITY={XA} XDG_SESSION_TYPE=x11"
          # the server is Xorg, not Xwayland
          exe = sh("for p in $(pgrep -x X; pgrep -x Xorg); do readlink /proc/$p/exe; done")
          check("/bin/Xorg" in exe, f"no Xorg server: {exe!r}")
          check(machine.execute("pgrep -x Xwayland")[0] != 0, "Xwayland runs")  # noqa: F821
          alice(f"{X11ENV} xdpyinfo >/dev/null")
          # it listens on the abstract socket too
          r = json.loads(alice(f"{PY} -I {LLCHECK} connect /tmp/.X11-unix/X0"))["result"]
          check(r == "OK", f"host: abstract X socket: {r}")
          host_xa = alice(f"xauth -f {XA} list")
          machine.log(f"host Xauthority:\n{host_xa}")  # noqa: F821
          cookies = [ln.split()[2] for ln in host_xa.splitlines() if ln.split() and ln.split()[0].endswith(":0")]
          check(len(cookies) == 1, f"host: {len(cookies)} cookies for :0")
          COOKIE = cookies[0]
          # cookies the sandbox must not get: another display, another host
          alice(f"xauth -f {XA} add :7 MIT-MAGIC-COOKIE-1 {'a7' * 16}")
          alice(f"xauth -f {XA} add vmtest-otherhost/unix:0 MIT-MAGIC-COOKIE-1 {'b0' * 16}")

      if not CFG["preconditionsOnly"]:
          with subtest("sockets=x11: the display, its cookie only"):
              for n in ("x11", "fb"):
                  v, xa, err = probe(n)
                  check(v.get("DISPLAY") == DISPLAY, f"{n}: DISPLAY {v.get('DISPLAY')}")
                  check(v.get("XAUTHORITY") == "/run/flatpak/Xauthority", f"{n}: XAUTHORITY {v.get('XAUTHORITY')}")
                  check(v.get("X11DIR", "").split() == ["X0"], f"{n}: /tmp/.X11-unix {v.get('X11DIR')}")
                  check(len(xa) == 1 and xa[0][0].endswith(":0") and xa[0][2] == COOKIE, f"{n}: cookies inside {xa}")
                  check(v.get("XDPY_RC") == "0", f"{n}: xdpyinfo failed:\n{err[-2000:]}")
              v, _, _ = probe("fb")
              check(sorted(klist(v.get("SOCKETS"))) == ["fallback-x11", "wayland"], f"fb: /.flatpak-info sockets {v.get('SOCKETS')}")
              _v, _xa, err = probe("fb", "FLATNIX_DEBUG=1")
              check("x11: policy=wayland-preferred has-wayland=false allowed=true" in err, f"fb debug:\n{err[-3000:]}")

          with subtest("x11 = deny with the network: Landlock keeps the abstract socket out"):
              v, xa, err = probe("deny")
              check(v.get("DISPLAY") == "unset" and v.get("X11DIR", "").strip() == "" and v.get("XDPY_RC") != "0", f"deny: {v}")
              check(xa == [], f"deny: cookies inside {xa}")
              check(connect("deny", "/tmp/.X11-unix/X0") == "EPERM", "deny: abstract X socket reachable")
              status, out, err = inside("deny", "true")
              check(status == 0 and WITHHELD not in err, f"deny: spurious warning:\n{err}")
              # Flatpak's behaviour with landlock = "off", and the launcher says so
              check(connect("denyoff", "/tmp/.X11-unix/X0") == "OK", "denyoff: abstract X socket unreachable")
              status, out, err = inside("denyoff", "true")
              check(status == 0 and WITHHELD in err and "landlock = off" in err, f"denyoff: no warning:\n{err}")
    '';
}
