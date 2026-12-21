# SPDX-License-Identifier: GPL-3.0-or-later
#
# vm-landlock: Landlock IPC scoping of the sandbox (docs/wayland-only.md 3).
# The test kernel has Landlock ABI >= 6 and NixOS enables it (lsm=landlock,...).
#   * an app with shared=network (the host network namespace, so the host's
#     abstract sockets are visible) cannot connect to the host listener's
#     abstract socket nor to the X server's @/tmp/.X11-unix/X5: EPERM. The
#     same app with apps.<n>.landlock = "off" reaches both (Flatpak's
#     behaviour). The dry run shows the decision;
#   * abstract sockets inside one sandbox still work (same process and a
#     child); a second instance of the same app cannot reach the first's
#     (sibling domains), while the host and an unscoped sandbox can;
#   * signals: a process that joins the sandbox's pid namespace from outside
#     (as `flatpak enter` would; started by root with nsenter, uid alice) is
#     outside the domain: kill(2) and pidfd_send_signal from inside give
#     EPERM and it lives on; with landlock = "off" it dies. Killing the
#     app's own child works. (A host pid cannot even be named from inside:
#     the sandbox always has its own pid namespace, and a pidfd of a host
#     process gives EINVAL there, Landlock or not.)
#   * X11 granted together with the network: the launcher scopes signals
#     only (dry run), and xdpyinfo works. Negative control: the same app
#     adding the abstract scope itself before it execs xdpyinfo fails, since
#     libxcb does not fall back to the path socket on EPERM. X11 without the
#     network keeps both scopes and works (own netns: ECONNREFUSED, then
#     the bound path socket);
#   * ssh-agent and gpg-agent (path sockets) work under the domain;
#   * x11 = "deny" with the network: denynet (landlock auto) cannot reach
#     the X server's abstract socket; denyoff (landlock = "off") can, so its
#     launcher warns on stderr and the report has a CHECK; the same warning
#     for the default policy's off app with a local DISPLAY;
#   * TCP X displays (a documented gap, docs/security-tradeoffs.md 2.2): a
#     second Xwayland :6 that also listens on TCP. Landlock keeps x11 = "deny"
#     apps off its abstract socket, not off 127.0.0.1:6006: denyhome (deny,
#     network, --filesystem=home) can read the cookie and gets X11 over
#     TCP, denynet (no home) is refused by the X server for lack of the
#     cookie; the report has a CHECK for denyhome only. The launcher warns
#     at start: "an X server listens on TCP" for denynet and denyhome
#     (/tmp/.X11-unix/X6 exists), nothing for x11net (X11 granted) or x11
#     (no network); bare python listeners on 127.0.0.1:6040 and [::1]:6041
#     (only in /proc/net/tcp6) get the softer "if it is an X server"
#     wording, 6040 the strong one when DISPLAY names it over TCP (as ssh -X
#     does); no warning while nothing listens on 6000-6063 (Xwayland :5
#     runs with -nolisten tcp).
# With withLandlock = false (vm-landlock-unavailable) the VM boots a 6.12+
# kernel with lsm= without landlock: apps start without it (dry run null,
# the host abstract socket is reachable as in Flatpak), and the launcher
# warns once per launch that Landlock is not enabled at boot, naming lsm=
# (not for landlock = "off"; with Landlock, vm-landlock checks no app
# warns); with a local DISPLAY it also warns that the withheld X server
# stays reachable. apps.<n>.landlock = "require" refuses to start (exit
# 126) and so does denynet (x11 = "deny" with the network fails closed),
# both naming lsm= as the cause.
# cli entries (docs/cli-sandbox.md 5.12) carry no X11 policy: a networked
# entry without Landlock (vm-landlock-unavailable) warns at each launch
# while DISPLAY names a local display and reaches the X server's abstract
# socket; not without DISPLAY, not without the network, not with
# cli.<n>.landlock = "off" (marked in the report instead). With Landlock
# (vm-landlock) it gets EPERM there and no warning. cli.<n>.landlock reaches
# the profile; "require" refuses to start without Landlock.
{
  pkgs,
  flatnixModule,
  common,
  withLandlock ? true,
  preconditionsOnly ? false,
  ...
}:

let
  inherit (pkgs) lib;
  toolPath = lib.makeBinPath [
    pkgs.bash
    pkgs.coreutils
    pkgs.python3
    pkgs.xdpyinfo
    pkgs.xauth
    pkgs.openssh
    pkgs.gnupg
  ];
  # A GUI app whose bin/ entry runs its arguments; `llcheck` on PATH.
  mkLlApp =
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
  names = [
    "net"
    "off"
    "x11net"
    "x11"
    "req"
    "denynet"
    "denyoff"
    "denyhome"
  ];
  apps = lib.genAttrs names (n: mkLlApp "flatnix-vmtest-ll-${n}");
  # A cli tool that runs its arguments, or llcheck.
  mkCliTool =
    n:
    pkgs.writeShellScriptBin "flatnix-vmtest-llcli-${n}" ''
      if [ "$1" = llcheck ]; then shift; exec ${pkgs.python3}/bin/python3 -I ${./llcheck.py} "$@"; fi
      exec "$@"
    '';
  cliTools = lib.genAttrs [
    "net"
    "off"
    "req"
    "local"
  ] mkCliTool;
  netPerms = [
    "--share=ipc"
    "--share=network"
    "--socket=wayland"
    "--socket=ssh-auth"
    "--socket=gpg-agent"
  ];
in
{
  name = "flatnix-landlock${lib.optionalString (!withLandlock) "-unavailable"}";

  nodes.machine =
    { ... }:
    {
      imports = [
        flatnixModule
        common.sessionModule
      ];
      # NixOS enables landlock by default; the fallback variant boots without
      security.lsm = lib.mkIf (!withLandlock) (
        lib.mkForce [
          "yama"
          "bpf"
        ]
      );
      security.flatnix = {
        enable = true;
        apps = {
          flatnix-vmtest-ll-net = {
            replacePermissions = true;
            permissions = netPerms;
          };
          flatnix-vmtest-ll-off = {
            replacePermissions = true;
            permissions = netPerms;
            landlock = "off";
          };
          flatnix-vmtest-ll-x11net = {
            replacePermissions = true;
            permissions = [
              "--share=network"
              "--socket=x11"
            ];
          };
          flatnix-vmtest-ll-x11 = {
            replacePermissions = true;
            permissions = [ "--socket=x11" ];
          };
          flatnix-vmtest-ll-denynet = {
            replacePermissions = true;
            permissions = netPerms ++ [ "--socket=x11" ];
            x11 = "deny";
          };
          flatnix-vmtest-ll-denyoff = {
            replacePermissions = true;
            permissions = netPerms ++ [ "--socket=x11" ];
            x11 = "deny";
            landlock = "off";
          };
          flatnix-vmtest-ll-denyhome = {
            replacePermissions = true;
            permissions = netPerms ++ [
              "--socket=x11"
              "--filesystem=home"
            ];
            x11 = "deny";
          };
          flatnix-vmtest-ll-req = {
            replacePermissions = true;
            permissions = [ "--share=network" ];
            landlock = "require";
          };
        };
        cli = {
          llnet = {
            package = cliTools.net;
            network = true;
          };
          lloff = {
            package = cliTools.off;
            network = true;
            landlock = "off";
          };
          llreq = {
            package = cliTools.req;
            network = true;
            landlock = "require";
          };
          lllocal.package = cliTools.local;
        };
      };
      environment.systemPackages = lib.attrValues apps ++ [
        pkgs.gnupg
        pkgs.openssh
      ];
    };

  testScript =
    { nodes, ... }:
    common.prelude (
      {
        inherit preconditionsOnly;
        report = "${nodes.machine.system.build.flatnixReport}";
      }
      // common.nodeCfg nodes
    )
    + ''
      import time

      WITH_LANDLOCK = ${if withLandlock then "True" else "False"}
      SW = "/run/current-system/sw/bin"
      XWAYLAND = "${pkgs.xwayland}/bin/Xwayland"
      XAUTH = "${pkgs.xauth}/bin/xauth"
      XDPYINFO = "${pkgs.xdpyinfo}/bin/xdpyinfo"
      NSENTER = "${pkgs.util-linux}/bin/nsenter"
      PY = CFG["python"]
      HOSTCHECK = "${./llcheck.py}"
      XA = f"{HOME}/.Xauthority-vmtest-ll"
      X11ENV = f"DISPLAY=:5 XAUTHORITY={XA}"


      def app(n: str) -> str:
          return f"{SW}/flatnix-vmtest-ll-{n}"


      def inside(n: str, cmd: str, env: str = "") -> tuple[int, str, str]:
          """(status, stdout, launcher stderr) of `cmd` in app n's sandbox."""
          err = f"/tmp/ll-{n}.err"
          status, out = machine.execute(as_alice(f"{env} {app(n)} {cmd} 2>{err}"))  # noqa: F821
          return status, out, machine.execute(f"cat {err}")[1]  # noqa: F821


      def inside_json(n: str, cmd: str, env: str = "") -> dict:
          status, out, err = inside(n, f"llcheck {cmd}", env)
          check(status == 0 and bool(out.strip()), f"{n}: llcheck {cmd} exited {status}:\n{out}\n{err}")
          return json.loads(out.strip().splitlines()[-1])


      def dry(n: str, env: str = "") -> dict:
          run, prof, _ = wrapper_script(app(n))
          return json.loads(alice(f"{env} {run} --profile {prof} --print-bwrap-args=json -- true"))


      def host_connect(name: str) -> str:
          return json.loads(alice(f"{PY} -I {HOSTCHECK} connect {shlex.quote(name)}"))["result"]


      BOTH = ["abstract-unix-socket", "signal"]

      with subtest("session preconditions (sway, portal, host services)"):
          start_session()

      if not CFG["preconditionsOnly"]:
          with subtest("host: Xwayland :5, ssh-agent, gpg-agent"):
              sh("mkdir -p -m 1777 /tmp/.X11-unix")
              alice(f"rm -f {XA}; {XAUTH} -f {XA} add :5 MIT-MAGIC-COOKIE-1 {'e9' * 16}")
              alice(f"{XWAYLAND} :5 -auth {XA} -nolisten tcp >/tmp/vmtest-xwayland.log 2>&1 &")
              machine.wait_until_succeeds(as_alice(f"{X11ENV} {XDPYINFO} >/dev/null"), timeout=60)  # noqa: F821
              # the X server listens on the path and the abstract socket
              check(host_connect("/tmp/.X11-unix/X5") == "OK", "no abstract X11 socket on the host")
              check(host_connect(CFG["abstract"]) == "OK", "host listener's abstract socket missing")
              alice(
                  "ssh-keygen -q -t ed25519 -N ''' -C vmtest-agent-key -f $HOME/.ssh/vmtest_agent && "
                  "ssh-agent -a $XDG_RUNTIME_DIR/vmtest-ssh.sock >/dev/null && "
                  "SSH_AUTH_SOCK=$XDG_RUNTIME_DIR/vmtest-ssh.sock ssh-add -q $HOME/.ssh/vmtest_agent"
              )
              alice(
                  "mkdir -p -m 0700 $HOME/.gnupg && gpgconf --create-socketdir && "
                  "(gpg-agent --daemon >/tmp/vmtest-gpg-agent.log 2>&1 || true)"
              )
              machine.wait_until_succeeds(as_alice("gpg-connect-agent --no-autostart /bye"), timeout=30)  # noqa: F821
              machine.log(alice("gpgconf --list-dirs agent-socket"))  # noqa: F821

          for n in ("net", "off", "x11net", "x11", "req", "denynet", "denyoff", "denyhome"):
              with subtest(f"{n}: profile"):
                  prof = read_json(wrapper_script(app(n))[1])
                  machine.log(f"{n}: options {prof['options']} sockets {prof['permissions']['context']['sockets']}")
                  want = {"off": "off", "req": "require", "denyoff": "off"}.get(n, "auto")
                  check(prof["options"]["landlock"] == want, f"{n}: options.landlock {prof['options']}")

          WITHHELD = "withholds X11, but the sandbox shares the host network and Landlock is not used"
          # the launcher's TCP X display warning (docs/security-tradeoffs.md 2.2)
          TCPWARN = "listens on TCP"
          TCPWEAK = "if it is an X server"

          with subtest("report: X11 withheld with the network and landlock = off"):
              rep = sh(f"cat {CFG['report']}/report.txt")
              ids = {n: read_json(wrapper_script(app(n))[1])["appId"] for n in ("denyoff", "denynet", "off", "net", "denyhome")}
              line = {n: next((ln for ln in report_entries(rep) if i in ln and "method=" in ln), "") for n, i in ids.items()}
              machine.log(f"report lines: {line}")  # noqa: F821
              for n in ("denyoff", "off"):
                  check("landlock = off with the network" in line[n], f"{n}: {line[n]}")
              for n in ("denynet", "net", "denyhome"):
                  check("landlock = off" not in line[n], f"{n}: {line[n]}")
              # TCP X displays: only with the network and home access
              TCPCHECK = "X11 withheld, but network + home access"
              check(TCPCHECK in line["denyhome"], f"denyhome: {line['denyhome']}")
              for n in ("denynet", "denyoff", "net", "off"):
                  check(TCPCHECK not in line[n], f"{n}: {line[n]}")

          NOTE = "IPC scoping (abstract sockets, signals) is off"

          with subtest("Linux 6.12+: a missing Landlock is a warning that names the cause"):
              rel = sh("uname -r").strip()
              m = re.match(r"(\d+)\.(\d+)", rel)
              check(m is not None and (int(m[1]), int(m[2])) >= (6, 12), f"precondition: test kernel {rel} < 6.12")
              # without FLATNIX_DEBUG; no DISPLAY, so the X11 warning stays out
              for n in ("net", "x11", "x11net", "off"):
                  st, out, err = inside(n, "true", "unset DISPLAY;")
                  machine.log(f"{n}: rc {st}, stderr:\n{err[-1500:]}")  # noqa: F821
                  check(st == 0, f"{n} did not start:\n{err[-2000:]}")
                  if WITH_LANDLOCK or n == "off":
                      # negative control: Landlock present, or landlock = "off"
                      check("not using Landlock" not in err and NOTE not in err, f"{n}: spurious warning:\n{err}")
                  else:
                      check(
                          re.search(r"^flatnix-run\[[^]]+\]: warning: not using Landlock", err, re.M) is not None and "lsm=" in err and NOTE in err,
                          f"{n}: no warning naming lsm=:\n{err}",
                      )
                      check(err.count("not using Landlock") == 1, f"{n}: repeated warning:\n{err}")
              if WITH_LANDLOCK:
                  # how to verify it (docs/security-tradeoffs.md 1.2)
                  st, out, err = inside("net", "true", "FLATNIX_DEBUG=1")
                  check(st == 0 and "landlock: ABI " in err and "scoped abstract-unix-socket,signal" in err, f"net: no debug line:\n{err[-3000:]}")

          if WITH_LANDLOCK:
              with subtest("dry runs: the scope decision"):
                  for n, env, want in (
                      ("net", "", BOTH),
                      ("req", "", BOTH),
                      ("off", "", None),
                      # X11 + network: signals only (libxcb, wayland-only.md 3.3)
                      ("x11net", X11ENV, ["signal"]),
                      ("x11net", "unset DISPLAY;", BOTH),
                      ("x11", X11ENV, BOTH),
                      # x11 = deny with the network: both scopes
                      ("denynet", X11ENV, BOTH),
                      ("denyoff", X11ENV, None),
                  ):
                      ll = dry(n, env)["landlock"]
                      machine.log(f"{n} ({env}): landlock {ll}")  # noqa: F821
                      if want is None:
                          check(ll is None, f"{n}: landlock {ll}")
                      else:
                          check(ll is not None and ll["abi"] >= 6 and ll["scoped"] == want, f"{n} ({env}): landlock {ll}")

              with subtest("network app: host abstract sockets refused (EPERM)"):
                  for name in (CFG["abstract"], "/tmp/.X11-unix/X5"):
                      r = inside_json("net", f"connect {shlex.quote(name)}")
                      check(r["result"] == "EPERM", f"net: @{name}: {r}")
                      r = inside_json("off", f"connect {shlex.quote(name)}")
                      check(r["result"] == "OK", f"off (control): @{name}: {r}")
                  # the TCP listener in the same netns is unaffected
                  st, out, err = inside("net", f"python3 -I -c 'import socket; socket.create_connection((\"127.0.0.1\", {CFG['port']}), 5)'")
                  check(st == 0, f"net: host TCP listener unreachable:\n{out}\n{err}")

              with subtest("x11 = deny with the network: the X server's abstract socket"):
                  r = inside_json("denynet", "connect /tmp/.X11-unix/X5", X11ENV)
                  check(r["result"] == "EPERM", f"denynet: {r}")
                  st, out, err = inside("denynet", "xdpyinfo -display :5", X11ENV)
                  check(st != 0, f"denynet: xdpyinfo worked:\n{out[-1000:]}")
                  check(WITHHELD not in err, f"denynet: spurious warning:\n{err}")
                  # landlock = off: reachable (Flatpak's behaviour), but the
                  # launcher says so
                  st, out, err = inside("denyoff", "llcheck connect /tmp/.X11-unix/X5", X11ENV)
                  check(st == 0 and json.loads(out.strip().splitlines()[-1])["result"] == "OK", f"denyoff: {out}\n{err}")
                  check(WITHHELD in err and "landlock = off" in err, f"denyoff: no warning:\n{err}")
                  # the default policy's network app without Landlock, likewise;
                  # no local DISPLAY: no warning
                  st, out, err = inside("off", "true", X11ENV)
                  check(st == 0 and WITHHELD in err, f"off: no warning:\n{err}")
                  st, out, err = inside("off", "true", "unset DISPLAY;")
                  check(st == 0 and WITHHELD not in err, f"off without DISPLAY: warning:\n{err}")
                  st, out, err = inside("net", "true", X11ENV)
                  check(st == 0 and WITHHELD not in err, f"net: spurious warning:\n{err}")
                  # nothing listens on TCP 6000-6063 yet (:5 has -nolisten tcp)
                  for n in ("denynet", "denyoff", "net"):
                      st, out, err = inside(n, "true", X11ENV)
                      check(TCPWARN not in err, f"{n}: TCP warning without a listener:\n{err}")

              with subtest("x11 = deny: a TCP X display stays reachable (documented gap)"):
                  # like Xorg/Xwayland -listen tcp or ssh -X forwarding on
                  # localhost:60<n>; the same cookie file in the home directory
                  alice(f"{XAUTH} -f {XA} add :6 MIT-MAGIC-COOKIE-1 {'e9' * 16}")
                  alice(f"{XWAYLAND} :6 -auth {XA} -listen tcp >/tmp/vmtest-xwayland6.log 2>&1 &")
                  machine.wait_until_succeeds(as_alice(f"DISPLAY=127.0.0.1:6 XAUTHORITY={XA} {XDPYINFO} >/dev/null"), timeout=60)  # noqa: F821
                  for n in ("denynet", "denyhome"):
                      # the abstract socket is scoped, TCP is not
                      r = inside_json(n, "connect /tmp/.X11-unix/X6", X11ENV)
                      check(r["result"] == "EPERM", f"{n}: @/tmp/.X11-unix/X6: {r}")
                      st, out, err = inside(n, "python3 -I -c 'import socket; socket.create_connection((\"127.0.0.1\", 6006), 5)'", X11ENV)
                      check(st == 0, f"{n}: TCP 127.0.0.1:6006 unreachable:\n{out}\n{err}")
                  # with home access the cookie is readable: full X11 under deny
                  st, out, err = inside("denyhome", f"env XAUTHORITY={XA} xdpyinfo -display 127.0.0.1:6", X11ENV)
                  check(st == 0 and "name of display" in out, f"denyhome: xdpyinfo over TCP failed:\n{out[-1000:]}\n{err[-1000:]}")
                  # without it the X server refuses the client
                  st, out, err = inside("denynet", f"env XAUTHORITY={XA} xdpyinfo -display 127.0.0.1:6", X11ENV)
                  check(st != 0, f"denynet: xdpyinfo over TCP worked:\n{out[-1000:]}")
                  # the launcher sees the listener: an X server, since X6 exists
                  for n in ("denynet", "denyhome"):
                      st, out, err = inside(n, "true", X11ENV)
                      machine.log(f"{n}: stderr\n{err}")  # noqa: F821
                      check(
                          st == 0
                          and err.count(TCPWARN) == 1
                          and "x11 = deny" in err
                          and "an X server listens on TCP" in err
                          and ":6006" in err
                          and "(display :6)" in err
                          and TCPWEAK not in err,
                          f"{n}: no TCP X display warning:\n{err}",
                      )
                  # X11 granted, or no network: nothing to warn about
                  for n in ("x11net", "x11"):
                      st, out, err = inside(n, "true", X11ENV)
                      check(st == 0 and TCPWARN not in err, f"{n}: spurious TCP warning:\n{err}")
                  sh("pkill -f '[X]wayland :6' || true")
                  machine.wait_until_succeeds(no_match("ss -Hltn 'sport = :6006'", "."), timeout=30)  # noqa: F821

              with subtest("a bare listener on an X11 port: the softer warning"):
                  # no X40 or X41 socket: only the port matches (TensorBoard
                  # on 6006, pprof on 6060); [::1]:6041 is only in /proc/net/tcp6
                  alice(
                      f"{PY} -I -c 'import socket, time; s = socket.socket(); "
                      f"s.bind((\"127.0.0.1\", 6040)); s.listen(); "
                      f"s6 = socket.socket(socket.AF_INET6); s6.bind((\"::1\", 6041)); s6.listen(); "
                      f"time.sleep(600)' >/dev/null 2>&1 &"  # sleep-ok: holds the listeners open
                  )
                  machine.wait_until_succeeds("ss -Hltn 'sport = :6040' | grep -q .", timeout=30)  # noqa: F821
                  machine.wait_until_succeeds("ss -Hltn 'sport = :6041' | grep -q .", timeout=30)  # noqa: F821
                  st, out, err = inside("denynet", "true", X11ENV)
                  check(
                      st == 0
                      and "a service listens on TCP 127.0.0.1:6040 (display :40) and [::1]:6041 (display :41)" in err
                      and TCPWEAK in err,
                      f"denynet: no soft TCP warning for both listeners:\n{err}",
                  )
                  # DISPLAY names it over TCP (as ssh -X sets localhost:10): an X server
                  st, out, err = inside("denynet", "true", "DISPLAY=localhost:40")
                  check(
                      st == 0
                      and "an X server listens on TCP 127.0.0.1:6040 (display :40), and a service that may be one on TCP [::1]:6041 (display :41)" in err
                      and TCPWEAK not in err,
                      f"denynet: DISPLAY=localhost:40 not graded as an X server:\n{err}",
                  )
                  sh("pkill -f '[s]ocket.*6040' || true")
                  machine.wait_until_succeeds(no_match("ss -Hltn 'sport = :6040'", "."), timeout=30)  # noqa: F821
                  machine.wait_until_succeeds(no_match("ss -Hltn 'sport = :6041'", "."), timeout=30)  # noqa: F821
                  # the listener is gone: no warning
                  st, out, err = inside("denynet", "true", X11ENV)
                  check(st == 0 and TCPWARN not in err, f"denynet: TCP warning after the listener stopped:\n{err}")

              with subtest("abstract sockets inside one sandbox work"):
                  r = inside_json("net", "pair")
                  check(r == {"same_process": "OK", "child": "OK"}, f"pair: {r}")

              with subtest("a second instance cannot reach the first's abstract socket"):
                  machine.execute(as_alice(f"{app('net')} llcheck listen vmtest-inst-a 90 >/tmp/ll-listen.out 2>&1 &"))  # noqa: F821
                  machine.wait_until_succeeds("grep -q listening /tmp/ll-listen.out", timeout=60)  # noqa: F821
                  r = inside_json("net", "connect vmtest-inst-a")
                  check(r["result"] == "EPERM", f"second instance: {r}")
                  # from outside any domain (the host, an unscoped sandbox) it is reachable
                  check(host_connect("vmtest-inst-a") == "OK", "host cannot reach the sandbox's socket")
                  r = inside_json("off", "connect vmtest-inst-a")
                  check(r["result"] == "OK", f"off (control): {r}")
                  sh("pkill -f '[l]lcheck.py listen vmtest-inst-a' || true")

          def signal_case(n: str, mark: str) -> tuple[dict, bool]:
              """kill(2)/pidfd from inside app n to a process that joined its
              pid namespace from outside: (result, target still alive)."""
              outf = f"/tmp/ll-kill-{n}.out"
              machine.execute(as_alice(f"{app(n)} llcheck kill-marker {mark} >{outf} 2>&1 &"))  # noqa: F821
              machine.wait_until_succeeds(f"pgrep -f '[l]lcheck.py kill-marker {mark}'", timeout=60)  # noqa: F821
              target = sh(f"pgrep -f '[l]lcheck.py kill-marker {mark}' | head -n1").strip()
              sh(
                  f"{NSENTER} -t {target} -p -S {UID} -G 100 -- "
                  f"${pkgs.coreutils}/bin/sleep {mark} >/dev/null 2>&1 &"
              )
              machine.wait_until_succeeds(f"grep -q result {outf}", timeout=90)  # noqa: F821
              res = json.loads(sh(f"cat {outf}").strip().splitlines()[-1])
              # (the sandbox holds its pid namespace, and so the target, 10 s)
              # sleep-ok: a refused kill gives no event; a delivered SIGKILL ends the target within 1 s
              time.sleep(1)
              alive = machine.execute(f"pgrep -x -f '${pkgs.coreutils}/bin/sleep {mark}'")[0] == 0  # noqa: F821
              sh(f"pkill -x -f '${pkgs.coreutils}/bin/sleep {mark}' || true")
              machine.log(f"{n}: signal {res}, target alive {alive}")  # noqa: F821
              return res, alive

          if WITH_LANDLOCK:
              with subtest("signals to a process outside the domain: EPERM"):
                  res, alive = signal_case("net", "6170")
                  check(res["result"] == "EPERM" and res["pidfd"] == "EPERM", f"net: {res}")
                  check(alive, "net: the target died")
                  res, alive = signal_case("off", "6171")
                  check(res["result"] == "OK" and res["pidfd"] == "OK", f"off (control): {res}")
                  check(not alive, "off (control): the target survived")
                  r = inside_json("net", "kill-own-child")
                  check(r["result"] == "OK" and r["returncode"] == -15, f"own child: {r}")

              with subtest("X11 + network: signal scope only, X11 works"):
                  st, out, err = inside("x11net", "xdpyinfo -display :5", X11ENV)
                  check(st == 0, f"x11net: xdpyinfo failed:\n{out[-2000:]}\n{err}")
                  # negative control: the abstract scope makes libxcb fail
                  # (EPERM on @/tmp/.X11-unix/X5, no fallback to the path)
                  st, out, err = inside("x11net", "llcheck scope-abstract xdpyinfo -display :5", X11ENV)
                  machine.log(f"x11net with the abstract scope: rc {st}\n{out[-1000:]}\n{err[-1000:]}")  # noqa: F821
                  check(st != 0, "x11net: xdpyinfo worked under the abstract scope (libxcb fell back?)")
                  # without the network: both scopes and X11 still works
                  st, out, err = inside("x11", "xdpyinfo -display :5", X11ENV)
                  check(st == 0, f"x11: xdpyinfo failed:\n{out[-2000:]}\n{err}")
                  st, out, err = inside("x11", "llcheck scope-abstract xdpyinfo -display :5", X11ENV)
                  check(st == 0, f"x11 (own netns): xdpyinfo failed under the abstract scope:\n{err}")

          with subtest("ssh-agent and gpg-agent through path sockets"):
              st, out, err = inside("net", "ssh-add -l", "SSH_AUTH_SOCK=$XDG_RUNTIME_DIR/vmtest-ssh.sock")
              check(st == 0 and "vmtest-agent-key" in out, f"ssh-add -l inside: {st}\n{out}\n{err}")
              st, out, err = inside("net", "gpg-connect-agent --no-autostart 'GETINFO version' /bye")
              check(st == 0 and "\nOK" in "\n" + out and "D " in out, f"gpg-agent inside: {st}\n{out}\n{err}")

          if not WITH_LANDLOCK:
              with subtest("no Landlock: apps start, Flatpak's behaviour"):
                  check(dry("net")["landlock"] is None, "net: dry run has a Landlock plan")
                  st, out, err = inside("net", f"llcheck connect {CFG['abstract']}", "FLATNIX_DEBUG=1")
                  check(st == 0, f"net did not start:\n{err[-3000:]}")
                  check("Landlock unavailable" in err, f"no debug note:\n{err[-3000:]}")
                  check(json.loads(out.strip().splitlines()[-1])["result"] == "OK", f"abstract: {out}")
                  r = inside_json("net", "pair")
                  check(r == {"same_process": "OK", "child": "OK"}, f"pair: {r}")

              with subtest("landlock = require refuses to start"):
                  st, out, err = inside("req", "true")
                  check(st == 126 and "landlock = require" in err and "lsm=" in err, f"req: {st}\n{err[-2000:]}")

              with subtest("x11 = deny with the network fails closed; others warn"):
                  st, out, err = inside("denynet", "true", X11ENV)
                  check(
                      st == 126 and "x11 = deny" in err and 'landlock = "off"' in err and "lsm=" in err,
                      f"denynet: {st}\n{err[-2000:]}",
                  )
                  st, out, err = inside("denyoff", "true", X11ENV)
                  check(st == 0 and WITHHELD in err, f"denyoff: {st}\n{err[-2000:]}")
                  st, out, err = inside("net", "true", X11ENV)
                  check(st == 0 and WITHHELD in err and "Landlock unavailable" in err, f"net: {st}\n{err[-2000:]}")

          CLIWARN = "host abstract sockets, including the X server's, are reachable"

          def cli_run(n: str, cmd: str, env: str = "") -> tuple[int, str, str]:
              """(status, stdout, launcher stderr) of `cmd` in cli entry ll<n>."""
              err = f"/tmp/llcli-{n}.err"
              status, out = machine.execute(as_alice(  # noqa: F821
                  f"mkdir -p $HOME/llproj && cd $HOME/llproj && {env} {SW}/flatnix-vmtest-llcli-{n} {cmd} 2>{err}"
              ))
              return status, out, machine.execute(f"cat {err}")[1]  # noqa: F821

          def cli_connect(n: str, name: str, env: str) -> str:
              st, out, err = cli_run(n, f"llcheck connect {shlex.quote(name)}", env)
              check(st == 0 and bool(out.strip()), f"cli {n}: llcheck exited {st}:\n{out}\n{err[-2000:]}")
              return json.loads(out.strip().splitlines()[-1])["result"]

          with subtest("cli entries: cli.<n>.landlock and the report"):
              for n, want in (("net", "auto"), ("off", "off"), ("req", "require"), ("local", "auto")):
                  prof = read_json(wrapper_script(f"{SW}/flatnix-vmtest-llcli-{n}")[1])
                  check(prof["options"]["landlock"] == want, f"cli {n}: options.landlock {prof['options']}")
                  check(prof.get("cli") is not None, f"cli {n}: not a cli profile")
              rep = sh(f"cat {CFG['report']}/report.txt")
              line = {n: next((ln for ln in rep.splitlines() if ln.startswith(f"org.flatnix.cli.ll{n} ")), "") for n in ("net", "off", "local")}
              machine.log(f"cli report lines: {line}")  # noqa: F821
              check("CHECK: landlock = off with the network" in line["off"], f"cli off: {line['off']}")
              for n in ("net", "local"):
                  check(line[n] != "" and "landlock = off" not in line[n], f"cli {n}: {line[n]}")

          with subtest("cli entries: a networked entry and the host's abstract sockets"):
              if WITH_LANDLOCK:
                  st, out, err = cli_run("net", "true", X11ENV)
                  check(st == 0 and CLIWARN not in err, f"cli net: {st}, spurious warning:\n{err[-2000:]}")
                  check(cli_connect("net", "/tmp/.X11-unix/X5", X11ENV) == "EPERM", "cli net: X server's abstract socket reachable")
                  check(cli_connect("off", "/tmp/.X11-unix/X5", X11ENV) == "OK", "cli off (control): unreachable")
              else:
                  st, out, err = cli_run("net", "true", X11ENV)
                  check(
                      st == 0 and CLIWARN in err and "Landlock unavailable" in err,
                      f"cli net: no warning: {st}\n{err[-2000:]}",
                  )
                  check(err.count(CLIWARN) == 1, f"cli net: repeated warning:\n{err}")
                  check(cli_connect("net", "/tmp/.X11-unix/X5", X11ENV) == "OK", "cli net: X server's abstract socket unreachable")
                  # no local display, no network, or landlock = "off": no warning
                  for n, env in (("net", "unset DISPLAY;"), ("local", X11ENV), ("off", X11ENV)):
                      st, out, err = cli_run(n, "true", env)
                      check(st == 0 and CLIWARN not in err, f"cli {n} ({env}): {st}\n{err[-2000:]}")
                  st, out, err = cli_run("req", "true", X11ENV)
                  check(st == 126 and "landlock = require" in err and "lsm=" in err, f"cli req: {st}\n{err[-2000:]}")
    '';
}
